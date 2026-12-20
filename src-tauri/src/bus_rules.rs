//! Bus rules pass: stale pending tasks assigned to an agent that cannot take them are moved to a
//! ready headless agent, or flagged in the digest when no replacement is free.
//!
//! Runs on every automation tick. The age threshold is kv `bus.stale_hours` (default 24). A task
//! assigned to an agent Studio cannot run headless (Qoder in its IDE, or human) is left alone: the
//! rule only acts when the assignee is a headless agent that is missing, out of quota or disabled.

use chrono::DateTime;

use crate::vault::{State, Task, Vault};

pub const KV_STALE_HOURS: &str = "bus.stale_hours";
pub const DEFAULT_STALE_HOURS: i64 = 24;
pub const MAX_STALE_HOURS: i64 = 24 * 90;

pub fn stale_hours() -> i64 {
    crate::store::open()
        .ok()
        .and_then(|c| crate::store::kv_get(&c, KV_STALE_HOURS).ok().flatten())
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|h| (1..=MAX_STALE_HOURS).contains(h))
        .unwrap_or(DEFAULT_STALE_HOURS)
}

pub fn set_stale_hours(hours: i64) {
    if let Ok(c) = crate::store::open() {
        let _ = crate::store::kv_set(
            &c,
            KV_STALE_HOURS,
            &hours.clamp(1, MAX_STALE_HOURS).to_string(),
        );
    }
}

/// Unix seconds of a task's `timestamp` front matter, when it parses as RFC 3339.
pub fn task_created_at(timestamp: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(timestamp.trim())
        .ok()
        .map(|d| d.timestamp())
}

fn stale_age_secs(task: &Task, now: i64) -> Option<i64> {
    task_created_at(&task.timestamp).map(|at| now - at)
}

/// Why an assigned agent cannot take a pending bus task, when Studio can run it at all. IDE-only
/// agents and human assignees are never flagged here. Pure over the agent name.
pub fn unready_reason(agent: &str) -> Option<String> {
    let a = agent.trim().to_lowercase();
    if a.is_empty() || a == "human" || !crate::bus::is_headless(&a) {
        return None;
    }
    crate::agent_limits::blocked_reason_for(&a)
}

fn age_label(secs: i64) -> String {
    let hours = (secs / 3600).max(0);
    if hours >= 48 {
        format!("{}d", hours / 24)
    } else {
        format!("{hours}h")
    }
}

fn stale_unready(
    tasks: &[Task],
    now: i64,
    hours: i64,
    unready: impl Fn(&str) -> Option<String>,
) -> Vec<(&Task, String, i64)> {
    let cutoff = hours * 3600;
    let mut out = Vec::new();
    for t in tasks {
        if t.state != State::Pending {
            continue;
        }
        let Some(age) = stale_age_secs(t, now) else {
            continue;
        };
        if age < cutoff {
            continue;
        }
        let from = t.assigned_to.trim().to_lowercase();
        if let Some(why) = unready(&from) {
            out.push((t, why, age));
        }
    }
    out
}

/// Stale pending bus tasks whose assignee is not ready, as digest lines. Pure.
pub fn stale_lines(
    tasks: &[Task],
    now: i64,
    hours: i64,
    unready: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    stale_unready(tasks, now, hours, unready)
        .into_iter()
        .map(|(t, why, age)| {
            let from = t.assigned_to.trim().to_lowercase();
            format!("{}: pending {} with {from} ({why})", t.id, age_label(age))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub task_id: String,
    pub from: String,
    pub to: Option<&'static str>,
    pub line: String,
}

/// What the pass would do with each stale pending task, without touching the vault. Pure over the
/// readiness and fallback lookups.
pub fn decide(
    tasks: &[Task],
    now: i64,
    hours: i64,
    unready: impl Fn(&str) -> Option<String>,
    mut best: impl FnMut(&str) -> Option<&'static str>,
) -> Vec<Action> {
    stale_unready(tasks, now, hours, unready)
        .into_iter()
        .map(|(t, why, age)| {
            let from = t.assigned_to.trim().to_lowercase();
            let age = age_label(age);
            let to = best(&from);
            let line = match to {
                Some(to) => format!(
                    "{}: pending {age} with {from} ({why}); reassign to {to}",
                    t.id
                ),
                None => format!(
                    "{}: pending {age} with {from} ({why}); no ready headless agent to take it",
                    t.id
                ),
            };
            Action {
                task_id: t.id.clone(),
                from,
                to,
                line,
            }
        })
        .collect()
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    /// Reassigned tasks, as `TASK-001 -> claude-code`.
    pub reassigned: Vec<String>,
    /// Stale tasks left in place because no ready agent could take them.
    pub flagged: Vec<String>,
}

/// Apply the bus rules with explicit readiness lookups, so tests can drive them without installed
/// agent CLIs.
pub fn pass_with(
    v: &Vault,
    now: i64,
    hours: i64,
    unready: impl Fn(&str) -> Option<String>,
    best: impl FnMut(&str) -> Option<&'static str>,
) -> Report {
    let tasks = v.board().pending;
    let mut out = Report::default();
    for a in decide(&tasks, now, hours, &unready, best) {
        let Some(to) = a.to else {
            out.flagged.push(a.line);
            continue;
        };
        let reason = a
            .line
            .split_once("; ")
            .map(|x| x.1)
            .unwrap_or("stale with an unready agent");
        match v.reassign_pending(&a.task_id, to, reason) {
            Ok(_) => out.reassigned.push(format!("{} -> {to}", a.task_id)),
            Err(e) => out
                .flagged
                .push(format!("{}: {reason}; reassign failed: {e:#}", a.task_id)),
        }
    }
    out
}

/// One bus rules pass against Studio's real readiness.
pub fn pass(v: &Vault, now: i64) -> Report {
    pass_with(v, now, stale_hours(), unready_reason, |from| {
        crate::bus::best_headless(from, crate::agent_limits::usable)
    })
}

/// The digest lines for stale pending tasks that still sit with an unready agent.
pub fn digest_lines(v: &Vault, now: i64) -> Vec<String> {
    let tasks = v.board().pending;
    stale_lines(&tasks, now, stale_hours(), unready_reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::{DelegateArgs, Doc};

    fn vault() -> (tempfile::TempDir, Vault) {
        let d = tempfile::tempdir().unwrap();
        let v = Vault::new(d.path().join("vault"));
        (d, v)
    }

    fn add_task(v: &Vault, to: &str) -> String {
        let out = v
            .delegate_task(DelegateArgs {
                title: "Queued work".into(),
                assigned_to: to.into(),
                creator: "hermes".into(),
                project: "AgentOS".into(),
                context_files: Vec::new(),
                instructions: "Do the thing.".into(),
                priority: "medium".into(),
                depends_on: Vec::new(),
            })
            .unwrap();
        out["id"].as_str().unwrap().to_string()
    }

    fn age_task(v: &Vault, id: &str, hours_ago: i64) {
        let task = v
            .board()
            .pending
            .into_iter()
            .find(|t| t.id == id)
            .expect("pending task");
        let mut doc = Doc::parse(&std::fs::read_to_string(&task.path).unwrap());
        let old = chrono::Utc::now() - chrono::Duration::hours(hours_ago);
        doc.set_str("timestamp", old.to_rfc3339());
        std::fs::write(&task.path, doc.render()).unwrap();
    }

    fn hermes_unready(a: &str) -> Option<String> {
        (a == "hermes").then(|| "hermes is not installed on this machine".to_string())
    }

    #[test]
    fn stale_task_with_unready_assignee_moves_to_a_ready_headless_agent() {
        let (_d, v) = vault();
        let id = add_task(&v, "hermes");
        age_task(&v, &id, 25);
        let now = chrono::Utc::now().timestamp();
        let report = pass_with(&v, now, DEFAULT_STALE_HOURS, hermes_unready, |_| {
            Some("claude-code")
        });
        assert_eq!(report.reassigned, vec![format!("{id} -> claude-code")]);
        assert!(report.flagged.is_empty());
        let board = v.board();
        let task = board.pending.iter().find(|t| t.id == id).unwrap();
        assert_eq!(task.assigned_to, "claude-code");
        assert_eq!(task.state, State::Pending);
        assert!(task.body.contains("reassigned from hermes to claude-code"));
        assert_eq!(
            task.claimed_by, None,
            "the pass moves ownership, it does not claim"
        );
        let raw = std::fs::read_to_string(&task.path).unwrap();
        let doc = Doc::parse(&raw);
        assert_eq!(doc.get("reassigned_from"), Some("hermes"));
        assert!(doc.list("tags").contains(&"agent/claude-code".to_string()));
        assert!(!doc.list("tags").contains(&"agent/hermes".to_string()));

        let again = pass_with(&v, now + 60, DEFAULT_STALE_HOURS, hermes_unready, |_| {
            Some("claude-code")
        });
        assert!(
            again.reassigned.is_empty() && again.flagged.is_empty(),
            "a reassigned task is not touched twice"
        );
    }

    #[test]
    fn fresh_ready_and_ide_only_assignees_are_left_alone() {
        let _g = crate::store::test_env_lock();
        let db = tempfile::tempdir().unwrap();
        crate::store::set_test_db(Some(db.path().join("studio.db")));
        let (_d, v) = vault();
        let fresh = add_task(&v, "hermes");
        age_task(&v, &fresh, 23);
        let old_hermes = add_task(&v, "hermes");
        age_task(&v, &old_hermes, 48);
        let old_qoder = add_task(&v, "qoder");
        age_task(&v, &old_qoder, 120);
        let old_human = add_task(&v, "human");
        age_task(&v, &old_human, 120);
        let old_ready = add_task(&v, "antigravity");
        age_task(&v, &old_ready, 120);
        let now = chrono::Utc::now().timestamp();
        let report = pass_with(&v, now, DEFAULT_STALE_HOURS, hermes_unready, |_| {
            Some("claude-code")
        });
        let moved: Vec<&str> = report.reassigned.iter().map(|s| s.as_str()).collect();
        assert_eq!(
            moved,
            vec![format!("{old_hermes} -> claude-code").as_str()],
            "only the stale hermes task moves; fresh, qoder and human stay"
        );
        assert_eq!(
            unready_reason("qoder"),
            crate::agent_limits::blocked_reason_for("qoder"),
            "a headless Qoder is judged by its CLI, not treated as IDE only"
        );
        assert!(unready_reason("human").is_none());
        assert!(unready_reason("").is_none());
        let board = v.board();
        let fresh_task = board.pending.iter().find(|t| t.id == fresh).unwrap();
        assert_eq!(fresh_task.assigned_to, "hermes");
        let qoder_task = board.pending.iter().find(|t| t.id == old_qoder).unwrap();
        assert_eq!(qoder_task.assigned_to, "qoder");
        let human_task = board.pending.iter().find(|t| t.id == old_human).unwrap();
        assert_eq!(human_task.assigned_to, "human");
        let ready_task = board.pending.iter().find(|t| t.id == old_ready).unwrap();
        assert_eq!(ready_task.assigned_to, "antigravity");
        crate::store::set_test_db(None);
    }

    #[test]
    fn no_ready_headless_agent_keeps_the_task_and_flags_it_in_the_digest() {
        let (_d, v) = vault();
        let id = add_task(&v, "hermes");
        age_task(&v, &id, 26);
        let now = chrono::Utc::now().timestamp();
        let report = pass_with(
            &v,
            now,
            DEFAULT_STALE_HOURS,
            |a| {
                (a == "hermes").then(|| {
                    "hermes hit its usage limit and new work goes to another agent until it resets"
                        .to_string()
                })
            },
            |_| None,
        );
        assert!(report.reassigned.is_empty());
        assert_eq!(report.flagged.len(), 1);
        assert!(report.flagged[0].starts_with(&format!("{id}: pending 26h with hermes")));
        assert!(report.flagged[0].contains("no ready headless agent"));
        let board = v.board();
        let task = board.pending.iter().find(|t| t.id == id).unwrap();
        assert_eq!(task.assigned_to, "hermes");
        assert_eq!(task.claimed_by, None);

        let lines = stale_lines(&board.pending, now, DEFAULT_STALE_HOURS, |a| {
            (a == "hermes").then(|| "hermes hit its usage limit".to_string())
        });
        assert_eq!(
            lines,
            vec![format!(
                "{id}: pending 26h with hermes (hermes hit its usage limit)"
            )]
        );
        let digest = crate::digest::Digest {
            title: "AgentOS morning digest".into(),
            bus: lines,
            ..Default::default()
        };
        let text = crate::digest::render(&digest);
        assert!(text.contains("## Bus\n\n"));
        assert!(text.contains(&format!(
            "- {id}: pending 26h with hermes (hermes hit its usage limit)"
        )));
        assert!(crate::digest::phone_text(&digest).contains("Bus: 1 stale task"));
    }

    #[test]
    fn stale_hours_defaults_to_a_day_and_honours_kv() {
        let _g = crate::store::test_env_lock();
        let d = tempfile::tempdir().unwrap();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        assert_eq!(stale_hours(), 24);
        set_stale_hours(6);
        assert_eq!(stale_hours(), 6);
        set_stale_hours(10_000_000);
        assert_eq!(stale_hours(), MAX_STALE_HOURS);
        let c = crate::store::open().unwrap();
        crate::store::kv_set(&c, KV_STALE_HOURS, "not a number").unwrap();
        assert_eq!(stale_hours(), 24);
        crate::store::set_test_db(None);
    }

    #[test]
    fn task_timestamp_parsing_is_rfc3339_only() {
        assert_eq!(
            task_created_at("2026-12-01T10:00:00+02:00"),
            Some(1_796_112_000)
        );
        assert_eq!(task_created_at("not a date"), None);
        assert_eq!(task_created_at(""), None);
    }
}
