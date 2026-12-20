//! Update detection and installation for every tool in the fleet: Hermes, Claude Code, the
//! Antigravity CLI, the Qoder CLI, every Hermes plugin, and AgentOS Studio.
//!
//! Detection: `hermes update --check` plus the Hermes GitHub releases for notes, the npm
//! registry plus `CHANGELOG.md` for Claude Code, the Antigravity CLI GitHub releases, the npm
//! registry for the Qoder CLI, `hermes plugins check-updates --json` for each plugin, and the
//! Studio GitHub releases. Results carry a readable changelog summary. Skip and snooze choices
//! live in `studio.db`; a snooze is scoped to the version it was set on, so it never hides a
//! newer release.
//!
//! Installation always backs up first and records a manifest, so a bad update can be
//! rolled back from the Update Center:
//! - Hermes: a Hermes quick state snapshot (`hermes backup --quick`) plus the exact code
//!   commit; then `hermes update --yes`. Rollback pins the code back to that commit.
//! - Claude Code: the previous version is recorded; rollback runs `claude install <ver>`.
//! - Antigravity CLI: `agy update` replaces the CLI in place; rollback is a manual release
//!   install from its GitHub releases.
//! - Qoder CLI: `qoder update`; rollback reinstalls the recorded npm version.
//! - Studio: the release installer is downloaded, its SHA-256 checked against the GitHub
//!   digest, then run. Rollback installs the previous release the same way.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use minisign_verify::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};

use crate::{permissions, procs, store};

pub const EV_UPDATES: &str = "agentos://updates";
pub const EV_UPDATE_PROGRESS: &str = "agentos://update-progress";
pub const EV_UPDATE_JOB: &str = "agentos://update-job";

pub const STUDIO_REPO: &str = "konethegreat/agentos-studio";

/// The updater's minisign public key, base64 of the key text, exactly as
/// `plugins.updater.pubkey` in tauri.conf.json. A test keeps the two equal, so the manual install
/// path trusts the same key the updater plugin trusts.
const STUDIO_SIGNING_KEY_B64: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEMyNjhDODQ2MDgyQjM0NDYKUldSR05Dc0lSc2hvd25UL1pGaFd3SVh3QWZ1Q2JxczV3MVd1NllqU0xSellmaHFQdVF3MlhwZlMK";
pub const HERMES_REPO: &str = "NousResearch/hermes-agent";
pub const ANTIGRAVITY_REPO: &str = "google-antigravity/antigravity-cli";
const CLAUDE_NPM: &str = "https://registry.npmjs.org/@anthropic-ai/claude-code/latest";
const CLAUDE_CHANGELOG: &str =
    "https://raw.githubusercontent.com/anthropics/claude-code/main/CHANGELOG.md";
const QODER_NPM: &str = "https://registry.npmjs.org/@qoder-ai/qodercli/latest";

pub const PRODUCTS: [&str; 6] = [
    "hermes",
    "claude-code",
    "antigravity",
    "qoder",
    "hermes-plugins",
    "studio",
];

pub fn label(product: &str) -> &'static str {
    match product {
        "hermes" => "Hermes Agent",
        "claude-code" => "Claude Code",
        "antigravity" => "Antigravity CLI",
        "qoder" => "Qoder CLI",
        "hermes-plugins" => "Hermes plugins",
        _ => "AgentOS Studio",
    }
}

// ---------------------------------------------------------------- versions

/// Numeric components of a version token such as `v0.23.0`, `2.1.318` or `0.3.0-rc.1`.
pub fn parse_version(s: &str) -> Option<Vec<u64>> {
    let t = s.trim().trim_start_matches(['v', 'V']);
    let core = t.split(['+', '-', ' ']).next()?;
    let parts: Option<Vec<u64>> = core.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty())
}

pub fn newer(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(mut x), Some(mut y)) => {
            let n = x.len().max(y.len());
            x.resize(n, 0);
            y.resize(n, 0);
            x > y
        }
        _ => false,
    }
}

/// First `x.y.z` token in a `--version` line.
pub fn version_token(line: &str) -> Option<String> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"v?(\d+\.\d+\.\d+)").expect("static regex"));
    re.captures(line).map(|c| c[1].to_string())
}

// ---------------------------------------------------------------- changelog

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct ChangeGroup {
    pub title: String,
    pub items: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Changelog {
    pub versions: Vec<String>,
    pub highlights: Vec<String>,
    pub groups: Vec<ChangeGroup>,
    pub url: String,
}

/// Plain text from one Markdown line: no emphasis, code ticks, links, HTML comments or
/// typographic dashes, capped for display.
pub fn clean_md(s: &str) -> String {
    static LINK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static TAGS: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let link =
        LINK.get_or_init(|| regex::Regex::new(r"\[([^\]]*)\]\([^)]*\)").expect("static regex"));
    let tags = TAGS.get_or_init(|| regex::Regex::new(r"<[^>]+>").expect("static regex"));
    let t = link.replace_all(s, "$1");
    let t = tags.replace_all(&t, "");
    let t = t
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
        .replace(" \u{2014} ", " - ")
        .replace(['\u{2014}', '\u{2013}'], "-");
    let t = t.trim().trim_start_matches(['-', '*', ' ']).trim();
    if t.chars().count() > 260 {
        format!("{}...", t.chars().take(257).collect::<String>())
    } else {
        t.to_string()
    }
}

fn heading_title(h: &str) -> String {
    clean_md(h.trim_start_matches('#'))
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim()
        .to_string()
}

/// Summarise release-note Markdown: a "Highlights" section if there is one, otherwise the
/// first bullets; plus bullets grouped under their headings.
pub fn summarize_markdown(
    body: &str,
    max_groups: usize,
    max_items: usize,
) -> (Vec<String>, Vec<ChangeGroup>) {
    let mut groups: Vec<ChangeGroup> = Vec::new();
    let mut highlights = Vec::new();
    let mut heading = String::from("Changes");
    let mut in_comment = false;
    for raw in body.lines() {
        let line = raw.trim();
        if line.starts_with("<!--") {
            in_comment = !line.contains("-->");
            continue;
        }
        if in_comment {
            in_comment = !line.contains("-->");
            continue;
        }
        if line.starts_with("## ") || line.starts_with("### ") {
            heading = heading_title(line);
            continue;
        }
        let is_bullet = line.starts_with("- ") || line.starts_with("* ");
        if !is_bullet {
            continue;
        }
        let item = clean_md(line);
        if item.is_empty() {
            continue;
        }
        if heading.to_lowercase().contains("highlight") {
            if highlights.len() < max_items {
                highlights.push(item);
            }
            continue;
        }
        let count = groups.len();
        match groups.iter_mut().find(|g| g.title == heading) {
            Some(g) => {
                if g.items.len() < max_items {
                    g.items.push(item)
                }
            }
            None if count < max_groups => groups.push(ChangeGroup {
                title: heading.clone(),
                items: vec![item],
            }),
            None => {}
        }
    }
    if highlights.is_empty() {
        highlights = groups
            .iter()
            .flat_map(|g| g.items.iter().cloned())
            .take(4)
            .collect();
    }
    (highlights, groups)
}

/// Claude Code's CHANGELOG: `## <version>` sections of plain bullets. Collect every
/// version newer than `current` up to `latest`, grouped by the bullet's leading verb.
pub fn claude_changelog(md: &str, current: &str, latest: &str) -> Changelog {
    let mut versions = Vec::new();
    let mut added = Vec::new();
    let mut fixed = Vec::new();
    let mut changed = Vec::new();
    let mut take = false;
    for line in md.lines() {
        if let Some(v) = line.strip_prefix("## ") {
            let v = v.trim();
            take = newer(v, current) && !newer(v, latest);
            if take {
                versions.push(v.to_string());
            }
            continue;
        }
        if !take || !line.starts_with("- ") {
            continue;
        }
        let item = clean_md(line);
        let lower = item.to_lowercase();
        let bucket = if lower.starts_with("added") || lower.starts_with("new") {
            &mut added
        } else if lower.starts_with("fixed") || lower.starts_with("fix") {
            &mut fixed
        } else {
            &mut changed
        };
        bucket.push(item);
    }
    let mut highlights: Vec<String> = Vec::new();
    if !versions.is_empty() {
        highlights.push(format!(
            "{} new, {} fixed, {} changed across {} release{}",
            added.len(),
            fixed.len(),
            changed.len(),
            versions.len(),
            if versions.len() == 1 { "" } else { "s" }
        ));
    }
    highlights.extend(added.iter().take(3).cloned());
    let cap = |v: Vec<String>| v.into_iter().take(12).collect::<Vec<_>>();
    let groups = [("New", added), ("Fixed", fixed), ("Changed", changed)]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(t, v)| ChangeGroup {
            title: t.into(),
            items: cap(v),
        })
        .collect();
    Changelog {
        versions,
        highlights,
        groups,
        url: "https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md".into(),
    }
}

// ---------------------------------------------------------------- HTTP

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into()
}

fn user_agent() -> String {
    format!("agentos-studio/{}", env!("CARGO_PKG_VERSION"))
}

pub fn http_text(url: &str) -> Result<String> {
    let mut res = agent()
        .get(url)
        .header("User-Agent", &user_agent())
        .header(
            "Accept",
            "application/vnd.github+json, application/json, text/plain",
        )
        .call()
        .with_context(|| format!("GET {url}"))?;
    res.body_mut()
        .with_config()
        .limit(20 * 1024 * 1024)
        .read_to_string()
        .with_context(|| format!("reading {url}"))
}

/// A GitHub API reply. `GITHUB_TOKEN` or `GH_TOKEN` raises the anonymous rate limit, which is
/// what makes every product show "Could not check" after a few checks in an hour. A non-2xx
/// status carries the API message, so a rate limit reads as one instead of a parse failure.
pub fn github_text(url: &str) -> Result<String> {
    let mut req = agent().get(url).header("User-Agent", &user_agent()).header(
        "Accept",
        "application/vnd.github+json, application/json, text/plain",
    );
    let token = ["GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|k| std::env::var(k).ok())
        .filter(|t| !t.trim().is_empty());
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {}", t.trim()));
    }
    let mut res = req.call().with_context(|| format!("GET {url}"))?;
    let status = res.status();
    let text = res
        .body_mut()
        .with_config()
        .limit(20 * 1024 * 1024)
        .read_to_string()
        .with_context(|| format!("reading {url}"))?;
    if !status.is_success() {
        let message = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| text.chars().take(200).collect());
        bail!("GitHub returned {}: {message}", status.as_u16());
    }
    Ok(text)
}

fn http_bytes(url: &str) -> Result<Vec<u8>> {
    let mut res = agent()
        .get(url)
        .header("User-Agent", &user_agent())
        .header("Accept", "application/octet-stream")
        .call()
        .with_context(|| format!("GET {url}"))?;
    res.body_mut()
        .with_config()
        .limit(512 * 1024 * 1024)
        .read_to_vec()
        .with_context(|| format!("downloading {url}"))
}

#[derive(Deserialize, Clone, Debug)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub size: u64,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

pub fn releases(repo: &str) -> Result<Vec<Release>> {
    let text = github_text(&format!(
        "https://api.github.com/repos/{repo}/releases?per_page=20"
    ))?;
    let mut list: Vec<Release> = serde_json::from_str(&text).context("parsing releases")?;
    list.retain(|r| !r.draft && !r.prerelease && parse_version(&r.tag_name).is_some());
    list.sort_by(|a, b| {
        if newer(&a.tag_name, &b.tag_name) {
            std::cmp::Ordering::Less
        } else if newer(&b.tag_name, &a.tag_name) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    Ok(list)
}

/// Notes for every release newer than `current` (newest first, at most three bodies).
pub fn releases_changelog(list: &[Release], current: &str) -> Changelog {
    let newer_ones: Vec<&Release> = list
        .iter()
        .filter(|r| newer(&r.tag_name, current))
        .collect();
    let mut highlights = Vec::new();
    let mut groups: Vec<ChangeGroup> = Vec::new();
    for r in newer_ones.iter().take(3) {
        let (h, g) = summarize_markdown(r.body.as_deref().unwrap_or(""), 6, 6);
        if highlights.len() < 6 {
            highlights.extend(h.into_iter().take(6 - highlights.len()));
        }
        for grp in g {
            if groups.len() < 8 {
                groups.push(ChangeGroup {
                    title: format!("{} - {}", r.tag_name, grp.title),
                    items: grp.items,
                });
            }
        }
    }
    Changelog {
        versions: newer_ones.iter().map(|r| r.tag_name.clone()).collect(),
        highlights,
        groups,
        url: newer_ones
            .first()
            .map(|r| r.html_url.clone())
            .unwrap_or_default(),
    }
}

// ---------------------------------------------------------------- studio feed

/// The updater feed CI publishes with every release. It is served from github.com, not
/// api.github.com, so reading the newest version never spends the anonymous API quota that
/// the release list and the changelog do.
pub const STUDIO_FEED: &str =
    "https://github.com/konethegreat/agentos-studio/releases/latest/download/latest.json";

/// The `version` field of a `latest.json` updater feed. Pure.
pub fn feed_version(text: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct Feed {
        version: String,
    }
    let v: Feed = serde_json::from_str(text).ok()?;
    let version = v.version.trim().trim_start_matches('v').to_string();
    parse_version(&version).map(|_| version)
}

/// `(file name, lowercase sha256)` for the first `SHA256SUMS` line whose name ends with
/// `suffix`. Lines are `<hash>  <name>`; a leading `*` marks binary mode. Pure.
pub fn sums_find(text: &str, suffix: &str) -> Option<(String, String)> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hash, name)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim().trim_start_matches('*');
        if name.ends_with(suffix) && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some((name.to_string(), hash.to_lowercase()));
        }
    }
    None
}

/// The installer file ending for this platform, matching the names CI publishes.
fn studio_asset_suffix() -> &'static str {
    if cfg!(windows) {
        "-setup.exe"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "aarch64.dmg"
        } else {
            "x64.dmg"
        }
    } else {
        ".AppImage"
    }
}

/// The checksum file CI publishes for this platform.
fn studio_sums_file() -> &'static str {
    if cfg!(windows) {
        "SHA256SUMS-windows-x64.txt"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "SHA256SUMS-macos-arm64.txt"
        } else {
            "SHA256SUMS-macos-x64.txt"
        }
    } else {
        "SHA256SUMS-linux-x64.txt"
    }
}

// ---------------------------------------------------------------- status

/// One item inside a product, such as a single Hermes plugin, with its own version and note.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateComponent {
    pub name: String,
    pub current: Option<String>,
    pub latest: Option<String>,
    pub note: String,
    #[serde(default)]
    pub pending: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct ProductUpdate {
    pub product: String,
    pub label: String,
    pub installed: bool,
    pub current: Option<String>,
    pub latest: Option<String>,
    /// Stable identity of the pending update used by skip, snooze and one-time notifications
    /// when the product has no single version (Hermes plugins: the pending plugin set).
    #[serde(default)]
    pub pending_key: Option<String>,
    /// `up_to_date`, `available`, `unknown` or `not_installed`.
    pub state: String,
    pub detail: String,
    pub changelog: Option<Changelog>,
    #[serde(default)]
    pub components: Vec<UpdateComponent>,
    pub skipped: bool,
    pub snoozed_until: Option<i64>,
    pub alert: bool,
    pub can_update: bool,
    pub update_note: String,
    pub checked_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct UpdateReport {
    pub products: Vec<ProductUpdate>,
    pub checked_at: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HermesVerdict {
    UpToDate,
    Available(String),
    Failed(String),
    Unknown,
}

/// Parse `hermes update --check`. A failed channel lookup still exits 0, so the text decides.
pub fn parse_hermes_check(text: &str) -> HermesVerdict {
    let mut failed = None;
    for line in text
        .lines()
        .map(|l| procs::clean_line(l).trim().to_string())
    {
        let lower = line.to_lowercase();
        if lower.contains("update available") || lower.contains("selected release available") {
            return HermesVerdict::Available(
                line.trim_start_matches(['\u{2192}', '\u{2713}', '\u{2695}', ' '])
                    .to_string(),
            );
        }
        if lower.contains("up to date")
            || lower.contains("no newer release")
            || lower.contains("newer than the selected release")
            || lower.contains("this build is newer than")
        {
            return HermesVerdict::UpToDate;
        }
        if line.starts_with('\u{2717}') && failed.is_none() {
            failed = Some(line.trim_start_matches(['\u{2717}', ' ']).to_string());
        }
    }
    failed
        .map(HermesVerdict::Failed)
        .unwrap_or(HermesVerdict::Unknown)
}

/// The real version an `Available` Hermes verdict names. A channel release line carries
/// `stable v1.0.9 (commit)`; a branch line only counts commits ("3 commits behind origin/main"),
/// so the newest GitHub release decides when it is newer than the installed build. Nothing is
/// invented when neither names a version.
pub fn hermes_latest(detail: &str, newest: Option<&str>, current: &str) -> Option<String> {
    version_token(detail).or_else(|| newest.filter(|n| newer(n, current)).map(str::to_string))
}

/// The `version` field of an npm registry `latest` reply. Pure.
fn npm_latest(text: &str) -> Result<String> {
    let v: Value = serde_json::from_str(text)?;
    v.get("version")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("no version in the npm registry reply"))
}

fn base(product: &str) -> ProductUpdate {
    ProductUpdate {
        product: product.into(),
        label: label(product).into(),
        state: "unknown".into(),
        checked_at: store::now(),
        ..Default::default()
    }
}

/// `(install directory, version line)` from `hermes --version`.
pub fn hermes_install() -> Option<(Option<PathBuf>, String)> {
    let out = procs::run("hermes", &["--version"])?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())?
        .trim()
        .to_string();
    let dir = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("Install directory:"))
        .map(|d| PathBuf::from(d.trim()))
        .filter(|p| p.is_dir());
    Some((dir, first))
}

pub fn check_hermes() -> ProductUpdate {
    let mut p = base("hermes");
    let Some((_, line)) = hermes_install() else {
        p.state = "not_installed".into();
        p.detail = "hermes was not found on PATH".into();
        return p;
    };
    p.installed = true;
    let current = version_token(&line);
    p.current = current.clone();
    p.can_update = true;
    p.update_note = "Runs hermes update --yes. The gateway restarts, so running agents stop. A Hermes state snapshot and the current code commit are saved first.".into();
    let verdict = match procs::run_with_timeout(
        "hermes",
        &["update", "--check"],
        None,
        None,
        Duration::from_secs(90),
    ) {
        Ok((_, out, err)) => parse_hermes_check(&format!("{out}\n{err}")),
        Err(e) => HermesVerdict::Failed(format!("{e:#}")),
    };
    let rel = releases(HERMES_REPO);
    let cur = current.clone().unwrap_or_default();
    let newest = rel.as_ref().ok().and_then(|l| {
        l.first()
            .map(|r| r.tag_name.trim_start_matches('v').to_string())
    });
    match verdict {
        HermesVerdict::UpToDate => {
            p.state = "up_to_date".into();
            p.latest = current.clone();
            p.detail = "Up to date with your update channel".into();
        }
        HermesVerdict::Available(detail) => {
            p.state = "available".into();
            p.detail = detail.clone();
            p.latest = hermes_latest(&detail, newest.as_deref(), &cur);
        }
        HermesVerdict::Failed(why) => {
            if let Some(n) = newest.clone().filter(|n| newer(n, &cur)) {
                p.state = "available".into();
                p.latest = Some(n);
            }
            p.detail = format!("Could not check with hermes update --check: {why}");
        }
        HermesVerdict::Unknown => {
            if let Some(n) = newest.clone().filter(|n| newer(n, &cur)) {
                p.state = "available".into();
                p.latest = Some(n);
                p.detail = "The update channel gave no verdict; GitHub has a newer release.".into();
            } else if newest.is_some() {
                p.state = "up_to_date".into();
                p.latest = current.clone();
                p.detail = "The update channel gave no verdict; GitHub shows nothing newer than the installed build.".into();
            } else {
                p.detail = "hermes update --check gave no verdict".into();
            }
        }
    }
    if p.state == "available" {
        if let Ok(list) = &rel {
            let cl = releases_changelog(list, &cur);
            if !cl.versions.is_empty() {
                p.changelog = Some(cl);
            }
        }
    }
    if let Err(e) = rel {
        if p.state != "up_to_date" {
            p.detail = format!("{} (release notes unavailable: {e:#})", p.detail);
        }
    }
    p
}

pub fn check_claude() -> ProductUpdate {
    let mut p = base("claude-code");
    let Some(line) = procs::version("claude") else {
        p.state = "not_installed".into();
        p.detail = "claude was not found on PATH".into();
        return p;
    };
    p.installed = true;
    p.current = version_token(&line);
    p.can_update = true;
    p.update_note = "Runs claude update. Package-manager installs update through their package manager. The current version is recorded so you can roll back with claude install <version>.".into();
    let cur = p.current.clone().unwrap_or_default();
    let latest = http_text(CLAUDE_NPM).and_then(|t| npm_latest(&t));
    match latest {
        Ok(l) => {
            p.latest = Some(l.clone());
            if newer(&l, &cur) {
                p.state = "available".into();
                p.detail = format!("{cur} -> {l}");
                if let Ok(md) = http_text(CLAUDE_CHANGELOG) {
                    p.changelog = Some(claude_changelog(&md, &cur, &l));
                }
            } else {
                p.state = "up_to_date".into();
                p.detail = "Up to date".into();
            }
        }
        Err(e) => p.detail = format!("Could not reach the npm registry: {e:#}"),
    }
    p
}

pub fn check_antigravity() -> ProductUpdate {
    let mut p = base("antigravity");
    let Some(line) = procs::version("agy") else {
        p.state = if procs::find("agy").is_some() {
            "unknown".into()
        } else {
            "not_installed".into()
        };
        p.installed = procs::find("agy").is_some();
        p.detail = if p.installed {
            "agy is installed but did not report a version".into()
        } else {
            "agy was not found on PATH (Antigravity CLI)".into()
        };
        return p;
    };
    p.installed = true;
    p.current = version_token(&line);
    p.can_update = true;
    p.update_note = "Runs agy update, the Antigravity CLI's own updater. The CLI replaces itself in place; Studio records the version it saw first.".into();
    let cur = p.current.clone().unwrap_or_default();
    match releases(ANTIGRAVITY_REPO) {
        Ok(list) => {
            let latest = list
                .first()
                .map(|r| r.tag_name.trim_start_matches('v').to_string());
            p.latest = latest.clone();
            match latest {
                Some(l) if cur.is_empty() => {
                    p.detail = format!("agy is installed; the newest published release is {l}, but its version could not be read")
                }
                Some(l) if newer(&l, &cur) => {
                    p.state = "available".into();
                    p.detail = format!("{cur} -> {l}");
                    p.changelog = Some(releases_changelog(&list, &cur));
                }
                Some(_) => {
                    p.state = "up_to_date".into();
                    p.detail = "Up to date".into();
                }
                None => p.detail = "GitHub has no published Antigravity CLI releases".into(),
            }
        }
        Err(e) => p.detail = format!("Could not reach GitHub: {e:#}"),
    }
    p
}

pub fn check_qoder() -> ProductUpdate {
    let mut p = base("qoder");
    let found = procs::find("qodercli").is_some() || procs::find("qoder").is_some();
    let Some(line) = procs::version("qodercli").or_else(|| procs::version("qoder")) else {
        p.installed = found;
        p.state = if found {
            "unknown".into()
        } else {
            "not_installed".into()
        };
        p.detail = if found {
            "The Qoder CLI is installed but did not report a version".into()
        } else {
            "The Qoder CLI was not found on PATH; the Qoder IDE updates itself in the app".into()
        };
        return p;
    };
    p.installed = true;
    p.current = version_token(&line);
    p.can_update = true;
    p.update_note = "Runs the Qoder CLI's own updater. npm installs also update with npm install -g @qoder-ai/qodercli@latest, and the recorded version is the rollback target.".into();
    let cur = p.current.clone().unwrap_or_default();
    match http_text(QODER_NPM).and_then(|t| npm_latest(&t)) {
        Ok(l) => {
            p.latest = Some(l.clone());
            if newer(&l, &cur) {
                p.state = "available".into();
                p.detail = format!("{cur} -> {l}");
            } else {
                p.state = "up_to_date".into();
                p.detail = "Up to date".into();
            }
        }
        Err(e) => p.detail = format!("Could not reach the npm registry: {e:#}"),
    }
    p
}

/// One plugin row from `hermes plugins check-updates --json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRow {
    pub name: String,
    pub current: Option<String>,
    pub latest: Option<String>,
    pub note: String,
    pub pending: bool,
}

fn text_field(v: &Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| {
        v.get(*n)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// Every plugin with the versions it reports and whether it needs an update or a fix. The
/// Claude and Antigravity providers are plugins, so a stale one breaks sign-in after a Hermes
/// update even when Hermes itself is current. Pure.
pub fn plugin_rows(json: &str) -> Option<Vec<PluginRow>> {
    let v: Value = serde_json::from_str(json.trim()).ok()?;
    Some(
        v.as_array()?
            .iter()
            .filter_map(|p| {
                let name = p
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?
                    .to_string();
                let update = p.get("update_available").and_then(Value::as_bool) == Some(true);
                let fix = p
                    .get("needs_fixing")
                    .filter(|n| !n.is_null())
                    .map(|n| match n {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    });
                let pending = update || fix.is_some();
                let note = match fix {
                    Some(why) => format!("Needs a fix: {why}"),
                    None if update => "Update available".into(),
                    None => "Up to date".into(),
                };
                Some(PluginRow {
                    name,
                    current: text_field(p, &["current_version", "installed_version", "version"]),
                    latest: text_field(
                        p,
                        &["latest_version", "remote_version", "available_version"],
                    ),
                    note,
                    pending,
                })
            })
            .collect(),
    )
}

/// Plugins with an update or a fix pending. Pure.
pub fn plugins_pending(json: &str) -> Option<Vec<String>> {
    Some(
        plugin_rows(json)?
            .into_iter()
            .filter(|r| r.pending)
            .map(|r| r.name)
            .collect(),
    )
}

/// Outcome of a Hermes plugin update: the plugins that updated and the ones that failed.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginApplyResult {
    pub updated: Vec<String>,
    pub failed: Vec<String>,
}

impl PluginApplyResult {
    pub fn complete(&self) -> bool {
        self.failed.is_empty()
    }

    /// `done`, `partial` or `failed`: any failure keeps the job out of `done`.
    pub fn state(&self) -> &'static str {
        if self.failed.is_empty() {
            "done"
        } else if self.updated.is_empty() {
            "failed"
        } else {
            "partial"
        }
    }

    pub fn summary(&self) -> String {
        let mut msg = if self.updated.is_empty() {
            "No plugin was updated".to_string()
        } else {
            format!("Hermes plugins updated: {}", self.updated.join(", "))
        };
        if !self.failed.is_empty() {
            msg.push_str(&format!("; failed: {}", self.failed.join(", ")));
        }
        msg
    }
}

/// Build the Hermes plugins product row from the per-plugin rows. Each plugin keeps its own
/// versions; the product itself has no version, so its pending identity is the pending plugin
/// set. Pure.
pub fn plugins_update(rows: Vec<PluginRow>) -> ProductUpdate {
    let mut p = base("hermes-plugins");
    p.installed = true;
    p.can_update = true;
    p.update_note = "Runs hermes plugins update for every plugin with an update. The Claude and Antigravity providers are plugins, so keeping them current keeps those sign-ins working.".into();
    let pending: Vec<&PluginRow> = rows.iter().filter(|r| r.pending).collect();
    p.components = rows
        .iter()
        .map(|r| UpdateComponent {
            name: r.name.clone(),
            current: r.current.clone(),
            latest: r.latest.clone(),
            note: r.note.clone(),
            pending: r.pending,
        })
        .collect();
    if pending.is_empty() {
        p.state = "up_to_date".into();
        p.detail = format!("Every one of the {} plugins is current", rows.len());
    } else {
        let names: Vec<&str> = pending.iter().map(|r| r.name.as_str()).collect();
        p.state = "available".into();
        p.detail = format!("Updates for {}", names.join(", "));
        p.pending_key = plugin_pending_key(&rows);
    }
    p
}

/// Deterministic identity of the pending plugin set: names with their current and target
/// versions (or the fix note when no version is reported). Pure.
pub fn plugin_pending_key(rows: &[PluginRow]) -> Option<String> {
    let parts: Vec<String> = rows
        .iter()
        .filter(|r| r.pending)
        .map(|r| {
            let cur = r.current.as_deref().unwrap_or("?");
            let to = match r.latest.as_deref() {
                Some(v) => v,
                None => r.note.as_str(),
            };
            format!("{}@{cur}>{to}", r.name)
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(";"))
    }
}

pub fn check_plugins() -> ProductUpdate {
    let mut p = base("hermes-plugins");
    if procs::find("hermes").is_none() {
        p.state = "not_installed".into();
        p.detail = "hermes was not found on PATH".into();
        return p;
    }
    let out = procs::run_with_timeout(
        "hermes",
        &["plugins", "check-updates", "--json"],
        None,
        None,
        Duration::from_secs(120),
    );
    match out.ok().and_then(|(_, o, _)| plugin_rows(&o)) {
        Some(rows) => plugins_update(rows),
        None => {
            p.installed = true;
            p.can_update = true;
            p.detail = "Could not check: hermes plugins check-updates gave no result".into();
            p
        }
    }
}

/// When the next update check runs: soon after a check that could not reach a source (offline,
/// GitHub or npm down), otherwise every three hours. Pure.
pub fn next_check_secs(report: &UpdateReport) -> u64 {
    if report
        .products
        .iter()
        .any(|p| p.detail.starts_with("Could not"))
    {
        15 * 60
    } else {
        3 * 3600
    }
}

/// True when this executable runs out of a Cargo `target` directory (a source build).
pub fn is_source_build(exe: &Path) -> bool {
    let s = exe.display().to_string().replace('\\', "/").to_lowercase();
    s.contains("/target/release/") || s.contains("/target/debug/")
}

pub fn check_studio() -> ProductUpdate {
    let mut p = base("studio");
    p.installed = true;
    let cur = env!("CARGO_PKG_VERSION").to_string();
    p.current = Some(cur.clone());
    let exe = std::env::current_exe().unwrap_or_default();
    if is_source_build(&exe) {
        p.update_note = "This copy runs from a source build. Update with git pull and npm run tauri build, so the agentos-hub path registered in your agents stays the same.".into();
    } else {
        p.can_update = true;
        p.update_note = "Downloads the installer from GitHub, checks its SHA-256 digest, then runs it. Studio closes while it installs.".into();
    }
    match releases(STUDIO_REPO) {
        Ok(list) => {
            let latest = list
                .first()
                .map(|r| r.tag_name.trim_start_matches('v').to_string());
            p.latest = latest.clone();
            if latest.as_deref().is_some_and(|l| newer(l, &cur)) {
                p.state = "available".into();
                p.detail = format!("{cur} -> {}", latest.unwrap_or_default());
                p.changelog = Some(releases_changelog(&list, &cur));
            } else {
                p.state = "up_to_date".into();
                p.detail = "Up to date".into();
            }
        }
        Err(api_error) => {
            let from_feed = http_text(STUDIO_FEED)
                .map_err(|e| anyhow!("{e:#}"))
                .and_then(|t| {
                    feed_version(&t).ok_or_else(|| anyhow!("the updater feed has no version"))
                });
            match from_feed {
                Ok(newest) => {
                    p.latest = Some(newest.clone());
                    if newer(&newest, &cur) {
                        p.state = "available".into();
                        p.detail = format!(
                            "{cur} -> {newest} (from the release feed; the GitHub API was unavailable: {api_error:#})"
                        );
                    } else {
                        p.state = "up_to_date".into();
                        p.detail = "Up to date (checked the release feed; the GitHub API was unavailable)".into();
                    }
                }
                Err(feed_error) => {
                    p.detail = format!(
                        "Could not reach GitHub: {api_error:#}; the release feed also failed: {feed_error:#}"
                    )
                }
            }
        }
    }
    p
}

/// The identity of the pending update used by skip, snooze and one-time notifications.
fn update_identity(p: &ProductUpdate) -> Option<String> {
    p.latest.clone().or_else(|| p.pending_key.clone())
}

fn decorate(c: &rusqlite::Connection, p: &mut ProductUpdate) {
    let identity = update_identity(p);
    let skip = store::kv_get(c, &format!("update.skip.{}", p.product))
        .ok()
        .flatten();
    p.skipped = skip.is_some() && skip == identity;
    p.snoozed_until = read_snooze(c, &p.product, identity.as_deref());
    // A product that cannot update itself (a source build of Studio, for one) never raises
    // a banner: its card carries the note on how to update instead.
    p.alert = p.state == "available" && p.can_update && !p.skipped && p.snoozed_until.is_none();
}

/// A snooze value is `<until>|<version>`: the release the owner asked to be reminded about
/// again. A snooze only silences the version it was set on, so a newer release always comes
/// through. A bare timestamp (written before snoozes carried a version) is dropped, because
/// an unknown version must never hide a release.
fn read_snooze(c: &rusqlite::Connection, product: &str, latest: Option<&str>) -> Option<i64> {
    let key = format!("update.snooze.{product}");
    let raw = store::kv_get(c, &key).ok().flatten()?;
    let parsed = raw
        .split_once('|')
        .and_then(|(until, version)| Some((until.parse::<i64>().ok()?, version)));
    let Some((until, version)) = parsed else {
        let _ = store::kv_delete(c, &key);
        return None;
    };
    if until <= store::now() || version.is_empty() {
        let _ = store::kv_delete(c, &key);
        return None;
    }
    if latest.is_some_and(|l| l != version) {
        let _ = store::kv_delete(c, &key);
        return None;
    }
    Some(until)
}

/// The version a product's last check reported. The snooze writer reads it back so the
/// reminder remembers exactly which release the owner deferred. Reads the stored report
/// object and the older bare-array shape.
fn latest_in_report(json: &str, product: &str) -> Option<String> {
    let root: Value = serde_json::from_str(json).ok()?;
    let list = root.get("products").unwrap_or(&root);
    list.as_array()?
        .iter()
        .find(|p| p.get("product").and_then(Value::as_str) == Some(product))
        .and_then(|p| {
            ["latest", "pending_key"]
                .iter()
                .find_map(|k| p.get(*k).and_then(Value::as_str).map(str::to_string))
        })
}

/// The last saved check, so a reloaded window shows the products and when they were checked
/// instead of an empty screen. Older stores hold only the product array without a report time.
pub fn saved_report_in(c: &rusqlite::Connection) -> Option<UpdateReport> {
    let raw = store::kv_get(c, "update.last_report").ok().flatten()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    if v.is_array() {
        let products: Vec<ProductUpdate> = serde_json::from_value(v).ok()?;
        let checked_at = products.iter().map(|p| p.checked_at).max().unwrap_or(0);
        return Some(UpdateReport {
            products,
            checked_at,
        });
    }
    serde_json::from_value(v).ok()
}

pub fn check_all() -> UpdateReport {
    let handles = [
        std::thread::spawn(check_hermes),
        std::thread::spawn(check_claude),
        std::thread::spawn(check_antigravity),
        std::thread::spawn(check_qoder),
        std::thread::spawn(check_plugins),
        std::thread::spawn(check_studio),
    ];
    let products: Vec<ProductUpdate> = handles
        .into_iter()
        .zip(PRODUCTS)
        .map(|(h, name)| {
            h.join().unwrap_or_else(|_| {
                let mut p = base(name);
                p.detail = "The check crashed".into();
                p
            })
        })
        .collect();
    let mut report = UpdateReport {
        products,
        checked_at: store::now(),
    };
    if let Ok(c) = store::open() {
        for p in report.products.iter_mut() {
            decorate(&c, p);
        }
        if let Ok(json) = serde_json::to_string(&report) {
            let _ = store::kv_set(&c, "update.last_report", &json);
        }
    }
    report
}

/// Products that should raise an OS notification now (alerting and not yet notified for
/// this version). Marks them as notified.
pub fn take_notifications(report: &UpdateReport) -> Vec<ProductUpdate> {
    let Ok(c) = store::open() else { return vec![] };
    let mut out = Vec::new();
    for p in report.products.iter().filter(|p| p.alert) {
        let key = format!("update.notified.{}", p.product);
        let latest = update_identity(p).unwrap_or_default();
        if store::kv_get(&c, &key).ok().flatten().as_deref() != Some(latest.as_str()) {
            let _ = store::kv_set(&c, &key, &latest);
            out.push(p.clone());
        }
    }
    out
}

pub fn notification_body(p: &ProductUpdate) -> String {
    let head = match (&p.latest, &p.current) {
        (Some(latest), Some(current)) => {
            format!("{} {latest} is available (you have {current}).", p.label)
        }
        (Some(latest), None) => format!("{} {latest} is available.", p.label),
        _ => format!("{}: {}", p.label, p.detail),
    };
    match p.changelog.as_ref().and_then(|c| c.highlights.first()) {
        Some(h) => format!("{head} {h}"),
        None => head,
    }
}

pub fn skip_version(product: &str, version: &str) -> Result<()> {
    check_product(product)?;
    let version = version.trim();
    if version.is_empty() {
        bail!("No pending version to skip for {product}");
    }
    let c = store::open()?;
    store::kv_set(&c, &format!("update.skip.{product}"), version)?;
    permissions::audit_in(&c, "update.skip", product, version, "ok")
}

pub fn snooze(product: &str, hours: i64) -> Result<i64> {
    check_product(product)?;
    let c = store::open()?;
    let report = store::kv_get(&c, "update.last_report").ok().flatten();
    let version = report
        .as_deref()
        .and_then(|json| latest_in_report(json, product))
        .with_context(|| format!("No checked version for {product}; run Check now first"))?;
    let until = store::now() + hours.clamp(1, 24 * 30) * 3600;
    store::kv_set(
        &c,
        &format!("update.snooze.{product}"),
        &format!("{until}|{version}"),
    )?;
    Ok(until)
}

pub fn clear_skip(product: &str) -> Result<()> {
    check_product(product)?;
    let c = store::open()?;
    store::kv_delete(&c, &format!("update.skip.{product}"))?;
    store::kv_delete(&c, &format!("update.snooze.{product}"))
}

fn check_product(product: &str) -> Result<()> {
    if PRODUCTS.contains(&product) {
        Ok(())
    } else {
        bail!("Unknown product {product}")
    }
}

// ---------------------------------------------------------------- backups

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct BackupManifest {
    pub id: String,
    pub product: String,
    pub created_at: i64,
    pub from_version: String,
    pub to_version: String,
    #[serde(default)]
    pub hermes_commit: Option<String>,
    #[serde(default)]
    pub hermes_install_dir: Option<String>,
    #[serde(default)]
    pub hermes_snapshot: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub dir: String,
}

pub fn backups_root() -> PathBuf {
    store::studio_dir().join("backups")
}

fn write_manifest(m: &mut BackupManifest) -> Result<PathBuf> {
    let dir = backups_root().join(&m.product).join(&m.id);
    std::fs::create_dir_all(&dir)?;
    m.dir = dir.display().to_string();
    std::fs::write(dir.join("manifest.json"), serde_json::to_string_pretty(m)?)?;
    Ok(dir)
}

pub fn list_backups() -> Vec<BackupManifest> {
    let mut out = Vec::new();
    for product in PRODUCTS {
        let Ok(entries) = std::fs::read_dir(backups_root().join(product)) else {
            continue;
        };
        for e in entries.flatten() {
            let f = e.path().join("manifest.json");
            if let Some(m) = std::fs::read_to_string(&f)
                .ok()
                .and_then(|t| serde_json::from_str::<BackupManifest>(&t).ok())
            {
                out.push(m);
            }
        }
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.created_at));
    out
}

fn find_backup(id: &str) -> Result<BackupManifest> {
    list_backups()
        .into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| anyhow!("Backup {id} was not found"))
}

/// Parse the snapshot id from `hermes backup --quick` ("State snapshot created: <id>").
pub fn parse_snapshot_id(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.trim().strip_prefix("State snapshot created:"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------- runners

pub const MAX_JOB_LINES: usize = 200;
pub const MAX_KEPT_JOBS: usize = 30;

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct JobLine {
    pub at: i64,
    pub level: String,
    pub line: String,
}

/// One update or rollback job as the Update Center sees it, with its bounded log so a job that
/// was running when the window reloaded is still visible.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct UpdateJob {
    pub id: String,
    pub product: String,
    pub action: String,
    /// `running`, `done`, `partial` or `failed`.
    pub state: String,
    pub lines: Vec<JobLine>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub ok: Option<bool>,
    /// Structured outcome when the product has one (Hermes plugins: `{updated, failed}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
}

impl UpdateJob {
    pub fn running(&self) -> bool {
        self.state == "running"
    }
}

#[derive(Default)]
pub struct JobRegistry {
    jobs: Vec<UpdateJob>,
}

impl JobRegistry {
    pub fn start(&mut self, id: &str, product: &str, action: &str, at: i64) -> Result<(), String> {
        if let Some(j) = self
            .jobs
            .iter()
            .find(|j| j.running() && j.product == product)
        {
            return Err(format!(
                "{} already has a running update job ({})",
                label(product),
                j.id
            ));
        }
        self.jobs.push(UpdateJob {
            id: id.into(),
            product: product.into(),
            action: action.into(),
            state: "running".into(),
            lines: Vec::new(),
            started_at: at,
            finished_at: None,
            ok: None,
            result: None,
        });
        if self.jobs.len() > MAX_KEPT_JOBS {
            let drop_n = self.jobs.len() - MAX_KEPT_JOBS;
            self.jobs.drain(0..drop_n);
        }
        Ok(())
    }

    pub fn line(&mut self, id: &str, at: i64, level: &str, line: &str) {
        let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) else {
            return;
        };
        if j.lines.len() >= MAX_JOB_LINES {
            j.lines.remove(0);
        }
        j.lines.push(JobLine {
            at,
            level: level.into(),
            line: line.into(),
        });
    }

    pub fn finish(&mut self, id: &str, at: i64, ok: bool, line: &str) -> Option<UpdateJob> {
        let state = if ok { "done" } else { "failed" };
        self.finish_state(id, at, state, ok, line, None)
    }

    /// Finish a job with an explicit state (`done`, `partial` or `failed`) and a structured
    /// result. A partial job is not a success: `ok` stays false.
    pub fn finish_state(
        &mut self,
        id: &str,
        at: i64,
        state: &str,
        ok: bool,
        line: &str,
        result: Option<Value>,
    ) -> Option<UpdateJob> {
        self.line(id, at, if ok { "ok" } else { "error" }, line);
        let j = self.jobs.iter_mut().find(|j| j.id == id)?;
        j.state = state.into();
        j.finished_at = Some(at);
        j.ok = Some(ok);
        j.result = result;
        Some(j.clone())
    }

    pub fn get(&self, id: &str) -> Option<&UpdateJob> {
        self.jobs.iter().find(|j| j.id == id)
    }

    pub fn running_for(&self, product: &str) -> Option<&UpdateJob> {
        self.jobs
            .iter()
            .find(|j| j.running() && j.product == product)
    }

    /// Newest first.
    pub fn recent(&self) -> Vec<UpdateJob> {
        self.jobs.iter().rev().cloned().collect()
    }
}

fn registry() -> &'static std::sync::Mutex<JobRegistry> {
    static REG: std::sync::OnceLock<std::sync::Mutex<JobRegistry>> = std::sync::OnceLock::new();
    REG.get_or_init(|| std::sync::Mutex::new(JobRegistry::default()))
}

/// Recent update jobs, newest first.
pub fn recent_jobs() -> Vec<UpdateJob> {
    registry().lock().map(|g| g.recent()).unwrap_or_default()
}

fn emit_job(app: &AppHandle, job: &UpdateJob) {
    let _ = app.emit(EV_UPDATE_JOB, job);
}

#[derive(Serialize, Clone, Debug)]
pub struct ProgressEvent {
    pub job: String,
    pub product: String,
    pub level: String,
    pub line: String,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

struct Progress {
    app: AppHandle,
    job: String,
    product: String,
}

impl Progress {
    fn emit(&self, level: &str, line: impl Into<String>) {
        let line = line.into();
        if let Ok(mut g) = registry().lock() {
            g.line(&self.job, store::now(), level, &line);
        }
        let _ = self.app.emit(
            EV_UPDATE_PROGRESS,
            ProgressEvent {
                job: self.job.clone(),
                product: self.product.clone(),
                level: level.into(),
                line,
                done: false,
                ok: None,
            },
        );
    }
    fn finish(&self, ok: bool, line: impl Into<String>) {
        self.finish_state(if ok { "done" } else { "failed" }, ok, line.into(), None);
    }
    fn finish_state(&self, state: &str, ok: bool, line: String, result: Option<Value>) {
        let finished = registry()
            .lock()
            .ok()
            .and_then(|mut g| g.finish_state(&self.job, store::now(), state, ok, &line, result));
        if let Some(job) = finished {
            emit_job(&self.app, &job);
        }
        let _ = self.app.emit(
            EV_UPDATE_PROGRESS,
            ProgressEvent {
                job: self.job.clone(),
                product: self.product.clone(),
                level: if ok { "ok" } else { "error" }.into(),
                line,
                done: true,
                ok: Some(ok),
            },
        );
    }
}

/// Run a tool, streaming each output line; returns the exit code and the full output.
fn stream(pg: &Progress, tool: &str, args: &[&str], cwd: Option<&Path>) -> Result<(i32, String)> {
    let exe = procs::find(tool).ok_or_else(|| anyhow!("{tool} is not installed"))?;
    pg.emit("cmd", format!("$ {tool} {}", args.join(" ")));
    let mut cmd = procs::command(&exe);
    cmd.args(args)
        .env("PYTHONIOENCODING", "utf-8")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let mut child = cmd.spawn().with_context(|| format!("starting {tool}"))?;
    let (tx, rx) = std::sync::mpsc::channel::<(bool, String)>();
    let mut threads = Vec::new();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        threads.push(std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send((false, l));
            }
        }));
    }
    if let Some(err) = child.stderr.take() {
        let tx = tx.clone();
        threads.push(std::thread::spawn(move || {
            for l in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx.send((true, l));
            }
        }));
    }
    drop(tx);
    let mut all = String::new();
    for (is_err, l) in rx {
        let l = procs::clean_line(&l);
        all.push_str(&l);
        all.push('\n');
        pg.emit(if is_err { "err" } else { "out" }, l);
    }
    for t in threads {
        let _ = t.join();
    }
    let code = child.wait()?.code().unwrap_or(-1);
    Ok((code, all))
}

fn require_ok(pg: &Progress, tool: &str, args: &[&str], cwd: Option<&Path>) -> Result<String> {
    let (code, out) = stream(pg, tool, args, cwd)?;
    if code != 0 {
        bail!("{tool} {} exited with code {code}", args.join(" "));
    }
    Ok(out)
}

/// How a job closes: a plain success line, or a structured plugin result whose state is
/// derived from the updated and failed lists.
enum JobEnd {
    Done(String),
    Plugin(PluginApplyResult),
}

fn spawn_job(
    app: AppHandle,
    product: &str,
    action: &'static str,
    target: String,
    f: impl FnOnce(&Progress) -> Result<JobEnd> + Send + 'static,
) -> Result<String> {
    Ok(spawn_job_joined(app, product, action, target, f)?.0)
}

fn spawn_job_joined(
    app: AppHandle,
    product: &str,
    action: &'static str,
    target: String,
    f: impl FnOnce(&Progress) -> Result<JobEnd> + Send + 'static,
) -> Result<(String, std::thread::JoinHandle<()>)> {
    let job = store::new_id();
    {
        let mut g = registry()
            .lock()
            .map_err(|_| anyhow!("the update job registry is unavailable"))?;
        g.start(&job, product, action, store::now())
            .map_err(|e| anyhow!(e))?;
        if let Some(view) = g.get(&job) {
            emit_job(&app, view);
        }
    }
    let pg = Progress {
        app,
        job: job.clone(),
        product: product.to_string(),
    };
    let product_owned = product.to_string();
    let target_owned = target.clone();
    let handle = std::thread::spawn(move || match f(&pg) {
        Ok(JobEnd::Done(msg)) => {
            permissions::audit(action, &target, &msg, "ok");
            if action == "update.apply" {
                let title = format!("{} updated", label(&product_owned));
                let _ =
                    crate::reports::record_here("update.applied", "", &title, &msg, &target_owned);
            }
            pg.finish(true, msg);
        }
        Ok(JobEnd::Plugin(result)) => {
            let msg = result.summary();
            let state = result.state();
            let ok = result.complete();
            let value = serde_json::to_value(&result).ok();
            permissions::audit(action, &target, &msg, if ok { "ok" } else { "error" });
            if action == "update.apply" {
                let title = format!("{} updated", label(&product_owned));
                let _ =
                    crate::reports::record_here("update.applied", "", &title, &msg, &target_owned);
            }
            pg.finish_state(state, ok, msg, value);
        }
        Err(e) => {
            permissions::audit(action, &target, &format!("{e:#}"), "error");
            pg.finish(false, format!("{e:#}"));
        }
    });
    Ok((job, handle))
}

fn studio_asset(rel: &Release) -> Option<&ReleaseAsset> {
    let want: fn(&str) -> bool = if cfg!(windows) {
        |n| n.ends_with("-setup.exe")
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            |n| n.ends_with("aarch64.dmg")
        } else {
            |n| n.ends_with("x64.dmg")
        }
    } else {
        |n| n.ends_with(".AppImage")
    };
    rel.assets.iter().find(|a| want(&a.name))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Download the Studio installer for `version`, verify its SHA-256 against the published digest
/// or checksum file, verify its minisign signature against the embedded updater key, and store it
/// in `dir`. The GitHub API supplies the asset and its digest; when the API is unreachable (an
/// exhausted anonymous quota returns 403) the published checksum file on github.com verifies the
/// same download, so an update never depends on the API quota alone. The signature check is what
/// makes the path independent of the account that serves the bytes: only a release signed with the
/// Studio key can be installed.
fn install_studio_release(pg: &Progress, version: &str, dir: &Path) -> Result<PathBuf> {
    let tag = format!("v{}", version.trim_start_matches('v'));
    match install_studio_from_api(pg, &tag, dir) {
        Ok(path) => Ok(path),
        Err(api_error) => {
            pg.emit(
                "step",
                format!(
                    "GitHub API unavailable ({api_error:#}); verifying {} from the release checksums",
                    studio_sums_file()
                ),
            );
            install_studio_from_sums(pg, &tag, dir)
        }
    }
}

fn b64_text(value: &str, what: &str) -> Result<String> {
    let bytes = BASE64
        .decode(value.trim())
        .with_context(|| format!("decoding {what}"))?;
    String::from_utf8(bytes).with_context(|| format!("{what} is not UTF-8 text"))
}

/// Verify an installer download against a minisign public key. The signature published next to
/// the installer is base64 of the minisign signature text, the same encoding the updater plugin
/// verifies from the signed feed. When the signed trusted comment names a version, it must match
/// the release being installed, so a valid signature for an older build cannot be passed off as a
/// newer one.
fn check_installer_signature_with_key(
    key_b64: &str,
    name: &str,
    version: &str,
    bytes: &[u8],
    signature_b64: &str,
) -> Result<()> {
    let key_text = b64_text(key_b64, "the Studio signing key")?;
    let key = PublicKey::decode(&key_text)
        .map_err(|e| anyhow!("the embedded Studio signing key is invalid: {e}"))?;
    let sig_text = b64_text(signature_b64, &format!("the signature for {name}"))?;
    let signature = Signature::decode(&sig_text)
        .map_err(|e| anyhow!("the signature published for {name} is invalid: {e}"))?;
    key.verify(bytes, &signature, true)
        .map_err(|e| anyhow!("Signature check failed for {name}: {e}. Nothing was installed."))?;
    if let Some(signed) = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
    {
        if !version_matches(signed, version) {
            bail!(
                "The signature published for {name} is for version {signed}, not {version}. Nothing was installed."
            );
        }
    }
    Ok(())
}

/// Compare a version from the signed trusted comment with the release being installed, treating
/// `2.1.0` and `v2.1.0` as the same release. Pure.
fn version_matches(signed: &str, version: &str) -> bool {
    let norm = |v: &str| v.trim().trim_start_matches('v').to_string();
    norm(signed) == norm(version)
}

fn check_installer_signature(
    name: &str,
    version: &str,
    bytes: &[u8],
    signature_b64: &str,
) -> Result<()> {
    check_installer_signature_with_key(STUDIO_SIGNING_KEY_B64, name, version, bytes, signature_b64)
}

fn verify_studio_installer(
    pg: &Progress,
    name: &str,
    version: &str,
    bytes: &[u8],
    signature_b64: &str,
) -> Result<()> {
    check_installer_signature(name, version, bytes, signature_b64)?;
    pg.emit(
        "ok",
        format!("Signature verified against the embedded Studio key ({name})"),
    );
    Ok(())
}

/// A release asset name becomes a file name in the download folder, so refuse anything that could
/// climb out of it.
fn safe_asset_name(name: &str) -> Result<()> {
    ensure!(!name.trim().is_empty(), "the release asset has no name");
    ensure!(
        !name.contains('/')
            && !name.contains('\\')
            && !name.contains(':')
            && !name.contains("..")
            && !name.chars().any(char::is_control),
        "refusing an unsafe release asset name: {name}"
    );
    Ok(())
}

fn install_studio_from_sums(pg: &Progress, tag: &str, dir: &Path) -> Result<PathBuf> {
    let base = format!("https://github.com/{STUDIO_REPO}/releases/download/{tag}");
    let sums = http_text(&format!("{base}/{}", studio_sums_file()))
        .with_context(|| format!("reading {} for {tag}", studio_sums_file()))?;
    let (name, want) = sums_find(&sums, studio_asset_suffix()).ok_or_else(|| {
        anyhow!(
            "{tag} has no {} entry in {}",
            studio_asset_suffix(),
            studio_sums_file()
        )
    })?;
    pg.emit("step", format!("Downloading {name}"));
    let bytes = http_bytes(&format!("{base}/{name}"))?;
    let got = sha256_hex(&bytes);
    if !want.eq_ignore_ascii_case(&got) {
        bail!("Checksum mismatch for {name}: expected {want}, got {got}. Nothing was installed.");
    }
    pg.emit("ok", format!("SHA-256 verified: {got} ({name})"));
    safe_asset_name(&name)?;
    let signature = http_text(&format!("{base}/{name}.sig")).map_err(|e| {
        anyhow!(
            "Could not read the signature for {name} in release {tag} ({e:#}). Refusing to run an unverified installer."
        )
    })?;
    verify_studio_installer(pg, &name, tag.trim_start_matches('v'), &bytes, &signature)?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(&name);
    std::fs::write(&path, &bytes)?;
    pg.emit("step", format!("Saved {}", path.display()));
    Ok(path)
}

fn install_studio_from_api(pg: &Progress, tag: &str, dir: &Path) -> Result<PathBuf> {
    let text = github_text(&format!(
        "https://api.github.com/repos/{STUDIO_REPO}/releases/tags/{tag}"
    ))?;
    let rel: Release = serde_json::from_str(&text).context("parsing the release")?;
    let asset = studio_asset(&rel)
        .ok_or_else(|| anyhow!("Release {tag} has no installer for this platform"))?;
    pg.emit(
        "step",
        format!(
            "Downloading {} ({:.1} MB)",
            asset.name,
            asset.size as f64 / 1_048_576.0
        ),
    );
    let bytes = http_bytes(&asset.browser_download_url)?;
    let got = sha256_hex(&bytes);
    match asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
    {
        Some(want) if want.eq_ignore_ascii_case(&got) => {
            pg.emit("ok", format!("SHA-256 verified: {got}"))
        }
        Some(want) => bail!(
            "Checksum mismatch for {}: expected {want}, got {got}. Nothing was installed.",
            asset.name
        ),
        None => bail!(
            "GitHub did not publish a digest for {}. Refusing to run an unverified installer.",
            asset.name
        ),
    }
    safe_asset_name(&asset.name)?;
    let signature = http_text(&format!("{}.sig", asset.browser_download_url)).map_err(|e| {
        anyhow!(
            "Could not read the signature for {} in release {tag} ({e:#}). Refusing to run an unverified installer.",
            asset.name
        )
    })?;
    verify_studio_installer(
        pg,
        &asset.name,
        tag.trim_start_matches('v'),
        &bytes,
        &signature,
    )?;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(&asset.name);
    std::fs::write(&path, &bytes)?;
    pg.emit("step", format!("Saved {}", path.display()));
    Ok(path)
}

/// Where the installed Studio lives after the setup program runs.
#[cfg(not(windows))]
fn installed_studio_exe() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        let p = PathBuf::from("/Applications/AgentOS Studio.app/Contents/MacOS/agentos-studio");
        if p.exists() {
            return p;
        }
    }
    std::env::current_exe().unwrap_or_default()
}

/// Flags for the setup program. The Windows setup runs without a wizard and starts the new
/// version itself (`/R`); the other platforms take their installer as shipped.
fn installer_args() -> &'static [&'static str] {
    if cfg!(windows) {
        &["/S", "/R"]
    } else {
        &[]
    }
}

/// Run the installer and hand over to the new version. On Windows the setup program stops this
/// window, installs over it and starts the new copy, so the owner sees the app close and come
/// back updated without touching a wizard. A failed installer keeps this window open and
/// reports why, so the owner never loses the app.
fn install_and_restart(pg: &Progress, path: &Path, app: &AppHandle) -> Result<String> {
    pg.emit(
        "step",
        if cfg!(windows) {
            "Installing silently. Studio closes and the new version starts by itself."
        } else {
            "Running the installer. Studio waits for it to finish."
        },
    );
    let mut child = std::process::Command::new(path)
        .args(installer_args())
        .spawn()
        .with_context(|| format!("starting {}", path.display()))?;
    #[cfg(windows)]
    {
        // The window that started the update is gone before the installer finishes, so the
        // Reports feed gets its row now, while there is still a process to write it.
        let _ = crate::reports::record_here(
            "update.started",
            "",
            "AgentOS Studio installer running",
            "Silent install in progress. Studio closes itself and the new version starts; if the installer fails, Studio stays open and the Update Center says why.",
            &path.display().to_string(),
        );
    }
    let status = child.wait()?;
    if !status.success() {
        bail!(
            "The installer exited with {status}. Studio is still open; run the update again when ready. Installer: {}",
            path.display()
        );
    }
    pg.emit("ok", "Installer finished");
    #[cfg(windows)]
    {
        // /S /R: the setup program already restarted Studio. Starting it here too would open a
        // second window, so this one simply closes.
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            app.exit(0);
        });
        Ok("Installed. The new version is starting now; this window closes.".to_string())
    }
    #[cfg(not(windows))]
    {
        let exe = installed_studio_exe();
        match std::process::Command::new(&exe).spawn() {
            Ok(_) => {
                let app = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(1200));
                    app.exit(0);
                });
                Ok(format!(
                    "Installed and started {} so the new version is running now.",
                    exe.display()
                ))
            }
            Err(e) => Ok(format!(
                "Installed. Could not start {} automatically ({e}); open AgentOS Studio from the Start menu.",
                exe.display()
            )),
        }
    }
}

fn backup_id(version: &str) -> String {
    format!(
        "{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        version.trim_start_matches('v')
    )
}

/// Back up, then install the latest version. Returns a job id; progress streams on
/// `agentos://update-progress`. Updating is the owner's click (or the auto policy), so it does
/// not pass through the approval guard; rollback still does.
pub fn apply_update(app: AppHandle, product: &str) -> Result<String> {
    Ok(start_apply(app, product)?.0)
}

fn start_apply(app: AppHandle, product: &str) -> Result<(String, std::thread::JoinHandle<()>)> {
    check_product(product)?;
    let status = match product {
        "hermes" => check_hermes(),
        "claude-code" => check_claude(),
        "antigravity" => check_antigravity(),
        "qoder" => check_qoder(),
        "hermes-plugins" => check_plugins(),
        _ => check_studio(),
    };
    if status.state != "available" {
        if status.state == "up_to_date" {
            bail!(
                "{} is already up to date ({})",
                status.label,
                status.current.unwrap_or_default()
            );
        }
        bail!(
            "Could not confirm the latest {} version: {}. Nothing was changed.",
            status.label,
            status.detail
        );
    }
    if !status.can_update {
        bail!("{}", status.update_note);
    }
    let pending_plugins: Vec<String> = status
        .components
        .iter()
        .filter(|c| c.pending)
        .map(|c| c.name.clone())
        .collect();
    let from = status.current.clone().unwrap_or_else(|| {
        if product == "hermes-plugins" {
            format!("{} pending", pending_plugins.len())
        } else {
            String::new()
        }
    });
    let to = status
        .latest
        .clone()
        .unwrap_or_else(|| pending_plugins.join(", "));
    let product_s = product.to_string();
    let app2 = app.clone();
    spawn_job_joined(
        app,
        product,
        "update.apply",
        format!("{product} {from} -> {to}"),
        move |pg| {
            let mut m = BackupManifest {
                id: backup_id(&from),
                product: product_s.clone(),
                created_at: store::now(),
                from_version: from.clone(),
                to_version: to.clone(),
                ..Default::default()
            };
            match product_s.as_str() {
                "hermes" => {
                    pg.emit("step", "Reading the update plan");
                    let _ = stream(pg, "hermes", &["update", "--plan"], None);
                    pg.emit(
                        "step",
                        "Backing up Hermes state and recording the code commit",
                    );
                    let (dir, _) =
                        hermes_install().ok_or_else(|| anyhow!("hermes is not installed"))?;
                    if let Some(d) = &dir {
                        let (_, out) = stream(pg, "git", &["rev-parse", "HEAD"], Some(d))?;
                        m.hermes_commit = out
                            .lines()
                            .next()
                            .map(|s| s.trim().to_string())
                            .filter(|s| s.len() >= 7);
                        m.hermes_install_dir = Some(d.display().to_string());
                    }
                    let label = format!("studio-pre-update-{from}");
                    let out = require_ok(
                        pg,
                        "hermes",
                        &["backup", "--quick", "--label", &label],
                        None,
                    )?;
                    m.hermes_snapshot = parse_snapshot_id(&out);
                    m.note = "Rollback pins the Hermes code to the recorded commit. Restore state with /snapshot restore <id> in a Hermes terminal.".into();
                    write_manifest(&mut m)?;
                    pg.emit("ok", format!("Backup {} saved", m.id));
                    pg.emit("step", "Installing the update (the gateway will restart)");
                    require_ok(pg, "hermes", &["update", "--yes"], None)?;
                    let now = hermes_install().map(|(_, l)| l).unwrap_or_default();
                    Ok(JobEnd::Done(format!("Hermes updated: {now}")))
                }
                "claude-code" => {
                    m.note = format!("Rollback runs claude install {from} --force.");
                    write_manifest(&mut m)?;
                    pg.emit(
                        "ok",
                        format!("Backup {} saved (version {from} recorded)", m.id),
                    );
                    require_ok(pg, "claude", &["update"], None)?;
                    let now = procs::version("claude").unwrap_or_default();
                    Ok(JobEnd::Done(format!("Claude Code updated: {now}")))
                }
                "antigravity" => {
                    m.note = "The Antigravity CLI replaces itself. To go back, install the older release again from its GitHub releases.".into();
                    write_manifest(&mut m)?;
                    require_ok(pg, "agy", &["update"], None)?;
                    let now = procs::version("agy").unwrap_or_default();
                    Ok(JobEnd::Done(format!("Antigravity CLI updated: {now}")))
                }
                "qoder" => {
                    m.note = format!("Rollback reinstalls @qoder-ai/qodercli@{from} with npm.");
                    write_manifest(&mut m)?;
                    let bin = if procs::find("qoder").is_some() {
                        "qoder"
                    } else {
                        "qodercli"
                    };
                    require_ok(pg, bin, &["update"], None)?;
                    let now = procs::version("qodercli")
                        .or_else(|| procs::version("qoder"))
                        .unwrap_or_default();
                    Ok(JobEnd::Done(format!("Qoder CLI updated: {now}")))
                }
                "hermes-plugins" => {
                    m.note = "Plugins have no rollback here; Hermes keeps each plugin's previous commit in its own history.".into();
                    write_manifest(&mut m)?;
                    // One stale plugin must not fail the whole product: if the bulk command
                    // fails, each pending plugin is tried alone and every failure is named.
                    match stream(pg, "hermes", &["plugins", "update"], None) {
                        Ok((0, _)) => Ok(JobEnd::Plugin(PluginApplyResult {
                            updated: pending_plugins,
                            failed: Vec::new(),
                        })),
                        Ok((code, _)) => {
                            pg.emit(
                                "err",
                                format!(
                                    "hermes plugins update exited {code}; retrying each plugin alone"
                                ),
                            );
                            let still_pending = procs::run_with_timeout(
                                "hermes",
                                &["plugins", "check-updates", "--json"],
                                None,
                                None,
                                Duration::from_secs(120),
                            )
                            .ok()
                            .and_then(|(_, out, _)| plugins_pending(&out))
                            .unwrap_or_default();
                            if still_pending.is_empty() {
                                bail!("hermes plugins update exited {code} and no pending plugin was named");
                            }
                            let mut updated: Vec<String> = pending_plugins
                                .iter()
                                .filter(|n| !still_pending.contains(n))
                                .cloned()
                                .collect();
                            let mut failed = Vec::new();
                            for name in &still_pending {
                                match stream(pg, "hermes", &["plugins", "update", name], None) {
                                    Ok((0, _)) => updated.push(name.clone()),
                                    Ok((c, _)) => failed.push(format!("{name} (exit {c})")),
                                    Err(e) => failed.push(format!("{name} ({e})")),
                                }
                            }
                            Ok(JobEnd::Plugin(PluginApplyResult { updated, failed }))
                        }
                        Err(e) => Err(e),
                    }
                }
                _ => {
                    m.note = format!("Rollback downloads and runs the v{from} installer.");
                    if let Ok(exe) = std::env::current_exe() {
                        m.files.push(exe.display().to_string());
                    }
                    let dir = write_manifest(&mut m)?;
                    pg.emit("ok", format!("Backup {} saved", m.id));
                    let path = install_studio_release(pg, &to, &dir.join("downloads"))?;
                    install_and_restart(pg, &path, &app2).map(JobEnd::Done)
                }
            }
        },
    )
}

/// `updates.auto_apply`: `cli` (default) updates every CLI tool without a click, `all` adds
/// Studio (still ending in a restart click from Update Center), `off` returns to click-to-apply.
pub const AUTO_APPLY: &str = "updates.auto_apply";

/// `updates.last_auto`: JSON object keyed by product with the latest automatic update decision,
/// one record per product, so an automatic update is never silent.
pub const AUTO_LAST: &str = "updates.last_auto";

/// One automatic update decision: what the policy chose for a product and what came of starting it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AutoApplyRecord {
    pub product: String,
    pub policy: String,
    pub action: String,
    /// `started` when the update job was spawned, `refused` when it could not start.
    pub state: String,
    pub at: i64,
    pub job: Option<String>,
    pub detail: String,
}

pub fn auto_apply_policy() -> String {
    store::open()
        .ok()
        .and_then(|c| store::kv_get(&c, AUTO_APPLY).ok().flatten())
        .map(|v| v.trim().to_lowercase())
        .filter(|v| matches!(v.as_str(), "cli" | "all" | "off"))
        .unwrap_or_else(|| "cli".into())
}

pub fn set_auto_apply(policy: &str) -> Result<()> {
    let policy = policy.trim().to_lowercase();
    if !matches!(policy.as_str(), "cli" | "all" | "off") {
        bail!("updates.auto_apply must be cli, all or off");
    }
    let c = store::open()?;
    store::kv_set(&c, AUTO_APPLY, &policy)
}

/// The products the policy applies without a click. Pure: `off` picks nothing, `cli` picks every
/// alerting product that can update itself except Studio, `all` adds Studio.
pub fn auto_plan(policy: &str, report: &UpdateReport) -> Vec<String> {
    if policy == "off" {
        return vec![];
    }
    report
        .products
        .iter()
        .filter(|p| p.alert && p.can_update && p.state == "available")
        .filter(|p| p.product != "studio" || policy == "all")
        .map(|p| p.product.clone())
        .collect()
}

/// Store one automatic decision in kv `updates.last_auto` (merged by product) and mirror it as
/// one exchange log row.
pub fn record_auto_in(c: &rusqlite::Connection, record: &AutoApplyRecord) -> Result<()> {
    let mut map: serde_json::Map<String, Value> = store::kv_get(c, AUTO_LAST)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    map.insert(record.product.clone(), serde_json::to_value(record)?);
    store::kv_set(c, AUTO_LAST, &Value::Object(map).to_string())?;
    let detail = serde_json::to_string(record)?;
    crate::agent_log::record_in(
        c,
        &crate::agent_log::NewEvent {
            kind: "note",
            from_agent: "studio",
            summary: &format!(
                "Automatic update {}: {} ({})",
                record.state, record.product, record.policy
            ),
            detail: &detail,
            ..Default::default()
        },
    )?;
    Ok(())
}

fn record_auto(record: &AutoApplyRecord) {
    if let Ok(c) = store::open() {
        let _ = record_auto_in(&c, record);
    }
}

/// Start the updates the policy covers, one at a time so two tools never update together.
/// Returns the products it started; the caller skips their notification because a CLI update
/// never prompts. Every start or refusal writes an `updates.last_auto` record and an exchange
/// log row; the job itself emits `update-job` and `update-progress`.
pub fn auto_apply(app: &AppHandle, report: &UpdateReport) -> Vec<String> {
    let policy = auto_apply_policy();
    let due = auto_plan(&policy, report);
    if due.is_empty() {
        return vec![];
    }
    let app = app.clone();
    let plan = due.clone();
    std::thread::spawn(move || {
        for product in plan {
            let at = store::now();
            match start_apply(app.clone(), &product) {
                Ok((job, handle)) => {
                    record_auto(&AutoApplyRecord {
                        product: product.clone(),
                        policy: policy.clone(),
                        action: "update.apply".into(),
                        state: "started".into(),
                        at,
                        job: Some(job),
                        detail: format!("Started automatically under the {policy} policy"),
                    });
                    let _ = handle.join();
                }
                Err(e) => {
                    let message = format!("auto apply skipped: {e:#}");
                    record_auto(&AutoApplyRecord {
                        product: product.clone(),
                        policy: policy.clone(),
                        action: "update.apply".into(),
                        state: "refused".into(),
                        at,
                        job: None,
                        detail: message.clone(),
                    });
                    permissions::audit("update.apply", &product, &message, "error");
                }
            }
        }
    });
    due
}

pub fn rollback(app: AppHandle, backup_id: &str, approved: bool) -> Result<String> {
    let m = find_backup(backup_id)?;
    let summary = format!(
        "Roll {} back to {} (backup {}). {}",
        label(&m.product),
        m.from_version,
        m.id,
        m.note
    );
    permissions::guard("update.rollback", &m.product, &summary, approved)?;
    let product = m.product.clone();
    let app2 = app.clone();
    spawn_job(
        app,
        &product,
        "update.rollback",
        format!("{} -> {}", m.product, m.from_version),
        move |pg| {
            match m.product.as_str() {
            "hermes" => {
                let dir = m
                    .hermes_install_dir
                    .clone()
                    .map(PathBuf::from)
                    .ok_or_else(|| anyhow!("This backup has no install directory"))?;
                let commit = m
                    .hermes_commit
                    .clone()
                    .ok_or_else(|| anyhow!("This backup has no recorded commit"))?;
                if !commit.chars().all(|c| c.is_ascii_hexdigit()) {
                    bail!("Recorded commit is not a git hash");
                }
                let (_, status) = stream(
                    pg,
                    "git",
                    &["status", "--porcelain", "--untracked-files=no"],
                    Some(&dir),
                )?;
                if !status.trim().is_empty() {
                    bail!("The Hermes checkout has local changes. Commit or stash them first.");
                }
                require_ok(pg, "git", &["checkout", "--detach", &commit], Some(&dir))?;
                let now = hermes_install().map(|(_, l)| l).unwrap_or_default();
                let restore = m
                    .hermes_snapshot
                    .clone()
                    .map(|s| format!(" To restore Hermes state too, run /snapshot restore {s} in a Hermes terminal."))
                    .unwrap_or_default();
                Ok(JobEnd::Done(format!(
                    "Hermes code pinned to {}: {now}.{restore}",
                    &commit[..commit.len().min(12)]
                )))
            }
            "claude-code" => {
                if parse_version(&m.from_version).is_none() {
                    bail!("Recorded version {} is not valid", m.from_version);
                }
                require_ok(pg, "claude", &["install", &m.from_version, "--force"], None)?;
                Ok(JobEnd::Done(format!(
                    "Claude Code reinstalled at {}",
                    m.from_version
                )))
            }
            "antigravity" => bail!(
                "The Antigravity CLI replaces itself in place. Install the {} release again from its GitHub releases.",
                m.from_version
            ),
            "qoder" => bail!(
                "Reinstall the Qoder CLI from npm: npm install -g @qoder-ai/qodercli@{}",
                m.from_version
            ),
            "hermes-plugins" => bail!("Plugin updates cannot be rolled back from Studio"),
            _ => {
                let path = install_studio_release(
                    pg,
                    &m.from_version,
                    &PathBuf::from(&m.dir).join("downloads"),
                )?;
                install_and_restart(pg, &path, &app2).map(JobEnd::Done)
            }
        }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_updates_and_fixes_are_pending_and_offline_retries_soon() {
        let j = r#"[{"name":"a","update_available":false,"needs_fixing":null},
                   {"name":"antigravity-oauth","update_available":true,"needs_fixing":null},
                   {"name":"c","update_available":false,"needs_fixing":"min_hermes"}]"#;
        assert_eq!(plugins_pending(j).unwrap(), ["antigravity-oauth", "c"]);
        assert_eq!(plugins_pending("[]").unwrap(), Vec::<String>::new());
        assert!(plugins_pending("not json").is_none());
        let detailed = r#"[{"name":"antigravity-oauth","update_available":true,"current_version":"1.2.0","latest_version":"1.3.0","needs_fixing":null},
                            {"name":"claude-oauth","update_available":false,"installed_version":"2.0.0","remote_version":"2.0.0","needs_fixing":null},
                            {"name":"broken","update_available":false,"needs_fixing":"min_hermes 0.24"}]"#;
        let rows = plugin_rows(detailed).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].current.as_deref(), Some("1.2.0"));
        assert_eq!(rows[0].latest.as_deref(), Some("1.3.0"));
        assert_eq!(rows[0].note, "Update available");
        assert!(rows[0].pending);
        assert_eq!(rows[1].note, "Up to date");
        assert!(!rows[1].pending);
        assert_eq!(rows[2].note, "Needs a fix: min_hermes 0.24");
        assert!(rows[2].pending);
        assert_eq!(npm_latest(r#"{"version":"1.1.95"}"#).unwrap(), "1.1.95");
        assert!(npm_latest("{}").is_err());
        let mut r = UpdateReport::default();
        let mut p = base("studio");
        p.detail = "Up to date".into();
        r.products.push(p.clone());
        assert_eq!(next_check_secs(&r), 3 * 3600);
        p.detail = "Could not reach GitHub: timeout".into();
        r.products.push(p);
        assert_eq!(next_check_secs(&r), 15 * 60);
    }

    #[test]
    fn plugin_product_lists_each_plugin_with_its_own_versions() {
        let detailed = r#"[{"name":"antigravity-oauth","update_available":true,"current_version":"1.2.0","latest_version":"1.3.0","needs_fixing":null},
                            {"name":"claude-oauth","update_available":false,"installed_version":"2.0.0","remote_version":"2.0.0","needs_fixing":null},
                            {"name":"broken","update_available":false,"needs_fixing":"min_hermes 0.24"}]"#;
        let p = plugins_update(plugin_rows(detailed).unwrap());
        assert_eq!(p.state, "available");
        assert_eq!(p.current, None);
        assert_eq!(p.latest, None);
        assert_eq!(p.components.len(), 3);
        assert_eq!(p.components[0].current.as_deref(), Some("1.2.0"));
        assert_eq!(p.components[0].latest.as_deref(), Some("1.3.0"));
        assert!(p.components[0].pending);
        assert_eq!(p.components[1].current.as_deref(), Some("2.0.0"));
        assert!(!p.components[1].pending);
        assert!(p.components[2].pending);
        let key = p.pending_key.clone().unwrap();
        assert_eq!(
            key,
            "antigravity-oauth@1.2.0>1.3.0;broken@?>Needs a fix: min_hermes 0.24"
        );
        assert!(!key.contains("installed"));
        let all_current = plugin_rows(
            r#"[{"name":"a","update_available":false,"installed_version":"1.0.0","remote_version":"1.0.0","needs_fixing":null}]"#,
        )
        .unwrap();
        let q = plugins_update(all_current);
        assert_eq!(q.state, "up_to_date");
        assert_eq!(q.current, None);
        assert_eq!(q.latest, None);
        assert_eq!(q.pending_key, None);
        assert_eq!(q.components[0].current.as_deref(), Some("1.0.0"));
        let changed = plugin_rows(
            r#"[{"name":"antigravity-oauth","update_available":true,"current_version":"1.2.0","latest_version":"1.4.0","needs_fixing":null}]"#,
        )
        .unwrap();
        assert_ne!(plugins_update(changed).pending_key, Some(key));
    }

    #[test]
    fn plugin_apply_result_is_structured_and_partial_when_any_plugin_failed() {
        let partial = PluginApplyResult {
            updated: vec!["a".into()],
            failed: vec!["b (exit 1)".into()],
        };
        assert!(!partial.complete());
        assert_eq!(partial.state(), "partial");
        assert!(partial.summary().contains("updated: a"));
        assert!(partial.summary().contains("failed: b (exit 1)"));
        assert_eq!(
            serde_json::to_value(&partial).unwrap(),
            serde_json::json!({"updated": ["a"], "failed": ["b (exit 1)"]})
        );
        let done = PluginApplyResult {
            updated: vec!["a".into()],
            failed: vec![],
        };
        assert_eq!(done.state(), "done");
        assert!(done.complete());
        let failed = PluginApplyResult {
            updated: vec![],
            failed: vec!["b".into()],
        };
        assert_eq!(failed.state(), "failed");
        assert!(!failed.complete());
    }

    #[test]
    fn a_partial_job_is_not_a_success_and_keeps_its_result() {
        let mut g = JobRegistry::default();
        g.start("j1", "hermes-plugins", "update.apply", 1).unwrap();
        let value = serde_json::json!({"updated": ["a"], "failed": ["b"]});
        let j = g
            .finish_state(
                "j1",
                2,
                "partial",
                false,
                "updated a; failed b",
                Some(value.clone()),
            )
            .unwrap();
        assert_eq!(j.state, "partial");
        assert_eq!(j.ok, Some(false));
        assert_eq!(j.result, Some(value));
        assert!(g.running_for("hermes-plugins").is_none());
    }

    #[test]
    fn a_plugin_skip_matches_the_pending_plugin_set() {
        let c = kv_memory();
        let rows = plugin_rows(
            r#"[{"name":"a","update_available":true,"current_version":"1.0.0","latest_version":"2.0.0","needs_fixing":null}]"#,
        )
        .unwrap();
        let mut p = plugins_update(rows);
        decorate(&c, &mut p);
        assert!(!p.skipped && p.alert);
        assert_eq!(notification_body(&p), "Hermes plugins: Updates for a");
        store::kv_set(
            &c,
            "update.skip.hermes-plugins",
            p.pending_key.as_deref().unwrap(),
        )
        .unwrap();
        decorate(&c, &mut p);
        assert!(p.skipped && !p.alert);
    }

    #[test]
    fn every_fleet_tool_has_a_first_class_update_row() {
        assert_eq!(
            PRODUCTS,
            [
                "hermes",
                "claude-code",
                "antigravity",
                "qoder",
                "hermes-plugins",
                "studio"
            ]
        );
        assert_eq!(label("antigravity"), "Antigravity CLI");
        assert_eq!(label("qoder"), "Qoder CLI");
        assert_eq!(label("hermes-plugins"), "Hermes plugins");
        for product in PRODUCTS {
            assert!(check_product(product).is_ok(), "{product}");
        }
        assert!(check_product("npm").is_err());
        assert!(ANTIGRAVITY_REPO.starts_with("google-antigravity/"));
    }

    #[test]
    fn compares_versions() {
        assert!(newer("2.1.319", "2.1.318"));
        assert!(newer("v0.23.1", "0.23.0"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.23.0", "v0.23.0"));
        assert!(!newer("0.23.0+canary.1", "0.23.0"));
        assert!(newer("1.0", "0.99.99"));
        assert!(!newer("garbage", "0.1.0"));
        assert_eq!(
            version_token("Hermes Agent v0.23.0 (2026.9.24) - stable"),
            Some("0.23.0".into())
        );
        assert_eq!(
            version_token("2.1.318 (Claude Code)"),
            Some("2.1.318".into())
        );
    }

    #[test]
    fn parses_hermes_check_output() {
        assert_eq!(
            parse_hermes_check("\u{2192} Update channel: stable\n\u{2713} Up to date with the latest release (stable v0.23.0 (2bd378ed1b8d))."),
            HermesVerdict::UpToDate
        );
        assert!(matches!(
            parse_hermes_check("Update available: 3 commits behind origin/main."),
            HermesVerdict::Available(d) if d.contains("3 commits")
        ));
        assert!(matches!(
            parse_hermes_check("\u{2717} Could not resolve channel stable: offline"),
            HermesVerdict::Failed(d) if d.starts_with("Could not resolve")
        ));
        assert_eq!(parse_hermes_check(""), HermesVerdict::Unknown);
        let selected = parse_hermes_check(
            "\u{2192} Update channel: stable\n\u{2192} Selected release available: stable v1.1.0 (abcdef123456)\n  Run `hermes update` to install it.",
        );
        assert_eq!(
            selected,
            HermesVerdict::Available(
                "Selected release available: stable v1.1.0 (abcdef123456)".into()
            )
        );
        assert_eq!(
            parse_hermes_check("\u{2713} No newer release: stable v1.0.8 (abcdef123456)."),
            HermesVerdict::UpToDate
        );
        assert_eq!(
            parse_hermes_check("\u{2192} This checkout is newer than the selected release: stable v1.0.8 (abcdef)."),
            HermesVerdict::UpToDate
        );
        assert_eq!(
            parse_hermes_check(
                "\u{2192} This build is newer than the stable release abcdef: local changes."
            ),
            HermesVerdict::UpToDate
        );
    }

    #[test]
    fn hermes_latest_names_a_real_version() {
        assert_eq!(
            hermes_latest(
                "Selected release available: stable v1.1.0 (abcdef123456)",
                None,
                "1.0.8"
            ),
            Some("1.1.0".into())
        );
        assert_eq!(
            hermes_latest(
                "Update available: 3 commits behind origin/main.",
                Some("1.0.8"),
                "1.0.8"
            ),
            None
        );
        assert_eq!(
            hermes_latest(
                "Update available: 3 commits behind origin/main.",
                Some("1.0.9"),
                "1.0.8"
            ),
            Some("1.0.9".into())
        );
        assert_eq!(
            hermes_latest("Update available (behind origin/main).", None, "1.0.8"),
            None
        );
    }

    #[test]
    fn auto_plan_follows_the_policy() {
        let mut r = UpdateReport::default();
        let mut hermes = base("hermes");
        hermes.state = "available".into();
        hermes.alert = true;
        hermes.can_update = true;
        let mut plugins = base("hermes-plugins");
        plugins.state = "available".into();
        plugins.alert = true;
        plugins.can_update = true;
        let mut studio = base("studio");
        studio.state = "available".into();
        studio.alert = true;
        studio.can_update = true;
        let mut skipped = base("claude-code");
        skipped.state = "available".into();
        skipped.alert = false;
        skipped.can_update = true;
        let mut locked = base("qoder");
        locked.state = "available".into();
        locked.alert = true;
        locked.can_update = false;
        r.products = vec![hermes, plugins, studio, skipped, locked];

        assert_eq!(auto_plan("off", &r), Vec::<String>::new());
        assert_eq!(
            auto_plan("cli", &r),
            vec!["hermes".to_string(), "hermes-plugins".to_string()]
        );
        assert_eq!(
            auto_plan("all", &r),
            vec![
                "hermes".to_string(),
                "hermes-plugins".to_string(),
                "studio".to_string()
            ]
        );
    }

    #[test]
    fn auto_records_land_in_kv_and_exchange_log() {
        let c = kv_memory();
        c.execute_batch(
            "CREATE TABLE agent_events (id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL,
             mission_id TEXT, kind TEXT NOT NULL, from_agent TEXT NOT NULL DEFAULT '',
             to_agent TEXT NOT NULL DEFAULT '', summary TEXT NOT NULL DEFAULT '',
             detail TEXT NOT NULL DEFAULT '', duration_ms INTEGER, cost_usd REAL)",
        )
        .unwrap();
        for product in ["hermes", "hermes-plugins"] {
            record_auto_in(
                &c,
                &AutoApplyRecord {
                    product: product.into(),
                    policy: "cli".into(),
                    action: "update.apply".into(),
                    state: "started".into(),
                    at: 1700000000,
                    job: Some(format!("job-{product}")),
                    detail: "Started automatically under the cli policy".into(),
                },
            )
            .unwrap();
        }
        let map: Value =
            serde_json::from_str(&store::kv_get(&c, AUTO_LAST).unwrap().unwrap()).unwrap();
        assert_eq!(map["hermes"]["state"], "started");
        assert_eq!(map["hermes"]["job"], "job-hermes");
        assert_eq!(map["hermes-plugins"]["policy"], "cli");
        assert_eq!(map.as_object().unwrap().len(), 2);
        let rows: Vec<(String, String, String)> = c
            .prepare("SELECT kind, from_agent, summary FROM agent_events ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, "note");
        assert_eq!(rows[0].1, "studio");
        assert!(rows[0].2.contains("hermes"));
        assert!(rows[1].2.contains("hermes-plugins"));
    }

    #[test]
    fn summarizes_release_notes() {
        let body = "# Hermes v1\n<!-- TABLE -->\n## \u{2728} Highlights\n- **Webapp** \u{2014} your [Desktop](https://x) in a tab\n- Faster `gateway`\n## Fixes\n- Fixed a crash\n- Fixed another\n";
        let (h, g) = summarize_markdown(body, 5, 5);
        assert_eq!(h, vec!["Webapp - your Desktop in a tab", "Faster gateway"]);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].title, "Fixes");
        assert_eq!(g[0].items.len(), 2);
        for s in h.iter().chain(g[0].items.iter()) {
            assert!(!s.contains('\u{2014}') && !s.contains('\u{2013}'));
        }
    }

    fn kv_memory() -> rusqlite::Connection {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .unwrap();
        c
    }

    #[test]
    fn a_saved_report_restores_products_and_time() {
        let c = kv_memory();
        let mut p = base("studio");
        p.state = "available".into();
        p.latest = Some("2.14.0".into());
        p.checked_at = 1700000100;
        let report = UpdateReport {
            products: vec![p],
            checked_at: 1700000100,
        };
        let saved = serde_json::to_string(&report).unwrap();
        store::kv_set(&c, "update.last_report", &saved).unwrap();
        let back = saved_report_in(&c).unwrap();
        assert_eq!(back.checked_at, 1700000100);
        assert_eq!(back.products[0].latest.as_deref(), Some("2.14.0"));
        assert_eq!(
            latest_in_report(&saved, "studio").as_deref(),
            Some("2.14.0")
        );

        let legacy = serde_json::to_string(&report.products).unwrap();
        store::kv_set(&c, "update.last_report", &legacy).unwrap();
        let back = saved_report_in(&c).unwrap();
        assert_eq!(back.checked_at, 1700000100);
        assert_eq!(back.products[0].product, "studio");
        assert_eq!(
            latest_in_report(&legacy, "studio").as_deref(),
            Some("2.14.0")
        );

        store::kv_set(&c, "update.last_report", "not json").unwrap();
        assert!(saved_report_in(&c).is_none());
    }

    #[test]
    fn a_product_that_cannot_update_itself_never_alerts() {
        let c = kv_memory();
        let mut source = base("studio");
        source.state = "available".into();
        source.latest = Some("2.14.0".into());
        source.can_update = false;
        decorate(&c, &mut source);
        assert!(!source.alert);

        let mut installed = base("studio");
        installed.state = "available".into();
        installed.latest = Some("2.14.0".into());
        installed.can_update = true;
        decorate(&c, &mut installed);
        assert!(installed.alert);
    }

    #[test]
    fn a_snooze_only_silences_the_version_it_was_set_on() {
        let c = kv_memory();
        let until = store::now() + 3600;
        store::kv_set(&c, "update.snooze.studio", &format!("{until}|2.13.0")).unwrap();

        let mut p = base("studio");
        p.state = "available".into();
        p.can_update = true;
        p.latest = Some("2.13.0".into());
        decorate(&c, &mut p);
        assert_eq!(p.snoozed_until, Some(until));
        assert!(!p.alert);

        p.latest = Some("2.14.0".into());
        decorate(&c, &mut p);
        assert_eq!(
            p.snoozed_until, None,
            "a newer release must not inherit an older snooze"
        );
        assert!(p.alert);
        assert!(store::kv_get(&c, "update.snooze.studio").unwrap().is_none());
    }

    #[test]
    fn an_expired_or_legacy_snooze_is_dropped() {
        let c = kv_memory();
        let mut p = base("studio");
        p.state = "available".into();
        p.can_update = true;
        p.latest = Some("2.13.0".into());

        let expired = store::now() - 60;
        store::kv_set(&c, "update.snooze.studio", &format!("{expired}|2.13.0")).unwrap();
        decorate(&c, &mut p);
        assert_eq!(p.snoozed_until, None);
        assert!(p.alert);
        assert!(store::kv_get(&c, "update.snooze.studio").unwrap().is_none());

        let future = store::now() + 3600;
        store::kv_set(&c, "update.snooze.studio", &future.to_string()).unwrap();
        decorate(&c, &mut p);
        assert_eq!(
            p.snoozed_until, None,
            "a bare timestamp carries no version, so it cannot silence anything"
        );
        assert!(p.alert);
        assert!(store::kv_get(&c, "update.snooze.studio").unwrap().is_none());
    }

    #[test]
    fn a_snooze_survives_checks_that_could_not_read_the_latest_version() {
        let c = kv_memory();
        let until = store::now() + 3600;
        store::kv_set(&c, "update.snooze.studio", &format!("{until}|2.13.0")).unwrap();
        let mut p = base("studio");
        p.state = "unknown".into();
        decorate(&c, &mut p);
        assert_eq!(p.snoozed_until, Some(until));
        assert!(store::kv_get(&c, "update.snooze.studio").unwrap().is_some());
    }

    #[test]
    fn the_snooze_write_path_reads_the_checked_version_from_the_report() {
        let report = r#"[{"product":"studio","latest":"2.13.0"},{"product":"hub","latest":null}]"#;
        assert_eq!(
            latest_in_report(report, "studio").as_deref(),
            Some("2.13.0")
        );
        assert_eq!(latest_in_report(report, "hub"), None);
        assert_eq!(latest_in_report(report, "missing"), None);
        assert_eq!(latest_in_report("not json", "studio"), None);
        let saved = r#"{"products":[{"product":"hermes-plugins","pending_key":"a@1>2"}],"checked_at":1700000000}"#;
        assert_eq!(
            latest_in_report(saved, "hermes-plugins").as_deref(),
            Some("a@1>2")
        );
    }

    #[test]
    fn extracts_claude_changelog_window() {
        let md = "# Changelog\n\n## 2.1.320\n- Added X\n## 2.1.319\n- Fixed Y\n- Changed Z\n- Added W\n## 2.1.318\n- Added old\n";
        let c = claude_changelog(md, "2.1.318", "2.1.319");
        assert_eq!(c.versions, vec!["2.1.319"]);
        assert_eq!(
            c.groups
                .iter()
                .map(|g| g.title.as_str())
                .collect::<Vec<_>>(),
            vec!["New", "Fixed", "Changed"]
        );
        assert!(c.highlights[0].starts_with("1 new, 1 fixed, 1 changed across 1 release"));
        assert!(!c
            .groups
            .iter()
            .flat_map(|g| &g.items)
            .any(|i| i.contains("old") || i.contains("X")));
    }

    #[test]
    fn detects_source_builds_and_snapshot_ids() {
        assert!(is_source_build(Path::new(
            r"C:\Users\me\agentos-studio\src-tauri\target\release\agentos-studio.exe"
        )));
        assert!(!is_source_build(Path::new(
            r"C:\Program Files\AgentOS Studio\agentos-studio.exe"
        )));
        assert_eq!(
            parse_snapshot_id(
                "State snapshot created: 20261106-194314-studio\n  1 snapshot(s) stored"
            ),
            Some("20261106-194314-studio".into())
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn reads_the_updater_feed_and_release_checksums() {
        let feed = r#"{"version":"2.10.0","platforms":{"windows-x86_64-nsis":{"url":"https://api.github.com/repos/x/releases/assets/1"}}}"#;
        assert_eq!(feed_version(feed).as_deref(), Some("2.10.0"));
        assert_eq!(
            feed_version(r#"{"version":"v2.9.1"}"#).as_deref(),
            Some("2.9.1")
        );
        assert!(feed_version("not json").is_none());
        assert!(feed_version(r#"{"version":"not-a-version"}"#).is_none());
        let sums = "# generated by CI\n\
b49b8f4d1316fc78ab347253eee08dc392a808acc39a2c079af381125a232ace  AgentOS.Studio_2.10.0_x64_en-US.msi\n\
70a20a215739d87f21f1cc838271a96cf1d9637bfb443e68dcc534f27f4dda99 *AgentOS.Studio_2.10.0_x64-setup.exe\n";
        let (name, hash) = sums_find(sums, "-setup.exe").unwrap();
        assert_eq!(name, "AgentOS.Studio_2.10.0_x64-setup.exe");
        assert_eq!(
            hash,
            "70a20a215739d87f21f1cc838271a96cf1d9637bfb443e68dcc534f27f4dda99"
        );
        assert!(sums_find(sums, "-setup.exe.sig").is_none());
        assert!(sums_find("\n\n", ".AppImage").is_none());
    }

    #[test]
    fn windows_setup_installs_without_a_wizard_and_relaunches() {
        let args = installer_args();
        if cfg!(windows) {
            assert!(
                args.contains(&"/S"),
                "silent flag missing, the wizard would appear: {args:?}"
            );
            assert!(
                args.contains(&"/R"),
                "relaunch flag missing, Studio would stay closed: {args:?}"
            );
        } else {
            assert!(
                args.is_empty(),
                "other platforms run the installer as shipped: {args:?}"
            );
        }
    }

    #[test]
    fn embedded_signing_key_matches_the_updater_config() {
        let conf: Value = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("tauri.conf.json is not valid JSON");
        let key = conf["plugins"]["updater"]["pubkey"]
            .as_str()
            .expect("no updater pubkey in tauri.conf.json");
        assert_eq!(
            key, STUDIO_SIGNING_KEY_B64,
            "the manual install path must trust the same key the updater plugin does"
        );
    }

    #[test]
    fn installer_signature_check_accepts_the_minisign_vector_and_refuses_tampering() {
        // The public minisign test vector from minisign-verify, also used by tauri-plugin-updater.
        const KEY_TEXT: &str = "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
        const SIG_TEXT: &str = "untrusted comment: signature from minisign secret key\nRUQf6LRCGA9i559r3g7V1qNyJDApGip8MfqcadIgT9CuhV3EMhHoN1mGTkUidF/z7SrlQgXdy8ofjb7bNJJylDOocrCo8KLzZwo=\ntrusted comment: timestamp:1633700835\tfile:test\tprehashed\nwLMDjy9FLAuxZ3q4NlEvkgtyhrr0gtTu6KC4KBJdITbbOeAi1zBIYo0v4iTgt8jJpIidRJnp94ABQkJAgAooBQ==";
        let key = BASE64.encode(KEY_TEXT);
        let sig = BASE64.encode(SIG_TEXT);

        check_installer_signature_with_key(&key, "test", "2.10.1", b"test", &sig)
            .expect("a valid signature must verify");

        let err = check_installer_signature_with_key(&key, "test", "2.10.1", b"tampered", &sig)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Signature check failed"), "{err}");
        assert!(err.contains("Nothing was installed"), "{err}");

        let err = check_installer_signature_with_key(&key, "test", "2.10.1", b"test", "%%%")
            .unwrap_err()
            .to_string();
        assert!(err.contains("decoding the signature for test"), "{err}");
    }

    #[test]
    fn installer_signature_check_binds_the_signed_version_when_present() {
        assert!(version_matches("2.10.1", "2.10.1"));
        assert!(version_matches("v2.10.1", "2.10.1"));
        assert!(version_matches(" 2.10.1 ", "v2.10.1"));
        assert!(!version_matches("2.10.0", "2.10.1"));
        assert!(!version_matches("", "2.10.1"));
    }

    #[test]
    fn unsafe_release_asset_names_are_refused() {
        for name in [
            "",
            " ",
            "../evil.exe",
            "..\\evil.exe",
            "sub/evil.exe",
            "C:evil.exe",
            "bad\nname.exe",
        ] {
            assert!(safe_asset_name(name).is_err(), "{name:?} was accepted");
        }
        for name in [
            "AgentOS.Studio_2.10.1_x64-setup.exe",
            "app.AppImage",
            "x.dmg",
        ] {
            assert!(safe_asset_name(name).is_ok(), "{name:?} was refused");
        }
    }

    #[test]
    fn job_registry_refuses_a_second_job_for_a_running_product() {
        let mut g = JobRegistry::default();
        g.start("j1", "hermes", "update.apply", 100).unwrap();
        assert!(g.start("j2", "hermes", "update.apply", 101).is_err());
        assert!(g.start("j3", "claude-code", "update.apply", 102).is_ok());
        g.line("j1", 103, "out", "one");
        let done = g.finish("j1", 104, true, "done").unwrap();
        assert_eq!(done.state, "done");
        assert_eq!(done.finished_at, Some(104));
        assert_eq!(done.ok, Some(true));
        assert_eq!(g.get("j1").unwrap().lines.last().unwrap().line, "done");
        assert!(g.running_for("hermes").is_none());
        assert!(g.start("j4", "hermes", "update.apply", 105).is_ok());
        let failed = g.finish("j3", 106, false, "boom").unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.ok, Some(false));
        let recent = g.recent();
        let ids: Vec<&str> = recent.iter().map(|j| j.id.as_str()).collect();
        assert_eq!(ids, ["j4", "j3", "j1"]);
        assert!(g.finish("missing", 107, true, "x").is_none());
    }

    #[test]
    fn job_registry_bounds_lines_and_keeps_newest_jobs() {
        let mut g = JobRegistry::default();
        g.start("j1", "hermes", "update.apply", 1).unwrap();
        for i in 0..(MAX_JOB_LINES + 25) {
            g.line("j1", i as i64, "out", &format!("line {i}"));
        }
        let j = g.get("j1").unwrap();
        assert_eq!(j.lines.len(), MAX_JOB_LINES);
        assert_eq!(j.lines[0].line, "line 25");
        assert_eq!(j.lines[0].at, 25);
        for i in 0..(MAX_KEPT_JOBS + 5) {
            let id = format!("k{i}");
            let product = format!("p{i}");
            g.start(&id, &product, "update.apply", 1000 + i as i64)
                .unwrap();
            g.finish(&id, 2000 + i as i64, false, "failed");
        }
        assert_eq!(g.recent().len(), MAX_KEPT_JOBS);
        assert_eq!(g.recent()[0].id, format!("k{}", MAX_KEPT_JOBS + 4));
        assert!(g.get("j1").is_none());
    }
}
