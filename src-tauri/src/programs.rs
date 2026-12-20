//! Programs: one large job split into parallel threads with one shared memory.
//!
//! A Program is the owner's version of a coordinated multi-thread job. The threads are ordinary
//! missions (tagged `missions.program_id`), so they inherit worktrees, review, the merge gate and
//! recovery unchanged. What the Program adds is the coordination layer: a plan that favours
//! independent threads, a memory table that every worker prompt carries and the owner can pin,
//! correct and export, a vault note under `01_Projects/Programs/`, and a result entry recorded the
//! moment a thread's pull request merges.

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::goals::{self, Check, Goal, NewGoal};
use crate::missions::Mission;
use crate::planner::{self, PlannedTask};
use crate::store;

pub const STATUSES: [&str; 7] = [
    "planning",
    "awaiting",
    "running",
    "verifying",
    "paused",
    "done",
    "failed",
];
pub const KINDS: [&str; 6] = ["brief", "decision", "finding", "gotcha", "result", "note"];

/// How many characters of memory a worker prompt carries. The full board is in the vault note.
pub const MEMORY_BLOCK_MAX: usize = 3500;
const ENTRY_BODY_MAX: usize = 300;
const MEMORY_ROWS: usize = 200;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub brief: String,
    pub repos: Vec<String>,
    pub checks: Vec<Check>,
    pub goal_id: Option<String>,
    pub status: String,
    pub autonomy: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One shared-memory entry. `thread_id` is the mission that wrote it, empty for program notes.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MemoryEntry {
    pub id: i64,
    pub program_id: String,
    pub thread_id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub author: String,
    pub pinned: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A Program with everything the board and the outline show.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramView {
    #[serde(flatten)]
    pub program: Program,
    pub memory: Vec<MemoryEntry>,
    pub threads: Vec<Mission>,
    pub open_threads: usize,
    pub done_threads: usize,
    /// The goal's status once planning ran, so the board follows the executor.
    pub goal_status: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NewProgram {
    pub name: String,
    pub brief: String,
    pub repos: Vec<String>,
    pub checks: Vec<Check>,
    pub autonomy: Option<String>,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn next_id(c: &Connection) -> Result<String> {
    let mut st = c.prepare("SELECT id FROM programs")?;
    let max = st
        .query_map([], |r| r.get::<_, String>(0))?
        .flatten()
        .filter_map(|id| id.strip_prefix("P-").and_then(|n| n.parse::<i64>().ok()))
        .max()
        .unwrap_or(0);
    Ok(format!("P-{:03}", max + 1))
}

fn program_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Program> {
    Ok(Program {
        id: r.get(0)?,
        name: r.get(1)?,
        brief: r.get(2)?,
        repos: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
        checks: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
        goal_id: r.get(5)?,
        status: r.get(6)?,
        autonomy: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

const PROGRAM_COLS: &str =
    "id, name, brief, repos, checks, goal_id, status, autonomy, created_at, updated_at";

fn memory_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryEntry> {
    Ok(MemoryEntry {
        id: r.get(0)?,
        program_id: r.get(1)?,
        thread_id: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        body: r.get(5)?,
        author: r.get(6)?,
        pinned: r.get::<_, i64>(7)? != 0,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

const MEMORY_COLS: &str =
    "id, program_id, thread_id, kind, title, body, author, pinned, created_at, updated_at";

pub fn get(id: &str) -> Result<Option<Program>> {
    let c = store::open()?;
    Ok(c.query_row(
        &format!("SELECT {PROGRAM_COLS} FROM programs WHERE id = ?1"),
        params![id],
        program_row,
    )
    .optional()?)
}

/// Every program, newest activity first.
pub fn list(limit: usize) -> Result<Vec<Program>> {
    let c = store::open()?;
    let mut st = c.prepare(&format!(
        "SELECT {PROGRAM_COLS} FROM programs ORDER BY updated_at DESC LIMIT ?1"
    ))?;
    let rows = st.query_map(params![limit.clamp(1, 500) as i64], program_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Create a Program and the Goal that will execute it. The goal starts in `planning`, exactly like
/// one created from the Goals form; `plan` fills it with threads.
pub fn create(input: &NewProgram) -> Result<Program> {
    let name = input.name.trim();
    if name.is_empty() {
        bail!("give the program a name");
    }
    let brief = input.brief.trim();
    if brief.is_empty() {
        bail!("a program needs a brief: what is the job, in full sentences");
    }
    let g = goals::create(&NewGoal {
        outcome: brief.to_string(),
        repos: input.repos.clone(),
        checks: input.checks.clone(),
        budget_usd: 0.0,
        deadline: None,
        autonomy: input.autonomy.clone(),
    })?;
    let c = store::open()?;
    let id = next_id(&c)?;
    let t = now();
    c.execute(
        "INSERT INTO programs (id, name, brief, repos, checks, goal_id, status, autonomy,
                               created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'planning', ?7, ?8, ?8)",
        params![
            id,
            name,
            brief,
            serde_json::to_string(&g.repos)?,
            serde_json::to_string(&g.checks)?,
            g.id,
            g.autonomy,
            t
        ],
    )?;
    remember(&id, "brief", name, brief, "you", "")
        .with_context(|| format!("recording the brief of {id}"))?;
    get(&id)?.ok_or_else(|| anyhow::anyhow!("program vanished after insert"))
}

/// Pause or resume a program: the status is copied to its goal so the scheduler follows.
pub fn set_status(id: &str, status: &str) -> Result<Program> {
    if !STATUSES.contains(&status) {
        bail!("unknown program status '{status}'");
    }
    let p = get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))?;
    let t = now();
    let c = store::open()?;
    c.execute(
        "UPDATE programs SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, t, id],
    )?;
    if let Some(goal_id) = p.goal_id.as_deref() {
        if status == "paused" {
            let _ = goals::set_status(
                goal_id,
                &["planning", "awaiting", "running"],
                "paused",
                "Paused with its program.",
            );
        } else if status == "running" {
            let _ = goals::set_status(goal_id, &["paused"], "running", "Resumed with its program.");
        }
    }
    get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))
}

/// The triage task the decomposer reads for a program: the brief, where the work happens, and
/// rules that keep threads independent instead of serialising same-file work. Pure.
pub fn triage_body(p: &Program, folders: &[(String, Option<std::path::PathBuf>)]) -> String {
    let mut b = format!("Job: {}\n\nRepositories:\n", p.brief.trim());
    for (slug, dir) in folders {
        match dir {
            Some(d) => b.push_str(&format!("- {slug} ({})\n", d.display())),
            None => b.push_str(&format!("- {slug}\n")),
        }
    }
    b.push_str("\nDefinition of done (checked by Studio after the last merge):\n");
    for c in &p.checks {
        let at = c
            .repo
            .as_deref()
            .filter(|r| !r.is_empty())
            .map(|r| format!(" in {r}"))
            .unwrap_or_default();
        b.push_str(&format!("- {}: {}{at}\n", c.kind, c.target));
    }
    b.push_str(
        "\nRules for the plan (a Program: the threads run in parallel):\n\
- Split the job into 2 to 6 threads. Each thread is one pull request in ONE repository above; \
start its body with a line `Repository: <slug>` naming it.\n\
- Threads are independent by default. Add a dependency only when a later thread needs an artifact \
another thread produces, and say which artifact in both bodies.\n\
- Threads may touch the same repository: each runs in its own worktree and Studio merges them one \
at a time. Order threads only when one would invalidate the other's change.\n\
- End each thread body with a section `Acceptance criteria:` listing what a reviewer checks.\n\
- Workers do not merge: AgentOS Studio reviews and merges each pull request.\n",
    );
    b
}

fn mirror(p: &Program, g: &Goal, tasks: &[PlannedTask]) -> Result<Vec<Mission>> {
    if tasks.is_empty() {
        bail!("the plan has no threads");
    }
    let dod: String = g
        .checks
        .iter()
        .map(|c| format!("- {}: {}", c.kind, c.target))
        .collect::<Vec<_>>()
        .join("\n");
    let mut made: Vec<(String, Mission)> = Vec::new();
    for t in tasks {
        let repo = planner::task_repo(&t.body, &g.repos).unwrap_or_else(|| g.repos[0].clone());
        let acceptance = planner::acceptance_of(&t.body).unwrap_or_else(|| {
            format!(
                "The thread below is done as written, with tests where code changed.\n\nThe program's definition of done:\n{dod}"
            )
        });
        let goal_text = format!(
            "{}\n\n{}\n\nThread of program {}: {}",
            t.title,
            t.body,
            p.id,
            p.brief.chars().take(280).collect::<String>()
        );
        let m = crate::router::create_mission(
            &repo,
            &goal_text,
            &acceptance,
            "implementer",
            crate::assign::AUTO,
            "",
            "",
            0.0,
        )?;
        goals::attach(&g.id, &m.id)?;
        crate::missions::set_program(&m.id, &p.id)?;
        let deps: Vec<String> = t
            .parents
            .iter()
            .filter_map(|k| {
                made.iter()
                    .find(|(key, _)| key == k)
                    .map(|(_, m)| m.id.clone())
            })
            .collect();
        if !deps.is_empty() {
            planner::set_dependencies(&m.id, &deps)?;
        }
        made.push((t.key.clone(), m));
    }
    Ok(made.into_iter().map(|(_, m)| m).collect())
}

/// Plan a program in `planning`: decompose with the parallel rules, mirror the threads, then let
/// the goal run (or wait at Watch). A failure leaves the program in planning with the reason.
pub fn plan(v: &crate::vault::Vault, id: &str) -> Result<Program> {
    let p = get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))?;
    if p.status != "planning" {
        bail!(
            "{id} is {}; only a program in planning is planned",
            p.status
        );
    }
    if !crate::missions::for_program(id)?.is_empty() {
        bail!("{id} already has threads");
    }
    let goal_id = p
        .goal_id
        .clone()
        .ok_or_else(|| anyhow::anyhow!("{id} has no goal to execute it"))?;
    let g = goals::get(&goal_id)?.ok_or_else(|| anyhow::anyhow!("no goal '{goal_id}'"))?;
    if g.status != "planning" {
        bail!(
            "the goal of {id} is {}; reopen or recreate the program",
            g.status
        );
    }
    let folders: Vec<(String, Option<std::path::PathBuf>)> = g
        .repos
        .iter()
        .map(|r| (r.clone(), crate::review_agent::project_dir(r)))
        .collect();
    let body = triage_body(&p, &folders);
    let planned = planner::decompose_custom(&g, &body).and_then(|tasks| mirror(&p, &g, &tasks));
    let (status, note) = match planned {
        Ok(threads) => {
            let n = threads.len();
            if goals::plan_needs_approval(&g.autonomy) {
                (
                    "awaiting",
                    format!("Planned {n} threads. Watch: approve the plan to start."),
                )
            } else {
                ("running", format!("Planned {n} threads."))
            }
        }
        Err(e) => {
            let _ = remember(
                id,
                "gotcha",
                "Planning failed",
                &format!("{e:#}. Plan again to retry."),
                "agentos-studio",
                "",
            );
            let _ = write_note(v, id);
            return Err(e);
        }
    };
    goals::set_status(&g.id, &["planning"], status, &note)?;
    let c = store::open()?;
    c.execute(
        "UPDATE programs SET status = ?1, updated_at = ?2 WHERE id = ?3",
        params![status, now(), id],
    )?;
    let _ = goals::write_note(v, &goal_id);
    let _ = write_note(v, id);
    get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))
}

/// Run the planner off the caller's thread (a decomposition takes about half a minute).
pub fn plan_in_background(vault_root: std::path::PathBuf, id: String) {
    std::thread::spawn(move || {
        let v = crate::vault::Vault::new(&vault_root);
        if let Err(e) = plan(&v, &id) {
            eprintln!("programs: {id}: {e:#}");
        }
    });
}

/// Approve a Watch program's plan: the goal moves to running; threads still wait for their clicks.
pub fn approve(id: &str) -> Result<Program> {
    let p = get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))?;
    let goal_id = p
        .goal_id
        .clone()
        .ok_or_else(|| anyhow::anyhow!("{id} has no goal"))?;
    let _ = planner::approve(&goal_id)?;
    let c = store::open()?;
    c.execute(
        "UPDATE programs SET status = 'running', updated_at = ?1 WHERE id = ?2",
        params![now(), id],
    )?;
    get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))
}

// ---------------------------------------------------------------------------------------------
// Shared memory

/// Add one entry. `kind` must be one of KINDS; `thread_id` names the mission that wrote it.
pub fn remember(
    program_id: &str,
    kind: &str,
    title: &str,
    body: &str,
    author: &str,
    thread_id: &str,
) -> Result<i64> {
    if !KINDS.contains(&kind) {
        bail!("unknown memory kind '{kind}'; use brief, decision, finding, gotcha, result or note");
    }
    let title = title.trim();
    if title.is_empty() {
        bail!("a memory entry needs a title");
    }
    get(program_id)?.ok_or_else(|| anyhow::anyhow!("no program '{program_id}'"))?;
    let c = store::open()?;
    let t = now();
    c.execute(
        "INSERT INTO program_memory (program_id, thread_id, kind, title, body, author, pinned,
                                     created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?7)",
        params![
            program_id,
            thread_id.trim(),
            kind,
            title.chars().take(200).collect::<String>(),
            body.trim().chars().take(4000).collect::<String>(),
            author.trim(),
            t
        ],
    )?;
    Ok(c.last_insert_rowid())
}

/// Correct the title or body of an entry. The author is kept: the edit is the owner's or the
/// writer's, and `updated_at` says when.
pub fn edit(id: i64, title: &str, body: &str) -> Result<MemoryEntry> {
    let title = title.trim();
    if title.is_empty() {
        bail!("a memory entry needs a title");
    }
    let c = store::open()?;
    let n = c.execute(
        "UPDATE program_memory SET title = ?1, body = ?2, updated_at = ?3 WHERE id = ?4",
        params![
            title.chars().take(200).collect::<String>(),
            body.trim().chars().take(4000).collect::<String>(),
            now(),
            id
        ],
    )?;
    if n == 0 {
        bail!("no memory entry {id}");
    }
    memory_by_id(&c, id)?.ok_or_else(|| anyhow::anyhow!("no memory entry {id}"))
}

fn memory_by_id(c: &Connection, id: i64) -> Result<Option<MemoryEntry>> {
    Ok(c.query_row(
        &format!("SELECT {MEMORY_COLS} FROM program_memory WHERE id = ?1"),
        params![id],
        memory_row,
    )
    .optional()?)
}

pub fn set_pinned(id: i64, pinned: bool) -> Result<MemoryEntry> {
    let c = store::open()?;
    let n = c.execute(
        "UPDATE program_memory SET pinned = ?1, updated_at = ?2 WHERE id = ?3",
        params![pinned as i64, now(), id],
    )?;
    if n == 0 {
        bail!("no memory entry {id}");
    }
    memory_by_id(&c, id)?.ok_or_else(|| anyhow::anyhow!("no memory entry {id}"))
}

pub fn forget(id: i64) -> Result<()> {
    let c = store::open()?;
    c.execute("DELETE FROM program_memory WHERE id = ?1", params![id])?;
    Ok(())
}

/// The program's memory, pinned first, then newest.
pub fn memory(program_id: &str) -> Result<Vec<MemoryEntry>> {
    let c = store::open()?;
    memory_in(&c, program_id)
}

fn memory_in(c: &Connection, program_id: &str) -> Result<Vec<MemoryEntry>> {
    let mut st = c.prepare(&format!(
        "SELECT {MEMORY_COLS} FROM program_memory WHERE program_id = ?1
         ORDER BY pinned DESC, created_at DESC, id DESC LIMIT ?2"
    ))?;
    let rows = st.query_map(params![program_id, MEMORY_ROWS as i64], memory_row)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn clip(s: &str, max: usize) -> String {
    let t = s.trim().replace('\n', " ");
    if t.chars().count() <= max {
        t
    } else {
        t.chars().take(max).collect::<String>() + " ..."
    }
}

/// The digest a worker prompt carries: the brief, every pinned entry, and the newest results,
/// decisions and gotchas other threads wrote. Pure.
pub fn render_memory_block(p: &Program, entries: &[MemoryEntry], thread_id: &str) -> String {
    let mut head = format!(
        "\n\nShared program memory for {} ({}): {}\nRead the full board at {}. Record what the next thread needs with the hub tool program_remember.",
        p.id,
        p.name,
        clip(&p.brief, 500),
        note_rel(&p.id)
    );
    let mut lines: Vec<String> = Vec::new();
    let mut used = head.chars().count();
    let mut push = |line: String, used: &mut usize| {
        let n = line.chars().count() + 1;
        if *used + n <= MEMORY_BLOCK_MAX {
            *used += n;
            lines.push(line);
        }
    };
    let pinned: Vec<&MemoryEntry> = entries.iter().filter(|e| e.pinned).collect();
    if !pinned.is_empty() {
        push("\nPinned:".into(), &mut used);
        for e in pinned {
            push(
                format!(
                    "- [{}] {}: {}",
                    e.kind,
                    e.title,
                    clip(&e.body, ENTRY_BODY_MAX)
                ),
                &mut used,
            );
        }
    }
    for kind in ["result", "decision", "gotcha", "finding"] {
        let mine: Vec<&MemoryEntry> = entries
            .iter()
            .filter(|e| !e.pinned && e.kind == kind && e.thread_id != thread_id)
            .collect();
        if mine.is_empty() {
            continue;
        }
        push(format!("\n{}:", label_for(kind)), &mut used);
        for e in mine.iter().take(6) {
            let who = if e.thread_id.is_empty() {
                e.author.clone()
            } else {
                format!("{} by {}", e.thread_id, e.author)
            };
            push(
                format!("- {}: {} ({})", e.title, clip(&e.body, ENTRY_BODY_MAX), who),
                &mut used,
            );
        }
    }
    head.push_str(&lines.join("\n"));
    head.push('\n');
    head
}

fn label_for(kind: &str) -> &'static str {
    match kind {
        "result" => "Results from earlier threads",
        "decision" => "Decisions",
        "gotcha" => "Gotchas",
        "finding" => "Findings",
        _ => "Notes",
    }
}

/// The Program a mission belongs to, empty when it is an ordinary mission.
pub fn program_of(mission_id: &str) -> Result<Option<String>> {
    let c = store::open()?;
    let found: Option<Option<String>> = c
        .query_row(
            "SELECT program_id FROM missions WHERE id = ?1",
            params![mission_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.flatten().filter(|p| !p.is_empty()))
}

/// The digest for one mission, read from the store. Empty when the mission is not a thread.
pub fn memory_block(program_id: &str, thread_id: &str) -> String {
    match get(program_id) {
        Ok(Some(p)) => match memory(program_id) {
            Ok(entries) => render_memory_block(&p, &entries, thread_id),
            Err(_) => String::new(),
        },
        _ => String::new(),
    }
}

/// Record a thread's outcome in the program memory once. A merged pull request is the moment the
/// rest of the program can act on it. Idempotent per mission through kv `program.result.<id>`.
pub fn record_thread_result(mission_id: &str, outcome: &str) -> Result<()> {
    let m = match crate::missions::get(mission_id)? {
        Some(m) => m,
        None => return Ok(()),
    };
    let Some(program_id) = program_of(mission_id)? else {
        return Ok(());
    };
    let marker = format!("program.result.{mission_id}");
    let c = store::open()?;
    if store::kv_get(&c, &marker)?.is_some() {
        return Ok(());
    }
    let first_line = m.goal.lines().next().unwrap_or("").trim();
    let pr = m.pr_url.as_deref().unwrap_or("no pull request");
    remember(
        &program_id,
        "result",
        &format!("{mission_id} {outcome}: {first_line}"),
        &format!(
            "Repository: {}\nPull request: {pr}\nThread goal: {}",
            m.repo, m.goal
        ),
        "agentos-studio",
        mission_id,
    )?;
    store::kv_set(&c, &marker, outcome)?;
    let _ = crate::reports::record_here(
        "program.thread_result",
        &m.repo,
        &format!("{mission_id} {outcome} in program {program_id}"),
        first_line,
        pr,
    );
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The vault note

/// Where a program's note lives.
pub fn note_rel(id: &str) -> String {
    format!("01_Projects/Programs/{id}.md")
}

/// The program board as Markdown: frontmatter, brief, memory by kind, threads with pull request
/// links, and the exchange timeline. Pure.
pub fn render_note(
    p: &Program,
    goal_status: Option<&str>,
    threads: &[Mission],
    memory: &[MemoryEntry],
    events: &[crate::agent_log::Event],
) -> String {
    let mut s = String::new();
    s.push_str("---\n");
    s.push_str("type: program\n");
    s.push_str(&format!("id: {}\n", p.id));
    s.push_str(&format!("status: {}\n", goal_status.unwrap_or(&p.status)));
    s.push_str(&format!("autonomy: {}\n", p.autonomy));
    s.push_str(&format!("repos: [{}]\n", p.repos.join(", ")));
    if let Some(g) = &p.goal_id {
        s.push_str(&format!("goal: {g}\n"));
    }
    s.push_str(&format!(
        "updated: {}\n",
        chrono::DateTime::from_timestamp(p.updated_at, 0)
            .map(|t| t.to_rfc3339())
            .unwrap_or_default()
    ));
    s.push_str("---\n\n");
    s.push_str(&format!("# {}: {}\n\n", p.id, p.name));
    s.push_str(&format!("{}\n", p.brief.trim()));
    s.push_str(&format!(
        "\nStatus: **{}**. Threads: {} ({} done). Memory entries: {}.\n",
        goal_status.unwrap_or(&p.status),
        threads.len(),
        threads.iter().filter(|m| m.status == "done").count(),
        memory.len()
    ));
    s.push_str("\n## Threads\n\n");
    if threads.is_empty() {
        s.push_str("No threads yet. Plan the program to split it.\n");
    }
    for m in threads {
        let pr = m
            .pr_url
            .as_deref()
            .map(|u| format!(", [pull request]({u})"))
            .unwrap_or_default();
        let mut line = m.goal.lines().next().unwrap_or("").trim().to_string();
        if line.chars().count() > 140 {
            line = line.chars().take(140).collect::<String>() + " ...";
        }
        s.push_str(&format!(
            "- {} ({}, {}): {}{pr}\n",
            m.id, m.status, m.agent, line
        ));
    }
    s.push_str("\n## Memory\n\n");
    if memory.is_empty() {
        s.push_str("Empty.\n");
    }
    for kind in KINDS {
        let rows: Vec<&MemoryEntry> = memory.iter().filter(|e| e.kind == kind).collect();
        if rows.is_empty() {
            continue;
        }
        s.push_str(&format!("### {}\n\n", label_for(kind)));
        for e in rows {
            let pin = if e.pinned { " (pinned)" } else { "" };
            let thread = if e.thread_id.is_empty() {
                String::new()
            } else {
                format!(", from {}", e.thread_id)
            };
            let at = chrono::DateTime::from_timestamp(e.created_at, 0)
                .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_default();
            s.push_str(&format!(
                "- **{}**{}: {}\n  - {} by {}{} at {}\n",
                e.title,
                pin,
                e.body.trim(),
                e.author,
                e.kind,
                thread,
                at
            ));
        }
        s.push('\n');
    }
    let relevant: Vec<&crate::agent_log::Event> = events
        .iter()
        .filter(|e| {
            e.mission_id
                .as_deref()
                .map(|m| threads.iter().any(|t| t.id == m))
                .unwrap_or(false)
        })
        .collect();
    s.push_str("## Exchanges\n\n");
    if relevant.is_empty() {
        s.push_str("None yet.\n");
    }
    for e in relevant.iter().rev().take(40).rev() {
        s.push_str(&format!(
            "- {} {} -> {}: {}\n",
            e.mission_id.as_deref().unwrap_or(""),
            e.kind,
            if e.to_agent.is_empty() {
                "program"
            } else {
                &e.to_agent
            },
            clip(&e.summary, 200)
        ));
    }
    s
}

fn events_of(threads: &[Mission]) -> Vec<crate::agent_log::Event> {
    let Ok(c) = store::open() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for m in threads {
        if let Ok(evs) = crate::agent_log::for_mission_in(&c, &m.id) {
            out.extend(evs);
        }
    }
    out.sort_by_key(|e| (e.at, e.id));
    out
}

/// Write or refresh the program's vault note. A failure is reported, never fatal to the program.
pub fn write_note(v: &crate::vault::Vault, id: &str) -> Result<()> {
    let p = get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))?;
    let threads = crate::missions::for_program(id)?;
    let mem = memory(id)?;
    let goal_status = p
        .goal_id
        .as_deref()
        .and_then(|g| goals::get(g).ok().flatten())
        .map(|g| g.status);
    let events = events_of(&threads);
    v.write_note(
        &note_rel(id),
        &render_note(&p, goal_status.as_deref(), &threads, &mem, &events),
    )?;
    Ok(())
}

/// Export the whole board as one portable Markdown bundle under the vault. Returns the path.
pub fn export(v: &crate::vault::Vault, id: &str) -> Result<String> {
    let p = get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))?;
    let threads = crate::missions::for_program(id)?;
    let mem = memory(id)?;
    let goal_status = p
        .goal_id
        .as_deref()
        .and_then(|g| goals::get(g).ok().flatten())
        .map(|g| g.status);
    let events = events_of(&threads);
    let mut body = render_note(&p, goal_status.as_deref(), &threads, &mem, &events);
    body.push_str("\n## Thread briefs\n\n");
    for m in &threads {
        body.push_str(&format!(
            "### {} ({})\n\n{}\n\nAcceptance criteria:\n{}\n\n",
            m.id,
            m.status,
            m.goal.trim(),
            m.acceptance.trim()
        ));
    }
    body.push_str("\n## Memory index\n\n");
    for e in &mem {
        body.push_str(&format!(
            "| {} | {} | {} | {} | pinned {} |\n",
            e.id, e.kind, e.title, e.author, e.pinned
        ));
    }
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let rel = format!("01_Projects/Programs/Exports/{}-{stamp}.md", p.id);
    v.write_note(&rel, &body)?;
    Ok(format!("{}/{}", v.root.display(), rel))
}

/// One program with its memory and threads.
pub fn view(id: &str) -> Result<ProgramView> {
    let mut program = get(id)?.ok_or_else(|| anyhow::anyhow!("no program '{id}'"))?;
    let threads = crate::missions::for_program(id)?;
    let memory = memory(id)?;
    let open = threads
        .iter()
        .filter(|m| !matches!(m.status.as_str(), "done" | "failed"))
        .count();
    let done = threads.iter().filter(|m| m.status == "done").count();
    let goal_status = program
        .goal_id
        .as_deref()
        .and_then(|g| goals::get(g).ok().flatten())
        .map(|g| g.status);
    if let Some(gs) = goal_status.as_deref() {
        if STATUSES.contains(&gs) && program.status != gs {
            let c = store::open()?;
            c.execute(
                "UPDATE programs SET status = ?1, updated_at = ?2 WHERE id = ?3",
                params![gs, now(), id],
            )?;
            program.status = gs.to_string();
        }
    }
    Ok(ProgramView {
        program,
        memory,
        threads,
        open_threads: open,
        done_threads: done,
        goal_status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_db<T>(f: impl FnOnce() -> T) -> T {
        let d = tempfile::tempdir().unwrap();
        store::set_test_db(Some(d.path().join("studio.db")));
        let out = f();
        store::set_test_db(None);
        out
    }

    fn program() -> Program {
        create(&NewProgram {
            name: "Ship the probe".into(),
            brief: "Add a health probe endpoint, document it, and wire the monitor".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            autonomy: Some("ask".into()),
        })
        .unwrap()
    }

    #[test]
    fn create_makes_a_program_and_its_goal() {
        with_db(|| {
            let p = program();
            assert_eq!(p.id, "P-001");
            assert_eq!(p.status, "planning");
            assert_eq!(p.autonomy, "ask");
            let g = goals::get(p.goal_id.as_deref().unwrap()).unwrap().unwrap();
            assert_eq!(g.outcome, p.brief);
            let all = list(10).unwrap();
            assert_eq!(all.len(), 1);
            let mem = memory(&p.id).unwrap();
            assert_eq!(mem.len(), 1);
            assert_eq!(mem[0].kind, "brief");
            assert!(create(&NewProgram::default()).is_err());
        });
    }

    #[test]
    fn memory_round_trips_pins_and_corrects() {
        with_db(|| {
            let p = program();
            let a = remember(
                &p.id,
                "finding",
                "probe needs auth",
                "the route 401s without a token",
                "qoder",
                "M-001",
            )
            .unwrap();
            let b = remember(
                &p.id,
                "decision",
                "one endpoint",
                "POST /probe only",
                "hermes",
                "",
            )
            .unwrap();
            assert!(remember(&p.id, "gossip", "x", "y", "z", "").is_err());
            assert!(remember(&p.id, "note", "  ", "y", "z", "").is_err());
            set_pinned(a, true).unwrap();
            let mem = memory(&p.id).unwrap();
            assert_eq!(mem[0].title, "probe needs auth");
            assert!(mem[0].pinned);
            let edited = edit(b, "one endpoint only", "POST /probe, nothing else").unwrap();
            assert_eq!(edited.title, "one endpoint only");
            assert_eq!(edited.body, "POST /probe, nothing else");
            forget(a).unwrap();
            assert!(memory(&p.id).unwrap().iter().all(|e| e.id != a));
            assert!(remember("P-999", "note", "x", "y", "z", "").is_err());
        });
    }

    #[test]
    fn the_prompt_digest_leads_with_pinned_and_skips_the_threads_own_entries() {
        with_db(|| {
            let p = program();
            remember(
                &p.id,
                "decision",
                "pinned rule",
                "always run clippy",
                "you",
                "",
            )
            .unwrap();
            let mem = memory(&p.id).unwrap();
            set_pinned(mem[0].id, true).unwrap();
            remember(
                &p.id,
                "result",
                "M-001 merged",
                "pull request 1",
                "agentos-studio",
                "M-001",
            )
            .unwrap();
            remember(
                &p.id,
                "result",
                "M-002 merged",
                "pull request 2",
                "agentos-studio",
                "M-002",
            )
            .unwrap();
            let entries = memory(&p.id).unwrap();
            let block = render_memory_block(&p, &entries, "M-002");
            assert!(block.contains("pinned rule"));
            assert!(block.contains("M-001 merged"));
            assert!(!block.contains("M-002 merged"));
            assert!(block.starts_with("\n\nShared program memory for P-001"));
            assert!(block.chars().count() <= MEMORY_BLOCK_MAX + 600);
        });
    }

    #[test]
    fn a_thread_result_is_recorded_once_and_reported() {
        with_db(|| {
            let p = program();
            let m = crate::missions::create(
                "agentos-sandbox-1",
                "Add the probe route",
                "route answers 200",
                "implementer",
                "qoder",
                "",
                "",
                0.0,
            )
            .unwrap();
            crate::missions::set_program(&m.id, &p.id).unwrap();
            record_thread_result(&m.id, "merged").unwrap();
            record_thread_result(&m.id, "merged").unwrap();
            let results: Vec<MemoryEntry> = memory(&p.id)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == "result")
                .collect();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].thread_id, m.id);
            assert_eq!(
                crate::reports::count_kind_since("program.thread_result", 0).unwrap(),
                1
            );
            let threads = crate::missions::for_program(&p.id).unwrap();
            assert_eq!(threads.len(), 1);
            assert_eq!(
                program_of(&threads[0].id).unwrap().as_deref(),
                Some(p.id.as_str())
            );
        });
    }

    #[test]
    fn the_note_renders_threads_memory_and_exchanges() {
        with_db(|| {
            let p = program();
            let m = crate::missions::create(
                "agentos-sandbox-1",
                "Thread one\n\nRepository: agentos-sandbox-1",
                "done when green",
                "implementer",
                "qoder",
                "",
                "",
                0.0,
            )
            .unwrap();
            crate::missions::set_program(&m.id, &p.id).unwrap();
            crate::agent_log::record(&crate::agent_log::NewEvent {
                mission_id: Some(&m.id),
                kind: "handoff",
                from_agent: "qoder",
                to_agent: "hermes",
                summary: "route ready for docs",
                ..Default::default()
            })
            .unwrap();
            let threads = crate::missions::for_program(&p.id).unwrap();
            let mem = memory(&p.id).unwrap();
            let events = events_of(&threads);
            let note = render_note(&p, Some("running"), &threads, &mem, &events);
            assert!(note.contains("type: program"));
            assert!(note.contains("# P-001: Ship the probe"));
            assert!(note.contains("Thread one"));
            assert!(
                note.contains("### Findings")
                    || note.contains("### Decisions")
                    || note.contains("## Memory")
            );
            assert!(note.contains("route ready for docs"));
            assert!(note.contains("Status: **running**"));
        });
    }

    #[test]
    fn the_plan_rules_keep_threads_independent() {
        let p = Program {
            id: "P-001".into(),
            name: "x".into(),
            brief: "a job".into(),
            repos: vec!["r".into()],
            checks: vec![Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            goal_id: Some("G-001".into()),
            status: "planning".into(),
            autonomy: "ask".into(),
            created_at: 0,
            updated_at: 0,
        };
        let body = triage_body(&p, &[("r".into(), None)]);
        assert!(body.contains("run in parallel"));
        assert!(body.contains("independent by default"));
        assert!(body.contains("2 to 6 threads"));
        assert!(body.contains("Repository: <slug>"));
    }

    #[test]
    fn status_moves_pause_and_resume_the_goal() {
        with_db(|| {
            let p = program();
            let gid = p.goal_id.clone().unwrap();
            goals::set_status(&gid, &["planning"], "running", "x").unwrap();
            set_status(&p.id, "paused").unwrap();
            assert_eq!(goals::get(&gid).unwrap().unwrap().status, "paused");
            set_status(&p.id, "running").unwrap();
            assert_eq!(goals::get(&gid).unwrap().unwrap().status, "running");
            assert!(set_status(&p.id, "sideways").is_err());
        });
    }

    #[test]
    fn view_follows_the_goal_status() {
        with_db(|| {
            let p = program();
            let gid = p.goal_id.clone().unwrap();
            goals::set_status(&gid, &["planning"], "running", "x").unwrap();
            goals::set_status(&gid, &["running"], "verifying", "x").unwrap();
            let v = view(&p.id).unwrap();
            assert_eq!(v.program.status, "verifying");
            assert_eq!(v.goal_status.as_deref(), Some("verifying"));
            assert_eq!(get(&p.id).unwrap().unwrap().status, "verifying");
            goals::set_status(&gid, &["verifying"], "done", "x").unwrap();
            let v = view(&p.id).unwrap();
            assert_eq!(v.program.status, "done");
        });
    }
}
