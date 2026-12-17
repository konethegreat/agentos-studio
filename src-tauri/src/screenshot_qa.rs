// Screenshot QA for design_qa missions (overhaul 4.3). The audit itself is a dependency-free Node
// script embedded beside this file; it launches the system Chrome or Edge headless, visits the
// routes in `.agentos/qa.json` at each viewport, measures overflow, clipped text and element
// overlap, saves screenshots and writes `report.md`. This module writes the script, runs it with
// a sanitized environment and a wall-clock limit, and returns the report for the reviewer prompt.

use anyhow::{anyhow, Result};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const SCRIPT: &str = include_str!("screenshot_qa.mjs");
pub const CONFIG_REL: &str = ".agentos/qa.json";
pub const MAX_REPORT_CHARS: usize = 12_000;
pub const RUN_TIMEOUT_SECS: u64 = 300;

/// The report the reviewer gets when the repository has no `.agentos/qa.json`.
pub fn missing_config_report() -> String {
    format!(
        "# Screenshot QA report\n\n\
Not run: this repository has no {CONFIG_REL}, so the screenshot audit has no URL or routes to \
check. Add a {CONFIG_REL} with `url`, optional `command` to start the app, `routes` and \
`viewports` to run the audit on the next review."
    )
}

/// True when the repository carries the audit configuration at `.agentos/qa.json`.
pub fn configured(dir: &Path) -> bool {
    dir.join(CONFIG_REL).is_file()
}

/// Keep a report within the prompt budget. Pure.
pub fn bound_report(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= MAX_REPORT_CHARS {
        return text.to_string();
    }
    let head: String = text.chars().take(MAX_REPORT_CHARS).collect();
    format!("{head}\n[report truncated at {MAX_REPORT_CHARS} characters]")
}

/// A report of the last resort when the audit exited without writing `report.md`. Pure.
pub fn fallback_report(code: Option<i32>, stdout: &str, stderr: &str) -> String {
    let mut s = String::from("# Screenshot QA report\n\nThe audit did not write a report.");
    let code = code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "unknown".into());
    s.push_str(&format!("\n\n- Exit code: {code}"));
    if !stderr.trim().is_empty() {
        s.push_str(&format!("\n\nStderr:\n{}", stderr.trim()));
    }
    if !stdout.trim().is_empty() {
        s.push_str(&format!("\n\nStdout:\n{}", stdout.trim()));
    }
    s
}

fn safe_id(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "mission".into()
    } else {
        cleaned
    }
}

/// Where one mission's audit script, screenshots and report live.
pub fn out_dir(root: &Path, id: &str) -> PathBuf {
    root.join("qa").join(safe_id(id))
}

/// The environment the audit runs with: the unattended allowlist only, so tokens and API keys
/// inherited by Studio never reach the dev server or the browser. Pure.
fn audit_env<I>(base: I) -> Vec<(OsString, OsString)>
where
    I: IntoIterator<Item = (OsString, OsString)>,
{
    let base = base.into_iter().chain(std::iter::once((
        OsString::from("PATH"),
        crate::procs::search_path(),
    )));
    crate::permissions::unattended_env(base, None, None)
}

/// Run the embedded audit with the given tool and arguments; kills the process tree on timeout.
fn execute(
    exe: &Path,
    args: &[OsString],
    cwd: &Path,
    limit: Duration,
) -> Result<(Option<i32>, String, String)> {
    use std::io::Read;
    let mut cmd = Command::new(exe);
    cmd.env_clear();
    for (k, v) in audit_env(std::env::vars_os()) {
        cmd.env(k, v);
    }
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::procs::CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| anyhow!("starting the audit: {e}"))?;
    let mut out = child.stdout.take();
    let mut err = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut s);
        }
        String::from_utf8_lossy(&s).into_owned()
    });
    let err_t = std::thread::spawn(move || {
        let mut s = Vec::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_end(&mut s);
        }
        String::from_utf8_lossy(&s).into_owned()
    });
    let deadline = Instant::now() + limit;
    let code = loop {
        if let Some(status) = child.try_wait()? {
            break status.code();
        }
        if Instant::now() >= deadline {
            crate::procs::kill_tree(child.id());
            let grace = Instant::now() + Duration::from_secs(5);
            while Instant::now() < grace {
                if child.try_wait().ok().flatten().is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return Err(anyhow!(
                "the audit did not finish within {}s",
                limit.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok((
        code,
        out_t.join().unwrap_or_default(),
        err_t.join().unwrap_or_default(),
    ))
}

/// Run the screenshot audit for one mission in `dir`, writing its script, screenshots and report
/// under `root/qa/<id>`. Returns the bounded report; never fails, a problem becomes the report.
pub fn run_into(dir: &Path, id: &str, root: &Path) -> String {
    if !configured(dir) {
        return bound_report(&missing_config_report());
    }
    let out = out_dir(root, id);
    if let Err(e) = std::fs::create_dir_all(&out) {
        return bound_report(&format!(
            "# Screenshot QA report\n\nThe audit could not create its work folder: {e}"
        ));
    }
    let script = out.join("audit.mjs");
    if let Err(e) = std::fs::write(&script, SCRIPT) {
        return bound_report(&format!(
            "# Screenshot QA report\n\nThe audit script could not be written: {e}"
        ));
    }
    let Some(node) = crate::procs::find("node") else {
        return bound_report(
            "# Screenshot QA report\n\nThe audit could not run: node is not installed on this machine.",
        );
    };
    let args: Vec<OsString> = vec![
        script.into_os_string(),
        dir.join(CONFIG_REL).into_os_string(),
        out.clone().into_os_string(),
        dir.as_os_str().to_os_string(),
    ];
    let report = match execute(&node, &args, dir, Duration::from_secs(RUN_TIMEOUT_SECS)) {
        Ok((code, stdout, stderr)) => {
            let report_path = out.join("report.md");
            std::fs::read_to_string(&report_path)
                .unwrap_or_else(|_| fallback_report(code, &stdout, &stderr))
        }
        Err(e) => format!("# Screenshot QA report\n\nThe audit did not finish: {e}"),
    };
    bound_report(&report)
}

/// Run the screenshot audit for a mission using Studio's data folder.
pub fn run_for_mission(dir: &Path, id: &str) -> String {
    run_into(dir, id, &crate::store::studio_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_returns_a_report_without_running_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let report = run_into(tmp.path(), "M-1", root.path());
        assert!(report.contains("Not run"), "{report}");
        assert!(report.contains(".agentos/qa.json"), "{report}");
        assert!(
            !root.path().join("qa").exists(),
            "a repository without a config gets no work folder"
        );
    }

    #[test]
    fn configured_detects_only_a_config_file() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!configured(tmp.path()));
        let agentos = tmp.path().join(".agentos");
        std::fs::create_dir_all(agentos.join("qa.json")).unwrap();
        assert!(
            !configured(tmp.path()),
            "a folder with that name is not a config"
        );
        std::fs::remove_dir_all(agentos.join("qa.json")).unwrap();
        std::fs::write(agentos.join("qa.json"), "{}").unwrap();
        assert!(configured(tmp.path()));
    }

    #[test]
    fn bound_report_keeps_short_text_and_truncates_long_text() {
        assert_eq!(bound_report("  # Report\n\nok  "), "# Report\n\nok");
        let long = "\u{e9}".repeat(MAX_REPORT_CHARS + 50);
        let bounded = bound_report(&long);
        assert!(bounded.ends_with(&format!(
            "[report truncated at {MAX_REPORT_CHARS} characters]"
        )));
        assert_eq!(
            bounded.chars().count(),
            MAX_REPORT_CHARS
                + 1
                + format!("[report truncated at {MAX_REPORT_CHARS} characters]")
                    .chars()
                    .count()
        );
    }

    #[test]
    fn fallback_report_names_the_exit_code_and_stderr() {
        let r = fallback_report(Some(2), "", "server failed to start");
        assert!(r.contains("did not write a report"), "{r}");
        assert!(r.contains("Exit code: 2"), "{r}");
        assert!(r.contains("server failed to start"), "{r}");
        let unknown = fallback_report(None, "partial output", "");
        assert!(unknown.contains("Exit code: unknown"), "{unknown}");
        assert!(unknown.contains("partial output"), "{unknown}");
    }

    #[test]
    fn the_audit_environment_drops_secrets_and_keeps_the_path() {
        let env = audit_env([
            (OsString::from("PATH"), OsString::from("/usr/bin")),
            (
                OsString::from("AGENTOS_HUB_TOKEN"),
                OsString::from("secret"),
            ),
            (OsString::from("OPENAI_API_KEY"), OsString::from("sk-test")),
        ]);
        assert!(
            !env.iter().any(|(k, _)| {
                let k = k.to_string_lossy();
                k.eq_ignore_ascii_case("AGENTOS_HUB_TOKEN")
                    || k.eq_ignore_ascii_case("OPENAI_API_KEY")
            }),
            "secrets leaked into the audit environment"
        );
        assert!(env.iter().any(|(k, v)| {
            k.to_string_lossy().eq_ignore_ascii_case("PATH") && v == &crate::procs::search_path()
        }));
        assert!(env.iter().any(|(k, v)| {
            k.to_string_lossy() == "AGENTOS_UNATTENDED" && v.to_string_lossy() == "1"
        }));
    }

    #[test]
    fn out_dir_sanitizes_the_mission_id() {
        let root = Path::new("/tmp/root");
        assert_eq!(out_dir(root, "M-12_ab"), root.join("qa").join("M-12_ab"));
        let odd = out_dir(root, "../x y");
        assert_eq!(odd.parent(), Some(root.join("qa").as_path()));
        assert_eq!(odd.file_name().unwrap().to_string_lossy(), "___x_y");
    }

    #[test]
    fn the_embedded_script_is_the_checked_in_audit() {
        assert_eq!(SCRIPT, include_str!("screenshot_qa.mjs"));
        assert!(SCRIPT.contains("Screenshot QA report"));
        assert!(SCRIPT.contains("DevToolsActivePort"));
        assert!(SCRIPT.contains("setDeviceMetricsOverride"));
        assert!(!SCRIPT.contains('\u{2014}') && !SCRIPT.contains('\u{2013}'));
    }
}
