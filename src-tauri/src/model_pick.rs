//! Deterministic Antigravity model choice.
//!
//! No model call picks a model. `choose` ranks the live catalog for an agent, role and task:
//! measured outcomes for the same role win once a model has enough decided missions, families that
//! are out of quota headroom are skipped, and otherwise the static strength hint decides.

use anyhow::Result;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::agents::Quota;
use crate::missions::Mission;
use crate::model_catalog::ModelInfo;
use crate::store;

/// Decided missions a model needs for this role before its measured record overrides static hints.
pub const MIN_MODEL_EVIDENCE: usize = 3;
/// Only outcomes this recent count, matching the router's window.
pub const WINDOW_DAYS: i64 = 60;
/// A measured model must at least reach neutral (50 on the router scale) to be picked.
const MIN_MEASURED_SCORE: f64 = 50.0;
/// Bonus for orchestrator models when the role or task is about planning and decomposition.
const PLANNING_BONUS: u8 = 8;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub strength: u8,
    /// `measured` when the pick rests on decided missions for this role, else `static`.
    pub source: String,
    pub attempts: usize,
    pub approvals: usize,
    pub reason: String,
}

/// Headroom left in one quota group, or `None` when the reading has no window for it. The tightest
/// window decides, matching how a quota reading summarises an agent. Pure.
pub fn group_headroom(quota: &Quota, group: &str) -> Option<f64> {
    let prefix = match group {
        "Gemini" => "gemini",
        "Claude and GPT" => "claude",
        _ => return None,
    };
    let mut tightest: Option<f64> = None;
    for w in &quota.windows {
        if w.label.trim().to_ascii_lowercase().starts_with(prefix) {
            let left = (100.0 - w.used_percent).clamp(0.0, 100.0);
            tightest = Some(match tightest {
                Some(cur) => cur.min(left),
                None => left,
            });
        }
    }
    tightest
}

fn planning_work(role: &str, task: &str) -> bool {
    const KEYS: [&str; 8] = [
        "plan",
        "architect",
        "design",
        "decompos",
        "council",
        "research",
        "investigate",
        "root cause",
    ];
    let text = format!(
        "{} {}",
        role.to_ascii_lowercase(),
        task.to_ascii_lowercase()
    );
    KEYS.iter().any(|k| text.contains(k))
}

fn static_score(m: &ModelInfo, planning: bool) -> u8 {
    let bonus = if planning && m.tier == "orchestrator" {
        PLANNING_BONUS
    } else {
        0
    };
    (m.strength as u16 + bonus as u16).min(100) as u8
}

fn decided_in_window(m: &Mission, agent: &str, role: &str, since: i64) -> bool {
    m.agent == agent
        && m.role == role
        && (m.status == "done" || m.review_verdict.is_some())
        && m.updated_at >= since
}

/// Choose the best model from `models` for `agent`, `role` and `task`. `quota` skips families out
/// of headroom; `history` supplies measured outcomes per model for the role and `scores` supplies
/// the recorded per-model scorecard when the history has too few decided missions; `now` bounds
/// the window. Pure and deterministic. `None` when there is no catalog or every family exhausted.
#[allow(clippy::too_many_arguments)]
pub fn choose(
    agent: &str,
    role: &str,
    task: &str,
    models: &[ModelInfo],
    quota: Option<&Quota>,
    history: &[Mission],
    scores: &[ModelScore],
    now: i64,
) -> Option<Choice> {
    if models.is_empty() {
        return None;
    }
    let mut skipped: Vec<&str> = Vec::new();
    let mut open: Vec<&ModelInfo> = Vec::new();
    for m in models {
        let left = quota.and_then(|q| group_headroom(q, &m.quota_group));
        if left.is_some_and(|l| l < crate::agents::LOW_HEADROOM_PCT) {
            if !skipped.contains(&m.quota_group.as_str()) {
                skipped.push(&m.quota_group);
            }
        } else {
            open.push(m);
        }
    }
    if open.is_empty() {
        return None;
    }
    let skipped_note = if skipped.is_empty() {
        String::new()
    } else {
        format!("; skipped exhausted {}", skipped.join(" and "))
    };

    let since = now - WINDOW_DAYS * 86_400;
    let mut measured: Vec<(&ModelInfo, usize, usize, f64, bool)> = Vec::new();
    for m in &open {
        let mut attempts = 0usize;
        let mut approvals = 0usize;
        for h in history {
            if decided_in_window(h, agent, role, since) && h.model.trim() == m.id {
                attempts += 1;
                if h.review_verdict.as_deref() == Some("approve") {
                    approvals += 1;
                }
            }
        }
        let mut from_scores = false;
        if attempts < MIN_MODEL_EVIDENCE {
            if let Some(s) = scores.iter().find(|s| s.model == m.id) {
                let total = (s.approvals + s.rejections) as usize;
                if total >= MIN_MODEL_EVIDENCE {
                    attempts = total;
                    approvals = s.approvals as usize;
                    from_scores = true;
                }
            }
        }
        if attempts >= MIN_MODEL_EVIDENCE {
            let score = crate::router::score(approvals, attempts, 0.0);
            if score >= MIN_MEASURED_SCORE {
                measured.push((m, attempts, approvals, score, from_scores));
            }
        }
    }
    if let Some((m, attempts, approvals, score, from_scores)) =
        measured.into_iter().max_by(|a, b| {
            a.3.total_cmp(&b.3)
                .then_with(|| a.0.strength.cmp(&b.0.strength))
                .then_with(|| a.0.id.cmp(&b.0.id))
        })
    {
        let basis = if from_scores {
            "across missions".to_string()
        } else {
            format!("for {role}")
        };
        return Some(Choice {
            id: m.id.clone(),
            label: m.label.clone(),
            strength: m.strength,
            source: "measured".into(),
            attempts,
            approvals,
            reason: format!("measured {approvals}/{attempts} approved {basis} (score {score:.0}): {}{skipped_note}", m.label),
        });
    }

    let planning = planning_work(role, task);
    let best = open.into_iter().max_by(|a, b| {
        static_score(a, planning)
            .cmp(&static_score(b, planning))
            .then_with(|| a.id.cmp(&b.id))
    })?;
    let score = static_score(best, planning);
    let why = if planning && best.tier == "orchestrator" {
        "orchestrator for planning work"
    } else {
        "strongest static hint"
    };
    Some(Choice {
        id: best.id.clone(),
        label: best.label.clone(),
        strength: score,
        source: "static".into(),
        attempts: 0,
        approvals: 0,
        reason: format!("{why}: {} {score}/100 for {role}{skipped_note}", best.label),
    })
}

pub const MODEL_KEY_PREFIX: &str = "mission.model.";

/// Source and reason of a model Studio picked for a mission, stored at kv `mission.model.<id>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecordedChoice {
    pub model: String,
    pub label: String,
    pub source: String,
    pub reason: String,
    pub strength: u8,
    pub attempts: usize,
    pub approvals: usize,
    pub at: i64,
}

pub fn model_choice_key(mission_id: &str) -> String {
    format!("{MODEL_KEY_PREFIX}{mission_id}")
}

pub fn recorded_choice_in(c: &Connection, mission_id: &str) -> Option<RecordedChoice> {
    let raw = store::kv_get(c, &model_choice_key(mission_id))
        .ok()
        .flatten()?;
    serde_json::from_str(&raw).ok()
}

/// Store the pick in `missions.model` and its source and reason in kv `mission.model.<id>`.
pub fn record_choice_in(
    c: &Connection,
    mission_id: &str,
    choice: &Choice,
    at: i64,
) -> Result<RecordedChoice> {
    c.execute(
        "UPDATE missions SET model = ?1, updated_at = ?2 WHERE id = ?3",
        params![choice.id, at, mission_id],
    )?;
    let rec = RecordedChoice {
        model: choice.id.clone(),
        label: choice.label.clone(),
        source: choice.source.clone(),
        reason: choice.reason.clone(),
        strength: choice.strength,
        attempts: choice.attempts,
        approvals: choice.approvals,
        at,
    };
    store::kv_set(
        c,
        &model_choice_key(mission_id),
        &serde_json::to_string(&rec)?,
    )?;
    Ok(rec)
}

/// Pick and persist a model for an Antigravity mission that names none. An explicit model or any
/// other agent leaves the mission untouched. Pure over the supplied catalog, quota and history.
pub fn resolve_for_mission_in(
    c: &Connection,
    m: &mut Mission,
    models: &[ModelInfo],
    quota: Option<&Quota>,
    history: &[Mission],
    now: i64,
) -> Option<Choice> {
    if !m.model.trim().is_empty() || !m.agent.trim().eq_ignore_ascii_case("antigravity") {
        return None;
    }
    let task = format!("{} {}", m.goal, m.acceptance);
    let scores = recorded_scores_in(c);
    let choice = choose(
        &m.agent, &m.role, &task, models, quota, history, &scores, now,
    )?;
    if record_choice_in(c, &m.id, &choice, now).is_err() {
        return None;
    }
    m.model = choice.id.clone();
    Some(choice)
}

/// Recorded picks for a set of missions, from kv `mission.model.<id>`. Live store only.
pub fn choices(ids: &[String]) -> std::collections::BTreeMap<String, RecordedChoice> {
    let Ok(c) = store::open() else {
        return Default::default();
    };
    ids.iter()
        .filter_map(|id| recorded_choice_in(&c, id).map(|r| (id.clone(), r)))
        .collect()
}

/// Live hook called by `missions::start`: reads the Antigravity catalog, cached quota and mission
/// history, then applies `resolve_for_mission_in`. Skipped under unit tests and when `agy` is not
/// installed or lists nothing, so the global default stays in place.
pub fn apply_live(m: &mut Mission) -> Option<Choice> {
    if cfg!(test)
        || !m.agent.trim().eq_ignore_ascii_case("antigravity")
        || !m.model.trim().is_empty()
    {
        return None;
    }
    let list = crate::bus::agy_models();
    if list.is_empty() {
        return None;
    }
    let models: Vec<ModelInfo> = list
        .iter()
        .map(|(id, label)| crate::model_catalog::classify(id, label))
        .collect();
    let quota = crate::antigravity_usage::cached(false);
    let history = crate::missions::list(500).ok()?;
    let c = store::open().ok()?;
    resolve_for_mission_in(&c, m, &models, quota.as_ref(), &history, store::now())
}

pub const SCORE_PREFIX: &str = "model.score.";

/// Decided outcomes for one Antigravity model across missions, stored at kv `model.score.<model>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelScore {
    pub model: String,
    pub approvals: u32,
    pub rejections: u32,
}

impl ModelScore {
    /// Approvals minus rejections: an approval moves the score up, a rejection moves it down.
    pub fn score(&self) -> i64 {
        i64::from(self.approvals) - i64::from(self.rejections)
    }
}

pub fn score_key(model: &str) -> String {
    format!("{SCORE_PREFIX}{}", model.trim())
}

pub fn recorded_score_in(c: &Connection, model: &str) -> Option<ModelScore> {
    let raw = store::kv_get(c, &score_key(model)).ok().flatten()?;
    serde_json::from_str(&raw).ok()
}

/// Every recorded per-model score, from the kv keys under `model.score.`.
pub fn recorded_scores_in(c: &Connection) -> Vec<ModelScore> {
    let Ok(mut st) = c.prepare("SELECT value FROM kv WHERE key LIKE 'model.score.%'") else {
        return Vec::new();
    };
    let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.filter_map(|r| r.ok())
        .filter_map(|raw| serde_json::from_str(&raw).ok())
        .collect()
}

/// Record a review verdict against the mission's Antigravity model at kv `model.score.<model>`.
/// Missions without a model or run by another agent record nothing.
pub fn settle_score_in(c: &Connection, m: &Mission, approved: bool) -> Result<Option<ModelScore>> {
    let model = m.model.trim();
    if model.is_empty() || !m.agent.trim().eq_ignore_ascii_case("antigravity") {
        return Ok(None);
    }
    let mut s = recorded_score_in(c, model).unwrap_or(ModelScore {
        model: model.to_string(),
        approvals: 0,
        rejections: 0,
    });
    if approved {
        s.approvals += 1;
    } else {
        s.rejections += 1;
    }
    store::kv_set(c, &score_key(model), &serde_json::to_string(&s)?)?;
    Ok(Some(s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Window;
    use crate::model_catalog::catalog;

    const LIVE: &str = "Fetching available models...\n\
gemini-4-neon-high\tGemini Neon (High)\n\
gemini-4-neon-xhigh\tGemini Neon (XHigh)\n\
gemini-4-neon-medium\tGemini Neon (Medium)\n\
gemini-4-neon-low\tGemini Neon (Low)\n\
gemini-4-carbon-medium\tGemini Carbon (Medium)\n\
gemini-4-carbon-high\tGemini Carbon (High)\n\
gemini-4-carbon-low\tGemini Carbon (Low)\n\
gemini-helium-high\tGemini Helium (High)\n\
gemini-helium-xhigh\tGemini Helium (XHigh)\n\
gemini-helium-medium\tGemini Helium (Medium)\n\
gemini-helium-low\tGemini Helium (Low)\n\
gemini-4-hydrogen-high\tGemini Hydrogen (High)\n\
gemini-4-hydrogen-xhigh\tGemini Hydrogen (XHigh)\n\
gemini-4-hydrogen-medium\tGemini Hydrogen (Medium)\n\
gemini-4-hydrogen-low\tGemini Hydrogen (Low)\n\
gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n\
gemini-pro-orchestrator\tOrchestrator (Carbon)\n\
claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n\
claude-opus-5-5-medium\tClaude Opus 5.5 (Medium)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n\
claude-sonnet-5-5-low\tClaude Sonnet 5.5 (Low)\n\
claude-sonnet-5-5-medium\tClaude Sonnet 5.5 (Medium)\n\
claude-sonnet-5-5-high\tClaude Sonnet 5.5 (High)\n";

    const NOW: i64 = 1_800_000_000;

    fn quota(gemini_used: f64, claude_used: f64) -> Quota {
        Quota {
            source: "agy usage".into(),
            windows: vec![
                Window {
                    label: "Gemini weekly".into(),
                    used_percent: gemini_used,
                    resets_at: None,
                },
                Window {
                    label: "Gemini 5h".into(),
                    used_percent: 0.0,
                    resets_at: None,
                },
                Window {
                    label: "Claude and GPT weekly".into(),
                    used_percent: claude_used,
                    resets_at: None,
                },
                Window {
                    label: "Claude and GPT 5h".into(),
                    used_percent: 0.0,
                    resets_at: None,
                },
            ],
            ..Default::default()
        }
    }

    fn mission(id: &str, model: &str, verdict: Option<&str>) -> Mission {
        Mission {
            id: id.into(),
            repo: "sandbox".into(),
            goal: "g".into(),
            acceptance: "".into(),
            role: "implementer".into(),
            agent: "antigravity".into(),
            status: if verdict.is_some() {
                "done".into()
            } else {
                "failed".into()
            },
            provider: "antigravity-oauth".into(),
            model: model.into(),
            budget_usd: 0.0,
            spent_usd: 0.0,
            task_id: None,
            reviewer: None,
            review_verdict: verdict.map(str::to_string),
            pr_url: None,
            review_note: None,
            created_at: NOW - 3600,
            updated_at: NOW - 1800,
            verify: None,
        }
    }

    #[test]
    fn static_hints_pick_the_strongest_model_and_planning_favours_orchestrator() {
        let models = catalog(LIVE);
        let c = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &[],
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(c.id, "claude-opus-5-5-high");
        assert_eq!(c.source, "static");
        assert_eq!(c.strength, 94);
        let p = choose(
            "antigravity",
            "planner",
            "plan the migration and design the architecture",
            &models,
            None,
            &[],
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(p.id, "gemini-pro-orchestrator-neon");
        assert_eq!(p.source, "static");
        assert!(p.reason.contains("orchestrator") || p.reason.contains("plan"));
    }

    #[test]
    fn low_quota_window_avoids_the_exhausted_family() {
        let models = catalog(LIVE);
        let q = quota(10.0, 96.0);
        assert_eq!(group_headroom(&q, "Claude and GPT"), Some(4.0));
        assert_eq!(group_headroom(&q, "Gemini"), Some(90.0));
        let c = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            Some(&q),
            &[],
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(
            c.id, "gemini-4-neon-xhigh",
            "Claude family exhausted, Gemini open"
        );
        assert!(c.reason.contains("Claude and GPT"), "{}", c.reason);
        let gemini_out = quota(95.0, 10.0);
        let c2 = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            Some(&gemini_out),
            &[],
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(c2.id, "claude-opus-5-5-high");
        let both_out = quota(95.0, 95.0);
        assert!(choose(
            "antigravity",
            "implementer",
            "x",
            &models,
            Some(&both_out),
            &[],
            &[],
            NOW
        )
        .is_none());
        assert!(choose("antigravity", "implementer", "x", &[], None, &[], &[], NOW).is_none());
    }

    #[test]
    fn evidence_above_the_threshold_overrides_static_strength() {
        let models = catalog(LIVE);
        let history = vec![
            mission("M-1", "gemini-4-carbon-high", Some("approve")),
            mission("M-2", "gemini-4-carbon-high", Some("approve")),
            mission("M-3", "gemini-4-carbon-high", Some("approve")),
        ];
        let c = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &history,
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(c.id, "gemini-4-carbon-high");
        assert_eq!(c.source, "measured");
        assert_eq!(c.attempts, 3);
        assert_eq!(c.approvals, 3);
        assert!(c.reason.contains("3/3"), "{}", c.reason);
    }

    #[test]
    fn evidence_below_the_threshold_or_a_poor_record_is_ignored() {
        let models = catalog(LIVE);
        let two = vec![
            mission("M-1", "gemini-4-carbon-high", Some("approve")),
            mission("M-2", "gemini-4-carbon-high", Some("approve")),
        ];
        let c = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &two,
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(c.id, "claude-opus-5-5-high");
        assert_eq!(c.source, "static");
        let rejected = vec![
            mission("M-1", "gemini-4-carbon-high", Some("reject")),
            mission("M-2", "gemini-4-carbon-high", Some("reject")),
            mission("M-3", "gemini-4-carbon-high", Some("reject")),
        ];
        let c2 = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &rejected,
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(
            c2.id, "claude-opus-5-5-high",
            "0/3 is not a record worth keeping"
        );
        assert_eq!(c2.source, "static");
    }

    #[test]
    fn history_for_other_roles_agents_or_outside_the_window_does_not_count() {
        let models = catalog(LIVE);
        let mut old = mission("M-1", "gemini-4-carbon-high", Some("approve"));
        old.updated_at = NOW - (WINDOW_DAYS + 1) * 86_400;
        let mut other_role = mission("M-2", "gemini-4-carbon-low", Some("approve"));
        other_role.role = "reviewer".into();
        let mut other_agent = mission("M-3", "gemini-4-carbon-medium", Some("approve"));
        other_agent.agent = "hermes".into();
        let history = vec![
            old,
            other_role,
            other_agent,
            mission("M-4", "gemini-4-carbon-high", Some("approve")),
            mission("M-5", "gemini-4-carbon-high", Some("approve")),
        ];
        let c = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &history,
            &[],
            NOW,
        )
        .expect("a pick");
        assert_eq!(c.id, "claude-opus-5-5-high");
        assert_eq!(c.source, "static");
    }

    fn fake_mission(id: &str, agent: &str, model: &str) -> Mission {
        Mission {
            id: id.into(),
            repo: "sandbox".into(),
            goal: "add a feature".into(),
            acceptance: "tests pass".into(),
            role: "implementer".into(),
            agent: agent.into(),
            status: "queued".into(),
            provider: "antigravity-oauth".into(),
            model: model.into(),
            budget_usd: 0.0,
            spent_usd: 0.0,
            task_id: None,
            reviewer: None,
            review_verdict: None,
            pr_url: None,
            review_note: None,
            created_at: NOW - 60,
            updated_at: NOW - 60,
            verify: None,
        }
    }

    fn seed(c: &rusqlite::Connection, m: &Mission) {
        c.execute(
            "INSERT INTO missions (id, repo, goal, acceptance, role, agent, status, provider, model, budget_usd, spent_usd, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            rusqlite::params![
                m.id,
                m.repo,
                m.goal,
                m.acceptance,
                m.role,
                m.agent,
                m.status,
                m.provider,
                m.model,
                m.budget_usd,
                m.spent_usd,
                m.created_at,
                m.updated_at
            ],
        )
        .unwrap();
    }

    fn stored_model(c: &rusqlite::Connection, id: &str) -> String {
        c.query_row("SELECT model FROM missions WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
    }

    #[test]
    fn an_empty_model_gets_the_pick_stored_on_the_mission() {
        let c = crate::store::test_conn();
        let models = catalog(LIVE);
        let mut m = fake_mission("M-901", "antigravity", "");
        seed(&c, &m);
        let choice = resolve_for_mission_in(&c, &mut m, &models, None, &[], NOW).expect("pick");
        assert_eq!(choice.id, "claude-opus-5-5-high");
        assert_eq!(m.model, "claude-opus-5-5-high");
        assert_eq!(stored_model(&c, "M-901"), "claude-opus-5-5-high");
        let rec = recorded_choice_in(&c, "M-901").expect("recorded");
        assert_eq!(rec.model, "claude-opus-5-5-high");
        assert_eq!(rec.source, "static");
        assert!(rec.reason.contains("static"));
        assert_eq!(rec.at, NOW);

        let mut m2 = fake_mission("M-902", "antigravity", "");
        seed(&c, &m2);
        let q = quota(10.0, 96.0);
        let choice2 =
            resolve_for_mission_in(&c, &mut m2, &models, Some(&q), &[], NOW).expect("pick");
        assert_eq!(choice2.id, "gemini-4-neon-xhigh");
        assert_eq!(stored_model(&c, "M-902"), "gemini-4-neon-xhigh");
        let rec2 = recorded_choice_in(&c, "M-902").unwrap();
        assert!(rec2.reason.contains("Claude and GPT"), "{}", rec2.reason);
    }

    #[test]
    fn explicit_choice_always_wins_and_other_agents_are_left_alone() {
        let c = crate::store::test_conn();
        let models = catalog(LIVE);
        let mut explicit = fake_mission("M-903", "antigravity", "gemini-4-neon-low");
        seed(&c, &explicit);
        assert!(resolve_for_mission_in(&c, &mut explicit, &models, None, &[], NOW).is_none());
        assert_eq!(explicit.model, "gemini-4-neon-low");
        assert_eq!(stored_model(&c, "M-903"), "gemini-4-neon-low");
        assert!(recorded_choice_in(&c, "M-903").is_none());

        let mut hermes = fake_mission("M-904", "hermes", "");
        seed(&c, &hermes);
        assert!(resolve_for_mission_in(&c, &mut hermes, &models, None, &[], NOW).is_none());
        assert_eq!(hermes.model, "");
        assert!(recorded_choice_in(&c, "M-904").is_none());
    }
    #[test]
    fn a_merged_mission_scores_and_a_rejected_one_scores_down() {
        let c = crate::store::test_conn();
        let merged = fake_mission("M-911", "antigravity", "gemini-4-neon-high");
        let first = settle_score_in(&c, &merged, true).unwrap().expect("scored");
        assert_eq!((first.approvals, first.rejections), (1, 0));
        assert_eq!(first.score(), 1);
        let rejected = fake_mission("M-912", "antigravity", "gemini-4-neon-high");
        let second = settle_score_in(&c, &rejected, false)
            .unwrap()
            .expect("scored");
        assert_eq!((second.approvals, second.rejections), (1, 1));
        assert!(second.score() < first.score());
        assert_eq!(
            recorded_score_in(&c, "gemini-4-neon-high"),
            Some(second.clone())
        );
        assert_eq!(
            score_key("gemini-4-neon-high"),
            "model.score.gemini-4-neon-high"
        );

        let hermes = fake_mission("M-913", "hermes", "claude-opus-5-5-high");
        assert!(settle_score_in(&c, &hermes, true).unwrap().is_none());
        let blank = fake_mission("M-914", "antigravity", "");
        assert!(settle_score_in(&c, &blank, true).unwrap().is_none());
        assert!(recorded_score_in(&c, "claude-opus-5-5-high").is_none());
    }
    #[test]
    fn a_recorded_scorecard_counts_when_history_is_missing() {
        let models = catalog(LIVE);
        let card = |approvals, rejections| {
            vec![ModelScore {
                model: "gemini-4-carbon-high".into(),
                approvals,
                rejections,
            }]
        };
        let c = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &[],
            &card(3, 0),
            NOW,
        )
        .expect("a pick");
        assert_eq!(c.id, "gemini-4-carbon-high");
        assert_eq!(c.source, "measured");
        assert!(c.reason.contains("across missions"), "{}", c.reason);

        let poor = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &[],
            &card(0, 3),
            NOW,
        )
        .expect("a pick");
        assert_eq!(poor.id, "claude-opus-5-5-high");
        assert_eq!(poor.source, "static");

        let thin = choose(
            "antigravity",
            "implementer",
            "add a feature",
            &models,
            None,
            &[],
            &card(2, 0),
            NOW,
        )
        .expect("a pick");
        assert_eq!(thin.source, "static");
    }
}
