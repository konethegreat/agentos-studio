//! Session auto-archive: repository chats that stacked up go to the archive after an idle
//! window, so a repository's folder keeps its newest conversations visible. The orchestrator
//! decides once an hour: a chat is archived only when it is filed by its working directory in
//! a repository folder, has been idle for the configured hours, is not pinned, was never
//! placed by hand, and is not the newest few chats of that repository. Archiving flips the
//! Studio flag only; the conversation is not touched and Unarchive restores it.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use rusqlite::Connection;
use serde::Serialize;

use crate::org::{self, HermesProject, PlacedChat};
use crate::store;

pub const ENABLED_KEY: &str = "orchestrator.archive.enabled";
pub const IDLE_HOURS_KEY: &str = "orchestrator.archive.idle_hours";
pub const KEEP_KEY: &str = "orchestrator.archive.keep_per_repo";
const LAST_RUN_KEY: &str = "orchestrator.archive.last_run";

pub const DEFAULT_IDLE_HOURS: u32 = 72;
pub const DEFAULT_KEEP: usize = 3;
pub const MIN_IDLE_HOURS: u32 = 1;
pub const MAX_IDLE_HOURS: u32 = 24 * 365;
pub const MIN_KEEP: usize = 1;
pub const MAX_KEEP: usize = 50;
/// Sweeping lists up to a thousand sessions; once an hour keeps that cost off the minute pass.
pub const SWEEP_SECS: i64 = 3_600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub idle_hours: u32,
    pub keep_per_repo: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            idle_hours: DEFAULT_IDLE_HOURS,
            keep_per_repo: DEFAULT_KEEP,
        }
    }
}

impl Settings {
    pub fn normalized(self) -> Settings {
        Settings {
            enabled: self.enabled,
            idle_hours: self.idle_hours.clamp(MIN_IDLE_HOURS, MAX_IDLE_HOURS),
            keep_per_repo: self.keep_per_repo.clamp(MIN_KEEP, MAX_KEEP),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    pub repo: String,
    pub title: String,
    pub idle_hours: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Plan {
    pub archive: Vec<Candidate>,
}

#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
pub struct Applied {
    pub archived: Vec<String>,
    pub failed: Vec<String>,
}

fn kv_u32(c: &Connection, key: &str, default: u32) -> u32 {
    store::kv_get(c, key)
        .ok()
        .flatten()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

pub fn settings() -> Result<Settings> {
    let c = store::open()?;
    Ok(Settings {
        enabled: store::kv_get(&c, ENABLED_KEY)?
            .map(|v| v.trim() != "0")
            .unwrap_or(true),
        idle_hours: kv_u32(&c, IDLE_HOURS_KEY, DEFAULT_IDLE_HOURS),
        keep_per_repo: kv_u32(&c, KEEP_KEY, DEFAULT_KEEP as u32) as usize,
    }
    .normalized())
}

pub fn set(enabled: bool, idle_hours: u32, keep_per_repo: usize) {
    let s = Settings {
        enabled,
        idle_hours,
        keep_per_repo,
    }
    .normalized();
    if let Ok(c) = store::open() {
        let _ = store::kv_set(&c, ENABLED_KEY, if s.enabled { "1" } else { "0" });
        let _ = store::kv_set(&c, IDLE_HOURS_KEY, &s.idle_hours.to_string());
        let _ = store::kv_set(&c, KEEP_KEY, &s.keep_per_repo.to_string());
    }
}

/// A session that belongs to a mission currently running in its worktree stays visible.
fn under_running_mission(cwd: &str, running: &HashSet<String>) -> bool {
    let lower = cwd.replace('\\', "/").to_lowercase();
    let Some(i) = lower.find("/.worktrees/") else {
        return false;
    };
    let tail = &lower[i + "/.worktrees/".len()..];
    running.iter().any(|id| {
        let id = id.to_lowercase();
        tail == id || tail.starts_with(&format!("{id}-")) || tail.starts_with(&format!("{id}/"))
    })
}

fn placed_by_hand(chat: &PlacedChat) -> bool {
    (chat.folder_id.is_some() && !chat.auto)
        || (chat.folder_id.is_none() && chat.workspace_id.is_some())
}

/// The chats to archive. Pure over the snapshot, the projects and the running missions.
pub fn decide(
    chats: &[PlacedChat],
    projects: &[HermesProject],
    running: &HashSet<String>,
    now: i64,
    settings: Settings,
) -> Plan {
    let s = settings.normalized();
    if !s.enabled {
        return Plan::default();
    }
    let idle_secs = s.idle_hours as i64 * crate::retention::DAY / 24;
    let mut by_repo: HashMap<String, Vec<&PlacedChat>> = HashMap::new();
    for chat in chats {
        if chat.archived
            || chat.studio_pinned
            || chat.session.pinned
            || placed_by_hand(chat)
            || chat.session.last_activity <= 0.0
            || under_running_mission(&chat.session.cwd, running)
        {
            continue;
        }
        let Some(repo) = org::repo_of(&chat.session, projects) else {
            continue;
        };
        by_repo.entry(repo).or_default().push(chat);
    }
    let mut archive = Vec::new();
    for (repo, mut list) in by_repo {
        list.sort_by(|a, b| {
            b.session
                .last_activity
                .partial_cmp(&a.session.last_activity)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for chat in list.into_iter().skip(s.keep_per_repo) {
            let last = chat.session.last_activity as i64;
            if now - last < idle_secs {
                continue;
            }
            archive.push(Candidate {
                id: chat.session.id.clone(),
                repo: repo.clone(),
                title: chat.session.title.clone(),
                idle_hours: ((now - last).max(0)) / 3600,
            });
        }
    }
    archive.sort_by(|a, b| a.id.cmp(&b.id));
    Plan { archive }
}

/// Apply a plan against the Store. Reports one line per archived chat and one summary.
pub fn sweep_in(
    c: &Connection,
    chats: Vec<PlacedChat>,
    projects: &[HermesProject],
    running: HashSet<String>,
    now: i64,
) -> Result<Applied> {
    let plan = match settings() {
        Ok(s) => decide(&chats, projects, &running, now, s),
        Err(_) => return Ok(Applied::default()),
    };
    let mut out = Applied::default();
    for cand in &plan.archive {
        match org::set_chat_flags(c, &cand.id, None, Some(true)) {
            Ok(()) => {
                let _ = crate::reports::record_here(
                    "chat.archived",
                    &cand.repo,
                    &format!("Archived \"{}\"", cand.title),
                    &format!(
                        "Idle for {} hours in {}. Pinned, hand-filed and running-mission chats were left alone; Unarchive restores it.",
                        cand.idle_hours, cand.repo
                    ),
                    &cand.id,
                );
                out.archived.push(cand.id.clone());
            }
            Err(_) => out.failed.push(cand.id.clone()),
        }
    }
    if !out.archived.is_empty() {
        let repos = plan
            .archive
            .iter()
            .map(|c| c.repo.as_str())
            .collect::<HashSet<_>>()
            .len();
        let _ = crate::reports::record_here(
            "chat.archived",
            "",
            &format!("Archived {} idle chats", out.archived.len()),
            &format!(
                "Across {repos} repositories. The newest chats of every repository stay open."
            ),
            "",
        );
    }
    Ok(out)
}

/// Throttled sweep used by the orchestrator pass. Gathering reads Hermes read-only.
pub fn sweep(now: i64) -> Result<Applied> {
    // Unit tests never read the live Hermes database; they cover the decision and the apply
    // path through `sweep_in` against an isolated store instead.
    if cfg!(test) {
        return Ok(Applied::default());
    }
    let Ok(c) = store::open() else {
        return Ok(Applied::default());
    };
    let last = store::kv_get(&c, LAST_RUN_KEY)?
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0);
    if last > 0 && now - last < SWEEP_SECS {
        return Ok(Applied::default());
    }
    let _ = store::kv_set(&c, LAST_RUN_KEY, &now.to_string());
    if !settings()?.enabled {
        return Ok(Applied::default());
    }
    let sessions = crate::hermes_engine::list_hermes_sessions(None, 1000).unwrap_or_default();
    let projects = org::hermes_projects();
    let folders = org::folders(&c)?;
    let chats = org::place_with(&c, sessions, &folders, &projects)?;
    let running: HashSet<String> = crate::missions::list(300)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.status == "running" || m.status == "queued")
        .map(|m| m.id)
        .collect();
    sweep_in(&c, chats, &projects, running, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hermes_engine::SessionSummary;
    use crate::org::PlacedChat;

    fn session(id: &str, cwd: &str, last: i64) -> SessionSummary {
        SessionSummary {
            id: id.into(),
            title: format!("Chat {id}"),
            last_activity: last as f64,
            cwd: cwd.into(),
            repo_root: cwd.into(),
            message_count: 4,
            ..Default::default()
        }
    }

    fn chat(s: SessionSummary) -> PlacedChat {
        PlacedChat {
            session: s,
            folder_id: Some("f-1".into()),
            workspace_id: Some("w-1".into()),
            auto: true,
            studio_pinned: false,
            archived: false,
            tags: vec![],
        }
    }

    const DAY: i64 = crate::retention::DAY;
    const REPO: &str = "C:/work/demo";

    #[test]
    fn the_newest_chats_of_a_repository_stay_and_the_idle_rest_archive() {
        let now = 1_000 * DAY;
        let chats = vec![
            chat(session("s1", REPO, now - 10 * DAY)),
            chat(session("s2", REPO, now - 9 * DAY)),
            chat(session("s3", REPO, now - 8 * DAY)),
            chat(session("s4", REPO, now - DAY)),
        ];
        let plan = decide(&chats, &[], &HashSet::new(), now, Settings::default());
        assert_eq!(
            plan.archive
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["s1"]
        );
        assert_eq!(plan.archive[0].repo.replace('\\', "/"), REPO);
    }

    #[test]
    fn a_repository_inside_the_idle_window_archives_nothing() {
        let now = 1_000 * DAY;
        let chats = vec![
            chat(session("s1", REPO, now - 2 * DAY)),
            chat(session("s2", REPO, now - 3 * DAY)),
        ];
        let s = Settings {
            idle_hours: 96,
            ..Settings::default()
        };
        assert!(decide(&chats, &[], &HashSet::new(), now, s)
            .archive
            .is_empty());
    }

    #[test]
    fn pinned_hand_filed_unfiled_and_running_worktrees_are_left_alone() {
        let now = 1_000 * DAY;
        let old = now - 30 * DAY;
        let mut pinned = chat(session("pin", REPO, old));
        pinned.studio_pinned = true;
        let mut pinned_hermes = chat(session("pin2", REPO, old));
        pinned_hermes.session.pinned = true;
        let mut filed = chat(session("filed", REPO, old));
        filed.auto = false;
        let mut at_root = chat(session("root", REPO, old));
        at_root.folder_id = None;
        let mut archived = chat(session("done", REPO, old));
        archived.archived = true;
        let running: HashSet<String> = ["M-042".to_string()].into_iter().collect();
        let chats = vec![
            pinned,
            pinned_hermes,
            filed,
            at_root,
            archived,
            chat(session("mission", "C:/work/demo/.worktrees/M-042-1", old)),
            chat(session("scratch", "C:/Users/x/AppData/Local/Temp", old)),
        ];
        let plan = decide(&chats, &[], &running, now, Settings::default());
        assert!(plan.archive.is_empty(), "{plan:?}");
    }

    #[test]
    fn a_finished_mission_worktree_is_archivable() {
        let now = 1_000 * DAY;
        let chats = vec![
            chat(session("fresh", REPO, now - 20 * DAY)),
            chat(session(
                "mission",
                "C:/work/demo/.worktrees/M-042-1",
                now - 30 * DAY,
            )),
        ];
        let running: HashSet<String> = ["M-043".to_string()].into_iter().collect();
        let s = Settings {
            keep_per_repo: 1,
            ..Settings::default()
        };
        let plan = decide(&chats, &[], &running, now, s);
        assert_eq!(
            plan.archive
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>(),
            vec!["mission"]
        );
    }

    #[test]
    fn settings_are_clamped_and_disabled_means_no_plan() {
        let now = 1_000 * DAY;
        let chats = vec![chat(session("s1", REPO, now - 30 * DAY))];
        let wild = Settings {
            enabled: true,
            idle_hours: 0,
            keep_per_repo: 0,
        }
        .normalized();
        assert_eq!(wild.idle_hours, MIN_IDLE_HOURS);
        assert_eq!(wild.keep_per_repo, MIN_KEEP);
        let off = Settings {
            enabled: false,
            ..Settings::default()
        };
        assert!(decide(&chats, &[], &HashSet::new(), now, off)
            .archive
            .is_empty());
    }

    #[test]
    fn sweep_archives_and_records_a_report() {
        let _g = store::test_env_lock();
        let d = tempfile::TempDir::new().unwrap();
        store::set_test_db(Some(d.path().join("studio.db")));
        let c = store::open().unwrap();
        let now = 1_000 * DAY;
        let chats = vec![
            chat(session("s1", REPO, now - 20 * DAY)),
            chat(session("s2", REPO, now - 25 * DAY)),
            chat(session("s3", REPO, now - 2 * DAY)),
            chat(session("s4", REPO, now - DAY)),
        ];
        let done = sweep_in(&c, chats, &[], HashSet::new(), now).unwrap();
        assert_eq!(done.archived, vec!["s2"]);
        let archived: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM chat_meta WHERE session_id = 's2' AND archived = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(archived, 1);
        let reports = crate::reports::list(0, "", 10).unwrap();
        assert!(reports.iter().any(|r| r.kind == "chat.archived"));
        assert!(reports.iter().any(|r| r.reference == "s2"));
        store::set_test_db(None);
    }
}
