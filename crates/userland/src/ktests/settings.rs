//! CL-1 change request 4: settingsd and its client on V2. A private settingsd (uid 0, scratch stick, fallback,
//! /sys and socket, no MCP bridge) serves a uid 1000 client: set, get and undo theme.accent, refuse an R8 switch
//! name. Wave 64 (STA): its rules with the real rights, a client in the assistant's tree, one outside, and root.
//! Rerunnable: fresh scratch directories each run, never the real \BITSOS2\settings.

use super::{MS, SEC, SIGKILL, finish, need, scratch, start_as, text, wait_for};
use alloc::format;
use alloc::string::String;
use ktest::{TestResult, kassert, ktest};

fn client(sock: &str, args: &[&str]) -> Result<(i32, String), String> {
    let mut argv = alloc::vec!["settings", "--socket", sock];
    argv.extend_from_slice(args);
    let s = start_as("/bin/settings", &argv, None, false, Some(1000))?;
    let code = finish(&s, 20 * SEC)?;
    Ok((code, s.both()))
}

fn settings() -> TestResult {
    need("/bin/settingsd")?;
    need("/bin/settings")?;
    let dir = scratch("settings");
    let ns = vfs::root_ns();
    for d in ["", "/stick", "/fb", "/sys"] {
        ns.mkdir_p_bytes(format!("{dir}{d}").as_bytes(), 0o755).map_err(|e| format!("mkdir {dir}{d}: {e}"))?;
    }
    let sock = format!("{dir}/s.sock");
    let (stick, fb, sys) = (format!("{dir}/stick"), format!("{dir}/fb"), format!("{dir}/sys"));
    let argv = ["settingsd", "serve", "--stick", &stick, "--fallback", &fb, "--sys", &sys, "--socket", &sock, "--no-mcp"];
    let d = start_as("/bin/settingsd", &argv, None, false, Some(0))?;
    let r = (|| -> TestResult {
        kassert!(wait_for(10 * SEC, || ns.lookup(&sock).is_ok()), "no socket {sock}:\n{}", d.both());
        let (c, out) = client(&sock, &["set", "theme.accent", "#123456"])?;
        kassert!(c == 0, "set exited {c}:\n{out}");
        let (c, out) = client(&sock, &["get", "theme.accent"])?;
        kassert!(c == 0 && out.starts_with("#123456"), "get after set exited {c}:\n{out}");
        let (c, out) = client(&sock, &["undo"])?;
        kassert!(c == 0, "undo exited {c}:\n{out}");
        let (c, out) = client(&sock, &["get", "theme.accent"])?;
        kassert!(c == 0 && out.starts_with("#7fcfa0"), "get after undo exited {c}:\n{out}");
        let (c, out) = client(&sock, &["set", "wlan", "on"])?;
        kassert!(c == 1, "set wlan on exited {c} (want 1, an R8 switch is no key):\n{out}");
        kassert!(!d.p.has_exited(), "settingsd ended: {:?}\n{}", d.p.status(), d.both());
        klog::event!(Info, "ul", "test.settings", daemon_lines = text(&d.err).lines().count());
        Ok(())
    })();
    d.p.kill(SIGKILL);
    let _ = d.p.wait(Some(10 * SEC));
    sched::sleep_ns(10 * MS);
    r
}
ktest!("cl.settings", Safe, settings);

/// One `settings --json` request as `uid`; `tree`: the client is put into a fresh assistant tree first (K5), so
/// settingsd sees it through the kernel's tree tag. Exit code and stdout.
fn client_as(sock: &str, uid: u32, tree: bool, args: &[&str]) -> Result<(i32, String), String> {
    let mut argv = alloc::vec!["settings", "--socket", sock, "--json"];
    argv.extend_from_slice(args);
    let s = start_as("/bin/settings", &argv, None, tree, Some(uid))?;
    if tree {
        let entered = s.p.group().enter_tree(s.p.pid);
        s.p.release();
        if let Err(e) = entered {
            s.p.kill(SIGKILL);
            let _ = s.p.wait(Some(10 * SEC));
            return Err(format!("enter_tree: {e}"));
        }
    }
    let code = finish(&s, 20 * SEC)?;
    Ok((code, s.both()))
}

/// The rules of settingsd (A2, RV-4, A7) with the real rights: register and unregister from the assistant's tree are
/// refused, the AI's settings are refused to every program (uid 1000 inside and outside the tree, and root), and
/// the system settings are refused to uid 1000 and taken from root.
fn rules() -> TestResult {
    need("/bin/settingsd")?;
    need("/bin/settings")?;
    let dir = scratch("settings-rules");
    let ns = vfs::root_ns();
    for d in ["", "/stick", "/fb", "/sys"] {
        ns.mkdir_p_bytes(format!("{dir}{d}").as_bytes(), 0o755).map_err(|e| format!("mkdir {dir}{d}: {e}"))?;
    }
    let sock = format!("{dir}/s.sock");
    let (stick, fb, sys) = (format!("{dir}/stick"), format!("{dir}/fb"), format!("{dir}/sys"));
    let argv = ["settingsd", "serve", "--stick", &stick, "--fallback", &fb, "--sys", &sys, "--socket", &sock, "--no-mcp"];
    let d = start_as("/bin/settingsd", &argv, None, false, Some(0))?;
    let r = (|| -> TestResult {
        kassert!(wait_for(10 * SEC, || ns.lookup(&sock).is_ok()), "no socket {sock}:\n{}", d.both());
        let refused = |out: &str, code: &str| out.contains(&format!("\"error\":\"{code}\""));
        let reg = |owner: &str, key: &str| {
            format!(r#"{{"op":"register","owner":"{owner}","keys":[{{"key":"{key}","schema":{{"type":"bool"}},"default":false,"text":{{"de":"K","en":"K"}}}}]}}"#)
        };
        // A2: a name bound by a program outside the tree; from the tree no registration and no removal at all.
        let (c, out) = client_as(&sock, 1000, false, &["raw", &reg("plain", "plain.x")])?;
        kassert!(c == 0, "register outside the tree exited {c}:\n{out}");
        let unreg = r#"{"op":"unregister","owner":"plain","prefix":"plain","forget":true}"#;
        for line in [reg("plain", "plain.y"), reg("treeown", "treeown.x"), String::from(unreg)] {
            let (c, out) = client_as(&sock, 1000, true, &["raw", &line])?;
            kassert!(c == 1 && refused(&out, "not_owner") && out.contains("Assistenten"), "from the tree {line} exited {c}:\n{out}");
        }
        let (c, out) = client_as(&sock, 1000, false, &["get", "plain.x"])?;
        kassert!(c == 0, "plain.x went away:\n{out}");
        // RV-4: the AI's settings, in both directions, from inside and outside the tree and as root.
        for (uid, tree) in [(1000, false), (1000, true), (0, false)] {
            for args in [&["set", "ai.level", "answer", "--confirm"][..], &["set", "ai.local_only", "true"], &["reset", "ai.level", "--confirm"]] {
                let (c, out) = client_as(&sock, uid, tree, args)?;
                kassert!(c == 1 && refused(&out, "not_desktop"), "uid {uid} tree {tree} {args:?} exited {c}:\n{out}");
            }
        }
        // A7: a system setting is root's; uid 1000 neither sets nor undoes it.
        for tree in [false, true] {
            let (c, out) = client_as(&sock, 1000, tree, &["set", "kernel.console_log", "off"])?;
            kassert!(c == 1 && refused(&out, "needs_root"), "uid 1000 tree {tree} set kernel.console_log exited {c}:\n{out}");
        }
        let (c, out) = client_as(&sock, 0, false, &["set", "kernel.console_log", "off"])?;
        kassert!(c == 0, "root set kernel.console_log exited {c}:\n{out}");
        let (c, out) = client_as(&sock, 1000, false, &["undo"])?;
        kassert!(c == 1 && refused(&out, "needs_root"), "uid 1000 undid root's change ({c}):\n{out}");
        let (c, out) = client_as(&sock, 0, false, &["undo"])?;
        kassert!(c == 0, "root's undo exited {c}:\n{out}");
        let (c, out) = client_as(&sock, 1000, false, &["get", "kernel.console_log"])?;
        kassert!(c == 0 && out.contains("\"value\":\"warn\""), "kernel.console_log after the undo ({c}):\n{out}");
        kassert!(!d.p.has_exited(), "settingsd ended: {:?}\n{}", d.p.status(), d.both());
        klog::event!(Info, "ul", "test.settings_rules", daemon_lines = text(&d.err).lines().count());
        Ok(())
    })();
    d.p.kill(SIGKILL);
    let _ = d.p.wait(Some(10 * SEC));
    sched::sleep_ns(10 * MS);
    r
}
ktest!("cl.settings.rules", Safe, rules);
