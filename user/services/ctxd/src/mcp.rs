//! MCP over HTTP on 127.0.0.1 (DESIGN §2, `spec/net.md` §5.1 as V1/V2): `POST /mcp`, JSON-RPC 2.0, answers
//! `application/json`; `initialize`, `notifications/*` (202), `ping`, `tools/list`, `tools/call`. No SSE, no
//! sessions, no batches. An `Origin` header is refused (no browser access); an optional bearer token. The HTTP
//! side (head, limits, refusals) is `httpd`'s.
//! Every tool call is `Caller::Mcp`: Claude never sees private roots and gets short snippets.

use crate::api;
use crate::engine::{Caller, Engine};
use httpd::{Answer, Limits, Request, Server, same_token};
use serde_json::{Value, json};
use std::net::TcpListener;
use std::sync::Arc;

const MAX_BODY: usize = 256 << 10;

/// Connections at once, from what the process can hold rather than a number of ours: each takes one descriptor (its
/// socket, not cloned), and half of the soft RLIMIT_NOFILE stays ctxd's own (its index, the folders it watches, the
/// files it reads, the extractors' pipes). Idle connections give way, so this bounds only tool calls running at once.
fn conns(nofile_soft: u64) -> usize {
    usize::try_from(nofile_soft / 2).expect("BitsOS runs on x86_64, where usize holds every u64")
}

fn tool(name: &str, desc: &str, schema: Value, read_only: bool, destructive: bool) -> Value {
    json!({
        "name": name, "description": desc, "inputSchema": schema,
        "annotations": {"readOnlyHint": read_only, "destructiveHint": destructive, "openWorldHint": false},
    })
}

/// One flat table of the tools' schemas (long by its rows, not by its steps).
pub fn tools() -> Vec<Value> {
    let s = |props: Value, req: &[&str]| json!({"type": "object", "properties": props, "required": req});
    vec![
        tool(
            "context_search",
            "Search Georg's documents by meaning and keywords (German and English). Suche in Georgs Dokumenten nach Bedeutung und Stichwörtern. Returns title, path, kind, date, score, a short snippet and why each result is there.",
            s(
                json!({
                    "query": {"type": "string", "description": "What to look for, e.g. 'Steuererklärung 2025'"},
                    "limit": {"type": "integer", "minimum": 1, "default": 10},
                    "kinds": {"type": "array", "items": {"type": "string", "enum": ["text", "md", "html", "mail", "pdf", "docx", "odt", "other"]}},
                    "roots": {"type": "array", "items": {"type": "string"}},
                    "since": {"type": "string", "description": "YYYY-MM-DD: only documents changed since then"},
                    "explain": {"type": "boolean", "default": true},
                    "snippets": {"type": "boolean", "default": true},
                }),
                &["query"],
            ),
            true,
            false,
        ),
        tool(
            "workspace_open",
            "Open a workspace by id or name, or create one from a search (name or query). Arbeitsbereich öffnen oder aus einer Suche anlegen. Returns the items grouped (Briefe, Belege, Formulare, Mails, ...).",
            s(
                json!({
                    "workspace": {"type": "string"}, "name": {"type": "string"}, "query": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "default": 20},
                }),
                &[],
            ),
            false,
            false,
        ),
        tool(
            "workspace_add",
            "Add documents (by doc id or path) to a workspace. Dokumente zu einem Arbeitsbereich hinzufügen.",
            s(
                json!({"workspace": {"type": "string"}, "docs": {"type": "array", "items": {"type": "string"}},
                     "paths": {"type": "array", "items": {"type": "string"}}}),
                &["workspace"],
            ),
            false,
            false,
        ),
        tool(
            "workspace_list",
            "List workspaces. Arbeitsbereiche auflisten.",
            s(json!({"pinned_only": {"type": "boolean"}, "query": {"type": "string"}}), &[]),
            true,
            false,
        ),
        tool(
            "workspace_rename",
            "Rename a workspace. Arbeitsbereich umbenennen.",
            s(json!({"workspace": {"type": "string"}, "name": {"type": "string"}}), &["workspace", "name"]),
            false,
            false,
        ),
        tool(
            "workspace_pin",
            "Pin or unpin a workspace. Arbeitsbereich anheften oder lösen.",
            s(json!({"workspace": {"type": "string"}, "pinned": {"type": "boolean", "default": true}}), &["workspace"]),
            false,
            false,
        ),
        tool(
            "dismiss",
            "Hide a document in a workspace (undo with undo=true); scope query or everywhere also lowers it in later searches. Dokument im Arbeitsbereich ausblenden.",
            s(
                json!({"workspace": {"type": "string"}, "doc": {"type": "string"}, "scope": {"type": "string", "enum": ["workspace", "query", "everywhere"]},
                     "undo": {"type": "boolean"}}),
                &["workspace", "doc"],
            ),
            false,
            false,
        ),
        tool(
            "context_status",
            "State of the context service: roots, counts, failed documents, embedder, indexing progress. Zustand des Kontextdienstes.",
            s(json!({}), &[]),
            true,
            false,
        ),
        tool(
            "context_explain",
            "Full ranking breakdown of one document for a query (why is this here). Warum steht das da: alle Zahlen.",
            s(json!({"doc": {"type": "string"}, "query": {"type": "string"}}), &["doc", "query"]),
            true,
            false,
        ),
        tool(
            "context_forget",
            "Forget: a document's cached text, a workspace, the usage log, the index or everything (delete_overwrite; needs Georg's OK). Vergessen.",
            s(
                json!({"scope": {"type": "string", "enum": ["document", "workspace", "usage", "index", "all"]},
                     "doc": {"type": "string"}, "workspace": {"type": "string"}}),
                &["scope"],
            ),
            false,
            true,
        ),
    ]
}

fn rpc_error(id: Value, code: i64, msg: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}})
}

/// One JSON-RPC message → the answer (None for notifications).
pub fn handle_rpc(e: &Engine, req: &Value) -> Option<Value> {
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let Some(id) = id.filter(|i| !i.is_null()) else {
        // Notifications get no answer (HTTP 202).
        return None;
    };
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || method.is_empty() {
        return Some(rpc_error(id, -32600, "invalid request"));
    }
    let params = req.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "ctxd", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "BitsOS context service (prototype): search Georg's documents and build workspaces. Results carry title, path and a short snippet only; private roots are never shown.",
        }),
        "ping" => json!({}),
        // No folder named (V2's default): nothing to offer an AI yet, so a chat carries no empty tools.
        "tools/list" if e.cfg.roots.is_empty() => json!({"tools": []}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" if e.cfg.roots.is_empty() => json!({
            "content": [{"type": "text", "text": "Der Kontextdienst durchsucht noch keinen Ordner (Einstellung context.roots)."}],
            "isError": true,
        }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            if api::canonical(name) != Some(name) {
                return Some(rpc_error(id, -32602, &format!("unknown tool {:?}", crate::util::cut_bytes(name, 64))));
            }
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match api::call(e, name, &args, Caller::Mcp) {
                Ok(v) => json!({
                    "content": [{"type": "text", "text": crate::util::pretty(&v)}],
                    "structuredContent": v, "isError": false,
                }),
                Err(x) => json!({
                    "content": [{"type": "text", "text": format!("{}: {}", x.code, x.message)}],
                    "isError": true,
                }),
            }
        }
        _ => return Some(rpc_error(id, -32601, "method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// One `POST /mcp`: a JSON-RPC message in, its answer out (202 for a notification).
fn answer(e: &Engine, r: &Request) -> Answer {
    let req: Value = match serde_json::from_slice(r.body) {
        Ok(v) => v,
        // The JSON-RPC error to the client is the report.
        Err(_) => return Answer::json(400, rpc_error(Value::Null, -32700, "parse error").to_string()).closing(),
    };
    if !req.is_object() {
        return Answer::json(400, rpc_error(Value::Null, -32600, "batches are not supported").to_string()).closing();
    }
    match handle_rpc(e, &req) {
        Some(v) => Answer::json(200, v.to_string()),
        None => Answer::new(202),
    }
}

pub fn bind(port: u16) -> Result<TcpListener, String> {
    TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("mcp 127.0.0.1:{port}: {e}"))
}

/// The listener: only the loopback names as `Host` (a DNS-rebound page sends its own), no `Origin` (no browser
/// page), the token when one is set.
fn server(e: Arc<Engine>) -> Server {
    let notes = |name: &'static str, text: &str| crate::event::emit("warn", &format!("mcp.{name}"), json!({"text": text}));
    // getrlimit of the process's own NOFILE fails only for a bad pointer or resource, neither of which rlimit passes.
    let (soft, _) = rlimit::getrlimit(rlimit::Resource::NOFILE).expect("getrlimit(RLIMIT_NOFILE) of this process");
    let mut s = Server::new(Limits::new(conns(soft), MAX_BODY), &["127.0.0.1", "localhost", "[::1]"], notes);
    if let Some(tok) = e.cfg.mcp.token.clone() {
        s = s.bearer(move |t| same_token(t, tok.as_bytes()));
    }
    s.route("POST", "/mcp", move |r| answer(&e, r))
}

pub fn serve(e: Arc<Engine>, l: TcpListener) {
    Arc::new(server(e)).serve(l)
}

#[cfg(test)]
mod tests {
    /// The connection count follows the descriptors the process may hold; without it a 17th tool call at once got
    /// 503 from a number of ours (16) while the process had descriptors for hundreds.
    #[test]
    fn connections_follow_the_descriptor_limit() {
        assert_eq!(super::conns(1024), 512);
        assert_eq!(super::conns(524_288), 262_144);
        assert_eq!(super::conns(u64::MAX), usize::MAX / 2, "RLIM_INFINITY: no bound of the process's own");
    }
}
