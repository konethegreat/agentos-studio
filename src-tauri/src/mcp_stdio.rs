//! Native MCP server (`agentos-hub`) over stdio: newline-delimited JSON-RPC 2.0.
//!
//! Started with `agentos-studio --mcp-stdio [--vault <path>]`. Nothing but protocol
//! messages is ever written to stdout; diagnostics go to stderr.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::vault::{DelegateArgs, State, Task, Vault, AGENTS, PRIORITIES};

pub const SERVER_NAME: &str = "AgentOS-Hub";
const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const INSTRUCTIONS: &str = "Local-first Agent Bus and Shared Memory backed by an Obsidian vault. At session start call whoami (your identity comes from AGENTOS_HUB_TOKEN; you may write only as yourself), then fetch_pending_tasks(agent_name=<you>) and search_shared_memory(<topic>). Before starting work that may have been attempted before, call list_tasks (state and repo narrow it) to read what was completed there and why past attempts were cancelled. A claimed task older than a week is flagged stale=true: close what you abandon with close_task, and do not hold a claim you are not working. Close every task you claim with complete_task or close_task: a task left in progress tells the fleet work is still happening when it is not. Hand work to other agents with delegate_task instead of asking the user to copy prompts. Append to an existing memory note with write_shared_memory instead of creating a near-duplicate title, and supersede a note whose fact changed. Record architectural decisions with write_shared_memory.";

static CALLER: std::sync::OnceLock<crate::hub_identity::Caller> = std::sync::OnceLock::new();

thread_local! {
    static TEST_CALLER: std::cell::RefCell<Option<crate::hub_identity::Caller>> =
        const { std::cell::RefCell::new(None) };
}

/// Who this hub process serves: resolved once from `AGENTOS_HUB_TOKEN` at start-up.
pub fn caller() -> crate::hub_identity::Caller {
    if let Some(c) = TEST_CALLER.with(|t| t.borrow().clone()) {
        return c;
    }
    CALLER
        .get()
        .cloned()
        .unwrap_or_else(|| crate::hub_identity::Caller::unknown("hub started without an identity"))
}

/// Act as `caller` on this thread (tests; the process-wide caller is fixed at start-up).
pub fn set_thread_caller(c: Option<crate::hub_identity::Caller>) {
    TEST_CALLER.with(|t| *t.borrow_mut() = c);
}

/// Resolve the vault from `--vault <path>`, then `AGENTOS_VAULT`, then saved settings.
pub fn vault_from_args(args: &[String]) -> PathBuf {
    if let Some(i) = args.iter().position(|a| a == "--vault") {
        if let Some(p) = args.get(i + 1) {
            return PathBuf::from(p);
        }
    }
    if let Ok(p) = std::env::var("AGENTOS_VAULT") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    crate::settings::Settings::load().vault_path()
}

pub fn run_from_args(args: &[String]) -> i32 {
    let vault = Vault::new(vault_from_args(args));
    if args.iter().any(|a| a == "--check") {
        eprintln!("{SERVER_NAME} OK - vault: {}", vault.root.display());
        println!("{SERVER_NAME} OK - vault: {}", vault.root.display());
        return 0;
    }
    let me = crate::hub_identity::resolve(std::env::var(crate::hub_identity::ENV).ok().as_deref());
    // Never the token: only who it resolved to.
    match me.agent.as_deref() {
        Some(a) => eprintln!("{SERVER_NAME}: caller is {a}"),
        None => eprintln!(
            "{SERVER_NAME}: read-only caller ({})",
            me.reason.as_deref().unwrap_or("unknown")
        ),
    }
    let _ = CALLER.set(me);
    // Mission bookkeeping closes bus tasks in this vault from any thread of this process.
    crate::vault::set_live_root(vault.root.clone());
    eprintln!(
        "{SERVER_NAME} listening on stdio - vault: {}",
        vault.root.display()
    );
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_line(&vault, &line) {
            if writeln!(stdout, "{resp}")
                .and_then(|_| stdout.flush())
                .is_err()
            {
                break;
            }
        }
    }
    0
}

/// Handle one raw input line (single message or batch). Returns the serialized reply.
pub fn handle_line(vault: &Vault, line: &str) -> Option<String> {
    let parsed: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error(Value::Null, -32700, &format!("Parse error: {e}")).to_string())
        }
    };
    match parsed {
        Value::Array(items) => {
            let replies: Vec<Value> = items
                .into_iter()
                .filter_map(|m| handle_message(vault, m))
                .collect();
            if replies.is_empty() {
                None
            } else {
                Some(Value::Array(replies).to_string())
            }
        }
        msg => handle_message(vault, msg).map(|v| v.to_string()),
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn ok(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub fn handle_message(vault: &Vault, msg: Value) -> Option<Value> {
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let id = msg.get("id").cloned();
    let Some(id) = id else {
        return None; // notification (initialized, cancelled, ...): no reply
    };
    if method.is_empty() {
        return Some(error(id, -32600, "Invalid Request: missing method"));
    }
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    Some(match method.as_str() {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSIONS[1]);
            let version = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                PROTOCOL_VERSIONS[1]
            };
            ok(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
                    "instructions": INSTRUCTIONS
                }),
            )
        }
        "ping" => ok(id, json!({})),
        "tools/list" => match discovered_tools() {
            Ok(tools) => ok(id, json!({"tools": tools})),
            Err(_) => error(
                id,
                -32603,
                "Studio store or tool policies are unavailable; open Studio to check setup.",
            ),
        },
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !tool_definitions()
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == name)
            {
                return Some(error(id, -32602, "Unknown tool name"));
            }
            if crate::studio_read::TOOLS.contains(&name) {
                let token = std::env::var(crate::hub_identity::ENV).ok();
                let (content, is_error) = match crate::studio_read::execute(
                    name,
                    &args,
                    token.as_deref(),
                ) {
                    Ok(data) => (json!({"ok": true, "data": data}), false),
                    Err(error) => (
                        json!({"ok": false, "error": {"code": error.code, "message": error.message}}),
                        true,
                    ),
                };
                return Some(ok(
                    id,
                    json!({
                        "content": [{"type": "text", "text": content.to_string()}],
                        "structuredContent": content,
                        "isError": is_error
                    }),
                ));
            }
            match call_tool(vault, name, &args) {
                Ok(v) => ok(
                    id,
                    json!({
                        "content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}],
                        "isError": false
                    }),
                ),
                Err(e) => ok(
                    id,
                    json!({
                        "content": [{"type": "text", "text": format!("Error: {e:#}")}],
                        "isError": true
                    }),
                ),
            }
        }
        "resources/list" => ok(id, json!({"resources": []})),
        "prompts/list" => ok(id, json!({"prompts": []})),
        other => error(id, -32601, &format!("Method not found: {other}")),
    })
}

fn str_arg<'a>(args: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("missing required string argument '{key}'"))
}

/// How long a claim may sit before every agent sees it flagged as stale.
const STALE_AFTER_DAYS: i64 = 7;

/// The timestamp that says when a task entered its current state.
fn task_when(t: &Task) -> &str {
    t.completed_at
        .as_deref()
        .or(t.cancelled_at.as_deref())
        .or(t.claimed_at.as_deref())
        .unwrap_or(&t.timestamp)
}

fn task_by(t: &Task) -> &str {
    t.completed_by
        .as_deref()
        .or(t.cancelled_by.as_deref())
        .or(t.claimed_by.as_deref())
        .unwrap_or("")
}

/// A claim is stale when it has been in progress for more than a week and no one closed it.
/// Pending tasks are nobody's responsibility yet, so they are never stale.
fn is_stale_claim(t: &Task, now: i64) -> bool {
    if t.state != State::InProgress {
        return false;
    }
    let Some(at) = t.claimed_at.as_deref() else {
        return false;
    };
    match chrono::DateTime::parse_from_rfc3339(at) {
        Ok(d) => now.saturating_sub(d.timestamp()) > STALE_AFTER_DAYS * 86_400,
        Err(_) => false,
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}...", s.chars().take(n).collect::<String>())
    } else {
        s.to_string()
    }
}

/// The completion summary when the task delivered, else its last activity line.
fn task_summary(t: &Task) -> String {
    if let Some(pos) = t.body.find("## Completion summary") {
        let tail = &t.body[pos + "## Completion summary".len()..];
        let mut flat = String::new();
        for line in tail.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('>') {
                continue;
            }
            if !flat.is_empty() {
                flat.push(' ');
            }
            flat.push_str(line);
        }
        if !flat.is_empty() {
            return clip(&flat, 400);
        }
    }
    let last = t
        .body
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with("- "));
    match last {
        Some(l) => clip(l.trim_start().trim_start_matches("- ").trim(), 280),
        None => String::new(),
    }
}

fn list_tasks(vault: &Vault, args: &Value) -> anyhow::Result<Value> {
    let state = args
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or("all")
        .to_lowercase();
    let states: Vec<State> = match state.as_str() {
        "all" => State::ALL.to_vec(),
        "completed" => vec![State::Completed],
        "cancelled" | "canceled" => vec![State::Cancelled],
        "open" => vec![State::Pending, State::InProgress],
        "pending" => vec![State::Pending],
        "in_progress" | "inprogress" => vec![State::InProgress],
        other => anyhow::bail!(
            "unknown state '{other}'; use all, completed, cancelled, open, pending or in_progress"
        ),
    };
    let board = vault.board();
    let mut tasks: Vec<Task> = Vec::new();
    for s in &states {
        let mut part = match s {
            State::Pending => board.pending.clone(),
            State::InProgress => board.in_progress.clone(),
            State::Completed => board.completed.clone(),
            State::Cancelled => board.cancelled.clone(),
        };
        tasks.append(&mut part);
    }
    if let Some(repo) = args.get("repo").and_then(Value::as_str) {
        let repo = repo.trim().to_lowercase();
        if !repo.is_empty() {
            tasks.retain(|t| t.project.to_lowercase().contains(&repo));
        }
    }
    if let Some(q) = args.get("q").and_then(Value::as_str) {
        let q = q.trim().to_lowercase();
        if !q.is_empty() {
            tasks.retain(|t| {
                t.title.to_lowercase().contains(&q) || t.body.to_lowercase().contains(&q)
            });
        }
    }
    if let Some(since) = args.get("since").and_then(Value::as_str) {
        let since = since.trim();
        if since.chars().count() < 10 {
            anyhow::bail!("since must start with a date, YYYY-MM-DD");
        }
        // RFC3339 timestamps sort correctly against a date prefix.
        tasks.retain(|t| task_when(t) >= since);
    }
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(20)
        .clamp(1, 100) as usize;
    tasks.sort_by(|a, b| task_when(b).cmp(task_when(a)).then(b.id.cmp(&a.id)));
    let now = chrono::Utc::now().timestamp();
    let out: Vec<Value> = tasks
        .iter()
        .take(limit)
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "state": t.state.status(),
                "project": t.project,
                "priority": t.priority,
                "when": task_when(t),
                "by": task_by(t),
                "summary": task_summary(t),
                "stale": is_stale_claim(t, now),
            })
        })
        .collect();
    Ok(Value::Array(out))
}

/// The project a hub session declares, when the launcher set `AGENTOS_REPO`.
fn repo_env() -> Option<String> {
    std::env::var(crate::permissions::REPO_ENV)
        .ok()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
}

fn discovered_tools() -> anyhow::Result<Vec<Value>> {
    let mut c = crate::store::open_existing_read_only()?;
    let tx = c.transaction()?;
    let token = std::env::var(crate::hub_identity::ENV).ok();
    let verified = crate::hub_identity::agent_for_in(&tx, token.as_deref().unwrap_or(""))?;
    let legacy = caller();
    let repo = repo_env();
    let mut tools = Vec::new();
    for tool in tool_definitions().as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        if crate::studio_read::TOOLS.contains(&name) {
            let Some(agent) = verified.as_deref() else {
                continue;
            };
            let policy = crate::permissions::decide_scoped_checked_in(
                &tx,
                "agentos-hub",
                name,
                Some(agent),
                None,
            )?;
            // Record-level repo overrides cannot be decided during catalog discovery.
            if name != "studio_status" || policy != "deny" {
                tools.push(tool.clone());
            }
        } else if crate::permissions::decide_scoped_checked_in(
            &tx,
            "agentos-hub",
            name,
            legacy.agent.as_deref(),
            repo.as_deref(),
        )? != "deny"
        {
            tools.push(tool.clone());
        }
    }
    tx.commit()?;
    Ok(tools)
}

pub fn call_tool(vault: &Vault, name: &str, args: &Value) -> anyhow::Result<Value> {
    if crate::studio_read::TOOLS.contains(&name) {
        let token = std::env::var(crate::hub_identity::ENV).ok();
        return crate::studio_read::execute(name, args, token.as_deref()).map_err(Into::into);
    }
    // Tool policy is enforced here, not in the UI, so no client can route around it. The scoped
    // check covers repo and agent overrides and falls back to the global policy.
    let me = caller();
    let repo = repo_env();
    if let Err(msg) =
        crate::permissions::check_scoped(me.agent.as_deref(), repo.as_deref(), "agentos-hub", name)
    {
        // Surface the refusal in the attention centre so a blocked agent is visible in the app
        // instead of only in a tool result the owner never sees.
        let who = me.agent.as_deref().unwrap_or("unknown agent");
        crate::notices::record_event(
            &format!("tool.{who}.{name}"),
            "denied",
            &format!("{who} was blocked from {name}"),
            &msg,
            "safety",
            repo.as_deref(),
        );
        anyhow::bail!("{msg}");
    }
    // Identity: who may write, and only as themselves.
    let claimed = match name {
        "claim_task" | "complete_task" | "close_task" => {
            args.get("agent_name").and_then(Value::as_str)
        }
        "delegate_task" => args.get("creator").and_then(Value::as_str),
        "remember" | "write_shared_memory" => args.get("agent").and_then(Value::as_str),
        _ => None,
    };
    crate::hub_identity::check(&me, name, claimed)?;
    // Memory written without an agent name is attributed to the caller.
    let mut args = args.clone();
    if matches!(name, "remember" | "write_shared_memory") && args.get("agent").is_none() {
        if let (Some(a), Some(obj)) = (me.agent.as_deref(), args.as_object_mut()) {
            obj.insert("agent".into(), json!(a));
        }
    }
    let args = &args;
    match name {
        "whoami" => Ok(json!({
            "agent": me.agent,
            "verified": me.agent.is_some(),
            "read_only": me.agent.is_none(),
            "reason": me.reason,
            "read_tools": crate::hub_identity::READ_ONLY_TOOLS,
        })),
        "delegate_task" => {
            let a: DelegateArgs = serde_json::from_value(args.clone())
                .map_err(|e| anyhow::anyhow!("invalid delegate_task arguments: {e}"))?;
            if args.get("creator").and_then(Value::as_str).is_none() {
                anyhow::bail!("missing required string argument 'creator'");
            }
            vault.delegate_task(a)
        }
        "fetch_pending_tasks" => {
            let agent = args
                .get("agent_name")
                .and_then(Value::as_str)
                .unwrap_or("all");
            let now = chrono::Utc::now().timestamp();
            let mut out = Vec::new();
            for t in &vault.fetch_pending_tasks(agent)? {
                let mut v = serde_json::to_value(t)?;
                if let Some(o) = v.as_object_mut() {
                    o.insert("stale".into(), json!(is_stale_claim(t, now)));
                }
                out.push(v);
            }
            let include_blocked = args
                .get("include_blocked")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !include_blocked {
                return Ok(Value::Array(out));
            }
            let mut blocked = Vec::new();
            for b in vault.blocked_pending_tasks(agent)? {
                let mut v = serde_json::to_value(&b)?;
                if let Some(o) = v.as_object_mut() {
                    o.insert("stale".into(), json!(is_stale_claim(&b.task, now)));
                }
                blocked.push(v);
            }
            Ok(json!({"tasks": out, "blocked_by": blocked}))
        }
        "list_tasks" => list_tasks(vault, args),
        "claim_task" => Ok(json!(
            vault.claim_task(str_arg(args, "task_id")?, str_arg(args, "agent_name")?)?
        )),
        "complete_task" => Ok(json!(vault.complete_task(
            str_arg(args, "task_id")?,
            str_arg(args, "agent_name")?,
            str_arg(args, "summary_of_work")?
        )?)),
        "close_task" => {
            let outcome = match str_arg(args, "outcome")?.to_lowercase().as_str() {
                "completed" | "complete" => crate::vault::Close::Completed,
                "cancelled" | "canceled" | "dropped" => crate::vault::Close::Cancelled,
                other => anyhow::bail!("unknown outcome '{other}'; use completed or cancelled"),
            };
            Ok(json!(vault.close_task(
                str_arg(args, "task_id")?,
                str_arg(args, "agent_name")?,
                outcome,
                str_arg(args, "reason")?
            )?))
        }
        "write_shared_memory" => {
            let category = args
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or("architecture");
            let meta = crate::vault::MemMeta {
                kind: Some(crate::vault::MemKind::parse(
                    args.get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("decision"),
                )),
                supersedes: args
                    .get("supersedes")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                source_session: args
                    .get("source_session")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                agent: args
                    .get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                repo: args.get("repo").and_then(Value::as_str).map(str::to_string),
            };
            Ok(json!(vault.write_typed_memory(
                str_arg(args, "topic")?,
                str_arg(args, "content")?,
                category,
                &meta
            )?))
        }
        "search_shared_memory" => Ok(serde_json::to_value(
            vault.search_shared_memory(str_arg(args, "query")?)?,
        )?),
        "recall" => {
            let k = args.get("k").and_then(Value::as_u64).unwrap_or(8) as usize;
            let max_tokens = args
                .get("max_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(1500) as usize;
            let repo = args.get("repo").and_then(Value::as_str);
            Ok(serde_json::to_value(crate::memory_index::recall(
                vault,
                str_arg(args, "query")?,
                repo,
                k,
                max_tokens,
            )?)?)
        }
        "memory_stats" => Ok(serde_json::to_value(crate::memory_quality::stats(vault))?),
        "remember" => {
            let kind = args
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("missing required string argument 'type'"))?;
            let meta = crate::vault::MemMeta {
                kind: Some(crate::vault::MemKind::parse(kind)),
                supersedes: args
                    .get("supersedes")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                source_session: args
                    .get("source_session")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                agent: args
                    .get("agent")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                repo: args.get("repo").and_then(Value::as_str).map(str::to_string),
            };
            Ok(json!(vault.write_typed_memory(
                str_arg(args, "topic")?,
                str_arg(args, "content")?,
                args.get("category")
                    .and_then(Value::as_str)
                    .unwrap_or("architecture"),
                &meta
            )?))
        }
        "project_brief" => Ok(json!(vault.project_brief(str_arg(args, "repo")?)?)),
        "ask_agent" => {
            let from = me
                .agent
                .clone()
                .ok_or_else(|| anyhow::anyhow!("ask_agent needs a verified caller"))?;
            Ok(serde_json::to_value(crate::ask::ask(
                &from,
                str_arg(args, "to")?,
                str_arg(args, "question")?,
                args.get("context").and_then(Value::as_str).unwrap_or(""),
                args.get("mission_id").and_then(Value::as_str),
                args.get("timeout").and_then(Value::as_u64),
            )?)?)
        }
        "handoff" => {
            let from = me
                .agent
                .clone()
                .ok_or_else(|| anyhow::anyhow!("handoff needs a verified caller"))?;
            let list = |k: &str| -> Vec<String> {
                args.get(k)
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let req = crate::handoff::Request {
                to: str_arg(args, "to")?.to_string(),
                mission_id: str_arg(args, "mission_id")?.to_string(),
                summary: str_arg(args, "summary")?.to_string(),
                next_step: str_arg(args, "next_step")?.to_string(),
                files: list("files"),
                questions: list("questions"),
            };
            crate::handoff::handoff(vault, &from, &req)
        }
        "agents" => {
            let refresh = args
                .get("refresh")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut cards = crate::agents::cards(refresh);
            if let Some(name) = args.get("name").and_then(Value::as_str) {
                let name = crate::vault::norm_agent(name).unwrap_or_else(|_| name.to_lowercase());
                cards.retain(|c| c.name == name);
            }
            Ok(serde_json::to_value(cards)?)
        }
        "search_public_apis" => {
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(10) as usize;
            Ok(serde_json::to_value(crate::public_apis::search(
                args.get("query").and_then(Value::as_str).unwrap_or(""),
                args.get("category").and_then(Value::as_str),
                limit,
            )?)?)
        }
        "list_programs" => {
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50) as usize;
            let mut out = Vec::new();
            for p in crate::programs::list(limit)? {
                out.push(crate::programs::view(&p.id)?);
            }
            Ok(serde_json::to_value(out)?)
        }
        "get_program" => Ok(serde_json::to_value(crate::programs::view(str_arg(
            args,
            "program_id",
        )?)?)?),
        "program_remember" => {
            let me_agent = me
                .agent
                .clone()
                .ok_or_else(|| anyhow::anyhow!("program_remember needs a verified caller"))?;
            let id = crate::programs::remember(
                str_arg(args, "program_id")?,
                args.get("kind").and_then(Value::as_str).unwrap_or("note"),
                str_arg(args, "title")?,
                args.get("body").and_then(Value::as_str).unwrap_or(""),
                &me_agent,
                args.get("thread_id").and_then(Value::as_str).unwrap_or(""),
            )?;
            Ok(json!({"id": id}))
        }
        "program_export" => Ok(json!({
            "path": crate::programs::export(vault, str_arg(args, "program_id")?)?
        })),
        other => anyhow::bail!("Unknown tool '{other}'"),
    }
}

fn studio_tool_definitions() -> Vec<Value> {
    let identifier = json!({"type": "string", "minLength": 1, "maxLength": 256});
    let optional_identifier = json!({"type": ["string", "null"], "minLength": 1, "maxLength": 256});
    let output = json!({
        "type": "object",
        "oneOf": [
            {"type": "object", "properties": {"ok": {"const": true}, "data": {"type": "object"}}, "required": ["ok", "data"], "additionalProperties": false},
            {"type": "object", "properties": {"ok": {"const": false}, "error": {
                "type": "object", "properties": {
                    "code": {"enum": ["INVALID_ARGUMENT", "NOT_FOUND", "FORBIDDEN", "APPROVAL_REQUIRED", "STORE_UNAVAILABLE"]},
                    "message": {"type": "string"}
                }, "required": ["code", "message"], "additionalProperties": false
            }}, "required": ["ok", "error"], "additionalProperties": false}
        ]
    });
    crate::studio_read::TOOLS.into_iter().map(|name| {
        let (description, properties, required) = match name {
            "studio_status" => ("Read the server version, schema, verified identity and persisted fleet pause state. GUI and worker liveness are not available from this process.", json!({}), json!([])),
            "get_goal" => ("Read one authorized goal with checks and linked mission IDs. Every repository in the goal, checks and linked missions must allow this read.", json!({"id": identifier}), json!(["id"])),
            "get_mission" => ("Read one authorized mission, including kind and parent goal ID. Its repository and all parent goal repositories must allow this read.", json!({"id": identifier}), json!(["id"])),
            _ => {
                let mut properties = json!({
                    "limit": {"type": ["integer", "null"], "minimum": 1, "maximum": 100, "default": 25},
                    "cursor": {"type": ["string", "null"], "maxLength": 4096, "description": "Use next_cursor from the preceding page with the same tool, caller and filters."},
                    "repo": optional_identifier
                });
                if name != "list_notices" {
                    let mut statuses = if name == "list_goals" { json!(crate::goals::STATUSES) } else { json!(crate::missions::STATUSES) };
                    statuses.as_array_mut().unwrap().push(Value::Null);
                    properties["status"] = json!({"enum": statuses});
                }
                if name == "list_missions" { properties["goal_id"] = optional_identifier.clone(); }
                let description = match name {
                    "list_goals" => "Page authorized goal summaries, newest first. Denied or approval-required records are omitted. Narrow filters if the bounded scan cannot finish.",
                    "list_missions" => "Page authorized mission summaries, newest first. Denied or approval-required records are omitted. Filter by repo, status or parent goal.",
                    _ => "Page repository-attributed notices with source IDs. Open work remains visible beyond seven days; finished work uses an anchored seven-day window. Excludes global provider alerts and owner unread state."
                };
                (description, properties, json!([]))
            }
        };
        json!({
            "name": name,
            "description": format!("{description} Requires a registered AGENTOS_HUB_TOKEN revalidated on every call. Reads an existing store without writes or runtime commands; text redaction is best-effort."),
            "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
            "outputSchema": output,
            "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        })
    }).collect()
}

pub fn tool_definitions() -> Value {
    let agents: Vec<&str> = AGENTS.to_vec();
    let prios: Vec<&str> = PRIORITIES.to_vec();
    let mut tools = json!([
        {
            "name": "delegate_task",
            "description": "Create a new task on the Agent Bus and hand it to another agent. Writes a Markdown file with YAML frontmatter to 02_Agent_Bus/Pending/. Use this instead of asking the user to copy a prompt into another tool. hermes = CLI/DevOps/Notion sync; qoder/antigravity/claude-code = coding; human = credentials and approvals.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "Short, imperative task title."},
                    "assigned_to": {"type": "string", "enum": agents, "description": "Agent that should do the work."},
                    "creator": {"type": "string", "description": "Name of the agent or human creating the task."},
                    "project": {"type": "string", "description": "Project name (ideally matches a note in 01_Projects)."},
                    "context_files": {"type": "array", "items": {"type": "string"}, "description": "Vault-relative or absolute paths the assignee should read."},
                    "instructions": {"type": "string", "description": "Full, self-contained instructions and acceptance criteria."},
                    "priority": {"type": "string", "enum": prios, "default": "high"},
                    "depends_on": {"type": "array", "items": {"type": "string"}, "description": "Task ids (e.g. TASK-001) that must be completed or cancelled before this task is fetched or can be claimed. Unknown ids and cycles are rejected."}
                },
                "required": ["title", "assigned_to", "creator", "project", "context_files", "instructions"]
            }
        },
        {
            "name": "fetch_pending_tasks",
            "description": "List open ready tasks (Pending + In_Progress whose dependencies are complete) on the Agent Bus. Call this at the start of every session with your own agent name. Tasks you will not do belong in Pending; a started task you cannot finish must be closed as cancelled with a reason, not left in progress. stale=true marks a claim that has sat in progress for over a week with no close. Pass include_blocked=true for an object {tasks, blocked_by}: blocked_by lists hidden tasks with the unfinished dependency ids that hold them. Without include_blocked the result is the plain task array.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent_name": {"type": "string", "default": "all", "description": "hermes | claude-code | qoder | antigravity | human, or all."},
                    "include_blocked": {"type": "boolean", "default": false, "description": "Return {tasks, blocked_by} with waiting tasks and their unfinished dependencies."}
                }
            }
        },
        {
            "name": "claim_task",
            "description": "Claim a pending task: move it Pending/ -> In_Progress/ and mark it in_progress. A task with unfinished depends_on tasks is refused until they are completed or cancelled.",
            "inputSchema": {
                "type": "object",
                "properties": {"task_id": {"type": "string", "description": "e.g. TASK-001"}, "agent_name": {"type": "string", "enum": agents}},
                "required": ["task_id", "agent_name"]
            }
        },
        {
            "name": "complete_task",
            "description": "Complete a task: move it In_Progress/ -> Completed/, append the summary, refresh DASHBOARD.md, and report any waiting tasks that became ready (unblocked: ...).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": {"type": "string"},
                    "agent_name": {"type": "string", "enum": agents},
                    "summary_of_work": {"type": "string", "description": "What was done, files changed, PR URL, verification, follow-ups."}
                },
                "required": ["task_id", "agent_name", "summary_of_work"]
            }
        },
        {
            "name": "close_task",
            "description": "Close a task you own without leaving it open. outcome=completed records delivered work in Completed/; outcome=cancelled moves it In_Progress/ -> Cancelled/ with a reason, for an attempt that was stopped, failed or replaced. Use this at the end of every task you claim: a task that stays in progress tells the fleet work is still happening when it is not.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task_id": {"type": "string", "description": "e.g. TASK-042"},
                    "agent_name": {"type": "string", "enum": agents},
                    "outcome": {"type": "string", "enum": ["completed", "cancelled"]},
                    "reason": {"type": "string", "description": "Required. What happened: the PR that landed, or why the attempt ended."}
                },
                "required": ["task_id", "agent_name", "outcome", "reason"]
            }
        },
        {
            "name": "list_tasks",
            "description": "Read task history across the four states, newest first, to see what was already done, delivered or stopped on a repository and why. Use it before starting work that may have been attempted before: state=completed and state=cancelled with repo narrow it to one project. summary is the completion summary or the closing reason; stale=true marks an abandoned claim.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "state": {"type": "string", "enum": ["all", "completed", "cancelled", "open", "pending", "in_progress"], "default": "all", "description": "all, completed, cancelled, open (pending + in progress), pending or in_progress."},
                    "repo": {"type": "string", "description": "Case-insensitive match on the task's project."},
                    "q": {"type": "string", "description": "Case-insensitive match on the title or body."},
                    "since": {"type": "string", "description": "Only tasks whose current-state time is on or after this date, YYYY-MM-DD."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 20}
                },
                "required": []
            }
        },
        {
            "name": "write_shared_memory",
            "description": "Create or append a structured note in 03_Memory/ and log it in DECISION_LOG.md. Use for architectural decisions, conventions and gotchas. Reuse the existing topic so the note grows by a section; do not retitle the same topic, which splinters the vault into near-duplicates.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": {"type": "string", "description": "Note title; becomes 03_Memory/<Topic>.md"},
                    "content": {"type": "string", "description": "Markdown content for a new dated section."},
                    "category": {"type": "string", "default": "architecture"},
                    "type": {"type": "string", "enum": ["decision", "fact", "convention", "episode", "gotcha"], "default": "decision", "description": "Only decision is appended to DECISION_LOG.md."},
                    "supersedes": {"type": "string"},
                    "source_session": {"type": "string"},
                    "agent": {"type": "string"},
                    "repo": {"type": "string"}
                },
                "required": ["topic", "content"]
            }
        },
        {
            "name": "recall",
            "description": "Ranked recall across the vault: bm25 plus recency and wikilink in-degree, superseded notes last. Matched terms are marked **like this** in the snippet and listed in matched; duplicate paragraphs collapse to the best note; note aliases expand the query. Call this at the start of a task instead of reading every note. Returns chunks with path and line so you can open the exact source.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "What you are trying to remember."},
                    "repo": {"type": "string", "description": "Optional repository name to bias ranking toward its notes."},
                    "k": {"type": "integer", "default": 8, "description": "Maximum chunks to return."},
                    "max_tokens": {"type": "integer", "default": 1500, "description": "Approximate token budget for the returned text."}
                },
                "required": ["query"]
            }
        },
        {
            "name": "memory_stats",
            "description": "Vault memory health at a glance: counts of notes by kind, status and category, superseded notes, connected near-duplicate groups among active notes, stale references and the report of the last recorded quality run.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "remember",
            "description": "Write a typed memory note. type=decision is the only one appended to DECISION_LOG.md; fact, convention, episode and gotcha stay in their own note. Use supersedes to replace an outdated note, which marks the old one superseded instead of deleting it. Reuse the existing topic to append a section rather than creating a near-duplicate title.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "type": {"type": "string", "enum": ["decision", "fact", "convention", "episode", "gotcha"]},
                    "topic": {"type": "string", "description": "Note title; becomes 03_Memory/<Topic>.md"},
                    "content": {"type": "string", "description": "Markdown content for a new dated section."},
                    "supersedes": {"type": "string", "description": "Topic of the note this replaces."},
                    "category": {"type": "string", "default": "architecture"},
                    "source_session": {"type": "string"},
                    "agent": {"type": "string"},
                    "repo": {"type": "string"}
                },
                "required": ["type", "topic", "content"]
            }
        },
        {
            "name": "project_brief",
            "description": "One page for a repository: purpose, stack, commands, open bus tasks, the last five decisions and known gotchas. Call this at task start, then recall for anything specific.",
            "inputSchema": {
                "type": "object",
                "properties": {"repo": {"type": "string", "description": "Repository or project name, for example agentos-studio."}},
                "required": ["repo"]
            }
        },
        {
            "name": "search_public_apis",
            "description": "Search the cached public-apis catalog (the github.com/public-apis list of free APIs) by name, description or category. Returns each API's link, auth and CORS so you can pick one without browsing the repository. Studio fetches and caches the catalog; if it has never been fetched, the error says how.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "Words to match against the API name, description or category."},
                    "category": {"type": "string", "description": "Optional exact category, for example Animals."},
                    "limit": {"type": "integer", "default": 10, "description": "Maximum results, 1 to 50."}
                }
            }
        },
        {
            "name": "ask_agent",
            "description": "Ask another agent a question and get its answer back, without the owner copying anything. AgentOS Studio runs one short headless turn on the target (hermes chat, claude -p, agy or qodercli) in the mission's worktree when mission_id is given, and returns its final answer. Use it for a step another agent is better placed to do (Claude Code asks Hermes for a Notion or CLI fact; Hermes asks Claude Code, Antigravity or Qoder for a review comment). The asked agent may read but not edit, and cannot ask onward while it answers. Every ask and answer is logged on the mission. Qoder is asked when qodercli (or QODER_CLI_BIN) is installed and refused otherwise.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "to": {"type": "string", "enum": ["hermes", "claude-code", "antigravity", "qoder"], "description": "Agent to ask."},
                    "question": {"type": "string", "description": "The question, self-contained."},
                    "context": {"type": "string", "description": "Anything the target needs that is not in the repository or shared memory."},
                    "mission_id": {"type": "string", "description": "The mission this is about; the answer is logged on it and the target reads its worktree."},
                    "timeout": {"type": "integer", "default": 120, "description": "Seconds to wait, 10 to 600."}
                },
                "required": ["to", "question"]
            }
        },
        {
            "name": "handoff",
            "description": "Hand the running mission you hold to another agent, so it continues without starting cold. AgentOS Studio builds the packet (project brief, goal and acceptance criteria, the diff so far in the mission worktree, failing PR checks, relevant recall) around your summary, next step, files and questions, gives it to the receiver as a new bus task in the same worktree (headless receivers start within seconds), moves the mission to them and closes your task. After a handoff, stop: do not call complete_task. Check agents first to pick a receiver that is ready.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "to": {"type": "string", "enum": ["hermes", "claude-code", "qoder", "antigravity"], "description": "Agent that continues the mission."},
                    "mission_id": {"type": "string", "description": "e.g. M-012 (the Mission line of your task)."},
                    "summary": {"type": "string", "description": "What you did and what state the work is in."},
                    "next_step": {"type": "string", "description": "The concrete next thing the receiver should do."},
                    "files": {"type": "array", "items": {"type": "string"}, "description": "Files the receiver should read first."},
                    "questions": {"type": "array", "items": {"type": "string"}, "description": "Open questions the receiver must settle."}
                },
                "required": ["to", "mission_id", "summary", "next_step"]
            }
        },
        {
            "name": "agents",
            "description": "The agent registry: one card per agent (hermes, claude-code, antigravity, qoder) with how it starts (a headless command, or IDE only when no CLI is installed), strengths, tools, cost model (flat, metered, local), live quota headroom from hermes usage, measured mission outcomes and health. Read it before handing work or a question to another agent.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "Only this agent's card."},
                    "refresh": {"type": "boolean", "default": false, "description": "Read quota again instead of the five minute cache."}
                }
            }
        },
        {
            "name": "whoami",
            "description": "Which agent this hub session belongs to, from the AGENTOS_HUB_TOKEN AgentOS Studio put in your agentos-hub entry. A verified agent may claim, complete, delegate and remember as itself only; an unverified caller is read-only (fetch_pending_tasks, list_tasks, search_shared_memory, recall, project_brief, list_programs, get_program, whoami).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "list_programs",
            "description": "Programs split one large job into parallel threads that run in their own worktrees. Returns each program with its threads, PR links and shared memory.",
            "inputSchema": {
                "type": "object",
                "properties": {"limit": {"type": "integer", "description": "Newest N programs, default 50."}}
            }
        },
        {
            "name": "get_program",
            "description": "One program by id (P-001 and so on): brief, status, threads, shared memory ledger and the goal behind it.",
            "inputSchema": {
                "type": "object",
                "properties": {"program_id": {"type": "string", "description": "Program id such as P-001."}},
                "required": ["program_id"]
            }
        },
        {
            "name": "program_remember",
            "description": "Add a shared memory entry (brief, decision, finding, gotcha, result or note) that every thread of the program reads in its prompt. Written as the verified caller.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "program_id": {"type": "string", "description": "Program id such as P-001."},
                    "kind": {"type": "string", "enum": ["brief", "decision", "finding", "gotcha", "result", "note"]},
                    "title": {"type": "string", "description": "One line title."},
                    "body": {"type": "string", "description": "Detail for the other threads."},
                    "thread_id": {"type": "string", "description": "Mission id of your thread, so it is not fed back to you."}
                },
                "required": ["program_id", "title"]
            }
        },
        {
            "name": "program_export",
            "description": "Write a Markdown export of one program to 01_Projects/Programs/Exports/ and return its vault path.",
            "inputSchema": {
                "type": "object",
                "properties": {"program_id": {"type": "string", "description": "Program id such as P-001."}},
                "required": ["program_id"]
            }
        },
        {
            "name": "search_shared_memory",
            "description": "Keyword search across all .md files in 01_Projects/ and 03_Memory/. Returns paths, scores and matching snippets.",
            "inputSchema": {
                "type": "object",
                "properties": {"query": {"type": "string", "description": "One or more keywords."}},
                "required": ["query"]
            }
        }
    ]);
    tools
        .as_array_mut()
        .unwrap()
        .extend(studio_tool_definitions());
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestScope {
        token: Option<std::ffi::OsString>,
        repo: Option<std::ffi::OsString>,
        _directory: tempfile::TempDir,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl Drop for TestScope {
        fn drop(&mut self) {
            crate::store::set_test_db(None);
            crate::memory_index::set_test_index_dir(None);
            set_thread_caller(None);
            match &self.token {
                Some(token) => std::env::set_var(crate::hub_identity::ENV, token),
                None => std::env::remove_var(crate::hub_identity::ENV),
            }
            match &self.repo {
                Some(repo) => std::env::set_var(crate::permissions::REPO_ENV, repo),
                None => std::env::remove_var(crate::permissions::REPO_ENV),
            }
        }
    }

    fn vault() -> (TestScope, Vault) {
        let lock = crate::store::test_env_lock();
        let d = tempfile::tempdir().unwrap();
        let v = Vault::new(d.path());
        v.scaffold().unwrap();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        crate::memory_index::set_test_index_dir(Some(d.path().to_path_buf()));
        let token = std::env::var_os(crate::hub_identity::ENV);
        let repo = std::env::var_os(crate::permissions::REPO_ENV);
        std::env::remove_var(crate::hub_identity::ENV);
        std::env::remove_var(crate::permissions::REPO_ENV);
        (
            TestScope {
                token,
                repo,
                _directory: d,
                _lock: lock,
            },
            v,
        )
    }

    fn call(v: &Vault, id: u64, method: &str, params: Value) -> Value {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        serde_json::from_str(&handle_line(v, &msg.to_string()).unwrap()).unwrap()
    }

    fn register_test_token(agent: &str, token: &str) {
        use sha2::{Digest, Sha256};
        let c = crate::store::open().unwrap();
        crate::store::kv_set(
            &c,
            &format!("hub.token.{agent}"),
            &Sha256::digest(token.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
        )
        .unwrap();
        std::env::set_var(crate::hub_identity::ENV, token);
        set_thread_caller(Some(crate::hub_identity::Caller::known(agent)));
    }

    #[test]
    fn studio_tools_offer_strict_inputs_and_structured_output_contracts() {
        let (_scope, v) = vault();
        register_test_token("qoder", "isolated-test-token");
        let listed = call(&v, 100, "tools/list", json!({}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        for name in [
            "studio_status",
            "list_goals",
            "get_goal",
            "list_missions",
            "get_mission",
            "list_notices",
        ] {
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("missing Studio tool {name}"));
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
            assert_eq!(tool["outputSchema"]["type"], "object");
            assert_eq!(tool["annotations"]["readOnlyHint"], true);
            assert_eq!(tool["annotations"]["openWorldHint"], false);
        }
        let r = call(
            &v,
            101,
            "tools/call",
            json!({"name":"studio_status","arguments":{}}),
        );
        assert_eq!(r["result"]["isError"], false);
        let structured = &r["result"]["structuredContent"];
        assert_eq!(structured["ok"], true);
        assert!(structured["data"].is_object());
        let text: Value =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(&text, structured);
    }

    #[test]
    fn studio_errors_are_structured_and_cached_identity_cannot_bypass_token_checks() {
        let (_scope, v) = vault();
        register_test_token("qoder", "isolated-test-token");
        let bad = call(
            &v,
            102,
            "tools/call",
            json!({"name":"list_goals","arguments":{"limit":0}}),
        );
        assert_eq!(bad["result"]["isError"], true);
        assert_eq!(
            bad["result"]["structuredContent"]["error"]["code"],
            "INVALID_ARGUMENT"
        );
        crate::store::kv_delete(&crate::store::open().unwrap(), "hub.token.qoder").unwrap();
        let revoked = call(
            &v,
            103,
            "tools/call",
            json!({"name":"studio_status","arguments":{}}),
        );
        assert_eq!(revoked["result"]["isError"], true);
        assert_eq!(
            revoked["result"]["structuredContent"]["error"]["code"],
            "FORBIDDEN"
        );
        let listed = call(&v, 104, "tools/list", json!({}));
        assert!(!listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "studio_status"));
    }

    #[test]
    fn discovery_never_creates_a_missing_store_and_bad_policy_fails_closed() {
        let (scope, v) = vault();
        let db_path = scope._directory.path().join("studio.db");
        assert!(!db_path.exists());
        let missing = call(&v, 105, "tools/list", json!({}));
        assert_eq!(missing["error"]["code"], -32603);
        assert!(!db_path.exists());
        let c = crate::store::open().unwrap();
        c.execute(
            "INSERT INTO tool_policy(server,tool,policy) VALUES ('agentos-hub','*','broken')",
            [],
        )
        .unwrap();
        let broken = call(&v, 106, "tools/list", json!({}));
        assert_eq!(broken["error"]["code"], -32603);
        assert!(!broken.to_string().contains("broken"));
    }

    #[test]
    fn unknown_tool_is_a_protocol_error() {
        let (_scope, v) = vault();
        let unknown = call(
            &v,
            107,
            "tools/call",
            json!({"name":"unregistered_tool","arguments":{}}),
        );
        assert_eq!(unknown["error"]["code"], -32602);
    }

    #[test]
    fn ask_agent_prefers_qoder_over_ide_only_copy() {
        let defs = tool_definitions();
        let ask = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "ask_agent")
            .unwrap();
        let to = &ask["inputSchema"]["properties"]["to"]["enum"];
        assert!(to.as_array().unwrap().iter().any(|v| v == "qoder"), "{to}");
        let desc = ask["description"].as_str().unwrap();
        assert!(desc.contains("qodercli"), "{desc}");
        assert!(!desc.contains("IDE only"), "{desc}");
        let agents = defs
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "agents")
            .unwrap();
        let agents_desc = agents["description"].as_str().unwrap();
        assert!(
            agents_desc.contains("when no CLI is installed"),
            "{agents_desc}"
        );
    }

    #[test]
    fn handshake_and_tool_list() {
        let (_d, v) = vault();
        crate::store::open().unwrap();
        let init = call(
            &v,
            1,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], SERVER_NAME);
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
        assert!(handle_line(
            &v,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        )
        .is_none());
        let tools = call(&v, 2, "tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "delegate_task",
                "fetch_pending_tasks",
                "claim_task",
                "complete_task",
                "close_task",
                "list_tasks",
                "write_shared_memory",
                "recall",
                "memory_stats",
                "remember",
                "project_brief",
                "search_public_apis",
                "ask_agent",
                "handoff",
                "agents",
                "whoami",
                "list_programs",
                "get_program",
                "program_remember",
                "program_export",
                "search_shared_memory"
            ]
        );
    }

    #[test]
    fn scoped_policy_hides_and_refuses_a_denied_tool_for_one_agent() {
        let (_scope, v) = vault();
        crate::permissions::set_scoped(
            "agent",
            "qoder",
            "agentos-hub",
            "delegate_task",
            Some("deny"),
        )
        .unwrap();
        set_thread_caller(Some(crate::hub_identity::Caller::known("qoder")));

        let tools = call(&v, 50, "tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(
            !names.contains(&"delegate_task"),
            "denied to qoder: {names:?}"
        );
        assert!(names.contains(&"recall"));

        let r = call(
            &v,
            51,
            "tools/call",
            json!({"name": "delegate_task", "arguments": {"title": "x"}}),
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("blocked by the policy for qoder"));

        set_thread_caller(Some(crate::hub_identity::Caller::known("hermes")));
        let offered = call(&v, 52, "tools/list", json!({}));
        assert!(offered["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "delegate_task"));

        set_thread_caller(None);
        crate::store::set_test_db(None);
    }

    #[test]
    fn a_declared_repo_scope_applies_to_the_hub_session() {
        let (_scope, v) = vault();
        crate::permissions::set_scoped(
            "repo",
            "hub-repo-scope-test",
            "agentos-hub",
            "recall",
            Some("deny"),
        )
        .unwrap();
        std::env::set_var(crate::permissions::REPO_ENV, "hub-repo-scope-test");
        set_thread_caller(Some(crate::hub_identity::Caller::known("hermes")));

        let tools = call(&v, 60, "tools/list", json!({}));
        assert!(!tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "recall"));

        std::env::remove_var(crate::permissions::REPO_ENV);
        let again = call(&v, 61, "tools/list", json!({}));
        assert!(again["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "recall"));

        set_thread_caller(None);
        crate::store::set_test_db(None);
    }

    #[test]
    fn memory_tools_round_trip() {
        let (scope, v) = vault();
        v.write_note(
            "01_Projects/agentos-studio.md",
            &format!(
                "---\npath: {}\n---\n\nIsolated project for the MCP memory round trip.\n",
                scope._directory.path().display()
            ),
        )
        .unwrap();
        set_thread_caller(Some(crate::hub_identity::Caller::known("hermes")));
        let wrote = call(
            &v,
            11,
            "tools/call",
            json!({"name": "remember", "arguments": {
                "type": "gotcha", "topic": "Port Clash", "content": "8080 is taken by Docker.",
                "repo": "agentos-studio", "agent": "hermes"
            }}),
        );
        assert!(wrote["result"]["content"].is_array());
        let log = v.read_note("03_Memory/DECISION_LOG.md").unwrap();
        assert!(!log.contains("Port Clash"), "a gotcha is not a decision");

        let found = call(
            &v,
            12,
            "tools/call",
            json!({"name": "recall", "arguments": {"query": "port docker", "k": 3}}),
        );
        let text = found["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            text.contains("Port_Clash"),
            "recall returns the note: {text}"
        );

        let brief = call(
            &v,
            13,
            "tools/call",
            json!({"name": "project_brief", "arguments": {"repo": "agentos-studio"}}),
        );
        let brief_text = brief["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(brief_text.contains("Isolated project for the MCP memory round trip."));
        assert!(brief_text.contains("## Gotchas"));
        assert!(brief_text.contains("## Open tasks"));

        let stats = call(
            &v,
            14,
            "tools/call",
            json!({"name": "memory_stats", "arguments": {}}),
        );
        let stats_text = stats["result"]["content"][0]["text"].as_str().unwrap_or("");
        assert!(stats_text.contains("\"by_kind\""), "{stats_text}");
        assert!(stats_text.contains("gotcha"), "{stats_text}");
        assert!(stats_text.contains("\"last_quality\""), "{stats_text}");
    }

    #[test]
    fn lifecycle_over_jsonrpc() {
        let (_d, v) = vault();
        set_thread_caller(Some(crate::hub_identity::Caller::known("hermes")));
        let r = call(
            &v,
            3,
            "tools/call",
            json!({"name": "delegate_task", "arguments": {
            "title": "Wire it", "assigned_to": "claude-code", "creator": "hermes", "project": "AgentOS",
            "context_files": [], "instructions": "Do it.", "priority": "high"}}),
        );
        assert_eq!(r["result"]["isError"], false);
        // Hermes cannot claim as Claude Code.
        let r = call(
            &v,
            40,
            "tools/call",
            json!({"name": "claim_task", "arguments": {"task_id": "TASK-001", "agent_name": "claude-code"}}),
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("not claude-code"));
        set_thread_caller(Some(crate::hub_identity::Caller::known("claude-code")));
        let r = call(
            &v,
            4,
            "tools/call",
            json!({"name": "claim_task", "arguments": {"task_id": "TASK-001", "agent_name": "claude-code"}}),
        );
        assert_eq!(r["result"]["isError"], false);
        let r = call(
            &v,
            5,
            "tools/call",
            json!({"name": "complete_task", "arguments": {"task_id": "TASK-001", "agent_name": "claude-code", "summary_of_work": "ok"}}),
        );
        assert_eq!(r["result"]["isError"], false);
        let bad = call(
            &v,
            6,
            "tools/call",
            json!({"name": "delegate_task", "arguments": {
            "title": "x", "assigned_to": "nobody", "creator": "x", "project": "x", "context_files": [], "instructions": "x"}}),
        );
        assert_eq!(bad["result"]["isError"], true);
        set_thread_caller(None);
    }

    #[test]
    fn an_unknown_caller_reads_but_never_writes() {
        let (_d, v) = vault();
        set_thread_caller(Some(crate::hub_identity::Caller::unknown("no token")));
        let who = call(
            &v,
            20,
            "tools/call",
            json!({"name": "whoami", "arguments": {}}),
        );
        let text = who["result"]["content"][0]["text"].as_str().unwrap();
        let w: Value = serde_json::from_str(text).unwrap();
        assert_eq!(w["read_only"], true);
        assert_eq!(w["agent"], Value::Null);
        let r = call(
            &v,
            21,
            "tools/call",
            json!({"name": "fetch_pending_tasks", "arguments": {"agent_name": "all"}}),
        );
        assert_eq!(r["result"]["isError"], false, "reads still work");
        let r = call(
            &v,
            22,
            "tools/call",
            json!({"name": "delegate_task", "arguments": {
            "title": "x", "assigned_to": "hermes", "creator": "hermes", "project": "x",
            "context_files": [], "instructions": "x", "priority": "low"}}),
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(
            v.fetch_pending_tasks("all").unwrap().is_empty(),
            "nothing written"
        );

        set_thread_caller(Some(crate::hub_identity::Caller::known("qoder")));
        let who = call(
            &v,
            23,
            "tools/call",
            json!({"name": "whoami", "arguments": {}}),
        );
        let w: Value =
            serde_json::from_str(who["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(w["agent"], "qoder");
        assert_eq!(w["verified"], true);
        set_thread_caller(None);
    }

    fn delegate(v: &Vault, title: &str, project: &str) -> String {
        v.delegate_task(DelegateArgs {
            depends_on: Vec::new(),
            title: title.into(),
            assigned_to: "qoder".into(),
            creator: "test".into(),
            project: project.into(),
            context_files: Vec::new(),
            instructions: "do it".into(),
            priority: "high".into(),
        })
        .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn list_tasks_reads_history_and_filters() {
        let (_d, v) = vault();
        let shipped = delegate(&v, "Ship the brief", "site");
        v.claim_task(&shipped, "qoder").unwrap();
        v.complete_task(&shipped, "qoder", "Landed the brief")
            .unwrap();
        let dropped = delegate(&v, "Drop the build", "site");
        v.claim_task(&dropped, "qoder").unwrap();
        v.close_task(
            &dropped,
            "qoder",
            crate::vault::Close::Cancelled,
            "superseded",
        )
        .unwrap();
        let pending = delegate(&v, "Timelex work", "timelex");

        set_thread_caller(Some(crate::hub_identity::Caller::known("qoder")));
        let rows = |id: u64, args: Value| -> Vec<Value> {
            let r = call(
                &v,
                id,
                "tools/call",
                json!({"name": "list_tasks", "arguments": args}),
            );
            assert_eq!(r["result"]["isError"], false, "{r}");
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        };

        let done = rows(60, json!({"state": "completed"}));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0]["id"], shipped.as_str());
        assert!(done[0]["summary"]
            .as_str()
            .unwrap()
            .contains("Landed the brief"));

        let stopped = rows(61, json!({"state": "cancelled", "repo": "site"}));
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0]["id"], dropped.as_str());
        assert!(stopped[0]["summary"]
            .as_str()
            .unwrap()
            .contains("superseded"));
        assert_eq!(stopped[0]["by"], "qoder");

        let open = rows(62, json!({"state": "open"}));
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["id"], pending.as_str());
        assert_eq!(open[0]["state"], "pending");

        let search = rows(63, json!({"q": "brief"}));
        assert_eq!(search.len(), 1);
        assert_eq!(search[0]["id"], shipped.as_str());

        assert!(rows(64, json!({"since": "2027-01-01"})).is_empty());
        assert_eq!(rows(65, json!({"limit": 1})).len(), 1);

        let bad = call(
            &v,
            66,
            "tools/call",
            json!({"name": "list_tasks", "arguments": {"state": "lost"}}),
        );
        assert_eq!(bad["result"]["isError"], true);
        set_thread_caller(None);
    }

    #[test]
    fn a_week_old_claim_is_flagged_stale_but_pending_never_is() {
        let (_d, v) = vault();
        v.delegate_task(DelegateArgs {
            depends_on: Vec::new(),
            title: "Old claim".into(),
            assigned_to: "qoder".into(),
            creator: "test".into(),
            project: "site".into(),
            context_files: Vec::new(),
            instructions: "do it".into(),
            priority: "high".into(),
        })
        .unwrap();
        v.claim_task("TASK-001", "qoder").unwrap();
        v.delegate_task(DelegateArgs {
            depends_on: Vec::new(),
            title: "Fresh lead".into(),
            assigned_to: "qoder".into(),
            creator: "test".into(),
            project: "site".into(),
            context_files: Vec::new(),
            instructions: "do it".into(),
            priority: "high".into(),
        })
        .unwrap();

        let path = v.board().in_progress[0].path.clone();
        let mut text = String::new();
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            if line.starts_with("claimed_at:") {
                text.push_str("claimed_at: '2020-01-01T00:00:00+00:00'");
            } else {
                text.push_str(line);
            }
            text.push('\n');
        }
        std::fs::write(&path, text).unwrap();

        set_thread_caller(Some(crate::hub_identity::Caller::known("qoder")));
        let r = call(
            &v,
            67,
            "tools/call",
            json!({"name": "fetch_pending_tasks", "arguments": {"agent_name": "qoder"}}),
        );
        let rows: Vec<Value> =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let old = rows.iter().find(|t| t["id"] == "TASK-001").unwrap();
        let fresh = rows.iter().find(|t| t["id"] == "TASK-002").unwrap();
        assert_eq!(old["stale"], true);
        assert_eq!(fresh["stale"], false);
        set_thread_caller(None);
    }

    #[test]
    fn task_dependencies_flow_over_jsonrpc() {
        let (_d, v) = vault();
        set_thread_caller(Some(crate::hub_identity::Caller::known("qoder")));
        let r = call(
            &v,
            70,
            "tools/call",
            json!({"name": "delegate_task", "arguments": {
                "title": "Blocker", "assigned_to": "qoder", "creator": "qoder", "project": "AgentOS",
                "context_files": [], "instructions": "Step one.", "priority": "high"}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        let r = call(
            &v,
            71,
            "tools/call",
            json!({"name": "delegate_task", "arguments": {
                "title": "Dependant", "assigned_to": "qoder", "creator": "qoder", "project": "AgentOS",
                "context_files": [], "instructions": "Step two.", "priority": "high",
                "depends_on": ["TASK-001"]}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");

        let r = call(
            &v,
            72,
            "tools/call",
            json!({"name": "fetch_pending_tasks", "arguments": {"agent_name": "qoder"}}),
        );
        let ready: Vec<Value> =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0]["id"], "TASK-001");

        let r = call(
            &v,
            73,
            "tools/call",
            json!({"name": "fetch_pending_tasks", "arguments": {"agent_name": "qoder", "include_blocked": true}}),
        );
        let page: Value =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(page["tasks"].as_array().unwrap().len(), 1);
        let blocked = page["blocked_by"].as_array().unwrap();
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0]["id"], "TASK-002");
        assert_eq!(blocked[0]["blocked_by"], json!(["TASK-001"]));
        assert_eq!(blocked[0]["depends_on"], json!(["TASK-001"]));

        let r = call(
            &v,
            74,
            "tools/call",
            json!({"name": "claim_task", "arguments": {"task_id": "TASK-002", "agent_name": "qoder"}}),
        );
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("blocked by TASK-001"));

        let r = call(
            &v,
            75,
            "tools/call",
            json!({"name": "claim_task", "arguments": {"task_id": "TASK-001", "agent_name": "qoder"}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        let r = call(
            &v,
            76,
            "tools/call",
            json!({"name": "complete_task", "arguments": {"task_id": "TASK-001", "agent_name": "qoder", "summary_of_work": "done"}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unblocked: TASK-002"));

        let r = call(
            &v,
            77,
            "tools/call",
            json!({"name": "fetch_pending_tasks", "arguments": {"agent_name": "qoder"}}),
        );
        let ready: Vec<Value> =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0]["id"], "TASK-002");
        assert_eq!(ready[0]["depends_on"], json!(["TASK-001"]));
        let r = call(
            &v,
            78,
            "tools/call",
            json!({"name": "claim_task", "arguments": {"task_id": "TASK-002", "agent_name": "qoder"}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        set_thread_caller(None);
    }

    #[test]
    fn protocol_errors() {
        let (_d, v) = vault();
        let parse: Value = serde_json::from_str(&handle_line(&v, "{not json").unwrap()).unwrap();
        assert_eq!(parse["error"]["code"], -32700);
        let missing = call(&v, 7, "nope/method", json!({}));
        assert_eq!(missing["error"]["code"], -32601);
        let batch = handle_line(&v, r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"}]"#).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&batch)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
}
