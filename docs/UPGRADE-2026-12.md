# Update, Antigravity, model routing and Qoder upgrade (2026-12)

Owner request after the autonomy and memory overhaul: make the update mechanism coherent and
visible (especially Hermes and plugins), show how much Antigravity usage is left, let Studio pick
the best model for a task on its own, and start connecting Qoder as a working agent. Each section
opens with what the 2026-12-20 research found in this codebase, then lists phases as numbered
items. One branch and one pull request per numbered item, tests with `-j 2`, docs updated in the
same pull request.

## Research findings

| Area | What the code does today | Gap |
|---|---|---|
| Updates | `updates.rs` checks hermes, claude-code, antigravity, qoder, hermes-plugins and studio; `Updates.tsx` and `UpdateCenter.tsx` show cards; a second, dead `tauri-plugin-updater` path (`studio_update_check`) is still registered | Two parallel systems; no job registry or lock; auto-apply silently runs `hermes update --yes` (which restarts the gateway) with no visible record; plugin checks report `current="installed"` and fold wording into a version string; partial plugin failures return `Ok`; a synthetic `"{cur}+"` version for Hermes; Roll back shown where rollback is not implemented; skip error swallowed; `checkedAt` not restored on reload; source build can never self-update so the banner nags forever |
| Antigravity usage | `agents.rs` calls `hermes usage --provider antigravity-subscription-directsdk --json`, which runs the plugin hook with an 8s internal deadline; `agy` cold start takes 9 to 16s, so it timed out in 2 of 6 live runs | `agy usage --json` directly succeeds 4 of 4 times (8.9 to 15.9s) and returns per-group buckets (`gemini-weekly`, `gemini-5h`, `3p-weekly`, `3p-5h`) with `remaining_fraction` and `reset_time`. Worker logs already carry `result.usage` token counts that Studio drops |
| Model selection | Router runs only for Hermes and only when `router.auto` is on; agent `auto` picks the agent but never the model; Antigravity always gets one global model (`agents.antigravity.model`); mission row `model` stays empty on fallback; no per-model outcomes recorded | `agy models` lists 23 IDs across Gemini and Claude families with effort tiers; nothing maps a task class to the best model, and nothing measures which model wins for a role |
| Qoder | Registered agent marked IDE only in `bus.rs`, `ask.rs`, `agents.rs`, `automation.rs`; IDE already has the hub MCP via `~/.qoder/settings.json`; `updates.rs` already tracks `@qoder-ai/qodercli` latest 1.2.1 | Official CLI (`qodercli`) supports headless `-p`, stream-json, tool allowlists, `--model`, `--reasoning-effort` and `qoder mcp` config; not installed on this machine yet |

External notes (2026-12-20): Hermes Agent v1.0.8 (shared projects, faster CLI streaming, queued
webhooks, session search; v1.0.0 "Olympus" shipped 2026-12-08). Nous Research: Gemini 4 pilot for
AI Ultra subscribers through 2027-01-09, Gmail connector, Kling 4.5 via Nous Portal. Local Hermes
runs on the Antigravity subscription provider; Nous Portal is not logged in.

## Phase 1: coherent updates

1.1 **Update job registry.** One in-memory job per product (id, action, state, lines with time and
text, started and finished times) behind a lock, exposed as a command and as `update-job` events.
A second start for the same product is refused while one runs. Acceptance: unit tests on the
registry transitions (queued to running to done or failed, refuse concurrent start, line bounding).

1.2 **Plugin updates per item.** `check_plugins` returns one entry per plugin with its own
current and latest versions and no synthetic `installed` or `a, b` strings; apply returns
`{updated, failed}` and the command result is partial, not success, when any plugin failed.
Acceptance: unit tests on the pure parser and on the result shape.

1.3 **Hermes version and auto-apply visible.** Drop the synthetic `"{cur}+"` Hermes version; read
the real version. Auto-apply writes one record per product to kv `updates.last_auto` and one
exchange log row, and emits an `update-job` event, so an automatic Hermes or plugin update is
never silent. Acceptance: tests on the record shape and the policy decision.

1.4 **Updates screen fixes.** Restore `checkedAt` from the last report, surface skip errors, show
Roll back only for products that implement it, and show a plain note on a source build that it
updates by rebuilding instead of a banner it can never clear. Acceptance: frontend build plus a
check of the component logic.

1.5 **Retire the dead plugin-updater path.** Remove the unused `tauri-plugin-updater` registration
and `studio_update_check` command (and its dependency) once nothing calls it. Acceptance: build and
frontend type check clean.

## Phase 2: Antigravity usage

2.1 **Direct `agy usage` probe.** New `antigravity_usage` module runs `agy usage --json` with a
30 second timeout in a temporary folder and parses `command.data.groups[].buckets[]` into quota
windows (label, used percent, reset time). `agents.rs` uses it for Antigravity quota before
falling back to Hermes. Acceptance: parser test on a captured fixture, timeout test.

2.2 **Usage panel on the Agent card.** Fleet > Agents shows each Antigravity window (Gemini
weekly, Gemini 5h, Claude/GPT weekly, 5h) with remaining percent and reset time; "Read quota
again" refreshes. Acceptance: `npm run build` and a manual check of the card.

2.3 **Per-mission token usage.** Parse `result.usage` from the `agy` stream-json worker output and
store input, output, thinking, cache-read and total tokens per mission (kv `mission.usage.<id>`),
shown on the mission row and timeline. Acceptance: unit test on the parser.

## Phase 3: automatic model selection

3.1 **Model catalog.** A module turns `agy models` ids into a catalog (provider family, tier,
effort) with a static strength hint per family and tier; pure and tested. Acceptance: catalog
tests on the live id list.

3.2 **Deterministic `choose_model`.** Given an agent, role, task text, live model list, quota
headroom and recorded per-model outcomes, choose the best model and return the reason. No model
call to choose a model. Acceptance: tests for preference order, low quota window avoiding the
exhausted family, and evidence threshold.

3.3 **Mission start hook and persistence.** When a mission starts with no explicit model, Studio
picks one, passes it to `agy --model`, stores it in `missions.model`, and records source and
reason in kv `mission.model.<id>`. Explicit user choice always wins. Acceptance: isolated store
tests with fake rows.

3.4 **Per-model outcomes.** When a mission settles, record the verdict against agent and model
(kv scorecard per model) so 3.2 has measured prior per model as well as per agent. Acceptance:
test that a merged mission scores and a rejected one scores down.

3.5 **Model UI.** Missions view lists live Antigravity models with an Auto (best) default and
shows the resolved model and reason on the card; Agents view relabels the global model as the
fallback default. Acceptance: frontend build.

## Phase 4: Qoder as a working agent

4.1 **Headless Qoder runner.** `bus.rs` recognises `qodercli` (or `QODER_CLI_BIN`), builds args
with `-p`, stream-json output, explicit tool allowlist and optional model or reasoning effort, and
never passes `--yolo`. Acceptance: pure arg and detection tests.

4.2 **Ask support.** `ask_agent` accepts `qoder` with a read-only allowlist when
`qodercli` is installed (the hub has no `ask_all` tool). Acceptance: unit tests on the refusal when
absent and the prompt rules.

4.3 **Agent card, automation and copy.** Agent card shows the qodercli start command and tools;
the bus watcher starts Qoder tasks headless when the CLI is installed and keeps the IDE wait only
when it is not; frontend copy stops calling Qoder IDE only. Acceptance: tests and build.

4.4 **Machine connection and docs.** Install `@qoder-ai/qodercli`, register the agentos-hub MCP
server in the CLI's config, document login (`qoder login` or `QODER_PERSONAL_ACCESS_TOKEN`, never
stored in the repo) in `docs/QODER.md`, and record the Hermes and Nous notes above. Acceptance:
`qodercli --version` and `qoder mcp list` on this machine; auth left for the owner's browser.

## Status

| Item | State |
|---|---|
| 1.1 Update job registry | shipped (#323) |
| 1.2 Plugin updates per item | shipped (#327) |
| 1.3 Hermes version and auto-apply visible | shipped (#329) |
| 1.4 Updates screen fixes | shipped (#330) |
| 1.5 Retire the dead plugin-updater path | shipped (#324) |
| 2.1 Direct `agy usage` probe | shipped (#325) |
| 2.2 Usage panel on the Agent card | shipped (in main via #325 merge) |
| 2.3 Per-mission token usage | shipped (#331) |
| 3.1 Model catalog | shipped (#332) |
| 3.2 Deterministic `choose_model` | shipped (#333) |
| 3.3 Mission start hook and persistence | shipped (#334) |
| 3.4 Per-model outcomes | shipped (#335) |
| 3.5 Model UI | shipped (#337) |
| 4.1 Headless Qoder runner | shipped (#336) |
| 4.2 Ask support | shipped (#338) |
| 4.3 Agent card, automation and copy | shipped (#339) |
| 4.4 Machine connection and docs | shipped (this PR) |
