//! Real-time vault watcher, quick mission dispatch, and headless worker processes.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use notify::{RecursiveMode, Watcher};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::procs;
use crate::vault::{DelegateArgs, State, Vault};

pub const EV_VAULT: &str = "agentos://vault-changed";
pub const EV_WORKER: &str = "agentos://worker-stream";

#[derive(Debug, Clone, Serialize)]
pub struct WorkerInfo {
    pub task_id: String,
    pub agent: String,
    pub pid: u32,
    pub started_at: String,
    pub log_path: String,
}

#[derive(Default)]
pub struct BusState {
    pub watcher: Mutex<Option<notify::RecommendedWatcher>>,
    pub workers: Arc<Mutex<HashMap<String, WorkerInfo>>>,
}

/// Watch the bus and memory folders and emit a debounced `agentos://vault-changed`.
pub fn start_watcher(app: AppHandle, state: &BusState, vault_root: &Path) -> Result<()> {
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res {
            let interesting: Vec<PathBuf> = ev
                .paths
                .into_iter()
                .filter(|p| {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    !name.starts_with(".tmp_") && !name.starts_with(".agentos")
                })
                .collect();
            if !interesting.is_empty() {
                let _ = tx.send(interesting);
            }
        }
    })?;
    let bus = vault_root.join("02_Agent_Bus");
    let mem = vault_root.join("03_Memory");
    fs::create_dir_all(&bus)?;
    fs::create_dir_all(&mem)?;
    watcher.watch(&bus, RecursiveMode::Recursive)?;
    watcher.watch(&mem, RecursiveMode::Recursive)?;
    let projects = vault_root.join("01_Projects");
    fs::create_dir_all(&projects)?;
    watcher.watch(&projects, RecursiveMode::Recursive)?;
    let root = vault_root.to_path_buf();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut paths = first;
            while let Ok(more) = rx.recv_timeout(Duration::from_millis(120)) {
                paths.extend(more);
            }
            paths.sort();
            paths.dedup();
            let rel: Vec<String> = paths
                .iter()
                .map(|p| {
                    p.strip_prefix(&root)
                        .unwrap_or(p)
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect();
            let memory = rel
                .iter()
                .any(|r| r.starts_with("03_Memory") || r.starts_with("01_Projects"));
            // Keep the FTS index in step with the files. Cheap: unchanged files are skipped by mtime.
            let v = crate::vault::Vault::new(&root);
            let _ = crate::memory_index::refresh(&v);
            // Event-driven bus: new work for a headless agent starts within seconds, and finished
            // work moves to review, instead of waiting for the minute tick (kept as a safety net).
            if rel.iter().any(|r| r.starts_with("02_Agent_Bus/")) {
                on_bus_change(root.clone());
            }
            if app
                .emit(EV_VAULT, json!({"paths": rel, "memory": memory}))
                .is_err()
            {
                break;
            }
        }
    });
    *state
        .watcher
        .lock()
        .map_err(|_| anyhow!("watcher lock poisoned"))? = Some(watcher);
    Ok(())
}

/// Minimum gap between two event-driven passes; a burst of file events becomes one pass.
pub const BUS_PASS_GAP: Duration = Duration::from_secs(3);
static BUS_PASS_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set by every bus event; a running pass loop picks it up after the gap, so no event is lost.
static BUS_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Tasks the watcher could not start this session. Not retried from events: the failure note it
/// writes is itself a bus event, and retrying would loop. Stuck detection still covers them.
static BUS_FAILED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Pending tasks a headless agent should start now: assigned to an agent whose CLI is installed
/// and naming a folder to work in. Pure over its inputs.
pub fn auto_start_candidates(
    tasks: &[crate::vault::Task],
    available: impl Fn(&str) -> bool,
    has_workdir: impl Fn(&str) -> bool,
) -> Vec<(String, String)> {
    tasks
        .iter()
        .filter(|t| t.state == State::Pending)
        .filter(|t| is_headless(&t.assigned_to) && available(&t.assigned_to))
        .filter(|t| has_workdir(&t.body))
        .map(|t| (t.id.clone(), t.assigned_to.clone()))
        .collect()
}

/// One event-driven pass: start headless workers for new Pending tasks, then run the scheduler
/// tick so completed work goes to review. Only while Automations are on, never two at once, and
/// at most one per `BUS_PASS_GAP`.
pub fn on_bus_change(root: PathBuf) {
    use std::sync::atomic::Ordering::SeqCst;
    if !crate::automation::enabled() {
        return;
    }
    BUS_DIRTY.store(true, SeqCst);
    if BUS_PASS_RUNNING.swap(true, SeqCst) {
        return; // the running loop will see the flag
    }
    std::thread::spawn(move || {
        // Let the writer finish (claim, completion) before reading the bus.
        std::thread::sleep(Duration::from_millis(400));
        while BUS_DIRTY.swap(false, SeqCst) {
            bus_pass(&Vault::new(&root));
            std::thread::sleep(BUS_PASS_GAP);
        }
        BUS_PASS_RUNNING.store(false, SeqCst);
        // An event that landed between the last check and the reset starts a new loop.
        if BUS_DIRTY.load(SeqCst) {
            on_bus_change(root);
        }
    });
}

fn bus_pass(v: &Vault) {
    if let Ok(tasks) = v.fetch_pending_tasks("all") {
        let failed = BUS_FAILED.lock().map(|f| f.clone()).unwrap_or_default();
        // Nobody watches a worker the watcher starts, so only work with its own worktree starts.
        for (id, agent) in auto_start_candidates(&tasks, crate::agent_limits::usable, |b| {
            worktree_from_body(b).is_some()
        }) {
            if worker_running(&id) || failed.contains(&id) {
                continue;
            }
            match start_worker(v, &id, &agent) {
                Ok(w) => {
                    let _ = v.log_activity(
                        &id,
                        &format!("started by the bus watcher ({agent}, pid {})", w.pid),
                    );
                }
                Err(e) => {
                    if let Ok(mut f) = BUS_FAILED.lock() {
                        if !f.contains(&id) {
                            f.push(id.clone());
                        }
                        let len = f.len();
                        if len > 200 {
                            f.drain(..len - 200);
                        }
                    }
                    let _ =
                        v.log_activity(&id, &format!("bus watcher could not start {agent}: {e:#}"));
                }
            }
        }
    }
    let _ = crate::automation::tick(v);
}

fn emit_line(app: &AppHandle, task_id: &str, stream: &str, line: &str) {
    let _ = app.emit(
        EV_WORKER,
        json!({"task_id": task_id, "stream": stream, "line": line, "at": crate::vault::now()}),
    );
}

/// Render one Claude Code stream-json event as readable lines.
pub fn render_claude_event(line: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![line.to_string()];
    };
    let short = |s: &str, n: usize| -> String {
        let one = s.replace('\n', " ");
        if one.chars().count() > n {
            format!("{}...", one.chars().take(n).collect::<String>())
        } else {
            one
        }
    };
    match v["type"].as_str().unwrap_or_default() {
        "system" => vec![format!(
            "[session] {} model={}",
            v["subtype"].as_str().unwrap_or("event"),
            v["model"].as_str().unwrap_or("?")
        )],
        "assistant" => v["message"]["content"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|c| match c["type"].as_str() {
                        Some("text") => c["text"].as_str().map(str::to_string),
                        Some("tool_use") => Some(format!(
                            "> {} {}",
                            c["name"].as_str().unwrap_or("tool"),
                            short(&c["input"].to_string(), 160)
                        )),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        "user" => v["message"]["content"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter(|c| c["type"] == "tool_result")
                    .map(|c| {
                        let text = c["content"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| c["content"].to_string());
                        format!("< {}", short(&text, 200))
                    })
                    .collect()
            })
            .unwrap_or_default(),
        "result" => vec![format!(
            "[result] {} (turns: {}, cost: ${:.4})",
            v["result"]
                .as_str()
                .unwrap_or(v["subtype"].as_str().unwrap_or("done")),
            v["num_turns"].as_u64().unwrap_or(0),
            v["total_cost_usd"].as_f64().unwrap_or(0.0)
        )],
        _ => vec![],
    }
}

/// Shell rules for an Antigravity worker: `agy` runs `run_command` through Windows PowerShell 5.1
/// and headless mode cannot prompt, so one denied or unparseable command ends the whole attempt.
pub const AGY_SHELL_NOTE: &str = "\n\nYour shell is Windows PowerShell 5.1 through the agy run_command tool. \
Run exactly one command per call: no `&&`, no `;`, no pipes across different programs. \
Use `git`, `gh`, `node` and `npm` directly, and use agy's own `list_dir`, `grep_search` and `view_file` tools \
to inspect files instead of PowerShell cmdlets. Headless mode cannot ask for permission, so a command with no \
allow rule is auto-denied and ends the whole run: stay within `git`, `gh` and the test commands the task names.";

pub fn worker_prompt(task_id: &str, agent: &str, body: &str) -> String {
    let shell = if agent == "antigravity" {
        AGY_SHELL_NOTE
    } else {
        ""
    };
    let spec = clip_spec(body.trim(), SPEC_MAX_CHARS);
    format!(
        "You are {agent}, working AgentOS task {task_id}. It is already claimed for you on the agentos-hub Agent Bus.\n\n\
         --- TASK SPEC ---\n{spec}\n--- END TASK SPEC ---\n\n\
         Follow the AgentOS constitution (CLAUDE.md / AGENTS.md / SYSTEM_CONTEXT). Work autonomously.\n\
         If the spec names a Worktree you are already in it, on its own Branch: commit there, push with `git push -u origin HEAD`, \
         and open the pull request with `gh pr create`. Never merge and never push to the default branch.{shell}\n\
         When finished, call the agentos-hub MCP tool complete_task with task_id \"{task_id}\", agent_name \"{agent}\" \
         and a concrete summary_of_work (what changed, files, PR URL, verification). If you cannot finish, explain why in your final message."
    )
}

/// A task body grows one activity line per event for the life of the task. A worker gets the head
/// (goal, acceptance, mission lines) and the tail (recent activity), never the whole history, so a
/// long-lived task cannot grow its prompt without bound.
pub const SPEC_MAX_CHARS: usize = 12_000;

pub fn clip_spec(body: &str, max: usize) -> String {
    let total = body.chars().count();
    if total <= max {
        return body.to_string();
    }
    let head_len = max / 2;
    let tail_len = max - head_len;
    let head: String = body.chars().take(head_len).collect();
    let tail: String = body.chars().skip(total - tail_len).collect();
    format!(
        "{head}\n\n[... {} characters of task history trimmed by AgentOS Studio; the full task stays in the vault ...]\n\n{tail}",
        total - max
    )
}

/// A worker log is rotated before the next run once it passes this size, and the drawer reads only
/// the tail of it, so neither the disk file nor the IPC payload grows with the fleet's age.
pub const LOG_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const LOG_TAIL_BYTES: u64 = 256 * 1024;

/// Move a log past `LOG_MAX_BYTES` to `<name>.1`, replacing the previous rotation. Returns whether
/// it rotated.
pub fn rotate_log(path: &Path) -> bool {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size <= LOG_MAX_BYTES {
        return false;
    }
    let mut name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "worker.log".to_string());
    name.push_str(".1");
    let old = path.with_file_name(name);
    let _ = fs::remove_file(&old);
    fs::rename(path, old).is_ok()
}

/// The last `max` bytes of a text file, starting at a line boundary, with a marker when it was
/// truncated. A missing file reads as empty.
pub fn read_log_tail(path: &Path, max: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if len <= max {
        let mut s = String::new();
        let _ = f.read_to_string(&mut s);
        return s;
    }
    if f.seek(SeekFrom::Start(len - max)).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    let tail = match text.find('\n') {
        Some(i) => text[i + 1..].to_string(),
        None => text,
    };
    format!("[... log truncated to its last {max} bytes ...]\n{tail}")
}

fn line_value(body: &str, key: &str) -> Option<String> {
    let re = Regex::new(&format!(r"(?m)^{key}:\s*`?([^`\r\n]+?)`?\s*$")).expect("static regex");
    re.captures(body).map(|c| c[1].trim().to_string())
}

/// Extract `Repository: <path>` from a task body, if the directory exists.
pub fn repo_from_body(body: &str) -> Option<PathBuf> {
    line_value(body, "Repository")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The goal a mission belongs to, from the `Part of goal G-001:` line the planner writes or the
/// `done checks of goal G-001` wording of a completion fix mission.
pub fn goal_from_body(body: &str) -> Option<String> {
    let re = Regex::new(r"(?i)\bgoal\s+(G-\d+)").expect("static regex");
    re.captures(body).map(|c| c[1].to_uppercase())
}

/// The mission a bus task belongs to, from the `Mission: M-141.` line every mission task carries.
/// A task without it is ordinary bus work and keeps the old exit rule. Pure.
pub fn mission_from_body(body: &str) -> Option<String> {
    let re = Regex::new(r"(?i)\bMission:\s*(M-\d+)").expect("static regex");
    re.captures(body).map(|c| c[1].to_uppercase())
}

/// The repository policy's tool rules plus the runners this task needs: the goal's own command
/// checks and the build families its checkout uses. A worker told to keep checks green must be
/// able to run them; one denied command ends an Antigravity run before it can commit or open the
/// pull request.
fn worker_extra_tools(body: &str) -> Vec<String> {
    let mut extra = repo_from_body(body)
        .map(|r| crate::routing::allowed_tools(&r))
        .unwrap_or_default();
    let commands: Vec<String> = goal_from_body(body)
        .and_then(|id| crate::goals::get(&id).ok().flatten())
        .map(|g| {
            g.checks
                .iter()
                .filter(|c| c.kind == "command")
                .map(|c| c.target.clone())
                .collect()
        })
        .unwrap_or_default();
    let files = workdir_from_body(body)
        .map(|d| crate::routing::detect_build_files(&d))
        .unwrap_or_default();
    for rule in crate::routing::verification_tools(&commands, files) {
        if !extra.contains(&rule) {
            extra.push(rule);
        }
    }
    extra
}

/// The folder a worker runs in: the mission's `Worktree:` when it exists, else `Repository:`.
pub fn workdir_from_body(body: &str) -> Option<PathBuf> {
    line_value(body, "Worktree")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| repo_from_body(body))
}

/// The mission's own worktree, when the task names one that exists.
pub fn worktree_from_body(body: &str) -> Option<PathBuf> {
    line_value(body, "Worktree")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Why a worker nobody watches may not start for this task, if it may not: without a worktree of
/// its own it would edit a checkout the owner or another agent is using. Pure.
pub fn unattended_refusal(task_id: &str, body: &str) -> Option<String> {
    if worktree_from_body(body).is_some() {
        return None;
    }
    Some(match line_value(body, "Worktree") {
        Some(w) => format!(
            "{task_id} names the worktree {w}, which does not exist, so no unattended worker was started. Start the mission again to get a new worktree."
        ),
        None => format!(
            "{task_id} has no Worktree line, and an unattended worker never runs in a shared checkout. Queue it as a mission, or use Run now while you watch it."
        ),
    })
}

/// The project slug a worker declares to the hub as `AGENTOS_REPO`. Pure.
pub fn repo_slug(project: &str) -> Option<&str> {
    let p = project.trim();
    (!p.is_empty() && p != "general").then_some(p)
}

/// The whole environment of a headless worker. Nothing is inherited: it is rebuilt from the
/// allowlist in `permissions::unattended_env`, so keys and tokens the app holds never reach an
/// agent, and PATH is the search path Studio found the CLI on. A worker somebody started by hand
/// and is watching gets the same environment without the unattended marker. Pure.
pub fn worker_env<I>(
    base: I,
    project: &str,
    vault_root: &Path,
    search_path: std::ffi::OsString,
    unattended: bool,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)>
where
    I: IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
{
    let is = |k: &std::ffi::OsString, name: &str| {
        k.to_str().is_some_and(|k| k.eq_ignore_ascii_case(name))
    };
    let mut env: Vec<_> =
        crate::permissions::unattended_env(base, repo_slug(project), Some(vault_root))
            .into_iter()
            .filter(|(k, _)| !is(k, "PATH"))
            .filter(|(k, _)| unattended || !is(k, crate::permissions::UNATTENDED))
            .collect();
    env.push(("PATH".into(), search_path));
    env
}

/// A model pinned on the mission (`Model: <id>`), if any.
pub fn model_from_body(body: &str) -> Option<String> {
    line_value(body, "Model").filter(|m| !m.is_empty())
}

/// `claude -p` arguments for a headless mission worker. Edits are accepted inside the working
/// folder; shell commands only as the allowlist names them. Never skips permissions. Pure.
pub fn claude_args(allowed: &[String], model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-mode",
        "acceptEdits",
    ]
    .map(String::from)
    .to_vec();
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        a.extend(["--model".into(), m.trim().into()]);
    }
    a.push("--allowedTools".into());
    a.extend(allowed.iter().cloned());
    a
}

/// `claude -p` arguments under an agent pack's ceiling: its permission mode, only the allowlist
/// entries the ceiling kept, and every tool family it dropped denied outright. Pure.
pub fn claude_pack_args(c: &crate::agent_packs::Ceiling, model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-mode",
    ]
    .map(String::from)
    .to_vec();
    a.push(c.claude_mode.clone());
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        a.extend(["--model".into(), m.trim().into()]);
    }
    if !c.claude_allowed.is_empty() {
        a.push("--allowedTools".into());
        a.extend(c.claude_allowed.iter().cloned());
    }
    if !c.claude_disallowed.is_empty() {
        a.push("--disallowedTools".into());
        a.extend(c.claude_disallowed.iter().cloned());
    }
    a
}

/// The app handle and worker table, so the scheduler thread can start workers like Run now does.
type Host = (AppHandle, Arc<Mutex<HashMap<String, WorkerInfo>>>);
static HOST: std::sync::OnceLock<Host> = std::sync::OnceLock::new();

/// The worker starter, registered by `set_host`. Callers outside this module (the scheduler,
/// `missions::start`) go through it, so code under unit test never links the Tauri runtime: a
/// test binary that does fails to load on Windows (STATUS_ENTRYPOINT_NOT_FOUND).
type Launcher = fn(&Vault, &str, &str) -> Result<WorkerInfo>;
static LAUNCHER: std::sync::OnceLock<Launcher> = std::sync::OnceLock::new();

pub fn set_host(app: AppHandle, workers: Arc<Mutex<HashMap<String, WorkerInfo>>>) {
    let _ = HOST.set((app, workers));
    let _ = LAUNCHER.set(launch);
}

/// Start a headless worker through the registered launcher. Without the app (tests, the stdio
/// hub) there is none, and this says so instead of starting anything.
pub fn start_worker(vault: &Vault, task_id: &str, agent: &str) -> Result<WorkerInfo> {
    let f = LAUNCHER
        .get()
        .ok_or_else(|| anyhow!("no app host: workers start only inside AgentOS Studio"))?;
    f(vault, task_id, agent)
}

/// Agents Studio can run without an IDE: Hermes, Claude Code (`claude -p`), Antigravity
/// (`agy`), and Qoder through its CLI (`qodercli -p`). Pure.
pub fn is_headless(agent: &str) -> bool {
    matches!(agent, "hermes" | "claude-code" | "antigravity" | "qoder")
}

/// The executable a headless agent runs as. Pure.
pub fn headless_bin(agent: &str) -> Option<&'static str> {
    match agent {
        "hermes" => Some("hermes"),
        "claude-code" => Some("claude"),
        "antigravity" => Some("agy"),
        "qoder" => Some("qodercli"),
        _ => None,
    }
}

/// Environment variable that points Studio at a specific Qoder CLI executable.
pub const QODER_CLI_ENV: &str = "QODER_CLI_BIN";

/// Resolve the Qoder CLI: an explicit override (a file path or a tool name on PATH), else
/// `qodercli`, else `qoder` (the native installer's command). Pure over the lookups.
pub fn resolve_qoder_cli(
    override_bin: Option<&str>,
    find: impl Fn(&str) -> Option<PathBuf>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(o) = override_bin.map(str::trim).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(o);
        if is_file(&p) {
            return Some(p);
        }
        if let Some(found) = find(o) {
            return Some(found);
        }
    }
    find("qodercli").or_else(|| find("qoder"))
}

/// The Qoder CLI executable on this machine, if installed.
pub fn qoder_cli() -> Option<PathBuf> {
    let env = std::env::var(QODER_CLI_ENV).ok();
    resolve_qoder_cli(env.as_deref(), procs::find, |p| p.is_file())
}

/// A headless agent whose CLI is installed on this machine.
pub fn headless_available(agent: &str) -> bool {
    if agent == "qoder" {
        return qoder_cli().is_some();
    }
    headless_bin(agent).is_some_and(|b| procs::find(b).is_some())
}

/// The first available agent in preference order that is not `exclude`: Claude Code (flat
/// subscription, strongest coder here), then Antigravity (flat), then Hermes. Pure over `available`.
pub fn best_headless(exclude: &str, available: impl Fn(&str) -> bool) -> Option<&'static str> {
    ["claude-code", "antigravity", "hermes"]
        .into_iter()
        .find(|a| *a != exclude && available(a))
}

/// Tool rules for `qodercli --allowed-tools`: Claude-style rules where a bare `mcp__<server>`
/// becomes `mcp__<server>__*` (Qoder names MCP tools by server and tool). Deduplicated, order
/// kept. Pure.
pub fn qoder_allow_rules(claude_rules: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in claude_rules {
        let r = raw.trim();
        if r.is_empty() || r == "mcp__" {
            continue;
        }
        let rule = match r.strip_prefix("mcp__") {
            Some(rest) if !rest.contains("__") => format!("mcp__{rest}__*"),
            _ => r.to_string(),
        };
        if !out.contains(&rule) {
            out.push(rule);
        }
    }
    out
}

fn qoder_base(output: &str, mode: &str) -> Vec<String> {
    [
        "-p",
        "--output-format",
        output,
        "--permission-mode",
        mode,
        "--no-session-persistence",
    ]
    .map(String::from)
    .to_vec()
}

fn push_qoder_allow(a: &mut Vec<String>, allowed: &[String]) {
    let rules = qoder_allow_rules(allowed);
    if !rules.is_empty() {
        a.push("--allowed-tools".into());
        a.push(rules.join(","));
    }
}

/// `qodercli` arguments for a headless mission worker: print mode, stream-json output, edits in
/// the working folder only, an explicit tool allowlist and optional model or reasoning effort.
/// Never skips permissions (`--yolo` and `bypass_permissions` stay out). Pure.
pub fn qoder_args(allowed: &[String], model: Option<&str>, effort: Option<&str>) -> Vec<String> {
    let mut a = qoder_base("stream-json", "accept_edits");
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        a.extend(["--model".into(), m.trim().into()]);
    }
    if let Some(e) = effort.filter(|e| !e.trim().is_empty()) {
        a.extend(["--reasoning-effort".into(), e.trim().into()]);
    }
    push_qoder_allow(&mut a, allowed);
    a
}

/// `qodercli` arguments for one short read-only ask turn: plain text answer, a turn cap, the
/// default permission mode (no automatic edits) and the read-only tool allowlist. Pure.
pub fn qoder_ask_args(allowed: &[String], model: Option<&str>) -> Vec<String> {
    let mut a = qoder_base("text", "default");
    a.extend(["--max-turns".into(), "12".into()]);
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        a.extend(["--model".into(), m.trim().into()]);
    }
    push_qoder_allow(&mut a, allowed);
    a
}

pub const AGY_MODEL_KEY: &str = "agents.antigravity.model";

/// The model Antigravity workers, reviewers and asks run on when a task names none (kv
/// `agents.antigravity.model`, set on Work, Agents). Without it `agy` uses its own default, and
/// when that model's quota is spent every Antigravity run fails.
pub fn agy_model() -> Option<String> {
    if cfg!(test) {
        return None;
    }
    let c = crate::store::open().ok()?;
    crate::store::kv_get(&c, AGY_MODEL_KEY)
        .ok()
        .flatten()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
}

/// The models `agy models` lists, as (id, label). Empty when agy is missing or offline.
pub fn agy_models() -> Vec<(String, String)> {
    match procs::run_with_timeout(
        "agy",
        &["models"],
        None,
        None,
        std::time::Duration::from_secs(30),
    ) {
        Ok((Some(0), out, _)) => parse_agy_models(&out),
        _ => Vec::new(),
    }
}

/// `id<TAB>label` lines from `agy models`. Pure.
pub fn parse_agy_models(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let (id, label) = l.split_once('\t')?;
            let id = id.trim();
            (!id.is_empty() && !id.contains(' '))
                .then(|| (id.to_string(), label.trim().to_string()))
        })
        .collect()
}

/// `agy` arguments for a headless mission worker: one stream-json turn read from stdin, the
/// allowlist as session-only settings (a file), never skipping permissions. Pure.
pub fn agy_args(settings_file: &Path, model: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--mode",
        "accept-edits",
    ]
    .map(String::from)
    .to_vec();
    a.extend(["--settings".into(), settings_file.display().to_string()]);
    if let Some(m) = model.filter(|m| !m.trim().is_empty()) {
        a.extend(["--model".into(), m.trim().into()]);
    }
    a
}

/// The session settings file content for an Antigravity worker. Pure.
pub fn agy_settings(allow: &[String]) -> String {
    json!({"permissions": {"allow": allow}}).to_string()
}

/// One stdin line for `agy --input-format stream-json`. Pure.
pub fn agy_input(prompt: &str) -> String {
    format!(
        "{}\n",
        json!({"event": "user", "message": {"content": prompt}})
    )
}

/// Render one Antigravity stream-json event as readable lines.
pub fn render_agy_event(line: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return vec![line.to_string()];
    };
    match v["event"].as_str().unwrap_or_default() {
        "init" => vec![format!(
            "[session] antigravity permission_mode={}",
            v["init"]["permission_mode"].as_str().unwrap_or("?")
        )],
        "step_update" => {
            let s = &v["step_update"];
            if s["state"] != "DONE" {
                return vec![];
            }
            if let Some(name) = s["tool_info"]["name"].as_str() {
                let p = s["tool_info"]["parameters"].to_string();
                let p: String = p.chars().take(160).collect();
                vec![format!("> {name} {p}")]
            } else {
                s["text_delta"]
                    .as_str()
                    .filter(|t| !t.trim().is_empty())
                    .map(|t| vec![t.trim().to_string()])
                    .unwrap_or_default()
            }
        }
        "result" => vec![format!(
            "[result] {} (turns: {}){}",
            v["result"]["status"].as_str().unwrap_or("?"),
            v["result"]["num_turns"].as_u64().unwrap_or(0),
            v["result"]["denied_actions"]
                .as_array()
                .filter(|d| !d.is_empty())
                .map(|d| format!(" denied: {}", Value::Array(d.clone())))
                .unwrap_or_default()
        )],
        _ => vec![],
    }
}

/// Kill the task's worker if one runs in this app session (stuck retry or block).
pub fn stop_task_worker(task_id: &str) {
    if let Some((_, workers)) = HOST.get() {
        let _ = stop_worker(workers, task_id);
    }
}

/// Whether a worker for this task is alive in this app session.
pub fn worker_running(task_id: &str) -> bool {
    HOST.get()
        .and_then(|(_, w)| w.lock().ok().map(|w| w.contains_key(task_id)))
        .unwrap_or(false)
}

/// Claim a task for a headless agent (if still pending) and start its worker, from any thread.
/// Fails when the app host is not set (unit tests, the stdio hub).
pub fn launch(vault: &Vault, task_id: &str, agent: &str) -> Result<WorkerInfo> {
    let (app, workers) = HOST
        .get()
        .cloned()
        .ok_or_else(|| anyhow!("no app host: workers start only inside AgentOS Studio"))?;
    if let Ok((t, _)) = vault.get_task(task_id) {
        if t.state == State::Pending {
            vault.claim_task(task_id, agent)?;
        }
    }
    // tokio::process needs a runtime context; the scheduler is a plain thread.
    let _rt = tauri::async_runtime::handle().inner().enter();
    spawn_worker(app, workers, vault.clone(), task_id, agent, true)
}

/// Spawn a headless worker for a claimed task. `unattended` is true for every start nobody
/// watches (the scheduler, the bus watcher, a stuck retry) and false only for a start the owner
/// made by hand in the Bus view. Either way the child inherits nothing from the app.
pub fn spawn_worker(
    app: AppHandle,
    workers: Arc<Mutex<HashMap<String, WorkerInfo>>>,
    vault: Vault,
    task_id: &str,
    agent: &str,
    unattended: bool,
) -> Result<WorkerInfo> {
    if workers
        .lock()
        .map_err(|_| anyhow!("worker lock poisoned"))?
        .contains_key(task_id)
    {
        bail!("{task_id} already has a running worker");
    }
    let (task, _) = vault.get_task(task_id)?;
    if unattended {
        if let Some(why) = unattended_refusal(task_id, &task.body) {
            bail!(why);
        }
    }
    // Agent work never falls back to the home folder: no repository, no worker.
    let cwd = workdir_from_body(&task.body).ok_or_else(|| {
        anyhow!(
            "{task_id} has no Repository line naming an existing folder, so no worker was started. Dispatch it with a repository."
        )
    })?;
    let base_claude = || crate::routing::claude_allowed_tools(&worker_extra_tools(&task.body));
    // An agent pack narrows the worker: its persona first, then only the tools its ceiling keeps.
    let pack = match line_value(&task.body, "Agent pack") {
        Some(id) => Some(crate::agent_packs::for_worker_in(
            &crate::store::open()?,
            &id,
            agent,
            &task.project,
            &base_claude(),
            unattended,
        )?),
        None => None,
    };
    let prompt = match &pack {
        Some(p) => format!(
            "{}{}",
            p.preamble,
            worker_prompt(task_id, agent, &task.body)
        ),
        None => worker_prompt(task_id, agent, &task.body),
    };
    fs::create_dir_all(vault.worker_logs())?;
    let log_path = vault.worker_logs().join(format!("{task_id}.log"));
    rotate_log(&log_path);
    let (exe_name, args, stdin_text): (&str, Vec<String>, Option<String>) = match agent {
        "hermes" => {
            let qf = vault.worker_logs().join(format!("{task_id}.prompt.md"));
            fs::write(&qf, &prompt)?;
            let mut a: Vec<String> = vec![
                "chat".into(),
                "-Q".into(),
                "--oneshot".into(),
                "--max-turns".into(),
                "60".into(),
                "--query-file".into(),
                qf.display().to_string(),
            ];
            if let Some(p) = &pack {
                a.extend(["-t".into(), p.ceiling.hermes_toolsets.join(",")]);
            }
            ("hermes", a, None)
        }
        "claude-code" => {
            // The repository's committed allowlist, read from the main checkout.
            let model = model_from_body(&task.body);
            let args = match &pack {
                Some(p) => claude_pack_args(&p.ceiling, model.as_deref()),
                None => claude_args(&base_claude(), model.as_deref()),
            };
            ("claude", args, Some(prompt.clone()))
        }
        "antigravity" if pack.is_some() => {
            bail!("agent packs run on claude-code or hermes; Antigravity cannot apply a pack's ceiling")
        }
        "antigravity" => {
            let allow = crate::routing::agy_allow_rules(&crate::routing::claude_allowed_tools(
                &worker_extra_tools(&task.body),
            ));
            let sf = vault
                .worker_logs()
                .join(format!("{task_id}.agy-settings.json"));
            fs::write(&sf, agy_settings(&allow))?;
            (
                "agy",
                agy_args(
                    &sf,
                    model_from_body(&task.body).or_else(agy_model).as_deref(),
                ),
                Some(agy_input(&prompt)),
            )
        }
        "qoder" if pack.is_some() => {
            bail!("agent packs run on claude-code or hermes; Qoder cannot apply a pack's ceiling")
        }
        "qoder" => {
            let model = model_from_body(&task.body);
            let allow = crate::routing::claude_allowed_tools(&worker_extra_tools(&task.body));
            (
                "qodercli",
                qoder_args(&allow, model.as_deref(), None),
                Some(prompt.clone()),
            )
        }
        other => bail!(
            "Agent '{other}' runs inside its IDE; only hermes, claude-code, antigravity and qoder run headless"
        ),
    };
    let exe = if agent == "qoder" {
        qoder_cli()
    } else {
        procs::find(exe_name)
    }
    .ok_or_else(|| anyhow!("{exe_name} is not installed. Open Setup to install it."))?;
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.args(&args)
        .current_dir(&cwd)
        .env_clear()
        .envs(worker_env(
            std::env::vars_os(),
            &task.project,
            &vault.root,
            procs::search_path(),
            unattended,
        ))
        .stdin(if stdin_text.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(false);
    #[cfg(windows)]
    cmd.creation_flags(procs::CREATE_NO_WINDOW);
    // Callers run inside the Tauri (tokio) runtime, which tokio::process requires.
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("failed to start {exe_name}: {e}"))?;
    let pid = child.id().unwrap_or(0);
    let info = WorkerInfo {
        task_id: task_id.to_string(),
        agent: agent.to_string(),
        pid,
        started_at: crate::vault::now(),
        log_path: log_path.display().to_string(),
    };
    workers
        .lock()
        .map_err(|_| anyhow!("worker lock poisoned"))?
        .insert(task_id.to_string(), info.clone());
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    writeln!(
        log,
        "\n===== {} worker started {} (pid {pid}, cwd {}) =====",
        agent,
        info.started_at,
        cwd.display()
    )?;
    let log = Arc::new(Mutex::new(log));
    emit_line(
        &app,
        task_id,
        "system",
        &format!("{agent} worker started (pid {pid}) in {}", cwd.display()),
    );
    let _ = vault.log_activity(
        task_id,
        &format!("{agent} worker started from AgentOS Studio (pid {pid})"),
    );

    if let (Some(text), Some(mut stdin)) = (stdin_text, child.stdin.take()) {
        tauri::async_runtime::spawn(async move {
            let _ = stdin.write_all(text.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    let tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let renderer: Option<fn(&str) -> Vec<String>> = match agent {
        "claude-code" | "qoder" => Some(render_claude_event),
        "antigravity" => Some(render_agy_event),
        _ => None,
    };
    let mut readers = Vec::new();
    for (stream_name, reader) in [
        (
            "stdout",
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        ),
        (
            "stderr",
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        ),
    ] {
        let Some(reader) = reader else { continue };
        let (app, log, tail, tid) = (app.clone(), log.clone(), tail.clone(), task_id.to_string());
        readers.push(tauri::async_runtime::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(raw)) = lines.next_line().await {
                let rendered = match renderer {
                    Some(render) if stream_name == "stdout" => render(&raw),
                    _ => vec![raw.clone()],
                };
                if let Ok(mut f) = log.lock() {
                    let _ = writeln!(f, "[{stream_name}] {raw}");
                }
                for line in rendered {
                    if let Ok(mut t) = tail.lock() {
                        t.push(line.clone());
                        let len = t.len();
                        if len > 40 {
                            t.drain(..len - 40);
                        }
                    }
                    emit_line(&app, &tid, stream_name, &line);
                }
            }
        }));
    }
    let (tid, agent_s) = (task_id.to_string(), agent.to_string());
    let log_path = log_path.clone();
    tauri::async_runtime::spawn(async move {
        let status = child.wait().await;
        for r in readers {
            let _ = r.await;
        }
        let code = status.ok().and_then(|s| s.code());
        if let Ok(mut w) = workers.lock() {
            w.remove(&tid);
        }
        if let Ok(mut f) = log.lock() {
            let _ = writeln!(
                f,
                "===== worker exited with {code:?} at {} =====",
                crate::vault::now()
            );
        }
        let still_open = vault
            .get_task(&tid)
            .map(|(t, _)| t.state == State::InProgress)
            .unwrap_or(false);
        let tail_text = tail.lock().map(|t| t.join("\n")).unwrap_or_default();
        let mission_id = if still_open {
            vault
                .get_task(&tid)
                .ok()
                .and_then(|(t, _)| mission_from_body(&t.body))
        } else {
            None
        };
        let mission_note = if still_open {
            let (v, t, a, text) = (
                vault.clone(),
                tid.clone(),
                agent_s.clone(),
                tail_text.clone(),
            );
            tauri::async_runtime::spawn_blocking(move || close_after_worker_exit(&v, &t, &a, &text))
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        let note = match (mission_note, code) {
            (Some(note), _) => note,
            (None, Some(0)) if still_open => {
                let summary = format!(
                    "{agent_s} worker exited cleanly but did not call complete_task, so AgentOS Studio closed it.\n\nOutput tail:\n\n```text\n{tail_text}\n```"
                );
                match vault.complete_task(&tid, &agent_s, &summary) {
                    Ok(_) => "completed by AgentOS Studio after a clean exit".to_string(),
                    Err(e) => format!("clean exit; could not complete task: {e:#}"),
                }
            }
            (None, Some(0)) => "clean exit; the agent closed the task itself".to_string(),
            (None, other) => {
                let _ = vault.log_activity(&tid, &format!("{agent_s} worker exited with {other:?}; see 04_Agent_Engine/worker_logs/{tid}.log"));
                format!("worker exited with {other:?}; task left in progress")
            }
        };
        // The task was still in progress when the worker exited: the agent did not call
        // complete_task. Record it so the registry can show how often an agent leaves work
        // for Studio to salvage or close.
        if still_open {
            let summary: String = format!("worker exited without complete_task: {note}")
                .chars()
                .take(240)
                .collect();
            let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
                mission_id: mission_id.as_deref(),
                kind: "incomplete_exit",
                from_agent: &agent_s,
                summary: &summary,
                ..Default::default()
            });
        }
        // Token counts of an Antigravity run live in the `result` event of its worker log. The
        // task may already be completed here, so read its body even when it is no longer open.
        if agent_s == "antigravity" {
            if let Ok(text) = std::fs::read_to_string(&log_path) {
                if let Some(run) = crate::usage::agy_usage_from_log(&text) {
                    let mid = mission_id.clone().or_else(|| {
                        vault
                            .get_task(&tid)
                            .ok()
                            .and_then(|(t, _)| mission_from_body(&t.body))
                    });
                    if let Some(mid) = mid {
                        let _ = crate::usage::record_mission_usage(&mid, &run);
                    }
                }
            }
        }
        let _ = app.emit(EV_WORKER, json!({"task_id": tid, "stream": "exit", "line": note, "code": code, "at": crate::vault::now()}));
    });
    Ok(info)
}

/// Close a mission task whose worker exited without calling complete_task. Only what the branch
/// holds decides: commits are pushed and opened as a pull request, and only then is the task
/// completed. An attempt that changed nothing stays open for the stuck check, because a denied
/// command must never reach the mission as finished work with no pull request to review. Returns
/// None for ordinary bus work, which keeps the clean-exit rule it has always had.
fn close_after_worker_exit(vault: &Vault, tid: &str, agent: &str, tail: &str) -> Option<String> {
    let body = vault.get_task(tid).ok()?.0.body;
    let mission_id = mission_from_body(&body)?;
    let worktree = worktree_from_body(&body)?;
    let branch = line_value(&body, "Branch").unwrap_or_default();
    match crate::pr_recovery::classify(
        crate::pr_recovery::ahead(&worktree),
        crate::pr_recovery::dirty(&worktree),
    ) {
        crate::pr_recovery::Output::Commits(n) => {
            let (title, pr_body) = match crate::missions::get(&mission_id).ok().flatten() {
                Some(m) => (
                    first_line(&m.goal, 72),
                    format!(
                        "{}\n\nAcceptance criteria:\n{}\n\nOpened by AgentOS Studio: {agent} left {n} commit(s) on `{branch}` without a pull request.",
                        m.goal.trim(),
                        m.acceptance.trim()
                    ),
                ),
                None => (
                    format!("{mission_id}: work finished by {agent}"),
                    format!("Opened by AgentOS Studio from task {tid}."),
                ),
            };
            match crate::pr_recovery::deliver(&worktree, &branch, &title, &pr_body) {
                Ok(url) => {
                    let summary = format!(
                        "{agent} worker exited without calling complete_task. Its branch {branch} carried {n} commit(s) and no pull request, so AgentOS Studio pushed it and opened {url}."
                    );
                    match vault.complete_task(tid, agent, &summary) {
                        Ok(_) => {
                            let _ = vault.log_activity(
                                tid,
                                &format!("AgentOS Studio opened {url} from branch {branch}"),
                            );
                            Some(format!(
                                "{n} commit(s) on {branch} without a pull request; opened {url}"
                            ))
                        }
                        Err(e) => Some(format!("opened {url}; could not complete the task: {e:#}")),
                    }
                }
                Err(e) => {
                    let note = format!(
                        "{n} commit(s) on {branch} but no pull request; opening it failed: {e:#}. The task stays open for a retry."
                    );
                    let _ = vault.log_activity(tid, &note);
                    Some(note)
                }
            }
        }
        crate::pr_recovery::Output::Uncommitted => {
            let note = format!(
                "{agent} left uncommitted changes on {branch} and no pull request{}; the task stays open for a retry",
                crate::pr_recovery::denied_hint(tail)
            );
            let _ = vault.log_activity(tid, &note);
            Some(note)
        }
        crate::pr_recovery::Output::Empty => {
            let note = format!(
                "{agent} exited without changing the repository: no commits or edits on {branch}{}; the task stays open for a retry",
                crate::pr_recovery::denied_hint(tail)
            );
            let _ = vault.log_activity(tid, &note);
            Some(note)
        }
    }
}

/// The first line of a goal, cut to a pull request title length. Pure.
fn first_line(text: &str, max: usize) -> String {
    text.lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(max)
        .collect()
}

pub fn stop_worker(
    workers: &Arc<Mutex<HashMap<String, WorkerInfo>>>,
    task_id: &str,
) -> Result<String> {
    let info = workers
        .lock()
        .map_err(|_| anyhow!("worker lock poisoned"))?
        .get(task_id)
        .cloned()
        .ok_or_else(|| anyhow!("No running worker for {task_id}"))?;
    procs::kill_tree(info.pid);
    Ok(format!(
        "Stopped {} worker for {task_id} (pid {})",
        info.agent, info.pid
    ))
}

/// Create a task from a one-line goal and, for headless agents, start a worker immediately.
pub fn quick_mission_dispatch(
    app: AppHandle,
    workers: Arc<Mutex<HashMap<String, WorkerInfo>>>,
    vault: Vault,
    prompt: &str,
    project_path: Option<String>,
    target_agent: &str,
    queue_only: bool,
) -> Result<Value> {
    let goal = prompt.trim();
    if goal.is_empty() {
        bail!("Describe the mission first");
    }
    let agent = match target_agent.trim().to_lowercase().as_str() {
        "" | "auto" => "hermes".to_string(),
        other => crate::vault::norm_agent(other)?,
    };
    let repo = project_path
        .filter(|p| !p.trim().is_empty())
        .map(PathBuf::from);
    if let Some(r) = &repo {
        if !r.is_dir() {
            bail!("Repository folder not found: {}", r.display());
        }
    }
    let headless = is_headless(&agent);
    if repo.is_none() && headless && !queue_only {
        bail!("Pick a repository: {agent} works in a project folder, never in the home folder");
    }
    let project = repo
        .as_ref()
        .and_then(|r| r.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "general".into());
    let first_line = goal.lines().next().unwrap_or(goal);
    let title: String = if first_line.chars().count() > 80 {
        format!("{}...", first_line.chars().take(77).collect::<String>())
    } else {
        first_line.to_string()
    };
    let mut instructions = goal.to_string();
    if let Some(r) = &repo {
        instructions.push_str(&format!("\n\nRepository: {}", r.display()));
    }
    let mut context_files = vec!["03_Memory/SYSTEM_CONTEXT.md".to_string()];
    if let Some(r) = &repo {
        context_files.push(r.join("README.md").display().to_string());
    }
    let task = vault.delegate_task(DelegateArgs {
        depends_on: Vec::new(),
        title,
        assigned_to: agent.clone(),
        creator: "agentos-studio".into(),
        project,
        context_files,
        instructions,
        priority: "high".into(),
    })?;
    let id = task["id"].as_str().unwrap_or_default().to_string();
    let worker = if !queue_only && headless {
        vault.claim_task(&id, &agent)?;
        Some(spawn_worker(app, workers, vault, &id, &agent, false)?)
    } else {
        None
    };
    Ok(json!({"task": task, "worker": worker, "agent": agent}))
}

/// Claim (if needed) and run an existing task with a headless agent.
pub fn run_task_now(
    app: AppHandle,
    workers: Arc<Mutex<HashMap<String, WorkerInfo>>>,
    vault: Vault,
    task_id: &str,
    agent: &str,
) -> Result<WorkerInfo> {
    let agent = crate::vault::norm_agent(agent)?;
    let (task, _) = vault.get_task(task_id)?;
    match task.state {
        State::Completed => bail!(
            "{} is already completed; move it back to Pending to run it again",
            task.id
        ),
        State::Cancelled => bail!(
            "{} was cancelled; move it back to Pending to run it again",
            task.id
        ),
        State::Pending => {
            vault.claim_task(&task.id, &agent)?;
        }
        State::InProgress => {}
    }
    spawn_worker(app, workers, vault, &task.id, &agent, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_prompt_names_the_windows_shell() {
        let p = worker_prompt("TASK-1", "antigravity", "spec body");
        assert!(p.contains(AGY_SHELL_NOTE));
        assert!(p.contains("Windows PowerShell 5.1"));
        let c = worker_prompt("TASK-1", "claude-code", "spec body");
        assert!(!c.contains(AGY_SHELL_NOTE));
        assert!(c.contains("complete_task"));
    }

    #[test]
    fn a_short_task_body_reaches_the_worker_whole() {
        assert_eq!(
            clip_spec("goal: do the thing", SPEC_MAX_CHARS),
            "goal: do the thing"
        );
    }

    #[test]
    fn a_long_task_body_keeps_its_head_and_tail_and_marks_the_trim() {
        let body = format!(
            "HEAD-GOAL\n{}- {}\nTAIL-EVENT",
            "x".repeat(20_000),
            "y".repeat(100)
        );
        let clipped = clip_spec(&body, SPEC_MAX_CHARS);
        assert!(clipped.starts_with("HEAD-GOAL"));
        assert!(clipped.ends_with("TAIL-EVENT"));
        assert!(clipped.contains("characters of task history trimmed"));
        assert!(clipped.chars().count() <= SPEC_MAX_CHARS + 200);
    }

    #[test]
    fn a_log_over_the_cap_is_rotated_once_and_a_tail_read_starts_at_a_line() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("TASK-1.log");
        fs::write(&path, "small").unwrap();
        assert!(!rotate_log(&path));

        let big = vec![b'z'; (LOG_MAX_BYTES + 1) as usize];
        fs::write(&path, &big).unwrap();
        assert!(rotate_log(&path));
        assert!(!path.exists());
        assert!(d.path().join("TASK-1.log.1").exists());

        let lines = d.path().join("lines.log");
        fs::write(&lines, "first line\nsecond line\nthird line\n").unwrap();
        let tail = read_log_tail(&lines, 20);
        assert!(tail.starts_with("[... log truncated to its last 20 bytes ...]"));
        assert!(tail.ends_with("third line\n"));
        assert!(!tail.contains("first line"));
        assert_eq!(
            read_log_tail(&lines, 4096),
            "first line\nsecond line\nthird line\n"
        );
        assert_eq!(read_log_tail(&d.path().join("missing.log"), 4096), "");
    }

    #[test]
    fn renders_claude_stream_events() {
        let a = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Reading files"},{"type":"tool_use","name":"Read","input":{"file_path":"a.rs"}}]}}"#;
        let out = render_claude_event(a);
        assert_eq!(out[0], "Reading files");
        assert!(out[1].starts_with("> Read"));
        let r = r#"{"type":"result","subtype":"success","result":"All done","num_turns":3,"total_cost_usd":0.0123}"#;
        assert!(render_claude_event(r)[0].contains("All done"));
        assert_eq!(
            render_claude_event("plain text"),
            vec!["plain text".to_string()]
        );
    }

    #[test]
    fn the_watcher_starts_only_pending_headless_work_with_a_folder() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::new(d.path().join("vault"));
        v.scaffold().unwrap();
        let repo = d.path().join("repo");
        fs::create_dir_all(&repo).unwrap();
        let mk = |agent: &str, with_repo: bool| {
            let mut instructions = "do it".to_string();
            if with_repo {
                instructions.push_str(&format!("\n\nRepository: {}", repo.display()));
            }
            v.delegate_task(DelegateArgs {
                depends_on: Vec::new(),
                title: format!("{agent} {with_repo}"),
                assigned_to: agent.into(),
                creator: "test".into(),
                project: "repo".into(),
                context_files: Vec::new(),
                instructions,
                priority: "high".into(),
            })
            .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let cc = mk("claude-code", true);
        let _no_folder = mk("claude-code", false);
        let q = mk("qoder", true);
        let _human = mk("human", true);
        let claimed = mk("antigravity", true);
        v.claim_task(&claimed, "antigravity").unwrap();
        let tasks = v.fetch_pending_tasks("all").unwrap();
        let got = auto_start_candidates(&tasks, |_| true, |b| workdir_from_body(b).is_some());
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.contains(&(cc, "claude-code".to_string())), "{got:?}");
        assert!(got.contains(&(q, "qoder".to_string())), "{got:?}");
        assert!(
            auto_start_candidates(&tasks, |_| false, |_| true).is_empty(),
            "nothing starts for an agent whose CLI is missing"
        );
    }

    #[test]
    fn the_watcher_skips_work_without_its_own_worktree() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::new(d.path().join("vault"));
        v.scaffold().unwrap();
        let repo = d.path().join("repo");
        let wt = repo.join(".worktrees").join("M-001-1");
        fs::create_dir_all(&wt).unwrap();
        let mk = |title: &str, extra: String| {
            v.delegate_task(DelegateArgs {
                depends_on: Vec::new(),
                title: title.into(),
                assigned_to: "claude-code".into(),
                creator: "test".into(),
                project: "repo".into(),
                context_files: Vec::new(),
                instructions: format!("do it\n\nRepository: {}{extra}", repo.display()),
                priority: "high".into(),
            })
            .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let mission = mk("mission", format!("\nWorktree: {}", wt.display()));
        let _shared = mk("shared checkout", String::new());
        let _gone = mk(
            "worktree gone",
            format!("\nWorktree: {}", repo.join("missing").display()),
        );
        let tasks = v.fetch_pending_tasks("all").unwrap();
        let got = auto_start_candidates(&tasks, |_| true, |b| worktree_from_body(b).is_some());
        assert_eq!(got, vec![(mission, "claude-code".to_string())]);
    }

    #[test]
    fn an_unattended_worker_is_refused_without_a_worktree() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        let wt = repo.join(".worktrees").join("M-001-1");
        fs::create_dir_all(&wt).unwrap();
        let shared = format!("do it\n\nRepository: {}", repo.display());
        let why = unattended_refusal("TASK-001", &shared).expect("a shared checkout is refused");
        assert!(why.contains("TASK-001") && why.contains("no Worktree line"));
        // The folder still resolves, so a start the owner watches keeps working.
        assert_eq!(workdir_from_body(&shared).unwrap(), repo);

        let gone = format!("{shared}\nWorktree: {}", repo.join("missing").display());
        let why = unattended_refusal("TASK-002", &gone).expect("a missing worktree is refused");
        assert!(why.contains("does not exist"));

        let ok = format!(
            "{shared}\nWorktree: {}\nBranch: agentos/M-001-1",
            wt.display()
        );
        assert_eq!(unattended_refusal("TASK-003", &ok), None);
        assert_eq!(worktree_from_body(&ok).unwrap(), wt);
    }

    fn env_of(pairs: &[(&str, &str)]) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect()
    }

    fn env_get(env: &[(std::ffi::OsString, std::ffi::OsString)], key: &str) -> Vec<String> {
        env.iter()
            .filter(|(k, _)| k.to_str().is_some_and(|k| k.eq_ignore_ascii_case(key)))
            .map(|(_, v)| v.to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn a_worker_inherits_nothing_but_the_allowlist() {
        let base = env_of(&[
            ("Path", "C:\\inherited"),
            ("USERPROFILE", "C:\\Users\\x"),
            ("ANTHROPIC_API_KEY", "sk-secret"),
            ("GH_TOKEN", "ghp-secret"),
            ("NOTION_API_KEY", "ntn-secret"),
            ("OPENROUTER_API_KEY", "sk-or-secret"),
            ("AGENTOS_HUB_TOKEN", "someone-elses-identity"),
            ("AGENTOS_REPO", "inherited-repo"),
            ("AGENTOS_UNATTENDED", "0"),
        ]);
        let vault = Path::new("C:\\vault");
        let env = worker_env(base, "agentos-sandbox-1", vault, "C:\\found".into(), true);
        for secret in [
            "ANTHROPIC_API_KEY",
            "GH_TOKEN",
            "NOTION_API_KEY",
            "OPENROUTER_API_KEY",
            "AGENTOS_HUB_TOKEN",
        ] {
            assert!(env_get(&env, secret).is_empty(), "{secret} was passed on");
        }
        assert_eq!(env_get(&env, "USERPROFILE"), ["C:\\Users\\x"]);
        assert_eq!(
            env_get(&env, "PATH"),
            ["C:\\found"],
            "one PATH: the search path, not the inherited one"
        );
        assert_eq!(env_get(&env, "AGENTOS_VAULT"), ["C:\\vault"]);
    }

    #[test]
    fn a_worker_declares_its_repo_and_that_nobody_watches() {
        let vault = Path::new("C:\\vault");
        let inherited = env_of(&[("AGENTOS_REPO", "other"), ("AGENTOS_UNATTENDED", "0")]);
        let env = worker_env(
            inherited.clone(),
            "agentos-sandbox-1",
            vault,
            "p".into(),
            true,
        );
        assert_eq!(env_get(&env, "AGENTOS_REPO"), ["agentos-sandbox-1"]);
        assert_eq!(env_get(&env, "AGENTOS_UNATTENDED"), ["1"]);

        // A start the owner made by hand and watches: same clean environment, no marker.
        let env = worker_env(
            inherited.clone(),
            "agentos-sandbox-1",
            vault,
            "p".into(),
            false,
        );
        assert_eq!(env_get(&env, "AGENTOS_REPO"), ["agentos-sandbox-1"]);
        assert!(env_get(&env, "AGENTOS_UNATTENDED").is_empty());

        // A task outside any project declares none, and never keeps an inherited one.
        for project in ["general", "", "  "] {
            let env = worker_env(inherited.clone(), project, vault, "p".into(), true);
            assert!(env_get(&env, "AGENTOS_REPO").is_empty(), "{project:?}");
        }
        assert_eq!(repo_slug(" agentos-studio "), Some("agentos-studio"));
    }

    #[test]
    fn the_preferred_headless_agent_is_claude_then_antigravity_then_hermes() {
        assert_eq!(best_headless("qoder", |_| true), Some("claude-code"));
        assert_eq!(best_headless("claude-code", |_| true), Some("antigravity"));
        assert_eq!(best_headless("qoder", |a| a == "hermes"), Some("hermes"));
        assert_eq!(best_headless("qoder", |_| false), None);
        assert!(is_headless("antigravity") && is_headless("qoder"));
        assert!(!is_headless("human"));
    }

    #[test]
    fn the_qoder_cli_resolves_override_then_qodercli_then_qoder() {
        let no_file = |_: &Path| false;
        let has = |p: &Path| p == Path::new("C:/bin/qodercli.exe");
        let find = |name: &str| match name {
            "qodercli" => Some(PathBuf::from("C:/bin/qodercli.exe")),
            "qoder" => Some(PathBuf::from("C:/bin/qoder.exe")),
            "custom" => Some(PathBuf::from("C:/bin/custom.exe")),
            _ => None,
        };
        assert_eq!(
            resolve_qoder_cli(Some("C:/bin/qoder.exe"), find, |p| {
                p == Path::new("C:/bin/qoder.exe")
            }),
            Some(PathBuf::from("C:/bin/qoder.exe")),
            "an existing override path wins"
        );
        assert_eq!(
            resolve_qoder_cli(Some("custom"), find, no_file),
            Some(PathBuf::from("C:/bin/custom.exe")),
            "an override tool name is looked up on PATH"
        );
        assert_eq!(
            resolve_qoder_cli(Some("missing"), find, no_file),
            Some(PathBuf::from("C:/bin/qodercli.exe")),
            "a missing override falls back to the standard lookup"
        );
        assert_eq!(
            resolve_qoder_cli(None, find, has),
            Some(PathBuf::from("C:/bin/qodercli.exe"))
        );
        let only_qoder = |name: &str| (name == "qoder").then(|| PathBuf::from("C:/bin/qoder.exe"));
        assert_eq!(
            resolve_qoder_cli(None, only_qoder, no_file),
            Some(PathBuf::from("C:/bin/qoder.exe")),
            "the native qoder command is the second choice"
        );
        assert_eq!(resolve_qoder_cli(None, |_| None, no_file), None);
        assert_eq!(resolve_qoder_cli(Some("  "), |_| None, no_file), None);
    }

    #[test]
    fn qoder_allow_rules_expand_a_bare_mcp_server_and_dedupe() {
        let rules = qoder_allow_rules(&[
            "mcp__agentos-hub".into(),
            "mcp__agentos-hub__recall".into(),
            " Bashing ".into(),
            "".into(),
            "mcp__".into(),
            "mcp__agentos-hub__*".into(),
        ]);
        assert_eq!(
            rules,
            vec![
                "mcp__agentos-hub__*".to_string(),
                "mcp__agentos-hub__recall".to_string(),
                "Bashing".to_string()
            ]
        );
    }

    #[test]
    fn a_qoder_worker_runs_print_mode_with_an_explicit_allowlist_and_never_skips_permissions() {
        let allowed = crate::routing::claude_allowed_tools(&["Bash(npm test*)".into()]);
        let a = qoder_args(&allowed, Some("qwen3-coder-plus"), Some("high"));
        assert_eq!(&a[..2], ["-p", "--output-format"]);
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--output-format" && w[1] == "stream-json"));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--permission-mode" && w[1] == "accept_edits"));
        assert!(a.iter().any(|x| x == "--no-session-persistence"));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--model" && w[1] == "qwen3-coder-plus"));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--reasoning-effort" && w[1] == "high"));
        let idx = a.iter().position(|x| x == "--allowed-tools").unwrap();
        let rules = &a[idx + 1];
        assert!(rules.contains("mcp__agentos-hub__*"), "{rules}");
        assert!(rules.contains("Bash(git *)"), "{rules}");
        assert!(rules.contains("Bash(npm test*)"), "{rules}");
        assert_eq!(a.iter().filter(|x| *x == "--allowed-tools").count(), 1);
        assert!(rules.contains(','));
        assert_eq!(rules.matches("mcp__agentos-hub__*").count(), 1);
        for bad in [
            "--yolo",
            "--dangerously-skip-permissions",
            "bypass_permissions",
        ] {
            assert!(
                !a.iter().any(|x| x == bad || x.contains(bad)),
                "{bad} in {a:?}"
            );
        }
    }

    #[test]
    fn a_qoder_ask_turn_is_text_only_and_stays_on_the_default_permission_mode() {
        let allowed: Vec<String> = ["mcp__agentos-hub__recall".into(), "Read".into()].to_vec();
        let a = qoder_ask_args(&allowed, None);
        assert_eq!(&a[..2], ["-p", "--output-format"]);
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--output-format" && w[1] == "text"));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--permission-mode" && w[1] == "default"));
        assert!(a.windows(2).any(|w| w[0] == "--max-turns" && w[1] == "12"));
        let idx = a.iter().position(|x| x == "--allowed-tools").unwrap();
        assert_eq!(a[idx + 1], "mcp__agentos-hub__recall,Read");
        assert!(!a.iter().any(|x| x == "--model"));
        for bad in [
            "--yolo",
            "bypass_permissions",
            "--dangerously-skip-permissions",
        ] {
            assert!(!a.iter().any(|x| x.contains(bad)), "{bad} in {a:?}");
        }
        assert!(qoder_ask_args(&[], Some("qwen3-coder-plus"))
            .windows(2)
            .any(|w| w[0] == "--model" && w[1] == "qwen3-coder-plus"));
    }

    #[test]
    fn agy_models_are_parsed_from_the_cli_list() {
        let out = "Fetching available models...\ngemini-4-argon-medium\tGemini 4 Argon (Medium)\ngemini-4-hydrogen-medium\tGemini 4 Hydrogen (Medium)\n";
        let m = parse_agy_models(out);
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[1],
            (
                "gemini-4-hydrogen-medium".into(),
                "Gemini 4 Hydrogen (Medium)".into()
            )
        );
        let a = agy_args(Path::new("s.json"), Some("gemini-4-hydrogen-medium"));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--model" && w[1] == "gemini-4-hydrogen-medium"));
    }

    #[test]
    fn an_antigravity_worker_reads_one_turn_and_never_skips_permissions() {
        let a = agy_args(Path::new("C:/logs/TASK-001.agy-settings.json"), None);
        assert!(!a.iter().any(|x| x.contains("dangerously")));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--input-format" && w[1] == "stream-json"));
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--settings" && w[1].ends_with(".json")));
        let line = agy_input("line one\n\"quoted\"");
        assert!(
            line.ends_with('\n') && line.matches('\n').count() == 1,
            "one NDJSON line"
        );
        let v: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(v["message"]["content"], "line one\n\"quoted\"");
        let s: Value =
            serde_json::from_str(&agy_settings(&["command(regex:git .*)".into()])).unwrap();
        assert_eq!(s["permissions"]["allow"][0], "command(regex:git .*)");

        let tool = r#"{"event":"step_update","step_update":{"state":"DONE","step_type":"tool","tool_info":{"name":"run_command","parameters":{"CommandLine":"git status"}}}}"#;
        assert!(render_agy_event(tool)[0].starts_with("> run_command"));
        let res = r#"{"event":"result","result":{"status":"SUCCESS","num_turns":2,"denied_actions":[{"action":"command"}]}}"#;
        let r = &render_agy_event(res)[0];
        assert!(r.contains("SUCCESS") && r.contains("denied"), "{r}");
    }

    #[test]
    fn a_claude_worker_never_skips_permissions() {
        let allowed = crate::routing::claude_allowed_tools(&["Bash(npm test*)".into()]);
        let a = claude_args(&allowed, Some("claude-opus-5-5"));
        assert!(!a.iter().any(|x| x.contains("dangerously")));
        assert!(!a.iter().any(|x| x == "bypassPermissions"));
        let i = a.iter().position(|x| x == "--allowedTools").unwrap();
        assert_eq!(&a[i + 1..], allowed.as_slice(), "the allowlist is the tail");
        assert!(a
            .windows(2)
            .any(|w| w[0] == "--model" && w[1] == "claude-opus-5-5"));
        assert!(!claude_args(&allowed, None).contains(&"--model".to_string()));
    }

    #[test]
    fn finds_repository_line() {
        let d = tempfile::tempdir().unwrap();
        let body = format!(
            "## Instructions\nDo it\n\nRepository: {}\n",
            d.path().display()
        );
        assert_eq!(repo_from_body(&body).unwrap(), d.path());
        assert!(repo_from_body("Repository: Z:/does/not/exist").is_none());
        assert!(repo_from_body("no repository line").is_none());
    }

    #[test]
    fn a_mission_task_names_its_mission() {
        let body = "Build it.\n\nMission: M-158. Role: implementer. Provider: default.\n";
        assert_eq!(mission_from_body(body).as_deref(), Some("M-158"));
        assert_eq!(mission_from_body("Mission: m-006"), Some("M-006".into()));
        assert!(mission_from_body("Part of goal G-003: build it").is_none());
        assert!(mission_from_body("ordinary bus work").is_none());
    }

    #[test]
    fn a_worker_that_changed_nothing_leaves_its_mission_task_open() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::new(d.path().join("vault"));
        v.scaffold().unwrap();
        let repo = d.path().join("repo");
        let wt = repo.join(".worktrees").join("m-001-1");
        fs::create_dir_all(&wt).unwrap();
        let id = v
            .delegate_task(DelegateArgs {
                depends_on: Vec::new(),
                title: "no-op".into(),
                assigned_to: "antigravity".into(),
                creator: "test".into(),
                project: "repo".into(),
                context_files: Vec::new(),
                instructions: format!(
                    "Do it.\n\nMission: M-001. Role: implementer. Provider: default.\n\nRepository: {}\nWorktree: {}\nBranch: agentos/m-001-1",
                    repo.display(),
                    wt.display()
                ),
                priority: "high".into(),
            })
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        v.claim_task(&id, "antigravity").unwrap();
        let note = close_after_worker_exit(&v, &id, "antigravity", "denied: [\"gh api\"]")
            .expect("a mission task is judged by its branch");
        assert!(note.contains("stays open for a retry"), "{note}");
        assert!(note.contains("gh api"), "the denial is named: {note}");
        assert_eq!(v.get_task(&id).unwrap().0.state, State::InProgress);
    }

    #[test]
    fn ordinary_bus_work_keeps_its_clean_exit_rule() {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::new(d.path().join("vault"));
        v.scaffold().unwrap();
        let id = v
            .delegate_task(DelegateArgs {
                depends_on: Vec::new(),
                title: "report".into(),
                assigned_to: "claude-code".into(),
                creator: "test".into(),
                project: "repo".into(),
                context_files: Vec::new(),
                instructions: format!("Check the logs.\n\nRepository: {}", d.path().display()),
                priority: "low".into(),
            })
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        v.claim_task(&id, "claude-code").unwrap();
        assert!(close_after_worker_exit(&v, &id, "claude-code", "").is_none());
    }

    #[test]
    fn a_worker_gets_the_verification_tools_its_goal_declares() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("package.json"), "{}").unwrap();
        std::fs::write(repo.join("Cargo.toml"), "").unwrap();
        std::fs::write(repo.join("pyproject.toml"), "").unwrap();
        let body_without_goal = format!("Repository: {}\n\nDo it\n", repo.display());
        // Build families alone are enough: a worker told to keep tests green needs the runners.
        let plain = worker_extra_tools(&body_without_goal);
        assert!(plain.contains(&"Bash(npm *)".to_string()), "{plain:?}");
        assert!(plain.contains(&"Bash(cargo *)".to_string()), "{plain:?}");
        assert!(
            !plain.iter().any(|r| r == "Bash(*)"),
            "never a general shell"
        );

        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let g = crate::goals::create(&crate::goals::NewGoal {
            outcome: "ship it".into(),
            repos: vec![repo.display().to_string()],
            checks: vec![
                crate::goals::Check {
                    kind: "command".into(),
                    target: "npm test".into(),
                    repo: None,
                },
                crate::goals::Check {
                    kind: "command".into(),
                    target: "python -m pytest".into(),
                    repo: None,
                },
                crate::goals::Check {
                    kind: "url".into(),
                    target: "https://example.com".into(),
                    repo: None,
                },
            ],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("full".into()),
        })
        .unwrap();
        let body = format!(
            "Repository: {}\n\nPart of goal {}: do it\n",
            repo.display(),
            g.id
        );
        assert_eq!(goal_from_body(&body).as_deref(), Some(g.id.as_str()));
        let extra = worker_extra_tools(&body);
        for want in ["Bash(npm *)", "Bash(python *)", "Bash(pytest *)"] {
            assert!(
                extra.contains(&want.to_string()),
                "missing {want}: {extra:?}"
            );
        }
        // The same rules reach Antigravity in its own syntax, and nothing wider leaks in.
        let agy = crate::routing::agy_allow_rules(&crate::routing::claude_allowed_tools(&extra));
        assert!(
            agy.contains(&"command(regex:npm .*)".to_string()),
            "{agy:?}"
        );
        assert!(!agy.iter().any(|r| r == "command(regex:.*)"), "{agy:?}");
        crate::store::set_test_db(None);
    }

    #[test]
    fn pack_args_apply_the_ceiling() {
        let spec = crate::agent_packs::parse_spec(
            r#"{"persona":"P.md","tools":["read","shell"],"disallowed_tools":["edit"],"model_policy":["agent-default"],"permission_mode":"plan","agents":["claude-code"],"unattended":true}"#,
        )
        .unwrap();
        let base: Vec<String> = ["Read", "Edit", "Bash(npm test)"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let c = crate::agent_packs::ceiling(
            &spec,
            "claude-code",
            &["fs.read".to_string(), "shell.exec".to_string()],
            &base,
            &|_, _| "allow".to_string(),
            true,
        );
        let a = claude_pack_args(&c, None);
        let at = |flag: &str| a.iter().position(|x| x == flag).unwrap();
        assert_eq!(a[at("--permission-mode") + 1], "plan");
        let allowed: Vec<&String> = a[at("--allowedTools") + 1..at("--disallowedTools")]
            .iter()
            .collect();
        assert_eq!(allowed, vec!["Read", "Bash(npm test)"]);
        assert!(a[at("--disallowedTools")..].contains(&"Edit".to_string()));
        assert!(!a
            .iter()
            .any(|x| x == "bypassPermissions" || x == "--dangerously-skip-permissions"));
    }
}
