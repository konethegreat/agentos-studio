# Automations: missions, roles and the review gate

The goal is hands off engineering across many repositories: work that starts itself, is done by a
team with distinct roles, is reviewed by a second agent before anything merges, and reports back
through the vault and Notion.

This document is the contract. It describes what a mission is, who does what, what stops a bad
merge, and what costs money.

## Cost model, stated first

Three providers are in play and they are not equal:

| Provider | Cost | Role in the fleet |
|---|---|---|
| Claude subscription | Flat, already paid | Default implementer and reviewer. Free at the margin, so it carries the volume. |
| Antigravity subscription (Argon) | Flat, already paid | Second opinion, refactors, large-context reading. |
| OpenRouter API | Metered, has a ceiling | Only when a task needs a specific model, and always inside a per-mission budget. |

Concurrency on the two subscriptions is not a cost problem, which is why the fleet can run several
missions at once. OpenRouter is the only meter, so it is the only provider that needs a hard stop.

## Objects

**Mission.** A durable unit of work, not a chat.

```
id, repo, goal, acceptance, role, status, provider, model,
budget_usd, spent_usd, task_id, reviewer, review_verdict, review_note,
created_at, updated_at
```

Status machine:

```
queued -> running -> review -> done
                 \-> blocked -> queued   (rework with the reviewer note)
                        \-> failed      (budget or repeated failure, human needed)
```

A mission is the only thing that can authorise a merge. A chat never can.

**Role.** A prompt template plus a permission set plus a model preference.

| Role | Does | May merge | Default provider |
|---|---|---|---|
| planner | Break a goal into tasks, write acceptance criteria | no | subscription |
| implementer | Change code, run tests, open a PR | no | subscription |
| reviewer | Read the diff and the tests, approve or reject | no | the other subscription |
| gatekeeper | Merge only an approved mission with green CI | yes, only with verdict approve | none, it is a policy check |
| memory | Turn an outcome into a decision, convention or gotcha | no | subscription |

**Review gate.** The reviewer is a different agent from the implementer, on a different provider
where possible. It reads the diff, the test output and the mission acceptance criteria, and returns
`approve` or `reject` with a note. The prompt carries up to 60,000 characters of diff, and every
reviewer reads it from a file or stdin (Hermes `--query-file`, `claude -p` on stdin, `agy` input),
so no command line limit applies. A larger
diff is fitted per file (`review_agent::fit_diff`), never cut at the tail: code, configuration and
tests come first, Markdown and other docs next, lockfiles last; every file keeps its header and
first lines, and the largest files are clipped at a line boundary with a marker. A note after the
diff then lists every changed file with its added and deleted lines, marks the clipped ones, and
tells the reviewer not to reject only because a file was clipped. Before this, a 12,000-character
tail cut hid small code files sorted after a large docs file, and the reviewer rejected correct
work as "missing" them. Before the diff the prompt carries a file-level stat (one line per changed
file with added and deleted counts), and when CI has failing checks it includes the last lines of
each failing run's log, bounded to 1,500 characters per run and 4,000 in total, so the reviewer
sees the failure instead of only the check name. Auto-merge is allowed only when all of these hold:

1. mission status is `review`,
2. the review verdict is `approve`,
3. the reviewer is not the implementer,
4. CI is green on the PR head,
5. the spend is inside the mission budget,
6. the repository is on the auto-merge allow list,
7. `hermes verify` did not fail on the mission's work (a repository with no build or test recipe
   passes this check, and so does a verify that could not run, since CI still has to be green).

Any one failing means the PR waits for a human. That is the whole safety story and it is
deliberately boring.

**Screenshot QA.** A mission of kind `design_qa` (the Screenshot QA checkbox when queueing) also
runs a browser layout audit before the reviewer turn and adds its report to the prompt. The audit
reads `.agentos/qa.json` from the repository, starts the optional dev server command, drives the
system Chrome or Edge headless over the Chrome DevTools Protocol (no npm dependency; Node only),
visits every route at every viewport, measures horizontal overflow, clipped text and overlapping
controls, saves a screenshot per route and viewport, and writes `report.md`. The findings are
evidence for the reviewer, not an automatic reject. A repository without `.agentos/qa.json` gets a
short report saying the audit was not configured. The audit runs with the unattended environment
allowlist (no inherited tokens or API keys) and a 300 second limit; its script, screenshots and
report stay under `%APPDATA%\agentos-studio\qa\<mission-id>\`.

```json
{
  "url": "http://127.0.0.1:5173",
  "command": "npm run dev -- --port 5173",
  "routes": ["/", "/goals"],
  "viewports": [
    {"name": "desktop", "width": 1440, "height": 900},
    {"name": "mobile", "width": 390, "height": 844}
  ],
  "readyTimeoutMs": 90000,
  "settleMs": 350
}
```

`url` is required; `command` is optional when the app is already running, and `routes` and
`viewports` default to `/` and desktop plus mobile.

## Execution

- **Scheduler:** a tick every minute reads due missions and enqueues them, respecting a global
  concurrency cap and a per-repository cap of one running mission. With Automations off and no
  goal running or verifying, the scheduler skips the tick and the orchestrator pass (the bus
  rules still run); Today's Orchestrator card shows "Idle: scheduler not ticking" with that reason
  instead of reporting a running fleet.
- **Event-driven bus.** With Automations on, the vault watcher reacts to every change under
  `02_Agent_Bus/`: within a few seconds it claims and starts each Pending task assigned to an
  installed headless agent (Hermes, Claude Code, Antigravity) that names a `Worktree:` of its own
  (every mission and handoff does), and it runs the scheduler tick so completed work moves to
  review. A task with only a `Repository:` line stays Pending: nobody watches a worker the watcher
  starts, and an unattended worker never runs in a shared checkout. Queue it as a mission, or use
  Run now in the Bus view while you watch it. Bursts of events become one pass (a 3 second gap, and an event
  during a pass reruns it afterwards). A task the watcher could not start is not retried from
  events in that session, because its failure note is itself an event; stuck detection covers it.
  The minute tick stays as the safety net, and passes never overlap (one tick at a time).
- **Hermes missions run on Hermes' kanban board.** Hermes owns execution: Dispatch runs
  `hermes kanban --board agentos-studio create` with the goal and acceptance criteria, the repository
  folder as the workspace (`dir:`), the implementer profile from MCP and Providers > Hermes, the
  mission's pinned model (set at creation, because the dispatcher claims a task within seconds) and
  the mission time cap (`--max-runtime`). The dispatcher inside the Hermes gateway runs the worker,
  so a mission keeps going with Studio closed. When the worker asks for review, kanban runs its own
  review pass and marks the task done; Studio treats that as "work finished", never as approval.
  The scheduler then records the metered spend of every Hermes session the task used, runs
  `hermes verify --json --skip-start` on the mission's work, and moves the mission to Studio review.
  That is the task's worktree, or, when Hermes already removed it, a fresh detached worktree of the
  pull request's head under Studio's data folder, deleted afterwards. It never runs in your own
  checkout, which holds whatever branch you have open; with no worktree and no pull request the
  result says "not run" and the reviewer is told why.
  A rejection queues the mission again and the next attempt is a new kanban task that carries the
  reviewer's note. The repository must be a Hermes project: a mission never runs in the home folder.
- **Parallel missions in one repository:** with "Hermes missions per repository" above 1, each
  Hermes mission gets its own git worktree (`--workspace worktree --project <repo>`, so
  `<repo>/.worktrees/<task>` on branch `<repo>/<task>-...`) and `hermes verify` runs in that
  worktree. Missions for other agents get a Studio worktree (below).
- **Claude Code, Antigravity and Qoder missions** keep the Agent Bus: a bus task completion with a
  summary and a PR URL moves them to review. Every bus task a mission writes carries a
  `Repository: <project folder>` line and the context files that exist (`03_Memory/SYSTEM_CONTEXT.md`
  and the repository's `README.md`, `CLAUDE.md`, `AGENTS.md`). A mission whose repository is not a
  known project with a folder does not start, and no worker ever runs in the home folder: a task
  with no `Repository:` line gets no worker, and the reviewer refuses a repository it cannot find.
- **Worktrees for every bus mission.** Each attempt gets `<repo>/.worktrees/<mission>-<attempt>` on
  branch `agentos/<mission>-<attempt>`, cut from the remote default branch. `.worktrees/` is added
  to the repository's local `.git/info/exclude`, so no tracked file changes. The task carries
  `Worktree:` and `Branch:` lines, the worker runs there, and the worktree is removed when the
  mission is done or failed (the branch stays, it is the pull request).
- **A worker cannot finish without delivery.** The task brief tells a headless worker to commit and
  push even when `gh pr create` fails. When a mission worker exits without calling `complete_task`,
  `bus::close_after_worker_exit` reads its branch (`pr_recovery::classify`): commits ahead of the
  base are pushed and opened as a pull request by Studio, and only then is the task completed; a
  branch with uncommitted edits or no changes at all leaves the task open for the stuck retry, with
  the denied command from the output tail in the note. Read-only introspection stays allowed
  (`rg`, `gh search`, `gh api repos/*/readme`), because one denied command ends a headless run.
  The worker prompt carries the head and tail of a long task body (12,000 characters) rather than
  its whole activity history, and a log past 5 MB rotates to `<task>.log.1` before the next run.
- **A mission that ends closes its bus task.** Blocking, failing, pausing, stopping, cancelling,
  rejecting or reopening a mission closes the task it was working on: delivered work goes to
  `Completed/`, a stopped or replaced attempt goes to `Cancelled/` with the reason. Every new
  attempt gets a new task, so the old one never stays open. The scheduler also reconciles once at
  start-up: every `In_Progress/` task that names a mission is checked, a task tracked by a running
  mission stays, an old attempt is cancelled, and a task whose mission ended is closed (done to
  `Completed/`, everything else to `Cancelled/`). Tasks with no mission line are ordinary bus work
  and are left alone. Without this, agents kept claiming work whose mission had failed or been
  approved days earlier.
- **Workers inherit nothing.** Every headless worker starts with a cleared environment rebuilt
  from the allowlist on the Safety card (PATH as Studio's own search path, temp and profile
  folders, Windows basics), plus `AGENTOS_VAULT`, `AGENTOS_REPO` (the task's project, which scopes
  the hub's per-repo tool policy) and, for every start nobody watches, `AGENTOS_UNATTENDED=1`.
  API keys and tokens the app holds or reads never reach an agent: each CLI signs in through its
  own config (`claude`, `hermes`, `agy`, `gh`). An unattended start is refused with the reason when
  the task has no worktree or names one that no longer exists.
- **Workers start themselves.** `missions::start` (the board button and the scheduler alike) starts
  a headless worker as soon as the bus task exists, for every agent whose CLI is installed:
  - Claude Code: `claude -p` with `--permission-mode acceptEdits` and the repository's tool
    allowlist (see `ROUTING.md`).
  - Antigravity: `agy --input-format stream-json --output-format stream-json --mode accept-edits
    --settings <file>`, one turn on stdin, with the same allowlist written as Antigravity rules
    (`mcp(agentos-hub/*)`, `command(regex:git .*)`, ...).
  - Qoder: `qodercli -p --output-format stream-json --permission-mode accept_edits
    --no-session-persistence --allowed-tools <comma-separated list>`, prompt on stdin, the same
    allowlist with bare `mcp__<server>` expanded to `mcp__<server>__*`. The binary is `qodercli`,
    then `qoder`, or the path in `QODER_CLI_BIN`. Optional `--model` and `--reasoning-effort` are
    supported by the argument builder.
  - None of them ever runs with `--dangerously-skip-permissions`, `--yolo` or a bypass permission mode.
- **Agents whose CLI is missing.** Qoder runs headless only when `qodercli` is installed, and
  Antigravity only when `agy` is installed. Their
  missions are offered to them first. If the task is still unclaimed after the pickup wait
  (Missions > Pickup wait, default 30 minutes, kv `missions.ide_wait_minutes`), the tick
  reassigns it to the best installed headless agent (Claude Code, then Antigravity, then Hermes),
  claims the task for it, writes the reason on the task and in kv `mission.note.<id>`, and starts
  its worker. With no headless agent installed the mission is blocked with the reason, never left
  running with nobody on it.
- **Stuck detection.** Every running mission has a heartbeat, checked on each tick:
  - Hermes: the newest task, run, event or comment time in `hermes kanban show --json` (which has
    no `last_heartbeat_at` field), and the last message of each worker session in `state.db`.
  - Headless bus workers: the process is alive in this app session, and the worker log, task file
    or worktree changed.
  - An IDE agent that claimed its task: the task file or any file in the worktree changed.
  No heartbeat for 15 minutes (2 minutes when the worker process is gone) means one automatic
  retry: `hermes kanban reclaim` for a running Hermes task, a dispatcher pass for one nobody picked
  up, a restarted worker for Claude Code and Antigravity, and a headless agent for an IDE agent
  that went quiet. Quiet again after the retry, the mission is blocked with the reason (for a
  Hermes task nobody ever picked up, the reason says to check that the Hermes gateway is running).
  The retry count is kept per attempt (kv `mission.retries.<id>`) and cleared when the mission
  starts again or reaches review.
- **Parallel missions per repository** applies to every agent now that every mission has its own
  worktree: with the setting at 1 a mission runs alone in its repository, above 1 up to that many
  share it.
- **Queue order and dead queues.** Queued missions start oldest first, so a steady stream of new
  work in one repository cannot starve the mission that has waited longest for that repository's
  slot. A queued mission whose goal is `failed` or `done` can never start, so the tick stops it with
  its goal (`failed`, reason in `review_note`) instead of leaving it in the queue. A mission whose
  start is refused three times in a row writes one `mission.start_failed` row to the report feed;
  later refusals stay silent and a start that works clears the count.
- **The orchestrator runs after every tick.** `orchestrator::pass` leaves decisions to the owner:
  `budget`, `merge`, `done_check`, `plan_failed` and `second_reject` escalations stay open until the
  owner answers or the deadline takes the safe answer, so the orchestrator never auto-stops a goal,
  auto-skips a merge or fails a goal on its own. It answers only routine recoveries: a `stuck`
  escalation is answered `retry` while another headless executor is usable, and the mission moves to
  that executor with its retry and no-PR counters cleared, so work that keeps failing the same way
  on one agent does not cycle on it; after two orchestrator answers the question is left open. A
  non-production `destructive` question gets its safe answer; one whose question matches an owner
  pattern (production, credentials, an API key, a secret, payments, billing, an invoice) is left for
  the owner. Escalations under a goal that is not running or verifying are left alone, a paused
  mission is never restarted, and a paused fleet answers nothing. `needs_you` lists the ids of every
  open escalation so Goals and Today can show the exact question. The pass also routes a queued
  mission whose goal names UI work to
  Antigravity and CLI, cron, vault, Notion or cross-repository work to Hermes (anything else stays
  with the quota-aware router), and unsticks a running mission that never got a task id: retry once,
  then block with the reason. Every step writes a report row, which is what the Reports view
  reads. Once an hour the pass also runs the archive sweep (`auto_archive`), which archives
  repository chats idle past the configured window and keeps the newest few visible per repository,
  leaving pinned, hand-filed, running-mission and unfiled chats alone (docs/CHAT.md). The same pass
  prunes the store: reports past 2,000 rows, then `retention::prune` drops
  audit rows and answered escalations older than 30 days and agent, context and memory-ledger rows
  older than 90, so the store stays flat as the fleet runs.
- **Budgets** count only metered providers: the spend is read from Hermes usage data in `state.db`
  (worker sessions and Hermes reviewer sessions); subscriptions count zero. A Hermes mission whose
  metered spend passes its budget is blocked.
- **Time caps:** a per-task cap for Hermes missions (`--max-runtime`), and Hermes' own
  `agent.run_budget_seconds` for every Hermes run, set with `hermes config set`.
- **Review:** a second session, different provider, prompts for a verdict as JSON.
- **Keep awake:** while any mission is running, the app holds a Windows execution-state request so
  the machine does not sleep, and releases it when the queue drains.
- **Memory:** every finished mission calls `remember` with an `episode`, and a decision when the
  mission changed architecture. The ledger records what it read and wrote like any chat turn.

## Notion and Obsidian

- Each goal has a vault note (`01_Projects/Goals/<id>.md`) and a folder beside it with a note per
  mission and per decision and a JSON Canvas mission graph (`GOALS.md`, Obsidian views). Standalone
  missions have no note of their own; they are listed on the Notion missions page.
- Publish writes the decision summary, the latest digest, task status, missions, fleet, goals, the
  fleet doctor verdict and the memory quality summary
  pages. Three things come back from Notion, each narrow: the Inbox database, proposals and cancels
  on the missions board, and proposals and Decision answers on the goals board (`NOTION.md`).
  Everything else Notion shows is owned by Studio and overwritten on the next sync.

## What must exist before a mission can merge anything

Per-tool permissions and an audit log already exist per action and per MCP tool. Since Phase G
the gatekeeper also runs the constitution gate on the pull request's added lines (dashes,
placeholder tags, hidden Unicode, credentials, docs changed with code, removed tests without
replacements, an added-line cap from kv `gate.max_added_lines`, default 1500, unless the mission
was created as a refactor, and hard-coded hex colors outside token definitions when the repository
has a `DESIGN.md` at its root) before the reviewer and again before the merge, so the laws are checks
rather than requests. Law 3 says the same thing
to the agents: inside a mission they open the pull request and stop, and only Studio merges.
Secrets move to the OS keychain before any unattended run, because a scheduled job must not read
API keys from a plain file. Signed builds and an updater matter less for correctness, more for
trust.

## Build order

1. **v0.5.0 (shipped):** mission store and status machine, role definitions, the review gate with
   its five conditions, and the Missions board.
2. **v0.5.1 (shipped):** the scheduler tick, keep-awake, concurrency caps, and automatic advance
   from bus completion to review. The scheduler never approves: it only moves work to the reviewer.
3. **v0.5.2 (shipped):** the reviewer as a real second session with a structured verdict, and the
   gatekeeper merge path.
4. **v0.6.0:** the model layer and per-session provider pins, so roles can name a model.
5. **v0.7.0:** per-tool permissions, keychain, signed builds, updater.
6. **v0.8.0:** the deterministic router, once missions have produced scorecards to learn from.
