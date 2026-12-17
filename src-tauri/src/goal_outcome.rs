//! Goal outcome ledger: one line of facts per finished or paused goal.
//!
//! When a goal reaches `done`, `paused` or `failed`, Studio records an outcome: goal rounds,
//! missions, merges, rejections, salvaged exits, metered spend and duration. The ledger entry
//! lives in kv `goal.outcome.<id>`, is written as a vault note (`01_Projects/Goals/<id>-outcome.md`)
//! and once as a `goal.outcome` report row. The agent cards and the weekly ship summary read the
//! ledger. A repeated call for the same status and goal update is a no-op, so a pass that runs
//! twice never duplicates the note or the report row.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::goals::Goal;
use crate::missions::Mission;
use crate::store;
use crate::vault::Vault;

/// Goal statuses that write an outcome line.
pub const STATUSES: [&str; 3] = ["done", "paused", "failed"];

/// kv key holding the goal's latest outcome as JSON.
pub fn key(goal_id: &str) -> String {
    format!("goal.outcome.{goal_id}")
}

/// Where the outcome note lives, beside the goal note (not in the goal folder, so the folder's
/// generated-file cleanup never touches it).
pub fn note_rel(goal_id: &str) -> String {
    format!("01_Projects/Goals/{goal_id}-outcome.md")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GoalOutcome {
    pub goal: String,
    pub outcome: String,
    /// `done`, `paused` or `failed`.
    pub status: String,
    pub at: i64,
    /// Goal rounds: the first pass is 1, plus one per reopen.
    pub rounds: u32,
    pub missions: usize,
    pub merges: usize,
    pub rejections: u32,
    pub salvaged: usize,
    pub spend_usd: f64,
    pub duration_secs: i64,
    /// Implementer agents with at least one mission under the goal, sorted.
    pub agents: Vec<String>,
}

/// A duration people read: seconds under a minute, minutes under two hours, then hours and minutes.
/// Pure.
pub fn duration_label(secs: i64) -> String {
    let secs = secs.max(0);
    let mins = secs / 60;
    if mins >= 120 {
        format!("{} h {} min", mins / 60, mins % 60)
    } else if mins >= 1 {
        format!("{mins} min")
    } else {
        format!("{secs} s")
    }
}

/// Count missions whose merged outcome is a merge (not skipped or closed). Pure over the lookup.
pub fn merge_count(ms: &[Mission], outcome: impl Fn(&str) -> Option<String>) -> usize {
    ms.iter()
        .filter(|m| {
            outcome(&m.id)
                .map(|o| o.starts_with("merged"))
                .unwrap_or(false)
        })
        .count()
}

/// Implementer agents with at least one mission under the goal, sorted and deduplicated. Pure.
pub fn agents_of(ms: &[Mission]) -> Vec<String> {
    let set: BTreeSet<String> = ms
        .iter()
        .map(|m| m.agent.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    set.into_iter().collect()
}

/// Finished goals per agent: every `done` outcome contributes one finished goal to each agent in
/// its list. Feeds the agent cards' measured scores. Pure.
pub fn finished_goals_by_agent(outcomes: &[GoalOutcome]) -> BTreeMap<String, usize> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    for o in outcomes.iter().filter(|o| o.status == "done") {
        for a in &o.agents {
            *out.entry(a.clone()).or_default() += 1;
        }
    }
    out
}

/// Build the outcome from the goal, its missions and the recorded store facts. `now` is when the
/// outcome is written.
pub fn build(g: &Goal, ms: &[Mission], now: i64) -> GoalOutcome {
    let salvaged = store::open()
        .ok()
        .map(|c| {
            ms.iter()
                .filter_map(|m| crate::agent_log::for_mission_in(&c, &m.id).ok())
                .flatten()
                .filter(|e| e.kind == "incomplete_exit")
                .count()
        })
        .unwrap_or(0);
    let rejections = ms.iter().map(|m| crate::goal_loop::rejects(&m.id)).sum();
    GoalOutcome {
        goal: g.id.clone(),
        outcome: g.outcome.clone(),
        status: g.status.clone(),
        at: now,
        rounds: 1 + crate::reopen::auto_rounds(&g.id),
        missions: ms.len(),
        merges: merge_count(ms, crate::goal_loop::merge_outcome),
        rejections,
        salvaged,
        spend_usd: crate::goals::spent(ms),
        duration_secs: (now - g.created_at).max(0),
        agents: agents_of(ms),
    }
}

/// The outcome as a Markdown note for Obsidian. Pure.
pub fn render_note(o: &GoalOutcome) -> String {
    let recorded = chrono::DateTime::from_timestamp(o.at, 0)
        .map(|t| t.to_rfc3339())
        .unwrap_or_default();
    let mut s = String::new();
    s.push_str("---\n");
    s.push_str("type: goal-outcome\n");
    s.push_str(&format!("goal: {}\n", o.goal));
    s.push_str(&format!("status: {}\n", o.status));
    s.push_str("generated_by: agentos-studio\n");
    s.push_str(&format!("recorded: {recorded}\n"));
    s.push_str("---\n\n");
    s.push_str(&format!("# Goal {} outcome\n\n", o.goal));
    s.push_str(&format!("- Outcome: {}\n", o.outcome));
    s.push_str(&format!("- Status: {}\n", o.status));
    s.push_str(&format!("- Rounds: {}\n", o.rounds));
    s.push_str(&format!("- Missions: {}\n", o.missions));
    s.push_str(&format!("- Merges: {}\n", o.merges));
    s.push_str(&format!("- Rejections: {}\n", o.rejections));
    s.push_str(&format!("- Salvaged exits: {}\n", o.salvaged));
    s.push_str(&format!("- Metered spend: ${:.2}\n", o.spend_usd));
    s.push_str(&format!(
        "- Duration: {}\n",
        duration_label(o.duration_secs)
    ));
    if !o.agents.is_empty() {
        s.push_str(&format!("- Agents: {}\n", o.agents.join(", ")));
    }
    s.push_str(&format!(
        "\nGoal note: [[{}|{}]]\n",
        crate::goals::note_rel(&o.goal).trim_end_matches(".md"),
        o.goal
    ));
    s
}

/// The outcome as one line for reports and summaries. Pure.
pub fn summary(o: &GoalOutcome) -> String {
    format!(
        "{} rounds, {} missions, {} merges, {} rejections, {} salvaged exits, ${:.2} metered spend, duration {}",
        o.rounds,
        o.missions,
        o.merges,
        o.rejections,
        o.salvaged,
        o.spend_usd,
        duration_label(o.duration_secs)
    )
}

/// The stored outcome for one goal. `Ok(None)` when no outcome has been recorded.
pub fn get(goal_id: &str) -> Result<Option<GoalOutcome>> {
    let c = store::open()?;
    let Some(raw) = store::kv_get(&c, &key(goal_id))? else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&raw).ok())
}

/// Every stored outcome, oldest key first.
pub fn list() -> Result<Vec<GoalOutcome>> {
    let c = store::open()?;
    let mut st = c.prepare("SELECT value FROM kv WHERE key LIKE 'goal.outcome.%' ORDER BY key")?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows
        .flatten()
        .filter_map(|raw| serde_json::from_str(&raw).ok())
        .collect())
}

/// Record the goal's outcome if its status is `done`, `paused` or `failed`. Returns `Ok(None)`
/// for any other status and for a repeat call with the same status for the same goal update, so
/// one finish or pause writes one note and one report row.
pub fn record(v: &Vault, goal_id: &str) -> Result<Option<GoalOutcome>> {
    let Some(g) = crate::goals::get(goal_id)? else {
        return Ok(None);
    };
    if !STATUSES.contains(&g.status.as_str()) {
        return Ok(None);
    }
    let now = store::now();
    let o = build(&g, &crate::goals::missions_of(goal_id)?, now);
    let c = store::open()?;
    if let Some(raw) = store::kv_get(&c, &key(goal_id))? {
        if let Ok(prev) = serde_json::from_str::<GoalOutcome>(&raw) {
            if prev.status == o.status && prev.at >= g.updated_at {
                return Ok(None);
            }
        }
    }
    store::kv_set(&c, &key(goal_id), &serde_json::to_string(&o)?)?;
    drop(c);
    let note = v.write_note(&note_rel(goal_id), &render_note(&o));
    let repo = g.repos.first().cloned().unwrap_or_default();
    let title = format!("Goal {} {}", o.status, o.outcome);
    let body = format!("{}.\n\n{}", summary(&o), g.note);
    if let Err(e) = crate::reports::record_here("goal.outcome", &repo, &title, &body, goal_id) {
        eprintln!("goal_outcome: report row for {goal_id} failed: {e:#}");
    }
    note?;
    Ok(Some(o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::goals::{Check, NewGoal};

    #[test]
    fn duration_labels_are_compact() {
        assert_eq!(duration_label(0), "0 s");
        assert_eq!(duration_label(45), "45 s");
        assert_eq!(duration_label(60), "1 min");
        assert_eq!(duration_label(59 * 60 + 59), "59 min");
        assert_eq!(duration_label(2 * 3600 + 30 * 60), "2 h 30 min");
        assert_eq!(duration_label(-5), "0 s");
    }

    #[test]
    fn a_finished_goal_outcome_counts_facts_and_renders_its_note() {
        let d = tempfile::tempdir().unwrap();
        store::set_test_db(Some(d.path().join("studio.db")));
        let goal = crate::goals::create(&NewGoal {
            outcome: "Ship the probe".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("ask".into()),
        })
        .unwrap();
        let goal = crate::goals::set_status(&goal.id, &["planning"], "running", "planned").unwrap();
        let m1 = crate::missions::create(
            "agentos-sandbox-1",
            "one",
            "a",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        let m2 = crate::missions::create(
            "agentos-sandbox-1",
            "two",
            "a",
            "implementer",
            "antigravity",
            "",
            "",
            0.0,
        )
        .unwrap();
        crate::goals::attach(&goal.id, &m1.id).unwrap();
        crate::goals::attach(&goal.id, &m2.id).unwrap();
        let c = store::open().unwrap();
        c.execute(
            "UPDATE missions SET status = 'done', spent_usd = 0.25, updated_at = 2000 WHERE id = ?1",
            [&m1.id],
        )
        .unwrap();
        c.execute(
            "UPDATE missions SET status = 'done', spent_usd = 0.5, updated_at = 2000 WHERE id = ?1",
            [&m2.id],
        )
        .unwrap();
        store::kv_set(&c, &crate::goal_loop::merge_key(&m1.id), "merged:1900").unwrap();
        store::kv_set(&c, &crate::goal_loop::merge_key(&m2.id), "merged:1950").unwrap();
        store::kv_set(&c, &format!("mission.rejects.{}", m1.id), "1").unwrap();
        crate::reopen::mark_round_taken(&goal.id);
        crate::agent_log::record_in(
            &c,
            &crate::agent_log::NewEvent {
                mission_id: Some(&m1.id),
                kind: "incomplete_exit",
                from_agent: "claude-code",
                summary: "worker exited without complete_task",
                ..Default::default()
            },
        )
        .unwrap();
        let goal = crate::goals::set_status(&goal.id, &["running"], "done", "ok").unwrap();
        let minutes = 2 * 3600 + 30 * 60;
        let o = build(
            &goal,
            &crate::goals::missions_of(&goal.id).unwrap(),
            goal.created_at + minutes,
        );
        assert_eq!(o.rounds, 2);
        assert_eq!(o.missions, 2);
        assert_eq!(o.merges, 2);
        assert_eq!(o.rejections, 1);
        assert_eq!(o.salvaged, 1);
        assert!((o.spend_usd - 0.75).abs() < 1e-9);
        assert_eq!(o.duration_secs, minutes);
        assert_eq!(o.agents, vec!["antigravity", "claude-code"]);
        let note = render_note(&o);
        assert!(note.contains("type: goal-outcome"));
        assert!(note.contains("- Rounds: 2"));
        assert!(note.contains("- Merges: 2"));
        assert!(note.contains("- Salvaged exits: 1"));
        assert!(note.contains("- Duration: 2 h 30 min"));
        assert!(note.contains("[[01_Projects/Goals/G-001|G-001]]"));
        let line = summary(&o);
        assert!(line.contains("2 rounds, 2 missions, 2 merges, 1 rejections"));
        assert!(line.contains("$0.75 metered spend, duration 2 h 30 min"));
        store::set_test_db(None);
    }

    #[test]
    fn record_writes_one_note_and_one_report_row_and_skips_a_repeat() {
        let d = tempfile::tempdir().unwrap();
        store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path());
        let g = crate::goals::create(&NewGoal {
            outcome: "Ship the ledger".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("ask".into()),
        })
        .unwrap();
        crate::goals::set_status(&g.id, &["planning"], "running", "planned").unwrap();
        let m = crate::missions::create(
            "agentos-sandbox-1",
            "one",
            "a",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        crate::goals::attach(&g.id, &m.id).unwrap();
        {
            let c = store::open().unwrap();
            c.execute(
                "UPDATE missions SET status = 'done', spent_usd = 0.4, updated_at = 2000 WHERE id = ?1",
                [&m.id],
            )
            .unwrap();
            store::kv_set(&c, &crate::goal_loop::merge_key(&m.id), "merged:1900").unwrap();
            store::kv_set(&c, &format!("mission.rejects.{}", m.id), "2").unwrap();
        }
        crate::goals::set_status(&g.id, &["running"], "done", "all merged").unwrap();

        let o = record(&v, &g.id).unwrap().expect("an outcome");
        assert_eq!(o.goal, g.id);
        assert_eq!(o.status, "done");
        assert_eq!(o.missions, 1);
        assert_eq!(o.merges, 1);
        assert_eq!(o.rejections, 2);
        assert!((o.spend_usd - 0.4).abs() < 1e-9);
        assert_eq!(o.agents, vec!["claude-code"]);
        assert_eq!(get(&g.id).unwrap().as_ref(), Some(&o));

        let note_path = d.path().join(note_rel(&g.id));
        let note = std::fs::read_to_string(&note_path).unwrap();
        assert!(note.contains("# Goal G-001 outcome"));
        assert!(note.contains("- Status: done"));
        assert!(note.contains("- Merges: 1"));

        let rows = crate::reports::list(0, "", 50).unwrap();
        let mine: Vec<_> = rows.iter().filter(|r| r.kind == "goal.outcome").collect();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].title, "Goal done Ship the ledger");
        assert!(mine[0]
            .body
            .contains("1 rounds, 1 missions, 1 merges, 2 rejections"));
        assert!(mine[0].body.contains("duration"));
        assert_eq!(mine[0].reference, g.id);

        assert!(
            record(&v, &g.id).unwrap().is_none(),
            "a repeat call writes nothing"
        );
        let again: Vec<_> = crate::reports::list(0, "", 50)
            .unwrap()
            .into_iter()
            .filter(|r| r.kind == "goal.outcome")
            .collect();
        assert_eq!(again.len(), 1, "no duplicate report row");

        crate::goals::set_status(&g.id, &["done"], "paused", "waiting").unwrap();
        let paused = record(&v, &g.id).unwrap().expect("paused outcome");
        assert_eq!(paused.status, "paused");
        let note = std::fs::read_to_string(&note_path).unwrap();
        assert!(note.contains("- Status: paused"));
        let rows: Vec<_> = crate::reports::list(0, "", 50)
            .unwrap()
            .into_iter()
            .filter(|r| r.kind == "goal.outcome")
            .collect();
        assert_eq!(rows.len(), 2);

        store::set_test_db(None);
    }

    #[test]
    fn finished_goals_count_per_agent_only_for_done_outcomes() {
        let mk = |goal: &str, status: &str, agents: &[&str]| GoalOutcome {
            goal: goal.into(),
            outcome: "x".into(),
            status: status.into(),
            at: 0,
            rounds: 1,
            missions: agents.len(),
            merges: 0,
            rejections: 0,
            salvaged: 0,
            spend_usd: 0.0,
            duration_secs: 0,
            agents: agents.iter().map(|s| s.to_string()).collect(),
        };
        let outs = vec![
            mk("G-1", "done", &["claude-code", "antigravity"]),
            mk("G-2", "done", &["claude-code"]),
            mk("G-3", "paused", &["claude-code"]),
            mk("G-4", "failed", &["hermes"]),
        ];
        let map = finished_goals_by_agent(&outs);
        assert_eq!(map.get("claude-code"), Some(&2));
        assert_eq!(map.get("antigravity"), Some(&1));
        assert!(!map.contains_key("hermes"));
    }
}
