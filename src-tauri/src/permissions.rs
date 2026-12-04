//! Per-action permission policies and the audit log.
//!
//! Every sensitive command calls [`guard`] before doing anything. The policy decides:
//! `deny` refuses, `ask` requires the UI to re-invoke with `approved = true` after the
//! user confirmed in the approval modal, `allow` runs straight away. The check lives in
//! Rust so a UI bug cannot skip it. Every guarded action is written to the audit log.

use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::store;

/// Prefix of the error string the UI recognises as "show the approval modal".
pub const APPROVAL_PREFIX: &str = "APPROVAL_REQUIRED";

#[derive(Serialize, Clone, Debug)]
pub struct ActionDef {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub risk: &'static str,
    pub default_policy: &'static str,
    pub reversible: bool,
}

const fn def(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    risk: &'static str,
    default_policy: &'static str,
    reversible: bool,
) -> ActionDef {
    ActionDef {
        id,
        group,
        label,
        risk,
        default_policy,
        reversible,
    }
}

pub const ACTIONS: &[ActionDef] = &[
    def(
        "hermes.journey.delete",
        "Hermes",
        "Delete a Hermes memory or archive a learned skill (hermes journey delete)",
        "high",
        "ask",
        false,
    ),
    def(
        "hermes.computer_use.enable",
        "Hermes",
        "Let Hermes see the screen and control the mouse and keyboard",
        "high",
        "ask",
        false,
    ),
    def(
        "hermes.credential.remove",
        "Hermes",
        "Remove a pooled credential from Hermes (hermes auth remove)",
        "high",
        "ask",
        false,
    ),
    def(
        "hermes.fallback.change",
        "Hermes",
        "Change Hermes' fallback chain (fallback models may be metered)",
        "medium",
        "allow",
        true,
    ),
    def(
        "hermes.cron.change",
        "Hermes",
        "Create, pause, resume, run or remove a Hermes cron job",
        "medium",
        "ask",
        true,
    ),
    def(
        "github.pr.merge",
        "GitHub",
        "Merge a pull request",
        "high",
        "ask",
        false,
    ),
    def(
        "github.pr.review",
        "GitHub",
        "Submit a pull request review",
        "medium",
        "ask",
        false,
    ),
    def(
        "github.pr.create",
        "GitHub",
        "Open a pull request",
        "medium",
        "ask",
        true,
    ),
    def(
        "github.issue.create",
        "GitHub",
        "Open an issue",
        "low",
        "allow",
        true,
    ),
    def(
        "github.issue.comment",
        "GitHub",
        "Comment on an issue or pull request",
        "low",
        "allow",
        false,
    ),
    def(
        "github.issue.close",
        "GitHub",
        "Close an issue",
        "medium",
        "ask",
        true,
    ),
    def(
        "github.run.rerun",
        "GitHub",
        "Re-run a GitHub Actions workflow",
        "low",
        "allow",
        false,
    ),
    def(
        "update.apply",
        "Updates",
        "Install an update",
        "high",
        "ask",
        true,
    ),
    def(
        "update.rollback",
        "Updates",
        "Roll back to a backup",
        "high",
        "ask",
        true,
    ),
    def(
        "org.delete",
        "Workspace",
        "Delete a workspace or folder (chats are kept)",
        "medium",
        "ask",
        false,
    ),
    def(
        "org.link_project",
        "Workspace",
        "Create a Hermes project for a folder",
        "low",
        "allow",
        true,
    ),
    def(
        "session.delete",
        "Chats",
        "Delete a Hermes session permanently",
        "high",
        "ask",
        false,
    ),
    def(
        "hermes.skills.create",
        "Hermes",
        "Create a Hermes skill from a Studio proposal (one Hermes turn)",
        "high",
        "ask",
        false,
    ),
    def(
        "eval.run",
        "Missions",
        "Replay a finished mission on another agent or model (spends agent time)",
        "medium",
        "ask",
        true,
    ),
    def(
        "hermes.config.skills_external",
        "Hermes",
        "Add or remove Studio's skill bridge folder in Hermes' skills.external_dirs (config.yaml is backed up first)",
        "high",
        "ask",
        false,
    ),
    def(
        "capability.run",
        "Capabilities",
        "Run a hook, command or bundled MCP server from an installed capability pack, inside its granted capabilities",
        "high",
        "ask",
        true,
    ),
    def(
        "artifacts.publish",
        "Artifacts",
        "Commit and push an artifact to the public GitHub Pages site",
        "medium",
        "ask",
        true,
    ),
    def(
        "artifacts.domain",
        "Artifacts",
        "Point the artifact site at a custom domain through GitHub Pages",
        "high",
        "ask",
        true,
    ),
    def(
        "artifacts.delete",
        "Artifacts",
        "Delete an artifact and its local files. A published copy stays on the site until the next publish.",
        "medium",
        "ask",
        true,
    ),
];

pub fn action(id: &str) -> Option<&'static ActionDef> {
    ACTIONS.iter().find(|a| a.id == id)
}

fn valid_policy(p: &str) -> bool {
    matches!(p, "allow" | "ask" | "deny")
}

pub fn policy_in(c: &Connection, id: &str) -> Result<String> {
    let def = action(id).ok_or_else(|| anyhow!("Unknown action {id}"))?;
    let stored: Option<String> = c
        .query_row(
            "SELECT policy FROM permissions WHERE action = ?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(stored
        .filter(|p| valid_policy(p))
        .unwrap_or_else(|| def.default_policy.to_string()))
}

pub fn set_policy_in(c: &Connection, id: &str, policy: &str) -> Result<()> {
    if action(id).is_none() {
        bail!("Unknown action {id}");
    }
    if !valid_policy(policy) {
        bail!("Policy must be allow, ask or deny");
    }
    c.execute(
        "INSERT INTO permissions (action, policy) VALUES (?1, ?2) ON CONFLICT(action) DO UPDATE SET policy = excluded.policy",
        [id, policy],
    )?;
    audit_in(
        c,
        "permissions.set",
        id,
        &format!("policy = {policy}"),
        "ok",
    )?;
    Ok(())
}

#[derive(Serialize, Clone, Debug)]
pub struct PolicyView {
    #[serde(flatten)]
    pub def: ActionDef,
    pub policy: String,
}

pub fn list_policies_in(c: &Connection) -> Result<Vec<PolicyView>> {
    ACTIONS
        .iter()
        .map(|d| {
            Ok(PolicyView {
                def: d.clone(),
                policy: policy_in(c, d.id)?,
            })
        })
        .collect()
}

pub fn audit_in(
    c: &Connection,
    action: &str,
    target: &str,
    detail: &str,
    outcome: &str,
) -> Result<()> {
    // Audit rows are shown in Safety and exported in reports, so a credential that reached a
    // summary or an error message must not be copied into them. Redact before truncating, so a
    // secret near the cut cannot survive half-written.
    let target = crate::constitution_gate::redact(target);
    let detail: String = crate::constitution_gate::redact(detail)
        .chars()
        .take(4000)
        .collect();
    c.execute(
        "INSERT INTO audit (at, action, target, detail, outcome) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![store::now(), action, target, detail, outcome],
    )?;
    Ok(())
}

/// Best-effort audit write against the default store; audit failures never block work.
pub fn audit(action: &str, target: &str, detail: &str, outcome: &str) {
    if let Ok(c) = store::open() {
        if let Err(e) = audit_in(&c, action, target, detail, outcome) {
            eprintln!("audit write failed: {e:#}");
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct AuditEntry {
    pub id: i64,
    pub at: i64,
    pub action: String,
    pub target: String,
    pub detail: String,
    pub outcome: String,
}

pub fn list_audit_in(c: &Connection, limit: usize, query: Option<&str>) -> Result<Vec<AuditEntry>> {
    let like = format!("%{}%", query.unwrap_or("").trim());
    let mut stmt = c.prepare(
        "SELECT id, at, action, target, detail, outcome FROM audit \
         WHERE action LIKE ?1 OR target LIKE ?1 OR detail LIKE ?1 \
         ORDER BY id DESC LIMIT ?2",
    )?;
    let rows = stmt
        .query_map(rusqlite::params![like, limit as i64], |r| {
            Ok(AuditEntry {
                id: r.get(0)?,
                at: r.get(1)?,
                action: r.get(2)?,
                target: r.get(3)?,
                detail: r.get(4)?,
                outcome: r.get(5)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Decide whether `action` may run. `summary` is shown in the approval modal.
pub fn guard_in(
    c: &Connection,
    id: &str,
    target: &str,
    summary: &str,
    approved: bool,
) -> Result<()> {
    let policy = policy_in(c, id)?;
    match policy.as_str() {
        "deny" => {
            audit_in(c, id, target, summary, "denied")?;
            bail!(
                "Blocked by your permission policy for \"{}\". Change it in Safety.",
                action(id).map(|a| a.label).unwrap_or(id)
            )
        }
        "ask" if !approved => bail!("{APPROVAL_PREFIX}|{id}|{summary}"),
        _ => Ok(()),
    }
}

pub fn guard(id: &str, target: &str, summary: &str, approved: bool) -> Result<()> {
    let c = store::open()?;
    guard_in(&c, id, target, summary, approved)
}

/// The effective policy for one action: the stored override or the built-in default. Read only,
/// no prompt and no audit row. The G11 extension runtime reads this before an unattended
/// capability run so it can decide whether the run may proceed.
pub fn action_policy(id: &str) -> Result<String> {
    let c = store::open()?;
    policy_in(&c, id)
}

/// Run a guarded action and audit its outcome.
pub fn run_guarded<T>(
    id: &str,
    target: &str,
    summary: &str,
    approved: bool,
    f: impl FnOnce() -> Result<T>,
) -> Result<T> {
    guard(id, target, summary, approved)?;
    let out = f();
    match &out {
        Ok(_) => audit(id, target, summary, "ok"),
        Err(e) => audit(id, target, &format!("{summary}\n{e:#}"), "error"),
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Scoped tool permissions: the same allow, ask, deny idea as `hermes tools`, but for the
// agentos-hub MCP tools, and per agent and per project on top of the global policy.
//
// Precedence when an agent calls a tool through the hub: repo override, then agent override,
// then the global tool policy (the table Safety already edits), then allow. Overrides live in
// `studio.db` kv under the `perm.` prefix, so no schema change is needed.
// ---------------------------------------------------------------------------------------------

/// The scopes an override can be set on. A repo is the project slug a mission records.
pub const TOOL_SCOPES: [&str; 2] = ["agent", "repo"];

/// The variable a hub session uses to declare which project it works in. Studio sets it for
/// mission workers; an IDE session can add it to its agentos-hub entry to opt in.
pub const REPO_ENV: &str = "AGENTOS_REPO";

const SCOPED_INDEX: &str = "perm.tool.scopes";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ScopeRef {
    pub scope: String,
    pub key: String,
}

/// One stored override, flattened for the UI.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ScopedToolPolicy {
    pub scope: String,
    pub key: String,
    pub server: String,
    pub tool: String,
    pub policy: String,
}

/// Every override, plus the agents and tools the UI needs, in one read.
#[derive(Serialize, Clone, Debug)]
pub struct ToolPolicyModel {
    pub tools: Vec<String>,
    pub agents: Vec<String>,
    pub repos: Vec<String>,
    pub global: Vec<crate::policy::ToolPolicy>,
    pub scoped: Vec<ScopedToolPolicy>,
}

/// Which policy applies to a call, and where it came from.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ToolDecision {
    pub policy: String,
    pub source: String,
}

fn scoped_key(scope: &str, key: &str) -> String {
    format!("perm.tool.{scope}.{key}")
}

fn validate_scope(scope: &str, key: &str) -> Result<()> {
    if !TOOL_SCOPES.contains(&scope) {
        bail!("Scope must be agent or repo");
    }
    if key.trim().is_empty() {
        bail!("A {scope} override needs a name");
    }
    if scope == "agent" && !crate::hub_identity::AGENTS.contains(&key) {
        bail!("Unknown agent '{key}'");
    }
    Ok(())
}

fn read_scopes(c: &Connection) -> Vec<ScopeRef> {
    store::kv_get(c, SCOPED_INDEX)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<Vec<ScopeRef>>(&s).ok())
        .unwrap_or_default()
}

fn write_scopes(c: &Connection, refs: &[ScopeRef]) -> Result<()> {
    if refs.is_empty() {
        store::kv_delete(c, SCOPED_INDEX)?;
    } else {
        store::kv_set(c, SCOPED_INDEX, &serde_json::to_string(refs)?)?;
    }
    Ok(())
}

type PolicyMap = BTreeMap<String, BTreeMap<String, String>>;

fn read_map(c: &Connection, scope: &str, key: &str) -> PolicyMap {
    store::kv_get(c, &scoped_key(scope, key))
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<PolicyMap>(&s).ok())
        .unwrap_or_default()
}

struct UniquePolicyMap<T>(BTreeMap<String, T>);

impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for UniquePolicyMap<T> {
    type Value = Self;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a policy map without duplicate keys")
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        mut self,
        mut access: A,
    ) -> std::result::Result<Self, A::Error> {
        while let Some((key, value)) = access.next_entry::<String, T>()? {
            if self.0.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("duplicate scoped policy key"));
            }
        }
        Ok(self)
    }
}

impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for UniquePolicyMap<T> {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(Self(BTreeMap::new()))
    }
}

fn read_map_checked(c: &Connection, scope: &str, key: &str) -> Result<PolicyMap> {
    let Some(json) = store::kv_get(c, &scoped_key(scope, key))? else {
        return Ok(PolicyMap::new());
    };
    let unique: UniquePolicyMap<UniquePolicyMap<String>> =
        serde_json::from_str(&json).context("invalid scoped tool policy map")?;
    let map: PolicyMap = unique
        .0
        .into_iter()
        .map(|(server, tools)| (server, tools.0))
        .collect();
    for (server, tools) in &map {
        if server.trim().is_empty() {
            bail!("invalid server in scoped tool policy map");
        }
        for (tool, policy) in tools {
            if tool.trim().is_empty() || !valid_policy(policy) {
                bail!("invalid tool or policy in scoped tool policy map");
            }
        }
    }
    Ok(map)
}

fn policy_of(map: &PolicyMap, server: &str, tool: &str) -> Option<String> {
    map.get(server)
        .and_then(|tools| tools.get(tool))
        .filter(|p| valid_policy(p))
        .cloned()
}

pub fn scoped_policy_in(
    c: &Connection,
    scope: &str,
    key: &str,
    server: &str,
    tool: &str,
) -> Option<String> {
    policy_of(&read_map(c, scope, key), server, tool)
}

/// Set one override, or clear it when `policy` is None. Clearing the last override for a scope
/// removes the scope from the index, so the UI never lists an empty tab.
pub fn set_scoped_in(
    c: &Connection,
    scope: &str,
    key: &str,
    server: &str,
    tool: &str,
    policy: Option<&str>,
) -> Result<()> {
    validate_scope(scope, key)?;
    if server.trim().is_empty() || tool.trim().is_empty() {
        bail!("A tool override needs a server and a tool");
    }
    if let Some(p) = policy {
        if !valid_policy(p) {
            bail!("Policy must be allow, ask or deny");
        }
    }
    let key = key.trim();
    let mut map = read_map(c, scope, key);
    match policy {
        Some(p) => {
            map.entry(server.to_string())
                .or_default()
                .insert(tool.to_string(), p.to_string());
        }
        None => {
            if let Some(tools) = map.get_mut(server) {
                tools.remove(tool);
                if tools.is_empty() {
                    map.remove(server);
                }
            }
        }
    }
    if map.is_empty() {
        store::kv_delete(c, &scoped_key(scope, key))?;
    } else {
        store::kv_set(c, &scoped_key(scope, key), &serde_json::to_string(&map)?)?;
    }
    let mut refs = read_scopes(c);
    let present = refs
        .iter()
        .any(|r| r.scope == scope && r.key.eq_ignore_ascii_case(key));
    if map.is_empty() && present {
        refs.retain(|r| !(r.scope == scope && r.key.eq_ignore_ascii_case(key)));
    } else if !map.is_empty() && !present {
        refs.push(ScopeRef {
            scope: scope.to_string(),
            key: key.to_string(),
        });
    }
    write_scopes(c, &refs)?;
    audit_in(
        c,
        "tool_policy.set",
        &format!("{scope}:{key}:{server}/{tool}"),
        &format!("policy = {}", policy.unwrap_or("inherit")),
        "ok",
    )?;
    Ok(())
}

pub fn set_scoped(
    scope: &str,
    key: &str,
    server: &str,
    tool: &str,
    policy: Option<&str>,
) -> Result<()> {
    let c = store::open()?;
    set_scoped_in(&c, scope, key, server, tool, policy)
}

/// Every stored override, in a stable order: repos first (the narrower scope), then agents.
pub fn scoped_list_in(c: &Connection) -> Vec<ScopedToolPolicy> {
    let mut out = Vec::new();
    let mut sorted = read_scopes(c);
    sorted.sort_by(|a, b| {
        (a.scope != "repo")
            .cmp(&(b.scope != "repo"))
            .then_with(|| a.key.cmp(&b.key))
    });
    for r in sorted {
        for (server, tools) in read_map(c, &r.scope, &r.key) {
            for (tool, policy) in tools {
                if valid_policy(&policy) {
                    out.push(ScopedToolPolicy {
                        scope: r.scope.clone(),
                        key: r.key.clone(),
                        server: server.clone(),
                        tool,
                        policy,
                    });
                }
            }
        }
    }
    out
}

pub fn scoped_list() -> Vec<ScopedToolPolicy> {
    match store::open() {
        Ok(c) => scoped_list_in(&c),
        Err(_) => Vec::new(),
    }
}

fn decide_in(
    c: &Connection,
    agent: Option<&str>,
    repo: Option<&str>,
    server: &str,
    tool: &str,
    global: impl FnOnce() -> String,
) -> ToolDecision {
    if let Some(r) = repo.map(str::trim).filter(|r| !r.is_empty()) {
        if let Some(p) = scoped_policy_in(c, "repo", r, server, tool) {
            return ToolDecision {
                policy: p,
                source: format!("repo:{r}"),
            };
        }
    }
    if let Some(a) = agent.map(str::trim).filter(|a| !a.is_empty()) {
        if let Some(p) = scoped_policy_in(c, "agent", a, server, tool) {
            return ToolDecision {
                policy: p,
                source: format!("agent:{a}"),
            };
        }
    }
    ToolDecision {
        policy: global(),
        source: "global".into(),
    }
}

/// The policy that applies to a hub call from `agent` (None for an unknown caller) in `repo`.
pub fn decide_scoped(
    agent: Option<&str>,
    repo: Option<&str>,
    server: &str,
    tool: &str,
) -> ToolDecision {
    match store::open() {
        Ok(c) => decide_in(&c, agent, repo, server, tool, || {
            crate::policy::decide(server, tool)
        }),
        Err(_) => ToolDecision {
            policy: crate::policy::decide(server, tool),
            source: "global".into(),
        },
    }
}

/// Read repo, agent and global policies from one connection without hiding invalid data.
pub fn decide_scoped_checked_in(
    c: &Connection,
    server: &str,
    tool: &str,
    agent: Option<&str>,
    repo: Option<&str>,
) -> Result<String> {
    for (scope, key) in [("repo", repo), ("agent", agent)] {
        if let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) {
            if let Some(policy) = policy_of(&read_map_checked(c, scope, key)?, server, tool) {
                return Ok(policy);
            }
        }
    }
    crate::policy::decide_checked_in(c, server, tool)
}

fn rule_text(decision: &ToolDecision, server: &str, tool: &str) -> String {
    match decision.source.split_once(':') {
        Some(("repo", r)) => format!("repo {r}, server {server}, tool {tool}"),
        Some(("agent", a)) => format!("agent {a}, server {server}, tool {tool}"),
        _ => format!("agent default, server {server}, tool {tool}"),
    }
}

/// The policy that applies to a hub call, with a readable name for the rule that decided it.
/// Pure over the stored policy: it reads the store and never writes or prompts. The hub enforces
/// calls through `check_scoped`, and both resolve through `decide_scoped`, so the accessor and
/// the gate cannot disagree. Used by callers that must intersect a requested capability with the
/// policy before they act, such as the capability trust pipeline and agent packs.
pub fn effective_tool_policy(
    agent: &str,
    repo: Option<&str>,
    server: &str,
    tool: &str,
) -> (String, String) {
    let decision = decide_scoped(
        Some(agent).filter(|a| !a.trim().is_empty()),
        repo,
        server,
        tool,
    );
    let source = rule_text(&decision, server, tool);
    (decision.policy, source)
}

/// `effective_tool_policy` over a connection the caller already holds, so a worker spawn reads
/// the whole pack ceiling through one connection instead of one per tool.
pub fn effective_tool_policy_in(
    c: &Connection,
    agent: &str,
    repo: Option<&str>,
    server: &str,
    tool: &str,
) -> (String, String) {
    let decision = decide_in(
        c,
        Some(agent).filter(|a| !a.trim().is_empty()),
        repo,
        server,
        tool,
        || crate::policy::decide_in(c, server, tool),
    );
    let source = rule_text(&decision, server, tool);
    (decision.policy, source)
}

fn source_text(decision: &ToolDecision) -> String {
    match decision.source.split_once(':') {
        Some(("repo", r)) => format!("the policy for {r}"),
        Some(("agent", a)) => format!("the policy for {a}"),
        _ => "the global tool policy".to_string(),
    }
}

/// The gate the hub calls for a verified caller. Same outcomes as the global policy, with the
/// deciding scope in the message so an owner knows where to change it.
pub fn check_scoped(
    agent: Option<&str>,
    repo: Option<&str>,
    server: &str,
    tool: &str,
) -> Result<(), String> {
    let d = decide_scoped(agent, repo, server, tool);
    match d.policy.as_str() {
        "deny" => Err(format!(
            "Tool '{tool}' is blocked by {}. Change it in Safety > Tool permissions if this is intended.",
            source_text(&d)
        )),
        "ask" => Err(format!(
            "Tool '{tool}' requires approval under {}, and this is a headless MCP session with nobody to ask. Set it to allow in Safety > Tool permissions, or run it from a Studio chat.",
            source_text(&d)
        )),
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------------------------
// The unattended profile: what a mission worker gets when nobody is watching.
//
// The environment rule is the part Studio owns and can prove here. The worker calls
// `unattended_env` when it starts, so tokens, API keys and anything else the app inherited are not
// handed to an agent that runs in the dark. The remaining guarantees are listed with the side that
// owns them, so Safety states what is live and what still waits on the Hermes worker.
// ---------------------------------------------------------------------------------------------

/// Set on a worker Studio starts without a person watching.
pub const UNATTENDED: &str = "AGENTOS_UNATTENDED";

/// The environment a headless worker keeps. Everything else, API keys and tokens included, is
/// dropped: an agent authenticates through its own config or the OS keychain, never through a
/// variable inherited from the desktop app.
pub const UNATTENDED_ENV_ALLOW: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "WINDIR",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "PROGRAMDATA",
    "COMMONPROGRAMFILES",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "HOME",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    "LANG",
    "LC_ALL",
];

fn env_allowed(key: &str) -> bool {
    UNATTENDED_ENV_ALLOW
        .iter()
        .any(|a| a.eq_ignore_ascii_case(key))
}

/// The environment one unattended worker is started with. `repo` is the mission's project slug,
/// which is also what the hub reads for repo-scoped tool policy. Pure, so the worker can use it
/// without opening the store.
pub fn unattended_env<I>(
    base: I,
    repo: Option<&str>,
    vault: Option<&std::path::Path>,
) -> Vec<(std::ffi::OsString, std::ffi::OsString)>
where
    I: IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
{
    let mut out: Vec<_> = base
        .into_iter()
        .filter(|(k, _)| k.to_str().is_some_and(env_allowed))
        .collect();
    if let Some(r) = repo.map(str::trim).filter(|r| !r.is_empty()) {
        out.push((REPO_ENV.into(), r.into()));
    }
    out.push((UNATTENDED.into(), "1".into()));
    if let Some(v) = vault {
        out.push(("AGENTOS_VAULT".into(), v.as_os_str().to_owned()));
    }
    out
}

/// One guarantee of the unattended profile, and the side that has to hold it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct UnattendedGuarantee {
    pub id: String,
    pub title: String,
    pub detail: String,
    /// `enforced` is live now, `ready` ships here and takes effect when the worker calls
    /// `unattended_env`, `hermes` depends on the Hermes runtime or its egress support.
    pub status: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct UnattendedProfile {
    pub env_allowlist: Vec<String>,
    pub guarantees: Vec<UnattendedGuarantee>,
}

pub fn unattended_profile() -> UnattendedProfile {
    let g = |id: &str, title: &str, detail: &str, status: &str| UnattendedGuarantee {
        id: id.into(),
        title: title.into(),
        detail: detail.into(),
        status: status.into(),
    };
    UnattendedProfile {
        env_allowlist: UNATTENDED_ENV_ALLOW.iter().map(|s| s.to_string()).collect(),
        guarantees: vec![
            g(
                "worktree",
                "One worktree per mission",
                "An unattended mission starts only when its Worktree exists: bus::unattended_refusal refuses the start and bus::worktree_from_body reads the task's Worktree line.",
                "enforced",
            ),
            g(
                "environ",
                "No inherited secrets",
                "bus::worker_env calls permissions::unattended_env, so the worker environment is rebuilt from an allowlist: PATH, temp and profile folders, the repo slug and the vault path. API keys and tokens the desktop app holds are not passed on.",
                "enforced",
            ),
            g(
                "inside",
                "Stays inside the worktree",
                "bus::worker_env starts the worker in its own worktree with AGENTOS_UNATTENDED=1. The agent's tool allowlist and the hub tool policy are the fences. This is a rule enforced by the tools, not yet an OS sandbox.",
                "enforced",
            ),
            g(
                "egress",
                "Egress firewall where supported",
                "Applied when the installed Hermes offers egress rules. Studio runs the worker behind them rather than inventing a network fence of its own.",
                "hermes",
            ),
            g(
                "secrets",
                "Keys are never echoed or stored here",
                "Studio never prints a key and never writes one to studio.db. Provider keys today live in the Hermes env file; moving them to the OS keychain through hermes secrets is requested from Hermes.",
                "hermes",
            ),
            g(
                "ask",
                "No approval prompts in the dark",
                "An ask policy refuses in a headless session instead of waiting for a person. Every hub call is attributed to the agent's own token.",
                "enforced",
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_requires_approval_and_deny_blocks() {
        let c = store::test_conn();
        let e = guard_in(&c, "github.pr.merge", "o/r#1", "merge", false).unwrap_err();
        assert!(e
            .to_string()
            .starts_with("APPROVAL_REQUIRED|github.pr.merge|"));
        guard_in(&c, "github.pr.merge", "o/r#1", "merge", true).unwrap();
        set_policy_in(&c, "github.pr.merge", "deny").unwrap();
        assert!(guard_in(&c, "github.pr.merge", "o/r#1", "merge", true).is_err());
        set_policy_in(&c, "github.pr.merge", "allow").unwrap();
        guard_in(&c, "github.pr.merge", "o/r#1", "merge", false).unwrap();
        let log = list_audit_in(&c, 10, None).unwrap();
        assert!(log.iter().any(|a| a.outcome == "denied"));
        assert!(log.iter().any(|a| a.action == "permissions.set"));
    }

    #[test]
    fn audit_rows_redact_credentials_before_truncation() {
        let c = store::test_conn();
        // Built at runtime so secret scanners do not read this fixture as a real credential.
        let token = ["ghp", "notareal", "token0123456789"].join("_");
        audit_in(
            &c,
            "update.apply",
            "AgentOS.Studio_2.10.1_x64-setup.exe",
            &format!("downloaded with Authorization: Bearer {token}"),
            "ok",
        )
        .unwrap();
        let log = list_audit_in(&c, 1, None).unwrap();
        assert!(!log[0].detail.contains(&token));
        assert!(log[0].detail.contains("[redacted:"), "{}", log[0].detail);
        assert_eq!(log[0].target, "AgentOS.Studio_2.10.1_x64-setup.exe");

        audit_in(&c, "update.apply", "", "plain progress line", "ok").unwrap();
        let log = list_audit_in(&c, 1, None).unwrap();
        assert_eq!(log[0].detail, "plain progress line");

        let long = "x".repeat(5000);
        audit_in(&c, "update.apply", "", &long, "ok").unwrap();
        let log = list_audit_in(&c, 1, None).unwrap();
        assert_eq!(log[0].detail.chars().count(), 4000);
    }

    #[test]
    fn rejects_unknown_actions_and_policies() {
        let c = store::test_conn();
        assert!(set_policy_in(&c, "nope", "allow").is_err());
        assert!(set_policy_in(&c, "update.apply", "sometimes").is_err());
        assert!(guard_in(&c, "nope", "", "", true).is_err());
    }

    #[test]
    fn every_action_has_a_valid_default() {
        for a in ACTIONS {
            assert!(valid_policy(a.default_policy), "{}", a.id);
        }
    }

    #[test]
    fn phase_g_actions_are_guarded_with_high_risk_ask() {
        for id in ["hermes.config.skills_external", "capability.run"] {
            let a = action(id).unwrap_or_else(|| panic!("{id} is missing"));
            assert_eq!(a.risk, "high", "{id}");
            assert_eq!(a.default_policy, "ask", "{id}");
        }
        let bridge = action("hermes.config.skills_external").unwrap();
        assert_eq!(bridge.group, "Hermes");
        assert!(
            bridge.label.contains("skills.external_dirs"),
            "the label names the config key: {}",
            bridge.label
        );
        assert!(!bridge.reversible, "the config write is not reversible");
        let run = action("capability.run").unwrap();
        assert_eq!(run.group, "Capabilities");
        assert!(
            run.label.contains("capability pack"),
            "the label names the pack: {}",
            run.label
        );
        assert!(run.reversible, "a capability run does not destroy state");
    }

    #[test]
    fn action_policy_reads_the_effective_policy_without_a_connection() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));

        assert_eq!(action_policy("capability.run").unwrap(), "ask");
        {
            let c = crate::store::open().unwrap();
            set_policy_in(&c, "capability.run", "deny").unwrap();
        }
        assert_eq!(action_policy("capability.run").unwrap(), "deny");
        assert!(action_policy("no.such.action").is_err());

        crate::store::set_test_db(None);
    }

    #[test]
    fn checked_scoped_policy_preserves_precedence_and_key_normalization() {
        let c = store::test_conn();
        let decide =
            |agent, repo| decide_scoped_checked_in(&c, "hub", "read", agent, repo).unwrap();
        assert_eq!(decide(Some("qoder"), Some("MyRepo")), "allow");
        crate::policy::set_in(&c, "hub", "*", "deny").unwrap();
        assert_eq!(decide(Some("qoder"), Some("MyRepo")), "deny");
        crate::policy::set_in(&c, "hub", "read", "ask").unwrap();
        assert_eq!(decide(Some("qoder"), Some("MyRepo")), "ask");
        set_scoped_in(&c, "agent", "qoder", "hub", "read", Some("deny")).unwrap();
        assert_eq!(decide(Some("qoder"), Some("MyRepo")), "deny");
        set_scoped_in(&c, "repo", " MyRepo ", "hub", "read", Some("allow")).unwrap();
        assert_eq!(decide(Some(" qoder "), Some(" MyRepo ")), "allow");
        assert_eq!(decide(Some(" qoder "), Some("myrepo")), "deny");
        assert_eq!(decide(Some("Qoder"), Some("myrepo")), "ask");
        assert_eq!(decide(Some("qoder"), None), "deny");
        assert_eq!(decide(None, Some("MyRepo")), "allow");
        assert_eq!(decide(None, None), "ask");
        assert_eq!(decide(Some(" \t"), Some(" \n")), "ask");
    }

    #[test]
    fn checked_scoped_policy_keeps_wildcards_global_only() {
        let c = store::test_conn();
        set_scoped_in(&c, "repo", "repo", "hub", "*", Some("deny")).unwrap();
        set_scoped_in(&c, "agent", "qoder", "hub", "*", Some("ask")).unwrap();
        assert_eq!(
            decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), Some("repo")).unwrap(),
            "allow"
        );
        assert_eq!(
            decide_scoped_checked_in(&c, "hub", "*", Some("qoder"), Some("repo")).unwrap(),
            "deny"
        );
    }

    #[test]
    fn checked_scoped_policy_rejects_bad_json_schema_and_policies() {
        let c = store::test_conn();
        for key in ["perm.tool.repo.repo", "perm.tool.agent.qoder"] {
            for invalid in [
                "not JSON",
                "null",
                "[]",
                r#"{"hub":[]}"#,
                r#"{"hub":{"read":null}}"#,
                r#"{"hub":{"read":true}}"#,
                r#"{"hub":{"read":"ALLOW"}}"#,
                r#"{"hub":{"read":"sometimes"}}"#,
                r#"{"hub":{"read":"allow","other":"invalid"}}"#,
                r#"{"other":{"read":"invalid"}}"#,
                r#"{" ":{"read":"allow"}}"#,
                r#"{"hub":{"":"allow"}}"#,
            ] {
                store::kv_set(&c, key, invalid).unwrap();
                assert!(
                    decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), Some("repo"))
                        .is_err(),
                    "{key}: {invalid}"
                );
            }
            store::kv_set(&c, key, "{}").unwrap();
            assert_eq!(
                decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), Some("repo")).unwrap(),
                "allow"
            );
            store::kv_delete(&c, key).unwrap();
        }
    }

    #[test]
    fn checked_scoped_policy_rejects_duplicate_decoded_keys() {
        let c = store::test_conn();
        for invalid in [
            r#"{"hub":{"read":"deny","read":"allow"}}"#,
            r#"{"hub":{"read":"invalid","read":"allow"}}"#,
            r#"{"hub":{"read":"deny"},"hub":{}}"#,
            r#"{"hub":{"read":"deny","\u0072ead":"allow"}}"#,
            r#"{"hub":{"read":"deny"},"\u0068ub":{}}"#,
        ] {
            store::kv_set(&c, "perm.tool.repo.repo", invalid).unwrap();
            assert!(
                decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), Some("repo")).is_err(),
                "ambiguous policy accepted: {invalid}"
            );
        }
    }

    #[test]
    fn checked_scoped_policy_propagates_sql_and_value_type_errors() {
        let c = store::test_conn();
        c.execute(
            "INSERT INTO kv (key, value) VALUES ('perm.tool.repo.repo', X'00')",
            [],
        )
        .unwrap();
        assert!(decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), Some("repo")).is_err());
        c.execute_batch("DROP TABLE kv").unwrap();
        assert!(decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), None).is_err());
        assert!(decide_scoped_checked_in(&c, "hub", "read", None, Some("repo")).is_err());
        c.execute_batch("DROP TABLE tool_policy").unwrap();
        assert!(decide_scoped_checked_in(&c, "hub", "read", None, None).is_err());
    }

    #[test]
    fn checked_scoped_policy_rejects_invalid_global_fallback() {
        let c = store::test_conn();
        c.execute(
            "INSERT INTO tool_policy (server, tool, policy) VALUES ('hub', '*', 'invalid')",
            [],
        )
        .unwrap();
        assert!(decide_scoped_checked_in(&c, "hub", "read", Some("qoder"), Some("repo")).is_err());
    }

    #[test]
    fn scoped_overrides_win_in_repo_then_agent_then_global_order() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));

        let base = decide_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "recall",
        );
        assert_eq!(
            (base.policy.as_str(), base.source.as_str()),
            ("allow", "global")
        );

        set_scoped("agent", "qoder", "agentos-hub", "recall", Some("deny")).unwrap();
        let agent = decide_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "recall",
        );
        assert_eq!(
            (agent.policy.as_str(), agent.source.as_str()),
            ("deny", "agent:qoder")
        );
        let other = decide_scoped(
            Some("hermes"),
            Some("agentos-studio"),
            "agentos-hub",
            "recall",
        );
        assert_eq!(other.policy, "allow", "another agent is unaffected");

        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "recall",
            Some("ask"),
        )
        .unwrap();
        let repo = decide_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "recall",
        );
        assert_eq!(
            (repo.policy.as_str(), repo.source.as_str()),
            ("ask", "repo:agentos-studio")
        );
        let no_repo = decide_scoped(Some("qoder"), None, "agentos-hub", "recall");
        assert_eq!(
            no_repo.policy, "deny",
            "without a repo the agent override applies"
        );

        set_scoped("repo", "agentos-studio", "agentos-hub", "recall", None).unwrap();
        set_scoped("agent", "qoder", "agentos-hub", "recall", None).unwrap();
        crate::policy::set("agentos-hub", "recall", "ask").unwrap();
        let global = decide_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "recall",
        );
        assert_eq!(
            (global.policy.as_str(), global.source.as_str()),
            ("ask", "global")
        );

        crate::store::set_test_db(None);
    }

    #[test]
    fn scoped_entries_validate_and_list_without_empty_scopes() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));

        assert!(set_scoped("team", "x", "agentos-hub", "recall", Some("deny")).is_err());
        assert!(set_scoped("agent", "nobody", "agentos-hub", "recall", Some("deny")).is_err());
        assert!(set_scoped("agent", "qoder", "agentos-hub", "recall", Some("sometimes")).is_err());
        assert!(set_scoped("repo", "  ", "agentos-hub", "recall", Some("deny")).is_err());

        set_scoped("agent", "qoder", "agentos-hub", "recall", Some("deny")).unwrap();
        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "delegate_task",
            Some("ask"),
        )
        .unwrap();
        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "complete_task",
            Some("allow"),
        )
        .unwrap();
        let listed = scoped_list();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].scope, "repo", "the narrower scope lists first");
        assert_eq!(listed[2].scope, "agent");

        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "delegate_task",
            None,
        )
        .unwrap();
        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "complete_task",
            None,
        )
        .unwrap();
        set_scoped("agent", "qoder", "agentos-hub", "recall", None).unwrap();
        assert!(scoped_list().is_empty(), "clearing removes the scopes");

        let c = store::open().unwrap();
        let log = list_audit_in(&c, 20, Some("tool_policy.set")).unwrap();
        assert!(log.iter().any(|a| a.detail == "policy = inherit"));
        crate::store::set_test_db(None);
    }

    #[test]
    fn the_gate_names_the_scope_that_decided() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));

        set_scoped("agent", "qoder", "agentos-hub", "recall", Some("deny")).unwrap();
        let e = check_scoped(Some("qoder"), None, "agentos-hub", "recall").unwrap_err();
        assert!(e.contains("blocked by the policy for qoder"), "{e}");
        assert!(check_scoped(Some("hermes"), None, "agentos-hub", "recall").is_ok());

        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "delegate_task",
            Some("ask"),
        )
        .unwrap();
        let e = check_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "delegate_task",
        )
        .unwrap_err();
        assert!(e.contains("requires approval"), "{e}");
        assert!(e.contains("the policy for agentos-studio"), "{e}");

        set_scoped("agent", "qoder", "agentos-hub", "recall", None).unwrap();
        set_scoped(
            "repo",
            "agentos-studio",
            "agentos-hub",
            "delegate_task",
            None,
        )
        .unwrap();
        assert!(check_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "recall"
        )
        .is_ok());
        crate::store::set_test_db(None);
    }

    #[test]
    fn unattended_env_drops_secrets_and_declares_repo() {
        let base: Vec<(std::ffi::OsString, std::ffi::OsString)> = [
            ("PATH", "C:\\bin"),
            ("TEMP", "C:\\tmp"),
            ("ANTHROPIC_API_KEY", "sk-secret"),
            ("GITHUB_TOKEN", "ghp-secret"),
            ("OPENROUTER_API_KEY", "sk-or-secret"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let env = unattended_env(base, Some("agentos-studio"), None);
        let get = |key: &str| {
            env.iter()
                .find(|(k, _)| k.to_str() == Some(key))
                .map(|(_, v)| v.to_string_lossy().to_string())
        };
        assert_eq!(get("PATH").as_deref(), Some("C:\\bin"));
        assert_eq!(get("TEMP").as_deref(), Some("C:\\tmp"));
        assert_eq!(get(REPO_ENV).as_deref(), Some("agentos-studio"));
        assert_eq!(get(UNATTENDED).as_deref(), Some("1"));
        for secret in ["ANTHROPIC_API_KEY", "GITHUB_TOKEN", "OPENROUTER_API_KEY"] {
            assert!(get(secret).is_none(), "{secret} was passed through");
        }

        let no_repo = unattended_env(Vec::new(), Some("  "), None);
        assert!(no_repo.iter().all(|(k, _)| k.to_str() != Some(REPO_ENV)));
        assert_eq!(no_repo.len(), 1, "only the unattended marker is added");
    }

    #[test]
    fn unattended_profile_states_are_known_and_ids_unique() {
        let p = unattended_profile();
        assert!(p.env_allowlist.iter().any(|v| v == "PATH"));
        assert!(!p.env_allowlist.iter().any(|v| v.contains("TOKEN")));
        assert!(p.guarantees.len() >= 5);
        let mut ids: Vec<&str> = p.guarantees.iter().map(|g| g.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), p.guarantees.len(), "guarantee ids repeat");
        for g in &p.guarantees {
            assert!(
                ["enforced", "ready", "hermes"].contains(&g.status.as_str()),
                "{} has unknown status {}",
                g.id,
                g.status
            );
        }
    }

    #[test]
    fn effective_tool_policy_matches_the_scoped_gate() {
        let d = tempfile::tempdir().unwrap();
        let _g = crate::store::test_env_lock();
        crate::store::set_test_db(Some(d.path().join("studio.db")));

        set_scoped(
            "repo",
            "agentos-studio",
            "github",
            "create_pull_request",
            Some("allow"),
        )
        .unwrap();
        set_scoped(
            "agent",
            "qoder",
            "github",
            "create_pull_request",
            Some("deny"),
        )
        .unwrap();

        let (policy, source) = effective_tool_policy(
            "qoder",
            Some("agentos-studio"),
            "github",
            "create_pull_request",
        );
        assert_eq!(policy, "allow");
        assert_eq!(
            source,
            "repo agentos-studio, server github, tool create_pull_request"
        );
        assert!(
            check_scoped(
                Some("qoder"),
                Some("agentos-studio"),
                "github",
                "create_pull_request"
            )
            .is_ok(),
            "the gate allows what the accessor reports"
        );

        let (policy, source) =
            effective_tool_policy("qoder", None, "github", "create_pull_request");
        assert_eq!(policy, "deny");
        assert_eq!(
            source,
            "agent qoder, server github, tool create_pull_request"
        );
        let denied =
            check_scoped(Some("qoder"), None, "github", "create_pull_request").unwrap_err();
        assert!(denied.contains("blocked"), "got {denied}");

        let (policy, source) = effective_tool_policy(
            "qoder",
            Some("agentos-studio"),
            "agentos-hub",
            "no_such_tool",
        );
        assert_eq!(
            policy,
            crate::policy::decide("agentos-hub", "no_such_tool"),
            "an unknown tool falls back to the same default the gate uses"
        );
        assert_eq!(
            source,
            "agent default, server agentos-hub, tool no_such_tool"
        );
        let gate = check_scoped(
            Some("qoder"),
            Some("agentos-studio"),
            "agentos-hub",
            "no_such_tool",
        );
        assert_eq!(
            gate.is_ok(),
            policy == "allow",
            "the gate agrees on the default"
        );

        crate::store::set_test_db(None);
    }

    #[test]
    fn unattended_profile_marks_the_worker_rules_enforced() {
        let p = unattended_profile();
        let of = |id: &str| {
            p.guarantees
                .iter()
                .find(|g| g.id == id)
                .unwrap_or_else(|| panic!("{id} guarantee missing"))
        };
        for id in ["worktree", "environ", "inside"] {
            assert_eq!(
                of(id).status,
                "enforced",
                "{id} still waits on another side"
            );
        }
        assert!(
            of("worktree").detail.contains("unattended_refusal"),
            "the worktree row names the refusing function"
        );
        assert!(
            of("environ").detail.contains("unattended_env"),
            "the environment row names the rebuild function"
        );
        assert!(
            of("inside").detail.contains("worker_env"),
            "the inside row names the worker start"
        );
        assert_eq!(of("egress").status, "hermes");
        assert_eq!(of("secrets").status, "hermes");
    }
}
