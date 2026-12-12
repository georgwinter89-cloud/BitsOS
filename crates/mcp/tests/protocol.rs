//! The protocol parts of V1's mcp-test.mjs through the kernel's call machinery with its real catalog (V1-only
//! tools such as run_asm replaced by test tools): the MCP lifecycle, tools/list, JSON-RPC errors, workers and
//! deadlines, pictures and the 4 MB limit. The HTTP side (keep-alive, status codes, the private-network rule)
//! is bitsmcp's since wave 65 (user/services/bitsmcp/tests/service.rs) and mcp-wire's (`http` tests).
mod common;
use common::*;
use mcp::Json;
use std::time::Instant;

fn result(a: &Answer) -> Json {
    assert_eq!(a.status, 200, "{a:?}");
    a.json().get("result").cloned().unwrap_or_else(|| panic!("no result: {}", a.body))
}
fn call(c: &mut Caller, id: u64, name: &str, args: &str) -> Answer {
    c.write(tool_call(id, name, args));
    c.answer(30_000).expect("an answer")
}
fn text(a: &Answer) -> String {
    result(a).get("content").and_then(Json::as_array).and_then(|c| c.first()).and_then(|c| c.get("text")).and_then(Json::as_str).unwrap_or("").to_string()
}

#[test]
fn lifecycle_and_tools() {
    let srv = serve(|_| {});
    let mut c = Caller::new(&srv);
    for v in ["2025-06-18", "2025-03-26", "2024-11-05", "1999-01-01", "2099-12-31"] {
        c.write(format!(r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"{v}","capabilities":{{}},"clientInfo":{{"name":"t","version":"1"}}}}}}"#));
        let r = result(&c.answer(5000).unwrap());
        assert_eq!(r.get("protocolVersion").and_then(Json::as_str), Some("2025-06-18"), "{v}");
        assert!(r.get("capabilities").unwrap().get("tools").is_some());
    }
    c.write(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    let a = c.answer(5000).unwrap();
    assert!(a.status == 202 && a.body.is_empty(), "{a:?}");
    c.write(PING);
    assert_eq!(result(&c.answer(5000).unwrap()).to_string(), "{}");
    c.write(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    let r = result(&c.answer(5000).unwrap());
    let tools = r.get("tools").and_then(Json::as_array).unwrap().to_vec();
    let names: Vec<&str> = tools.iter().filter_map(|t| t.get("name").and_then(Json::as_str)).collect();
    for n in ["t_echo", "t_png", "t_sleep", "version"] {
        assert!(names.contains(&n), "{names:?}");
    }
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    for t in &tools {
        let s = t.get("inputSchema").unwrap();
        assert_eq!(s.get("type").and_then(Json::as_str), Some("object"));
        let req = s.get("required").and_then(Json::as_array).unwrap_or(&[]).to_vec();
        assert!(req.iter().all(|n| s.get("properties").and_then(|p| p.get(n.as_str().unwrap())).is_some()));
        let ann = t.get("annotations").unwrap();
        assert!(ann.get("owner").and_then(Json::as_str).is_some() && ann.get("safety").and_then(Json::as_str).is_some());
    }
    // Unicode both ways.
    let fancy = "Grüße ÄÖÜ ß ─│┌┐└┘ ═║ 😀 €\n\"\\";
    let mut arg = String::new();
    mcp::json::escape_into(fancy, &mut arg);
    assert_eq!(text(&call(&mut c, 3, "t_echo", &format!(r#"{{"text":{arg}}}"#))), fancy);
    let a = call(&mut c, 4, "version", "{}");
    assert!(text(&a).starts_with("BitsOS V2") && result(&a).get("isError").and_then(Json::as_bool) == Some(false));
    stop(srv);
}

/// Malformed JSON, batches, unknown methods and wrong arguments get their JSON-RPC errors; timeout_ms 0 is an error result.
#[test]
fn bad_requests() {
    let srv = serve(|_| {});
    let mut c = Caller::new(&srv);
    c.write(r#"{"jsonrpc":"2.0","id":1,"method":"#);
    let a = c.answer(5000).unwrap();
    let e = a.json();
    assert!(a.status == 400 && e.get("error").unwrap().get("code").and_then(Json::as_i64) == Some(-32700) && e.get("id") == Some(&Json::Null));
    c.write(format!("[{PING}]"));
    let a = c.answer(5000).unwrap();
    assert!(a.status == 400 && a.json().get("error").unwrap().get("code").and_then(Json::as_i64) == Some(-32600));
    c.write(r#"{"jsonrpc":"2.0","id":7,"method":"resources/list"}"#);
    let a = c.answer(5000).unwrap();
    assert!(a.status == 200 && a.json().get("error").unwrap().get("code").and_then(Json::as_i64) == Some(-32601) && a.json().get("id").and_then(Json::as_u64) == Some(7));
    for (name, args, why) in [("nope", "{}", "Unknown tool: nope"), ("t_echo", "{}", "Missing argument: text"), ("t_echo", r#"{"text":5}"#, "Wrong type for argument: text")] {
        let a = call(&mut c, 8, name, args);
        let err = a.json().get("error").cloned().unwrap();
        assert!(a.status == 200 && err.get("code").and_then(Json::as_i64) == Some(-32602) && err.get("message").and_then(Json::as_str).unwrap().contains(why), "{name}");
    }
    let a = call(&mut c, 9, "t_echo", r#"{"text":"x","timeout_ms":0}"#);
    assert!(result(&a).get("isError").and_then(Json::as_bool) == Some(true) && text(&a).contains("timeout_ms must be"));
    stop(srv);
}

#[test]
fn a_ping_while_a_tool_runs() {
    let srv = serve(|_| {});
    let mut slow = Caller::new(&srv);
    let t0 = Instant::now();
    slow.write(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"t_sleep","arguments":{"ms":1500,"timeout_ms":60000}}}"#);
    sleep(200);
    let a = ask(&srv, PING, 5000).unwrap();
    assert!(a.status == 200 && a.at.duration_since(t0).as_millis() < 1400, "answered while the tool runs");
    let a = slow.answer(10_000).unwrap();
    assert!(text(&a).starts_with("slept 1500 ms") && a.at.duration_since(t0).as_millis() >= 1450);
    stop(srv);
}

fn is_error(a: &Answer) -> bool {
    result(a).get("isError").and_then(Json::as_bool) == Some(true)
}

#[test]
fn tools_run_in_workers_with_a_deadline() {
    let srv = serve(|_| {});
    let mut c = Caller::new(&srv);
    let t0 = Instant::now();
    let a = call(&mut c, 1, "t_sleep", r#"{"ms":3000,"timeout_ms":500}"#);
    let ms = a.at.duration_since(t0).as_millis();
    assert!(is_error(&a) && text(&a).starts_with("Still running") && (450..2500).contains(&ms), "{ms} ms: {}", a.body);
    let a = call(&mut c, 2, "t_echo", r#"{"text":"next"}"#);
    assert_eq!(text(&a), "next", "served while the worker is still inside the late tool");
    assert_eq!(srv.tools_running(), 1);
    assert!(until(5000, || srv.tools_running() == 0));
    assert!(until(2000, || events("tool.late").iter().any(|e| e.contains("tool=t_sleep"))));
    assert!(events("tool.still_running").iter().any(|e| e.contains("tool=t_sleep")));
    let workers = srv.workers();
    for i in 0..10 {
        assert_eq!(text(&call(&mut c, 10 + i, "t_echo", r#"{"text":"again"}"#)), "again");
    }
    assert_eq!(srv.workers(), workers, "workers are used again, not one per call");
    // A tool that panics answers isError; the machinery goes on.
    let a = call(&mut c, 3, "t_panic", "{}");
    assert!(is_error(&a) && text(&a).contains("broke off"), "{}", a.body);
    assert_eq!(text(&call(&mut c, 4, "t_echo", r#"{"text":"after"}"#)), "after");
    // Stop while a tool hangs: the waiting caller answers Still running, the machinery stops all the same.
    let mut h = Caller::new(&srv);
    h.write(r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"t_sleep","arguments":{"ms":3000,"timeout_ms":60000}}}"#);
    sleep(300);
    let t = Instant::now();
    srv.stop();
    let a = h.answer(3000).expect("an answer before the tool returns");
    assert!(text(&a).starts_with("Still running") && t.elapsed().as_millis() < 1500, "{}", a.body);
    assert!(srv.wait_stopped(3_000_000_000), "stopped although a tool still runs");
    assert_eq!(srv.tools_running(), 1);
}

#[test]
fn pictures_and_the_4_mb_limit() {
    let srv = serve(|_| {});
    let mut c = Caller::new(&srv);
    let n = 2_500_000;
    let a = call(&mut c, 1, "t_png", &format!(r#"{{"bytes":{n}}}"#));
    let r = result(&a);
    let content = r.get("content").and_then(Json::as_array).unwrap();
    assert_eq!(content[0].get("text").and_then(Json::as_str), Some("picture"));
    assert_eq!(content[1].get("mimeType").and_then(Json::as_str), Some("image/png"));
    assert_eq!(b64_decode(content[1].get("data").and_then(Json::as_str).unwrap()), png_bytes(n), "PNG as base64 image content");
    let a = call(&mut c, 2, "t_png", r#"{"bytes":3500000}"#);
    assert!(result(&a).get("isError").and_then(Json::as_bool) == Some(true) && text(&a).contains("4 MB"), "over 4 MB: an error result");
    assert_eq!(text(&call(&mut c, 3, "t_echo", r#"{"text":"on"}"#)), "on", "the caller goes on");
    stop(srv);
}
