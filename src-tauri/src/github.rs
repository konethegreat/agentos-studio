//! GitHub through the `gh` CLI: auth, repos, branches, commits, pull requests (diff,
//! checks, review, merge, create), issues (create, comment, close) and Actions runs (logs,
//! rerun). Every call passes arguments as an argv array (no shell), validates repository
//! names, numbers and branch names, and sends free text through stdin. Writes go through
//! the permission guard and the audit log.

use std::path::Path;
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};

use crate::{permissions, procs};

const LIMIT: Duration = Duration::from_secs(90);
const MAX_TEXT: usize = 400 * 1024;

pub fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let ok = |s: Option<&str>| {
        s.is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 100
                && !s.starts_with('.')
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

pub fn valid_branch(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 200
        && !b.starts_with('-')
        && !b.contains("..")
        && b.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

fn repo_arg(repo: &str) -> Result<&str> {
    if valid_repo(repo) {
        Ok(repo)
    } else {
        bail!("Invalid repository name {repo:?} (expected owner/name)")
    }
}

/// `owner/name` for a mission's repository. Missions store the Hermes project slug, which `gh -R`
/// does not accept, so a slug is resolved through the project folder's remote.
pub fn name_with_owner(repo: &str) -> Result<String> {
    if valid_repo(repo) {
        return Ok(repo.to_string());
    }
    let dir = crate::review_agent::project_dir(repo)
        .filter(|d| d.is_dir())
        .ok_or_else(|| anyhow!("repository '{repo}' is not owner/name or a known project"))?;
    let out = gh(
        &[
            "repo",
            "view",
            "--json",
            "nameWithOwner",
            "-q",
            ".nameWithOwner",
        ],
        None,
        Some(&dir),
    )?;
    let name = out.trim().to_string();
    if !valid_repo(&name) {
        bail!("gh could not name the remote of {}", dir.display());
    }
    Ok(name)
}

/// kv key holding when a gh call first failed because the sign-in was expired or revoked. One
/// notice stands while this is set; the first successful gh call clears it.
pub const AUTH_BROKEN_KEY: &str = "github.auth_broken";

/// A sign-in the owner must renew: a keyring token that no longer works, a 401 from the API, or a
/// push rejected for bad credentials. A machine that never signed in is not expired.
fn expired(msg: &str) -> bool {
    let m = msg.to_lowercase();
    [
        "keyring is invalid",
        "bad credentials",
        "http 401",
        "invalid username or token",
        "authentication failed",
    ]
    .iter()
    .any(|s| m.contains(s))
}

/// True when a gh call failed for a sign-in reason, expired or never made. The strings are the
/// ones gh and git print. Pure.
pub fn auth_failure(msg: &str) -> bool {
    let m = msg.to_lowercase();
    expired(msg) || m.contains("gh auth login") || m.contains("not logged")
}

/// The sentence a dead sign-in reports, with the fix. Pure.
pub fn auth_hint(detail: &str) -> String {
    let detail = detail.trim();
    let lower = detail.to_lowercase();
    let fix = if lower.contains("not logged") || lower.contains("gh auth login") {
        "GitHub is not signed in. Use Sign in on the GitHub view (gh auth login)."
    } else {
        "GitHub sign-in is expired or was revoked. Run `gh auth refresh -h github.com` in a terminal, then retry."
    };
    if detail.is_empty() {
        fix.to_string()
    } else {
        format!("{fix} gh said: {detail}")
    }
}

pub fn auth_broken_in(c: &rusqlite::Connection) -> Option<i64> {
    crate::store::kv_get(c, AUTH_BROKEN_KEY)
        .ok()
        .flatten()
        .and_then(|s| s.trim().parse().ok())
}

/// Remember the first failure of an expired sign-in. Later failures keep the first time, so the
/// notice does not surface as new on every retry.
fn mark_auth_broken() {
    let Ok(c) = crate::store::open() else { return };
    if crate::store::kv_get(&c, AUTH_BROKEN_KEY)
        .ok()
        .flatten()
        .is_some()
    {
        return;
    }
    let _ = crate::store::kv_set(&c, AUTH_BROKEN_KEY, &crate::store::now().to_string());
}

/// A working gh call proves the sign-in is healthy again. The recovery supervisor also calls
/// this after its own successful probe, so the hold lifts without waiting for a gh call.
pub(crate) fn clear_auth_broken() {
    let Ok(c) = crate::store::open() else { return };
    if crate::store::kv_get(&c, AUTH_BROKEN_KEY)
        .ok()
        .flatten()
        .is_some()
    {
        let _ = crate::store::kv_delete(&c, AUTH_BROKEN_KEY);
    }
}

pub(crate) fn gh(args: &[&str], stdin: Option<&str>, cwd: Option<&Path>) -> Result<String> {
    if procs::find("gh").is_none() {
        bail!("The GitHub CLI (gh) is not installed. Install it from Setup and Integrations.");
    }
    let (code, out, err) = procs::run_with_timeout("gh", args, stdin, cwd, LIMIT)?;
    if code != Some(0) {
        let msg = err.trim();
        let msg = if msg.is_empty() { out.trim() } else { msg };
        if auth_failure(msg) {
            if expired(msg) {
                mark_auth_broken();
            }
            bail!("{}", auth_hint(msg));
        }
        bail!("gh {} failed: {msg}", args.first().copied().unwrap_or(""));
    }
    clear_auth_broken();
    Ok(out)
}

pub(crate) fn gh_json(args: &[&str], cwd: Option<&Path>) -> Result<Value> {
    let out = gh(args, None, cwd)?;
    if out.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&out).map_err(|e| anyhow!("gh returned unexpected output: {e}"))
}

fn clip(mut s: String, tail: bool) -> String {
    if s.len() <= MAX_TEXT {
        return s;
    }
    if tail {
        let mut cut = s.len() - MAX_TEXT;
        while !s.is_char_boundary(cut) {
            cut += 1;
        }
        format!("(earlier output trimmed)\n{}", &s[cut..])
    } else {
        let mut cut = MAX_TEXT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("\n(output trimmed)");
        s
    }
}

// ------------------------------------------------------------------ reads

pub fn auth_status() -> Result<Value> {
    if procs::find("gh").is_none() {
        return Ok(json!({ "installed": false, "logged_in": false }));
    }
    let (_, out, err) = procs::run_with_timeout(
        "gh",
        &["auth", "status", "--json", "hosts"],
        None,
        None,
        LIMIT,
    )?;
    let v: Value = serde_json::from_str(&out).unwrap_or(Value::Null);
    let account = v
        .pointer("/hosts/github.com")
        .and_then(Value::as_array)
        .and_then(|a| {
            a.iter()
                .find(|x| x.get("active").and_then(Value::as_bool) == Some(true))
                .or(a.first())
        })
        .cloned();
    Ok(match account {
        Some(a) if a.get("state").and_then(Value::as_str) == Some("success") => {
            clear_auth_broken();
            json!({
                "installed": true,
                "logged_in": true,
                "login": a.get("login"),
                "scopes": a.get("scopes"),
                "host": a.get("host"),
                "protocol": a.get("gitProtocol"),
            })
        }
        _ => {
            if expired(&err) || expired(&out) {
                mark_auth_broken();
            }
            json!({ "installed": true, "logged_in": false })
        }
    })
}

pub fn login() -> Result<String> {
    procs::spawn_console("gh", &["auth", "login", "--web", "--git-protocol", "https"])?;
    Ok("A sign-in window opened. Finish it in your browser, then press Refresh.".into())
}

pub fn repos(limit: u32) -> Result<Value> {
    let l = limit.clamp(1, 300).to_string();
    gh_json(
        &[
            "repo", "list", "--limit", &l, "--json",
            "nameWithOwner,description,isPrivate,isArchived,updatedAt,url,defaultBranchRef,stargazerCount,primaryLanguage",
        ],
        None,
    )
}

/// The GitHub repository a local directory belongs to, if any.
pub fn repo_for_dir(dir: &str) -> Result<Value> {
    let d = Path::new(dir);
    if !d.is_dir() {
        bail!("{dir} is not a directory");
    }
    gh_json(
        &[
            "repo",
            "view",
            "--json",
            "nameWithOwner,url,defaultBranchRef,isPrivate",
        ],
        Some(d),
    )
}

pub fn branches(repo: &str) -> Result<Value> {
    let r = repo_arg(repo)?;
    gh_json(&["api", &format!("repos/{r}/branches?per_page=100")], None)
}

pub fn commits(repo: &str, branch: Option<&str>) -> Result<Value> {
    let r = repo_arg(repo)?;
    let mut path = format!("repos/{r}/commits?per_page=40");
    if let Some(b) = branch.filter(|b| !b.is_empty()) {
        if !valid_branch(b) {
            bail!("Invalid branch name");
        }
        path.push_str(&format!("&sha={b}"));
    }
    gh_json(&["api", &path], None)
}

fn pr_state(state: &str) -> Result<&str> {
    match state {
        "open" | "closed" | "merged" | "all" => Ok(state),
        _ => bail!("State must be open, closed, merged or all"),
    }
}

pub fn prs(repo: &str, state: &str) -> Result<Value> {
    let r = repo_arg(repo)?;
    gh_json(
        &[
            "pr", "list", "-R", r, "--state", pr_state(state)?, "--limit", "60", "--json",
            "number,title,author,headRefName,baseRefName,isDraft,reviewDecision,updatedAt,url,additions,deletions,state,labels,statusCheckRollup",
        ],
        None,
    )
}

pub fn pr_detail(repo: &str, number: u64) -> Result<Value> {
    let r = repo_arg(repo)?;
    gh_json(
        &[
            "pr", "view", &number.to_string(), "-R", r, "--json",
            "number,title,body,author,state,isDraft,headRefName,baseRefName,mergeable,mergeStateStatus,reviewDecision,reviews,comments,files,commits,statusCheckRollup,url,additions,deletions,createdAt,labels",
        ],
        None,
    )
}

/// The pull request's head commit, and its merge commit once merged.
pub fn pr_shas(repo: &str, number: u64) -> Result<(String, Option<String>)> {
    let r = repo_arg(repo)?;
    let v = gh_json(
        &[
            "pr",
            "view",
            &number.to_string(),
            "-R",
            r,
            "--json",
            "headRefOid,mergeCommit",
        ],
        None,
    )?;
    let head = v
        .get("headRefOid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let merge = v
        .get("mergeCommit")
        .and_then(|m| m.get("oid"))
        .and_then(Value::as_str)
        .map(String::from);
    Ok((head, merge))
}

pub fn pr_diff(repo: &str, number: u64) -> Result<String> {
    let r = repo_arg(repo)?;
    Ok(clip(
        gh(
            &[
                "pr",
                "diff",
                &number.to_string(),
                "-R",
                r,
                "--color",
                "never",
            ],
            None,
            None,
        )?,
        false,
    ))
}

pub fn issues(repo: &str, state: &str) -> Result<Value> {
    let r = repo_arg(repo)?;
    let s = match state {
        "open" | "closed" | "all" => state,
        _ => bail!("State must be open, closed or all"),
    };
    gh_json(
        &[
            "issue",
            "list",
            "-R",
            r,
            "--state",
            s,
            "--limit",
            "60",
            "--json",
            "number,title,author,labels,state,updatedAt,url,comments,assignees",
        ],
        None,
    )
}

pub fn issue_detail(repo: &str, number: u64) -> Result<Value> {
    let r = repo_arg(repo)?;
    gh_json(
        &[
            "issue",
            "view",
            &number.to_string(),
            "-R",
            r,
            "--json",
            "number,title,body,author,state,labels,comments,url,createdAt,assignees",
        ],
        None,
    )
}

pub fn runs(repo: &str, branch: Option<&str>) -> Result<Value> {
    let r = repo_arg(repo)?;
    let mut args = vec![
        "run", "list", "-R", r, "--limit", "40", "--json",
        "databaseId,number,displayTitle,status,conclusion,workflowName,headBranch,event,createdAt,updatedAt,url",
    ];
    if let Some(b) = branch.filter(|b| !b.is_empty()) {
        if !valid_branch(b) {
            bail!("Invalid branch name");
        }
        args.push("--branch");
        args.push(b);
    }
    gh_json(&args, None)
}

pub fn run_detail(repo: &str, id: u64) -> Result<Value> {
    let r = repo_arg(repo)?;
    gh_json(
        &[
            "run",
            "view",
            &id.to_string(),
            "-R",
            r,
            "--json",
            "databaseId,displayTitle,status,conclusion,workflowName,headBranch,url,jobs,createdAt",
        ],
        None,
    )
}

pub fn run_failed_log(repo: &str, id: u64) -> Result<String> {
    let r = repo_arg(repo)?;
    let out = gh(
        &["run", "view", &id.to_string(), "-R", r, "--log-failed"],
        None,
        None,
    )?;
    let cleaned: String = out
        .lines()
        .map(procs::clean_line)
        .collect::<Vec<_>>()
        .join("\n");
    Ok(clip(cleaned, true))
}

// ------------------------------------------------------------------ writes

fn require_text(label: &str, s: &str, max: usize) -> Result<String> {
    let t = s.trim();
    if t.is_empty() {
        bail!("{label} cannot be empty");
    }
    if t.len() > max {
        bail!("{label} is too long");
    }
    Ok(t.to_string())
}

/// True only when the pull request has checks and every one passed.
pub fn pr_checks_green(repo: &str, number: u64) -> Result<bool> {
    let r = repo_arg(repo)?;
    let v = match gh_json(
        &[
            "pr",
            "checks",
            &number.to_string(),
            "-R",
            r,
            "--json",
            "state",
        ],
        None,
    ) {
        Ok(v) => v,
        // No checks, or the command failed: not green.
        Err(_) => return Ok(false),
    };
    let Some(arr) = v.as_array() else {
        return Ok(false);
    };
    if arr.is_empty() {
        return Ok(false);
    }
    Ok(arr.iter().all(|c| {
        matches!(
            c.get("state").and_then(|s| s.as_str()),
            Some("SUCCESS") | Some("SKIPPED") | Some("NEUTRAL")
        )
    }))
}

/// One check on a pull request, as `gh pr checks --json name,state,link` reports it.
#[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
pub struct CheckRun {
    pub name: String,
    pub state: String,
    pub link: String,
}

/// Where a pull request's CI stands. Pending wins over failed so a fix or rerun only starts once
/// the run has finished; no checks at all is `Missing`, which is never green.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ci {
    Green,
    Pending,
    Failed(Vec<CheckRun>),
    Missing,
}

const CHECK_OK: [&str; 3] = ["SUCCESS", "SKIPPED", "NEUTRAL"];
const CHECK_PENDING: [&str; 6] = [
    "PENDING",
    "QUEUED",
    "IN_PROGRESS",
    "WAITING",
    "REQUESTED",
    "EXPECTED",
];

/// `gh pr checks --json` output as check runs. Anything that is not a JSON array is no checks. Pure.
pub fn parse_check_runs(json: &str) -> Vec<CheckRun> {
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(json.trim()) else {
        return Vec::new();
    };
    a.iter()
        .map(|c| {
            let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            CheckRun {
                name: s("name"),
                state: s("state").to_uppercase(),
                link: s("link"),
            }
        })
        .collect()
}

/// Pure.
pub fn ci_state(runs: &[CheckRun]) -> Ci {
    if runs.is_empty() {
        return Ci::Missing;
    }
    if runs
        .iter()
        .any(|r| CHECK_PENDING.contains(&r.state.as_str()))
    {
        return Ci::Pending;
    }
    let failed: Vec<CheckRun> = runs
        .iter()
        .filter(|r| !CHECK_OK.contains(&r.state.as_str()))
        .cloned()
        .collect();
    if failed.is_empty() {
        Ci::Green
    } else {
        Ci::Failed(failed)
    }
}

/// One line per check, for the reviewer's prompt and the digest. Pure.
pub fn checks_summary(runs: &[CheckRun]) -> String {
    if runs.is_empty() {
        return "No CI checks reported on this pull request.".into();
    }
    runs.iter()
        .map(|r| format!("- {}: {}", r.name, r.state))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Failing checks with their Actions run id, one entry per run in check order. Checks without a
/// run link and checks that passed or are still pending are left out. Pure.
pub fn failed_check_runs(runs: &[CheckRun]) -> Vec<(String, u64)> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for r in runs {
        if CHECK_OK.contains(&r.state.as_str()) || CHECK_PENDING.contains(&r.state.as_str()) {
            continue;
        }
        if let Some(id) = run_id_of(&r.link) {
            if seen.insert(id) && !r.name.trim().is_empty() {
                out.push((r.name.clone(), id));
            }
        }
    }
    out
}

/// The last `max_chars` characters of a log, cut at a line boundary with an omitted-count marker.
/// ANSI and control bytes are cleaned line by line. Pure.
pub fn log_tail(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .lines()
        .map(procs::clean_line)
        .collect::<Vec<_>>()
        .join("\n");
    let t = cleaned.trim_end();
    if t.is_empty() || max_chars == 0 {
        return String::new();
    }
    let total = t.chars().count();
    if total <= max_chars {
        return t.to_string();
    }
    let byte = t
        .char_indices()
        .nth(total - max_chars)
        .map(|(i, _)| i)
        .unwrap_or(t.len());
    let cut = &t[byte..];
    let body = cut.find('\n').map(|i| &cut[i + 1..]).unwrap_or(cut);
    let omitted = total - body.chars().count();
    format!("... {omitted} earlier characters omitted\n{body}")
}

/// Keep at most `max` characters of `s`, marking a cut. Pure.
fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub("... clipped\n".len());
    let end = s
        .char_indices()
        .nth(keep)
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    format!("{}... clipped\n", &s[..end])
}

/// Format failing check log tails for the reviewer prompt, bounded per run and in total. `raw`
/// returns the full log of a run when it can be read; unreadable or empty logs are skipped. Pure.
pub fn failed_logs_from(
    runs: &[CheckRun],
    raw: impl Fn(u64) -> Option<String>,
    per_run: usize,
    total: usize,
) -> String {
    let mut out = String::new();
    for (name, id) in failed_check_runs(runs) {
        if out.chars().count() >= total {
            break;
        }
        let Some(text) = raw(id) else {
            continue;
        };
        let tail = log_tail(&text, per_run);
        if tail.is_empty() {
            continue;
        }
        let block = format!("- {name} (run {id}):\n```\n{tail}\n```\n");
        let remaining = total.saturating_sub(out.chars().count());
        out.push_str(&clip_chars(&block, remaining));
    }
    out.trim_end().to_string()
}

/// Failing check log tails on a pull request, read with `gh run view --log-failed`. Best effort:
/// a log that cannot be read is left out, never invented.
pub fn failed_check_logs(repo: &str, runs: &[CheckRun], per_run: usize, total: usize) -> String {
    failed_logs_from(
        runs,
        |id| failed_log(repo, id, per_run.saturating_mul(4).max(per_run)).ok(),
        per_run,
        total,
    )
}

/// The checks on a pull request. `gh pr checks` exits non-zero while checks are pending or have
/// failed, with the JSON still on stdout, so the exit code is not treated as an error here.
pub fn pr_check_runs(repo: &str, number: u64) -> Result<Vec<CheckRun>> {
    let r = repo_arg(repo)?;
    if procs::find("gh").is_none() {
        bail!("The GitHub CLI (gh) is not installed. Install it from Setup and Integrations.");
    }
    let n = number.to_string();
    let (_, out, err) = procs::run_with_timeout(
        "gh",
        &["pr", "checks", &n, "-R", r, "--json", "name,state,link"],
        None,
        None,
        LIMIT,
    )?;
    if !out.trim_start().starts_with('[') {
        let msg = err.trim();
        // No checks yet is an answer, not a failure.
        if msg.contains("no checks reported") {
            return Ok(Vec::new());
        }
        if auth_failure(msg) {
            if expired(msg) {
                mark_auth_broken();
            }
            bail!("{}", auth_hint(msg));
        }
        bail!("gh pr checks failed: {msg}");
    }
    Ok(parse_check_runs(&out))
}

pub fn pr_merge(
    repo: &str,
    number: u64,
    method: &str,
    delete_branch: bool,
    approved: bool,
) -> Result<String> {
    pr_merge_with(repo, number, method, delete_branch, approved, None, None)
}

pub fn merge_method_not_allowed(err: &str) -> bool {
    let e = err.to_lowercase();
    e.contains("merges are not allowed")
        || e.contains("merge commits are not allowed")
        || e.contains("not allowed on this repository")
}

/// Merge with `preferred` (`squash`, `merge`, or `rebase`) and fall back to another allowed
/// method when the repository forbids that merge type (for example Vigil disallows squash).
#[allow(clippy::too_many_arguments)]
pub fn pr_merge_with_fallback(
    repo: &str,
    number: u64,
    preferred: &str,
    delete_branch: bool,
    approved: bool,
    subject: Option<&str>,
    body: Option<&str>,
) -> Result<String> {
    match pr_merge_with(
        repo,
        number,
        preferred,
        delete_branch,
        approved,
        subject,
        body,
    ) {
        Ok(out) => Ok(out),
        Err(err) if preferred == "squash" && merge_method_not_allowed(&format!("{err:#}")) => {
            match pr_merge_with(
                repo,
                number,
                "merge",
                delete_branch,
                approved,
                subject,
                body,
            ) {
                Ok(out) => Ok(out),
                Err(err2) if merge_method_not_allowed(&format!("{err2:#}")) => {
                    pr_merge_with(repo, number, "rebase", delete_branch, approved, None, None)
                }
                Err(err2) => Err(err2),
            }
        }
        Err(err) => Err(err),
    }
}

/// Merge with an explicit commit subject and body. The mission gate uses it to keep the pull
/// request's description and append the provenance trailers to it.
#[allow(clippy::too_many_arguments)]
pub fn pr_merge_with(
    repo: &str,
    number: u64,
    method: &str,
    delete_branch: bool,
    approved: bool,
    subject: Option<&str>,
    body: Option<&str>,
) -> Result<String> {
    let r = repo_arg(repo)?;
    let flag = match method {
        "squash" => "--squash",
        "merge" => "--merge",
        "rebase" => "--rebase",
        _ => bail!("Method must be squash, merge or rebase"),
    };
    let target = format!("{r}#{number}");
    let summary = format!(
        "{method} merge pull request {target}{}",
        if delete_branch {
            " and delete its branch"
        } else {
            ""
        }
    );
    permissions::run_guarded("github.pr.merge", &target, &summary, approved, || {
        let args = merge_args(r, number, flag, delete_branch, subject, body);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        gh(&refs, None, None).map(|o| format!("Merged {target}. {}", o.trim()))
    })
}

fn merge_args(
    repo: &str,
    number: u64,
    flag: &str,
    delete_branch: bool,
    subject: Option<&str>,
    body: Option<&str>,
) -> Vec<String> {
    let mut args = vec![
        "pr".to_string(),
        "merge".to_string(),
        number.to_string(),
        "-R".to_string(),
        repo.to_string(),
        flag.to_string(),
    ];
    if delete_branch {
        args.push("--delete-branch".into());
    }
    if let Some(s) = subject.filter(|s| !s.trim().is_empty()) {
        args.push("--subject".into());
        args.push(s.to_string());
    }
    if let Some(b) = body.filter(|b| !b.trim().is_empty()) {
        args.push("--body".into());
        args.push(b.to_string());
    }
    args
}

/// The pull request title and description, for a merge that keeps them and appends to the body.
/// GitHub's squash subject is the pull request title followed by " (#n)". Passing only the title
/// would drop the number that the rest of main's history carries, so the subject is built here.
pub fn squash_subject(title: &str, number: u64) -> Option<String> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    Some(format!("{title} (#{number})"))
}

/// The pull request's head branch, where a fix mission pushes.
pub fn pr_head_branch(repo: &str, number: u64) -> Result<String> {
    let r = repo_arg(repo)?;
    let n = number.to_string();
    let v = gh_json(
        &["pr", "view", n.as_str(), "-R", r, "--json", "headRefName"],
        None,
    )?;
    v.get("headRefName")
        .and_then(Value::as_str)
        .map(String::from)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("no head branch for {repo}#{number}"))
}

/// The Actions run id in a check's link (`.../actions/runs/<id>/job/<job>`). Pure.
pub fn run_id_of(link: &str) -> Option<u64> {
    let rest = link.split("/actions/runs/").nth(1)?;
    rest.split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Rerun only the failed jobs of an Actions run.
pub fn rerun_failed(repo: &str, run_id: u64) -> Result<()> {
    let r = repo_arg(repo)?;
    let id = run_id.to_string();
    gh(&["run", "rerun", &id, "--failed", "-R", r], None, None).map(|_| ())
}

/// The failed steps' log of an Actions run, trimmed to its last `max` characters.
pub fn failed_log(repo: &str, run_id: u64, max: usize) -> Result<String> {
    let r = repo_arg(repo)?;
    let id = run_id.to_string();
    let out = gh(&["run", "view", &id, "--log-failed", "-R", r], None, None)?;
    let chars: Vec<char> = out.chars().collect();
    let start = chars.len().saturating_sub(max);
    Ok(chars[start..].iter().collect())
}

/// `OPEN`, `MERGED` or `CLOSED`.
pub fn pr_status(repo: &str, number: u64) -> Result<String> {
    let r = repo_arg(repo)?;
    let n = number.to_string();
    let v = gh_json(
        &["pr", "view", n.as_str(), "-R", r, "--json", "state"],
        None,
    )?;
    Ok(v.get("state")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_uppercase())
}

/// Parse `gh pr view --json mergeable,files`. Some(files) when GitHub reports the branch conflicts
/// with its base, None when it is mergeable or has not computed mergeability yet. Pure.
pub fn parse_conflict_files(json: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(json).ok()?;
    if v.get("mergeable").and_then(Value::as_str) != Some("CONFLICTING") {
        return None;
    }
    let files = v
        .get("files")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|f| f.get("path").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    Some(files)
}

/// The pull request's files when its branch conflicts with the base, None when it does not.
pub fn pr_conflict_files(repo: &str, number: u64) -> Result<Option<Vec<String>>> {
    let r = repo_arg(repo)?;
    let n = number.to_string();
    let out = gh(
        &[
            "pr",
            "view",
            n.as_str(),
            "-R",
            r,
            "--json",
            "mergeable,files",
        ],
        None,
        None,
    )?;
    Ok(parse_conflict_files(&out))
}

pub fn pr_title_and_body(repo: &str, number: u64) -> Result<(String, String)> {
    let r = repo_arg(repo)?;
    let n = number.to_string();
    let v = gh_json(
        &["pr", "view", n.as_str(), "-R", r, "--json", "title,body"],
        None,
    )?;
    Ok((
        v.get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        v.get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end()
            .to_string(),
    ))
}

pub fn pr_review(
    repo: &str,
    number: u64,
    event: &str,
    body: &str,
    approved: bool,
) -> Result<String> {
    let r = repo_arg(repo)?;
    let flag = match event {
        "approve" => "--approve",
        "request_changes" => "--request-changes",
        "comment" => "--comment",
        _ => bail!("Review must be approve, request_changes or comment"),
    };
    let body = if event == "approve" && body.trim().is_empty() {
        String::new()
    } else {
        require_text("Review text", body, 60_000)?
    };
    let target = format!("{r}#{number}");
    let summary = format!("Submit a {} review on {target}", event.replace('_', " "));
    permissions::run_guarded("github.pr.review", &target, &summary, approved, || {
        let n = number.to_string();
        let mut args = vec!["pr", "review", n.as_str(), "-R", r, flag];
        if !body.is_empty() {
            args.extend(["--body-file", "-"]);
        }
        gh(&args, (!body.is_empty()).then_some(body.as_str()), None)
            .map(|_| format!("Review submitted on {target}"))
    })
}

#[allow(clippy::too_many_arguments)]
pub fn pr_create(
    dir: &str,
    title: &str,
    body: &str,
    base: Option<&str>,
    head: Option<&str>,
    draft: bool,
    approved: bool,
) -> Result<String> {
    let d = Path::new(dir);
    if !d.is_dir() {
        bail!("{dir} is not a directory");
    }
    let title = require_text("Title", title, 256)?;
    for b in [base, head].into_iter().flatten().filter(|b| !b.is_empty()) {
        if !valid_branch(b) {
            bail!("Invalid branch name {b}");
        }
    }
    let summary = format!("Open a pull request \"{title}\" from {}", d.display());
    permissions::run_guarded("github.pr.create", dir, &summary, approved, || {
        let title_arg = format!("--title={title}");
        let base_arg = base
            .filter(|b| !b.is_empty())
            .map(|b| format!("--base={b}"));
        let head_arg = head
            .filter(|b| !b.is_empty())
            .map(|b| format!("--head={b}"));
        let mut args = vec!["pr", "create", title_arg.as_str(), "--body-file", "-"];
        if let Some(a) = &base_arg {
            args.push(a);
        }
        if let Some(a) = &head_arg {
            args.push(a);
        }
        if draft {
            args.push("--draft");
        }
        gh(&args, Some(body), Some(d)).map(|o| o.trim().to_string())
    })
}

pub fn issue_create(repo: &str, title: &str, body: &str, approved: bool) -> Result<String> {
    let r = repo_arg(repo)?;
    let title = require_text("Title", title, 256)?;
    let summary = format!("Open issue \"{title}\" in {r}");
    permissions::run_guarded("github.issue.create", r, &summary, approved, || {
        let t = format!("--title={title}");
        gh(
            &["issue", "create", "-R", r, t.as_str(), "--body-file", "-"],
            Some(body),
            None,
        )
        .map(|o| o.trim().to_string())
    })
}

/// Comment on an issue (`kind = "issue"`) or a pull request (`kind = "pr"`).
pub fn comment(repo: &str, kind: &str, number: u64, body: &str, approved: bool) -> Result<String> {
    let r = repo_arg(repo)?;
    let sub = match kind {
        "issue" => "issue",
        "pr" => "pr",
        _ => bail!("Kind must be issue or pr"),
    };
    let body = require_text("Comment", body, 60_000)?;
    let target = format!("{r}#{number}");
    permissions::run_guarded(
        "github.issue.comment",
        &target,
        &format!("Comment on {target}"),
        approved,
        || {
            let n = number.to_string();
            gh(
                &[sub, "comment", n.as_str(), "-R", r, "--body-file", "-"],
                Some(&body),
                None,
            )
            .map(|o| o.trim().to_string())
        },
    )
}

pub fn issue_close(repo: &str, number: u64, reason: &str, approved: bool) -> Result<String> {
    let r = repo_arg(repo)?;
    let reason = match reason {
        "completed" | "not planned" => reason,
        _ => bail!("Reason must be completed or not planned"),
    };
    let target = format!("{r}#{number}");
    permissions::run_guarded(
        "github.issue.close",
        &target,
        &format!("Close issue {target} as {reason}"),
        approved,
        || {
            let n = number.to_string();
            gh(
                &["issue", "close", n.as_str(), "-R", r, "--reason", reason],
                None,
                None,
            )
            .map(|_| format!("Closed {target}"))
        },
    )
}

pub fn run_rerun(repo: &str, id: u64, failed_only: bool, approved: bool) -> Result<String> {
    let r = repo_arg(repo)?;
    let target = format!("{r} run {id}");
    let summary = format!(
        "Re-run {}workflow run {id} in {r}",
        if failed_only {
            "the failed jobs of "
        } else {
            ""
        }
    );
    permissions::run_guarded("github.run.rerun", &target, &summary, approved, || {
        let n = id.to_string();
        let mut args = vec!["run", "rerun", n.as_str(), "-R", r];
        if failed_only {
            args.push("--failed");
        }
        gh(&args, None, None).map(|_| format!("Re-run requested for {target}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_link_names_its_actions_run() {
        assert_eq!(
            run_id_of("https://github.com/o/r/actions/runs/42655657348/job/129293323580"),
            Some(42655657348)
        );
        assert_eq!(run_id_of("https://dashboard.gitguardian.com"), None);
    }

    #[test]
    fn ci_waits_for_pending_checks_and_names_the_failed_ones() {
        // Shape of `gh pr checks --json name,state,link`.
        let runs = parse_check_runs(
            r#"[{"name":"build-and-test","state":"FAILURE","link":"https://x/1"},
                {"name":"GitGuardian Security Checks","state":"SUCCESS","link":"https://x/2"}]"#,
        );
        assert_eq!(runs.len(), 2);
        match ci_state(&runs) {
            Ci::Failed(f) => assert_eq!(f[0].name, "build-and-test"),
            other => panic!("expected failed, got {other:?}"),
        }
        let mut pending = runs.clone();
        pending[1].state = "IN_PROGRESS".into();
        assert_eq!(ci_state(&pending), Ci::Pending);
        let green = parse_check_runs(
            r#"[{"name":"a","state":"success","link":""},{"name":"b","state":"SKIPPED","link":""}]"#,
        );
        assert_eq!(ci_state(&green), Ci::Green);
        assert_eq!(ci_state(&parse_check_runs("no checks")), Ci::Missing);
        assert_eq!(
            checks_summary(&runs),
            "- build-and-test: FAILURE\n- GitGuardian Security Checks: SUCCESS"
        );
    }

    #[test]
    fn log_tail_keeps_the_last_lines_with_a_marker() {
        let raw = "\x1b[31mline one\x1b[0m\nerror: test failed\nexpected 2 got 3\n";
        let short = log_tail(raw, 200);
        assert!(short.starts_with("line one"));
        assert!(short.contains("error: test failed"));
        let tail = log_tail(
            &format!("{}\nsecond line\nthird line\n", "a".repeat(100)),
            20,
        );
        assert!(tail.starts_with("... "));
        assert!(tail.contains("earlier characters omitted"));
        assert!(tail.ends_with("third line"));
        assert!(!tail.contains("second"));
        assert_eq!(log_tail("  \n", 10), "");
        assert_eq!(log_tail("abc", 0), "");
    }

    #[test]
    fn failing_check_runs_are_deduped_and_ignore_green_or_unlinked() {
        let runs = parse_check_runs(
            r#"[{"name":"build","state":"FAILURE","link":"https://github.com/o/r/actions/runs/10/job/1"},
                {"name":"test","state":"FAILURE","link":"https://github.com/o/r/actions/runs/10/job/2"},
                {"name":"lint","state":"CANCELLED","link":"https://github.com/o/r/actions/runs/11/job/1"},
                {"name":"ok","state":"SUCCESS","link":"https://github.com/o/r/actions/runs/12/job/1"},
                {"name":"other","state":"FAILURE","link":"https://example.com/x"}]"#,
        );
        assert_eq!(
            failed_check_runs(&runs),
            vec![("build".to_string(), 10), ("lint".to_string(), 11)]
        );
        let text = failed_logs_from(
            &runs,
            |id| (id == 10).then(|| format!("{}\nerror: boom in run 10\n", "x".repeat(300))),
            40,
            1000,
        );
        assert!(text.contains("build (run 10)"));
        assert!(text.contains("boom in run 10"));
        assert!(text.contains("earlier characters omitted"));
        assert!(!text.contains("lint (run 11)"));
        let bounded = failed_logs_from(&runs, |_| Some("y".repeat(500)), 100, 150);
        assert!(
            bounded.chars().count() <= 150,
            "total stays within the cap: {}",
            bounded.chars().count()
        );
    }

    #[test]
    fn validates_inputs() {
        assert!(valid_repo("konethegreat/agentos-studio"));
        assert!(valid_repo("a.b/c_d-e"));
        assert!(!valid_repo("no-slash"));
        assert!(!valid_repo("a/b/c"));
        assert!(!valid_repo("a/b;rm"));
        assert!(!valid_repo("../etc"));
        assert!(!valid_repo("a/../b"));
        assert!(valid_branch("feat/v0.3.0-control-plane"));
        assert!(!valid_branch("--force"));
        assert!(!valid_branch("a b"));
        assert!(!valid_branch("x&per_page=1"));
        assert!(!valid_branch("a..b"));
    }

    #[test]
    fn rejects_bad_write_arguments_before_running_gh() {
        assert!(pr_merge("bad", 1, "squash", true, true).is_err());
        assert!(pr_merge("o/r", 1, "octopus", true, true).is_err());
        assert!(pr_review("o/r", 1, "comment", "   ", true).is_err());
        assert!(issue_close("o/r", 1, "because", true).is_err());
        assert!(comment("o/r", "commit", 1, "hi", true).is_err());
        assert!(issues("o/r", "weird").is_err());
        assert!(prs("o/r", "weird").is_err());
    }

    #[test]
    fn a_merge_can_carry_a_subject_and_a_body() {
        let plain = merge_args("o/r", 7, "--squash", true, None, None);
        assert_eq!(
            plain,
            [
                "pr",
                "merge",
                "7",
                "-R",
                "o/r",
                "--squash",
                "--delete-branch"
            ]
        );
        let mission = merge_args(
            "o/r",
            7,
            "--squash",
            false,
            Some("Add the helper"),
            Some("The helper is tested.\n\nMission: M-1\n"),
        );
        let at = |flag: &str| mission.iter().position(|a| a == flag);
        assert_eq!(
            at("--subject").map(|i| mission[i + 1].as_str()),
            Some("Add the helper")
        );
        assert_eq!(
            at("--body").map(|i| mission[i + 1].as_str()),
            Some("The helper is tested.\n\nMission: M-1\n")
        );
        assert!(!mission.iter().any(|a| a == "--delete-branch"));
        let blank = merge_args("o/r", 7, "--squash", false, Some("  "), Some(""));
        assert!(!blank.iter().any(|a| a == "--subject" || a == "--body"));
        assert!(merge_method_not_allowed(
            "GraphQL: Squash merges are not allowed on this repository. (mergePullRequest)"
        ));
        assert!(!merge_method_not_allowed(
            "Required status check is failing"
        ));
    }

    #[test]
    fn a_squash_subject_keeps_the_pull_request_number() {
        assert_eq!(
            squash_subject("Add retryOnce", 25).as_deref(),
            Some("Add retryOnce (#25)")
        );
        assert_eq!(
            squash_subject("  Add retryOnce  ", 25).as_deref(),
            Some("Add retryOnce (#25)")
        );
        // Without a title, gh keeps its own default subject.
        assert_eq!(squash_subject("   ", 25), None);
    }

    #[test]
    fn a_dead_github_sign_in_is_recognised_and_named() {
        for msg in [
            "The token in keyring is invalid. To re-authenticate, run: gh auth refresh -h github.com",
            "HTTP 401: Bad credentials (https://api.github.com/graphql)",
            "remote: Invalid username or token. Password authentication is not supported for Git operations.",
            "You are not logged in to any GitHub hosts. Run gh auth login to authenticate.",
        ] {
            assert!(auth_failure(msg), "{msg}");
        }
        for msg in [
            "HTTP 503: Service Unavailable",
            "no checks reported on the 'main' branch",
            "could not read the diff of timelex#68",
        ] {
            assert!(!auth_failure(msg), "{msg}");
        }
        let hint = auth_hint("HTTP 401: Bad credentials");
        assert!(hint.contains("gh auth refresh -h github.com"), "{hint}");
        assert!(hint.contains("HTTP 401: Bad credentials"), "{hint}");
    }

    #[test]
    fn clips_on_char_boundaries() {
        let s = "\u{e9}".repeat(MAX_TEXT);
        let head = clip(s.clone(), false);
        assert!(head.ends_with("(output trimmed)"));
        let tail = clip(s, true);
        assert!(tail.starts_with("(earlier output trimmed)"));
    }

    #[test]
    fn a_conflicting_pull_request_reports_its_files() {
        let conflicting =
            r#"{"mergeable":"CONFLICTING","files":[{"path":"src/lib.rs"},{"path":"README.md"}]}"#;
        assert_eq!(
            parse_conflict_files(conflicting),
            Some(vec!["src/lib.rs".to_string(), "README.md".to_string()])
        );
        let clean = r#"{"mergeable":"MERGEABLE","files":[{"path":"src/lib.rs"}]}"#;
        assert_eq!(parse_conflict_files(clean), None);
        let unknown = r#"{"mergeable":"UNKNOWN","files":[]}"#;
        assert_eq!(parse_conflict_files(unknown), None);
        assert_eq!(
            parse_conflict_files(r#"{"mergeable":"CONFLICTING","files":[]}"#),
            Some(Vec::new())
        );
        assert_eq!(parse_conflict_files("not json"), None);
    }
}
