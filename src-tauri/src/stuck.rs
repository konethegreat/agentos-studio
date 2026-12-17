//! Stuck detection: every running mission has a heartbeat, and one that goes quiet is retried
//! once and then blocked with the reason.
//!
//! What counts as a heartbeat:
//! - Hermes (kanban): the newest task, run, event or comment time from `hermes kanban show`, and
//!   the last message of each worker session in `state.db` (read only).
//! - A headless bus worker: its process is alive in this app session, and its log, task file or
//!   worktree changed.
//! - An IDE agent that claimed its task: the task file or any file in the worktree changed.
//!
//! No heartbeat for 15 minutes (two minutes when the worker process is gone): one automatic retry,
//! then `blocked`. The retry count lives in kv `mission.retries.<id>` and the time of the last
//! retry in `mission.beat.<id>`, so a retried mission gets a fresh 15 minutes.
//!
//! Heartbeat time alone cannot see a loop: Hermes' decomposer respawns a task that keeps ending
//! blocked, and every respawn is fresh activity while nothing changes. A task whose last runs all
//! ended `blocked` with the same wall is therefore halted and its mission blocked with that wall
//! (`repeated_wall`), whatever the timestamps say.

use std::path::Path;
use std::time::SystemTime;

use crate::missions::{self, Mission};
use crate::store;
use crate::vault::{State, Vault};

/// Quiet this long with a live worker means wedged.
pub const STALE_SECS: i64 = 15 * 60;
/// Quiet this long with no worker process at all means dead (start-up grace).
pub const DEAD_GRACE_SECS: i64 = 2 * 60;
/// Retries before a stuck mission is blocked.
pub const MAX_RETRIES: u32 = 1;
/// Consecutive `blocked` runs with the same text that mean a respawn loop, not progress.
pub const WALL_RUNS: usize = 3;

const KV_RETRIES: &str = "mission.retries.";
const KV_BEAT: &str = "mission.beat.";

/// What to do with a running mission. Pure.
#[derive(Debug, PartialEq)]
pub enum Verdict {
    Healthy,
    Retry,
    Block,
}

/// The rule itself. `alive` is whether a worker is known to be running; `last` the newest sign of
/// life. Pure.
pub fn judge(alive: bool, last: i64, now: i64, retries: u32) -> Verdict {
    let quiet = now - last;
    let stale = if alive {
        quiet > STALE_SECS
    } else {
        quiet > DEAD_GRACE_SECS
    };
    if !stale {
        Verdict::Healthy
    } else if retries < MAX_RETRIES {
        Verdict::Retry
    } else {
        Verdict::Block
    }
}

fn kv_i64(key: &str) -> Option<i64> {
    let c = store::open().ok()?;
    store::kv_get(&c, key)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse().ok())
}

fn kv_put(key: &str, value: &str) {
    if let Ok(c) = store::open() {
        let _ = store::kv_set(&c, key, value);
    }
}

pub fn retries(id: &str) -> u32 {
    kv_i64(&format!("{KV_RETRIES}{id}")).unwrap_or(0).max(0) as u32
}

/// Forget the retry history, for a new attempt (start, rework) or a mission that left `running`.
pub fn reset(id: &str) {
    if let Ok(c) = store::open() {
        let _ = store::kv_delete(&c, &format!("{KV_RETRIES}{id}"));
        let _ = store::kv_delete(&c, &format!("{KV_BEAT}{id}"));
    }
}

/// Count one retry the scheduler performed itself, so the next quiet period is judged fresh.
pub fn note_retry(id: &str) {
    record_retry(id, store::now());
}

fn record_retry(id: &str, now: i64) {
    kv_put(&format!("{KV_RETRIES}{id}"), &(retries(id) + 1).to_string());
    kv_put(&format!("{KV_BEAT}{id}"), &now.to_string());
}

fn mtime(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// Newest file change under a worktree, skipping `.git`, `node_modules` and `target`. Bounded so
/// a large repository cannot stall the tick.
pub fn newest_change(dir: &Path) -> Option<i64> {
    let mut newest = None;
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            seen += 1;
            if seen > 5000 {
                return newest;
            }
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if matches!(
                name.as_str(),
                ".git" | "node_modules" | "target" | ".worktrees"
            ) {
                continue;
            }
            if let Some(t) = mtime(&p) {
                newest = newest.max(Some(t));
            }
            if depth < 6 && p.is_dir() {
                stack.push((p, depth + 1));
            }
        }
    }
    newest
}

/// The newest sign of life of a bus mission, never earlier than its dispatch or last retry.
fn bus_last(v: &Vault, m: &Mission, task: &str) -> i64 {
    let mut times = vec![Some(m.updated_at), kv_i64(&format!("{KV_BEAT}{}", m.id))];
    times.push(mtime(&v.worker_logs().join(format!("{task}.log"))));
    if let Ok((t, _)) = v.get_task(task) {
        times.push(mtime(Path::new(&t.path)));
    }
    if let Some(wt) = crate::worktree::recorded(&m.id) {
        times.push(newest_change(&wt));
    }
    times.into_iter().flatten().max().unwrap_or(m.updated_at)
}

/// A running mission whose bus task no longer exists. There is no heartbeat source at all, so it
/// is judged like a dead worker: one requeue (a fresh attempt creates a new task), then blocked.
fn check_vanished(m: &Mission, task: &str, now: i64) -> Option<String> {
    let last = [Some(m.updated_at), kv_i64(&format!("{KV_BEAT}{}", m.id))]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(m.updated_at);
    match judge(false, last, now, retries(&m.id)) {
        Verdict::Healthy => None,
        Verdict::Retry => {
            record_retry(&m.id, now);
            let quiet = (now - last) / 60;
            let note =
                format!("its bus task {task} is gone (nothing for {quiet} min); retrying once");
            Some(
                match missions::block(&m.id, &note, false)
                    .and_then(|_| missions::unblock(&m.id, &note))
                {
                    Ok(_) => format!("{}: {note}", m.id),
                    Err(e) => format!("{}: {note}; requeue failed: {e:#}", m.id),
                },
            )
        }
        Verdict::Block => {
            let reason = format!("Stuck: its bus task {task} is gone, so nothing is working on it");
            let _ = missions::block(&m.id, &reason, false);
            reset(&m.id);
            Some(format!("{}: blocked", m.id))
        }
    }
}

/// Judge a running bus mission and act on the verdict. Returns what was done, if anything.
pub fn check_bus(v: &Vault, m: &Mission, task: &str, now: i64) -> Option<String> {
    let Some(state) = v.task_state(task) else {
        // The task file is gone, so no worker can ever write a heartbeat for this mission.
        // Without this branch the mission stays `running` for ever and holds a scheduler slot.
        return check_vanished(m, task, now);
    };
    let agent = m.agent.trim().to_lowercase();
    let headless = crate::bus::headless_available(&agent);
    // An IDE agent's unclaimed offer is the reassignment rule's business, not this one.
    if state == State::Pending && !headless {
        return None;
    }
    if state == State::Cancelled {
        // A cancelled task never gets a worker, so a mission still pointing at one would hold a
        // scheduler slot for ever. Block it and let the owner decide.
        let reason = format!("its bus task {task} was cancelled");
        let _ = missions::block(&m.id, &reason, false);
        reset(&m.id);
        return Some(format!("{}: blocked, its bus task was cancelled", m.id));
    }
    if state == State::Completed {
        return None;
    }
    let alive = if headless {
        crate::bus::worker_running(task)
    } else {
        // An IDE agent that claimed the task: its activity is all there is to watch.
        true
    };
    // No network and no local pin: silence is expected. With a local model pinned, the worker is
    // expected to answer, so the usual judgement applies.
    if !crate::offline::network_usable() {
        kv_put(&format!("{KV_BEAT}{}", m.id), &now.to_string());
        return None;
    }
    // The worker stopped because its plan's limit was reached or its provider cut it off: hand
    // the work to another agent at once, without spending the retry or asking the owner.
    if headless && !alive {
        let log = crate::agent_limits::tail(&v.worker_logs().join(format!("{task}.log")));
        let run = crate::agent_limits::latest_run(&log);
        if crate::agent_limits::access_revoked_in_log(run) {
            crate::agent_limits::mark_disabled(
                &agent,
                crate::agent_limits::DISABLED_REVOKED_SECS,
                "its provider disabled access for it",
            );
            return Some(handoff(
                v,
                m,
                task,
                &agent,
                "had its access revoked by its provider",
                now,
            ));
        }
        if crate::agent_limits::limit_in_log(run) {
            let secs = crate::agent_limits::reset_secs(run)
                .unwrap_or(crate::agent_limits::DEFAULT_LIMIT_SECS);
            crate::agent_limits::mark(&agent, now + secs);
            return Some(handoff(v, m, task, &agent, "hit its usage limit", now));
        }
    }
    let last = bus_last(v, m, task);
    match judge(alive, last, now, retries(&m.id)) {
        Verdict::Healthy => None,
        Verdict::Retry => {
            record_retry(&m.id, now);
            let quiet = (now - last) / 60;
            if headless {
                crate::bus::stop_task_worker(task);
                // A worker that went quiet usually means its provider is in trouble: the retry
                // goes to another agent when one is usable, else to the same one.
                let to = crate::bus::best_headless(&agent, crate::agent_limits::usable)
                    .map(str::to_string)
                    .unwrap_or_else(|| agent.clone());
                let note = format!(
                    "no heartbeat for {quiet} min (worker {}); retrying once with {to}",
                    if alive { "silent" } else { "gone" }
                );
                let _ = v.log_activity(task, &note);
                if to != agent {
                    let _ = v.move_task(task, State::Pending, "agentos-studio");
                    let _ = v.claim_task(task, &to);
                    let _ = missions::reassign(&m.id, &to, &note);
                }
                if let Err(e) = crate::bus::start_worker(v, task, &to) {
                    let _ = v.log_activity(task, &format!("retry did not start: {e:#}"));
                }
                Some(format!("{}: {note}", m.id))
            } else {
                // The IDE went quiet on a claimed task: hand it to a headless agent instead.
                let to = crate::bus::best_headless(&agent, crate::agent_limits::usable)?;
                let note = format!(
                    "{agent} claimed this but nothing changed for {quiet} min; reassigned to {to}"
                );
                let _ = v.move_task(task, State::Pending, "agentos-studio");
                if v.claim_task(task, to).is_ok() {
                    let _ = v.log_activity(task, &note);
                    let _ = missions::reassign(&m.id, to, &note);
                    if let Err(e) = crate::bus::start_worker(v, task, to) {
                        let _ = v.log_activity(task, &format!("no worker started: {e:#}"));
                    }
                }
                Some(format!("{}: {note}", m.id))
            }
        }
        Verdict::Block => {
            crate::bus::stop_task_worker(task);
            let reason = format!(
                "Stuck: no heartbeat from {agent} for {} min after an automatic retry",
                (now - last) / 60
            );
            let _ = v.log_activity(task, &reason);
            let _ = missions::block(&m.id, &reason, false);
            reset(&m.id);
            Some(format!("{}: blocked", m.id))
        }
    }
}

/// Move a mission whose agent cannot continue (`why`) to another usable agent. When none is
/// usable, the mission waits (its heartbeat is refreshed) instead of being retried into the same
/// wall.
fn handoff(v: &Vault, m: &Mission, task: &str, agent: &str, why: &str, now: i64) -> String {
    crate::bus::stop_task_worker(task);
    let Some(to) = crate::bus::best_headless(agent, crate::agent_limits::usable) else {
        kv_put(&format!("{KV_BEAT}{}", m.id), &now.to_string());
        let note = format!("{agent} {why} and no other agent is free; waiting");
        let _ = v.log_activity(task, &note);
        return format!("{}: {note}", m.id);
    };
    let note = format!("{agent} {why}; handed to {to}");
    let _ = v.move_task(task, State::Pending, "agentos-studio");
    if v.claim_task(task, to).is_ok() {
        let _ = v.log_activity(task, &note);
        let _ = missions::reassign(&m.id, to, &note);
        if let Err(e) = crate::bus::start_worker(v, task, to) {
            let _ = v.log_activity(task, &format!("no worker started: {e:#}"));
        }
    }
    reset(&m.id);
    format!("{}: {note}", m.id)
}

/// The wall text with digits and whitespace folded, so run numbers ('run 567') do not hide a
/// repeated wall. Pure.
fn wall_key(s: &str) -> String {
    let mut key = String::with_capacity(s.len());
    let mut space = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            continue;
        }
        if ch.is_whitespace() {
            if !space && !key.is_empty() {
                key.push(' ');
            }
            space = true;
        } else {
            key.push(ch.to_ascii_lowercase());
            space = false;
        }
    }
    key.trim_end().to_string()
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push_str("...");
    out
}

/// The trailing worker runs that all ended `blocked` with the same wall, ignoring a run that is
/// still going. Returns the newest wall text and how many runs carried it. Pure.
fn repeated_wall(view: &crate::kanban::TaskView) -> Option<(String, usize)> {
    let mut runs = view.runs.iter().rev().peekable();
    while runs
        .peek()
        .is_some_and(|r| r.status.as_deref() == Some("running"))
    {
        runs.next();
    }
    let mut count = 0usize;
    let mut newest: Option<String> = None;
    let mut key = String::new();
    for run in runs {
        if run.status.as_deref() != Some("blocked") {
            break;
        }
        let Some(summary) = run
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| s.chars().count() >= 40)
        else {
            break;
        };
        let norm = wall_key(summary);
        if count == 0 {
            key = norm;
            newest = Some(summary.to_string());
        } else if norm != key {
            break;
        }
        count += 1;
    }
    (count >= WALL_RUNS).then(|| (newest.unwrap_or_default(), count))
}

/// Judge a running Hermes kanban mission. `view` is the current `kanban show`.
pub fn check_kanban(
    m: &Mission,
    task: &str,
    view: &crate::kanban::TaskView,
    now: i64,
) -> Option<String> {
    // Only states where a worker should be making progress: running, kanban's own review pass,
    // and ready or todo (waiting for the gateway's dispatcher).
    let working = matches!(view.status.as_str(), "running" | "review");
    let waiting = matches!(view.status.as_str(), "ready" | "todo");
    if !working && !waiting {
        return None;
    }
    if let Some((wall, runs)) = repeated_wall(view) {
        let reason = format!(
            "Stuck: the worker ended blocked with the same wall {runs} runs in a row without changing the repository: {}",
            clip(&wall, 400)
        );
        if let Err(e) = crate::kanban::halt(task, &reason) {
            eprintln!("stuck: could not halt {task}: {e:#}");
        }
        let _ = missions::block(&m.id, &reason, false);
        reset(&m.id);
        return Some(format!("{}: blocked on a repeated wall", m.id));
    }
    let session_last = crate::usage::last_message_at(&crate::kanban::session_ids(view));
    let last = [
        Some(m.updated_at),
        view.last_activity,
        session_last,
        kv_i64(&format!("{KV_BEAT}{}", m.id)),
    ]
    .into_iter()
    .flatten()
    .max()
    .unwrap_or(m.updated_at);
    // A ready task gets the full window too: the dispatcher may be holding it for a cap.
    match judge(true, last, now, retries(&m.id)) {
        Verdict::Healthy => None,
        Verdict::Retry => {
            record_retry(&m.id, now);
            let quiet = (now - last) / 60;
            let r = if working {
                crate::kanban::reclaim(
                    task,
                    &format!("AgentOS Studio: no heartbeat for {quiet} min"),
                )
            } else {
                crate::kanban::dispatch_pass()
            };
            Some(format!(
                "{}: no heartbeat for {quiet} min; {} {}",
                m.id,
                if working { "reclaimed" } else { "dispatched" },
                r.err()
                    .map(|e| format!("(failed: {e})"))
                    .unwrap_or_default()
            ))
        }
        Verdict::Block => {
            let reason = if working {
                format!(
                    "Stuck: the Hermes worker sent no heartbeat for {} min after an automatic retry",
                    (now - last) / 60
                )
            } else {
                "Stuck: the Hermes dispatcher never picked the task up. Is the Hermes gateway running (hermes gateway start)?".to_string()
            };
            let _ = missions::block(&m.id, &reason, false);
            reset(&m.id);
            Some(format!("{}: blocked", m.id))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_for_fifteen_minutes_is_one_retry_then_a_block() {
        let now = 10_000;
        assert_eq!(judge(true, now - STALE_SECS, now, 0), Verdict::Healthy);
        assert_eq!(judge(true, now - STALE_SECS - 1, now, 0), Verdict::Retry);
        assert_eq!(judge(true, now - STALE_SECS - 1, now, 1), Verdict::Block);
        // A gone worker is not given fifteen minutes.
        assert_eq!(
            judge(false, now - 60, now, 0),
            Verdict::Healthy,
            "start-up grace"
        );
        assert_eq!(
            judge(false, now - DEAD_GRACE_SECS - 1, now, 0),
            Verdict::Retry
        );
    }

    #[test]
    fn worktree_activity_skips_build_folders() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/a.rs"), "x").unwrap();
        std::fs::create_dir_all(d.path().join("node_modules/p")).unwrap();
        let t = newest_change(d.path()).unwrap();
        assert!(t > 0);
        assert!(newest_change(&d.path().join("missing")).is_none());
    }

    fn walled(run: u64) -> crate::kanban::Run {
        crate::kanban::Run {
            status: Some("blocked".into()),
            outcome: Some("blocked".into()),
            summary: Some(format!(
                "Host capability wall (run {run}, repeated auto-decomposer loop): C:\\Python315 is read-only for non-admin users and pytest is not visible without APPDATA"
            )),
            ..Default::default()
        }
    }

    fn view(runs: Vec<crate::kanban::Run>) -> crate::kanban::TaskView {
        crate::kanban::TaskView {
            status: "running".into(),
            runs,
            ..Default::default()
        }
    }

    #[test]
    fn three_blocked_runs_with_different_run_numbers_are_one_wall() {
        let (wall, count) = repeated_wall(&view(vec![walled(567), walled(568), walled(569)]))
            .expect("the same wall three times is a loop");
        assert_eq!(count, 3);
        assert!(wall.contains("Host capability wall"), "{wall}");
    }

    #[test]
    fn a_respawned_running_run_hides_neither_the_wall_nor_its_count() {
        let running = crate::kanban::Run {
            status: Some("running".into()),
            ..Default::default()
        };
        let (_, count) = repeated_wall(&view(vec![walled(1), walled(2), walled(3), running]))
            .expect("the fresh respawn does not reset the wall");
        assert_eq!(count, 3);
    }

    #[test]
    fn fewer_than_three_blocked_runs_is_not_a_wall() {
        assert!(repeated_wall(&view(vec![walled(1), walled(2)])).is_none());
        assert!(repeated_wall(&view(vec![])).is_none());
    }

    #[test]
    fn different_walls_and_short_words_do_not_count() {
        let mut other = walled(3);
        other.summary =
            Some("Another wall: the pull request was rejected because it added secrets".into());
        assert!(repeated_wall(&view(vec![walled(1), walled(2), other])).is_none());
        let mut short = walled(2);
        short.summary = Some("blocked".into());
        assert!(repeated_wall(&view(vec![walled(1), short])).is_none());
    }

    #[test]
    fn a_successful_run_between_walls_starts_counting_again() {
        let mut done = crate::kanban::Run {
            status: Some("done".into()),
            ..Default::default()
        };
        done.summary = Some("merged".into());
        let runs = vec![walled(1), walled(2), done, walled(4), walled(5)];
        assert!(repeated_wall(&view(runs)).is_none());
    }

    #[test]
    fn a_dead_headless_worker_is_retried_then_blocked() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path().join("vault"));
        v.scaffold().unwrap();
        let m =
            missions::create("repo", "g", "a", "implementer", "claude-code", "", "", 0.0).unwrap();
        let t = v
            .delegate_task(crate::vault::DelegateArgs {
                depends_on: Vec::new(),
                title: "t".into(),
                assigned_to: "claude-code".into(),
                creator: "test".into(),
                project: "repo".into(),
                context_files: Vec::new(),
                instructions: "do it".into(),
                priority: "high".into(),
            })
            .unwrap();
        let task = t["id"].as_str().unwrap().to_string();
        let m = missions::dispatch(&m.id, &task).unwrap();
        v.claim_task(&task, "claude-code").unwrap();
        if !crate::bus::headless_available("claude-code") {
            // CI has no claude: the IDE path would apply instead. The pure rule is covered above.
            crate::store::set_test_db(None);
            return;
        }
        // No worker runs in a unit test, so the mission is dead once the grace passes.
        let later = chrono::Utc::now().timestamp() + DEAD_GRACE_SECS + 5;
        assert!(check_bus(&v, &m, &task, later)
            .unwrap()
            .contains("retrying once"));
        assert_eq!(retries(&m.id), 1);
        assert_eq!(missions::get(&m.id).unwrap().unwrap().status, "running");
        let much_later = later + DEAD_GRACE_SECS + 5;
        assert!(check_bus(&v, &m, &task, much_later)
            .unwrap()
            .contains("blocked"));
        let after = missions::get(&m.id).unwrap().unwrap();
        assert_eq!(after.status, "blocked");
        assert!(after.review_note.unwrap().starts_with("Stuck:"));
        assert_eq!(retries(&m.id), 0, "history cleared");
        crate::store::set_test_db(None);
    }

    #[test]
    fn a_running_mission_whose_task_vanished_is_requeued_then_blocked() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));
        let v = Vault::new(d.path().join("vault"));
        v.scaffold().unwrap();
        let m =
            missions::create("repo", "g", "a", "implementer", "claude-code", "", "", 0.0).unwrap();
        let t = v
            .delegate_task(crate::vault::DelegateArgs {
                depends_on: Vec::new(),
                title: "t".into(),
                assigned_to: "claude-code".into(),
                creator: "test".into(),
                project: "repo".into(),
                context_files: Vec::new(),
                instructions: "do it".into(),
                priority: "high".into(),
            })
            .unwrap();
        let task = t["id"].as_str().unwrap().to_string();
        let m = missions::dispatch(&m.id, &task).unwrap();
        v.claim_task(&task, "claude-code").unwrap();
        // The task file disappears: deleted by hand, or lost when the vault moved between
        // machines. Nothing will ever write a heartbeat for it again.
        let (rec, _) = v.get_task(&task).unwrap();
        std::fs::remove_file(&rec.path).unwrap();
        assert!(v.task_state(&task).is_none());
        let later = chrono::Utc::now().timestamp() + DEAD_GRACE_SECS + 5;
        let note = check_bus(&v, &m, &task, later).expect("a vanished task is judged");
        assert!(note.contains("gone"), "{note}");
        assert_eq!(retries(&m.id), 1);
        assert_eq!(
            missions::get(&m.id).unwrap().unwrap().status,
            "queued",
            "one requeue, so the scheduler can start a fresh attempt"
        );
        let much_later = later + DEAD_GRACE_SECS + 5;
        let note = check_bus(&v, &m, &task, much_later).expect("still judged after requeue");
        assert!(note.contains("blocked"), "{note}");
        let after = missions::get(&m.id).unwrap().unwrap();
        assert_eq!(after.status, "blocked");
        assert!(after.review_note.unwrap().starts_with("Stuck:"));
        assert_eq!(retries(&m.id), 0, "history cleared");
        crate::store::set_test_db(None);
    }
}
