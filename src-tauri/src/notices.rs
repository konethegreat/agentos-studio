//! The notification centre: one list of everything that needs the owner's attention, built
//! from the state Studio already keeps (escalations, goals, missions), each item linking to the
//! screen that owns it. Nothing new is stored except which items were read and which were
//! already shown as a Windows notification, both in kv, so no schema change.

use std::collections::BTreeSet;

use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::store;

/// How far back finished work stays in the list.
const WINDOW_SECS: i64 = 7 * 24 * 3600;
// Immutable pre-upgrade cutoff. New acknowledgments only write READ_IDS_KEY.
const READ_KEY: &str = "notices.read_until";
const READ_IDS_KEY: &str = "notices.read_ids";
const MAX_READ_IDS: usize = 4096;
const MAX_NOTICE_ID_BYTES: usize = 512;
const SHOWN_KEY: &str = "notices.os_shown_until";
pub const OS_SWITCH_KEY: &str = "notices.os";
/// Attention events (refused tools, failed connectors and capabilities), coalesced per key.
const EVENTS_KEY: &str = "notices.events";
/// Repeat events with the same key inside this quiet period update the open notice instead of
/// raising a second one, so a command retried in a loop does not fill the list.
const EVENT_QUIET_SECS: i64 = 10 * 60;
const EVENT_WINDOW_SECS: i64 = 14 * 24 * 3600;
const MAX_EVENTS: usize = 200;
/// Refusals in the audit trail stay listed this long.
const DENIED_WINDOW_SECS: i64 = 24 * 3600;
/// Merge failures after which a finished mission is a notice: a conflicting pull request retries
/// forever with growing waits, so three failures already mean it will not settle on its own.
const MERGE_STUCK_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Notice {
    /// Stable across refreshes: kind, source id and event timestamp where available.
    pub id: String,
    /// The source record or provider, without parsing the display text or notice id.
    pub entity_id: String,
    /// The source's repository, if it has one. Goals may span multiple repositories.
    pub repo: Option<String>,
    /// question, goal_done, goal_failed, goal_plan, goal_stalled, mission_blocked,
    /// mission_failed, merge_stuck, review, connection
    pub kind: String,
    pub title: String,
    pub detail: String,
    /// The screen that owns it (an id from `VIEWS` in App.tsx).
    pub view: String,
    pub at: i64,
    pub unread: bool,
    /// Still needs an action (an open question, a mission waiting for review).
    pub open: bool,
}

fn short(s: &str, n: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n {
        one
    } else {
        one.chars().take(n).collect::<String>() + "..."
    }
}

/// One recorded attention event. The key identifies the source (agent plus tool, connector id,
/// capability id); first_at anchors the notice id so an acknowledgment survives coalescing.
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq)]
pub struct Event {
    pub key: String,
    /// denied, connector_failed, capability_failed
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub view: String,
    #[serde(default)]
    pub repo: Option<String>,
    pub first_at: i64,
    pub last_at: i64,
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

fn events_in(c: &Connection) -> Result<Vec<Event>> {
    match store::kv_get(c, EVENTS_KEY)? {
        Some(value) => serde_json::from_str(&value).context("invalid notices.events"),
        None => Ok(Vec::new()),
    }
}

fn save_events_in(c: &Connection, events: &[Event]) -> Result<()> {
    store::kv_set(c, EVENTS_KEY, &serde_json::to_string(events)?)
}

/// Record one attention event, coalescing repeats inside the quiet period and pruning old ones.
#[allow(clippy::too_many_arguments)]
pub fn record_event_in(
    c: &Connection,
    now: i64,
    key: &str,
    kind: &str,
    title: &str,
    detail: &str,
    view: &str,
    repo: Option<&str>,
) -> Result<()> {
    ensure!(
        !key.is_empty() && key.len() <= MAX_NOTICE_ID_BYTES && !key.chars().any(char::is_control),
        "attention event key must be 1 to {MAX_NOTICE_ID_BYTES} bytes without control characters"
    );
    let mut events = events_in(c)?;
    match events.iter_mut().find(|e| e.key == key) {
        Some(e) if now - e.last_at <= EVENT_QUIET_SECS => {
            e.last_at = e.last_at.max(now);
            e.count = e.count.saturating_add(1);
            e.detail = detail.to_string();
            e.title = title.to_string();
        }
        _ => {
            events.retain(|e| e.key != key);
            events.push(Event {
                key: key.to_string(),
                kind: kind.to_string(),
                title: title.to_string(),
                detail: detail.to_string(),
                view: view.to_string(),
                repo: repo.map(str::to_string),
                first_at: now,
                last_at: now,
                count: 1,
            });
        }
    }
    events.retain(|e| now - e.last_at <= EVENT_WINDOW_SECS);
    events.sort_by_key(|e| std::cmp::Reverse(e.last_at));
    events.truncate(MAX_EVENTS);
    save_events_in(c, &events)
}

/// A bounded event key for a free-form source (URL, token, id): prefix plus a short hash.
pub fn key_for(prefix: &str, detail: &str) -> String {
    let hash: String = Sha256::digest(detail.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{prefix}.{hash}")
}

/// Record an event against the default store, silently skipping in tests without an override.
/// A notice that cannot be written must never fail the action that raised it.
pub fn record_event(
    key: &str,
    kind: &str,
    title: &str,
    detail: &str,
    view: &str,
    repo: Option<&str>,
) {
    if store::db_path_opt().is_none() {
        return;
    }
    let Ok(c) = store::open() else {
        return;
    };
    let _ = record_event_in(
        &c,
        chrono::Utc::now().timestamp(),
        key,
        kind,
        title,
        detail,
        view,
        repo,
    );
}

fn read_ids_in(c: &Connection) -> Result<BTreeSet<String>> {
    match store::kv_get(c, READ_IDS_KEY)? {
        Some(value) => serde_json::from_str(&value).context("invalid notices.read_ids"),
        None => Ok(BTreeSet::new()),
    }
}

/// Every notice, newest first.
pub fn list_in(c: &Connection, now: i64) -> Result<Vec<Notice>> {
    let read_until: i64 = store::kv_get(c, READ_KEY)?
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let read_ids = read_ids_in(c)?;
    let since = now - WINDOW_SECS;
    let mut out = Vec::new();

    let mut q = c.prepare(
        "SELECT e.id, e.kind, e.question, e.created_at, m.repo FROM escalations e
         LEFT JOIN missions m ON m.id = e.mission_id
         WHERE e.status = 'open' ORDER BY e.created_at DESC",
    )?;
    for r in q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?,
        ))
    })? {
        let (id, kind, question, at, repo) = r?;
        out.push(Notice {
            id: format!("question.{id}"),
            entity_id: id,
            repo,
            kind: "question".into(),
            title: "A question waits for you".into(),
            detail: format!("{}: {}", kind.replace('_', " "), short(&question, 140)),
            view: "today".into(),
            at,
            unread: at > read_until,
            open: true,
        });
    }

    let mut q = c.prepare(
        "SELECT id, outcome, status, note, updated_at FROM goals
         WHERE status = 'awaiting' OR (status IN ('done', 'failed') AND updated_at >= ?1)
         ORDER BY updated_at DESC",
    )?;
    for r in q.query_map(params![since], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })? {
        let (id, outcome, status, note, at) = r?;
        let (kind, title, open) = match status.as_str() {
            "done" => ("goal_done", format!("Goal {id} is finished"), false),
            "failed" => ("goal_failed", format!("Goal {id} failed"), false),
            _ => (
                "goal_plan",
                format!("Goal {id} has a plan to approve"),
                true,
            ),
        };
        out.push(Notice {
            id: format!("{kind}.{id}.{at}"),
            kind: kind.into(),
            title,
            detail: if note.trim().is_empty() {
                short(&outcome, 140)
            } else {
                short(&note, 140)
            },
            view: "goals".into(),
            entity_id: id,
            repo: None,
            at,
            unread: at > read_until,
            open,
        });
    }

    let mut q = c.prepare(
        "SELECT id, goal, status, COALESCE(review_note, ''), updated_at, repo FROM missions
         WHERE status IN ('blocked', 'review') OR (status = 'failed' AND updated_at >= ?1)
         ORDER BY updated_at DESC",
    )?;
    for r in q.query_map(params![since], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, String>(5)?,
        ))
    })? {
        let (id, goal, status, note, at, repo) = r?;
        let (kind, title, open) = match status.as_str() {
            "blocked" => ("mission_blocked", format!("Mission {id} is blocked"), true),
            "failed" => ("mission_failed", format!("Mission {id} failed"), false),
            _ => ("review", format!("Mission {id} is ready for review"), true),
        };
        out.push(Notice {
            id: format!("{kind}.{id}.{at}"),
            kind: kind.into(),
            title,
            detail: if status == "blocked" && !note.trim().is_empty() {
                short(&note, 140)
            } else {
                short(&goal, 140)
            },
            view: "mission".into(),
            entity_id: id,
            repo: Some(repo),
            at,
            unread: at > read_until,
            open,
        });
    }
    // A running goal whose every mission is idle because one is paused: automation skips the
    // queued successors until the paused mission restarts, and nothing else raises this.
    let mut q = c.prepare(
        "SELECT g.id, g.updated_at,
                (SELECT COUNT(*) FROM missions m WHERE m.goal_id = g.id AND m.status = 'paused'),
                (SELECT COUNT(*) FROM missions m WHERE m.goal_id = g.id AND m.status = 'running'),
                (SELECT MAX(m.updated_at) FROM missions m WHERE m.goal_id = g.id AND m.status = 'paused')
         FROM goals g WHERE g.status = 'running'",
    )?;
    let mut stalled = Vec::new();
    for r in q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<i64>>(4)?,
        ))
    })? {
        let (id, updated, paused, running, paused_at) = r?;
        if paused > 0 && running == 0 {
            stalled.push((id, paused, paused_at.unwrap_or(updated)));
        }
    }
    drop(q);
    for (id, paused, at) in stalled {
        let mut names = Vec::new();
        let mut q = c.prepare(
            "SELECT id FROM missions WHERE goal_id = ?1 AND status = 'paused' ORDER BY id LIMIT 4",
        )?;
        for r in q.query_map(params![id], |r| r.get::<_, String>(0))? {
            names.push(r?);
        }
        drop(q);
        out.push(Notice {
            id: format!("goal_stalled.{id}.{at}"),
            entity_id: id.clone(),
            repo: None,
            kind: "goal_stalled".into(),
            title: format!("Goal {id} is stalled"),
            detail: format!(
                "Nothing is running and {paused} mission(s) stay paused ({}). Queued missions cannot start until you restart them.",
                names.join(", ")
            ),
            view: "goals".into(),
            at,
            unread: at > read_until,
            open: true,
        });
    }
    // A goal paused because its finished missions' pull requests are not merged: nothing runs
    // until someone merges them, and the recorded reason names the pull requests.
    let mut q = c.prepare("SELECT id FROM goals WHERE status = 'paused'")?;
    let mut paused_goals = Vec::new();
    for r in q.query_map([], |r| r.get::<_, String>(0))? {
        let id = r?;
        if let Some((at, detail)) = crate::completion::paused_reason_in(c, &id) {
            paused_goals.push((id, at, detail));
        }
    }
    drop(q);
    for (id, at, detail) in paused_goals {
        out.push(Notice {
            id: format!("goal_stalled.{id}.{at}"),
            entity_id: id.clone(),
            repo: None,
            kind: "goal_stalled".into(),
            title: format!("Goal {id} is paused: its pull requests are not merged"),
            detail: short(&detail, 140),
            view: "goals".into(),
            at,
            unread: at > read_until,
            open: true,
        });
    }
    // A finished mission whose pull request keeps failing to merge: the retry wait grows to a
    // day and never asks for help, so the owner has to see the conflict.
    let mut q = c.prepare(
        "SELECT id, repo, updated_at FROM missions WHERE status = 'done' ORDER BY updated_at DESC",
    )?;
    let mut merges = Vec::new();
    for r in q.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
        ))
    })? {
        let (id, repo, updated) = r?;
        if store::kv_get(c, &crate::goal_loop::merge_key(&id))?.is_some() {
            continue;
        }
        let Some(raw) = store::kv_get(c, &crate::goal_loop::merge_fail_key(&id))? else {
            continue;
        };
        let (attempts, at, reason) = crate::goal_loop::parse_merge_fail(&raw);
        if attempts >= MERGE_STUCK_ATTEMPTS {
            merges.push((id, repo, updated, at.unwrap_or(updated), attempts, reason));
        }
    }
    drop(q);
    for (id, repo, _, at, attempts, reason) in merges {
        out.push(Notice {
            id: format!("merge_stuck.{id}.{at}"),
            entity_id: id.clone(),
            repo: Some(repo),
            kind: "merge_stuck".into(),
            title: format!("Mission {id} cannot merge"),
            detail: format!(
                "The automatic merge failed {attempts} times: {}. Open the mission to resolve it.",
                short(&reason, 120)
            ),
            view: "mission".into(),
            at,
            unread: at > read_until,
            open: true,
        });
    }
    // Subscriptions and keys Hermes is set to use that cannot run right now. A failure event is
    // its own notice; a lasting condition (signed out, plugin off) keeps one notice per
    // occurrence, so acknowledging it survives the five-minute health checks.
    if let Some(r) = crate::provider_health::last_in(c) {
        for h in r.problems() {
            let (at, id) = match &h.last_failure {
                Some(failure) => {
                    let hash: String = Sha256::digest(serde_json::to_vec(failure)?)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    (
                        failure.at,
                        format!("connection.{}.{}.{}.{hash}", h.id, h.state, failure.at),
                    )
                }
                None => (
                    r.checked_at,
                    format!(
                        "connection.{}.{}.{}",
                        h.id,
                        h.state,
                        h.since.unwrap_or(r.checked_at)
                    ),
                ),
            };
            out.push(Notice {
                id,
                entity_id: h.id.clone(),
                repo: None,
                kind: "connection".into(),
                title: format!("{}: {}", h.label, h.state.replace('_', " ")),
                detail: h.detail.clone(),
                view: "setup".into(),
                at,
                unread: at > read_until,
                open: true,
            });
        }
    }
    // A GitHub sign-in that expired or was revoked: pushes, reviews and merges fail until the
    // owner signs in again, so one notice stands until a gh call succeeds.
    if let Some(at) = crate::github::auth_broken_in(c) {
        out.push(Notice {
            id: format!("connection.github-auth.{at}"),
            entity_id: "github".into(),
            repo: None,
            kind: "connection".into(),
            title: "GitHub: sign-in expired".into(),
            detail: "Pushes, reviews and merges fail until you sign in again. Run gh auth refresh -h github.com in a terminal, then open GitHub and press Refresh.".into(),
            view: "github".into(),
            at,
            unread: at > read_until,
            open: true,
        });
    }
    // Recorded attention events: refused hub tools, connectors and capabilities that failed.
    // One notice per key; a repeat after a quiet gap raises a fresh notice.
    for e in events_in(c)?
        .into_iter()
        .filter(|e| now - e.last_at <= WINDOW_SECS)
    {
        let times = if e.count > 1 {
            format!(" (seen {} times)", e.count)
        } else {
            String::new()
        };
        out.push(Notice {
            id: format!("event.{}.{}", e.key, e.first_at),
            entity_id: e.key.clone(),
            repo: e.repo.clone(),
            kind: e.kind.clone(),
            title: e.title.clone(),
            detail: format!("{}{times}", short(&e.detail, 140)),
            view: e.view.clone(),
            at: e.last_at,
            unread: e.last_at > read_until,
            open: true,
        });
    }
    // Anything the audit trail refused in the last day, grouped per action and target, so the
    // owner sees which permission is blocking work without opening Safety.
    let mut q = c.prepare(
        "SELECT action, target, MAX(at), COUNT(*) FROM audit
         WHERE outcome = 'denied' AND at >= ?1
         GROUP BY action, target ORDER BY MAX(at) DESC LIMIT 20",
    )?;
    for r in q.query_map(params![now - DENIED_WINDOW_SECS], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })? {
        let (action, target, at, count) = r?;
        let hash: String = Sha256::digest(format!("{action}|{target}"))
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        let times = if count > 1 {
            format!(" ({count} attempts)")
        } else {
            String::new()
        };
        out.push(Notice {
            id: format!("denied.{action}.{hash}"),
            entity_id: target.clone(),
            repo: None,
            kind: "denied".into(),
            title: format!("Blocked: {action}"),
            detail: format!(
                "{} was refused by a permission policy{times}. Open Safety to review or allow it.",
                short(&target, 90)
            ),
            view: "safety".into(),
            at,
            unread: at > read_until,
            open: true,
        });
    }
    for notice in &mut out {
        notice.unread &= !read_ids.contains(&notice.id);
    }
    out.sort_by_key(|n| std::cmp::Reverse(n.at));
    Ok(out)
}

pub fn list(now: i64) -> Result<Vec<Notice>> {
    list_in(&store::open()?, now)
}

/// Acknowledge only the displayed IDs that still exist, preserving other acknowledgments.
pub fn mark_read_in(c: &Connection, ids: &[String], now: i64) -> Result<()> {
    ensure!(now >= 0, "notice time must not be negative");
    ensure!(
        ids.len() <= MAX_READ_IDS,
        "too many notice IDs (maximum {MAX_READ_IDS})"
    );
    ensure!(
        ids.iter().all(|id| !id.is_empty()
            && id.len() <= MAX_NOTICE_ID_BYTES
            && !id.chars().any(char::is_control)),
        "notice IDs must be 1 to {MAX_NOTICE_ID_BYTES} bytes without control characters"
    );

    // Lock before reading so concurrent callers cannot overwrite each other's acknowledgments.
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let mut read_ids = read_ids_in(&tx)?;
    let current: BTreeSet<String> = list_in(&tx, now)?.into_iter().map(|n| n.id).collect();
    read_ids.extend(ids.iter().filter(|id| current.contains(*id)).cloned());
    read_ids.retain(|id| current.contains(id));
    store::kv_set(&tx, READ_IDS_KEY, &serde_json::to_string(&read_ids)?)?;
    tx.commit()?;
    Ok(())
}

pub fn mark_read(ids: &[String], now: i64) -> Result<()> {
    mark_read_in(&store::open()?, ids, now)
}

/// Windows notifications are on unless the owner switched them off.
pub fn os_enabled_in(c: &Connection) -> bool {
    store::kv_get(c, OS_SWITCH_KEY).ok().flatten().as_deref() != Some("off")
}

/// Notices that should raise a Windows notification now: newer than the last one shown, and
/// only the kinds worth interrupting for. The first call after install shows nothing old: it
/// only records where it is. Marks them as shown.
pub fn take_for_os_in(c: &Connection, now: i64) -> Result<Vec<Notice>> {
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let shown: Option<i64> = store::kv_get(&tx, SHOWN_KEY)?.and_then(|v| v.parse().ok());
    let notices = match shown {
        Some(shown) if os_enabled_in(&tx) => list_in(&tx, now)?
            .into_iter()
            .filter(|n| n.at > shown)
            .filter(|n| {
                matches!(
                    n.kind.as_str(),
                    "question"
                        | "goal_done"
                        | "goal_failed"
                        | "goal_plan"
                        | "goal_stalled"
                        | "mission_blocked"
                        | "merge_stuck"
                        | "denied"
                        | "connector_failed"
                        | "capability_failed"
                )
            })
            .collect(),
        // Installation and disabled notifications deliberately skip history without listing it.
        _ => Vec::new(),
    };
    let next = shown.map_or(now, |previous| previous.max(now));
    store::kv_set(&tx, SHOWN_KEY, &next.to_string())?;
    tx.commit()?;
    Ok(notices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice_ids(c: &Connection, now: i64) -> Vec<String> {
        list_in(c, now).unwrap().into_iter().map(|n| n.id).collect()
    }

    fn connection_report(
        checked_at: i64,
        failure_at: Option<i64>,
    ) -> crate::provider_health::Report {
        use crate::provider_health::{Failure, Health, Report};
        Report {
            providers: vec![Health {
                id: "provider.test".into(),
                label: "Test provider".into(),
                in_use: true,
                signed_in: Some(true),
                plugin_enabled: Some(true),
                state: "failing".into(),
                since: None,
                detail: "Connection failed".into(),
                last_failure: failure_at.map(|at| Failure {
                    at,
                    provider: "provider.test".into(),
                    kind: "timeout".into(),
                    summary: "Request timed out".into(),
                    resets: None,
                }),
                fix: None,
            }],
            checked_at,
            ..Report::default()
        }
    }

    fn seed(c: &Connection, t: i64) {
        c.execute(
            "INSERT INTO escalations (id, kind, question, safe_answer, created_at, deadline_at)
             VALUES ('E-001', 'over_budget', 'Spend passed the budget. Continue?', 'stop', ?1, ?2)",
            params![t, t + 3600],
        )
        .unwrap();
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES ('G-001', 'Add probe()', 'done', ?1, ?1)",
            params![t + 1],
        )
        .unwrap();
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, review_note, created_at, updated_at)
             VALUES ('M-001', 'r', 'Fix CI', 'implementer', 'blocked', 'CI failed twice', ?1, ?1)",
            params![t + 2],
        )
        .unwrap();
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, created_at, updated_at)
             VALUES ('M-002', 'r', 'Old work', 'implementer', 'done', ?1, ?1)",
            params![t + 3],
        )
        .unwrap();
    }

    #[test]
    fn every_notice_names_its_screen_and_read_state_moves() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        let n = list_in(&c, t + 10).unwrap();
        let kinds: Vec<&str> = n.iter().map(|x| x.kind.as_str()).collect();
        assert_eq!(
            kinds,
            ["mission_blocked", "goal_done", "question"],
            "done missions are not notices"
        );
        assert_eq!(n[0].view, "mission");
        assert_eq!(n[0].detail, "CI failed twice");
        assert_eq!(n[1].view, "goals");
        assert_eq!(n[2].view, "today");
        assert!(n[2].open && !n[1].open);
        assert!(n.iter().all(|x| x.unread));
        mark_read_in(&c, &notice_ids(&c, t + 10), t + 10).unwrap();
        assert!(list_in(&c, t + 10).unwrap().iter().all(|x| !x.unread));
        // Finished work older than a week drops off; unresolved work stays.
        let later = list_in(&c, t + WINDOW_SECS + 100).unwrap();
        let kinds: Vec<_> = later.iter().map(|n| n.kind.as_str()).collect();
        assert_eq!(kinds, ["mission_blocked", "question"]);
    }

    #[test]
    fn a_dead_github_sign_in_is_a_notice_until_it_is_fixed() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        store::kv_set(&c, crate::github::AUTH_BROKEN_KEY, &(t + 5).to_string()).unwrap();
        let n = list_in(&c, t + 10).unwrap();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].kind, "connection");
        assert_eq!(n[0].view, "github");
        assert!(n[0].open && n[0].title.contains("GitHub"));
        assert!(n[0].detail.contains("gh auth refresh -h github.com"));
        store::kv_delete(&c, crate::github::AUTH_BROKEN_KEY).unwrap();
        assert!(list_in(&c, t + 10).unwrap().is_empty());
    }

    #[test]
    fn unresolved_notices_remain_after_the_finished_work_window() {
        let c = store::test_conn();
        let at = 1_800_000_000;
        seed(&c, at);
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES ('G-002', 'Approve work', 'awaiting', ?1, ?1)",
            params![at],
        )
        .unwrap();
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, created_at, updated_at) VALUES ('M-003', 'r', 'Review work', 'implementer', 'review', ?1, ?1)",
            params![at],
        )
        .unwrap();
        let notices = list_in(&c, at + WINDOW_SECS + 100).unwrap();
        let mut kinds: Vec<_> = notices.iter().map(|notice| notice.kind.as_str()).collect();
        kinds.sort_unstable();
        assert_eq!(
            kinds,
            ["goal_plan", "mission_blocked", "question", "review"]
        );
        assert!(notices.iter().all(|notice| notice.open));
    }

    #[test]
    fn notice_targets_identify_the_source_record_without_parsing_display_text() {
        let c = store::test_conn();
        seed(&c, 1_800_000_000);
        c.execute(
            "UPDATE escalations SET mission_id = 'M-002' WHERE id = 'E-001'",
            [],
        )
        .unwrap();
        c.execute("UPDATE missions SET repo = 'ops' WHERE id = 'M-002'", [])
            .unwrap();
        let notices = serde_json::to_value(list_in(&c, 1_800_000_010).unwrap()).unwrap();
        assert_eq!(notices[0]["entity_id"], "M-001");
        assert_eq!(notices[0]["repo"], "r");
        assert_eq!(notices[1]["entity_id"], "G-001");
        assert_eq!(notices[1].get("repo"), Some(&serde_json::Value::Null));
        assert_eq!(notices[2]["entity_id"], "E-001");
        assert_eq!(notices[2]["repo"], "ops");
    }

    #[test]
    fn optional_source_repos_are_explicitly_null() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        crate::provider_health::record_in(&c, &connection_report(t + 5, Some(t + 4)));
        let notices = serde_json::to_value(list_in(&c, t + 10).unwrap()).unwrap();
        assert_eq!(notices[0]["entity_id"], "provider.test");
        assert_eq!(notices[0].get("repo"), Some(&serde_json::Value::Null));
        assert_eq!(notices[0]["view"], "setup");
        assert_eq!(notices[3].get("repo"), Some(&serde_json::Value::Null));
    }

    #[test]
    fn exact_snapshot_leaves_same_second_and_later_arrivals_unread() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        let displayed = notice_ids(&c, t + 10);
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES
             ('G-002', 'Same second', 'done', ?1, ?1),
             ('G-003', 'Later arrival', 'failed', ?2, ?2)",
            params![t + 1, t + 11],
        )
        .unwrap();
        mark_read_in(&c, &displayed, t + 20).unwrap();
        let notices = list_in(&c, t + 20).unwrap();
        let unread: Vec<_> = notices
            .iter()
            .filter(|n| n.unread)
            .map(|n| n.id.as_str())
            .collect();
        assert_eq!(
            unread,
            ["goal_failed.G-003.1800000011", "goal_done.G-002.1800000001"]
        );
        assert!(notices
            .iter()
            .filter(|n| displayed.contains(&n.id))
            .all(|n| !n.unread));
        assert_eq!(store::kv_get(&c, READ_KEY).unwrap(), None);
    }

    #[test]
    fn interleaved_and_stale_acknowledgments_union_ids_without_reading_other_notices() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("notices.db");
        let a = store::open_at(&path).unwrap();
        let b = store::open_at(&path).unwrap();
        let t = 1_800_000_000;
        seed(&a, t);
        let old_snapshot = vec!["question.E-001".to_string()];
        let newer_snapshot = vec!["goal_done.G-001.1800000001".to_string()];
        mark_read_in(&b, &newer_snapshot, t + 20).unwrap();
        mark_read_in(&a, &old_snapshot, t + 10).unwrap();
        mark_read_in(&b, &newer_snapshot, t + 30).unwrap();
        mark_read_in(&a, &[], t + 40).unwrap();
        let unread: Vec<_> = list_in(&a, t + 40)
            .unwrap()
            .into_iter()
            .filter(|n| n.unread)
            .map(|n| n.id)
            .collect();
        assert_eq!(unread, ["mission_blocked.M-001.1800000002"]);
        let saved: Vec<String> =
            serde_json::from_str(&store::kv_get(&a, "notices.read_ids").unwrap().unwrap()).unwrap();
        assert_eq!(saved, ["goal_done.G-001.1800000001", "question.E-001"]);
    }

    #[test]
    fn pre_upgrade_cutoff_is_honored_but_never_advanced() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        store::kv_set(&c, READ_KEY, &(t + 1).to_string()).unwrap();
        let notices = list_in(&c, t + 10).unwrap();
        assert!(notices[0].unread);
        assert!(!notices[1].unread && !notices[2].unread);
        mark_read_in(&c, &[notices[0].id.clone()], t + 10).unwrap();
        assert_eq!(
            store::kv_get(&c, READ_KEY).unwrap().as_deref(),
            Some("1800000001")
        );
        assert!(list_in(&c, t + 10).unwrap().iter().all(|n| !n.unread));
    }

    #[test]
    fn acknowledgments_ignore_unknown_ids_and_prune_resolved_and_expired_ids() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        let mut ids = notice_ids(&c, t + 10);
        ids.push("question.E-future".into());
        ids.push(ids[0].clone());
        mark_read_in(&c, &ids, t + 10).unwrap();
        let saved: Vec<String> =
            serde_json::from_str(&store::kv_get(&c, "notices.read_ids").unwrap().unwrap()).unwrap();
        assert_eq!(saved.len(), 3);
        assert!(!saved.contains(&"question.E-future".to_string()));
        c.execute(
            "UPDATE escalations SET status = 'answered' WHERE id = 'E-001'",
            [],
        )
        .unwrap();
        mark_read_in(&c, &ids, t + WINDOW_SECS + 100).unwrap();
        assert_eq!(
            store::kv_get(&c, "notices.read_ids").unwrap().as_deref(),
            Some("[\"mission_blocked.M-001.1800000002\"]")
        );
        c.execute(
            "INSERT INTO escalations (id, kind, question, safe_answer, created_at, deadline_at)
             VALUES ('E-future', 'review', 'New question', 'wait', ?1, ?2)",
            params![t + 1, t + 3600],
        )
        .unwrap();
        assert!(
            list_in(&c, t + WINDOW_SECS + 100)
                .unwrap()
                .iter()
                .find(|n| n.id == "question.E-future")
                .unwrap()
                .unread
        );
    }

    #[test]
    fn malformed_read_ids_fail_listing_and_acknowledgment_without_writes() {
        let c = store::test_conn();
        seed(&c, 1_800_000_000);
        for malformed in ["not-json", "{}", "null", "[1]", "[\"question.E-001\",]"] {
            store::kv_set(&c, "notices.read_ids", malformed).unwrap();
            assert!(list_in(&c, 1_800_000_010).is_err(), "accepted {malformed}");
            assert!(mark_read_in(&c, &["question.E-001".into()], 1_800_000_010).is_err());
            assert_eq!(
                store::kv_get(&c, "notices.read_ids").unwrap().as_deref(),
                Some(malformed)
            );
            assert_eq!(store::kv_get(&c, READ_KEY).unwrap(), None);
        }
    }

    #[test]
    fn invalid_acknowledgments_are_rejected_without_writes() {
        let t = 1_800_000_000;
        let mut accepted = Vec::new();
        for (case, ids, now) in [
            ("too many IDs", vec!["question.E-001".into(); 4097], t),
            ("too long", vec!["x".repeat(513)], t),
            ("empty ID", vec![String::new()], t),
            ("newline", vec!["question.E-001\n".into()], t),
            ("Unicode control", vec!["question.\u{0085}".into()], t),
            ("NUL", vec!["question.E-001\0".into()], t),
            ("negative time", vec!["question.E-001".into()], -1),
        ] {
            let c = store::test_conn();
            seed(&c, t);
            if mark_read_in(&c, &ids, now).is_ok() {
                accepted.push(case);
            } else {
                assert_eq!(store::kv_get(&c, "notices.read_ids").unwrap(), None);
                assert_eq!(store::kv_get(&c, READ_KEY).unwrap(), None);
            }
        }
        assert!(accepted.is_empty(), "accepted invalid inputs: {accepted:?}");
        let c = store::test_conn();
        seed(&c, t);
        mark_read_in(&c, &vec!["x".repeat(512); 4096], t).unwrap();
        assert!(list_in(&c, t + 10).unwrap().iter().all(|n| n.unread));
    }

    #[test]
    fn acknowledgment_list_failure_preserves_both_read_markers() {
        let c = store::test_conn();
        seed(&c, 1_800_000_000);
        let saved = "[\"question.E-001\"]";
        store::kv_set(&c, "notices.read_ids", saved).unwrap();
        store::kv_set(&c, READ_KEY, "100").unwrap();
        c.execute_batch("ALTER TABLE missions RENAME TO hidden_missions")
            .unwrap();
        assert!(mark_read_in(&c, &["goal_done.G-001.1800000001".into()], 1_800_000_010).is_err());
        assert_eq!(
            store::kv_get(&c, "notices.read_ids").unwrap().as_deref(),
            Some(saved)
        );
        assert_eq!(store::kv_get(&c, READ_KEY).unwrap().as_deref(), Some("100"));
    }

    #[test]
    fn connection_ids_distinguish_failure_events_but_not_report_refreshes() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        crate::provider_health::record_in(&c, &connection_report(t + 1, Some(t)));
        let ids = notice_ids(&c, t + 10);
        mark_read_in(&c, &ids, t + 10).unwrap();
        crate::provider_health::record_in(&c, &connection_report(t + 2, Some(t)));
        assert_eq!(notice_ids(&c, t + 10), ids);
        assert!(!list_in(&c, t + 10).unwrap()[0].unread);
        crate::provider_health::record_in(&c, &connection_report(t + 3, Some(t + 1)));
        let next = list_in(&c, t + 10).unwrap();
        assert_ne!(next[0].id, ids[0]);
        assert!(next[0].unread);
        assert_eq!(next[0].at, t + 1);
    }

    #[test]
    fn same_second_connection_failures_do_not_share_acknowledgments() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        let mut report = connection_report(t + 1, Some(t));
        crate::provider_health::record_in(&c, &report);
        let ids = notice_ids(&c, t + 10);
        mark_read_in(&c, &ids, t + 10).unwrap();
        assert!(!list_in(&c, t + 10).unwrap()[0].unread);

        report.providers[0].last_failure.as_mut().unwrap().summary =
            "Another request timed out".into();
        crate::provider_health::record_in(&c, &report);
        let next = list_in(&c, t + 10).unwrap();
        assert!(next[0].unread);
        assert_ne!(next[0].id, ids[0]);
        assert_eq!(next[0].at, t);
        assert!(!next[0].id.contains("Another request timed out"));

        report.checked_at = t + 2;
        crate::provider_health::record_in(&c, &report);
        let refreshed = list_in(&c, t + 10).unwrap();
        assert_eq!(refreshed[0].id, next[0].id);
        assert!(refreshed[0].unread);
    }

    #[test]
    fn connection_ids_stay_stable_while_a_failure_free_condition_persists() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        crate::provider_health::record_in(&c, &connection_report(t, None));
        let ids = notice_ids(&c, t + 10);
        mark_read_in(&c, &ids, t + 10).unwrap();
        crate::provider_health::record_in(&c, &connection_report(t + 1, None));
        let next = list_in(&c, t + 10).unwrap();
        assert_eq!(next[0].id, ids[0]);
        assert!(!next[0].unread);

        let mut recovered = connection_report(t + 2, None);
        recovered.providers[0].state = "ok".into();
        crate::provider_health::record_in(&c, &recovered);
        crate::provider_health::record_in(&c, &connection_report(t + 3, None));
        let again = list_in(&c, t + 10).unwrap();
        assert_ne!(again[0].id, ids[0]);
        assert!(again[0].unread);
    }

    #[test]
    fn os_list_failure_does_not_advance_marker_or_lose_pending_notices() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        store::kv_set(&c, SHOWN_KEY, &(t - 1).to_string()).unwrap();
        c.execute_batch("ALTER TABLE missions RENAME TO hidden_missions")
            .unwrap();
        assert!(take_for_os_in(&c, t + 10).is_err());
        assert_eq!(
            store::kv_get(&c, SHOWN_KEY).unwrap().as_deref(),
            Some("1799999999")
        );
        c.execute_batch("ALTER TABLE hidden_missions RENAME TO missions")
            .unwrap();
        assert_eq!(take_for_os_in(&c, t + 10).unwrap().len(), 3);
    }

    #[test]
    fn os_marker_never_moves_backwards_even_while_disabled() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        store::kv_set(&c, SHOWN_KEY, &(t + 10).to_string()).unwrap();
        for switch in ["on", "off"] {
            store::kv_set(&c, OS_SWITCH_KEY, switch).unwrap();
            assert!(take_for_os_in(&c, t - 10).unwrap().is_empty());
            assert_eq!(
                store::kv_get(&c, SHOWN_KEY).unwrap().as_deref(),
                Some("1800000010")
            );
        }
        store::kv_set(&c, OS_SWITCH_KEY, "on").unwrap();
        assert!(take_for_os_in(&c, t + 20).unwrap().is_empty());
    }

    #[test]
    fn os_notifications_skip_history_and_respect_the_switch() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        assert!(
            take_for_os_in(&c, t + 10).unwrap().is_empty(),
            "first run shows nothing old"
        );
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES ('G-002', 'Docs', 'failed', ?1, ?1)",
            params![t + 20],
        )
        .unwrap();
        let shown = take_for_os_in(&c, t + 30).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].kind, "goal_failed");
        assert!(take_for_os_in(&c, t + 40).unwrap().is_empty(), "shown once");
        store::kv_set(&c, OS_SWITCH_KEY, "off").unwrap();
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES ('G-003', 'More', 'done', ?1, ?1)",
            params![t + 50],
        )
        .unwrap();
        assert!(take_for_os_in(&c, t + 60).unwrap().is_empty());
        store::kv_set(&c, OS_SWITCH_KEY, "on").unwrap();
        assert!(
            take_for_os_in(&c, t + 70).unwrap().is_empty(),
            "off skips history"
        );
    }

    #[test]
    fn finished_failures_and_done_goals_expire_only_after_seven_days() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        seed(&c, t);
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES ('G-002', 'Failed goal', 'failed', ?1, ?1)",
            params![t + 1],
        ).unwrap();
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, created_at, updated_at) VALUES ('M-003', 'r', 'Failed mission', 'implementer', 'failed', ?1, ?1)",
            params![t + 1],
        ).unwrap();
        let at_boundary = list_in(&c, t + 1 + WINDOW_SECS).unwrap();
        let mut finished: Vec<_> = at_boundary
            .iter()
            .filter(|n| !n.open)
            .map(|n| n.kind.as_str())
            .collect();
        finished.sort_unstable();
        assert_eq!(finished, ["goal_done", "goal_failed", "mission_failed"]);
        let after = list_in(&c, t + 2 + WINDOW_SECS).unwrap();
        assert!(after.iter().all(|n| n.open));
    }

    #[test]
    fn attention_events_coalesce_and_alert_again_after_a_quiet_gap() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        record_event_in(
            &c,
            t,
            "tool.qoder.deploy",
            "denied",
            "qoder was blocked from deploy",
            "Blocked by policy",
            "safety",
            Some("agentos-studio"),
        )
        .unwrap();
        let first = list_in(&c, t + 10).unwrap();
        assert_eq!(first.len(), 1);
        let id = first[0].id.clone();
        assert_eq!(first[0].kind, "denied");
        assert_eq!(first[0].repo.as_deref(), Some("agentos-studio"));
        assert!(first[0].unread && first[0].open);
        mark_read_in(&c, std::slice::from_ref(&id), t + 10).unwrap();
        // A retry inside the quiet window updates the same notice and keeps it read.
        record_event_in(
            &c,
            t + 60,
            "tool.qoder.deploy",
            "denied",
            "qoder was blocked from deploy",
            "Still blocked",
            "safety",
            Some("agentos-studio"),
        )
        .unwrap();
        let repeat = list_in(&c, t + 120).unwrap();
        assert_eq!(repeat.len(), 1);
        assert_eq!(repeat[0].id, id);
        assert!(!repeat[0].unread);
        assert_eq!(repeat[0].detail, "Still blocked (seen 2 times)");
        // After a quiet gap the same key is a fresh notice.
        record_event_in(
            &c,
            t + 700,
            "tool.qoder.deploy",
            "denied",
            "qoder was blocked from deploy",
            "Still blocked",
            "safety",
            None,
        )
        .unwrap();
        let fresh = list_in(&c, t + 710).unwrap();
        assert_eq!(fresh.len(), 1);
        assert_ne!(fresh[0].id, id);
        assert!(fresh[0].unread);
    }

    #[test]
    fn audit_denials_appear_as_safety_notices_for_a_day() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        c.execute(
            "INSERT INTO audit (at, action, target, detail, outcome) VALUES
             (?1, 'file.write', 'C:/repo/a.rs', 'outside the worktree', 'denied'),
             (?2, 'tool.call', 'rm -rf', 'policy', 'denied'),
             (?3, 'update.apply', 'studio', 'ok', 'ok')",
            params![t, t + 1, t + 2],
        )
        .unwrap();
        let notices = list_in(&c, t + 10).unwrap();
        let denied: Vec<_> = notices.iter().filter(|n| n.kind == "denied").collect();
        assert_eq!(denied.len(), 2);
        assert!(denied
            .iter()
            .all(|n| n.view == "safety" && n.open && n.unread));
        // Grouped per action and target: a repeat counts, it does not add a row.
        c.execute(
            "INSERT INTO audit (at, action, target, detail, outcome)
             VALUES (?1, 'file.write', 'C:/repo/a.rs', 'again', 'denied')",
            params![t + 3],
        )
        .unwrap();
        let again = list_in(&c, t + 10).unwrap();
        assert_eq!(again.iter().filter(|n| n.kind == "denied").count(), 2);
        assert!(again.iter().any(|n| n.detail.contains("2 attempts")));
        // Refusals older than a day drop out.
        let later = list_in(&c, t + DENIED_WINDOW_SECS + 100).unwrap();
        assert!(later.iter().all(|n| n.kind != "denied"));
    }

    #[test]
    fn a_running_goal_with_every_mission_paused_is_a_notice() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at)
             VALUES ('G-010', 'Ship release', 'running', ?1, ?1)",
            params![t],
        )
        .unwrap();
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, goal_id, created_at, updated_at)
             VALUES ('M-010', 'r', 'First', 'implementer', 'paused', 'G-010', ?1, ?1),
                    ('M-011', 'r', 'Second', 'implementer', 'queued', 'G-010', ?2, ?2)",
            params![t, t + 30],
        )
        .unwrap();
        let notices = list_in(&c, t + 100).unwrap();
        let stalled: Vec<_> = notices
            .iter()
            .filter(|n| n.kind == "goal_stalled")
            .collect();
        assert_eq!(stalled.len(), 1);
        assert_eq!(stalled[0].entity_id, "G-010");
        assert_eq!(stalled[0].view, "goals");
        assert!(stalled[0].open && stalled[0].unread);
        assert!(stalled[0].detail.contains("M-010"));
        assert_eq!(stalled[0].at, t);
    }

    #[test]
    fn a_paused_mission_only_alerts_when_no_mission_is_running() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        c.execute(
            "INSERT INTO goals (id, outcome, status, created_at, updated_at) VALUES
             ('G-011', 'Busy goal', 'running', ?1, ?1),
             ('G-012', 'Paused goal', 'paused', ?1, ?1)",
            params![t],
        )
        .unwrap();
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, goal_id, created_at, updated_at) VALUES
             ('M-012', 'r', 'Running', 'implementer', 'running', 'G-011', ?1, ?1),
             ('M-013', 'r', 'Paused', 'implementer', 'paused', 'G-011', ?1, ?1),
             ('M-014', 'r', 'Paused too', 'implementer', 'paused', 'G-012', ?1, ?1)",
            params![t],
        )
        .unwrap();
        let notices = list_in(&c, t + 10).unwrap();
        assert!(notices.iter().all(|n| n.kind != "goal_stalled"));
    }

    #[test]
    fn a_goal_paused_for_unmerged_pull_requests_names_them() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        c.execute(
            "INSERT INTO goals (id, outcome, status, note, created_at, updated_at)
             VALUES ('G-020', 'Ship release', 'paused', 'Pull requests wait to merge', ?1, ?2)",
            params![t, t + 60],
        )
        .unwrap();
        store::kv_set(
            &c,
            "goal.reason.G-020",
            &format!(
                r#"{{"at":{},"detail":"Pull requests wait to merge: M-020 https://github.com/o/r/pull/7 (2 failed merge attempts: conflict in README.md)"}}"#,
                t + 60
            ),
        )
        .unwrap();
        let notices = list_in(&c, t + 100).unwrap();
        let paused: Vec<_> = notices
            .iter()
            .filter(|n| n.kind == "goal_stalled")
            .collect();
        assert_eq!(paused.len(), 1);
        assert_eq!(paused[0].entity_id, "G-020");
        assert_eq!(paused[0].view, "goals");
        assert!(paused[0].title.contains("not merged"));
        assert!(paused[0].detail.contains("M-020"));
        assert_eq!(paused[0].at, t + 60);
        assert!(paused[0].open && paused[0].unread);
    }

    #[test]
    fn a_done_mission_whose_merge_keeps_failing_is_a_notice() {
        let c = store::test_conn();
        let t = 1_800_000_000;
        c.execute(
            "INSERT INTO missions (id, repo, goal, role, status, created_at, updated_at)
             VALUES ('M-020', 'r', 'Fix CI', 'implementer', 'done', ?1, ?1)",
            params![t],
        )
        .unwrap();
        store::kv_set(
            &c,
            &crate::goal_loop::merge_fail_key("M-020"),
            &format!("3:{}:pull request is conflicting", t + 50),
        )
        .unwrap();
        let notices = list_in(&c, t + 100).unwrap();
        let stuck: Vec<_> = notices.iter().filter(|n| n.kind == "merge_stuck").collect();
        assert_eq!(stuck.len(), 1);
        assert_eq!(stuck[0].entity_id, "M-020");
        assert_eq!(stuck[0].view, "mission");
        assert!(stuck[0].detail.contains("conflicting"));
        assert_eq!(stuck[0].at, t + 50);
        assert!(stuck[0].open && stuck[0].unread);

        store::kv_set(
            &c,
            &crate::goal_loop::merge_fail_key("M-020"),
            &format!("2:{}:pull request is conflicting", t + 50),
        )
        .unwrap();
        assert!(list_in(&c, t + 100)
            .unwrap()
            .iter()
            .all(|n| n.kind != "merge_stuck"));
        store::kv_set(&c, &crate::goal_loop::merge_key("M-020"), "merged:1").unwrap();
        store::kv_set(
            &c,
            &crate::goal_loop::merge_fail_key("M-020"),
            &format!("4:{}:pull request is conflicting", t + 60),
        )
        .unwrap();
        assert!(list_in(&c, t + 100)
            .unwrap()
            .iter()
            .all(|n| n.kind != "merge_stuck"));
    }
}
