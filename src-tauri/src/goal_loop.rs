//! The goal loop: what each scheduler pass does for work the owner is not clicking through.
//!
//! - Approved work is merged when the autonomy level allows it: Full always, Ask on risk on the
//!   merge allow list, Watch never (the owner clicks). Every other gate condition still applies
//!   (`review_agent::merge` recomputes them): another agent approved, CI green with checks
//!   present, budget intact, `hermes verify` clean.
//! - The escalation list is raised here: a merge outside the allow list, a second reject, a goal
//!   mission blocked after its retry (a destructive approval when the reason says so), a goal
//!   over its metered budget.
//! - Answers are applied once (kv `escalation.applied.<id>`), including the safe answer taken at a
//!   deadline.
//!
//! Standalone missions only get the merge step, and only while Automations are on.

use anyhow::Result;
use serde::Serialize;

use crate::escalation::{self, Escalation};
use crate::goals::{self, Goal};
use crate::missions::{self, Mission};
use crate::store;
use crate::vault::Vault;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Pass {
    /// What Shadow Kone planned or answered in this pass.
    pub shadow: Vec<String>,
    pub merged: Vec<String>,
    pub escalated: Vec<String>,
    pub applied: Vec<String>,
    pub errors: Vec<String>,
}

fn kv_get(key: &str) -> Option<String> {
    store::open()
        .ok()
        .and_then(|c| store::kv_get(&c, key).ok().flatten())
}

fn kv_set(key: &str, value: &str) {
    if let Ok(c) = store::open() {
        let _ = store::kv_set(&c, key, value);
    }
}

fn kv_del(key: &str) {
    if let Ok(c) = store::open() {
        let _ = store::kv_delete(&c, key);
    }
}

/// What happened to a mission's pull request after approval: `merged:<epoch>`, `skipped`
/// (the owner or a deadline said no) or `closed`.
pub fn merge_key(id: &str) -> String {
    format!("mission.merged.{id}")
}

pub fn merge_outcome(id: &str) -> Option<String> {
    kv_get(&merge_key(id))
}

/// Minutes to wait before each retry of a failed automatic merge. A conflicting pull request is
/// tried again after 5 minutes, then 30, 2 hours, 12 hours, and once a day after that.
pub const MERGE_RETRY_DELAYS_MIN: [i64; 5] = [5, 30, 120, 720, 1440];

/// At most this many conflict fix missions are created for one mission.
pub const CONFLICT_FIX_MAX: u32 = 2;

/// Minimum time between two conflict fix missions for the same mission.
pub const CONFLICT_FIX_INTERVAL_SECS: i64 = 60 * 60;

/// While a failed merge waits out its backoff, check the pull request at most this often so a
/// conflict can still be repaired and an externally merged pull request still settles.
pub const MERGE_PROBE_SECS: i64 = 15 * 60;

/// When the conflict and status probe last ran for a mission.
pub fn merge_probe_key(id: &str) -> String {
    format!("mission.mergeprobe.{id}")
}

/// The `<fix id>:<updated_at>` of the conflict fix mission whose merge retry already ran.
pub fn conflict_retry_key(id: &str) -> String {
    format!("mission.conflict.retry.{id}")
}

fn probe_due(id: &str, now: i64) -> bool {
    kv_get(&merge_probe_key(id))
        .and_then(|s| s.parse::<i64>().ok())
        .map_or(true, |t| now - t >= MERGE_PROBE_SECS)
}

fn note_probe(id: &str, now: i64) {
    kv_set(&merge_probe_key(id), &now.to_string());
}

/// What the merge loop does with an approved pull request on this pass. Pure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeGate {
    /// Backoff or a conflict fix holds the work.
    Wait,
    /// Backoff still holds, but a throttled status and conflict check is due.
    Probe,
    /// Run the ordinary merge attempt.
    Attempt,
}

/// Inputs for the merge gate. Pure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeSignals {
    pub attempts: u32,
    pub retry_due: bool,
    pub fix_working: bool,
    pub fix_settled_after_fail: bool,
    pub retried_after_fix: bool,
    pub conflict_handled_after_fail: bool,
    pub probe_due: bool,
}

/// A long merge backoff must not stop conflict repair or settle detection: while the backoff
/// waits, the pull request is probed on a throttle. A conflict handled after the failure replaces
/// the old retry clock, a working fix holds the retry, and a finished fix buys one immediate retry.
pub fn merge_gate(s: MergeSignals) -> MergeGate {
    if s.attempts == 0 {
        return MergeGate::Attempt;
    }
    if s.fix_working {
        return MergeGate::Wait;
    }
    if s.retry_due && !s.conflict_handled_after_fail {
        return MergeGate::Attempt;
    }
    if s.fix_settled_after_fail && !s.retried_after_fix {
        return MergeGate::Attempt;
    }
    if s.probe_due {
        return MergeGate::Probe;
    }
    MergeGate::Wait
}

/// kv key for failed merges of a mission: `<attempts>:<epoch of the last attempt>:<reason>`.
/// Separate from `merge_outcome`, which only records decided outcomes (merged, skipped, closed):
/// a failed merge leaves the work unmerged, so the mission does not count as settled.
pub fn merge_fail_key(id: &str) -> String {
    format!("mission.mergefail.{id}")
}

/// Parse a `mission.mergefail.<id>` value. Pure.
pub fn parse_merge_fail(raw: &str) -> (u32, Option<i64>, String) {
    let mut parts = raw.splitn(3, ':');
    let attempts = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let at = parts.next().and_then(|s| s.parse().ok());
    let reason = parts.next().unwrap_or("").to_string();
    (attempts, at, reason)
}

/// Should a failed merge be attempted again now? No failures means yes. After each failure the
/// wait grows; the last delay repeats. Pure.
pub fn merge_retry_due(attempts: u32, waited_secs: i64) -> bool {
    if attempts == 0 {
        return true;
    }
    let idx = (attempts as usize - 1).min(MERGE_RETRY_DELAYS_MIN.len() - 1);
    waited_secs >= MERGE_RETRY_DELAYS_MIN[idx] * 60
}

fn merge_fail_state(id: &str) -> (u32, Option<i64>, String) {
    parse_merge_fail(&kv_get(&merge_fail_key(id)).unwrap_or_default())
}

fn record_merge_failure(m: &Mission, e: &anyhow::Error) {
    let (n, _, _) = merge_fail_state(&m.id);
    let n = n + 1;
    let reason: String = format!("{e:#}")
        .replace(['\n', '\r'], " ")
        .chars()
        .take(200)
        .collect();
    kv_set(
        &merge_fail_key(&m.id),
        &format!("{n}:{}:{reason}", store::now()),
    );
    let delay = MERGE_RETRY_DELAYS_MIN[(n as usize - 1).min(MERGE_RETRY_DELAYS_MIN.len() - 1)];
    let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
        mission_id: Some(&m.id),
        kind: "note",
        from_agent: "agentos-studio",
        summary: &format!("merge attempt {n} failed: {reason}; next try in {delay} min"),
        ..Default::default()
    });
}

fn hold_key(id: &str) -> String {
    format!("mission.hold.{id}")
}

/// A goal mission held until the owner answers an escalation about it.
pub fn held(id: &str) -> bool {
    kv_get(&hold_key(id)).is_some()
}

fn rejects_key(id: &str) -> String {
    format!("mission.rejects.{id}")
}

/// Rejections of this mission so far (kv `mission.rejects.<id>`, counted by `missions::review`).
pub fn rejects(id: &str) -> u32 {
    kv_get(&rejects_key(id))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

pub fn count_reject(id: &str) {
    kv_set(&rejects_key(id), &(rejects(id) + 1).to_string());
}

/// Forget everything the previous round recorded for a mission, so a reopened mission is judged
/// on its new work: merge outcome and failures, holds, rejects, the CI heal state, and the count
/// of rounds that finished without a pull request.
pub fn clear_round(id: &str) {
    for key in [
        merge_key(id),
        merge_fail_key(id),
        merge_probe_key(id),
        conflict_retry_key(id),
        hold_key(id),
        rejects_key(id),
        heal_key(id),
        crate::automation::no_pr_key(id),
    ] {
        kv_del(&key);
    }
}

/// Is a blocked mission's reason a destructive approval rather than ordinary stuck work? Pure.
pub fn is_destructive(reason: &str) -> bool {
    let r = reason.to_lowercase();
    r.contains("approval") || r.contains("destructive") || r.contains("dangerous")
}

/// One pass. Never fails as a whole; each step's error is recorded and the rest still run.
/// While the fleet is paused escalations still expire to their safe answer and over-budget goals
/// still pause, but answers wait to be applied and nothing merges until it resumes.
pub fn pass(v: &Vault, automation_on: bool) -> Pass {
    let mut p = Pass::default();
    let now = store::now();
    // Shadow answers before the deadline does, so its answers are applied in this same pass.
    match crate::shadow::step(now) {
        Ok(lines) => {
            for (mission, line) in lines {
                let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
                    mission_id: mission.as_deref(),
                    kind: "note",
                    from_agent: "shadow",
                    summary: &line,
                    ..Default::default()
                });
                p.shadow.push(line);
            }
        }
        Err(e) => p.errors.push(format!("shadow: {e:#}")),
    }
    if let Err(e) = escalation::expire_due(now) {
        p.errors.push(format!("expiring escalations: {e:#}"));
    }
    let paused = crate::pause::paused();
    match escalation::list(500).map(|l| if paused { Vec::new() } else { l }) {
        Ok(all) => {
            for e in all.iter().filter(|e| e.status != "open") {
                if kv_get(&escalation::applied_key(&e.id)).is_some() {
                    continue;
                }
                match apply(v, e) {
                    Ok(()) => {
                        kv_set(&escalation::applied_key(&e.id), &now.to_string());
                        p.applied.push(e.id.clone());
                    }
                    Err(err) => p.errors.push(format!("{}: {err:#}", e.id)),
                }
            }
        }
        Err(e) => p.errors.push(format!("listing escalations: {e:#}")),
    }

    let goals_running: Vec<Goal> = goals::list(200)
        .unwrap_or_default()
        .into_iter()
        .filter(|g| g.status == "running")
        .collect();
    for g in &goals_running {
        if let Err(e) = budget_step(g, &mut p) {
            p.errors.push(format!("{}: {e:#}", g.id));
        }
    }
    // The global metered budget asks once per period, like a goal's.
    match crate::budget::step(&crate::budget::status()) {
        Ok(Some(id)) if !p.escalated.contains(&id) => p.escalated.push(id),
        Ok(_) => {}
        Err(e) => p.errors.push(format!("global budget: {e:#}")),
    }

    if paused {
        return p;
    }
    for g in goals::list(200)
        .unwrap_or_default()
        .iter()
        .filter(|g| g.status == "planning")
    {
        if let Err(e) = replan_step(v, g, now, &mut p) {
            p.errors.push(format!("{}: {e:#}", g.id));
        }
    }
    let all = missions::list(300).unwrap_or_default();
    for m in &all {
        let goal = goals::goal_of(&m.id).and_then(|gid| goals::get(&gid).ok().flatten());
        let r = match (m.status.as_str(), goal.as_ref()) {
            ("done", Some(g)) => merge_step(v, m, Some(g), &mut p),
            ("done", None) if automation_on => merge_step(v, m, None, &mut p),
            ("queued", Some(g)) => reject_step(m, g, &mut p),
            ("blocked", Some(g)) => blocked_step(m, g, &mut p),
            _ => Ok(()),
        };
        if let Err(e) = r {
            p.errors.push(format!("{}: {e:#}", m.id));
        }
    }
    p
}

/// Minutes to wait before each automatic replan of a goal whose planner failed. After the last
/// one the owner is asked once.
pub const REPLAN_DELAYS_MIN: [i64; 3] = [5, 15, 45];

/// A planning run that has said "planning" this long without finishing died with the app.
pub const PLANNING_STALE_SECS: i64 = 30 * 60;

pub fn replan_key(goal_id: &str) -> String {
    format!("goal.replan.{goal_id}")
}

/// Did the planner give up on this goal? A failure note, or a planning run that never finished
/// (the app closed while the planner ran). Pure.
pub fn planner_stalled(note: &str, quiet_secs: i64) -> bool {
    note.starts_with("The planner failed")
        || (note.starts_with("Hermes is planning") && quiet_secs >= PLANNING_STALE_SECS)
}

/// What to do with a stalled plan after `attempts` automatic replans, `waited_secs` after the last
/// failure: `replan`, `wait` or `escalate`. Pure.
pub fn replan_decision(attempts: u32, waited_secs: i64) -> &'static str {
    match REPLAN_DELAYS_MIN.get(attempts as usize) {
        Some(min) if waited_secs >= min * 60 => "replan",
        Some(_) => "wait",
        None => "escalate",
    }
}

/// Parse kv `goal.replan.<id>`: `<attempts>:<epoch of the last attempt>`.
fn replan_state(goal_id: &str) -> (u32, Option<i64>) {
    let raw = kv_get(&replan_key(goal_id)).unwrap_or_default();
    let mut parts = raw.splitn(2, ':');
    let attempts = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let at = parts.next().and_then(|s| s.parse().ok());
    (attempts, at)
}

/// A goal left in planning by a failed or interrupted planner is planned again with backoff, so
/// a passing LLM error never strands a goal. After the last attempt the owner is asked once.
fn replan_step(v: &Vault, g: &Goal, now: i64, p: &mut Pass) -> Result<()> {
    if !planner_stalled(&g.note, now - g.updated_at) {
        return Ok(());
    }
    if !goals::missions_of(&g.id)?.is_empty() {
        return Ok(());
    }
    let (attempts, last) = replan_state(&g.id);
    let since = last.unwrap_or(g.updated_at).max(g.updated_at);
    match replan_decision(attempts, now - since) {
        "replan" => {
            kv_set(&replan_key(&g.id), &format!("{}:{now}", attempts + 1));
            let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
                kind: "note",
                from_agent: "agentos-studio",
                summary: &format!(
                    "{}: the planner stopped ({}); planning again, attempt {} of {}",
                    g.id,
                    g.note.chars().take(160).collect::<String>(),
                    attempts + 1,
                    REPLAN_DELAYS_MIN.len()
                ),
                ..Default::default()
            });
            if !cfg!(test) {
                crate::planner::plan_in_background(v.root.clone(), g.id.clone());
            }
            Ok(())
        }
        "escalate" => {
            if escalation::find_open(Some(&g.id), None, "plan_failed").is_some() {
                return Ok(());
            }
            let e = escalation::raise_and_send(
                Some(&g.id),
                None,
                "plan_failed",
                &format!(
                    "{} could not be planned after {} automatic attempts. Last error: {}. Plan it again, or stop it?",
                    g.id,
                    REPLAN_DELAYS_MIN.len(),
                    g.note.chars().take(300).collect::<String>()
                ),
                &["retry", "stop"],
                "stop",
            )?;
            if !p.escalated.contains(&e.id) {
                p.escalated.push(e.id);
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn budget_step(g: &Goal, p: &mut Pass) -> Result<()> {
    if g.budget_usd <= 0.0 {
        return Ok(());
    }
    let spent = goals::spent(&goals::missions_of(&g.id)?);
    if spent <= g.budget_usd {
        return Ok(());
    }
    goals::set_status(
        &g.id,
        &["running"],
        "paused",
        &format!(
            "Paused: metered spend ${spent:.2} passed the ${:.2} budget. Work already running finishes.",
            g.budget_usd
        ),
    )?;
    let e = escalation::raise_and_send(
        Some(&g.id),
        None,
        "budget",
        &format!(
            "{} spent ${spent:.2} of its ${:.2} metered budget. Raise the budget by the same amount and continue, or stop the goal?",
            g.id, g.budget_usd
        ),
        &["raise", "stop"],
        "stop",
    )?;
    p.escalated.push(e.id);
    Ok(())
}

fn merge_step(v: &Vault, m: &Mission, goal: Option<&Goal>, p: &mut Pass) -> Result<()> {
    if m.review_verdict.as_deref() != Some("approve") || m.pr_url.is_none() {
        return Ok(());
    }
    if merge_outcome(&m.id).is_some() {
        return Ok(());
    }
    // A merge that keeps failing is retried with growing gaps: a conflicting or blocked pull
    // request must not cost a gh call and an audit row on every scheduler pass. While the backoff
    // holds, a throttled probe still detects a merged pull request and starts conflict repair.
    let now = store::now();
    let (attempts, last_fail, _) = merge_fail_state(&m.id);
    let fail_at = last_fail.unwrap_or(0);
    let (count, last_fix_at, fix_id) = conflict_fix_state(&m.id);
    let fix = fix_id
        .as_deref()
        .and_then(|id| missions::get(id).ok().flatten());
    let fix_working = fix.as_ref().is_some_and(|f| {
        matches!(
            f.status.as_str(),
            "queued" | "running" | "review" | "blocked"
        )
    });
    let conflict_handled_after_fail = count > 0 && last_fix_at.is_some_and(|t| t > fail_at);
    let fix_settled_after_fail = conflict_handled_after_fail
        && fix.as_ref().is_some_and(|f| {
            matches!(f.status.as_str(), "done" | "failed") && f.updated_at > fail_at
        });
    let marker = fix.as_ref().map(|f| format!("{}:{}", f.id, f.updated_at));
    let retried_after_fix = marker
        .as_deref()
        .is_some_and(|mk| kv_get(&conflict_retry_key(&m.id)).as_deref() == Some(mk));
    let gate = merge_gate(MergeSignals {
        attempts,
        retry_due: merge_retry_due(attempts, now - fail_at),
        fix_working,
        fix_settled_after_fail,
        retried_after_fix,
        conflict_handled_after_fail,
        probe_due: probe_due(&m.id, now),
    });
    match gate {
        MergeGate::Wait => return Ok(()),
        MergeGate::Probe => {
            note_probe(&m.id, now);
            return merge_pr(v, m, p, false);
        }
        MergeGate::Attempt => {
            if fix_settled_after_fail {
                if let Some(mk) = &marker {
                    kv_set(&conflict_retry_key(&m.id), mk);
                }
            }
        }
    }
    let level = goal.map(|g| g.autonomy.as_str()).unwrap_or("ask");
    let allowlisted = crate::review_agent::project_dir(&m.repo)
        .map(|d| crate::routing::merge_allowed(&d))
        .unwrap_or(false);
    let gid = goal.map(|g| g.id.as_str());
    match goals::merge_decision(level, allowlisted) {
        goals::MergeDecision::Wait => Ok(()),
        goals::MergeDecision::Merge => merge_pr(v, m, p, true),
        goals::MergeDecision::Ask => {
            if let Some(e) = escalation::latest_decided(gid, Some(&m.id), "merge") {
                return match e.answer.as_deref() {
                    Some("merge") => merge_pr(v, m, p, true),
                    _ => {
                        kv_set(&merge_key(&m.id), "skipped");
                        Ok(())
                    }
                };
            }
            // Standalone missions keep the board's Merge button; only goals ask.
            if goal.is_none() {
                return Ok(());
            }
            let e = escalation::raise_and_send(
                gid,
                Some(&m.id),
                "merge",
                &format!(
                    "{} was approved by {}, but {} is not on the merge allow list. Merge {}?",
                    m.id,
                    m.reviewer.as_deref().unwrap_or("the reviewer"),
                    m.repo,
                    m.pr_url.as_deref().unwrap_or("the pull request")
                ),
                &["merge", "skip"],
                "skip",
            )?;
            if !p.escalated.contains(&e.id) {
                p.escalated.push(e.id);
            }
            Ok(())
        }
    }
}

/// Merge once CI is green. Pending CI waits for a later pass; a pull request merged or closed by
/// someone else is recorded and left alone. `allow_merge = false` only settles the status and
/// repairs a conflict, used by the throttled probe while a failed merge backs off.
fn merge_pr(v: &Vault, m: &Mission, p: &mut Pass, allow_merge: bool) -> Result<()> {
    let number = missions::pr_number(m).ok_or_else(|| anyhow::anyhow!("no pull request"))?;
    let repo = crate::github::name_with_owner(&m.repo)?;
    match crate::github::pr_status(&repo, number)?.as_str() {
        "MERGED" => {
            kv_del(&merge_fail_key(&m.id));
            kv_set(&merge_key(&m.id), &format!("merged:{}", store::now()));
            let _ = crate::programs::record_thread_result(&m.id, "merged");
            return Ok(());
        }
        "CLOSED" => {
            kv_del(&merge_fail_key(&m.id));
            kv_set(&merge_key(&m.id), "closed");
            return Ok(());
        }
        _ => {}
    }
    // A conflicting pull request past its first merge backoff gets a fix mission on its own
    // branch, at most one an hour and two per mission. After the cap the merge attempt runs and
    // fails so the existing stuck escalation stands.
    let (attempts, _, _) = merge_fail_state(&m.id);
    if attempts >= 1 {
        if let Ok(Some(files)) = crate::github::pr_conflict_files(&repo, number) {
            let branch = crate::github::pr_head_branch(&repo, number)?;
            if !conflict_step(m, &repo, number, &branch, &files)? {
                return Ok(());
            }
        }
    }
    if !allow_merge {
        return Ok(());
    }
    let runs = crate::github::pr_check_runs(&repo, number)?;
    match crate::github::ci_state(&runs) {
        crate::github::Ci::Green => {}
        crate::github::Ci::Failed(failed) => return heal(m, &repo, number, &failed, p),
        _ => return Ok(()),
    }
    if heal_state(&m.id).is_some_and(|s| s.starts_with("rerun:")) {
        record_flaky(v, m, &repo, number);
    }
    if let Err(e) = crate::review_agent::merge(&m.id, true) {
        record_merge_failure(m, &e);
        return Err(e);
    }
    kv_del(&merge_fail_key(&m.id));
    kv_set(&merge_key(&m.id), &format!("merged:{}", store::now()));
    let _ = crate::reports::record_here(
        "mission.merged",
        &m.repo,
        &format!("{} merged {}", m.id, repo_pr(&repo, number)),
        &m.goal,
        m.pr_url.as_deref().unwrap_or_default(),
    );
    let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
        mission_id: Some(&m.id),
        kind: "note",
        from_agent: "agentos-studio",
        summary: &format!(
            "merged {} on its own: approved, CI green",
            repo_pr(&repo, number)
        ),
        ..Default::default()
    });
    let _ = crate::programs::record_thread_result(&m.id, "merged");
    p.merged.push(m.id.clone());
    Ok(())
}

fn heal_key(id: &str) -> String {
    format!("ci.heal.{id}")
}

/// Where self-healing stands for a mission's pull request: `rerun:<epoch>` (the failed jobs were
/// rerun once), `fix:<mission>` (a fix mission was created), `flaky` (the rerun passed).
pub fn heal_state(id: &str) -> Option<String> {
    kv_get(&heal_key(id))
}

/// What a failed CI run on an approved mission's pull request leads to. Pure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heal {
    /// First failure: rerun the failed jobs once; passing then means a flaky test.
    Rerun,
    /// Failed again after the rerun: a fix mission with the failing log.
    Fix,
    /// A fix mission is working on it.
    Wait,
    /// Still failing after the fix mission finished: the owner decides.
    Escalate,
}

pub fn heal_next(state: Option<&str>, fix_status: Option<&str>) -> Heal {
    match state {
        None | Some("flaky") => Heal::Rerun,
        Some(s) if s.starts_with("rerun:") => Heal::Fix,
        Some(s) if s.starts_with("fix:") => match fix_status {
            Some("done") | Some("failed") | None => Heal::Escalate,
            _ => Heal::Wait,
        },
        _ => Heal::Wait,
    }
}

/// The fix mission's instructions: the failing checks and log, and the branch to push to. Pure.
pub fn fix_goal(
    m: &Mission,
    pr: &str,
    branch: &str,
    failed: &[crate::github::CheckRun],
    log: &str,
) -> String {
    let checks: Vec<String> = failed
        .iter()
        .map(|c| format!("- {}: {} {}", c.name, c.state, c.link))
        .collect();
    format!(
        "Fix the failing CI on {pr} (mission {}).\n\nThe pull request was approved, then its checks failed twice (the failed jobs were rerun once). Push the fix to the pull request's own branch `{branch}`: fetch it, commit on it, and `git push origin HEAD:{branch}`. Do not open a new pull request and do not merge. Put {pr} in your complete_task summary.\n\nFailing checks:\n{}\n\nFailing log (last part):\n```\n{}\n```",
        m.id,
        checks.join("\n"),
        log.trim()
    )
}

/// kv key for conflict fix missions of a mission:
/// `<count>:<epoch of the last creation>:<fix mission id>`.
pub fn conflict_fix_key(id: &str) -> String {
    format!("conflict.fix.{id}")
}

/// Parse a `conflict.fix.<id>` value. Pure.
pub fn parse_conflict_fix(raw: &str) -> (u32, Option<i64>, Option<String>) {
    let mut parts = raw.splitn(3, ':');
    let count = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let at = parts.next().and_then(|s| s.parse().ok());
    let fix = parts.next().filter(|s| !s.is_empty()).map(String::from);
    (count, at, fix)
}

/// What a conflicting pull request needs next. Pure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictFix {
    /// A fix mission is working on the branch, or one was created less than an hour ago.
    Wait,
    /// Create a fix mission that resolves the conflict on the same branch.
    Create,
    /// The cap is spent: let the ordinary merge attempt fail so the stuck escalation stands.
    Merge,
}

pub fn conflict_fix_next(
    count: u32,
    last_at: Option<i64>,
    fix_status: Option<&str>,
    now: i64,
) -> ConflictFix {
    if matches!(
        fix_status,
        Some("queued") | Some("running") | Some("review") | Some("blocked")
    ) {
        return ConflictFix::Wait;
    }
    if count >= CONFLICT_FIX_MAX {
        return ConflictFix::Merge;
    }
    if count > 0 && last_at.is_some_and(|t| now - t < CONFLICT_FIX_INTERVAL_SECS) {
        return ConflictFix::Wait;
    }
    ConflictFix::Create
}

/// The conflict fix mission's instructions: the branch to push to and the pull request's files.
/// Pure.
pub fn conflict_goal(m: &Mission, pr: &str, branch: &str, files: &[String]) -> String {
    let list = if files.is_empty() {
        "- (the pull request file list could not be read)".to_string()
    } else {
        files
            .iter()
            .map(|f| format!("- {f}"))
            .collect::<Vec<String>>()
            .join("\n")
    };
    format!(
        "Resolve the merge conflict on {pr} (mission {}).\n\nThe pull request was approved, but its branch conflicts with the base branch and the merge did not go through. Update the pull request's own branch `{branch}`: fetch it, merge the base branch into it (or rebase onto it), resolve every conflict, keep the change the pull request is for, run the checks, then commit and `git push origin HEAD:{branch}`. Do not open a new pull request and do not merge. Put {pr} in your complete_task summary.\n\nFiles in the pull request:\n{}",
        m.id, list
    )
}

fn conflict_fix_state(id: &str) -> (u32, Option<i64>, Option<String>) {
    parse_conflict_fix(&kv_get(&conflict_fix_key(id)).unwrap_or_default())
}

/// A conflicting pull request gets a fix mission on its own branch, at most one an hour and two
/// per mission. Returns true when the ordinary merge attempt should go ahead. A fix mission is
/// created in the same shape as the CI fix mission and attached to the same goal.
fn conflict_step(
    m: &Mission,
    repo: &str,
    number: u64,
    branch: &str,
    files: &[String],
) -> Result<bool> {
    let now = store::now();
    let (count, last, fix_id) = conflict_fix_state(&m.id);
    let fix_status = fix_id
        .as_deref()
        .and_then(|id| missions::get(id).ok().flatten())
        .map(|f| f.status);
    match conflict_fix_next(count, last, fix_status.as_deref(), now) {
        ConflictFix::Wait => Ok(false),
        ConflictFix::Merge => Ok(true),
        ConflictFix::Create => {
            let pr = repo_pr(repo, number);
            let url = m.pr_url.clone().unwrap_or_else(|| pr.clone());
            let text = conflict_goal(m, &url, branch, files);
            let fix = crate::router::create_mission(
                &m.repo,
                &text,
                &format!(
                    "The merge conflict on {url} is resolved on the same branch, and the change is limited to resolving it."
                ),
                "implementer",
                crate::assign::AUTO,
                "",
                "",
                m.budget_usd,
            )?;
            if let Some(g) = goals::goal_of(&m.id) {
                goals::attach(&g, &fix.id)?;
            }
            kv_set(
                &conflict_fix_key(&m.id),
                &format!("{}:{now}:{}", count + 1, fix.id),
            );
            let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
                mission_id: Some(&m.id),
                kind: "note",
                from_agent: "agentos-studio",
                summary: &format!(
                    "pull request {pr} conflicts with its base; created fix mission {}",
                    fix.id
                ),
                detail: &files.join("\n"),
                ..Default::default()
            });
            Ok(false)
        }
    }
}

fn heal(
    m: &Mission,
    repo: &str,
    number: u64,
    failed: &[crate::github::CheckRun],
    p: &mut Pass,
) -> Result<()> {
    let state = heal_state(&m.id);
    let fix_status = state
        .as_deref()
        .and_then(|s| s.strip_prefix("fix:"))
        .and_then(|id| missions::get(id).ok().flatten())
        .map(|f| f.status);
    let pr = repo_pr(repo, number);
    match heal_next(state.as_deref(), fix_status.as_deref()) {
        Heal::Wait => Ok(()),
        Heal::Rerun => {
            let mut runs: Vec<u64> = failed
                .iter()
                .filter_map(|c| crate::github::run_id_of(&c.link))
                .collect();
            runs.sort_unstable();
            runs.dedup();
            for r in &runs {
                crate::github::rerun_failed(repo, *r)?;
            }
            kv_set(&heal_key(&m.id), &format!("rerun:{}", store::now()));
            let names: Vec<&str> = failed.iter().map(|c| c.name.as_str()).collect();
            let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
                mission_id: Some(&m.id),
                kind: "note",
                from_agent: "agentos-studio",
                summary: &format!(
                    "CI failed on {pr} ({}); reran the failed jobs once",
                    names.join(", ")
                ),
                ..Default::default()
            });
            Ok(())
        }
        Heal::Fix => {
            let log = failed
                .iter()
                .find_map(|c| crate::github::run_id_of(&c.link))
                .and_then(|r| crate::github::failed_log(repo, r, 6000).ok())
                .unwrap_or_else(|| "(the failing log could not be read)".into());
            let branch = crate::github::pr_head_branch(repo, number)?;
            let url = m.pr_url.clone().unwrap_or_else(|| pr.clone());
            let text = fix_goal(m, &url, &branch, failed, &log);
            let fix = crate::router::create_mission(
                &m.repo,
                &text,
                &format!("Every CI check on {url} passes, and the change is limited to fixing the failure."),
                "implementer",
                crate::assign::AUTO,
                "",
                "",
                m.budget_usd,
            )?;
            if let Some(g) = goals::goal_of(&m.id) {
                goals::attach(&g, &fix.id)?;
            }
            kv_set(&heal_key(&m.id), &format!("fix:{}", fix.id));
            let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
                mission_id: Some(&m.id),
                kind: "note",
                from_agent: "agentos-studio",
                summary: &format!(
                    "CI failed again on {pr} after the rerun; created fix mission {}",
                    fix.id
                ),
                detail: &log,
                ..Default::default()
            });
            Ok(())
        }
        Heal::Escalate => {
            let Some(gid) = goals::goal_of(&m.id) else {
                return Ok(());
            };
            let e = escalation::raise_and_send(
                Some(&gid),
                Some(&m.id),
                "stuck",
                &format!("CI on {pr} still fails after a fix mission. Try another fix, or stop?"),
                &["retry", "stop"],
                "stop",
            )?;
            if !p.escalated.contains(&e.id) {
                p.escalated.push(e.id);
            }
            Ok(())
        }
    }
}

/// A check that failed and then passed on a plain rerun is a flaky test: recorded once as a
/// gotcha in the vault and on the timeline (the digest reports it), never retried in a loop.
fn record_flaky(v: &Vault, m: &Mission, repo: &str, number: u64) {
    kv_set(&heal_key(&m.id), "flaky");
    let pr = repo_pr(repo, number);
    let _ = v.write_typed_memory(
        &format!("Flaky CI in {}", m.repo),
        &format!(
            "A CI check on {pr} (mission {}) failed and then passed when the failed jobs were rerun with no change. Treat a first failure there as possibly flaky; if it keeps happening, fix the test rather than rerunning it.",
            m.id
        ),
        "gotcha",
        &crate::vault::MemMeta {
            kind: Some(crate::vault::MemKind::Gotcha),
            agent: Some("agentos-studio".into()),
            repo: Some(m.repo.clone()),
            ..Default::default()
        },
    );
    let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
        mission_id: Some(&m.id),
        kind: "note",
        from_agent: "agentos-studio",
        summary: &format!("flaky test: CI on {pr} passed on the rerun; recorded as a gotcha"),
        ..Default::default()
    });
}

fn repo_pr(repo: &str, n: u64) -> String {
    format!("{repo}#{n}")
}

fn reject_step(m: &Mission, g: &Goal, p: &mut Pass) -> Result<()> {
    if rejects(&m.id) < 2 || held(&m.id) {
        return Ok(());
    }
    if escalation::find_open(Some(&g.id), Some(&m.id), "second_reject").is_some() {
        return Ok(());
    }
    kv_set(&hold_key(&m.id), "second_reject");
    let e = escalation::raise_and_send(
        Some(&g.id),
        Some(&m.id),
        "second_reject",
        &format!(
            "{} was rejected {} times. Last note from {}: {}. Try again, or stop it?",
            m.id,
            rejects(&m.id),
            m.reviewer.as_deref().unwrap_or("the reviewer"),
            m.review_note.as_deref().unwrap_or("none")
        ),
        &["retry", "stop"],
        "stop",
    )?;
    p.escalated.push(e.id);
    Ok(())
}

fn blocked_step(m: &Mission, g: &Goal, p: &mut Pass) -> Result<()> {
    let reason = m.review_note.as_deref().unwrap_or("no reason recorded");
    let kind = if is_destructive(reason) {
        "destructive"
    } else {
        "stuck"
    };
    if escalation::find_open(Some(&g.id), Some(&m.id), kind).is_some() {
        return Ok(());
    }
    let question = if kind == "destructive" {
        format!(
            "{} stopped for a destructive approval: {reason}. Retry it, or stop it?",
            m.id
        )
    } else {
        format!(
            "{} is blocked after its retry: {reason}. Retry it, or stop it?",
            m.id
        )
    };
    let e = escalation::raise_and_send(
        Some(&g.id),
        Some(&m.id),
        kind,
        &question,
        &["retry", "stop"],
        "stop",
    )?;
    if !p.escalated.contains(&e.id) {
        p.escalated.push(e.id);
    }
    Ok(())
}

/// Stop a mission where it is and end its worker when it has one. A stop is a decision about one
/// mission: the mission pauses (Resume queues it again) instead of failing, and its goal keeps
/// its other work. A mission that already finished stays where it is.
fn stop_mission(id: &str, why: &str) -> Result<()> {
    let Some(cur) = missions::get(id)? else {
        return Ok(());
    };
    if cur.status == "running" {
        if let Some(task) = cur.task_id.as_deref() {
            if crate::kanban::is_kanban(Some(task)) {
                let _ = crate::kanban::halt(task, why);
            } else {
                crate::bus::stop_task_worker(task);
            }
        }
    }
    let _ = missions::stop(id, why);
    Ok(())
}

/// Hold a goal where it is: paused, not failed, so its queued work and its stopped missions can be
/// resumed. Only a budget, planner or done-check stop ends a goal.
fn pause_goal(v: &Vault, goal_id: &str, why: &str) -> Result<()> {
    if goals::set_status(goal_id, &["running", "verifying"], "paused", why).is_ok() {
        let _ = goals::write_note(v, goal_id);
        if let Err(e) = crate::goal_outcome::record(v, goal_id) {
            eprintln!("goal_loop: outcome note of {goal_id} failed: {e:#}");
        }
        let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
            kind: "note",
            from_agent: "agentos-studio",
            summary: &format!("{goal_id}: {why}"),
            ..Default::default()
        });
    }
    Ok(())
}

fn fail_goal(v: &Vault, goal_id: &str, why: &str) -> Result<()> {
    for m in goals::missions_of(goal_id)? {
        if m.status == "queued" || m.status == "blocked" {
            let _ = missions::cancel(&m.id, why);
        }
    }
    let _ = goals::set_status(
        goal_id,
        &["planning", "awaiting", "running", "verifying", "paused"],
        "failed",
        why,
    );
    let _ = goals::write_note(v, goal_id);
    if let Some(g) = goals::get(goal_id).ok().flatten() {
        if g.status == "failed" {
            if let Err(e) = crate::goal_outcome::record(v, goal_id) {
                eprintln!("goal_loop: outcome note of {goal_id} failed: {e:#}");
            }
        }
    }
    Ok(())
}

/// Carry out a decided escalation.
fn apply(v: &Vault, e: &Escalation) -> Result<()> {
    let answer = e.answer.as_deref().unwrap_or(e.safe_answer.as_str());
    let by = match e.answered_by.as_deref() {
        Some("timeout") => "no answer by the deadline".to_string(),
        Some(b) => format!("answered from {b}"),
        None => "answered".into(),
    };
    let why = format!("{} {} ({by})", e.id, answer);
    match (e.kind.as_str(), answer) {
        // The merge step reads the answer itself on its next pass.
        ("merge", _) => Ok(()),
        ("second_reject", "retry") => {
            if let Some(m) = e.mission_id.as_deref() {
                kv_del(&hold_key(m));
                // The next reject escalates again.
                kv_set(&rejects_key(m), "1");
            }
            Ok(())
        }
        ("stuck" | "destructive", "retry") => {
            if let Some(m) = e.mission_id.as_deref() {
                // The answer can arrive after the mission already moved (the board's Retry
                // button, a watchdog requeue) or name a mission that is gone. Failing here would
                // leave the marker unset and retry the same error every pass.
                let Some(cur) = missions::get(m)? else {
                    return Ok(());
                };
                // CI still failing on approved work: the next pass creates another fix mission.
                if cur.status == "done" {
                    kv_set(&heal_key(m), &format!("rerun:{}", store::now()));
                    return Ok(());
                }
                if cur.status == "blocked" {
                    missions::unblock(m, &format!("Retry: {why}"))?;
                    crate::stuck::reset(m);
                    crate::review_agent::clear_auto(m);
                }
            }
            Ok(())
        }
        ("budget", "raise") if e.goal_id.is_none() && e.mission_id.is_none() => {
            crate::budget::raise()?;
            crate::budget::release_stopped(&why)?;
            Ok(())
        }
        ("budget", "raise") => {
            if let Some(gid) = e.goal_id.as_deref() {
                let g = goals::get(gid)?.ok_or_else(|| anyhow::anyhow!("no goal '{gid}'"))?;
                goals::set_budget(gid, g.budget_usd * 2.0)?;
                goals::set_status(
                    gid,
                    &["paused"],
                    "running",
                    &format!("Budget raised to ${:.2}: {why}", g.budget_usd * 2.0),
                )?;
                let _ = goals::write_note(v, gid);
            }
            Ok(())
        }
        ("budget" | "plan_failed" | "done_check", "stop") => {
            // These end the goal: the money is gone, there is no plan, or the checks failed
            // twice. A reopen starts a new round from a failed goal.
            if let Some(gid) = e.goal_id.as_deref() {
                fail_goal(v, gid, &format!("Stopped: {why}"))?;
            }
            Ok(())
        }
        (_, "stop") => {
            // A stop about one mission pauses that mission and its goal. Nothing else is
            // cancelled: the sibling missions keep their place, and Resume puts the goal back to
            // work with the stopped mission waiting for its own restart.
            if let Some(m) = e.mission_id.as_deref() {
                kv_del(&hold_key(m));
                stop_mission(m, &format!("Stopped: {why}"))?;
            }
            if let Some(gid) = e.goal_id.as_deref() {
                pause_goal(v, gid, &format!("Paused: {why}"))?;
            }
            Ok(())
        }
        ("plan_failed", "retry") => {
            // The next pass starts the replan cycle again from the first attempt.
            if let Some(gid) = e.goal_id.as_deref() {
                kv_del(&replan_key(gid));
            }
            Ok(())
        }
        ("done_check", "retry") => {
            if let Some(gid) = e.goal_id.as_deref() {
                crate::completion::retry_after_escalation(v, gid)?;
            }
            Ok(())
        }
        (k, a) => anyhow::bail!("no action for answer '{a}' to a {k} escalation"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_or_interrupted_plan_is_recognised() {
        let g029 = "The planner failed: hermes kanban decompose failed: {\"task_id\": \"t_46ad1a29\", \"ok\": false, \"reason\": \"LLM error: RuntimeError\"}. Plan again to retry.";
        assert!(planner_stalled(g029, 0));
        assert!(!planner_stalled("Hermes is planning this goal", 60));
        assert!(planner_stalled(
            "Hermes is planning this goal",
            PLANNING_STALE_SECS
        ));
        assert!(!planner_stalled("Planned 5 missions.", 99_999));
        assert!(!planner_stalled("", 99_999));
    }

    #[test]
    fn a_stalled_plan_is_retried_after_5_15_and_45_minutes_then_escalated() {
        assert_eq!(replan_decision(0, 4 * 60), "wait");
        assert_eq!(replan_decision(0, 5 * 60), "replan");
        assert_eq!(replan_decision(1, 14 * 60), "wait");
        assert_eq!(replan_decision(1, 15 * 60), "replan");
        assert_eq!(replan_decision(2, 45 * 60), "replan");
        assert_eq!(replan_decision(3, 0), "escalate");
        assert_eq!(replan_key("G-029"), "goal.replan.G-029");
    }

    #[test]
    fn a_stalled_goal_is_planned_again_then_the_owner_is_asked_once() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path());
        let g = goals::create(&goals::NewGoal {
            outcome: "Finish the next phase".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![goals::Check {
                kind: "command".into(),
                target: "npm test".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("full".into()),
        })
        .unwrap();
        goals::set_note(
            &g.id,
            "The planner failed: LLM error: RuntimeError. Plan again to retry.",
        )
        .unwrap();
        let g = goals::get(&g.id).unwrap().unwrap();
        let t0 = g.updated_at;
        let mut p = Pass::default();

        replan_step(&v, &g, t0 + 60, &mut p).unwrap();
        assert_eq!(replan_state(&g.id).0, 0, "too early");
        replan_step(&v, &g, t0 + 5 * 60, &mut p).unwrap();
        assert_eq!(replan_state(&g.id), (1, Some(t0 + 5 * 60)));
        replan_step(&v, &g, t0 + 6 * 60, &mut p).unwrap();
        assert_eq!(
            replan_state(&g.id).0,
            1,
            "waits 15 min after the first replan"
        );
        replan_step(&v, &g, t0 + 20 * 60, &mut p).unwrap();
        replan_step(&v, &g, t0 + 70 * 60, &mut p).unwrap();
        assert_eq!(replan_state(&g.id).0, 3);
        assert!(p.escalated.is_empty());

        replan_step(&v, &g, t0 + 200 * 60, &mut p).unwrap();
        replan_step(&v, &g, t0 + 201 * 60, &mut p).unwrap();
        assert_eq!(p.escalated.len(), 1, "asked once");
        let e = escalation::get(&p.escalated[0]).unwrap().unwrap();
        assert_eq!(e.kind, "plan_failed");
        assert_eq!(e.goal_id.as_deref(), Some(g.id.as_str()));

        let answered = escalation::answer(&e.id, "retry", "studio").unwrap();
        apply(&v, &answered).unwrap();
        assert_eq!(replan_state(&g.id).0, 0, "retry starts the cycle again");
        crate::store::set_test_db(None);
    }

    #[test]
    fn a_failing_check_is_rerun_once_then_fixed_then_escalated() {
        assert_eq!(heal_next(None, None), Heal::Rerun);
        assert_eq!(heal_next(Some("rerun:100"), None), Heal::Fix);
        assert_eq!(heal_next(Some("fix:M-009"), Some("running")), Heal::Wait);
        assert_eq!(heal_next(Some("fix:M-009"), Some("queued")), Heal::Wait);
        assert_eq!(heal_next(Some("fix:M-009"), Some("done")), Heal::Escalate);
        assert_eq!(
            heal_next(Some("fix:M-009"), None),
            Heal::Escalate,
            "fix mission gone"
        );
        assert_eq!(
            heal_next(Some("flaky"), None),
            Heal::Rerun,
            "a new failure later"
        );
    }

    #[test]
    fn the_fix_mission_carries_the_log_and_pushes_to_the_same_branch() {
        let m = missions_test_mission();
        let failed = vec![crate::github::CheckRun {
            name: "build-and-test".into(),
            state: "FAILURE".into(),
            link: "https://github.com/o/r/actions/runs/7/job/8".into(),
        }];
        let g = fix_goal(
            &m,
            "https://github.com/o/r/pull/9",
            "agentos/M-001-1",
            &failed,
            "assert failed: 2 != 3",
        );
        assert!(g.contains("git push origin HEAD:agentos/M-001-1"));
        assert!(g.contains("Do not open a new pull request"));
        assert!(g.contains("- build-and-test: FAILURE https://github.com/o/r/actions/runs/7/job/8"));
        assert!(g.contains("assert failed: 2 != 3"));
    }

    #[test]
    fn a_conflicting_pull_request_gets_at_most_two_fix_missions_an_hour_apart() {
        let now = 1_800_000_000;
        assert_eq!(conflict_fix_next(0, None, None, now), ConflictFix::Create);
        assert_eq!(
            conflict_fix_next(1, Some(now - 10), Some("queued"), now),
            ConflictFix::Wait
        );
        assert_eq!(
            conflict_fix_next(1, Some(now - 10), Some("running"), now),
            ConflictFix::Wait
        );
        assert_eq!(
            conflict_fix_next(1, Some(now - 10), Some("done"), now),
            ConflictFix::Wait,
            "one an hour"
        );
        assert_eq!(
            conflict_fix_next(1, Some(now - 3600), Some("done"), now),
            ConflictFix::Create
        );
        assert_eq!(
            conflict_fix_next(2, Some(now - 7200), Some("done"), now),
            ConflictFix::Merge,
            "the cap is two"
        );
        assert_eq!(
            conflict_fix_next(5, Some(now - 7200), None, now),
            ConflictFix::Merge
        );
        assert_eq!(
            parse_conflict_fix("2:100:M-009"),
            (2, Some(100), Some("M-009".to_string()))
        );
        assert_eq!(parse_conflict_fix(""), (0, None, None));
        let g = conflict_goal(
            &missions_test_mission(),
            "https://github.com/o/r/pull/9",
            "agentos/M-001",
            &["src/lib.rs".to_string()],
        );
        assert!(g.contains("git push origin HEAD:agentos/M-001"));
        assert!(g.contains("Do not open a new pull request"));
        assert!(g.contains("- src/lib.rs"));
    }

    #[test]
    fn a_persistent_conflict_creates_one_fix_mission_per_conflict_up_to_the_cap() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let m = missions_test_mission();
        let files = vec!["src/lib.rs".to_string()];
        let count = || missions::list(50).unwrap().len();
        assert_eq!(count(), 0);
        assert!(!conflict_step(&m, "o/r", 9, "agentos/M-001", &files).unwrap());
        assert_eq!(count(), 1, "the first conflict creates one fix mission");
        let (n, last, fix1) = conflict_fix_state(&m.id);
        assert_eq!(n, 1);
        assert!(last.is_some());
        let fix1 = fix1.unwrap();
        let text = missions::get(&fix1).unwrap().unwrap().goal;
        assert!(text.contains("git push origin HEAD:agentos/M-001"));
        assert!(text.contains("- src/lib.rs"));
        // While the fix mission is queued, nothing new is created.
        assert!(!conflict_step(&m, "o/r", 9, "agentos/M-001", &files).unwrap());
        assert_eq!(count(), 1);
        // The fix finished and the conflict is still there: wait for the hour.
        let c = store::open().unwrap();
        c.execute("UPDATE missions SET status = 'done' WHERE id = ?1", [&fix1])
            .unwrap();
        assert!(!conflict_step(&m, "o/r", 9, "agentos/M-001", &files).unwrap());
        assert_eq!(count(), 1);
        // An hour after the first fix mission, the second conflict creates exactly one more.
        let old = store::now() - CONFLICT_FIX_INTERVAL_SECS - 60;
        store::kv_set(&c, &conflict_fix_key(&m.id), &format!("1:{old}:{fix1}")).unwrap();
        assert!(!conflict_step(&m, "o/r", 9, "agentos/M-001", &files).unwrap());
        assert_eq!(count(), 2, "the second conflict creates one mission");
        let (n, _, fix2) = conflict_fix_state(&m.id);
        assert_eq!(n, 2);
        let fix2 = fix2.unwrap();
        c.execute("UPDATE missions SET status = 'done' WHERE id = ?1", [&fix2])
            .unwrap();
        store::kv_set(&c, &conflict_fix_key(&m.id), &format!("2:{old}:{fix2}")).unwrap();
        assert!(
            conflict_step(&m, "o/r", 9, "agentos/M-001", &files).unwrap(),
            "after the cap the merge attempt runs"
        );
        assert_eq!(count(), 2, "the cap holds");
        drop(c);
        crate::store::set_test_db(None);
    }

    fn missions_test_mission() -> Mission {
        Mission {
            id: "M-001".into(),
            repo: "agentos-sandbox-1".into(),
            goal: "g".into(),
            acceptance: "a".into(),
            role: "implementer".into(),
            agent: "claude-code".into(),
            status: "done".into(),
            provider: String::new(),
            model: String::new(),
            budget_usd: 0.0,
            spent_usd: 0.0,
            task_id: None,
            reviewer: Some("antigravity".into()),
            review_verdict: Some("approve".into()),
            review_note: None,
            pr_url: Some("https://github.com/o/r/pull/9".into()),
            created_at: 0,
            updated_at: 0,
            verify: None,
        }
    }

    #[test]
    fn a_failed_merge_waits_longer_each_time_and_then_daily() {
        assert!(merge_retry_due(0, 0));
        assert!(!merge_retry_due(1, 4 * 60));
        assert!(merge_retry_due(1, 5 * 60));
        assert!(!merge_retry_due(2, 29 * 60));
        assert!(merge_retry_due(2, 30 * 60));
        assert!(!merge_retry_due(3, 119 * 60));
        assert!(merge_retry_due(3, 120 * 60));
        assert!(!merge_retry_due(5, 23 * 60 * 60));
        assert!(merge_retry_due(5, 24 * 60 * 60));
        assert!(merge_retry_due(40, 24 * 60 * 60), "last delay repeats");
        assert_eq!(
            parse_merge_fail("3:1795540000:not merging: pull request is not mergeable"),
            (
                3,
                Some(1_795_540_000),
                "not merging: pull request is not mergeable".to_string()
            )
        );
        assert_eq!(parse_merge_fail(""), (0, None, String::new()));
        assert_eq!(merge_fail_key("M-001"), "mission.mergefail.M-001");
    }

    #[test]
    fn a_conflicting_pull_request_is_probed_and_repaired_during_a_long_backoff() {
        let base = MergeSignals {
            attempts: 7,
            retry_due: false,
            fix_working: false,
            fix_settled_after_fail: false,
            retried_after_fix: false,
            conflict_handled_after_fail: false,
            probe_due: false,
        };
        assert_eq!(
            merge_gate(base),
            MergeGate::Wait,
            "the probe throttle holds"
        );
        assert_eq!(
            merge_gate(MergeSignals {
                probe_due: true,
                ..base
            }),
            MergeGate::Probe,
            "a long backoff still checks status and conflicts"
        );
        assert_eq!(
            merge_gate(MergeSignals {
                retry_due: true,
                ..base
            }),
            MergeGate::Attempt
        );
        assert_eq!(
            merge_gate(MergeSignals {
                retry_due: true,
                fix_working: true,
                ..base
            }),
            MergeGate::Wait,
            "a fix mission in flight holds the retry"
        );
        assert_eq!(
            merge_gate(MergeSignals {
                retry_due: true,
                conflict_handled_after_fail: true,
                ..base
            }),
            MergeGate::Wait,
            "a conflict handled after the failure replaces the old retry clock"
        );
        let settled = MergeSignals {
            conflict_handled_after_fail: true,
            fix_settled_after_fail: true,
            ..base
        };
        assert_eq!(
            merge_gate(settled),
            MergeGate::Attempt,
            "a finished fix retries the merge once even inside a long backoff"
        );
        assert_eq!(
            merge_gate(MergeSignals {
                retried_after_fix: true,
                ..settled
            }),
            MergeGate::Wait,
            "the retry after a fix is not repeated on every pass"
        );
        assert_eq!(
            merge_gate(MergeSignals {
                retried_after_fix: true,
                probe_due: true,
                ..settled
            }),
            MergeGate::Probe
        );
        assert_eq!(
            merge_gate(MergeSignals {
                attempts: 0,
                ..base
            }),
            MergeGate::Attempt,
            "a first attempt is never gated"
        );
        assert_eq!(merge_probe_key("M-001"), "mission.mergeprobe.M-001");
        assert_eq!(conflict_retry_key("M-001"), "mission.conflict.retry.M-001");
    }

    #[test]
    fn a_destructive_approval_is_told_apart_from_stuck_work() {
        assert!(is_destructive(
            "Hermes kanban: waiting for approval of rm -rf build"
        ));
        assert!(is_destructive("dangerous command refused"));
        assert!(!is_destructive("quiet for 15 minutes after one retry"));
    }

    #[test]
    fn a_retry_answer_survives_the_mission_having_already_moved_on() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path());
        let m = missions::create(
            "demo",
            "do",
            "done",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        missions::block(&m.id, "stuck", false).unwrap();
        let (e, _) = escalation::raise(
            None,
            Some(&m.id),
            "stuck",
            "Retry?",
            &["retry", "stop"],
            "stop",
        )
        .unwrap();
        // The answer arrives after the owner retried the mission from the board.
        missions::unblock(&m.id, "retry from the board").unwrap();
        let answered = escalation::answer(&e.id, "retry", "studio").unwrap();
        apply(&v, &answered).expect("an already moving mission is not an error");
        assert_eq!(missions::get(&m.id).unwrap().unwrap().status, "queued");

        // A reply that names a mission that no longer exists is applied cleanly too, so the
        // pass records the marker instead of failing on it every minute.
        let (gone, _) = escalation::raise(
            None,
            Some("M-9999"),
            "stuck",
            "Retry?",
            &["retry", "stop"],
            "stop",
        )
        .unwrap();
        let answered = escalation::answer(&gone.id, "retry", "studio").unwrap();
        apply(&v, &answered).expect("a vanished mission is not an error");
        crate::store::set_test_db(None);
    }

    #[test]
    fn a_stop_answer_pauses_the_mission_and_its_goal_but_keeps_the_siblings() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path());
        let g = goals::create(&goals::NewGoal {
            outcome: "Finish".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![goals::Check {
                kind: "command".into(),
                target: "npm test".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("full".into()),
        })
        .unwrap();
        goals::set_status(&g.id, &["planning"], "running", "").unwrap();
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
        let sibling = missions::create(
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
        goals::attach(&g.id, &sibling.id).unwrap();
        // The retry restarted the mission while the stop question was still waiting.
        let c = crate::store::open().unwrap();
        c.execute(
            "UPDATE missions SET status = 'running' WHERE id = ?1",
            rusqlite::params![m.id],
        )
        .unwrap();
        let (e, _) = escalation::raise(
            Some(&g.id),
            Some(&m.id),
            "stuck",
            "Retry it, or stop it?",
            &["retry", "stop"],
            "stop",
        )
        .unwrap();
        let answered = escalation::answer(&e.id, "stop", "orchestrator").unwrap();
        apply(&v, &answered).expect("a stop answer must always take effect");
        let stopped = missions::get(&m.id).unwrap().unwrap();
        assert_eq!(stopped.status, "paused", "the stopped mission is resumable");
        assert!(stopped.review_note.as_deref().unwrap().contains("E-1 stop"));
        assert_eq!(goals::get(&g.id).unwrap().unwrap().status, "paused");
        assert_eq!(
            missions::get(&sibling.id).unwrap().unwrap().status,
            "queued",
            "a stop about one mission never cancels the other work"
        );
        crate::store::set_test_db(None);
    }

    #[test]
    fn a_stop_answer_for_an_already_failed_goal_is_applied_cleanly() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path());
        let g = goals::create(&goals::NewGoal {
            outcome: "Finish".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![goals::Check {
                kind: "command".into(),
                target: "npm test".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("full".into()),
        })
        .unwrap();
        goals::set_status(&g.id, &["planning"], "failed", "stopped by hand").unwrap();
        let (e, _) = escalation::raise(
            Some(&g.id),
            None,
            "budget",
            "Over budget",
            &["raise", "stop"],
            "stop",
        )
        .unwrap();
        let answered = escalation::auto_answer(&e.id, "timeout").unwrap();
        apply(&v, &answered).expect("stopping a failed goal changes nothing");
        assert_eq!(
            goals::get(&g.id).unwrap().unwrap().status,
            "failed",
            "the recorded failure stands"
        );
        crate::store::set_test_db(None);
    }

    #[test]
    fn rejects_are_counted_and_a_second_one_holds_the_mission() {
        let d = tempfile::tempdir().unwrap();
        store::set_test_db(Some(d.path().join("studio.db")));
        let vdir = tempfile::tempdir().unwrap();
        let v = Vault::new(vdir.path());
        let g = goals::create(&goals::NewGoal {
            outcome: "o".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![goals::Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: None,
        })
        .unwrap();
        goals::set_status(&g.id, &["planning"], "running", "").unwrap();
        let g = goals::get(&g.id).unwrap().unwrap();
        let m = missions::create(
            "agentos-sandbox-1",
            "x",
            "y",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        goals::attach(&g.id, &m.id).unwrap();
        let mut p = Pass::default();
        count_reject(&m.id);
        reject_step(&m, &g, &mut p).unwrap();
        assert!(
            p.escalated.is_empty() && !held(&m.id),
            "one reject is ordinary rework"
        );
        count_reject(&m.id);
        reject_step(&m, &g, &mut p).unwrap();
        assert_eq!(p.escalated, vec!["E-1".to_string()]);
        assert!(held(&m.id));
        let e = escalation::answer("E-1", "retry", "studio").unwrap();
        apply(&v, &e).unwrap();
        assert!(!held(&m.id));
        assert_eq!(rejects(&m.id), 1, "the next reject asks again");

        // A stop pauses the mission and the goal, and says why.
        count_reject(&m.id);
        reject_step(&m, &g, &mut p).unwrap();
        let e2 = escalation::find_open(Some(&g.id), Some(&m.id), "second_reject").unwrap();
        let e2 = escalation::answer(&e2.id, "stop", "studio").unwrap();
        apply(&v, &e2).unwrap();
        assert_eq!(missions::get(&m.id).unwrap().unwrap().status, "paused");
        let g = goals::get(&g.id).unwrap().unwrap();
        assert_eq!(g.status, "paused");
        assert!(
            g.note.contains("E-2 stop (answered from studio)"),
            "{}",
            g.note
        );
        store::set_test_db(None);
    }

    #[test]
    fn a_goal_over_budget_pauses_and_asks_and_a_raise_doubles_it() {
        let d = tempfile::tempdir().unwrap();
        store::set_test_db(Some(d.path().join("studio.db")));
        let vdir = tempfile::tempdir().unwrap();
        let v = Vault::new(vdir.path());
        let g = goals::create(&goals::NewGoal {
            outcome: "o".into(),
            repos: vec!["agentos-sandbox-1".into()],
            checks: vec![goals::Check {
                kind: "file".into(),
                target: "README.md".into(),
                repo: None,
            }],
            budget_usd: 1.0,
            deadline: None,
            autonomy: None,
        })
        .unwrap();
        goals::set_status(&g.id, &["planning"], "running", "").unwrap();
        let m = missions::create(
            "agentos-sandbox-1",
            "x",
            "y",
            "implementer",
            "hermes",
            "",
            "",
            1.0,
        )
        .unwrap();
        goals::attach(&g.id, &m.id).unwrap();
        let mut p = Pass::default();
        budget_step(&goals::get(&g.id).unwrap().unwrap(), &mut p).unwrap();
        assert!(p.escalated.is_empty(), "within budget");
        missions::set_spent(&m.id, 1.5).unwrap();
        budget_step(&goals::get(&g.id).unwrap().unwrap(), &mut p).unwrap();
        assert_eq!(goals::get(&g.id).unwrap().unwrap().status, "paused");
        let e = escalation::answer(&p.escalated[0], "raise", "phone").unwrap();
        apply(&v, &e).unwrap();
        let g = goals::get(&g.id).unwrap().unwrap();
        assert_eq!((g.status.as_str(), g.budget_usd), ("running", 2.0));
        store::set_test_db(None);
    }
}
