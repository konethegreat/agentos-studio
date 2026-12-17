//! Goal supervisor: a deterministic verdict for every active goal on each tick.
//!
//! The supervisor reads the recorded facts (mission states, done check failures, metered spend,
//! the automatic reopening round, approved pull requests still unmerged) and writes one verdict
//! per goal to kv `goal.verdict.<id>`: done when the checks passed, continue while open work
//! exists, pause when the budget is spent, the reopening round is used with nothing queued, or no
//! work is open and the checks did not pass. The verdict is shown on the goal; the completion and
//! goal loop passes still own the actual status changes.
//!
//! When the facts conflict (for example approved green pull requests and nothing running or
//! queued) a headless agent is asked for an advisory opinion at most once per interval. Its
//! answer is stored in kv `goal.advisory.<id>` and never changes the goal by itself.

use serde::{Deserialize, Serialize};

use crate::goals::Goal;
use crate::missions::Mission;
use crate::store;
use crate::vault::Vault;

pub const JUDGE_INTERVAL_SECS: i64 = 30 * 60;
pub const JUDGE_TIMEOUT_S: u64 = 60;
/// The judge never runs as Hermes: the owner asked that Studio leave Hermes processes alone.
pub const JUDGE_AGENTS: [&str; 2] = ["claude-code", "antigravity"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Done,
    Continue,
    Pause,
}

impl Decision {
    pub fn as_str(self) -> &'static str {
        match self {
            Decision::Done => "done",
            Decision::Continue => "continue",
            Decision::Pause => "pause",
        }
    }
}

/// The deterministic facts one verdict is computed from. Pure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// Missions that can still move: queued, running, review or blocked.
    pub open_missions: usize,
    pub running_missions: usize,
    /// Missions finished and approved.
    pub settled_missions: usize,
    pub failed_missions: usize,
    /// Approved pull requests on done missions with no recorded merge outcome.
    pub green_prs: usize,
    pub checks_pass: bool,
    pub checks_failed: bool,
    pub budget_exhausted: bool,
    pub round_cap_reached: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Advisory {
    pub at: i64,
    pub by: String,
    pub question: String,
    pub answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Verdict {
    pub decision: Decision,
    pub reason: String,
    pub at: i64,
    pub open_missions: usize,
    pub running_missions: usize,
    pub green_prs: usize,
    pub conflict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisory: Option<Advisory>,
}

pub fn key(goal_id: &str) -> String {
    format!("goal.verdict.{goal_id}")
}

pub fn advisory_key(goal_id: &str) -> String {
    format!("goal.advisory.{goal_id}")
}

fn judge_key(goal_id: &str) -> String {
    format!("goal.judge.{goal_id}")
}

fn fails_key(goal_id: &str) -> String {
    format!("goal.dodfail.{goal_id}")
}

/// Facts that conflict with each other, as one line. Pure.
pub fn conflict(facts: &Facts) -> Option<String> {
    if facts.checks_pass && facts.open_missions > 0 {
        return Some(format!(
            "every done check passed while {} mission(s) are still open",
            facts.open_missions
        ));
    }
    if facts.green_prs > 0 && facts.running_missions == 0 && facts.open_missions == 0 {
        return Some(format!(
            "{} approved pull request(s) are green but no mission is running or queued",
            facts.green_prs
        ));
    }
    None
}

/// The verdict for one set of facts. Pure.
pub fn decide(facts: &Facts, now: i64) -> Verdict {
    let (decision, reason) = if facts.checks_pass {
        (Decision::Done, "every done check passed".to_string())
    } else if facts.budget_exhausted {
        (
            Decision::Pause,
            "metered spend passed the goal budget".to_string(),
        )
    } else if facts.round_cap_reached && facts.open_missions == 0 {
        (
            Decision::Pause,
            "the automatic reopening round is used and nothing is queued".to_string(),
        )
    } else if facts.open_missions > 0 {
        let missions = if facts.open_missions == 1 {
            "mission"
        } else {
            "missions"
        };
        (
            Decision::Continue,
            format!(
                "{} open {missions} ({} running)",
                facts.open_missions, facts.running_missions
            ),
        )
    } else if facts.checks_failed {
        (
            Decision::Pause,
            "done checks failed and no mission is open".to_string(),
        )
    } else if facts.failed_missions > 0 {
        let missions = if facts.failed_missions == 1 {
            "mission"
        } else {
            "missions"
        };
        (
            Decision::Pause,
            format!(
                "{} failed {missions} and nothing is open",
                facts.failed_missions
            ),
        )
    } else {
        (
            Decision::Pause,
            "no open work and the done checks have not passed".to_string(),
        )
    };
    Verdict {
        decision,
        reason,
        at: now,
        open_missions: facts.open_missions,
        running_missions: facts.running_missions,
        green_prs: facts.green_prs,
        conflict: conflict(facts),
        advisory: None,
    }
}

/// Facts from the goal's recorded missions and counters. Pure over the merge outcome lookup.
pub fn facts_of(
    g: &Goal,
    ms: &[Mission],
    spend: f64,
    rounds: u32,
    round_cap: u32,
    check_fails: u32,
    merged: impl Fn(&str) -> Option<String>,
) -> Facts {
    let open = |status: &str| matches!(status, "queued" | "running" | "review" | "blocked");
    let open_missions = ms.iter().filter(|m| open(&m.status)).count();
    let running_missions = ms.iter().filter(|m| m.status == "running").count();
    let settled_missions = ms.iter().filter(|m| m.status == "done").count();
    let failed_missions = ms.iter().filter(|m| m.status == "failed").count();
    let green_prs = ms
        .iter()
        .filter(|m| {
            m.status == "done"
                && m.pr_url.is_some()
                && m.review_verdict.as_deref() == Some("approve")
                && merged(&m.id).is_none()
        })
        .count();
    Facts {
        open_missions,
        running_missions,
        settled_missions,
        failed_missions,
        green_prs,
        checks_pass: g.status == "done",
        checks_failed: check_fails > 0,
        budget_exhausted: g.budget_usd > 0.0 && spend > g.budget_usd,
        round_cap_reached: rounds >= round_cap.max(1),
    }
}

/// What the advisory judge is asked about a conflicting goal. Pure.
pub fn judge_question(g: &Goal, facts: &Facts, conflict: &str) -> String {
    format!(
        "Goal {} is {} with outcome: {}.\n\
Facts: open missions {}, running missions {}, done missions {}, failed missions {}, approved green pull requests unmerged {}, done check failures {}, metered budget ${:.2}.\n\
The facts conflict: {}.\n\
Say whether the goal should continue, pause or be considered done, and why, in at most three sentences. Your answer is advisory and Studio records it on the goal; it changes nothing by itself.",
        g.id,
        g.status,
        g.outcome,
        facts.open_missions,
        facts.running_missions,
        facts.settled_missions,
        facts.failed_missions,
        facts.green_prs,
        facts.checks_failed as u32,
        g.budget_usd,
        conflict
    )
}

fn read_kv(key: &str) -> Option<String> {
    store::open()
        .ok()
        .and_then(|c| store::kv_get(&c, key).ok().flatten())
}

fn write_kv(key: &str, value: &str) -> Result<(), String> {
    let c = store::open().map_err(|e| format!("{e:#}"))?;
    store::kv_set(&c, key, value).map_err(|e| format!("{e:#}"))
}

/// Persist one verdict in kv `goal.verdict.<id>`.
pub fn record(goal_id: &str, v: &Verdict) -> Result<(), String> {
    let json = serde_json::to_string(v).map_err(|e| e.to_string())?;
    write_kv(&key(goal_id), &json)
}

/// The stored verdict with the latest advisory attached while the facts still conflict.
pub fn show(goal_id: &str) -> Option<Verdict> {
    let raw = read_kv(&key(goal_id))?;
    let mut v: Verdict = serde_json::from_str(&raw).ok()?;
    if v.advisory.is_none() && v.conflict.is_some() {
        if let Some(raw) = read_kv(&advisory_key(goal_id)) {
            if let Ok(a) = serde_json::from_str::<Advisory>(&raw) {
                if a.at >= v.at - JUDGE_INTERVAL_SECS {
                    v.advisory = Some(a);
                }
            }
        }
    }
    Some(v)
}

fn check_failures(goal_id: &str) -> u32 {
    read_kv(&fails_key(goal_id))
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// A headless agent that may be asked for an advisory opinion, when one is installed and free.
/// Hermes is never chosen.
fn judge_agent() -> Option<String> {
    let configured = read_kv("goal.judge.agent").unwrap_or_default();
    let configured = configured.trim().to_lowercase();
    let candidates: Vec<&str> = if JUDGE_AGENTS.contains(&configured.as_str()) {
        vec![JUDGE_AGENTS
            .into_iter()
            .find(|a| *a == configured)
            .unwrap_or(JUDGE_AGENTS[0])]
    } else {
        JUDGE_AGENTS.to_vec()
    };
    candidates
        .into_iter()
        .find(|a| {
            crate::bus::headless_available(a)
                && crate::agent_limits::blocked_reason_for(a).is_none()
                && !crate::ask::answering(a)
        })
        .map(String::from)
}

fn judge_due(goal_id: &str, now: i64) -> bool {
    let last: i64 = read_kv(&judge_key(goal_id))
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    now - last >= JUDGE_INTERVAL_SECS
}

fn spawn_judge(goal_id: String, agent: String, question: String, now: i64) {
    let _ = write_kv(&judge_key(&goal_id), &now.to_string());
    std::thread::spawn(move || {
        match crate::ask::ask(
            "agentos-studio",
            &agent,
            &question,
            "",
            None,
            Some(JUDGE_TIMEOUT_S),
        ) {
            Ok(answer) => {
                let a = Advisory {
                    at: store::now(),
                    by: answer.to,
                    question,
                    answer: answer.answer,
                };
                if let Ok(json) = serde_json::to_string(&a) {
                    let _ = write_kv(&advisory_key(&goal_id), &json);
                }
            }
            Err(e) => eprintln!("goal_supervisor: judge for {goal_id} failed: {e:#}"),
        }
    });
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    /// One line per goal whose verdict was written, as `G-001: continue`.
    pub recorded: Vec<String>,
    /// Goals whose facts conflict and were flagged for the advisory judge.
    pub conflicts: Vec<String>,
    /// Goals whose advisory judge was started this pass.
    pub judged: Vec<String>,
}

fn paused_verdict(g: &Goal, now: i64) -> Verdict {
    let reason = if g.note.trim().is_empty() {
        "the goal is paused".to_string()
    } else {
        g.note.trim().to_string()
    };
    Verdict {
        decision: Decision::Pause,
        reason,
        at: now,
        open_missions: 0,
        running_missions: 0,
        green_prs: 0,
        conflict: None,
        advisory: None,
    }
}

/// One supervisor pass over active and newly finished goals.
pub fn pass(v: &Vault, now: i64) -> Report {
    let mut out = Report::default();
    let askable = if cfg!(test) { None } else { judge_agent() };
    let round_cap = crate::reopen::budget().goals as u32;
    for g in goals_list() {
        if !matches!(
            g.status.as_str(),
            "running" | "verifying" | "done" | "paused"
        ) {
            continue;
        }
        let verdict = if g.status == "paused" {
            paused_verdict(&g, now)
        } else {
            let ms = crate::goals::missions_of(&g.id).unwrap_or_default();
            let spend = crate::goals::spent(&ms);
            let facts = facts_of(
                &g,
                &ms,
                spend,
                crate::reopen::auto_rounds(&g.id),
                round_cap,
                check_failures(&g.id),
                crate::goal_loop::merge_outcome,
            );
            let verdict = decide(&facts, now);
            if let Some(conflict) = verdict.conflict.clone() {
                out.conflicts.push(format!("{}: {conflict}", g.id));
                if let Some(agent) = askable.clone() {
                    if judge_due(&g.id, now) {
                        let question = judge_question(&g, &facts, &conflict);
                        spawn_judge(g.id.clone(), agent, question, now);
                        out.judged.push(g.id.clone());
                    }
                }
            }
            verdict
        };
        if let Err(e) = record(&g.id, &verdict) {
            eprintln!("goal_supervisor: recording {} failed: {e}", g.id);
            continue;
        }
        let _ = v;
        out.recorded
            .push(format!("{}: {}", g.id, verdict.decision.as_str()));
    }
    out
}

fn goals_list() -> Vec<Goal> {
    crate::goals::list(200).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::goals::{self, Check, NewGoal};
    use crate::missions;

    fn facts() -> Facts {
        Facts {
            open_missions: 0,
            running_missions: 0,
            settled_missions: 3,
            failed_missions: 0,
            green_prs: 0,
            checks_pass: false,
            checks_failed: false,
            budget_exhausted: false,
            round_cap_reached: false,
        }
    }

    #[test]
    fn passing_checks_are_done() {
        let f = Facts {
            checks_pass: true,
            ..facts()
        };
        let v = decide(&f, 100);
        assert_eq!(v.decision, Decision::Done);
        assert_eq!(v.reason, "every done check passed");
        assert_eq!(v.conflict, None);
        assert_eq!(v.at, 100);
    }

    #[test]
    fn open_work_continues() {
        let one = decide(
            &Facts {
                open_missions: 1,
                running_missions: 1,
                ..facts()
            },
            1,
        );
        assert_eq!(one.decision, Decision::Continue);
        assert_eq!(one.reason, "1 open mission (1 running)");
        let two = decide(
            &Facts {
                open_missions: 3,
                running_missions: 1,
                ..facts()
            },
            1,
        );
        assert_eq!(two.decision, Decision::Continue);
        assert_eq!(two.reason, "3 open missions (1 running)");
    }

    #[test]
    fn no_open_work_with_failed_checks_pauses() {
        let v = decide(
            &Facts {
                checks_failed: true,
                ..facts()
            },
            1,
        );
        assert_eq!(v.decision, Decision::Pause);
        assert_eq!(v.reason, "done checks failed and no mission is open");
    }

    #[test]
    fn budget_exhausted_pauses_before_open_work() {
        let v = decide(
            &Facts {
                budget_exhausted: true,
                open_missions: 2,
                running_missions: 1,
                ..facts()
            },
            1,
        );
        assert_eq!(v.decision, Decision::Pause);
        assert_eq!(v.reason, "metered spend passed the goal budget");
    }

    #[test]
    fn round_cap_pauses_only_when_nothing_is_queued() {
        let idle = decide(
            &Facts {
                round_cap_reached: true,
                failed_missions: 2,
                ..facts()
            },
            1,
        );
        assert_eq!(idle.decision, Decision::Pause);
        assert!(idle.reason.contains("reopening round"));
        let busy = decide(
            &Facts {
                round_cap_reached: true,
                open_missions: 1,
                running_missions: 1,
                ..facts()
            },
            1,
        );
        assert_eq!(busy.decision, Decision::Continue);
    }

    #[test]
    fn failed_missions_or_empty_work_pause() {
        let failed = decide(
            &Facts {
                failed_missions: 2,
                ..facts()
            },
            1,
        );
        assert_eq!(failed.decision, Decision::Pause);
        assert_eq!(failed.reason, "2 failed missions and nothing is open");
        let empty = decide(
            &Facts {
                settled_missions: 0,
                ..facts()
            },
            1,
        );
        assert_eq!(empty.decision, Decision::Pause);
        assert_eq!(
            empty.reason,
            "no open work and the done checks have not passed"
        );
    }

    #[test]
    fn conflicting_facts_are_flagged_for_the_judge() {
        let green = decide(
            &Facts {
                green_prs: 1,
                ..facts()
            },
            1,
        );
        let c = green
            .conflict
            .expect("green pr with nothing running conflicts");
        assert!(c.contains("1 approved pull request"));
        assert_eq!(green.decision, Decision::Pause);

        let busy = decide(
            &Facts {
                green_prs: 1,
                open_missions: 1,
                running_missions: 1,
                ..facts()
            },
            1,
        );
        assert_eq!(busy.conflict, None);
        assert_eq!(busy.decision, Decision::Continue);

        let done = decide(
            &Facts {
                checks_pass: true,
                open_missions: 1,
                ..facts()
            },
            1,
        );
        assert!(done
            .conflict
            .expect("done with open work")
            .contains("still open"));
        assert_eq!(done.decision, Decision::Done);
    }

    #[test]
    fn facts_of_counts_states_budget_and_green_pull_requests() {
        let g = Goal {
            id: "G-001".into(),
            outcome: "Ship".into(),
            repos: vec!["r".into()],
            checks: vec![Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            budget_usd: 2.0,
            deadline: None,
            autonomy: "ask".into(),
            status: "running".into(),
            note: String::new(),
            report: None,
            created_at: 0,
            updated_at: 0,
        };
        let m = |id: &str, status: &str| Mission {
            id: id.into(),
            repo: "r".into(),
            goal: "g".into(),
            acceptance: "a".into(),
            role: "implementer".into(),
            agent: "claude-code".into(),
            status: status.into(),
            provider: String::new(),
            model: String::new(),
            budget_usd: 0.0,
            spent_usd: 0.0,
            task_id: None,
            reviewer: None,
            review_verdict: None,
            pr_url: None,
            review_note: None,
            created_at: 0,
            updated_at: 0,
            verify: None,
        };
        let mut done_pr = m("M-001", "done");
        done_pr.pr_url = Some("https://github.com/o/r/pull/1".into());
        done_pr.review_verdict = Some("approve".into());
        let mut merged_pr = m("M-002", "done");
        merged_pr.pr_url = Some("https://github.com/o/r/pull/2".into());
        merged_pr.review_verdict = Some("approve".into());
        let mut rejected_pr = m("M-003", "done");
        rejected_pr.pr_url = Some("https://github.com/o/r/pull/3".into());
        rejected_pr.review_verdict = Some("reject".into());
        let ms = vec![
            m("M-000", "queued"),
            m("M-004", "running"),
            m("M-005", "review"),
            m("M-006", "blocked"),
            m("M-007", "paused"),
            m("M-008", "failed"),
            done_pr,
            merged_pr,
            rejected_pr,
        ];
        let merged = |id: &str| (id == "M-002").then(|| "merged:1".to_string());
        let f = facts_of(&g, &ms, 2.5, 1, 1, 2, merged);
        assert_eq!(f.open_missions, 4, "paused is not open");
        assert_eq!(f.running_missions, 1);
        assert_eq!(f.settled_missions, 3);
        assert_eq!(f.failed_missions, 1);
        assert_eq!(
            f.green_prs, 1,
            "only the unmerged approved pull request is green"
        );
        assert!(!f.checks_pass);
        assert!(f.checks_failed);
        assert!(f.budget_exhausted);
        assert!(f.round_cap_reached);

        let no_budget = facts_of(&g, &ms, 2.0, 0, 1, 0, merged);
        assert!(
            !no_budget.budget_exhausted,
            "spending exactly the budget is not over it"
        );
        assert!(!no_budget.round_cap_reached);
    }

    #[test]
    fn judge_question_names_the_goal_and_conflict() {
        let g = Goal {
            id: "G-009".into(),
            outcome: "Fix the parser".into(),
            repos: vec!["r".into()],
            checks: Vec::new(),
            budget_usd: 0.0,
            deadline: None,
            autonomy: "ask".into(),
            status: "running".into(),
            note: String::new(),
            report: None,
            created_at: 0,
            updated_at: 0,
        };
        let f = Facts {
            green_prs: 1,
            ..facts()
        };
        let c = conflict(&f).unwrap();
        let q = judge_question(&g, &f, &c);
        assert!(q.contains("G-009"));
        assert!(q.contains("Fix the parser"));
        assert!(q.contains(&c));
        assert!(q.contains("advisory"));
    }

    fn setup() -> (tempfile::TempDir, Vault, Goal) {
        let d = tempfile::tempdir().unwrap();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path());
        let g = goals::create(&NewGoal {
            outcome: "Finish".into(),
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
        let g = goals::set_status(&g.id, &["planning"], "running", "planned").unwrap();
        let m = missions::create(
            "agentos-sandbox-1",
            &g.id,
            "accept",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        goals::attach(&g.id, &m.id).unwrap();
        (d, v, g)
    }

    #[test]
    fn pass_records_a_continue_verdict_and_a_done_verdict_after_completion() {
        let _g = crate::store::test_env_lock();
        let (d, v, g) = setup();
        let report = pass(&v, 1_000);
        assert_eq!(report.recorded, vec![format!("{}: continue", g.id)]);
        let shown = show(&g.id).expect("verdict stored");
        assert_eq!(shown.decision, Decision::Continue);
        assert_eq!(shown.open_missions, 1);
        assert_eq!(shown.running_missions, 0);
        assert_eq!(shown.at, 1_000);
        let raw = read_kv(&key(&g.id)).expect("kv goal.verdict.<id>");
        assert!(raw.contains("\"decision\":\"continue\""));

        // The done checks passed and completion marked the goal done in the same tick.
        goals::set_status(&g.id, &["running"], "done", "Every done check passed.").unwrap();
        let report = pass(&v, 1_060);
        assert_eq!(report.recorded, vec![format!("{}: done", g.id)]);
        assert_eq!(show(&g.id).unwrap().decision, Decision::Done);
        let _ = d;
        crate::store::set_test_db(None);
    }

    #[test]
    fn paused_goals_get_a_pause_verdict_with_the_recorded_reason() {
        let _g = crate::store::test_env_lock();
        let (_d, v, g) = setup();
        goals::set_status(
            &g.id,
            &["running"],
            "paused",
            "Pull requests wait to merge: M-001",
        )
        .unwrap();
        pass(&v, 2_000);
        let shown = show(&g.id).expect("verdict stored");
        assert_eq!(shown.decision, Decision::Pause);
        assert_eq!(shown.reason, "Pull requests wait to merge: M-001");
        crate::store::set_test_db(None);
    }

    #[test]
    fn stored_verdict_shows_the_latest_advisory_only_while_facts_conflict() {
        let _g = crate::store::test_env_lock();
        let (_d, _v, g) = setup();
        let conflicting = Verdict {
            conflict: Some(
                "1 approved pull request(s) are green but no mission is running or queued".into(),
            ),
            ..decide(
                &Facts {
                    green_prs: 1,
                    ..facts()
                },
                10,
            )
        };
        record(&g.id, &conflicting).unwrap();
        assert!(show(&g.id).unwrap().advisory.is_none());
        let adv = Advisory {
            at: 20,
            by: "claude-code".into(),
            question: "what now?".into(),
            answer: "pause: nothing is moving".into(),
        };
        write_kv(&advisory_key(&g.id), &serde_json::to_string(&adv).unwrap()).unwrap();
        let with = show(&g.id).unwrap();
        assert_eq!(
            with.advisory.as_ref().unwrap().answer,
            "pause: nothing is moving"
        );
        assert_eq!(with.advisory.as_ref().unwrap().by, "claude-code");

        let clean = decide(&facts(), 30);
        record(&g.id, &clean).unwrap();
        assert!(
            show(&g.id).unwrap().advisory.is_none(),
            "no conflict, no advisory shown"
        );
        crate::store::set_test_db(None);
    }
}
