# Autonomy and memory overhaul (2026-12)

Research from 2026 (agent orchestration, verification, structured memory) compared against this
codebase, with the gaps the 2026-12-17 health check confirmed in live runs. Guiding rule: keep
Obsidian and Notion as the system of record and make the flow around them better. No replacement
products, no second scheduler, no new runtime dependency unless it removes more code than it adds.

## Research against the current state

| Theme | What the code already does | What is missing | Decision |
|---|---|---|---|
| Planner | Hermes `kanban decompose` builds the task graph per goal (`planner.rs:227`), records dependencies in kv `mission.after`, replans 3 times then escalates | No judge that reads goal facts and decides continue, pause or done | Build a deterministic supervisor first, LLM judge only when ambiguous (Phase 3.2) |
| Completion | `complete_task` requires In_Progress and a summary (`vault.rs:772`); `close_after_worker_exit` salvages a worker that exited with a branch (`bus.rs:1025`) | A worker that exits without `complete_task` is salvaged silently and never counted; measured agent score uses decided missions only (`agents.rs:330`) | Score missing `complete_task` and show it on the agent card (Phase 1.1) |
| Event triggers | CI failure creates a fix mission (`goal_loop.rs:586`); notices for stalled goals, merge stuck, failures (`notices.rs`) | Notices are read-only; a conflicting PR only backs off the merge retry, never gets a fix mission; a pending task older than a threshold only triggers IDE reassignment | Rules that turn facts into tasks (Phase 1.3 and 3.1) |
| Verification gate | Constitution gate checks added lines for dashes, placeholders, hidden Unicode, credentials and docs (`constitution_gate.rs:267`); reviewer gets the diff, CI names and verify summary | `parse_diff` discards removed lines (`:53`), so deleted tests or weakened assertions pass; no added-line cap; reviewer never sees raw test output | Mechanical anti-gaming checks on removed lines and size (Phase 1.4), evidence in reviewer prompt (Phase 3.3) |
| Memory structure | FTS5 index with bm25 plus recency, link and repo boosts (`memory_index.rs:398`); typed notes (`MemKind`) with `supersedes`; quality tool for stale refs, near duplicates and contradictions (`memory_quality.rs`) | Quality runs only on demand and loads the 500 newest notes (`memory_quality.rs:238`), so on a 1151-note vault it misses more than half; no stats tool; hub tasks have no dependencies (`vault.rs:306`) | Structured memory phase first after reliability: fix coverage, add stats and scheduled consolidation, typed task dependencies (Phase 2) |
| Workflow engines and tracing | Studio's tick is a deterministic rules engine in Rust (`automation.rs:538`) with `studio.db` as store | No per-goal outcome ledger beyond the exchange log | Keep the tick; add a goal outcome line to reports (Phase 3.4). Do not add n8n, Windmill or Langfuse: extra services on an 11.4 GB laptop for data the store already holds |
| Design QA | DESIGN.md tokens; QBot audit proved the screenshot-and-geometry loop works on a live app | Not part of the mission gate | DESIGN.md contract check plus screenshot QA step in review (Phase 4) |

## Phases

Each numbered item is one pull request with its own tests. Land in order inside a phase; phases can
overlap. Every item updates the affected `.md` files.

### Phase 1: verified completion and self-repair

Fixes the failures the health check found on 2026-12-17: workers exiting without `complete_task`,
goals left running with nothing queued, conflicting pull requests with no way out.

1.1 **Score a missing `complete_task`.** When `close_after_worker_exit` salvages a mission (branch
pushed, PR opened, task completed by Studio), record an `incomplete_exit` event in `agent_events`
for that agent and expose the count in `agents` as `salvaged` next to `measured` (`agents.rs`).
Acceptance: isolated-store test proves one salvage records one event and the agent card carries the
count; a worker that called `complete_task` itself records none.

1.2 **Goal reconciliation.** For every running goal on each tick, compute the facts: open missions,
running missions, pending bus tasks, open PRs by state (green, failing, conflicting). A running goal
with zero open missions and zero running missions is either finished (run done checks now, not only
after a mission completion event) or has no way forward. The second case pauses the goal with a
reason stored in kv `goal.reason.<id>` and raises a notice naming the blocking PRs.
Acceptance: tests for both branches with fake rows.

1.3 **Conflict fix mission.** A mission whose pull request is conflicting past the first merge
backoff gets a fix mission on the same branch, the same shape as the CI fix mission in
`goal_loop.rs:586` (failing evidence: conflicting file list from `gh pr view`), capped at one per
mission per hour and two per mission; after the cap the existing `merge_stuck` escalation stands.
Acceptance: test that the second conflict creates one mission, the cap holds.

1.4 **Gate on removed lines and size.** `constitution_gate::parse_diff` keeps removed lines; the
gate rejects a diff that removes test functions or test files and does not add at least as many,
and rejects added-line counts above a settable cap (kv `gate.max_added_lines`, default 1500)
unless the mission was created as a refactor. Acceptance: tests for removed test, removed and
re-added test, oversized diff.

### Phase 2: structured memory

The owner's priority. The vault stays the store; the structure around it gets stricter.

2.1 **Quality tool sees the whole vault.** `memory_quality::load_notes` stops at the 500 newest
notes. Add a full load (paged or unbounded) and use it for quality runs. Run the tool on the vault
in dry-run and record the result in the digest.
Acceptance: test with more than 500 notes proves all are loaded.

2.2 **`memory_stats` hub tool.** Counts by kind, status and category, stale references, near
duplicate groups, superseded notes, last quality run. Listed in the README tool table.
Acceptance: unit test on a temporary vault.

2.3 **Scheduled consolidation.** A Studio setting (`memory.quality.schedule`, off by default, weekly
option) runs the quality pass on the tick when due, records the run, and adds one digest line. Same
engine as the existing command, no cron dependency.
Acceptance: test that a due schedule runs once per period.

2.4 **Task dependencies in the bus.** `delegate_task` gains `depends_on` (list of task ids), stored
in the task note front matter; `fetch_pending_tasks` hides tasks with unfinished dependencies and
returns them in `blocked_by` instead of dropping them; `complete_task` reports which waiting tasks
became ready. Mirrors the planner's `mission.after` for standalone bus tasks.
Acceptance: tests for blocked fetch, unblock on complete, cycle rejection.

2.5 **Recall quality.** Chunk snippets get the matched terms marked; duplicate paragraphs across
notes collapse to the best note; the query expands with vault alias terms from the memory ledger.
No embedding model: it needs a local runtime the laptop's RAM budget does not carry right now.
Acceptance: ranking test on a fixture vault where the newer superseding note wins.

### Phase 3: event-driven autonomy

3.1 **Bus rules pass.** On each tick: a pending task older than kv `bus.stale_hours` (default 24)
assigned to an agent that is not ready is reassigned or flagged in the digest; a running goal with
no open work is handled by 1.2; repeated plan failures already escalate. This is where the Hermes
queue that sat five days gets caught automatically.
Acceptance: tests per rule.

3.2 **Goal supervisor.** Deterministic verdict per running goal each tick: done (checks pass),
continue (open work exists), pause (no open work and checks fail, budget exhausted, round cap).
Record the verdict in kv `goal.verdict.<id>` and show it on the goal. An LLM judge is only asked
when the facts conflict (for example open PR green but nothing running); its answer is advisory.
Acceptance: verdict tests per branch.

3.3 **Reviewer evidence.** The reviewer prompt carries failing check log tails (bounded), not only
check names, and a file-level diff stat. Deterministic gate findings already reject before review.
Acceptance: prompt test asserts the log tail appears when CI fails.

3.4 **Goal outcome line.** Each finished or paused goal writes one note (vault) and one report row:
rounds, missions, merges, rejections, salvaged exits, spend, duration. Feeds `agents` measured
scores and the weekly digest.
Acceptance: test on a finished goal fixture.

### Phase 4: flow around Obsidian, Notion and design

4.1 **Notion mirror additions.** Fleet doctor verdict and memory quality summary reach the Notion
command center on the existing sync path, so the external view matches the vault.
4.2 **DESIGN.md contract check.** Design changes in a repository with DESIGN.md get a token check
(no hard-coded hex outside tokens) as a gate finding.
4.3 **Screenshot QA step.** Optional mission kind that runs the QBot-style audit (routes at two
viewports, overflow, clipped text, overlap) and attaches the report; the reviewer sees the report.
4.4 **Backlog interop.** A2A agent card at the hub is evaluated after Phase 2 lands; the hub keeps
its MCP surface for agents and exposes read-only goal and memory endpoints as the first A2A step.

## Cadence

One branch and one pull request per numbered item, conventional commit, tests run with `-j 2`,
squash merge after self-review, docs updated in the same pull request. Track landed items by
changing their state here from planned to shipped with the PR number.

## Status

| Item | State |
|---|---|
| 1.1 Score a missing `complete_task` | shipped (#302) |
| 1.2 Goal reconciliation | shipped (#303) |
| 1.3 Conflict fix mission | shipped (#304) |
| 1.4 Gate on removed lines and size | shipped (#305) |
| 2.1 Quality tool sees the whole vault | shipped (#306) |
| 2.2 `memory_stats` hub tool | shipped (#307) |
| 2.3 Scheduled consolidation | shipped (#308) |
| 2.4 Task dependencies in the bus | shipped (#309) |
| 2.5 Recall quality | shipped (#310) |
| 3.1 Bus rules pass | shipped (#311) |
| 3.2 Goal supervisor | shipped (#312) |
| 3.3 Reviewer evidence | shipped (#313) |
| 3.4 Goal outcome line | shipped (#314) |
| 4.1 Notion mirror additions | shipped (#316) |
| 4.2 DESIGN.md contract check | shipped (#317) |
| 4.3 Screenshot QA step | shipped (#318) |
| 4.4 Backlog interop | shipped (pending PR) |
