//! A2A (Agent2Agent) read-only endpoint at the hub (overhaul 4.4).
//!
//! The hub keeps its MCP stdio surface for agents. This module adds the first A2A step: an
//! AgentCard at `/.well-known/agent-card.json` and a JSON-RPC 2.0 `message/send` endpoint that
//! runs read-only goal and memory skills. It binds loopback only; every skill call needs a
//! registered `AGENTOS_HUB_TOKEN` in `Authorization: Bearer <token>`. Goal skills run through
//! `studio_read` and memory skills through `mcp_stdio::call_tool` as the token's agent, so both
//! surfaces share one authorization path. No write tool is reachable.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::vault::Vault;

pub const PROTOCOL_VERSION: &str = "0.3.0";
pub const SERVER_NAME: &str = "AgentOS-Hub";
pub const DEFAULT_PORT: u16 = 47_824;
pub const SERVE_FLAG: &str = "--a2a-serve";
pub const PORT_FLAG: &str = "--a2a-port";
pub const CARD_PATHS: [&str; 2] = ["/.well-known/agent-card.json", "/.well-known/agent.json"];
pub const MAX_BODY: usize = 64 * 1024;
pub const MAX_HEAD: usize = 16 * 1024;
pub const IO_TIMEOUT: Duration = Duration::from_secs(5);

/// Goal and mission skills, served through `studio_read` (the same path as the MCP tools).
pub const GOAL_SKILLS: [&str; 6] = [
    "studio_status",
    "list_goals",
    "get_goal",
    "list_missions",
    "get_mission",
    "list_notices",
];
/// Memory skills, served through the MCP hub as the token's agent.
pub const MEMORY_SKILLS: [&str; 4] = [
    "recall",
    "memory_stats",
    "search_shared_memory",
    "project_brief",
];
pub const SKILLS: [&str; 10] = [
    "studio_status",
    "list_goals",
    "get_goal",
    "list_missions",
    "get_mission",
    "list_notices",
    "recall",
    "memory_stats",
    "search_shared_memory",
    "project_brief",
];

fn skill_card(id: &str) -> Value {
    let (name, description, examples): (&str, &str, &[&str]) = match id {
        "studio_status" => (
            "Studio status",
            "Server version, schema version, caller identity and fleet pause state.",
            &["studio_status"],
        ),
        "list_goals" => (
            "List goals",
            "One page of authorized goals, newest first. Arguments: repo?, status?, limit?, cursor?.",
            &["list_goals {\"limit\": 10}"],
        ),
        "get_goal" => (
            "Get goal",
            "One authorized goal with its checks and linked mission ids. Arguments: id (required).",
            &["get_goal {\"id\": \"G-001\"}"],
        ),
        "list_missions" => (
            "List missions",
            "One page of authorized missions, newest first. Arguments: repo?, status?, goal_id?, limit?, cursor?.",
            &["list_missions {\"status\": \"running\"}"],
        ),
        "get_mission" => (
            "Get mission",
            "One authorized mission with its kind and parent goal id. Arguments: id (required).",
            &["get_mission {\"id\": \"M-001\"}"],
        ),
        "list_notices" => (
            "List notices",
            "The same attention list the Studio bell shows. Arguments: repo?, limit?, cursor?.",
            &["list_notices {\"limit\": 10}"],
        ),
        "recall" => (
            "Recall memory",
            "Ranked shared-memory recall with path and line. Arguments: query (required), repo?, k?, max_tokens?.",
            &["recall {\"query\": \"deploy keys\"}"],
        ),
        "memory_stats" => (
            "Memory stats",
            "Vault memory health: counts, stale references, near duplicates and the last quality run.",
            &["memory_stats"],
        ),
        "search_shared_memory" => (
            "Search memory",
            "Keyword search across projects and memory notes. Arguments: query (required).",
            &["search_shared_memory {\"query\": \"release checklist\"}"],
        ),
        "project_brief" => (
            "Project brief",
            "One page for a repository: purpose, stack, commands, open tasks, decisions and gotchas. Arguments: repo (required).",
            &["project_brief {\"repo\": \"agentos-studio\"}"],
        ),
        _ => ("Unknown skill", "No such skill.", &[]),
    };
    json!({
        "id": id,
        "name": name,
        "description": description,
        "tags": ["agentos-hub", "read-only"],
        "inputModes": ["application/json", "text/plain"],
        "outputModes": ["application/json"],
        "examples": examples
    })
}

/// The A2A AgentCard for the hub read-only endpoint on `port`. Pure.
pub fn agent_card(port: u16) -> Value {
    let skills: Vec<Value> = SKILLS.iter().map(|id| skill_card(id)).collect();
    json!({
        "name": SERVER_NAME,
        "description": "AgentOS Hub read-only A2A endpoint: authorized goals, missions, notices and shared memory on this machine. Agents keep using the agentos-hub MCP server; this card advertises the read-only A2A skills.",
        "url": format!("http://127.0.0.1:{port}/"),
        "version": env!("CARGO_PKG_VERSION"),
        "protocolVersion": PROTOCOL_VERSION,
        "preferredTransport": "JSONRPC",
        "capabilities": {
            "streaming": false,
            "pushNotifications": false,
            "stateTransitionHistory": false
        },
        "defaultInputModes": ["application/json", "text/plain"],
        "defaultOutputModes": ["application/json"],
        "skills": skills
    })
}

/// One HTTP reply: status code and JSON or plain text body.
#[derive(Debug, Clone, PartialEq)]
pub struct HttpReply {
    pub status: u16,
    pub body: String,
}

impl HttpReply {
    fn json(status: u16, body: Value) -> Self {
        HttpReply {
            status,
            body: body.to_string(),
        }
    }

    fn text(status: u16, body: &str) -> Self {
        HttpReply {
            status,
            body: body.to_string(),
        }
    }
}

/// The token in an `Authorization: Bearer <token>` header, if present. Pure.
pub fn bearer(header: Option<&str>) -> Option<&str> {
    let raw = header?.trim();
    let idx = raw.find(|c: char| c.is_whitespace())?;
    let scheme = &raw[..idx];
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = raw[idx..].trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

fn parse_skill_object(value: &Value) -> Result<(String, Value), String> {
    let obj = value
        .as_object()
        .ok_or_else(|| "the skill request must be a JSON object".to_string())?;
    let skill = obj
        .get("skill")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "the skill request needs a skill name".to_string())?;
    if let Some(extra) = obj.keys().find(|k| *k != "skill" && *k != "arguments") {
        return Err(format!("unexpected field '{extra}' in the skill request"));
    }
    let args = obj.get("arguments").cloned().unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("arguments must be a JSON object".into());
    }
    Ok((skill.to_string(), args))
}

/// Read the skill name and arguments from an A2A message: a data part holding `{skill, arguments}`,
/// or a text part holding that JSON object or `<skill> <json arguments>`. Pure.
pub fn skill_request(message: &Value) -> Result<(String, Value), String> {
    let parts = message
        .get("parts")
        .and_then(Value::as_array)
        .ok_or_else(|| "message has no parts array".to_string())?;
    let mut data = None;
    let mut text = None;
    for part in parts {
        match part.get("kind").and_then(Value::as_str) {
            Some("data") if data.is_none() => data = part.get("data"),
            Some("text") if text.is_none() => text = part.get("text").and_then(Value::as_str),
            _ => {}
        }
    }
    if let Some(d) = data {
        return parse_skill_object(d);
    }
    if let Some(t) = text {
        let t = t.trim();
        if t.starts_with('{') {
            let v: Value =
                serde_json::from_str(t).map_err(|e| format!("invalid JSON skill request: {e}"))?;
            return parse_skill_object(&v);
        }
        let mut words = t.splitn(2, |c: char| c.is_whitespace());
        let skill = words.next().unwrap_or_default().trim();
        if skill.is_empty() {
            return Err("the text part needs a skill name".into());
        }
        let rest = words.next().unwrap_or_default().trim();
        let args: Value = if rest.is_empty() {
            json!({})
        } else {
            serde_json::from_str(rest).map_err(|e| format!("invalid JSON arguments: {e}"))?
        };
        if !args.is_object() {
            return Err("arguments must be a JSON object".into());
        }
        return Ok((skill.to_string(), args));
    }
    Err("message carries no data or text part".into())
}

/// Run one read-only skill as the token's agent. Unknown skills are refused here too, so the
/// function is safe to call without routing through the HTTP layer.
pub fn dispatch(vault: &Vault, token: &str, agent: &str, skill: &str, args: &Value) -> Value {
    if GOAL_SKILLS.contains(&skill) {
        return match crate::studio_read::execute(skill, args, Some(token)) {
            Ok(data) => json!({"ok": true, "data": data}),
            Err(e) => json!({"ok": false, "error": {"code": e.code, "message": e.message}}),
        };
    }
    if MEMORY_SKILLS.contains(&skill) {
        crate::mcp_stdio::set_thread_caller(Some(crate::hub_identity::Caller::known(agent)));
        let result = crate::mcp_stdio::call_tool(vault, skill, args);
        crate::mcp_stdio::set_thread_caller(None);
        return match result {
            Ok(data) => json!({"ok": true, "data": data}),
            Err(e) => {
                json!({"ok": false, "error": {"code": "TOOL_ERROR", "message": format!("{e:#}")}})
            }
        };
    }
    json!({"ok": false, "error": {"code": "UNKNOWN_SKILL", "message": format!("no read-only skill named '{skill}'")}})
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn agent_message(data: Value) -> Value {
    json!({
        "kind": "message",
        "role": "agent",
        "messageId": uuid::Uuid::new_v4().simple().to_string(),
        "parts": [{"kind": "data", "data": data}]
    })
}

fn unauthorized(message: &str) -> HttpReply {
    HttpReply::json(401, json!({"error": message}))
}

fn rpc(vault: &Vault, authorization: Option<&str>, body: &[u8]) -> HttpReply {
    let Some(token) = bearer(authorization) else {
        return unauthorized("unauthorized: send Authorization: Bearer <AGENTOS_HUB_TOKEN>");
    };
    let Some(agent) = crate::hub_identity::agent_for(token) else {
        return unauthorized("unauthorized: token is not a registered agentos-hub token");
    };
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return HttpReply::json(200, rpc_error(Value::Null, -32700, "Parse error"));
    };
    if !value.is_object() {
        return HttpReply::json(
            200,
            rpc_error(
                Value::Null,
                -32600,
                "Invalid Request: send one JSON-RPC object",
            ),
        );
    }
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    let method = value
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if method.is_empty() {
        return HttpReply::json(
            200,
            rpc_error(id, -32600, "Invalid Request: missing method"),
        );
    }
    if method != "message/send" {
        return HttpReply::json(
            200,
            rpc_error(
                id,
                -32601,
                &format!(
                    "Method not found: {method}. This read-only endpoint serves message/send only"
                ),
            ),
        );
    }
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    let Some(message) = params.get("message") else {
        return HttpReply::json(
            200,
            rpc_error(id, -32602, "Invalid params: message is required"),
        );
    };
    let (skill, args) = match skill_request(message) {
        Ok(v) => v,
        Err(e) => {
            return HttpReply::json(200, rpc_error(id, -32602, &format!("Invalid params: {e}")))
        }
    };
    if !SKILLS.contains(&skill.as_str()) {
        return HttpReply::json(
            200,
            rpc_error(
                id,
                -32602,
                &format!(
                    "Invalid params: unknown skill '{skill}'. Available: {}",
                    SKILLS.join(", ")
                ),
            ),
        );
    }
    let data = dispatch(vault, token, &agent, &skill, &args);
    HttpReply::json(200, rpc_ok(id, agent_message(data)))
}

/// Route one parsed HTTP request to a reply. `port` fills the card's `url`.
pub fn handle(
    vault: &Vault,
    method: &str,
    target: &str,
    authorization: Option<&str>,
    body: &[u8],
    port: u16,
) -> HttpReply {
    let path = target.split('?').next().unwrap_or("");
    match (method, path) {
        ("GET", p) if CARD_PATHS.contains(&p) => HttpReply::json(200, agent_card(port)),
        ("POST", "/") => rpc(vault, authorization, body),
        ("GET", "/") | ("PUT", "/") | ("DELETE", "/") | ("PATCH", "/") => HttpReply::text(
            405,
            r#"{"error":"method not allowed: GET /.well-known/agent-card.json for the card, POST / for JSON-RPC message/send"}"#,
        ),
        _ => HttpReply::text(404, r#"{"error":"not found"}"#),
    }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

struct Request {
    method: String,
    target: String,
    authorization: Option<String>,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> Result<Request, HttpReply> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = find_bytes(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() >= MAX_HEAD {
            return Err(HttpReply::text(
                413,
                r#"{"error":"request headers too large"}"#,
            ));
        }
        match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(HttpReply::text(
                    400,
                    r#"{"error":"unexpected end of request"}"#,
                ))
            }
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(_) => {
                return Err(HttpReply::text(
                    400,
                    r#"{"error":"could not read request"}"#,
                ))
            }
        }
    };
    let head = std::str::from_utf8(&buf[..head_end])
        .map_err(|_| HttpReply::text(400, r#"{"error":"request headers are not UTF-8"}"#))?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let target = parts.next().unwrap_or_default().to_string();
    if method.is_empty() || !target.starts_with('/') {
        return Err(HttpReply::text(
            400,
            r#"{"error":"malformed request line"}"#,
        ));
    }
    let mut authorization = None;
    let mut length: Option<usize> = None;
    let mut header_count = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        header_count += 1;
        if header_count > 100 {
            return Err(HttpReply::text(
                413,
                r#"{"error":"too many request headers"}"#,
            ));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(HttpReply::text(
                400,
                r#"{"error":"malformed request header"}"#,
            ));
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "authorization" => authorization = Some(value.to_string()),
            "content-length" => {
                let n: usize = value
                    .parse()
                    .map_err(|_| HttpReply::text(400, r#"{"error":"invalid content-length"}"#))?;
                if n > MAX_BODY {
                    return Err(HttpReply::text(
                        413,
                        r#"{"error":"request body too large"}"#,
                    ));
                }
                length = Some(n);
            }
            _ => {}
        }
    }
    let length = length.unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    if body.len() > length {
        body.truncate(length);
    }
    while body.len() < length {
        let want = (length - body.len()).min(chunk.len());
        let n = stream
            .read(&mut chunk[..want])
            .map_err(|_| HttpReply::text(400, r#"{"error":"could not read request body"}"#))?;
        if n == 0 {
            return Err(HttpReply::text(
                400,
                r#"{"error":"request body ended early"}"#,
            ));
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok(Request {
        method,
        target,
        authorization,
        body,
    })
}

fn respond(stream: &mut TcpStream, reply: &HttpReply) {
    let reason = match reply.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n",
        reply.status,
        reason,
        reply.body.len()
    );
    if reply.status == 401 {
        head.push_str("WWW-Authenticate: Bearer\r\n");
    }
    if reply.status == 405 {
        head.push_str("Allow: GET, POST\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(reply.body.as_bytes());
    let _ = stream.flush();
}

fn serve_connection(mut stream: TcpStream, vault: &Vault, port: u16) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let reply = match read_request(&mut stream) {
        Ok(req) => handle(
            vault,
            &req.method,
            &req.target,
            req.authorization.as_deref(),
            &req.body,
            port,
        ),
        Err(reply) => reply,
    };
    respond(&mut stream, &reply);
}

/// Bind loopback on `port` (0 picks a free port) and serve on background threads.
/// Returns the bound port.
pub fn start(port: u16, vault: Vault) -> Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .map_err(|e| anyhow!("binding 127.0.0.1:{port}: {e}"))?;
    let bound = listener.local_addr()?.port();
    let vault = Arc::new(vault);
    std::thread::Builder::new()
        .name("a2a-hub".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let v = vault.clone();
                std::thread::spawn(move || serve_connection(stream, &v, bound));
            }
        })
        .map_err(|e| anyhow!("starting the A2A thread: {e}"))?;
    Ok(bound)
}

/// `agentos-studio --a2a-serve [--a2a-port N] [--vault <path>]`: serve in the foreground.
pub fn run_from_args(args: &[String]) -> i32 {
    let vault = Vault::new(crate::mcp_stdio::vault_from_args(args));
    let port = args
        .iter()
        .position(|a| a == PORT_FLAG)
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(DEFAULT_PORT);
    match start(port, vault.clone()) {
        Ok(bound) => {
            eprintln!(
                "AgentOS A2A server listening on http://127.0.0.1:{bound} - vault: {}",
                vault.root.display()
            );
            loop {
                std::thread::sleep(Duration::from_secs(3600));
            }
        }
        Err(e) => {
            eprintln!("A2A server did not start: {e:#}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scope {
        _dir: tempfile::TempDir,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for Scope {
        fn drop(&mut self) {
            crate::store::set_test_db(None);
            crate::memory_index::set_test_index_dir(None);
            crate::mcp_stdio::set_thread_caller(None);
        }
    }

    fn setup() -> (Scope, Vault) {
        let lock = crate::store::test_env_lock();
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path());
        vault.scaffold().unwrap();
        crate::store::set_test_db(Some(dir.path().join("studio.db")));
        crate::memory_index::set_test_index_dir(Some(dir.path().to_path_buf()));
        crate::store::open().unwrap();
        (
            Scope {
                _dir: dir,
                _lock: lock,
            },
            vault,
        )
    }

    fn http(port: u16, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut out = Vec::new();
        stream.read_to_end(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, body.to_string())
    }

    fn call(
        vault: &Vault,
        method: &str,
        target: &str,
        auth: Option<&str>,
        body: &str,
        port: u16,
    ) -> (u16, String) {
        let reply = handle(vault, method, target, auth, body.as_bytes(), port);
        (reply.status, reply.body)
    }

    fn post(vault: &Vault, port: u16, body: &str, auth: Option<&str>) -> (u16, Value) {
        let (status, text) = call(vault, "POST", "/", auth, body, port);
        let value = serde_json::from_str(&text).unwrap_or(Value::Null);
        (status, value)
    }

    fn send_body(skill: &str, args: Value) -> String {
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "message/send",
            "params": {"message": {
                "role": "user",
                "messageId": "m-1",
                "parts": [{"kind": "data", "data": {"skill": skill, "arguments": args}}]
            }}
        })
        .to_string()
    }

    #[test]
    fn start_binds_loopback_and_serves_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::new(dir.path());
        let port = start(0, vault).unwrap();
        assert!(port > 0);
        let (status, body) = http(
            port,
            "GET /.well-known/agent-card.json HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        );
        assert_eq!(status, 200, "{body}");
        let card: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(card["name"], SERVER_NAME);
        assert_eq!(card["url"], format!("http://127.0.0.1:{port}/"));
    }

    #[test]
    fn agent_card_advertises_only_read_only_goal_and_memory_skills() {
        let card = agent_card(DEFAULT_PORT);
        assert_eq!(card["name"], SERVER_NAME);
        assert_eq!(card["url"], format!("http://127.0.0.1:{DEFAULT_PORT}/"));
        assert_eq!(card["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(card["capabilities"]["streaming"], false);
        assert_eq!(card["capabilities"]["pushNotifications"], false);
        let skills: Vec<&str> = card["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["id"].as_str().unwrap())
            .collect();
        assert_eq!(skills, SKILLS.to_vec());
        for id in GOAL_SKILLS.iter().chain(MEMORY_SKILLS.iter()) {
            assert!(skills.contains(id), "card is missing {id}");
        }
        for s in card["skills"].as_array().unwrap() {
            let tags: Vec<&str> = s["tags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap())
                .collect();
            assert!(
                tags.contains(&"read-only"),
                "skill {} must be tagged read-only",
                s["id"]
            );
            assert!(!s["description"].as_str().unwrap().is_empty());
        }
        for denied in [
            "delegate_task",
            "claim_task",
            "complete_task",
            "close_task",
            "write_shared_memory",
            "remember",
            "handoff",
            "ask_agent",
        ] {
            assert!(
                !skills.contains(&denied),
                "{denied} must never be advertised"
            );
        }
        let text = card.to_string();
        assert!(!text.contains('\u{2014}') && !text.contains('\u{2013}'));
    }

    #[test]
    fn bearer_accepts_only_a_bearer_scheme_with_a_token() {
        assert_eq!(bearer(Some("Bearer abc123")), Some("abc123"));
        assert_eq!(bearer(Some("bearer   abc123 ")), Some("abc123"));
        assert_eq!(bearer(Some("Basic abc123")), None);
        assert_eq!(bearer(Some("Bearer   ")), None);
        assert_eq!(bearer(Some("abc123")), None);
        assert_eq!(bearer(None), None);
    }

    #[test]
    fn the_card_is_public_and_skill_calls_need_a_registered_token() {
        let (_scope, vault) = setup();
        let port = DEFAULT_PORT;
        let (status, body) = call(
            &vault,
            "GET",
            "/.well-known/agent-card.json",
            None,
            "",
            port,
        );
        assert_eq!(status, 200);
        let card: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(card["name"], SERVER_NAME);
        assert_eq!(card["url"], format!("http://127.0.0.1:{port}/"));
        assert_eq!(card["skills"].as_array().unwrap().len(), SKILLS.len());

        let (status, body) = call(&vault, "GET", "/", None, "", port);
        assert_eq!(status, 405, "{body}");
        let (status, _) = call(&vault, "GET", "/nope", None, "", port);
        assert_eq!(status, 404);

        let body = send_body("memory_stats", json!({}));
        let (status, _) = post(&vault, port, &body, None);
        assert_eq!(status, 401, "no token is refused");
        let (status, _) = post(&vault, port, &body, Some("Bearer not-a-real-token"));
        assert_eq!(status, 401, "an unknown token is refused");

        crate::hub_identity::store("qoder", "a2a-test-token").unwrap();
        let (status, reply) = post(&vault, port, &body, Some("Bearer a2a-test-token"));
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["id"], 7);
        let result = &reply["result"];
        assert_eq!(result["kind"], "message");
        assert_eq!(result["role"], "agent");
        assert!(result["messageId"].as_str().is_some_and(|s| !s.is_empty()));
        let data = &result["parts"][0]["data"];
        assert_eq!(result["parts"][0]["kind"], "data");
        assert_eq!(data["ok"], true, "{data}");
        assert!(data["data"]["by_kind"].is_object(), "{data}");
        assert!(data["data"]["last_quality"].is_object() || data["data"]["last_quality"].is_null());
    }

    #[test]
    fn message_send_dispatches_goal_and_memory_skills_and_refuses_the_rest() {
        let (_scope, vault) = setup();
        crate::hub_identity::store("qoder", "a2a-test-token").unwrap();
        let port = DEFAULT_PORT;
        let auth = Some("Bearer a2a-test-token");

        let (status, reply) = post(&vault, port, &send_body("studio_status", json!({})), auth);
        assert_eq!(status, 200, "{reply}");
        let data = &reply["result"]["parts"][0]["data"];
        assert_eq!(data["ok"], true, "{data}");
        assert!(data["data"].is_object(), "{data}");

        let (status, reply) = post(
            &vault,
            port,
            &send_body("list_goals", json!({"limit": 5})),
            auth,
        );
        assert_eq!(status, 200, "{reply}");
        let data = &reply["result"]["parts"][0]["data"];
        assert_eq!(data["ok"], true, "{data}");

        let (status, reply) = post(
            &vault,
            port,
            &send_body("list_goals", json!({"limit": 0})),
            auth,
        );
        assert_eq!(status, 200, "{reply}");
        let data = &reply["result"]["parts"][0]["data"];
        assert_eq!(data["ok"], false, "{data}");
        assert_eq!(data["error"]["code"], "INVALID_ARGUMENT");

        let text = json!({
            "jsonrpc": "2.0",
            "id": "txt",
            "method": "message/send",
            "params": {"message": {
                "role": "user",
                "messageId": "m-2",
                "parts": [{"kind": "text", "text": "list_notices {\"limit\": 1}"}]
            }}
        })
        .to_string();
        let (status, reply) = post(&vault, port, &text, auth);
        assert_eq!(status, 200, "{reply}");
        assert_eq!(reply["id"], "txt");
        assert_eq!(reply["result"]["parts"][0]["data"]["ok"], true);

        let (status, reply) = post(&vault, port, &send_body("remember", json!({})), auth);
        assert_eq!(status, 200);
        assert_eq!(reply["error"]["code"], -32602);
        let msg = reply["error"]["message"].as_str().unwrap();
        assert!(msg.contains("unknown skill 'remember'"), "{msg}");
        assert!(msg.contains("memory_stats"), "{msg}");

        let (status, _reply) = post(
            &vault,
            port,
            &send_body("list_goals", json!({"limit": 0})),
            None,
        );
        assert_eq!(status, 401, "validation never runs before the token check");

        let unknown_method =
            json!({"jsonrpc": "2.0", "id": 9, "method": "tasks/get", "params": {}});
        let (status, reply) = post(&vault, port, &unknown_method.to_string(), auth);
        assert_eq!(status, 200);
        assert_eq!(reply["error"]["code"], -32601);

        let (status, reply) = post(&vault, port, "not json", auth);
        assert_eq!(status, 200);
        assert_eq!(reply["error"]["code"], -32700);

        let (status, reply) = post(&vault, port, "[]", auth);
        assert_eq!(status, 200);
        assert_eq!(reply["error"]["code"], -32600);
    }

    #[test]
    fn dispatch_refuses_write_skills_and_reports_memory_tool_errors() {
        let (_scope, vault) = setup();
        let unknown = dispatch(
            &vault,
            "a2a-test-token",
            "qoder",
            "delegate_task",
            &json!({}),
        );
        assert_eq!(unknown["ok"], false);
        assert_eq!(unknown["error"]["code"], "UNKNOWN_SKILL");
        let recall = dispatch(&vault, "a2a-test-token", "qoder", "recall", &json!({}));
        assert_eq!(recall["ok"], false);
        assert_eq!(recall["error"]["code"], "TOOL_ERROR");
        assert!(crate::mcp_stdio::caller().agent.is_none());
    }
}
