//! Antigravity subscription quota, read straight from the Antigravity CLI.
//!
//! `agy usage --json` reports the subscription's remaining limits per model group and window
//! (weekly and 5-hour for Gemini models; the same two for Claude and GPT models). Reading it
//! directly avoids `hermes usage`, whose Antigravity plugin hook gives `agy` only 8 seconds while a
//! cold start takes 9 to 16 seconds. The result is cached for the same five minutes as other
//! quota readings; when `agy` is missing, slow or returns nothing usable, the caller falls back to
//! the Hermes path.

use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use crate::agents::{Window, QUOTA_TTL_SECS};
use crate::store;

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(30);
const CACHE_KEY: &str = "agents.quota.agy";

/// Run a prepared `agy` command with a wall-clock limit and return stdout on exit code 0.
fn run_probe(mut cmd: std::process::Command, limit: Duration) -> Option<String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (code, out, _) =
        crate::procs::run_command_with_timeout(cmd, "agy usage", None, limit).ok()?;
    (code == Some(0)).then_some(out)
}

/// Run `agy usage --json` in a temporary folder with the probe limit. `None` when `agy` is not
/// installed, fails or runs past the limit.
pub fn read_usage() -> Option<String> {
    let exe = crate::procs::find("agy")?;
    let dir = std::env::temp_dir().join("agentos-agy-usage");
    let _ = std::fs::create_dir_all(&dir);
    let mut cmd = crate::procs::command(&exe);
    cmd.args(["usage", "--json"]).current_dir(&dir);
    run_probe(cmd, PROBE_TIMEOUT)
}

fn group_short(group: &str) -> String {
    let g = group.trim();
    if g.to_ascii_lowercase().ends_with(" models") {
        g[..g.len() - " models".len()].trim().to_string()
    } else {
        g.to_string()
    }
}

fn window_short(window: &str, bucket_name: &str, id: &str) -> String {
    let w = window.trim().to_ascii_lowercase();
    match w.as_str() {
        "weekly" => return "weekly".into(),
        "5h" | "5-hour" | "5_hour" | "five_hour" | "five-hour" => return "5h".into(),
        "" => {}
        other => return other.to_string(),
    }
    let n = bucket_name.trim().to_ascii_lowercase();
    if n.contains("weekly") {
        "weekly".into()
    } else if n.contains("five hour") || n.contains("5-hour") || n.contains("5h") {
        "5h".into()
    } else {
        let fallback = id.trim().to_string();
        if fallback.is_empty() {
            "limit".into()
        } else {
            fallback
        }
    }
}

/// Label for one quota window: the model group plus the window length, for example
/// `Gemini weekly`, `Gemini 5h`, `Claude and GPT weekly`. Pure.
pub fn window_label(group: &str, window: &str, bucket_name: &str, id: &str) -> String {
    let short = group_short(group);
    let span = window_short(window, bucket_name, id);
    if short.is_empty() {
        span
    } else {
        format!("{short} {span}")
    }
}

/// Parse `agy usage --json` into a quota reading. The tightest window decides the headroom.
/// Pure.
pub fn parse_usage(json: &str, now: i64) -> Option<crate::agents::Quota> {
    let v: Value = serde_json::from_str(json.trim()).ok()?;
    if let Some(status) = v.get("status").and_then(Value::as_str) {
        if !status.eq_ignore_ascii_case("SUCCESS") {
            return None;
        }
    }
    let groups = v.get("command")?.get("data")?.get("groups")?.as_array()?;
    let mut windows = Vec::new();
    for g in groups {
        let group = g.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(buckets) = g.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for b in buckets {
            let Some(remaining) = b.get("remaining_fraction").and_then(Value::as_f64) else {
                continue;
            };
            let id = b.get("id").and_then(Value::as_str).unwrap_or("");
            let name = b.get("name").and_then(Value::as_str).unwrap_or("");
            let window = b.get("window").and_then(Value::as_str).unwrap_or("");
            let used_percent = ((1.0 - remaining) * 100.0).clamp(0.0, 100.0);
            let resets_at = b
                .get("reset_time")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            windows.push(Window {
                label: window_label(group, window, name, id),
                used_percent,
                resets_at,
            });
        }
    }
    if windows.is_empty() {
        return None;
    }
    let tightest = windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent));
    let summary = match tightest {
        Some(w) => format!(
            "{:.0}% left in {}{}",
            (100.0 - w.used_percent).max(0.0),
            w.label.to_lowercase(),
            w.resets_at
                .as_deref()
                .map(|r| format!(", resets {}", crate::agents::reset_label(r)))
                .unwrap_or_default()
        ),
        None => "no limits reported".into(),
    };
    Some(crate::agents::Quota {
        source: "agy usage".into(),
        headroom_pct: tightest.map(|w| (100.0 - w.used_percent).max(0.0)),
        resets_at: tightest.and_then(|w| w.resets_at.clone()),
        remaining_usd: None,
        windows,
        summary,
        fetched_at: now,
    })
}

/// A fresh or cached Antigravity quota reading from `agy usage --json`. `None` when the probe
/// fails, so the caller can fall back to Hermes.
pub fn cached(refresh: bool) -> Option<crate::agents::Quota> {
    let now = store::now();
    if !refresh {
        if let Some(q) = store::open()
            .ok()
            .and_then(|c| store::kv_get(&c, CACHE_KEY).ok().flatten())
            .and_then(|s| serde_json::from_str::<crate::agents::Quota>(&s).ok())
            .filter(|q| now - q.fetched_at < QUOTA_TTL_SECS)
        {
            return Some(q);
        }
    }
    let q = parse_usage(&read_usage()?, now)?;
    if let Ok(c) = store::open() {
        if let Ok(s) = serde_json::to_string(&q) {
            let _ = store::kv_set(&c, CACHE_KEY, &s);
        }
    }
    Some(q)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const LIVE: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t76%\t2026-12-22T10:49:56Z\n","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0},"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini Neon, Gemini Carbon, Gemini Helium, Gemini Hydrogen, Orchestrator (Neon), Orchestrator (Carbon)","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"You have used some of your weekly limit.","window":"weekly","remaining_fraction":0.7642094492912292,"reset_time":"2026-12-22T10:49:56Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","description":"You have used some of your 5-hour limit.","window":"5h","remaining_fraction":0.9926037192344666,"reset_time":"2026-12-20T16:34:31Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1}]}]}}}"#;

    #[test]
    fn parses_the_live_agy_usage_fixture() {
        let q = parse_usage(LIVE, 100).expect("fixture parses");
        assert_eq!(q.source, "agy usage");
        assert_eq!(q.fetched_at, 100);
        assert_eq!(q.windows.len(), 4);
        let labels: Vec<&str> = q.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Gemini weekly",
                "Gemini 5h",
                "Claude and GPT weekly",
                "Claude and GPT 5h"
            ]
        );
        let gemini_weekly = &q.windows[0];
        assert!((gemini_weekly.used_percent - 23.579).abs() < 0.01);
        assert_eq!(
            gemini_weekly.resets_at.as_deref(),
            Some("2026-12-22T10:49:56Z")
        );
        assert!((q.windows[1].used_percent - 0.7396).abs() < 0.01);
        assert_eq!(q.windows[2].used_percent, 0.0);
        assert_eq!(q.windows[2].resets_at, None);
        let headroom = q.headroom_pct.expect("headroom");
        assert!((headroom - 76.42).abs() < 0.05);
        assert_eq!(q.resets_at.as_deref(), Some("2026-12-22T10:49:56Z"));
        assert!(
            q.summary.starts_with("76% left in gemini weekly"),
            "{}",
            q.summary
        );
    }

    #[test]
    fn rejects_a_failed_or_empty_envelope() {
        assert!(parse_usage("not json", 0).is_none());
        assert!(parse_usage(r#"{"status":"ERROR","command":{"name":"usage"}}"#, 0).is_none());
        assert!(parse_usage(
            r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}"#,
            0
        )
        .is_none());
    }

    #[test]
    fn labels_fall_back_when_window_fields_are_missing() {
        assert_eq!(
            window_label("Gemini Models", "", "Five Hour Limit Remaining", ""),
            "Gemini 5h"
        );
        assert_eq!(
            window_label("Gemini Models", "", "Weekly Limit Remaining", ""),
            "Gemini weekly"
        );
        assert_eq!(window_label("", "weekly", "", "x"), "weekly");
        assert_eq!(window_label("Other", "monthly", "", ""), "Other monthly");
    }

    #[test]
    fn a_probe_past_its_limit_gives_up_instead_of_waiting() {
        #[cfg(windows)]
        let (exe, args): (&str, &[&str]) =
            ("cmd", &["/D", "/S", "/C", "ping -n 30 127.0.0.1 >nul"]);
        #[cfg(not(windows))]
        let (exe, args): (&str, &[&str]) = ("sh", &["-c", "sleep 30"]);
        let mut cmd = crate::procs::command(std::path::Path::new(exe));
        cmd.args(args);
        let started = Instant::now();
        let out = run_probe(cmd, Duration::from_secs(1));
        let took = started.elapsed();
        assert!(out.is_none(), "a timed out probe must not look like output");
        assert!(
            took < Duration::from_secs(20),
            "probe timeout waited {took:?}"
        );
    }
}
