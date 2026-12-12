//! Wave 62: the person's session bus and the file dialog's portal on V2, with the fake dialog in bitscomp's place
//! (real programs are checked only on the Mini-PC). portald runs as uid 1000 on a bus of its own; the test client
//! replays Chromium's calls as uid 1000 and gets the dialog's answer; the fake dialog sees the kernel's record of
//! /bin/portald (what bitscomp's peer check takes); the other portals answer an error at once; a program of uid 1001
//! cannot reach the bus. QemuAll: the fake and the client are test programs, which the lean stick image leaves out.

use super::{MS, SEC, SIGKILL, finish, need, scratch, start_as, text, wait_for};
use alloc::format;
use alloc::string::String;
use ktest::{TestResult, kassert, ktest};

const ANSWER: &str = r#"json:{"response":0,"uris":["file:///data/home/1000/Bilder/a%20b%FF.png"]}"#;

fn client_as(uid: u32, bus: &str, flow: &str) -> Result<(i32, String), String> {
    let s = start_as("/bin/portald-client", &["portald-client", bus, flow, "wayland:k1"], None, false, Some(uid))?;
    let code = finish(&s, 60 * SEC)?;
    Ok((code, s.both()))
}

/// portald runs as uid 1000 and answers Chromium's calls through the fake dialog; uid 1001 never reaches its bus.
/// The other portals answer an error at once.
fn portal() -> TestResult {
    for p in ["/bin/portald", "/bin/portald-fake", "/bin/portald-client"] {
        need(p)?;
    }
    let dir = scratch("portal");
    let ns = vfs::root_ns();
    ns.mkdir_p_bytes(dir.as_bytes(), 0o777).map_err(|e| format!("mkdir {dir}: {e}"))?;
    let (desk, bus) = (format!("{dir}/desk"), format!("{dir}/s/bus"));
    let fake = start_as("/bin/portald-fake", &["portald-fake", &desk, ANSWER], None, false, Some(1000))?;
    let mut d = None;
    let r = (|| -> TestResult {
        kassert!(wait_for(20 * SEC, || text(&fake.out).contains("listening")), "the fake dialog never listened:\n{}", fake.both());
        let pd = start_as("/bin/portald", &["portald", "serve", "--bus", &bus, "--desk", &desk], None, false, Some(1000))?;
        let up = wait_for(20 * SEC, || ns.lookup(&bus).is_ok());
        let said = pd.both();
        d = Some(pd);
        kassert!(up, "portald never put its bus in place:\n{said}");
        let addr = format!("unix:path={bus}");
        let (c, out) = client_as(1000, &addr, "chromium")?;
        kassert!(c == 0, "the client (uid 1000) exited {c}:\n{out}\n--- dialog ---\n{}", fake.both());
        for want in ["\"version\":4", "\"has_owner\":true", "\"as_predicted\":true", "\"code\":0", "a%20b%FF.png"] {
            kassert!(out.contains(want), "the client's answer lacks {want}:\n{out}");
        }
        let dialog = text(&fake.out);
        kassert!(dialog.contains("\"method\":\"open_file\"") && dialog.contains("\"parent_window\":\"wayland:k1\"") && dialog.contains("\"uid\":1000"), "the dialog's request:\n{dialog}");
        kassert!(dialog.contains("peer bitsos:program:2:1:init:") && dialog.contains(":/bin/portald\n"), "the kernel's record of portald, as bitscomp checks it:\n{dialog}");
        let (c, out) = client_as(1000, &addr, "unknown")?;
        kassert!(c == 0 && out.matches("UnknownInterface").count() == 8 && out.contains("UnknownMethod"), "the other portals ({c}):\n{out}");
        let (c, out) = client_as(1001, &addr, "own")?;
        kassert!(c != 0 && out.contains("connecting to"), "uid 1001 reached the person's bus ({c}):\n{out}");
        let (c, out) = client_as(1000, &addr, "own")?;
        kassert!(c == 0 && out.contains("AccessDenied") && out.contains("\"reply\":\"Exists\""), "names on the bus ({c}):\n{out}");
        if let Some(pd) = &d {
            kassert!(!pd.p.has_exited(), "portald ended: {:?}\n{}", pd.p.status(), pd.both());
        }
        klog::event!(Info, "ul", "test.portal", answer_bytes = out.len());
        Ok(())
    })();
    if let Some(pd) = d {
        pd.p.kill(SIGKILL);
        let _ = pd.p.wait(Some(10 * SEC));
    }
    fake.p.kill(SIGKILL);
    let _ = fake.p.wait(Some(10 * SEC));
    sched::sleep_ns(10 * MS);
    r
}
ktest!("db.portal", QemuAll, portal);
