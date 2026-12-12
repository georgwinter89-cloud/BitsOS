//! The MCP tool `permissions` (read only, local socket too): what Claude may know of Georg's rules. Per program
//! its keys as settingsd has them, the set the kernel decides by, the asks waiting now, the default for
//! foreign programs and the kernel's rules of programs no longer installed (none, while permd keeps up). Changing a rule is Georg's alone (on the desktop, or as root); there is no tool for it.

use crate::core::Permd;
use bitsinstall::log;
use mcpreg::{Json, Reply, Safety, Service, Tool};
use std::sync::Arc;

pub const SERVICE: &str = "permd";

pub fn tools() -> Result<Vec<Tool>, String> {
    let t = Tool::new(
        "permissions",
        "Georg's rules per program (PM-3): each installed program's settings keys perm.<program>.* (microphone, camera, screen_capture: ask/allow/deny; rules: further rules), the rule set the kernel decides by, the questions waiting now and the default for foreign programs. Read only: the rules change only by Georg on the desktop or as root.",
        r#"{"type":"object","properties":{"program":{"type":"string","description":"one package name; all when left out"}}}"#,
        Safety::Read,
    )
    .map_err(|e| e.to_string())?;
    Ok(vec![t.local()])
}

/// The tool's text.
pub fn answer(p: &Permd, program: Option<&str>) -> Result<String, String> {
    let mut out = String::new();
    let list = p.programs.scan()?;
    let chosen: Vec<&(String, u64)> = list.iter().filter(|(n, _)| program.is_none_or(|w| w == n)).collect();
    if let Some(w) = program
        && chosen.is_empty()
    {
        return Err(format!("{w} is not installed"));
    }
    for (name, id) in chosen {
        out.push_str(&format!("{name} (program {id})\n"));
        let keys = p.settings.request(&settingsd::json::Json::obj().with("op", "list").with("prefix", format!("perm.{name}.").as_str()))?;
        match keys {
            Ok(j) => {
                if let Some(settingsd::json::Json::Arr(a)) = j.get("keys") {
                    for k in a {
                        out.push_str(&format!("  {} = {}\n", k.str("key").unwrap_or("?"), k.get("value").map(|v| v.to_text()).unwrap_or_default()));
                    }
                }
            }
            Err((c, m)) => {
                out.push_str(&format!("  keys: settingsd answered {c}: {m}\n"));
            }
        }
        let set = p.kernel.show(&format!("show {id}")).unwrap_or_else(|e| format!("not readable: {e}"));
        out.push_str(&format!("  in the kernel:\n"));
        for l in set.lines().filter(|l| !l.is_empty()) {
            out.push_str(&format!("    {l}\n"));
        }
    }
    let strays: Vec<String> = p.kernel.ruled()?.into_iter().filter(|id| !list.iter().any(|(_, i)| i == id)).map(|id| id.to_string()).collect();
    out.push_str(&format!("rules of programs not installed: {}\n", if strays.is_empty() { String::from("none") } else { strays.join(" ") }));
    out.push_str(&format!("default for foreign programs without rules of their own:\n"));
    for l in p.kernel.show("show default").unwrap_or_else(|e| format!("not readable: {e}")).lines().filter(|l| !l.is_empty()) {
        out.push_str(&format!("  {l}\n"));
    }
    let pending = p.kernel.show("pending").unwrap_or_else(|e| format!("not readable: {e}"));
    out.push_str(&format!("questions waiting now: {}\n", if pending.is_empty() { "none" } else { "" }));
    for l in pending.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = l.split('\t').collect();
        out.push_str(&format!("  {}\n", f.get(1..).map(|x| x.join(" ")).unwrap_or_default()));
    }
    Ok(out)
}

/// Keeps the tool registered at the kernel's registry (reconnecting with a back-off, each state said once).
pub fn spawn(p: Arc<Permd>) -> std::io::Result<()> {
    std::thread::Builder::new().name("permd-mcp".into()).spawn(move || {
        let tools = match tools() {
            Ok(t) => t,
            Err(e) => {
                log::warn(&format!("mcp: the tool cannot be described: {e}"));
                return;
            }
        };
        crate::keep_trying("mcp", || match Service::connect(SERVICE) {
            Err(e) => (format!("registry not reachable: {e}"), false),
            Ok(mut svc) => match svc.register(&tools) {
                Err(e) => (format!("registry refused the tool: {e}"), false),
                Ok(_) => {
                    log::info("mcp: the tool permissions is registered");
                    let r = svc.serve(|c, _| {
                        let program = c.arguments.get("program").and_then(Json::as_str);
                        match answer(&p, program) {
                            Ok(t) => Reply::text(t),
                            Err(e) => Reply::error(e),
                        }
                    });
                    let why = match r {
                        Ok(()) => String::from("the registry closed the connection"),
                        Err(e) => e.to_string(),
                    };
                    (why, true)
                }
            },
        })
    })?;
    Ok(())
}
