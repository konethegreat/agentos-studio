//! Recovery supervisor: dependency outages are recorded, probed while they last, and the work
//! that failed during one is retried once when it comes back.
//!
//! The GitHub sign-in hold used to be a deadlock. It lifts only on a successful gh call, and
//! while it is on nothing that calls gh starts or reviews, so a repaired sign-in was never
//! noticed: the fleet sat held until the owner happened to press Refresh. The supervisor probes
//! the sign-in on its own schedule instead. When an outage ends, every failed goal and every
//! standalone failed mission that failed inside the window gets one new attempt, once per
//! outage, and the report feed names the outage start and what was re-queued.

use rusqlite::Connection;
use serde::Serialize;

use crate::store;
use crate::vault::Vault;

pub const DEP_GITHUB: &str = "github";
pub const DEP_NETWORK: &str = "network";

/// While a GitHub outage lasts, probe the sign-in at most this often (seconds).
pub const PROBE_EVERY: i64 = 120;

fn outage_key(dep: &str) -> String {
    format!("recovery.outage.{dep}")
}

fn probe_key(dep: &str) -> String {
    format!("recovery.probe.{dep}")
}

fn retried_key(id: &str) -> String {
    format!("recovery.retried.{id}")
}

fn dep_label(dep: &str) -> &str {
    match dep {
        DEP_GITHUB => "GitHub",
        DEP_NETWORK => "the network",
        other => other,
    }
}

/// The label at the start of a sentence or a report title.
fn dep_title(dep: &str) -> &str {
    match dep {
        DEP_NETWORK => "Network",
        other => dep_label(other),
    }
}

fn when(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| format!("epoch {at}"))
}

/// The dependency signals a pass was given. Derived from the live state by [`step`], passed in
/// by tests so each disturbance class can be injected without touching the machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Signals {
    /// The GitHub sign-in is expired or revoked (kv flag, one notice stands).
    pub github: bool,
    /// The network is unreachable and no local model is pinned.
    pub network: bool,
}

/// The first failure of the current outage, if one is recorded.
pub fn outage_since(c: &Connection, dep: &str) -> Option<i64> {
    store::kv_get(c, &outage_key(dep))
        .ok()
        .flatten()
        .and_then(|s| s.trim().parse().ok())
}

fn last_probe(c: &Connection, dep: &str) -> i64 {
    store::kv_get(c, &probe_key(dep))
        .ok()
        .flatten()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

fn mark_probe(c: &Connection, dep: &str, at: i64) {
    let _ = store::kv_set(c, &probe_key(dep), &at.to_string());
}

fn clear_outage(c: &Connection, dep: &str) {
    let _ = store::kv_delete(c, &outage_key(dep));
    let _ = store::kv_delete(c, &probe_key(dep));
}

/// Record the start of an outage and write the one feed row that explains the hold. Later
/// failures keep the first time, like the sign-in notice. Returns true when this call recorded
/// it, so a caller can tell the transition from a repeat. Pure except for the store.
pub fn note_outage(c: &Connection, dep: &str, at: i64) -> bool {
    if outage_since(c, dep).is_some() {
        return false;
    }
    let _ = store::kv_set(c, &outage_key(dep), &at.to_string());
    let detail = match dep {
        DEP_GITHUB => format!(
            "The GitHub sign-in stopped working at {}. New work holds, nothing is lost. The supervisor probes the sign-in every {} minutes and retries the work that failed meanwhile, once, as soon as it is back.",
            when(at),
            PROBE_EVERY / 60
        ),
        _ => format!(
            "{} stopped working at {}. New work holds, nothing is lost, and it resumes when the dependency is back; the work that failed meanwhile is retried once then.",
            dep_label(dep),
            when(at)
        ),
    };
    let _ = crate::reports::record(
        c,
        "recovery.outage",
        "",
        &format!("{} is unavailable", dep_title(dep)),
        &detail,
        dep,
    );
    true
}

/// The outage marker a goal or mission was last retried for (`<dep>@<since>`). A retry under a
/// different outage does not count, so each outage buys exactly one attempt.
fn retried_marker(id: &str) -> Option<String> {
    store::open()
        .ok()
        .and_then(|c| store::kv_get(&c, &retried_key(id)).ok().flatten())
        .map(|s| s.trim().to_string())
}

fn mark_retried(c: &Connection, id: &str, marker: &str) {
    let _ = store::kv_set(c, &retried_key(id), marker);
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// True when this pass ran a sign-in probe.
    pub probed: bool,
    /// Dependencies that came back this pass, as `<dep> since <epoch>`.
    pub recovered: Vec<String>,
    /// Failed goals reopened by the replay.
    pub goals: Vec<String>,
    /// Missions queued again by the replay.
    pub missions: Vec<String>,
    pub error: Option<String>,
}

fn probe_github() -> bool {
    crate::github::auth_status()
        .map(|v| v.get("logged_in").and_then(serde_json::Value::as_bool) == Some(true))
        .unwrap_or(false)
}

/// One supervisor pass. Safe to call often: probes are rate-limited, replays happen once per
/// outage, and everything below the pause switch waits while the fleet is paused.
pub fn step(v: &Vault) -> Report {
    let Ok(c) = store::open() else {
        return Report {
            error: Some("the store is not open, so the recovery supervisor did nothing".into()),
            ..Default::default()
        };
    };
    let signals = Signals {
        github: crate::github::auth_broken_in(&c).is_some(),
        network: !crate::offline::network_usable(),
    };
    step_in(v, &c, signals, &probe_github)
}

/// The pass with its inputs explicit, so tests inject each disturbance class.
pub(crate) fn step_in(v: &Vault, c: &Connection, s: Signals, probe: &dyn Fn() -> bool) -> Report {
    let mut r = Report::default();
    if crate::pause::paused() {
        return r;
    }
    let now = store::now();

    if s.github {
        match outage_since(c, DEP_GITHUB) {
            None => {
                note_outage(c, DEP_GITHUB, now);
            }
            Some(since) => {
                if now - last_probe(c, DEP_GITHUB) >= PROBE_EVERY {
                    mark_probe(c, DEP_GITHUB, now);
                    r.probed = true;
                    if probe() {
                        crate::github::clear_auth_broken();
                        clear_outage(c, DEP_GITHUB);
                        r.recovered.push(format!("{DEP_GITHUB} since {since}"));
                        replay(v, c, DEP_GITHUB, since, &mut r);
                    }
                }
            }
        }
    } else if let Some(since) = outage_since(c, DEP_GITHUB) {
        // A working gh call cleared the flag: the outage is over.
        clear_outage(c, DEP_GITHUB);
        r.recovered.push(format!("{DEP_GITHUB} since {since}"));
        replay(v, c, DEP_GITHUB, since, &mut r);
    }

    if s.network {
        if outage_since(c, DEP_NETWORK).is_none() {
            note_outage(c, DEP_NETWORK, now);
        }
    } else if let Some(since) = outage_since(c, DEP_NETWORK) {
        clear_outage(c, DEP_NETWORK);
        r.recovered.push(format!("{DEP_NETWORK} since {since}"));
        replay(v, c, DEP_NETWORK, since, &mut r);
    }

    r
}

/// Re-queue what failed during one outage: failed goals whole (the same rule the Reopen click
/// uses, so a goal is never half opened), then standalone failed missions that belong to no
/// goal. Each goal and mission is retried once per outage.
fn replay(v: &Vault, c: &Connection, dep: &str, since: i64, r: &mut Report) {
    let marker = format!("{dep}@{since}");
    let budget = crate::reopen::budget();

    let mut failed_goals: Vec<String> = Vec::new();
    let mut goals = crate::goals::list(200).unwrap_or_default();
    goals.sort_by_key(|g| (g.updated_at, g.id.clone()));
    for g in &goals {
        if g.status != "failed" || g.updated_at < since {
            continue;
        }
        if retried_marker(&g.id).as_deref() == Some(marker.as_str()) {
            continue;
        }
        match crate::goals::missions_of(&g.id) {
            Ok(ms) if crate::reopen::hold_reason(&ms, budget.missions).is_none() => {
                failed_goals.push(g.id.clone())
            }
            Ok(_) => {}
            Err(e) => {
                r.error.get_or_insert(e.to_string());
            }
        }
    }
    for id in &failed_goals {
        let by = format!("the recovery supervisor, after {dep} came back");
        match crate::reopen::reopen_goal(v, id, &by) {
            Ok(ms) => {
                mark_retried(c, id, &marker);
                r.goals.push(id.clone());
                r.missions.extend(ms);
            }
            Err(e) => {
                r.error.get_or_insert(format!("{id}: {e:#}"));
            }
        }
    }

    let standalone: Vec<crate::missions::Mission> = crate::missions::list(300)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.status == "failed" && m.updated_at >= since)
        .filter(|m| crate::goals::goal_of(&m.id).is_none())
        .filter(|m| retried_marker(&m.id).as_deref() != Some(marker.as_str()))
        .collect();
    for m in standalone {
        let note = format!(
            "Requeued: it failed while {} was unavailable (since {}). {} is back, so it gets one new attempt.",
            dep_label(dep),
            when(since),
            dep_label(dep)
        );
        match crate::missions::reopen(&m.id, &note) {
            Ok(_) => {
                let _ = crate::missions::set_agent(&m.id, "auto");
                crate::goal_loop::clear_round(&m.id);
                crate::stuck::reset(&m.id);
                crate::review_agent::clear_auto(&m.id);
                let _ = crate::assign::set_urgent(&m.id, false);
                let _ = crate::escalation::delete_for_mission(
                    &m.id,
                    &["stuck", "destructive", "second_reject", "merge"],
                );
                mark_retried(c, &m.id, &marker);
                r.missions.push(m.id.clone());
            }
            Err(e) => {
                r.error.get_or_insert(format!("{}: {e:#}", m.id));
            }
        }
    }

    let detail = if r.goals.is_empty() && r.missions.is_empty() {
        format!(
            "{} was unavailable from {}. No failed work fell inside the window, so nothing was re-queued.",
            dep_label(dep),
            when(since)
        )
    } else {
        format!(
            "{} was unavailable from {}. Re-queued {} goal(s) and {} mission(s), each for one new attempt: {}.",
            dep_label(dep),
            when(since),
            r.goals.len(),
            r.missions.len(),
            r.missions.join(", ")
        )
    };
    let title = if r.goals.is_empty() && r.missions.is_empty() {
        format!("{} is back: nothing needed a retry", dep_title(dep))
    } else {
        format!(
            "{} is back: {} mission(s) queued again",
            dep_title(dep),
            r.missions.len()
        )
    };
    let _ = crate::reports::record(c, "recovery.replayed", "", &title, &detail, dep);
    let _ = crate::agent_log::record(&crate::agent_log::NewEvent {
        kind: "note",
        from_agent: "agentos-studio",
        summary: &format!("{title}. {detail}"),
        ..Default::default()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_db<T>(f: impl FnOnce() -> T) -> T {
        let d = tempfile::tempdir().unwrap();
        let _g = store::test_env_lock();
        store::set_test_db(Some(d.path().join("studio.db")));
        let out = f();
        store::set_test_db(None);
        out
    }

    fn reports_of(kind: &str) -> Vec<crate::reports::Report> {
        crate::reports::list(0, "", 50)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.kind == kind)
            .collect()
    }

    const HEALTHY: fn() -> bool = || true;
    const SICK: fn() -> bool = || false;
    const CALM: Signals = Signals {
        github: false,
        network: false,
    };

    #[test]
    fn an_outage_is_recorded_once_and_keeps_its_first_time() {
        with_db(|| {
            let c = store::open().unwrap();
            assert!(note_outage(&c, DEP_GITHUB, 1_000));
            assert!(
                !note_outage(&c, DEP_GITHUB, 1_500),
                "a repeat keeps the start"
            );
            assert_eq!(outage_since(&c, DEP_GITHUB), Some(1_000));
            assert_eq!(reports_of("recovery.outage").len(), 1);
            clear_outage(&c, DEP_GITHUB);
            assert_eq!(outage_since(&c, DEP_GITHUB), None);
        })
    }

    #[test]
    fn a_successful_probe_lifts_the_github_hold_and_counts_as_recovery() {
        with_db(|| {
            let d = tempfile::tempdir().unwrap();
            let v = Vault::new(d.path());
            let c = store::open().unwrap();
            let now = store::now();
            store::kv_set(&c, crate::github::AUTH_BROKEN_KEY, &(now - 600).to_string()).unwrap();
            note_outage(&c, DEP_GITHUB, now - 600);

            let r = step_in(
                &v,
                &c,
                Signals {
                    github: true,
                    network: false,
                },
                &HEALTHY,
            );
            assert!(r.probed, "the probe ran");
            assert_eq!(
                r.recovered,
                vec![format!("{DEP_GITHUB} since {}", now - 600)]
            );
            assert_eq!(outage_since(&c, DEP_GITHUB), None);
            assert!(
                crate::github::auth_broken_in(&c).is_none(),
                "the hold is lifted"
            );
            assert_eq!(reports_of("recovery.replayed").len(), 1);
        })
    }

    #[test]
    fn a_failing_probe_keeps_the_hold_and_waits_for_its_next_turn() {
        with_db(|| {
            let d = tempfile::tempdir().unwrap();
            let v = Vault::new(d.path());
            let c = store::open().unwrap();
            let now = store::now();
            store::kv_set(&c, crate::github::AUTH_BROKEN_KEY, &(now - 600).to_string()).unwrap();
            note_outage(&c, DEP_GITHUB, now - 600);

            let signals = Signals {
                github: true,
                network: false,
            };
            let r = step_in(&v, &c, signals, &SICK);
            assert!(r.probed);
            assert!(r.recovered.is_empty());
            assert_eq!(outage_since(&c, DEP_GITHUB), Some(now - 600));
            assert!(crate::github::auth_broken_in(&c).is_some());

            let again = step_in(&v, &c, signals, &HEALTHY);
            assert!(!again.probed, "the probe interval is respected: {again:?}");
            assert!(again.recovered.is_empty());
        })
    }

    fn failed_mission(repo: &str) -> crate::missions::Mission {
        let m = crate::missions::create(
            repo,
            "do it",
            "done",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        crate::missions::cancel(&m.id, "Stopped: the dependency was down").unwrap()
    }

    fn failed_goal(repo: &str) -> (crate::goals::Goal, crate::missions::Mission) {
        let g = crate::goals::create(&crate::goals::NewGoal {
            outcome: "Finish".into(),
            repos: vec![repo.into()],
            checks: vec![crate::goals::Check {
                kind: "command".into(),
                target: "npm test".into(),
                repo: None,
            }],
            budget_usd: 0.0,
            deadline: None,
            autonomy: Some("ask".into()),
        })
        .unwrap();
        let m = crate::missions::create(
            repo,
            &g.id,
            "done",
            "implementer",
            "claude-code",
            "",
            "",
            0.0,
        )
        .unwrap();
        crate::goals::attach(&g.id, &m.id).unwrap();
        let g = crate::goals::set_status(&g.id, &["planning"], "running", "start").unwrap();
        crate::missions::cancel(&m.id, "Stopped: the dependency was down").unwrap();
        let g = crate::goals::set_status(
            &g.id,
            &["running"],
            "failed",
            "Stopped: the dependency was down",
        )
        .unwrap();
        (g, m)
    }

    #[test]
    fn work_that_failed_during_an_outage_is_retried_once_when_it_comes_back() {
        with_db(|| {
            let d = tempfile::tempdir().unwrap();
            let v = Vault::new(d.path());
            let c = store::open().unwrap();
            let (g, gm) = failed_goal("agentos-sandbox-1");
            let solo = failed_mission("agentos-sandbox-2");
            let since = store::now() - 300;
            note_outage(&c, DEP_GITHUB, since);

            // The outage lasts: nothing moves.
            let during = step_in(
                &v,
                &c,
                Signals {
                    github: true,
                    network: false,
                },
                &SICK,
            );
            assert!(during.goals.is_empty() && during.missions.is_empty());
            assert_eq!(
                crate::missions::get(&gm.id).unwrap().unwrap().status,
                "failed"
            );

            // The sign-in is repaired and the flag is cleared outside the supervisor: the
            // recorded outage drives the replay.
            let after = step_in(&v, &c, CALM, &SICK);
            assert_eq!(after.goals, vec![g.id.clone()]);
            assert!(after.missions.contains(&gm.id) && after.missions.contains(&solo.id));
            assert_eq!(crate::goals::get(&g.id).unwrap().unwrap().status, "running");
            assert_eq!(
                crate::missions::get(&gm.id).unwrap().unwrap().status,
                "queued"
            );
            assert_eq!(
                crate::missions::get(&solo.id).unwrap().unwrap().status,
                "queued"
            );
            assert_eq!(
                crate::missions::get(&solo.id).unwrap().unwrap().agent,
                "auto"
            );
            let note = crate::missions::get(&solo.id)
                .unwrap()
                .unwrap()
                .review_note
                .unwrap_or_default();
            assert!(note.contains("GitHub was unavailable"), "{note}");
            assert!(outage_since(&c, DEP_GITHUB).is_none());

            // A second pass in the same calm state does nothing: no chase after its own tail.
            let again = step_in(&v, &c, CALM, &SICK);
            assert!(again.goals.is_empty() && again.missions.is_empty());

            // A new outage with its own start gets its own single retry.
            crate::missions::cancel(&solo.id, "failed again").unwrap();
            let since2 = crate::missions::get(&solo.id)
                .unwrap()
                .unwrap()
                .updated_at;
            note_outage(&c, DEP_GITHUB, since2);
            let next = step_in(&v, &c, CALM, &SICK);
            assert_eq!(next.missions, vec![solo.id.clone()]);
        })
    }

    #[test]
    fn a_goal_whose_failed_missions_exceed_the_pass_budget_is_left_for_the_owner() {
        with_db(|| {
            let d = tempfile::tempdir().unwrap();
            let v = Vault::new(d.path());
            let c = store::open().unwrap();
            let (g, _) = failed_goal("agentos-sandbox-1");
            for _ in 0..7 {
                let m = crate::missions::create(
                    "agentos-sandbox-1",
                    &g.id,
                    "done",
                    "implementer",
                    "claude-code",
                    "",
                    "",
                    0.0,
                )
                .unwrap();
                crate::goals::attach(&g.id, &m.id).unwrap();
                crate::missions::cancel(&m.id, "Stopped").unwrap();
            }
            crate::goals::set_note(&g.id, "Stopped: the dependency was down").unwrap();
            note_outage(&c, DEP_GITHUB, store::now() - 300);

            let r = step_in(&v, &c, CALM, &SICK);
            assert!(r.goals.is_empty(), "{r:?}");
            assert_eq!(crate::goals::get(&g.id).unwrap().unwrap().status, "failed");
        })
    }

    #[test]
    fn the_network_coming_back_replays_work_that_failed_offline() {
        with_db(|| {
            let d = tempfile::tempdir().unwrap();
            let v = Vault::new(d.path());
            let c = store::open().unwrap();
            let solo = failed_mission("agentos-sandbox-3");
            let since = store::now() - 60;
            note_outage(&c, DEP_NETWORK, since);

            let down = step_in(
                &v,
                &c,
                Signals {
                    github: false,
                    network: true,
                },
                &SICK,
            );
            assert!(down.missions.is_empty());

            let up = step_in(&v, &c, CALM, &SICK);
            assert_eq!(up.recovered, vec![format!("{DEP_NETWORK} since {since}")]);
            assert_eq!(up.missions, vec![solo.id.clone()]);
            assert_eq!(
                crate::missions::get(&solo.id).unwrap().unwrap().status,
                "queued"
            );
        })
    }

    #[test]
    fn nothing_recorded_and_nothing_down_is_a_silent_pass() {
        with_db(|| {
            let d = tempfile::tempdir().unwrap();
            let v = Vault::new(d.path());
            let c = store::open().unwrap();
            let r = step_in(&v, &c, CALM, &SICK);
            assert!(!r.probed && r.recovered.is_empty() && r.missions.is_empty());
            assert!(reports_of("recovery.outage").is_empty());
            assert!(reports_of("recovery.replayed").is_empty());
        })
    }
}
