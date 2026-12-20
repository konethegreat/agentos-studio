# AgentOS Studio architecture (v0.3)

AgentOS Studio is a GUI control plane over the Hermes agent runtime. It owns no agent logic. Everything it does goes through one of three Hermes surfaces:

1. The public CLI (`hermes chat --format stream-json`, `hermes update`, `hermes project`, `hermes mcp`, `hermes config set`, `hermes sessions delete`, `hermes import`).
2. Hermes's own files (`config.yaml`, `.env` key names only, `state.db`, `projects.db`, model caches), read directly and never written.
3. An interactive Hermes process inside a real pseudo terminal (ConPTY on Windows, openpty on macOS and Linux), for anything the CLI only exposes interactively (live reasoning, slash commands, approvals typed at the prompt).

Studio keeps a small store of its own (`studio.db`) only for things Hermes has no concept of: nested folders, chat placement, tags, attachments, permission policies, the audit log and update preferences.

## System diagram

```mermaid
flowchart LR
    subgraph UI["React 19 UI (WebView)"]
        Chat["Chat Studio<br/>workspace tree, stream, tool cards"]
        Term["Terminal dock<br/>xterm.js PTY tabs + command runner"]
        Upd["Update Center<br/>banner, changelog, backups"]
        GH["GitHub<br/>PRs, issues, Actions, branches, commits"]
        Safe["Safety<br/>policies, audit log"]
        Pal["Command palette (Ctrl+K)"]
        Appr["Approval modal"]
    end

    subgraph Core["Rust core (Tauri v2)"]
        CS["chat_stream"]
        PTY["pty (portable-pty)"]
        UPD["updates"]
        ORG["org (studio.db)"]
        GHM["github (gh CLI)"]
        PERM["permissions + audit"]
        HE["hermes_engine"]
        MCPM["mcp_manager"]
        VAULT["vault + bus"]
    end

    UI <-- "invoke / events" --> Core
    GHM --> PERM
    UPD --> PERM
    ORG --> PERM
    Appr -. "retry with approval" .-> PERM

    CS -- "stream-json turns" --> Hermes["hermes CLI"]
    PTY -- "interactive REPL / TUI" --> Hermes
    PTY --> Claude["claude CLI"]
    UPD -- "update --check, update --yes --backup, import" --> Hermes
    UPD -- "update, install <ver>" --> Claude
    UPD -- "releases API + installer" --> GHRel[("GitHub releases")]
    UPD -- "registry + CHANGELOG" --> NPM[("npm registry")]
    ORG -- "project create / add-folder" --> Hermes
    ORG -- "read" --> PDB[("projects.db")]
    HE -- "read" --> SDB[("state.db, config.yaml")]
    GHM -- "--json" --> GHCLI["gh CLI"]
    VAULT --> Obs[("Obsidian vault")]
    Hermes -- "Notion MCP" --> Notion[("Notion")]
    Core --> Store[("studio.db<br/>workspaces, folders, chat_meta,<br/>tags, attachments, permissions,<br/>audit, kv")]
```

## Startup (`boot.rs`, `single.rs`)

Every launch runs a fixed sequence before the app shows data, because the most common support
question is "it did not start" and the honest answer is usually one specific check.

| Step | What it does | If it fails |
|---|---|---|
| `dirs` | Creates the app's config, log and backup folders | Reported, boot continues |
| `path` | Repairs this process's PATH from the persisted user PATH plus known bin folders | Reported |
| `settings` | Loads `settings.json`, resolves the vault | Warning with the folder it used |
| `store` | Opens `studio.db` and applies migrations | Failed, boot continues read-only |
| `vault` | Checks the vault structure, creates missing folders only | Repaired or failed |
| `tools` | Probes git, node, gh, hermes and claude in parallel with a timeout each | Warning, names the missing tool |
| `hermes` | Parses `config.yaml`, reads provider, model and MCP counts | Failed with a pointer to the repair screen |
| `mcp` | Checks that `agentos-hub` is registered in Hermes and Claude Code | Warning with a pointer to sync |

Rules:

- **Only safe repairs run automatically.** Creating folders, applying migrations and fixing the
  PATH are idempotent and cannot destroy anything. Writing another tool's configuration,
  installing software and signing in are reported with a view to fix them, never done silently.
- **Every step is bounded.** Tool probes use a 4 second cap and run in parallel, so a missing tool
  costs one timeout, not five.
- **The report is streamed and cached.** Steps arrive on `agentos://boot` as they finish; the
  finished report is cached to `boot-snapshot.json` so the next launch paints instantly, and
  appended to `logs/boot.log` (last 400 runs).
- **Panics are logged.** `install_panic_hook` writes `logs/crash.log` with a message, location and
  backtrace, and the next launch shows the most recent entry on the boot screen. A GUI app with no
  console would otherwise die silently.
- **One instance only.** `single.rs` binds `127.0.0.1:47823`. A second launch asks the running
  instance to focus its window and exits, so a double click never produces a second heartbeat, a
  second vault watcher or a second fleet scan. No native dependency.

The UI defers its heavy loads (stack status, fleet scan, board) until the boot report says done, so
the first paint is never competing with a full probe.

## Components

| Module | Responsibility |
|---|---|
| `chat_stream.rs` | One streaming chat turn per message for Hermes or Claude Code; parses stream-json into UI events. |
| `acp_host.rs` | Hermes chat over ACP: creates sessions with interactive `hermes chat` (creation policy), runs turns on one long-lived `hermes acp` connection, routes updates and approval questions per session. `chat_stream.rs` drives it and falls back to `chat -q`. |
| `computer_use.rs` | Hermes computer use: toolset state from `hermes tools list`, the cua-driver Hermes installed (version, update, daemon), the `computer_use` results in `state.db` (read only), and screenshots served only from Hermes' image cache. |
| `notion_sync.rs` | Two-way Notion missions board: rows out per mission with a hash ledger; proposals and cancels in. |
| `budget.rs` (new) | The global metered budget: limit and period in kv, spend this period from Hermes `state.db` (metered sessions only), the hard stop on metered missions in the scheduler, one escalation per period, and the release of stopped missions after a raise. |
| `catalog.rs` (new) | The capability fabric: a read-only index over configurable roots (Hermes skills and plugin install metadata, Studio's bridge folder, Qoder skills and plugin cache, Claude skills, synced plugins, marketplace clones and agents, plus kv `catalog.extra_roots`). One normalized record per skill, plugin, agent, command and MCP server with source, path, publisher, license, a folder hash, requested capabilities and compatibility notes; duplicate skill groups ordered by source precedence. Depth capped, symlinks not followed, unreadable folders reported in `skipped`. Content hashes are cached in `%APPDATA%\agentos-studio\catalog-hashes.json` against a metadata fingerprint (relative paths, sizes, modification times), so only changed folders are reread. Shown in `src/views/Capabilities.tsx` through `catalog_index`. |
| `agent_packs.rs` (new) | Agent packs: strict `agent.json` (Studio tool vocabulary, model policy without model ids, permission mode, guardrails, agents, unattended), the host-enforced ceiling (pack request, minus disallowed, minus ungranted capabilities, minus policy-denied MCP tools, mapped to Claude Code allow and deny lists or Hermes toolsets), model policy resolution in the pack's order, the per-mission pack in kv `mission.pack.<id>`, and the worker preamble. Applied in `bus::spawn_worker` through `for_worker`. |
| `public_apis.rs` (new) | The public-apis catalog: fetches `https://raw.githubusercontent.com/public-apis/public-apis/master/README.md` (capped at 2 MB), parses the category headers and table rows (name, description, auth, HTTPS, CORS, link), and caches the result at `%APPDATA%\agentos-studio\public-apis.json` with its fetch time. `search` filters by query, category and limit (clamped to 50) and says how to fetch when no cache exists. Served by `public_apis_catalog` (refresh flag) in Studio and by the `search_public_apis` hub tool. See docs/PUBLIC-APIS.md. |
| `notices.rs` (new) | The attention centre: the notice list over `kv` (read and unread, expiring failures after seven days) plus coalesced attention events (key, kind, title, detail, view, repo, first and last time, count) that merge repeats inside a 10 minute quiet period, prune after 14 days and cap at 200. Sources are refused hub tool calls, failed connectors and failed capability propose, activate or run. `list_in` also surfaces audit denials from the last 24 hours grouped per action and target, a running goal with no mission running and at least one paused (`goal_stalled`), and a finished mission with three or more failed merges and no merge outcome (`merge_stuck`). Windows alerts take connector, capability, denied and both stall kinds. |
| `skill_bridge.rs` (new) | The skill bridge into Hermes: `hermes/skills-external` with one junction (or hash-checked copy) per bridged skill named `<source>--<skill>`, provenance in `.agentos-bridge.json`, checks (native name wins, one copy per name, no link escaping the skill, referenced scripts exist), status (ok, broken, stale, unmanaged), removal that never follows a junction into its source, and the guarded, backed-up `skills.external_dirs` change through `hermes config set`. |
| `marketplace.rs` (new) | The trust pipeline for capability packs: strict `capability.json` parsing, canonical JSON and Ed25519 signatures over manifest plus content hash, trust tiers, staging (folder copy or credential-free git clone, no symlinks, no `.git`), the quarantine scan (hidden Unicode, blobs, undeclared scripts and hooks, traversal, symlinks, size, binaries, credentials, outbound addresses, injection text), the capability ceiling (tier, owner ceiling in kv `marketplace.ceiling`, scoped tool policy per MCP tool), atomic activation into a content-addressed store with a `current` pointer, `capabilities.lock.json` with history, rollback, verify, uninstall, export, and audit lines. Never runs pack content. See docs/CAPABILITIES.md. |
| `constitution_gate.rs` (new) | The constitution gate: parses a pull request's unified diff (added and removed lines, created and deleted files) and judges only the added lines for dashes, placeholder tags, hidden Unicode and credentials, a docs change whenever code under `src/` changed, test functions and test files removed without at least as many added, an added-line cap from kv `gate.max_added_lines` (default 1500) unless the mission kind is `refactor`, and, when the repository has a `DESIGN.md` at its root, hard-coded hex colors in stylesheets, markup and component sources outside CSS custom property definitions, token files and comment-only lines. Run before every reviewer turn (a finding is a reject from `constitution-gate`) and in the merge gatekeeper. Its line scanner is shared with the capability quarantine. |
| `goal_views.rs` (new) | Obsidian views of a goal, written with the goal note: a note per mission and per decision in `01_Projects/Goals/<id>/` with path wikilinks back to the goal, dependencies and pull requests, and a JSON Canvas mission graph. Removes only stale files it generated. |
| `notion_goals.rs` (new) | Two-way Notion goals board: rows out per goal (progress, spend, open question, report) with a hash ledger; goal proposals (held at Watch unless the author is trusted) and Decision answers to open escalations in, through `escalation::answer`. Rows of deleted goals are archived. |
| `model_layer.rs` | Hermes' model layer: fallback chain (`hermes config get/set fallback_providers`), credential pools (parsed `hermes auth list`; `auth.json` is never read), MoA presets, and Studio's per-folder default model for new chats. |
| `plans.rs` | Plan mode: the `/plan` prompt scoped to the chat folder, the newest plan in `.hermes/plans`, and the run prompt after approval. |
| `kanban.rs` | Hermes missions on Hermes' kanban board: create (model pinned at creation, implementer profile, `dir:` workspace, time cap), read runs, decide wait, review or block, collect worker session ids for spend, and run `hermes verify`. Kanban `done` is never Studio approval. |
| `learning.rs` (new) | The learning loop: one headless Hermes turn per finished mission writes validated lessons into `03_Memory` as typed notes, and repeated review blockers become one convention note per repository. Additive and idempotent; it never runs the reviewer. |
| `memory_quality.rs` (new) | The memory audit: finds notes whose backticked paths or functions no longer exist in the repository, asks one Hermes turn to judge pairs of active notes that share a topic and type, and marks the loser stale with `status: superseded` and `superseded_by`. Never deletes. Runs from the Brain panel, the `--memory-quality` headless flag, and the `memory_stats` hub tool (counts by kind, status and category, superseded notes, near-duplicate groups, stale references and the last run), with an optional weekly cron job or the Studio-native weekly schedule (`memory.quality.schedule`, off by default). |
| `skill_proposals.rs` (new) | Skills from success: approved missions grouped by role and a normalised verb plus object; three or more produce a `SKILL.md` draft with steps from the memory ledger, pitfalls and the missions as evidence. Approve creates it through one Hermes turn behind `hermes.skills.create`; Dismiss records `skills.dismissed.<hash>`. |
| `provenance.rs` (new) | Why a line is here: commit trailers for a mission merge (`Mission`, `Agent`, `Model`, `Reviewer`, `Cost`), a `git blame` of one line, and a merged-pull-request fallback mapped to a mission by `pr_url`. Read only. |
| `eval.rs` (new) | The evaluation harness: replays a finished mission at its pull request's base commit in a detached worktree on another agent or model, scores the repository's test command and a reviewer verdict on the replay's local diff, and writes one note to `03_Memory/evals`. Never pushes, never opens a pull request, never calls `review_agent::review`. |
| `screenshot_qa.rs` (new) | Screenshot QA for `design_qa` missions: embeds `screenshot_qa.mjs` (Node only, no npm dependency), runs it against the repository's `.agentos/qa.json` (url, optional start command, routes, viewports) with the unattended environment allowlist and a 300 second limit, drives the system Chrome or Edge headless over the Chrome DevTools Protocol, measures horizontal overflow, clipped text and element overlap, saves one screenshot per route and viewport under `%APPDATA%\agentos-studio\qa\<id>\`, and returns a bounded `report.md` that `review_agent::prompt_with_evidence` adds to the reviewer prompt. A repository without `.agentos/qa.json` gets a short report instead of a run. |
| `hermes_surfaces.rs` | Hermes features shown, not rebuilt: built-in memory and journey, insights, security audit, cron jobs, profiles with Studio's role assignment, and `hermes send` for mission notices. Reads Hermes files directly; every change runs a Hermes command behind Studio's permission check. |
| `acp.rs` (spike, unwired) | Agent Client Protocol client for `hermes acp`: new or loaded session, one streamed turn, permission requests answered through a channel, cancel. Kept to re-run `tests/live/live_acp_spike.rs` against new Hermes releases; see `ACP-SPIKE.md`. |
| `pty.rs` (new) | Real terminals: spawn a shell, interactive Hermes, `hermes --resume <id>`, Claude Code or `claude --resume <id>` in a PTY; streams bytes as UTF-8 safe chunks, accepts keystrokes and resizes. |
| `updates.rs` (new) | Version detection for Hermes, Claude Code, the Antigravity and Qoder CLIs, every Hermes plugin (itemized with current and latest versions) and Studio; changelog extraction; skip and snooze state; OS notifications; backup, update and rollback runners. |
| `env_repair.rs` (new) | Self-heal for update state outside Studio, every five minutes: stale `.hermes-update-in-progress.<pid>.<hash>.tmp` leases (dead pid or expired) are quarantined under `backups/hermes-markers` and the long-lived `.lock` is never touched; Antigravity IDE plugins are reconciled across `%USERPROFILE%\.gemini\config\config.json` (`plugins.<name>.installedFrom.version`), the installed folder and the marketplace cache, so a record that points at an older version than the cache is repaired and the folder the running IDE holds is deferred intact. Repairs and undecidable files raise one notice (`env_repair.outcome`) and an OS alert; the commands `env_repair_status` and `env_repair_run_now` expose the last report. |
| `org.rs` (new) | `studio.db`: workspaces, nested folders, chat placement, pins, tags, attachments, archive; links folders to Hermes projects through `hermes project`. |
| `github.rs` (new) | Typed wrappers over `gh ... --json` for auth, repos, branches, commits, PRs (diff, checks, review, merge, create), issues (create, comment, close) and Actions runs (logs, rerun). |
| `permissions.rs` (new) | Per-action policy (`allow`, `ask`, `deny`) enforced in Rust before any sensitive command runs, the append-only audit log, scoped MCP tool policies per agent and per project (repo > agent > global, stored in `kv` under `perm.`), and the unattended worker profile (environment allowlist and the guarantees Safety shows). |
| `hermes_engine.rs` | Heartbeat, provider switchboard, model discovery, sessions in `state.db`. |
| `mcp_manager.rs` | MCP registry across four agents, native MCP client, catalog, and `catalog_entries` (metadata-only registry rows for the capability fabric). |
| `cli_runner.rs` | One-shot command runner (kept for quick actions with captured output). |
| `vault.rs`, `bus.rs`, `mcp_stdio.rs` | Agent Bus, shared memory and the `agentos-hub` MCP server. `bus.rs` also starts headless workers (Hermes, Claude Code, Antigravity) for the scheduler and the event-driven watcher. Bus tasks carry optional `depends_on` task ids in front matter; `fetch_pending_tasks` hides waiting tasks until their dependencies are Completed or Cancelled (`include_blocked=true` returns them in `blocked_by`), `claim_task` refuses them, and `complete_task` reports newly unblocked tasks. `Vault::reassign_pending` moves a pending task to another assignee without claiming it, records `reassigned_from`, rewrites the `agent/<name>` tag and appends the reason to the activity log. |
| `bus_rules.rs` | Bus rules pass on every tick (and in the minute scheduler while Automations are off): a pending task older than kv `bus.stale_hours` (default 24) assigned to a headless agent that is not ready (not installed, out of quota, disabled) moves to a ready headless agent; with none free it stays in place and `digest` lists it under **Bus**. `human` assignees are never moved; Qoder is judged like any headless agent by whether `qodercli` is installed. `decide` and `stale_lines` are pure over the readiness lookups; `pass` uses `agent_limits` and `bus::best_headless`. |
| `studio_read.rs` | The six read tools the hub offers for the Studio store (`studio_status`, `list_goals`, `get_goal`, `list_missions`, `get_mission`, `list_notices`). They require a registered token revalidated inside the same SQLite read snapshot, pin the schema version, obey the per-tool policies, page with cursors, and never write. |
| `a2a.rs` | The read-only A2A (Agent2Agent 0.3.0) endpoint: a public AgentCard at `/.well-known/agent-card.json` and a loopback-only JSON-RPC `message/send` handler on `127.0.0.1:47824` (GUI auto-start) or `--a2a-serve`. It advertises ten read-only skills (the six `studio_read` tools plus `recall`, `memory_stats`, `search_shared_memory`, `project_brief`), requires a registered bearer `AGENTOS_HUB_TOKEN`, routes goal skills to `studio_read::execute` and memory skills to `mcp_stdio::call_tool` as the token's agent, and never dispatches a write tool. |
| `worktree.rs` | One git worktree and branch per bus mission attempt, excluded locally, removed when the mission ends. |
| `stuck.rs` | Heartbeat per running mission (kanban times and session messages, worker process and log, worktree changes); one retry, then blocked. |
| `hub_identity.rs` | Per-agent hub tokens (hash only in `studio.db`), caller resolution, the write-as-yourself and read-only rules, `whoami`. |
| `agents.rs`, `agent_log.rs` | Agent registry (start mode, strengths, tools, cost model, quota headroom, health) and the schema 9 exchange log every cross-agent step writes to. |
| `handoff.rs`, `ask.rs` | The `handoff` packet builder (receiver starts in the same worktree) and `ask_agent` (one headless turn on another agent, loop guard in kv). |
| `council.rs`, `assign.rs` | Design-decision councils on different providers with an ADR pull request, and quota-aware assignment of `auto` missions. |
| `timeline.rs` | Read-only run timeline per mission from the exchange log, bus, worker logs, kanban, `state.db` and the memory ledger. `export_timeline` writes the replay report to `04_Agent_Engine/runs/<id>.md` through `Vault::write_note`, after validating the mission id and redacting every text field. |
| `offline.rs` | Network and local-model awareness: cheap TCP probes, Ollama tags, the pure `decide` table (pin, restore, forget), the pin record in kv (`offline.pin`, preference `offline.auto_local`), the 60 second loop behind `agentos://offline`, and `network_usable()` shared by the scheduler and the stuck watchdog. |
| `goals.rs` | Goals (schema 10): outcome, repositories, runnable done checks, metered budget, deadline, autonomy level and the per-repository default; the vault note `01_Projects/Goals/<id>.md`. Design in [GOALS.md](GOALS.md). |
| `planner.rs` | Splits a goal with `hermes kanban decompose --json` against a private `HERMES_KANBAN_DB` (no dispatcher scans it), mirrors the tasks as `auto` missions under the goal with their dependencies, Watch plan approval, and the scheduler's start rule for goal missions. |
| `goal_loop.rs`, `escalation.rs` | Each scheduler pass: merge approved work the autonomy level allows, raise the escalation list (budget, second reject, stuck or destructive, merge outside the allow list), apply answers once; escalations (schema 10) with a hashed phone code, options, a safe answer and a deadline. |
| `completion.rs` | Done checks for a goal whose missions are merged, in a detached worktree of the default branch; the report, outcome notes, Notion republish, one fix mission per failure and the `done_check` escalation. |
| `goal_supervisor.rs` (new) | Deterministic goal verdict on every tick, recorded in kv `goal.verdict.<id>` and shown on the goal: done when the done checks passed, continue while queued, running, review or blocked missions exist, pause when the metered budget is spent, the automatic reopening round is used with nothing queued, or no work is open and the checks failed or missions failed. Pure `facts_of` and `decide`; conflicting facts (approved green pull requests with nothing running or queued, or passing checks with open missions) ask a headless agent (`claude-code` or `antigravity`, never Hermes) for an advisory answer stored in kv `goal.advisory.<id>` at most once per 30 minutes. |
| `digest.rs` | Morning and evening digest (vault, Notion, `hermes send`) and escalation replies read from the gateway's `state.db` messaging sessions, read only. When no ready headless agent can take a stale pending bus task held by an unready assignee, the digest note gains a **Bus** section and the phone text a stale task count. |
| `pause.rs` | The fleet pause switch: kv `fleet.paused` gates starting, merging and applying answers, and drives `hermes pause` and `hermes resume`. |
| `recovery.rs` | The recovery supervisor, run at the end of each scheduler pass: records a dependency outage once (kv `recovery.outage.<dep>`: the GitHub sign-in, the network), probes the GitHub sign-in every 2 minutes while it is down so the hold lifts without a click, and when an outage ends re-queues the failed goals and standalone failed missions that failed inside the window, once per outage (kv `recovery.retried.<id>`). Writes `recovery.outage` and `recovery.replayed` report rows. Design in [SELF-HEALING.md](SELF-HEALING.md) (S6). |
| `orchestrator.rs` | One pass after every scheduler tick: answers only routine recoveries (`stuck` retried onto another executor, twice at most; non-production `destructive` gets its safe answer), routes queued missions to an agent and unsticks running missions that never got a task id (retry once, then block with the reason). `budget`, `merge`, `done_check`, `plan_failed`, `second_reject` and owner-pattern questions stay open for the owner or deadline. Escalations under non-running goals, paused missions and a paused fleet are skipped. `Status` returns enabled and paused state, running, queued and blocked counts, auto-answers today and the ids of open escalations in `needs_you`. Toggle in kv `orchestrator.enabled` (default on). |
| `reports.rs` | The fleet record (schema 13): `record`/`record_here` write one row per step (mission started, routed, reviewed, merged, blocked and unstuck, escalation answered, autonomy pass, digest, fleet report, update applied, dependency outage and the replay after it) with kind, repo, title, body and an optional reference. `list`, `summary`, `count_kind_since`, `unread` and `mark_read` (cursor `reports.read_until`, forward only) back the Reports view and its badge; rows prune past 2000. |
| `retention.rs` | Time window for the store tables that only grow: audit and answered escalations 30 days, agent events, context events and the memory ledger 90 days. Runs after `reports::prune` on every orchestrator pass; open escalations are never touched. Schema 14 adds the `at` indexes its deletes use. |

### Approval flow

Sensitive commands take an `approved: bool` argument. `permissions::guard(action, approved)` runs first:

- `deny`: refused, audited as `denied`.
- `ask` and not approved: returns `APPROVAL_REQUIRED|<action>|<summary>`. The UI shows the approval modal (what will run, against what, whether it can be undone) and re-invokes with `approved = true`, optionally switching the policy to `allow`.
- `allow`, or `ask` and approved: runs, audited as `ok` or `error` with the error text.

The check lives in Rust, so a UI bug cannot skip it.

### Scoped tool permissions

MCP tools have a policy of `allow`, `ask` or `deny` at three scopes, resolved **repo > agent >
global** for every hub session:

- **Global** is the `tool_policy` table, changed with `set_tool_policy`.
- **Agent** is one agent name, for example `qoder` or `claude-code`. Set it in Safety, or via
  `set_scoped_tool_policy("agent", "qoder", server, tool, policy)`.
- **Repo** is one project slug. It applies only to hub sessions that declare the project through
  the `AGENTOS_REPO` environment variable, which the launcher sets per mission, so unrelated
  sessions keep the agent and global policies. `AGENTOS_REPO` is trusted the same way the hub
  token is: both come from the environment the launcher hands the session.

The checks run inside `mcp_stdio.rs` with the caller already resolved from the hub token, so a
client cannot route around them. A denied tool is hidden from `tools/list` for that scope as well
as refused in `tools/call`, with the refusal naming the deciding scope ("blocked by the policy for
qoder", "requires approval under the policy for agentos-studio"). `ask` cannot prompt in a headless
session, so it refuses there, exactly like the global ask policy.

Scoped policies live as JSON in `kv` (`perm.tool.agent.<agent>`, `perm.tool.repo.<repo>`, index
`perm.tool.scopes`), not in the schema: no migration, and removing an override returns the tool to
the next scope down. Every change is audited as `tool_policy.set` with the target
`<scope>:<key>:agentos-hub/<tool>` and the detail `policy = allow|ask|deny|inherit`. The Safety view
lists the real hub tools, the registered hub agents and the unarchived projects, and shows per tool
whether the scope inherits, or sets its own policy.

Callers that must intersect a capability with the policy before acting, such as the capability
trust pipeline and agent packs, read `permissions::effective_tool_policy(agent, repo, server, tool)`.
It returns the policy and a readable name for the deciding rule (`repo agentos-studio, server
github, tool create_pull_request`, `agent qoder, server github, tool create_pull_request`, or
`agent default, server agentos-hub, tool <tool>`). It and `check_scoped` both resolve through
`decide_scoped`, so the accessor reports what enforcement will do; it only reads the stored policy
and never writes or prompts.

Phase G adds two guarded actions to the same table: `hermes.config.skills_external` (high risk,
ask, not reversible) for the skill bridge config write, and `capability.run` (high risk, ask,
reversible) for running a hook, command or bundled MCP server from an installed capability pack.
`permissions::action_policy(id)` returns one action's effective policy (stored override or
default) without a prompt or an audit row, so the extension runtime can read `capability.run`
before an unattended run.

### Extension runtime (Phase G 11)

`extension_runtime.rs` is the only module that executes pack code. `admit` runs the fixed checks
(`marketplace::verify`, kind, official or verified tier, the kind's capability both requested and
granted in the lock entry, then `permissions::guard_in(c, "capability.run", ..)`) and writes a
`capability.refuse` audit row for every refusal. `run_in` resolves the entrypoint inside the
active pack folder (listed in the manifest, canonical path under the pack), picks the interpreter
by extension (`cmd /D /C`, `powershell -File`, `node`, `python -I`, `bash`), and spawns it with
`env_clear()` plus `scoped_env` (the `unattended_env` allowlist without `USERPROFILE`, `HOME`,
`APPDATA`, `LOCALAPPDATA` and the drive pair, `TEMP`/`TMP` at the run's sandbox, and
`AGENTOS_PACK_ID`), in a checked worktree or a fresh sandbox under
`%APPDATA%\agentos-studio\extension-sandbox`, with stdin null, a bounded timeout that kills the
process tree (`taskkill /T /F`; a process group on Unix) and capped, redacted output; the outcome
is a `capability.run` audit row. `register_mcp_in` admits an `mcp-bundle`, derives its single
server from `mcp_tools`, writes `ask` for each tool and for `*` through `policy::set_default_in`
(deny always applies, other defaults only where the owner has no row), stores the approved hash in
kv `extension.mcp.<id>` and returns a `ServerSpec` for `agentos-studio --extension-mcp <id>`;
`register_mcp` then calls `mcp_manager::add_mcp_server` for the chosen agents. `main.rs` routes
`--extension-mcp` to `serve_from_args`, which re-admits the pack, compares the hash with the
approved one and runs the server under the same scope with inherited stdio. `policy::decide_in`
falls back to the server's `*` row, so the hub's own `check` sees bundle defaults too. No schema
change: runs are audit rows, read back by `list_runs_in`.

### Unattended profile

A mission worker runs with nobody watching, so it gets less than a session a person started.
`permissions::unattended_env(base, repo, vault)` rebuilds the environment from a fixed allowlist
(PATH, temp folders, profile folders and the Windows basics), adds `AGENTOS_REPO` when the mission
names a project, always adds `AGENTOS_UNATTENDED=1` and `AGENTOS_VAULT`, and drops everything else.
API keys, tokens and any other variable the desktop app inherited never reach a headless agent; an
agent authenticates through its own config or the OS keychain.

Safety shows the profile as one row per guarantee with the side that holds it: `enforced` (live in
this build) or `hermes` (depends on the Hermes runtime: egress rules and `hermes secrets`). The
worktree, environment and inside-the-worktree rows are enforced: `bus::unattended_refusal` refuses
a start without an existing worktree, `bus::worker_env` calls `permissions::unattended_env` to
rebuild the environment, and it starts the worker in its own worktree. The card also lists the
allowlist, so the rule is visible rather than implied.

`bus::spawn_worker` is the caller: `env_clear()` plus `bus::worker_env` (the helper above, with
PATH replaced by `procs::search_path()`), for every headless worker. Starts nobody watches (the
scheduler, the bus watcher, stuck retries, all through `bus::launch`) pass `unattended = true`,
which keeps the marker and applies `bus::unattended_refusal`: no existing `Worktree:`, no worker.
The two starts the owner makes by hand in the Bus view (dispatch and Run now) pass `false`: the
same clean environment, no marker, and the repository folder is allowed. Hermes missions on kanban
are started by the gateway, not by Studio, and already get a worktree per task.

### Who owns what with Hermes

Hermes owns execution of Hermes work: sessions, tools, approvals of dangerous commands, checkpoints
and its own memory. Studio owns cross-agent policy: orchestration across Hermes, Claude Code and
Antigravity, the mission review gate and merge, the vault, and visibility. Studio talks to Hermes
through its CLI (`hermes chat -q`, `hermes sessions`, `hermes config set`, ...). The Agent Client
Protocol was evaluated as the chat transport and deferred (`ACP-SPIKE.md`): Hermes approvals in
Studio chat are therefore still denied by `approvals.single_query_mode`.

## Data model (`studio.db`)

Location: `<config dir>/agentos-studio/studio.db` (`%APPDATA%\agentos-studio` on Windows). Hermes sessions stay in Hermes's `state.db`; Studio stores placement only.

```sql
workspaces  (id TEXT PK, name, color, sort, archived, created_at)
folders     (id TEXT PK, workspace_id -> workspaces ON DELETE CASCADE,
             parent_id -> folders ON DELETE CASCADE, name, path, project_slug,
             pinned, archived, sort, created_at)
chat_meta   (session_id TEXT PK, folder_id -> folders ON DELETE SET NULL,
             workspace_id -> workspaces ON DELETE SET NULL, pinned, archived, updated_at)
tags        (name TEXT PK, color)
item_tags   (item_kind 'chat'|'folder', item_id, tag -> tags ON DELETE CASCADE, PK all three)
attachments (id TEXT PK, owner_kind 'chat'|'folder', owner_id, path, label, added_at)
permissions (action TEXT PK, policy 'allow'|'ask'|'deny')
audit       (id INTEGER PK, at, action, target, detail, outcome)
kv          (key TEXT PK, value)          -- tool policy scopes (perm.), update skips, snoozes, notified versions
```

Placement rules:

- A chat with a `chat_meta.folder_id` lives in that folder.
- Otherwise it is placed automatically in the folder whose `path` is the longest prefix of the session `cwd` (the same rule Hermes projects use). Auto-placed chats are marked so the user can see why they are there.
- Everything else is "Unfiled".
- Deleting a folder never deletes chats: they go back to Unfiled. Deleting a Hermes session is a separate, guarded action.

Attachments are references to files on disk, not copies. When a chat with attachments sends a message, the attached paths (chat plus its folder chain) are listed at the top of the prompt so the agent reads them with its own file tools, and the chat shows exactly which files were included.

## Folder structure

```
src/
  App.tsx                    shell, navigation, palette, approval and update providers
  components/
    ApprovalProvider.tsx     guarded calls and the approval modal
    CommandPalette.tsx       Ctrl+K
    PtyTerminal.tsx          xterm.js terminal bound to a Rust PTY
    CliDrawer.tsx            terminal dock: command runner tab + PTY tabs
    UpdateBanner.tsx         in-app update alert
    WorkspaceTree.tsx        workspaces > folders > chats, drag and drop
  views/
    ChatStudio.tsx           chat (now with the workspace tree and terminal handoff)
    Today.tsx                home screen: what waits on you, goals, spend, agents and the digest
    UpdateCenter.tsx         versions, changelogs, backups, rollback
    GitHubView.tsx           repos, PRs, issues, Actions, branches, commits
    SafetyCenter.tsx         permission policies and audit log
  lib/
    api.ts                   typed bindings for every Rust command and event
    org.ts                   tree building and placement rules (pure, tested by tsc)
src-tauri/src/
  pty.rs  updates.rs  org.rs  github.rs  permissions.rs  (new in v0.3)
docs/
  ARCHITECTURE.md  ROADMAP.md  adr/
```

## Navigation shell (v0.4.1)

The twelve-item sidebar is gone. Navigation is a 56 px icon rail that expands to 208 px on hover or
when pinned, with the pin stored in `studio.db` (`kv.nav.pinned`). Seven groups, one job each:

| Group | Tabs |
|---|---|
| Today | Today (the screen Studio opens on) |
| Chat | Chat Studio, Projects |
| Work | Goals, Missions, Run timeline, Reports, Autonomy |
| Fleet | Repositories, Agents, Computer Use |
| Code | Explorer, GitHub, Artifacts, Prompts |
| Brain | Memory, Context Ledger, Skills, Capabilities, Constitution |
| System | MCP and Providers, Updates, Safety, Setup, Diagnostics, Help |

Badges are counts, not decoration: unread reports on Work, pending updates on System, failing
workflow runs on Code (from `gh run list` for the repository bound to the current folder, refreshed
every three minutes). `Alt+1..7` select a group, `Ctrl+K` still reaches every tab by name.

The top bar no longer repeats provider and model, which belong to the per-chat switcher. It carries
the Hermes version and a single health chip that opens Diagnostics.

### Today (home)

Studio opens on Today, the screen that shows what the fleet is doing and asks for the owner only
when the law requires it. It leads with the **Orchestrator** card, from `orchestrator_status`: on or
paused with one toggle, the running, queued, blocked and answered-today counts, the schedule (digest
times, next Studio check from `updates.last`, the weekly ship) and the `needs_you` ids of open
escalations, plus the
auto-archive switch and its two numbers (idle hours, newest chats kept per repository). The card
links into **Reports**, the unread feed of everything the fleet did. Beneath it: goals in progress,
running agents, spend and the last digest. A goal row dispatches `agentos:open` so App opens Goals
focused on that goal, the same panel a notification opens. The fleet pause control lives once, in
the status bar. It reads only existing commands: `goals_list`, `escalations_list`, `list_missions`,
`list_workers`, `digest_settings`, `self_build_status`, the read-only `digest_latest` and
`orchestrator_status`. The view polls every 15 seconds and has a manual Refresh.

## Working directory resolution

A GUI inherits whatever directory its launcher had, and on Windows that is sometimes
`C:\Windows\System32`. `workdir.rs` resolves a new chat's folder in this order: last folder used
(`studio.db` kv `chat.cwd`), the active project root (`projects.db`, falling back to the only
project when there is exactly one), then the user's home. A candidate is rejected when it is
relative, missing, under `%WINDIR%`, or any path segment is `system32`. `pick()` is pure so the rule
is unit tested without touching the environment.

## Memory ledger

`memory_ledger` in `studio.db` (schema 3) records `(session_id, turn, op, target, path, tool, at)`
for every memory-touching tool call in a chat turn. It is written from the `tool_use` events the
chat stream already parses, so the strip under a message is derived from evidence, not from the
model's summary. Classification is by tool name: `recall`, `search_shared_memory`, `project_brief`
and read tools are reads; `remember`, `write_shared_memory` and edit tools are writes; any Notion
tool is `target: notion`; agentos-hub memory tools are `target: vault`; everything else that touches
a file is `target: file`. Turn numbers come from the UI, which sends the 1-based user turn with each
message, so rows attach to the message that caused them.

## Typed memory

`03_Memory` notes gain `type` (`decision`, `fact`, `convention`, `episode`, `gotcha`), `status`
(`active`, `superseded`), and optional `supersedes`, `source_session`, `agent` and `repo`.
`DECISION_LOG.md` is appended to only by `type: decision`, so the log keeps meaning what it says.
Notes written before types existed have no `type` and read as `fact` at read time; nothing is
rewritten. Superseding is the one deliberate write to an older note: it flips that note to
`status: superseded` and records `superseded_by`.

## Recall

`memory_index.rs` indexes `01_Projects`, `03_Memory` and `02_Agent_Bus/Completed` into a disposable
FTS5 database per vault (`memory-<hash>.db`), chunked on blank lines with starting line numbers.
`recall` ranks `bm25` plus recency, wikilink in-degree and an optional repository tilt, then sinks
`status: superseded` notes to the end. Matched terms are wrapped in `**` in each snippet and listed
in `matched`; identical paragraphs across notes collapse to the best-ranked copy; and `aliases`
(or `alias`) front matter on a note expands the query and guarantees the aliased note's chunks are
candidates, so a note can be found by another name. The alias table lives beside `files` and
`chunks`, rebuilt as notes change. No embedding model is used: a local runtime would exceed the
laptop's RAM budget.

## Brain view

The Brain view shows the two memory stores side by side when there is room, and switches to Vault
and Hermes tabs below 1280 px: the window's minimum width is 1100 px, so the split would otherwise
have to work in two 550 px columns. The Vault column is the ranked index over `03_Memory` (type,
links, modified time) plus the recent ledger activity, which is what every agent reads through
`recall` and writes through `remember`. The Hermes column reads `MEMORY.md` and `USER.md` from the
Hermes home (`-p <profile>` when a profile is selected), marks them read-only, and lists the journey
nodes Hermes builds from skills and memory cards. Both columns report their own failure: a missing
file, an unreadable status or a journey
parse error shows in that column instead of blanking the screen. Deleting a journey node is the only
write the view offers, and it goes through `hermes.journey.delete` with the default policy `ask`.
Hermes does not expose a non-interactive edit: `hermes journey edit` opens `$EDITOR`, so the view
does not offer one. The Vault column also carries the Quality panel, which shows the last audit,
the stale and superseded counts, each change, and whether the weekly job is scheduled; the
Learning panel, which lists finished missions and writes their lessons; and the Skill proposals
panel, which drafts a skill from three approved missions and creates it only after the owner
approves.

## Learning loop

`learning.rs` turns finished work into memory. When a mission is `done` or `failed`, one short
headless Hermes turn receives the goal, acceptance criteria, review verdict and note, the files the
pull request changed and its summary, and must answer with a JSON array of one to five lessons
(`decision`, `convention` or `gotcha`). Every lesson is written through `Vault::write_typed_memory`
with `agent: agentos-learning`, the mission's `repo` and the turn's `source_session`. The answer is
all or nothing: a single malformed entry drops the whole answer and nothing is written.
`learning.done.<mission id>` records a completed extraction, so a rerun skips the turn. A dropped
answer is not recorded, so the next run may try again.

The second path is deterministic. Rejected missions from the last 30 days are grouped by their
normalised review reasons (bullet lists first, otherwise the first sentence). A group of two or more
writes one convention note named `Review blockers in <repo>`, links the missions and records their
ids in the store so a rerun writes nothing. `conventions_for` condenses those notes newest first and
caps them at 1500 characters for a future implementer prompt.

The model turn is injected (`lessons_with`), so the write path, the skip rule and the retry after a
dropped answer are unit tested without running Hermes. The live check (`tests/live/live_learning.rs`)
is ignored by default and runs only under the live-machine lock when the owner has allowed Hermes
use.

## Memory quality

`memory_quality.rs` audits the vault without deleting anything. A note is stale when it names a
backticked path (`src/`, `src-tauri/` or `docs/`, with an optional `:line`) that does not exist in
the repository checkout, or a backticked function (`name()` or `module::name`) that
`git grep -w` cannot find. A folder that is not a git checkout returns "unknown" and the note is
left alone. Contradiction candidates are two active notes of the same normalised topic and type
(`convention` or `fact`) whose bodies differ and carry a cheap opposition signal (one says "never"
where the other says "always", or the numbers disagree). One short Hermes turn answers a single
strict JSON object per pair, `{"verdict":"contradiction"|"compatible","keep":<note>,"reason":...}`;
a malformed answer drops every verdict and nothing is written.

A confirmed stale note or contradiction loser is marked through the existing supersede path:
frontmatter gains `status: superseded`, `superseded_by` and `superseded_reason`, and `updated`
moves. A note edited in the last seven days is reported only and never changed. The report is
stored in `studio.db` under `memory_quality.last_run` on a real run, so the panel and the weekly
job agree. The turn is injected (`run_with`), so every write path is unit tested offline.

The audit runs on demand from the Brain Quality panel and, loading every note in the index
(`memory_index::notes_all`) rather than only the newest 500 the Memory tab shows, covers the whole
vault headlessly:
`agentos-studio.exe --memory-quality --vault <vault>` (add `--dry-run` to print changes without
writing). The Studio schedule is the kv setting `memory.quality.schedule` (off by default,
`weekly` an option): the scheduler pass next to the digest checks `scheduled_tick`, and when a week
has passed since `memory.quality.last_scheduled` it runs the same `run(v, false)` engine, marks the
scheduled time before running so a failing pass waits for the next period, and records the report
under `memory_quality.last_run`. The digest carries one Memory line from the last report when one
exists. The Quality panel toggles the Studio weekly setting beside the Hermes option: "Schedule
weekly check" writes `agentos-memory-quality.py` under the Hermes scripts
folder and creates `0 6 * * 1 --name agentos-memory-quality --no-agent --script
agentos-memory-quality.py` behind the `hermes.cron.change` permission; the job names the script by
file name alone, because Hermes resolves it inside the profile's scripts folder and rejects an
absolute path. The live check (`tests/live/live_memory_quality.rs`) is ignored by default.

## Skills from success

`skill_proposals.rs` reads approved missions (status `done`, verdict `approve`) and groups them by
role and by a task class: a normalised verb plus object from the goal ("Add the learning loop"
becomes `add learning loop`). Three missions in one group produce a proposal. The draft is a
`SKILL.md` whose frontmatter has the name and a description under 60 characters that starts with
"Use when", followed by steps taken from the memory ledger's tool sequence for those missions (or a
short generic sequence when the ledger is empty), pitfalls, and the missions as evidence. Nothing
is searched, installed or written until the owner acts.

Approve runs one short Hermes turn on the default profile, or on a named profile, and asks it to
create the skill from the draft with its skill creation tool; `hermes skills install` cannot take a
local file. Success is confirmed by scanning the profile's skills folder for the name, so a turn
that answers without creating the skill is an error. The action is gated by `hermes.skills.create`,
which defaults to ask. Dismiss writes `skills.dismissed.<hash>` through `store::kv_set`, and the
hash is a stable function of the role and the task class, so the group is not proposed again. The
turn is injected (`approve_with`), so the prompt and the confirmation rule are unit tested offline;
the live check (`tests/live/live_skill_proposals.rs`) is ignored by default.

## Provenance

`provenance.rs` answers "why is this line here?" from git and the mission store. A mission merge
appends a trailer block to its commit message: `Mission: M-012`, `Agent: claude-code`,
`Model: <model>`, `Reviewer: <agent>`, and `Cost: $0.42` for metered work, `Cost: flat` for a
subscription or `Cost: $0.00` for a local model. `Goal:` waits for Phase D, when goals become an
entity. `trailers` renders the block and `parse_trailers` reads it back; unknown keys and prose are
ignored and the last occurrence wins.

`why(repo, file, line)` resolves a local checkout (an absolute folder, a project slug, or an
`owner/name` whose clone is a known project), runs `git blame --porcelain -L line,line`, and reads
the blamed commit's message. A commit that names a mission is resolved from the store. Otherwise the
merged pull request whose merge commit or head is that sha is found with `gh pr list --search <sha>
--state merged` and mapped to a mission by `pr_url`. A line that only exists in the working tree
blames to an all-zero id and is reported as "not committed yet". A lookup that cannot run (no `gh`,
no GitHub remote, offline) becomes a note on the answer instead of an error, because the commit and
its trailers are still the useful part. Paths must be relative and stay inside the checkout.

The backend half is pure enough for unit tests through injected blame, message and pull-request
seams; the live check (`tests/live/live_provenance.rs`) runs a real `git blame` on a temporary repository
under the live-machine lock and needs no Hermes turn. Brain shows the form, and the GitHub diff view
blames any new line with a hover `why` action against the local clone. The merge hook appends the
same trailers to the commit: `review_agent::merge` builds the pull request title and body, adds
`provenance::trailers`, and merges with `github::pr_merge_with`, so a mission merged by Studio
resolves to its mission without the PR mapping fallback. The squash subject keeps GitHub's `(#n)`
form, and a pull request whose title or body cannot be read is not merged, because the trailers are
the merge record.

## Evaluation harness

`eval.rs` answers "would another agent have done this better?" for a finished mission. It reads the
mission's pull request with `gh pr view --json baseRefOid,url`, checks that the base commit exists
locally (fetching if not), and creates a detached worktree under `.worktrees/` from that commit. The
chosen agent (`claude-code` or `hermes`, optionally with a model) gets one turn with the mission's
goal and acceptance criteria and the instruction to make the change in place and stop. The replay is
not a mission: Claude Code gets `--permission-mode acceptEdits` and no shell allowlist, so it cannot
push or call `gh`, and the Hermes turn runs with `--ignore-rules` so the repository's constitution
does not send it to open a pull request. The worktree is detached and removed by a guard on every
path out, including errors.

The replay's diff is collected after `git add -A`, so new files count, and the repository's own test
command runs next: `npm test` when package.json carries a real script, otherwise `cargo test`,
`go test ./...`, or pytest when a Python project marker exists. A JavaScript worktree gets one quiet
`npm install` first. The score is 50 for passing tests (0 failing, 25 when the repository has no test
command) plus 50 for a reviewer approval. The reviewer prompt and answer parser are
`review_agent::prompt` (which fits the diff per file with `review_agent::fit_diff`, as a real review
does) and `review_agent::parse_verdict`, but never `review_agent::review`: that
function takes a mission id and would move a real mission's status. The reviewer is the other agent
(`hermes` when the replay ran on Claude Code, `claude-code` otherwise), with the reviewer profile
from `hermes_surfaces` for Hermes.

Each replay writes one note to `03_Memory/evals/<date>-<mission>-<agent>-<model>.md` through
`vault::Doc`, so the frontmatter is YAML that reads back with the same parser: mission, agent, model,
reviewer, score, original score, verdict, tests, cost, duration, base commit, comparison. The
original score comes from the same rubric applied to the mission's `hermes verify` record and
`review_verdict`. Claude Code cost is counted as flat (the subscription), Hermes cost from
`usage::metered_cost` over both session ids. The Brain view has an Evaluations panel that lists the
notes and starts a replay behind the `eval.run` permission (default ask). The memory index skips
`03_Memory/evals`, so run records never mix with memory notes.

The router rule from the brief is in `router.rs`: a model may become the default only when at least
three of its own eval notes scored better than the mission they replayed. Level or losing replays do
not count, and the shadow log records the decline when the evidence is short. The live check
(`tests/live/live_eval.rs`) is ignored by default: it replays one finished sandbox mission, asserts one
note was written, and asserts no worktree, no local branch and no routing change remain.

## Context ledger (`context_ledger.rs`)

`context_ledger.rs` records what each agent session kept and dropped when its context was compacted,
without replacing Hermes' or Claude Code's own compaction. Migration 11 adds the append-only
`context_events` table to `studio.db`. `scan` reads Hermes' `state.db` (`_compressed_summary = 1`
and preceding `compacted = 1` rows) in read-only URI mode and walks `~/.claude/projects/*/*.jsonl`
for `compact_boundary` markers, writes an immutable 13-section Markdown note under
`03_Memory/context/<agent>-<session tail>-<first>-<last>.md` when absent, and records the row once.

Each note maps the runtime's summary into the fixed 13-section schema (`Goal`, `Constraints`,
`Key knowledge`, `Artifact trail`, `File state`, `Recent actions`, `Task state`, `Open tasks`,
`Next step`, `Decisions`, `Running jobs`, `User preferences`, `Security constraints`) and anchors
the dropped range with deterministically extracted file paths, modified files, symbols, decision
lines, and masked tool outputs (`mask_tool_output` preserves the first line, exit codes, file paths
and error lines). Every note body and the focus hint pass through `constitution_gate::redact`
before hashing and writing, so a token echoed by a tool or pasted into chat is replaced with
`[redacted: <kind>]` and never reaches the vault. `rerun` writes a sibling `-focus-<timestamp>.md` note from the original message
range with a user focus hint while leaving the original note and transcript untouched. `search`
combines vault FTS5 recall with read-only queries against Hermes' `messages_fts`. When a mission
starts in a worktree, `write_worktree_context` writes `.agentos/context/<mission>.md`, adds
`/.agentos/context/` to `<git-common-dir>/info/exclude` (git reads exclude rules only from the
common dir, so the line covers the primary checkout and every linked worktree), and fails unless
`git check-ignore` confirms the file is ignored. The mission brief tells the worker to read the
file first and update its Decisions, Next step and Open questions before finishing.
`evaluate` scores four probes (facts, artifacts, continuation, decisions) comparing each runtime's
baseline against Studio's anchored summary across real compactions and 60-percent session replays.

## Canary probes (S1)

`src-tauri/src/canary.rs` probes each flat-rate route in `quota_grid::routes()` every 30 minutes
from `automation::step` using `hermes -z --provider <p> --model <m> -t "" --usage-file <tmp>`
with a 60-second timeout, deleting the probe session afterwards. Because Hermes can silently
fall back to another model and still exit 0, `classify` checks the `--usage-file` model against
the requested model and treats any mismatch as a failure. Two consecutive failures close the
route in `quota_grid::lanes`, one success reopens it, and provider-side failures trigger
`provider_health::auto_heal_one_in` immediately outside the normal 15-minute cooldown.

## Self-built fallback chain, troubleshooter and fleet report (S3 to S5)

- `src-tauri/src/fallback_chain.rs`: builds Hermes `fallback_providers` from canary-healthy lanes
  (flat-rate first, demoting lanes that produced malformed tool calls or empty replies) and
  applies changes via `hermes config set fallback_providers` / `hermes fallback clear`. Surfaced
  in `QuotaGridCard.tsx` with a Sync fallback action.
- `src-tauri/src/troubleshooter.rs`: when deterministic rules find no fix, starts a read-only
  Hermes session on a healthy lane with recent logs, `hermes doctor`, `hermes auth status`, and
  kanban diagnostics; executes only allow-listed repair commands (`hermes auth refresh`,
  `hermes auth reset`, `hermes plugins enable`, `hermes kanban reclaim`, `hermes kanban dispatch`)
  and escalates anything else.
- `src-tauri/src/fleet_report.rs`: sends one morning digest after 07:00 local time via
  `hermes_surfaces::send` summarizing open/closed lanes, repairs, stalled missions (6h+), and
  active/completed repositories.

## Fleet doctor (S2)

`src-tauri/src/fleet_doctor.rs` runs on every `automation::step` pass and on demand from the
Today screen (`fleet_doctor_run_now`):

- Runs bounded Hermes kanban diagnostics and links findings to recorded `kanban:` mission IDs.
  A blocked mission whose recorded failure is a model or provider failure becomes a
  `retry_mission` request; every other finding stays an advisory. Hermes diagnostics may
  initialize, migrate or repair its own board database.
- Recovery runs only through `automation::recover_blocked`: the fleet must not be paused, the
  mission must still be blocked, the failure must still classify as a model or provider failure,
  and automations, budgets, the goal hold, the lane deferral and the `MODEL_RETRIES` budget all
  keep their veto. Routes and provider settings are never edited, no reclaim is requested and no
  worktree is archived. `fleet_doctor::recover` re-reads the mission and refuses a changed link.
- Computes 6-hour stalled mission verdicts (`waiting_on`, `action_taken`, `action_needed`) and
  opted-in registered Git repositories with no goal started within 1 hour, surfaced in `Today.tsx`.
  Ordinary project folders are excluded. Failed registry, configuration, state or mission reads
  produce an incomplete report and suppress idle inferences rather than imply healthy state.
- Diagnostics have a 30-second timeout; local Git reads share a 15-second deadline with lazy
  fetching disabled. The manual desktop command runs on a blocking worker, not the UI thread.
- Isolated live diagnostic acceptance (`live_fleet_doctor`) is still open; see
  [`SELF-HEALING.md`](SELF-HEALING.md).
