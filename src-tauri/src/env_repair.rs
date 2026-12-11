//! Self-heal for update state that lives outside Studio: stale Hermes update markers and
//! Antigravity IDE plugin upgrades the IDE cannot finish on Windows.
//!
//! The IDE holds handles inside `%USERPROFILE%\.gemini\config\plugins\<name>` while it runs, so
//! its own upgrade flow (rename the folder aside, copy the new one) fails with Access is denied
//! every launch. The installer decides what to upgrade from `config.json`
//! (`plugins.<name>.installedFrom.version`), not from the files on disk, so a stale record retries
//! the failing upgrade forever. This module reconciles the three sources (record, installed
//! files, cached packages) whenever the folder can be renamed, which is exactly when the IDE is
//! not holding it.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// How often the repair thread runs. Markers and plugin drift are not urgent; five minutes keeps
/// the scan cheap while still clearing a dead update lease well before the next launch.
pub const INTERVAL_SECS: u64 = 300;

const MARKER_PREFIX: &str = ".hermes-update-in-progress.";
const MARKER_SUFFIX: &str = ".tmp";
const UNREADABLE_GRACE_SECS: i64 = 3600;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// "hermes-marker" or "ide-plugin".
    pub area: String,
    /// Marker file name or plugin name.
    pub target: String,
    /// ok, repaired, deferred or needs_you. Only the last three are recorded in a report.
    pub state: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub at: i64,
    pub items: Vec<Item>,
    pub repaired: u32,
    pub deferred: u32,
    pub needs_you: u32,
}

impl Report {
    pub fn summary(&self) -> String {
        format!(
            "{} repaired, {} waiting, {} needs a decision",
            self.repaired, self.deferred, self.needs_you
        )
    }
}

#[derive(Clone, Debug)]
pub struct Roots {
    pub hermes: PathBuf,
    pub gemini: PathBuf,
    pub backups: PathBuf,
}

#[derive(Debug, PartialEq)]
pub struct Marker {
    pub pid: u32,
    pub expires: i64,
    pub created: i64,
}

#[derive(Debug, PartialEq)]
pub struct PluginDrift {
    pub name: String,
    pub marketplace: String,
    pub installed: String,
    pub recorded: String,
    pub cached: String,
}

fn marker_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix(MARKER_PREFIX)?;
    let pid = rest.strip_suffix(MARKER_SUFFIX)?.split('.').next()?;
    pid.parse().ok()
}

pub fn parse_marker(name: &str, body: &str) -> Option<Marker> {
    let pid = marker_pid(name)?;
    let mut lines = body.lines().map(str::trim);
    let body_pid: u32 = lines.next()?.parse().ok()?;
    let expires: i64 = lines.next()?.parse().ok()?;
    let created = lines.next()?.strip_prefix("ct:")?.parse::<f64>().ok()? as i64;
    if body_pid != pid {
        return None;
    }
    Some(Marker {
        pid,
        expires,
        created,
    })
}

fn quarantine(path: &Path, root: &Path, area: &str) -> std::io::Result<PathBuf> {
    let dir = root.join(area);
    fs::create_dir_all(&dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "marker".to_string());
    let mut dest = dir.join(&name);
    let mut n = 1;
    while dest.exists() {
        dest = dir.join(format!("{name}.{n}"));
        n += 1;
    }
    fs::rename(path, &dest)?;
    Ok(dest)
}

fn age_secs(path: &Path, now: i64) -> Option<i64> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let at = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    Some(now - at)
}

pub fn sweep_markers(
    hermes: &Path,
    backups: &Path,
    now: i64,
    alive: &dyn Fn(u32) -> bool,
) -> Vec<Item> {
    let mut items = Vec::new();
    let Ok(dir) = fs::read_dir(hermes) else {
        return items;
    };
    let mut names: Vec<String> = dir
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(MARKER_PREFIX) && n.ends_with(MARKER_SUFFIX))
        .collect();
    names.sort();
    for name in names {
        let path = hermes.join(&name);
        let Ok(body) = fs::read_to_string(&path) else {
            continue;
        };
        match parse_marker(&name, &body) {
            Some(m) if now > m.expires || !alive(m.pid) => {
                let why = if !alive(m.pid) {
                    format!("pid {} is no longer running", m.pid)
                } else {
                    format!("lease expired at {}", m.expires)
                };
                let (state, detail) = match quarantine(&path, backups, "hermes-markers") {
                    Ok(dest) => ("repaired", format!("{why}; moved to {}", dest.display())),
                    Err(e) => ("needs_you", format!("{why}; could not move: {e}")),
                };
                items.push(Item {
                    area: "hermes-marker".into(),
                    target: name,
                    state: state.into(),
                    detail,
                });
            }
            Some(_) => {}
            None => {
                if age_secs(&path, now).is_some_and(|age| age >= UNREADABLE_GRACE_SECS) {
                    items.push(Item {
                        area: "hermes-marker".into(),
                        target: name,
                        state: "needs_you".into(),
                        detail:
                            "unreadable marker older than one hour; inspect or remove it by hand"
                                .into(),
                    });
                }
            }
        }
    }
    items
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn plugin_version(path: &Path) -> Option<String> {
    read_json(path)?
        .get("version")?
        .as_str()
        .map(str::to_string)
}

fn record_for<'a>(config: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    config.get("plugins")?.get(name)?.get("installedFrom")
}

fn cached_versions(gemini: &Path, market: &str, name: &str) -> Vec<(String, PathBuf)> {
    let root = gemini
        .join("antigravity/cache/marketplaces")
        .join(market)
        .join("plugins")
        .join(name);
    let Ok(dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    dir.flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let version = e.file_name().to_string_lossy().into_owned();
            if e.path().join("plugin.json").is_file() {
                Some((version, e.path()))
            } else {
                None
            }
        })
        .collect()
}

fn best_cached(gemini: &Path, market: &str, name: &str) -> Option<(String, PathBuf)> {
    cached_versions(gemini, market, name).into_iter().fold(
        None,
        |best: Option<(String, PathBuf)>, next| match best {
            Some(b) if crate::updates::newer(&next.0, &b.0) => Some(next),
            Some(b) => Some(b),
            None => Some(next),
        },
    )
}

pub fn plugin_drifts(gemini: &Path) -> Vec<PluginDrift> {
    let Some(config) = read_json(&gemini.join("config/config.json")) else {
        return Vec::new();
    };
    let Some(plugins) = config.get("plugins").and_then(|p| p.as_object()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in plugins.keys() {
        let dir = gemini.join("config/plugins").join(name);
        let Some(installed) = plugin_version(&dir.join("plugin.json")) else {
            continue;
        };
        let Some(record) = record_for(&config, name) else {
            continue;
        };
        let recorded = record
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let market = record
            .get("marketplace")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let cached = best_cached(gemini, &market, name)
            .map(|(v, _)| v)
            .unwrap_or_else(|| installed.clone());
        let files_stale = crate::updates::newer(&cached, &installed);
        if files_stale || recorded != installed {
            out.push(PluginDrift {
                name: name.clone(),
                marketplace: market,
                installed,
                recorded,
                cached,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn set_record(gemini: &Path, name: &str, version: &str) -> std::io::Result<()> {
    let path = gemini.join("config/config.json");
    let text = fs::read_to_string(&path)?;
    let mut doc: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let record = doc
        .get_mut("plugins")
        .and_then(|p| p.get_mut(name))
        .and_then(|p| p.get_mut("installedFrom"))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("config.json has no plugins.{name}.installedFrom"),
            )
        })?;
    record["version"] = serde_json::Value::String(version.to_string());
    let mut body = serde_json::to_string_pretty(&doc).map_err(std::io::Error::other)?;
    body.push('\n');
    let tmp = gemini.join(format!("config/config.json.repair-{}", std::process::id()));
    fs::write(&tmp, body)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

pub fn reconcile_plugins(gemini: &Path, backups: &Path, now: i64) -> Vec<Item> {
    let mut items = Vec::new();
    for drift in plugin_drifts(gemini) {
        let upgrade = crate::updates::newer(&drift.cached, &drift.installed);
        let target = gemini.join("config/plugins").join(&drift.name);
        if upgrade {
            let Some((cached, cached_dir)) = best_cached(gemini, &drift.marketplace, &drift.name)
            else {
                continue;
            };
            let aside = backups
                .join("ide-plugins")
                .join(format!("{}-{}-{}", drift.name, drift.installed, now));
            if let Err(e) = fs::create_dir_all(aside.parent().unwrap_or(backups)) {
                items.push(Item {
                    area: "ide-plugin".into(),
                    target: drift.name.clone(),
                    state: "needs_you".into(),
                    detail: format!("cannot create the backup folder: {e}"),
                });
                continue;
            }
            // Rename first: while the IDE runs it holds handles inside the folder and the rename
            // fails with Access is denied, so a locked install is deferred without a copy.
            if let Err(e) = fs::rename(&target, &aside) {
                items.push(Item {
                    area: "ide-plugin".into(),
                    target: drift.name.clone(),
                    state: "deferred".into(),
                    detail: format!(
                        "{} {} -> {} waiting: the IDE holds the folder ({e})",
                        drift.name, drift.installed, cached
                    ),
                });
                continue;
            }
            if let Err(e) = copy_dir(&cached_dir, &target) {
                let _ = fs::remove_dir_all(&target);
                let restored = fs::rename(&aside, &target).is_ok();
                let detail = if restored {
                    format!("copy of {cached} failed, old install restored: {e}")
                } else {
                    format!(
                        "copy of {cached} failed and the old install could not be restored; it stays at {}: {e}",
                        aside.display()
                    )
                };
                items.push(Item {
                    area: "ide-plugin".into(),
                    target: drift.name.clone(),
                    state: "needs_you".into(),
                    detail,
                });
                continue;
            }
            let detail = match set_record(gemini, &drift.name, &cached) {
                Ok(()) => format!(
                    "{} {} -> {} (record {} -> {})",
                    drift.name, drift.installed, cached, drift.recorded, cached
                ),
                Err(e) => format!(
                    "{} {} -> {} installed, record update failed: {e}",
                    drift.name, drift.installed, cached
                ),
            };
            items.push(Item {
                area: "ide-plugin".into(),
                target: drift.name.clone(),
                state: "repaired".into(),
                detail,
            });
        } else if drift.recorded != drift.installed {
            let (state, detail) = match set_record(gemini, &drift.name, &drift.installed) {
                Ok(()) => (
                    "repaired",
                    format!(
                        "{} record {} -> {} (files already current)",
                        drift.name, drift.recorded, drift.installed
                    ),
                ),
                Err(e) => (
                    "needs_you",
                    format!(
                        "{} record is {} but files are {}: {e}",
                        drift.name, drift.recorded, drift.installed
                    ),
                ),
            };
            items.push(Item {
                area: "ide-plugin".into(),
                target: drift.name.clone(),
                state: state.into(),
                detail,
            });
        }
    }
    items
}

pub const EV_REPAIR: &str = "agentos://env-repair";

static LAST: OnceLock<Mutex<Option<Report>>> = OnceLock::new();
static RUNNING: OnceLock<Mutex<()>> = OnceLock::new();

fn last_cell() -> &'static Mutex<Option<Report>> {
    LAST.get_or_init(|| Mutex::new(None))
}

pub fn status() -> Option<Report> {
    if let Some(report) = last_cell().lock().ok().and_then(|g| g.clone()) {
        return Some(report);
    }
    let conn = crate::store::open().ok()?;
    let text = crate::store::kv_get(&conn, "repair.last_report")
        .ok()
        .flatten()?;
    serde_json::from_str(&text).ok()
}

pub fn roots() -> Roots {
    Roots {
        hermes: crate::procs::hermes_home(),
        gemini: crate::settings::home().join(".gemini"),
        backups: crate::updates::backups_root(),
    }
}

fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let arg_mem = format!("\",{pid},\"");
        match crate::procs::run_with_timeout(
            "tasklist",
            &["/FI", &filter, "/NH", "/FO", "CSV"],
            None,
            None,
            std::time::Duration::from_secs(15),
        ) {
            Ok((_, out, _)) => out.lines().any(|l| l.contains(&arg_mem)),
            Err(_) => true,
        }
    }
    #[cfg(not(windows))]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
}

pub fn run_at(roots: &Roots, now: i64) -> Report {
    let mut items = sweep_markers(&roots.hermes, &roots.backups, now, &pid_alive);
    items.extend(reconcile_plugins(&roots.gemini, &roots.backups, now));
    let count = |state: &str| items.iter().filter(|i| i.state == state).count() as u32;
    Report {
        at: now,
        repaired: count("repaired"),
        deferred: count("deferred"),
        needs_you: count("needs_you"),
        items,
    }
}

pub fn notify_body(report: &Report) -> String {
    let shown: Vec<String> = report
        .items
        .iter()
        .filter(|i| i.state != "ok")
        .take(3)
        .map(|i| format!("{}: {}", i.target, i.detail))
        .collect();
    format!("{}. {}", report.summary(), shown.join("; "))
}

pub fn run_now() -> Report {
    let guard = RUNNING.get_or_init(|| Mutex::new(()));
    let Ok(_running) = guard.try_lock() else {
        return status().unwrap_or(Report {
            at: chrono::Utc::now().timestamp(),
            items: Vec::new(),
            repaired: 0,
            deferred: 0,
            needs_you: 0,
        });
    };
    let now = chrono::Utc::now().timestamp();
    let report = run_at(&roots(), now);
    if let Ok(mut cell) = last_cell().lock() {
        *cell = Some(report.clone());
    }
    if report.repaired + report.needs_you > 0 {
        crate::notices::record_event(
            "env_repair.outcome",
            "repair",
            &format!("External update state: {}", report.summary()),
            &notify_body(&report),
            "diagnostics",
            None,
        );
    }
    if let Ok(conn) = crate::store::open() {
        let _ = crate::store::kv_set(&conn, "repair.last_at", &now.to_string());
        if let Ok(json) = serde_json::to_string(&report) {
            let _ = crate::store::kv_set(&conn, "repair.last_report", &json);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, body: &str) {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(path, body).unwrap();
    }

    fn roots(root: &Path) -> Roots {
        Roots {
            hermes: root.join("hermes"),
            gemini: root.join("gemini"),
            backups: root.join("backups"),
        }
    }

    fn plugin_json(version: &str) -> String {
        format!("{{\n  \"name\": \"p\",\n  \"version\": \"{version}\"\n}}\n")
    }

    fn add_plugin(r: &Roots, name: &str, market: &str, installed: &str, cached: &str) {
        write(
            &r.gemini
                .join("config/plugins")
                .join(name)
                .join("plugin.json"),
            &plugin_json(installed),
        );
        write(
            &r.gemini
                .join("config/plugins")
                .join(name)
                .join("marker.txt"),
            "old install",
        );
        write(
            &r.gemini
                .join("antigravity/cache/marketplaces")
                .join(market)
                .join("plugins")
                .join(name)
                .join(cached)
                .join("plugin.json"),
            &plugin_json(cached),
        );
    }

    fn records(gemini: &Path, entries: &[(&str, &str, &str)]) {
        let plugins: serde_json::Map<String, serde_json::Value> = entries
            .iter()
            .map(|(name, market, version)| {
                (
                    (*name).to_string(),
                    serde_json::json!({
                        "installedFrom": {
                            "id": format!("{market}/plugin/{name}"),
                            "marketplace": market,
                            "version": version
                        }
                    }),
                )
            })
            .collect();
        let doc = serde_json::json!({ "plugins": plugins });
        write(
            &gemini.join("config/config.json"),
            &serde_json::to_string_pretty(&doc).unwrap(),
        );
    }

    fn config_version(gemini: &Path, name: &str) -> String {
        let v: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(gemini.join("config/config.json")).unwrap())
                .unwrap();
        v["plugins"][name]["installedFrom"]["version"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn parse_marker_accepts_the_real_shape() {
        let name = ".hermes-update-in-progress.10224.b28ef1f0.tmp";
        let body = "10224\n1797019560\nct:1797019531.564\n";
        let m = parse_marker(name, body).unwrap();
        assert_eq!(
            m,
            Marker {
                pid: 10224,
                expires: 1797019560,
                created: 1797019531
            }
        );
        assert!(parse_marker(".hermes-update-in-progress.lock", "").is_none());
        assert!(parse_marker(name, "garbage").is_none());
    }

    #[test]
    fn sweep_moves_expired_and_dead_markers_and_keeps_the_lock() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        fs::create_dir_all(&r.hermes).unwrap();
        let fresh = ".hermes-update-in-progress.10.aa.tmp";
        let expired = ".hermes-update-in-progress.11.bb.tmp";
        let dead = ".hermes-update-in-progress.12.cc.tmp";
        write(&r.hermes.join(fresh), "10\n2000\nct:1000.0");
        write(&r.hermes.join(expired), "11\n1500\nct:1000.0");
        write(&r.hermes.join(dead), "12\n2000\nct:1000.0");
        write(&r.hermes.join(".hermes-update-in-progress.lock"), "");
        let alive = |pid: u32| pid != 12;
        let items = sweep_markers(&r.hermes, &r.backups, 1600, &alive);
        assert_eq!(items.len(), 2, "{items:?}");
        assert!(items.iter().all(|i| i.state == "repaired"));
        assert!(!r.hermes.join(expired).exists());
        assert!(!r.hermes.join(dead).exists());
        assert!(r.hermes.join(fresh).exists());
        assert!(r.hermes.join(".hermes-update-in-progress.lock").exists());
        let moved: Vec<_> = walk(&r.backups);
        assert_eq!(moved.len(), 2, "markers are quarantined, not deleted");
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    out.extend(walk(&p));
                } else {
                    out.push(p);
                }
            }
        }
        out
    }

    #[test]
    fn unreadable_old_marker_needs_a_decision_young_one_is_left() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        fs::create_dir_all(&r.hermes).unwrap();
        let name = ".hermes-update-in-progress.13.dd.tmp";
        write(&r.hermes.join(name), "not-a-marker");
        let young = sweep_markers(&r.hermes, &r.backups, 1000, &|_| true);
        assert!(young.is_empty(), "a file being written is not evidence");
        let old = fs::metadata(r.hermes.join(name))
            .unwrap()
            .modified()
            .unwrap();
        let old_at = old.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + 3600;
        let items = sweep_markers(&r.hermes, &r.backups, old_at, &|_| true);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].state, "needs_you");
        assert!(r.hermes.join(name).exists());
    }

    #[test]
    fn drift_sees_a_newer_cached_package() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        add_plugin(&r, "one", "m", "1.0.0", "1.1.0");
        records(&r.gemini, &[("one", "m", "1.0.0")]);
        let drifts = plugin_drifts(&r.gemini);
        assert_eq!(
            drifts,
            vec![PluginDrift {
                name: "one".into(),
                marketplace: "m".into(),
                installed: "1.0.0".into(),
                recorded: "1.0.0".into(),
                cached: "1.1.0".into(),
            }]
        );
    }

    #[test]
    fn reconcile_installs_the_cached_version_and_updates_the_record() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        add_plugin(&r, "one", "m", "1.0.0", "1.1.0");
        records(&r.gemini, &[("one", "m", "1.0.0")]);
        let items = reconcile_plugins(&r.gemini, &r.backups, 1797000000);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].state, "repaired");
        let installed: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(r.gemini.join("config/plugins/one/plugin.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(installed["version"], "1.1.0");
        assert_eq!(config_version(&r.gemini, "one"), "1.1.0");
        assert!(
            !r.gemini.join("config/plugins/one/marker.txt").exists(),
            "new package replaces the old files"
        );
        let kept = walk(&r.backups);
        assert!(
            kept.iter()
                .any(|p| p.ends_with("plugin.json")
                    && fs::read_to_string(p).unwrap().contains("1.0.0")),
            "the old install is kept aside: {kept:?}"
        );
        // A second pass is quiet.
        assert!(reconcile_plugins(&r.gemini, &r.backups, 1797000001).is_empty());
    }

    #[test]
    fn reconcile_fixes_a_stale_record_without_touching_files() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        add_plugin(&r, "one", "m", "1.1.0", "1.1.0");
        records(&r.gemini, &[("one", "m", "1.0.0")]);
        let items = reconcile_plugins(&r.gemini, &r.backups, 1797000000);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].state, "repaired");
        assert_eq!(config_version(&r.gemini, "one"), "1.1.0");
        assert!(r.gemini.join("config/plugins/one/marker.txt").exists());
        assert!(walk(&r.backups).is_empty(), "no install, no backup folder");
    }

    #[test]
    fn a_clean_tree_reports_nothing() {
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        fs::create_dir_all(&r.hermes).unwrap();
        write(&r.hermes.join(".hermes-update-in-progress.lock"), "");
        add_plugin(&r, "one", "m", "1.1.0", "1.1.0");
        records(&r.gemini, &[("one", "m", "1.1.0")]);
        assert!(sweep_markers(&r.hermes, &r.backups, 1797000000, &|_| true).is_empty());
        assert!(reconcile_plugins(&r.gemini, &r.backups, 1797000000).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_the_ide_holds_is_deferred_without_damage() {
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let r = roots(d.path());
        add_plugin(&r, "one", "m", "1.0.0", "1.1.0");
        records(&r.gemini, &[("one", "m", "1.0.0")]);
        let held = r.gemini.join("config/plugins/one/marker.txt");
        let _guard = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held)
            .unwrap();
        let items = reconcile_plugins(&r.gemini, &r.backups, 1797000000);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].state, "deferred");
        let installed: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(r.gemini.join("config/plugins/one/plugin.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            installed["version"], "1.0.0",
            "the live install is untouched"
        );
        assert_eq!(config_version(&r.gemini, "one"), "1.0.0");
        assert!(walk(&r.backups).is_empty(), "nothing was moved");
    }
}
