//! The constitution gate: the AgentOS laws as checks on a pull request's diff, run by Studio
//! before the reviewer and again by the gatekeeper before any merge.
//!
//! Only lines the pull request adds are judged, so a repository's history never blocks new work.
//! Five rules:
//!
//! - **dash:** no em dash or en dash (Law 2).
//! - **placeholder:** no placeholder tags, stubbed macros or filler text (Law 2).
//! - **hidden_unicode:** no invisible characters that change how text reads: Unicode tag
//!   characters, zero-width characters and bidirectional controls.
//! - **secret:** nothing that looks like a credential (cloud keys, tokens, private keys, a
//!   quoted value assigned to a key, token, secret or password name). The finding never repeats
//!   the value.
//! - **docs:** code under `src/` or `src-tauri/src/` changed with no Markdown file in the same
//!   pull request (Law 5).
//!
//! A diff too large to read in full is a finding too: an unread line is not a passed line.
//! `scan_lines` is shared with the capability quarantine, which judges whole files.

use anyhow::Result;
use regex::Regex;
use serde::Serialize;
use std::sync::OnceLock;

/// The name a gate rejection is recorded under, as the reviewer of that round.
pub const REVIEWER: &str = "constitution-gate";
/// The marker `github::clip` appends when it cut a long output.
const TRIMMED: &str = "(output trimmed)";
const MAX_FINDINGS_IN_NOTE: usize = 40;
/// Added lines an ordinary mission's pull request may carry before the gate rejects it. kv
/// `gate.max_added_lines` overrides it; a mission created as a refactor is exempt.
pub const DEFAULT_MAX_ADDED_LINES: usize = 1500;
pub const MAX_ADDED_LINES_KEY: &str = "gate.max_added_lines";
/// What every worker brief says about the gate, so the first attempt can pass it.
pub const WORKER_RULES: &str = "\n\nBefore review, AgentOS Studio's constitution gate checks the lines your pull request adds: no em or en dashes, no placeholder tags or stubbed code, no hidden Unicode, no credentials, and when code under src/ or src-tauri/src/ changes, a Markdown file (README or docs) changes in the same pull request. It also rejects a diff that removes test functions or test files without adding at least as many, a diff that adds more than the configured line cap unless the mission is a refactor, and hard-coded hex colors outside token definitions when the repository has a DESIGN.md at its root. A finding sends the work back to you.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub rule: String,
    pub path: String,
    /// 1-based line in the new file, when the finding is about one line.
    pub line: Option<u32>,
    pub detail: String,
}

/// One file of a unified diff, reduced to what the gate reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    /// Added lines with their line number in the new file.
    pub added: Vec<(u32, String)>,
    /// Removed lines with their line number in the old file.
    pub removed: Vec<(u32, String)>,
    pub deleted: bool,
    pub created: bool,
    pub binary: bool,
}

/// Parse `git diff` / `gh pr diff` output. Pure.
pub fn parse_diff(diff: &str) -> Vec<ChangedFile> {
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut old_no: u32 = 0;
    let mut new_no: u32 = 0;
    for raw in diff.lines() {
        if let Some(rest) = raw.strip_prefix("diff --git ") {
            // `a/<path> b/<path>`; the b side is refined by the +++ line when present.
            let path = rest
                .rsplit_once(" b/")
                .map(|(_, b)| b.to_string())
                .unwrap_or_default();
            files.push(ChangedFile {
                path,
                ..Default::default()
            });
            continue;
        }
        let Some(f) = files.last_mut() else {
            continue;
        };
        if raw.starts_with("+++ ") {
            match raw.trim_start_matches("+++ ").trim() {
                "/dev/null" => f.deleted = true,
                p => f.path = p.strip_prefix("b/").unwrap_or(p).to_string(),
            }
            continue;
        }
        if let Some(rest) = raw.strip_prefix("--- ") {
            if rest.trim() == "/dev/null" {
                f.created = true;
            }
            continue;
        }
        if raw.starts_with("Binary files ") || raw.starts_with("GIT binary patch") {
            f.binary = true;
            continue;
        }
        if let Some(h) = raw.strip_prefix("@@ ") {
            // @@ -a,b +c,d @@
            for t in h.split_whitespace() {
                if let Some(v) = t.strip_prefix('-') {
                    old_no = v
                        .split(',')
                        .next()
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(1);
                } else if let Some(v) = t.strip_prefix('+') {
                    new_no = v
                        .split(',')
                        .next()
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(1);
                    break;
                }
            }
            continue;
        }
        if let Some(added) = raw.strip_prefix('+') {
            f.added.push((new_no, added.to_string()));
            new_no += 1;
        } else if let Some(removed) = raw.strip_prefix('-') {
            f.removed.push((old_no, removed.to_string()));
            old_no += 1;
        } else if raw.starts_with(' ') {
            old_no += 1;
            new_no += 1;
        }
    }
    files
}

fn re(
    cell: &'static OnceLock<Vec<(&'static str, Regex)>>,
    src: &[(&'static str, &str)],
) -> &'static [(&'static str, Regex)] {
    cell.get_or_init(|| {
        src.iter()
            .map(|(name, p)| (*name, Regex::new(p).expect("gate pattern compiles")))
            .collect()
    })
}

/// Placeholder tags, written so this file does not contain the words it looks for.
fn placeholders() -> &'static [(&'static str, Regex)] {
    static C: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    re(
        &C,
        &[
            ("a to-do tag", r"\bT[O]DO\b"),
            ("a fix-me tag", r"\bFIXM[E]\b"),
            ("an XXX tag", r"\bX[X]X\b"),
            ("a TBD tag", r"\bTB[D]\b"),
            ("a stubbed todo macro", r"\btod[o]!\s*\("),
            ("a stubbed unimplemented macro", r"\bunimplemente[d]!\s*\("),
            ("filler text", r"(?i)\blore[m] ipsum\b"),
        ],
    )
}

fn secrets() -> &'static [(&'static str, Regex)] {
    static C: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    re(
        &C,
        &[
            ("an AWS access key", r"\bAKIA[0-9A-Z]{16}\b"),
            ("a GitHub token", r"\bgh[pousr]_[A-Za-z0-9]{36,}"),
            ("a GitHub token", r"\bgithub_pat_[A-Za-z0-9_]{40,}"),
            ("an Anthropic key", r"\bsk-ant-[A-Za-z0-9_\-]{20,}"),
            ("an OpenAI style key", r"\bsk-(?:proj-)?[A-Za-z0-9_\-]{32,}"),
            ("a Slack token", r"\bxox[baprs]-[A-Za-z0-9\-]{10,}"),
            ("a Google API key", r"\bAIza[0-9A-Za-z_\-]{35}"),
            ("a Notion token", r"\b(?:secret|ntn)_[A-Za-z0-9]{40,}"),
            ("a private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----"),
            (
                "a quoted credential",
                r#"(?i)\b(?:api[_\-]?key|secret|token|password|passwd)\b["']?\s*[:=]\s*["'][A-Za-z0-9_\-+/=.]{16,}["']"#,
            ),
        ],
    )
}

/// Rules only `redact` applies on top of `secrets`: unquoted upper-case env assignments (a read
/// `.env`)
/// and authorization headers echoed by a tool. The diff gate keeps its narrower set.
fn redact_extra() -> &'static [(&'static str, Regex)] {
    static C: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    re(
        &C,
        &[
            (
                "an authorization header",
                r"(?i)\b(?:authorization|proxy-authorization)\b\s*[:=]\s*(?:bearer|basic|token)?\s*[A-Za-z0-9_\-+/=.~]{8,}",
            ),
            ("a bearer token", r"(?i)\bbearer\s+[A-Za-z0-9_\-+/=.~]{16,}"),
            (
                "a credential assignment",
                r#"\b[A-Z0-9_]*(?:API_?KEY|SECRET|TOKEN|PASSWORD|PASSWD|_PAT)[A-Z0-9_]*["']?\s*[:=]\s*["']?[A-Za-z0-9_\-+/=.]{12,}["']?"#,
            ),
        ],
    )
}

/// Replace every credential-shaped span with `[redacted: <kind>]`. Shares its rules with the
/// diff gate, so the ledger and the gate cannot drift apart. Pure.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    for (kind, r) in secrets().iter().chain(redact_extra().iter()) {
        if r.is_match(&out) {
            out = r
                .replace_all(&out, format!("[redacted: {kind}]").as_str())
                .into_owned();
        }
    }
    out
}

/// Characters that hide text or reorder it on screen. Pure.
pub fn hidden_char(c: char) -> Option<&'static str> {
    match c as u32 {
        0xE0000..=0xE007F => Some("a Unicode tag character"),
        0x200B..=0x200D | 0x2060 | 0xFEFF => Some("a zero-width character"),
        0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069 => Some("a bidirectional control"),
        _ => None,
    }
}

fn is_lockfile(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(
        name,
        "package-lock.json"
            | "Cargo.lock"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "poetry.lock"
            | "uv.lock"
    )
}

/// Judge some lines of one file against the dash, placeholder, hidden-character and secret
/// rules. Pure; the capability quarantine calls it with every line of a file.
pub fn scan_lines<'a>(path: &str, lines: impl IntoIterator<Item = (u32, &'a str)>) -> Vec<Finding> {
    let mut out = Vec::new();
    let lock = is_lockfile(path);
    let mut push = |rule: &str, line: u32, detail: String| {
        out.push(Finding {
            rule: rule.into(),
            path: path.to_string(),
            line: Some(line),
            detail,
        })
    };
    for (n, text) in lines {
        if !lock {
            if text.contains('\u{2014}') || text.contains('\u{2013}') {
                push("dash", n, "an em dash or en dash".into());
            }
            for (what, r) in placeholders() {
                if r.is_match(text) {
                    push("placeholder", n, (*what).into());
                }
            }
            let mut seen: Vec<&str> = Vec::new();
            for (i, c) in text.chars().enumerate() {
                // A byte order mark that opens a file is an encoding marker, not hidden text.
                if i == 0 && n == 1 && c == '\u{FEFF}' {
                    continue;
                }
                if let Some(what) = hidden_char(c) {
                    if !seen.contains(&what) {
                        seen.push(what);
                        push("hidden_unicode", n, format!("{what} (U+{:04X})", c as u32));
                    }
                }
            }
        }
        for (what, r) in secrets() {
            if let Some(m) = r.find(text) {
                let start: String = m.as_str().chars().take(4).collect();
                push("secret", n, format!("{what} ({start}...)"));
                break;
            }
        }
    }
    out
}

fn is_code(path: &str) -> bool {
    path.starts_with("src/") || path.starts_with("src-tauri/src/")
}

fn hex_color() -> &'static Regex {
    static C: OnceLock<Regex> = OnceLock::new();
    C.get_or_init(|| {
        Regex::new(r"#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{3,4})\b")
            .expect("hex color pattern compiles")
    })
}

/// Files whose added lines are judged for hard-coded colors when the repository has a DESIGN.md:
/// stylesheets, markup and component sources. Pure.
pub fn is_design_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    matches!(
        ext,
        "css"
            | "scss"
            | "sass"
            | "less"
            | "styl"
            | "html"
            | "tsx"
            | "jsx"
            | "vue"
            | "svelte"
            | "astro"
            | "ts"
            | "js"
    )
}

/// Files that hold token definitions, so hex values there are the tokens themselves. Pure.
pub fn is_token_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    name.contains("token")
        || (name.starts_with("tailwind.config.")
            && (name.ends_with(".js")
                || name.ends_with(".ts")
                || name.ends_with(".cjs")
                || name.ends_with(".mjs")))
}

/// A line that only comments text, or defines a CSS custom property, is not a hard-coded color in
/// the sense of the design contract. Pure.
fn is_color_exempt(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("//")
        || t.starts_with("/*")
        || t.starts_with('*')
        || t.starts_with("<!--")
        || (t.starts_with("--") && t.contains(':'))
}

/// Hard-coded hex colors in added lines of a design change, when the repository has DESIGN.md.
/// One finding per line, at its first hex value. Pure.
pub fn design_token_findings(files: &[ChangedFile]) -> Vec<Finding> {
    let mut out = Vec::new();
    for f in files
        .iter()
        .filter(|f| !f.binary && !f.deleted && is_design_file(&f.path) && !is_token_file(&f.path))
    {
        for (n, text) in &f.added {
            if is_color_exempt(text) {
                continue;
            }
            let Some(m) = hex_color().find(text) else {
                continue;
            };
            let before = text[..m.start()].chars().next_back();
            if matches!(before, Some(c) if c.is_alphanumeric() || c == '&' || c == '/' || c == '\\')
            {
                continue;
            }
            out.push(Finding {
                rule: "design_tokens".into(),
                path: f.path.clone(),
                line: Some(*n),
                detail: format!(
                    "hard-coded color {}; use a design token from DESIGN.md or define a new token in the token file",
                    m.as_str()
                ),
            });
        }
    }
    out
}

/// Does a repository folder carry the DESIGN.md design contract at its root? Pure over the path.
pub fn has_design_contract(dir: &std::path::Path) -> bool {
    dir.join("DESIGN.md").is_file()
}

/// Does this path name a test file in any of the layouts the fleet uses? Pure.
pub fn is_test_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    let name = segments.last().copied().unwrap_or("");
    let in_test_dir = segments[..segments.len().saturating_sub(1)]
        .iter()
        .any(|s| matches!(*s, "tests" | "__tests__" | "test"));
    let original_name = path.rsplit('/').next().unwrap_or(path);
    in_test_dir
        || name.ends_with("_test.rs")
        || name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || (name.starts_with("test_") && name.ends_with(".py"))
        || name.contains(".test.")
        || name.contains(".spec.")
        || original_name.ends_with("Test.java")
        || original_name.ends_with("Tests.java")
        || original_name.ends_with("Test.kt")
}

fn test_markers() -> &'static [Regex] {
    static C: OnceLock<Vec<Regex>> = OnceLock::new();
    C.get_or_init(|| {
        [
            r"^\s*#\[(?:\w+::)*test\b",
            r"^\s*(?:async\s+)?def\s+test_\w*\s*\(",
            r"^func\s+Test\w*\s*\(",
            r"^\s*(?:it|test)(?:\.(?:only|skip|concurrent|each\s*\([^)]*\)))?\s*\(",
            r"^\s*@Test\b",
            r"^\s*\[(?:Test|Fact|Theory|TestMethod)(?:\([^)]*\))?\]",
        ]
        .iter()
        .map(|p| Regex::new(p).expect("test marker compiles"))
        .collect()
    })
}

/// How many test function declarations one line carries. Pure.
pub fn test_marker_count(text: &str) -> u32 {
    test_markers().iter().filter(|r| r.is_match(text)).count() as u32
}

/// Every rule over a parsed diff with the default cap and no refactor exemption. Pure.
pub fn scan(files: &[ChangedFile]) -> Vec<Finding> {
    scan_with(files, DEFAULT_MAX_ADDED_LINES, false)
}

/// Every rule over a parsed diff, with the added-line cap and the refactor exemption. Pure.
pub fn scan_with(files: &[ChangedFile], max_added_lines: usize, refactor: bool) -> Vec<Finding> {
    scan_with_design(files, max_added_lines, refactor, false)
}

/// Every rule over a parsed diff, including the DESIGN.md token check when the repository has
/// that contract. Pure.
pub fn scan_with_design(
    files: &[ChangedFile],
    max_added_lines: usize,
    refactor: bool,
    has_design_md: bool,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut added_lines = 0usize;
    let mut removed_tests = 0u32;
    let mut added_tests = 0u32;
    let mut removed_test_path: Option<&str> = None;
    let mut deleted_test_files: Vec<&str> = Vec::new();
    let mut created_test_files: Vec<&str> = Vec::new();
    if has_design_md {
        out.extend(design_token_findings(files));
    }
    for f in files.iter().filter(|f| !f.binary) {
        if !f.deleted {
            out.extend(scan_lines(
                &f.path,
                f.added.iter().map(|(n, t)| (*n, t.as_str())),
            ));
            if !is_lockfile(&f.path) {
                added_lines += f.added.len();
            }
        }
        let af: u32 = f.added.iter().map(|(_, t)| test_marker_count(t)).sum();
        let rf: u32 = f.removed.iter().map(|(_, t)| test_marker_count(t)).sum();
        added_tests += af;
        removed_tests += rf;
        if rf > 0 && removed_test_path.is_none() {
            removed_test_path = Some(&f.path);
        }
        if is_test_file(&f.path) {
            if f.deleted {
                deleted_test_files.push(&f.path);
            }
            if f.created {
                created_test_files.push(&f.path);
            }
        }
    }
    if removed_tests > added_tests {
        out.push(Finding {
            rule: "tests_removed".into(),
            path: removed_test_path.unwrap_or_default().to_string(),
            line: None,
            detail: format!(
                "removes {removed_tests} test function(s) and adds {added_tests}; a pull request may not drop tests without adding at least as many"
            ),
        });
    }
    if deleted_test_files.len() > created_test_files.len() {
        out.push(Finding {
            rule: "tests_removed".into(),
            path: deleted_test_files[0].to_string(),
            line: None,
            detail: format!(
                "deletes {} test file(s) and adds {}; a pull request may not drop tests without adding at least as many",
                deleted_test_files.len(),
                created_test_files.len()
            ),
        });
    }
    if !refactor && added_lines > max_added_lines {
        out.push(Finding {
            rule: "diff_size".into(),
            path: String::new(),
            line: None,
            detail: format!(
                "adds {added_lines} lines, above the cap of {max_added_lines}; split the pull request or mark the mission as a refactor"
            ),
        });
    }
    let code: Vec<&str> = files
        .iter()
        .filter(|f| is_code(&f.path))
        .map(|f| f.path.as_str())
        .collect();
    let docs = files.iter().any(|f| f.path.to_lowercase().ends_with(".md"));
    if !code.is_empty() && !docs {
        out.push(Finding {
            rule: "docs".into(),
            path: code[0].to_string(),
            line: None,
            detail: format!(
                "{} code file(s) under src changed and no Markdown file did; update the README or docs in the same pull request",
                code.len()
            ),
        });
    }
    out
}

/// The gate over raw diff text, including the rule that an unread diff does not pass. Pure.
pub fn check_diff(diff: &str) -> Vec<Finding> {
    check_diff_with(diff, DEFAULT_MAX_ADDED_LINES, false)
}

/// The gate over raw diff text with an explicit added-line cap and refactor exemption. Pure.
pub fn check_diff_with(diff: &str, max_added_lines: usize, refactor: bool) -> Vec<Finding> {
    check_diff_with_design(diff, max_added_lines, refactor, false)
}

/// The gate over raw diff text, with the DESIGN.md token check when the repository has that
/// contract. Pure.
pub fn check_diff_with_design(
    diff: &str,
    max_added_lines: usize,
    refactor: bool,
    has_design_md: bool,
) -> Vec<Finding> {
    let mut out = scan_with_design(&parse_diff(diff), max_added_lines, refactor, has_design_md);
    if diff.trim_end().ends_with(TRIMMED) {
        out.push(Finding {
            rule: "too_large".into(),
            path: String::new(),
            line: None,
            detail: "the diff is too large to read in full, so the unread part cannot pass; split the pull request".into(),
        });
    }
    out
}

/// The added-line cap from kv `gate.max_added_lines`, or the default when unset or invalid.
pub fn max_added_lines() -> usize {
    crate::store::open()
        .ok()
        .and_then(|c| crate::store::kv_get(&c, MAX_ADDED_LINES_KEY).ok().flatten())
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_MAX_ADDED_LINES)
}

/// The gate for a mission kind and whether the repository has a DESIGN.md contract.
pub fn check_diff_in(diff: &str, mission_kind: &str, has_design_md: bool) -> Vec<Finding> {
    check_diff_with_design(
        diff,
        max_added_lines(),
        mission_kind == crate::missions::KIND_REFACTOR,
        has_design_md,
    )
}

/// The gate for a mission kind: the configured cap, and a mission created as a refactor is
/// exempt from the added-line cap.
pub fn check_diff_for(diff: &str, mission_kind: &str) -> Vec<Finding> {
    check_diff_in(diff, mission_kind, false)
}

/// The note a gate rejection carries back to the implementer. Pure.
pub fn note(findings: &[Finding]) -> String {
    let mut s = format!(
        "Constitution gate: {} finding(s). Fix them on the same branch; the reviewer runs once the gate passes.\n",
        findings.len()
    );
    for f in findings.iter().take(MAX_FINDINGS_IN_NOTE) {
        let at = match (f.path.is_empty(), f.line) {
            (true, _) => String::new(),
            (false, Some(n)) => format!("{}:{n} ", f.path),
            (false, None) => format!("{} ", f.path),
        };
        s.push_str(&format!("- {at}{}: {}\n", f.rule, f.detail));
    }
    if findings.len() > MAX_FINDINGS_IN_NOTE {
        s.push_str(&format!(
            "- and {} more\n",
            findings.len() - MAX_FINDINGS_IN_NOTE
        ));
    }
    s
}

/// Read a pull request's diff through `gh` and judge it.
pub fn check_pr(repo_with_owner: &str, number: u64) -> Result<Vec<Finding>> {
    check_pr_for(repo_with_owner, number, crate::missions::KIND_WORK)
}

/// Read a pull request's diff through `gh` and judge it for a mission of this kind.
pub fn check_pr_for(
    repo_with_owner: &str,
    number: u64,
    mission_kind: &str,
) -> Result<Vec<Finding>> {
    check_pr_for_design(repo_with_owner, number, mission_kind, false)
}

/// Read a pull request's diff through `gh` and judge it for a mission of this kind, applying the
/// DESIGN.md token check when the repository carries that contract.
pub fn check_pr_for_design(
    repo_with_owner: &str,
    number: u64,
    mission_kind: &str,
    has_design_md: bool,
) -> Result<Vec<Finding>> {
    let diff = crate::github::pr_diff(repo_with_owner, number)?;
    let mut out = check_diff_in(&diff, mission_kind, has_design_md);
    // Beyond B6: on Studio itself, the paths that keep the fleet honest are fenced off.
    out.extend(crate::self_build::protected_findings(
        repo_with_owner,
        &parse_diff(&diff),
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff_of(path: &str, added: &[&str]) -> String {
        let mut d = format!(
            "diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,1 +1,{} @@\n context\n",
            added.len() + 1
        );
        for a in added {
            d.push('+');
            d.push_str(a);
            d.push('\n');
        }
        d
    }

    #[test]
    fn only_added_lines_are_judged_with_their_line_numbers() {
        let d = "diff --git a/README.md b/README.md\n--- a/README.md\n+++ b/README.md\n@@ -10,3 +10,4 @@\n keep\n-old \u{2014} line\n+new line\n keep\n+second \u{2014} added\n";
        let files = parse_diff(d);
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].added,
            vec![
                (11, "new line".to_string()),
                (13, "second \u{2014} added".to_string())
            ]
        );
        let f = check_diff(d);
        assert_eq!(f.len(), 1, "the removed dash is not judged: {f:?}");
        assert_eq!((f[0].rule.as_str(), f[0].line), ("dash", Some(13)));
    }

    #[test]
    fn dashes_placeholders_and_hidden_characters_are_found() {
        let tag = format!("// {}{}: wire this", "TO", "DO");
        let stub = format!("fn f() {{ {}!() }}", "todo");
        let hidden = format!("let a = 1;{}", '\u{E0041}');
        let bidi = format!("x{}y", '\u{202E}');
        let d = diff_of(
            "docs/X.md",
            &[
                "fine \u{2013} not",
                &tag,
                &stub,
                &hidden,
                &bidi,
                "placeholder=\"Filter notes\"",
            ],
        );
        let f = check_diff(&d);
        let rules: Vec<&str> = f.iter().map(|x| x.rule.as_str()).collect();
        assert_eq!(rules.iter().filter(|r| **r == "dash").count(), 1);
        assert_eq!(rules.iter().filter(|r| **r == "placeholder").count(), 2);
        assert_eq!(rules.iter().filter(|r| **r == "hidden_unicode").count(), 2);
        assert!(f.iter().any(|x| x.detail.contains("U+E0041")));
        // An HTML placeholder attribute is ordinary UI text, not a placeholder marker.
        assert!(!f.iter().any(|x| x.line == Some(7)));
    }

    #[test]
    fn secrets_are_found_and_never_repeated() {
        let aws = format!("key = {}{}", "AKIA", "ABCDEFGHIJKLMNOP");
        let gh = format!("{}{}", "ghp_", "a".repeat(36));
        let quoted = format!("\"api_key\": \"{}\"", "Z9".repeat(10));
        let pem = format!("-----BEGIN RSA {} KEY-----", "PRIVATE");
        let d = diff_of(
            "config/app.json",
            &[&aws, &gh, &quoted, &pem, "token = os.environ[\"TOKEN\"]"],
        );
        let f = check_diff(&d);
        let secrets: Vec<&Finding> = f.iter().filter(|x| x.rule == "secret").collect();
        assert_eq!(secrets.len(), 4, "{f:?}");
        for s in &secrets {
            assert!(!s.detail.contains("ABCDEFGHIJKLMNOP") && !s.detail.contains(&"a".repeat(36)));
        }
        // Lock files are full of hashes; only the secret rule reads them.
        let lock = diff_of(
            "package-lock.json",
            &["\"integrity\": \"sha512-abc\u{2014}\""],
        );
        assert!(check_diff(&lock).is_empty());
    }

    #[test]
    fn redact_replaces_credentials_and_keeps_prose() {
        let gh = format!("ghp_{}", "x".repeat(36));
        let env = format!("GITHUB_TOKEN={}", "q".repeat(20));
        let text = format!(
            "pushed with {gh}\n{env}\nAuthorization: Bearer {}",
            "t".repeat(24)
        );
        let r = redact(&text);
        assert!(!r.contains(&gh) && !r.contains(&"q".repeat(20)) && !r.contains(&"t".repeat(24)));
        assert!(r.contains("[redacted: a GitHub token]"), "{r}");
        let prose = "path: src-tauri/src/budget.rs and tokens_before: 1200 stay as written";
        assert_eq!(redact(prose), prose);
    }

    #[test]
    fn code_under_src_needs_a_docs_change_in_the_same_pull_request() {
        let code = diff_of("src-tauri/src/x.rs", &["pub fn x() {}"]);
        let f = check_diff(&code);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].rule, "docs");
        let with_docs = format!("{code}{}", diff_of("docs/X.md", &["Explains x."]));
        assert!(check_diff(&with_docs).is_empty());
        // Code outside src (a sandbox lib.js, a test) does not need docs.
        assert!(check_diff(&diff_of("lib.js", &["module.exports = {}"])).is_empty());
        assert!(check_diff(&diff_of("src-tauri/tests/t.rs", &["#[test] fn t() {}"])).is_empty());
    }

    #[test]
    fn a_trimmed_diff_does_not_pass_and_the_note_lists_findings() {
        let d = format!("{}\n(output trimmed)", diff_of("docs/X.md", &["ok"]));
        let f = check_diff(&d);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].rule, "too_large");
        let n = note(&[Finding {
            rule: "dash".into(),
            path: "a.md".into(),
            line: Some(3),
            detail: "an em dash or en dash".into(),
        }]);
        assert!(n.starts_with("Constitution gate: 1 finding(s)."));
        assert!(n.contains("- a.md:3 dash: an em dash or en dash"));
        let mut many = Vec::new();
        for i in 0..45 {
            many.push(Finding {
                rule: "dash".into(),
                path: "a.md".into(),
                line: Some(i),
                detail: "x".into(),
            });
        }
        assert!(note(&many).contains("- and 5 more"));
    }

    /// Real pull requests through `gh`: prints every finding so false positives show up.
    /// Run: cargo test --lib constitution_gate::tests::real_pull_requests -- --ignored --nocapture
    #[test]
    #[ignore = "reads real pull requests through gh"]
    fn real_pull_requests() {
        let prs = std::env::var("GATE_PRS").unwrap_or_else(|_| {
            "konethegreat/agentos-studio#125,konethegreat/agentos-studio#126,konethegreat/agentos-studio#127,konethegreat/agentos-studio#129,konethegreat/agentos-sandbox-1#16".into()
        });
        for pr in prs.split(',') {
            let (repo, n) = pr.split_once('#').unwrap();
            let f = check_pr(repo, n.parse().unwrap()).unwrap();
            println!("{pr}: {} finding(s)", f.len());
            for x in &f {
                println!("  {}:{:?} {} {}", x.path, x.line, x.rule, x.detail);
            }
        }
    }

    #[test]
    fn binary_and_deleted_files_are_skipped_and_a_bom_is_allowed() {
        let d = "diff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\ndiff --git a/old.md b/old.md\n--- a/old.md\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n";
        let files = parse_diff(d);
        assert!(files[0].binary && files[1].deleted);
        assert!(check_diff(d).is_empty());
        let bom = diff_of("docs/new.md", &[]).replace(
            "@@ -1,1 +1,1 @@\n context\n",
            "@@ -0,0 +1,1 @@\n+\u{FEFF}# Title\n",
        );
        assert!(check_diff(&bom).is_empty(), "{:?}", check_diff(&bom));
    }

    fn diff_with_changes(path: &str, removed: &[&str], added: &[&str]) -> String {
        let mut d = format!(
            "diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{} +1,{} @@\n",
            removed.len() + 1,
            added.len() + 1
        );
        for r in removed {
            d.push('-');
            d.push_str(r);
            d.push('\n');
        }
        d.push_str(" context\n");
        for a in added {
            d.push('+');
            d.push_str(a);
            d.push('\n');
        }
        d
    }

    #[test]
    fn the_parser_keeps_removed_lines_and_new_file_flags() {
        let d = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -10,3 +10,2 @@\n keep\n-gone\n+new\n";
        let files = parse_diff(d);
        assert_eq!(files[0].removed, vec![(11, "gone".to_string())]);
        assert_eq!(files[0].added, vec![(11, "new".to_string())]);
        assert!(!files[0].created && !files[0].deleted);
        let created = "diff --git a/tests/new.rs b/tests/new.rs\n--- /dev/null\n+++ b/tests/new.rs\n@@ -0,0 +1,1 @@\n+fn t() {}\n";
        assert!(parse_diff(created)[0].created);
        let deleted = "diff --git a/tests/old.rs b/tests/old.rs\n--- a/tests/old.rs\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-fn t() {}\n";
        let f = parse_diff(deleted);
        assert!(f[0].deleted && !f[0].created);
        assert_eq!(f[0].removed.len(), 1);
    }

    #[test]
    fn a_removed_test_must_be_replaced_by_another() {
        let removed = diff_with_changes(
            "src-tauri/tests/t.rs",
            &["#[test]", "fn old() {}"],
            &["fn helper() {}"],
        );
        let f = check_diff(&removed);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].rule, "tests_removed");
        assert!(f[0]
            .detail
            .contains("removes 1 test function(s) and adds 0"));
        // A test rewritten in place is a replacement, not a removal.
        let rewritten = diff_with_changes(
            "src-tauri/tests/t.rs",
            &["#[test]", "fn old() {}"],
            &["#[test]", "fn new() {}"],
        );
        assert!(
            check_diff(&rewritten).is_empty(),
            "{:?}",
            check_diff(&rewritten)
        );
        // Removing a test in one file and adding it in another is a move, not a removal.
        let moved = format!(
            "{}{}",
            diff_with_changes("src-tauri/tests/a.rs", &["#[test]", "fn a() {}"], &[]),
            diff_with_changes("src-tauri/tests/b.rs", &[], &["#[test]", "fn a() {}"])
        );
        assert!(check_diff(&moved).is_empty(), "{:?}", check_diff(&moved));
        // Other layouts: a JS test removed without a replacement fails too.
        let js = diff_with_changes("web/a.ts", &["it(\"works\", () => {})"], &[]);
        assert!(check_diff(&js).iter().any(|x| x.rule == "tests_removed"));
        assert!(test_marker_count("#[tokio::test]") == 1);
        assert!(test_marker_count("def test_login():") == 1);
        assert!(test_marker_count("func TestLogin(t *testing.T) {") == 1);
        assert!(test_marker_count("fn ordinary() {}") == 0);
    }

    #[test]
    fn a_deleted_test_file_must_be_replaced_by_a_new_one() {
        let deleted = "diff --git a/tests/old.rs b/tests/old.rs\n--- a/tests/old.rs\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-#[test]\n-fn old() {}\n";
        let f = check_diff(deleted);
        assert!(
            f.iter()
                .any(|x| x.rule == "tests_removed" && x.path == "tests/old.rs"),
            "{f:?}"
        );
        let replaced = format!(
            "{deleted}diff --git a/tests/new.rs b/tests/new.rs\n--- /dev/null\n+++ b/tests/new.rs\n@@ -0,0 +1,2 @@\n+#[test]\n+fn new() {{}}\n"
        );
        assert!(
            check_diff(&replaced).is_empty(),
            "{:?}",
            check_diff(&replaced)
        );
        assert!(is_test_file("src-tauri/tests/thing.rs"));
        assert!(is_test_file("web/src/Thing.test.tsx"));
        assert!(is_test_file("web/src/Thing.spec.js"));
        assert!(is_test_file("scripts/test_runner.py"));
        assert!(is_test_file("pkg/thing_test.go"));
        assert!(!is_test_file("src-tauri/src/lib.rs"));
        assert!(!is_test_file("docs/testing.md"));
    }

    #[test]
    fn an_oversized_diff_is_rejected_unless_the_mission_is_a_refactor() {
        let lines: Vec<String> = (0..12).map(|i| format!("line {i}")).collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        let d = diff_of("docs/big.md", &refs);
        let f = check_diff_with(&d, 10, false);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].rule, "diff_size");
        assert!(f[0].detail.contains("adds 12 lines, above the cap of 10"));
        assert!(
            check_diff_with(&d, 10, true).is_empty(),
            "a refactor mission is exempt"
        );
        assert!(
            check_diff_with(&d, 12, false).is_empty(),
            "at the cap is fine"
        );
        // The isolated test store reads the cap from kv and falls back when it is invalid.
        let dir = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(dir.path().join("studio.db")));
        assert_eq!(max_added_lines(), DEFAULT_MAX_ADDED_LINES);
        let c = crate::store::open().unwrap();
        crate::store::kv_set(&c, MAX_ADDED_LINES_KEY, "15").unwrap();
        assert_eq!(max_added_lines(), 15);
        crate::store::kv_set(&c, MAX_ADDED_LINES_KEY, "not a number").unwrap();
        assert_eq!(max_added_lines(), DEFAULT_MAX_ADDED_LINES);
        drop(c);
        crate::store::set_test_db(None);
    }

    #[test]
    fn hard_coded_colors_are_findings_only_under_a_design_contract() {
        let d = format!(
            "{}{}",
            diff_of("src/App.tsx", &["const c = \"#ff0000\";"]),
            diff_of("docs/NOTE.md", &["updated"])
        );
        let none = check_diff_with_design(&d, 1500, false, false);
        assert!(
            none.iter().all(|f| f.rule != "design_tokens"),
            "a repository without DESIGN.md keeps no token rule: {none:?}"
        );
        let f: Vec<Finding> = check_diff_with_design(&d, 1500, false, true)
            .into_iter()
            .filter(|f| f.rule == "design_tokens")
            .collect();
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].rule, "design_tokens");
        assert_eq!(f[0].path, "src/App.tsx");
        assert_eq!(f[0].line, Some(2));
        assert!(f[0].detail.contains("#ff0000"), "{}", f[0].detail);

        let short = format!(
            "{}{}",
            diff_of("src/index.css", &[".x { border: 1px solid #abc; }"]),
            diff_of("docs/NOTE.md", &["updated"])
        );
        let f: Vec<Finding> = check_diff_with_design(&short, 1500, false, true)
            .into_iter()
            .filter(|f| f.rule == "design_tokens")
            .collect();
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].detail.contains("#abc"));

        let long = format!(
            "{}{}",
            diff_of("src/lib/ui.ts", &["export const glow = \"#0a0b0c80\";"]),
            diff_of("docs/NOTE.md", &["updated"])
        );
        let f: Vec<Finding> = check_diff_with_design(&long, 1500, false, true)
            .into_iter()
            .filter(|f| f.rule == "design_tokens")
            .collect();
        assert_eq!(f.len(), 1, "{f:?}");
        assert!(f[0].detail.contains("#0a0b0c80"));
    }

    #[test]
    fn tokens_comments_and_non_design_files_are_exempt_from_the_color_rule() {
        let defs = format!(
            "{}{}",
            diff_of(
                "src/index.css",
                &[
                    ":root {",
                    "  --color-accent: #ff6a00;",
                    "}",
                    "// #ff6a00 in a comment",
                    "/* #ff6a00 in a block comment */",
                ],
            ),
            diff_of("docs/NOTE.md", &["updated"])
        );
        assert!(design_token_findings(&parse_diff(&defs)).is_empty());
        assert!(check_diff_with_design(&defs, 1500, false, true)
            .iter()
            .all(|f| f.rule != "design_tokens"));

        let token_file = diff_of("src/design-tokens.css", &[".accent { color: #ff6a00; }"]);
        assert!(design_token_findings(&parse_diff(&token_file)).is_empty());

        let docs = diff_of("README.md", &["The brand color is #ff6a00."]);
        assert!(design_token_findings(&parse_diff(&docs)).is_empty());

        let fragment = diff_of(
            "src/App.tsx",
            &["const url = \"https://example.com/#ff6a00\";"],
        );
        assert!(design_token_findings(&parse_diff(&fragment)).is_empty());
    }

    #[test]
    fn a_repository_carries_the_design_contract_when_design_md_exists_at_its_root() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_design_contract(dir.path()));
        std::fs::write(dir.path().join("DESIGN.md"), "# Design\n").unwrap();
        assert!(has_design_contract(dir.path()));
    }
}
