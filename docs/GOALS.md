# Goals: one sentence in, finished work out

Phase D of the 2026-11-08 master brief (release 0.14.0). The owner states an outcome; Studio plans
it into missions, runs them on the right agents, reviews, merges, checks the result and reports,
and asks only when a rule says it must.

## What a goal is

A goal is the owner's outcome plus everything needed to know when it is finished. It lives in
`studio.db` (table `goals`, schema 10), is mirrored as a vault note
(`01_Projects/Goals/G-001.md`) and published as a row in the Notion goals database.

| Field | Meaning |
|---|---|
| outcome | The sentence the owner wrote. |
| repos | The Hermes projects the work happens in (one or more slugs). |
| definition of done | Runnable checks: `command` (exit code 0 in the repository after the merges), `url` (must answer 2xx), `file` (must exist in the repository). |
| budget | Metered dollars for the whole goal. Flat subscriptions never count. 0 means no metered spend. |
| deadline | Optional date; past it the digest marks the goal late. It never stops work by itself. |
| autonomy | `watch`, `ask` (Ask on risk, the default) or `full`. |

Status: `planning`, `awaiting` (a plan waits for approval at Watch), `running`, `verifying`, `done`,
`failed`, `paused`.

Every mission a goal creates carries `missions.goal_id`; missions without one are the standalone
missions Studio has had since 0.5 and behave exactly as before.

## Autonomy levels

| Level | Plan | Missions | Merge |
|---|---|---|---|
| Watch | shown for approval | each waits for a Start click | a click |
| Ask on risk | starts at once | start on their own | on its own when the repository is on the merge allow list, otherwise an escalation |
| Full | starts at once | start on their own | on its own whenever the gate is clear, allow list or not |

A repository's default level is kv `autonomy.repo.<slug>`; a new goal takes the strictest default
of its repositories unless the owner picks one. No level ever skips the gate: the reviewer is a
different agent, CI must be green with checks present, the budget must hold. Full only removes the
allow-list condition.

The global Automations switch keeps governing standalone missions. A goal's missions run when the
goal is running and the fleet is not paused, because creating a goal at Ask on risk or Full is the
owner's instruction to run it. Fleet pause is the one control that stops everything.

## The loop

```text
goal -> planner (hermes kanban decompose) -> missions under the goal
mission -> worker -> review (automatic, other provider) -> merge (gate) -> next mission
all missions done -> definition-of-done checks -> report
```

1. **Planner.** Studio writes the goal as a triage task in a private kanban database
   (`HERMES_KANBAN_DB=<studio>/plans/<goal>.db`) and runs `hermes kanban decompose <task> --json`.
   Hermes asks its auxiliary model for a task graph (2 to 6 tasks, each with a self-contained spec
   and dependencies) and writes it there. The private database is the reason this is safe: the
   gateway's dispatcher only scans boards under `kanban/boards/`, so nothing in a plan can start as
   a Hermes worker outside Studio's missions and gate (verified 2026-11-09: two children created in
   22 s, both left alone). Studio reads the graph with `kanban show --json`, creates one mission per
   task (agent `auto`, so `assign.rs` picks the agent from quota and outcomes), records each
   mission's dependencies in kv `mission.after.<id>`, and deletes the private database.
   `decompose` with `fanout: false` is `specify`, so one call covers both.
2. **Dependencies.** The scheduler only starts a goal mission whose dependencies are `done`.
3. **Automatic review.** A mission entering review is judged by a reviewer on a different provider
   family from the implementer (Claude Code and Hermes on the Claude subscription are one family;
   Antigravity is another). The reviewer gets the diff with a file-level stat, the CI checks,
   bounded tails of failing check logs (1500 characters per failing run, 4000 across the prompt)
   and the `hermes verify` result, the acceptance criteria and the repository's conventions from
   memory. A `design_qa` mission also gets the screenshot QA report from `.agentos/qa.json` (see
   [AGENTS.md](AGENTS.md), Screenshot QA). A diff over
   60,000 characters is fitted per file, code before docs, with a note listing every changed file
   and which were clipped (see [AUTOMATIONS.md](AUTOMATIONS.md), Review gate). Before the
   reviewer runs, the constitution gate judges the lines the pull request adds (dashes,
   placeholder tags, hidden Unicode, credentials, docs changed with code under `src/`, removed
   tests without replacements, the added-line cap, and hard-coded hex colors when the repository
   has a root `DESIGN.md`); any finding sends the mission back to its implementer as a reject from
   `constitution-gate`.
   Only agents that can take work right now are candidates (`agent_limits::usable`). A reviewer
   whose provider revoked its access, or whose plan is spent, is put aside with the reason and the
   next usable agent judges the same round; those do not count as failed reviews. Two real
   failures in a round block the mission with the reason, and the count is kept in the review
   state so a reviewer that cannot run at all is never started again every 10 minutes.
4. **Automatic merge.** When `merge_blockers` is empty, the constitution gate passes on the diff
   as it is at merge time, and the level allows it, Studio squash merges and deletes the branch,
   with the provenance trailers from Phase E. A merge that fails is recorded per mission and
   retried with growing waits (5, 30, 120, 720 then 1440 minutes), so a conflicting pull request
   does not cost a `gh` call on every pass; the board's Merge button always runs at once. While a
   backoff waits, a throttled probe (at most every 15 minutes, kv `mission.mergeprobe.<id>`) still
   checks the pull request: one merged or closed elsewhere settles at once, and a conflict starts
   a fix mission on the same branch with its file list as evidence, at most one an hour and two per
   mission (kv `conflict.fix.<id>`). A fix mission in flight holds the retry; when it finishes, the
   merge is retried once right away (`mission.conflict.retry.<id>`), and after the cap the merge
   attempt fails again and the `merge_stuck` notice stands.
5. **Self-healing.** A failing check on a mission's pull request is rerun once. Passing on the
   rerun makes it a flaky test: a gotcha note, a digest line, no retry loop. Failing again creates a
   fix mission on the same branch with the failing log attached.
6. **Completion.** When every mission is done, the definition-of-done checks run against the
   merged code. All passing: the goal is done, an outcome note is remembered, the project note is
   refreshed, the Notion row updated and a report sent. A failing check gets one fix mission; a
   second failure escalates. Reconciliation catches a goal that cannot move: when every mission is
   done but a pull request has no merge outcome after a failed merge or 30 minutes unmerged, the
   goal pauses with the reason in kv `goal.reason.<id>`, the note and a `goal_stalled` notice
   naming each blocking pull request. Once those pull requests merge, the next pass returns the
   goal to `running` and runs the done checks without a click. A goal the owner resumed stays
   running with the same reason until its work changes or its checks run.
7. **Supervisor verdict.** Every tick the supervisor records one deterministic verdict per active
   goal in kv `goal.verdict.<id>`, shown as a badge and line on the goal in Work > Goals: `done`
   when every done check passed, `continue` while a mission is queued, running, in review or
   blocked, and `pause` when the metered budget is spent, the automatic reopening round is used
   and nothing is queued, no work is open and the checks failed, or failed missions left nothing
   open. When the facts conflict (approved green pull requests with nothing running or queued, or
   passing checks with open missions) and `claude-code` or `antigravity` is free, one advisory
   question is sent at most every 30 minutes; its answer sits in kv `goal.advisory.<id>` and never
   changes the goal by itself. Hermes is never asked.

## Escalations

Studio asks the owner only for these, and puts everything else in the digest:

1. The goal's metered budget is passed.
2. A mission is rejected a second time.
3. A mission is blocked or stuck after its retry.
4. Hermes escalates a destructive approval.
5. A merge is needed outside the allow list (Ask on risk).
6. A definition-of-done check fails twice.
7. The planner failed three automatic attempts. A goal left in planning by a planner error (or by
   a planner run the app was closed during) is planned again on its own after 5, 15 and 45
   minutes before Studio asks.

A worker that stopped because of its provider or runtime (a usage or rate limit, a fallback out
of credits or entitlement, a managed worker the gateway lost) is not stuck work: the mission is
queued again for a fresh attempt, twice, before it can reach item 3.

An escalation is a row in `escalations` (schema 10) with a question, the allowed answers and a
deadline. It shows in Studio, in the digest and, when a messaging target is set, on the phone
through `hermes send`. A reply on the phone carries the escalation id and a four-digit code that
only went to the phone, for example `E-3 4821 merge`; Studio reads the reply from the gateway's
session store and only the stored hash of the code is kept. When the deadline passes with no answer
the safe answer is taken (do not merge, stop the mission), the same rule as Hermes approvals:
doing nothing never runs anything.

The Notion goals board (`notion_goals.rs`, see `NOTION.md`) is a third place to answer: the goal's
row shows its oldest open question, and a Decision set by a trusted Notion author answers it
(answered by `notion`) through the same `escalation::answer` path. A goal proposed on that board by
anyone else is created at Watch.

Routine recoveries do not wait for the owner; decisions do. The orchestrator (`orchestrator.rs`,
see the 2.6.0 section of [ROADMAP.md](ROADMAP.md)) answers only a `stuck` escalation, with `retry`
while another headless executor is usable, and moves the mission to that executor with its retry
and no-PR counters cleared; this is what stops a mission that keeps finishing without a pull
request from being retried against the same agent. A non-production `destructive` question gets its
safe answer. After two orchestrator answers the question is left open. Every `budget`, `merge`,
`done_check`, `plan_failed` and `second_reject` escalation, and any question matching an owner
pattern (credentials, payments, production data), is left for the owner under **Needs you** in Goals
and on the Today orchestrator card until they answer or the deadline takes the safe answer.
Escalations under a goal that is not running or verifying are skipped, paused missions are never
restarted and a paused fleet answers nothing. Every pass, including a disabled or paused one,
records its time, counts and any error in kv `orchestrator.last_pass`; the Today orchestrator card
shows when the last pass ran and prints a failed pass in amber. The scheduler tick records its own
summary in kv `automation.last_tick` (time, dispatched, moved to review, merged, stuck counts and
any error); `orchestrator_status` carries it, and Today shows when the last tick ran and prints a
failed tick in amber, so a background failure never stays invisible until Run now is pressed.

The same pass also keeps repository chats from stacking up: at most once an hour it archives
chats that worked in a repository and have been idle past the window (72 hours by default),
keeping the newest three per repository visible. Pinned chats, chats placed by hand and the
worktree checkouts of running missions are never archived, and Unarchive brings one back. See
[CHAT.md](CHAT.md#archiving-idle-chats). The Today orchestrator card carries the switch, the idle
window and the keep count; the values live in kv `orchestrator.archive.*`.

A `stop` answer always lands, even though a retry can restart the mission while the question waits:
the answer clears the mission's hold and stops it first, and cancels it second, because a plain
cancel only reaches `queued` and `blocked` missions. A mission stopped this way goes `paused` with
the reason in `review_note`, and its goal is paused with it, so its queued siblings keep their
state instead of being cancelled. **Resume goal** in Goals returns the goal to `running`; the
paused missions stay paused until each one is resumed, so the fleet never restarts work the owner
stopped. Only a budget, planner or done-check stop fails the goal, because reopening starts from a
failed goal. A queued mission whose goal is `failed` or `done` is stopped with its goal on the
next tick instead of sitting in the queue where nothing can start it.

A running goal never keeps an old pause reason. **Resume goal** clears any standing stranded
reason, and the completion pass clears one left on a running or verifying goal before deciding
again, so a goal whose pull requests still wait is paused again with a fresh reason and a goal
whose pull requests have merged moves on to its done checks.

## Reopening failed work

Failed missions stay failed until one of three paths reopens them.

- **Dependency recovery.** When a dependency outage ends (the GitHub sign-in comes back, or the
  network returns), the recovery supervisor queues the failed goals and the standalone failed
  missions that failed inside the window again, once per outage (kv `recovery.retried.<id>`).
  Goals follow the same whole-goal rule as the automatic round, so a goal is never half opened.
  Each goal and mission gets one retry per outage; a repeat failure under the same outage waits
  for one of the other two paths. See `recovery.rs` and `docs/SELF-HEALING.md` (S6).
- **Automatic round.** When nothing is queued anywhere and the fleet is not paused, the scheduler
  reopens one failed goal per pass. Goals go oldest first, one goal per repository, and a goal is
  taken only when all its missions are settled (`failed`, `done` or `queued`) and its failed count
  fits the pass's mission budget. One goal per pass means a reopened batch is drained before the
  next one opens. Each goal gets one automatic round (kv `goal.reopen.<id>`); a second reopen
  needs the owner.
- **Owner click.** **Reopen failed missions** on a failed goal queues every failed mission in it at
  once. It is refused while any mission in the goal is `running` or `review`, so a reopen never
  races work that is still finishing.

Reopening is whole-goal. The goal moves `failed` to `running` first, so the scheduler never sees
missions queued under a failed goal and stops them as orphans. Each failed mission goes back to
`queued` with its task id, reviewer, verdict, pull request and verify state cleared; its spend is
kept, so the goal's budget stays honest. The previous round is forgotten: merge outcome and
failed-merge wait, hold, reject count, self-healing state, no-PR count, automatic reviewer choice
and the stuck, destructive, second-reject and merge questions it answered. The old pull request
URL is kept in the mission note, and the goal's note says who reopened it and what was queued.

`AGENTOS_REOPEN_BUDGET=<goals>/<missions>` caps an automatic pass (default `1/6`; goals are
clamped to 1 to 5 and missions to 1 to 24). The mission number is the largest failed count a goal
may have and still reopen as a whole; a goal with more failed missions waits for the owner's
click.

## Obsidian views

Every time the goal note is written, Studio also writes the goal's folder next to it,
`01_Projects/Goals/G-001/`:

- `M-004.md` per mission: frontmatter (`type: mission`, status, repo, agent, reviewer, PR, spend)
  and links back to the goal, to the missions it waits for, to its pull request and to the
  decisions taken on it.
- `E-1.md` per decision: the escalation's question, allowed and safe answers, deadline and how it
  ended (answered from Studio, the phone or Notion, or the safe answer at the deadline).
- `G-001.canvas`: the mission graph in the open JSON Canvas format that Obsidian opens natively.
  The goal sits on the left, missions in columns by dependency, decisions in the last column,
  coloured by status.

The goal note links to all of them (Missions, Decisions, Pull requests, Mission graph). Links use
full vault paths, so two goals' `M-004` notes never resolve to each other. Everything is plain
Markdown and JSON that works without Studio. Files Studio wrote carry
`generated_by: agentos-studio`; when an id is handed out again after a cleanup, generated notes
that no longer belong to the goal are removed and any other file in the folder is left alone.

## Outcome ledger

When a goal reaches `done`, `paused` or `failed`, Studio records one outcome line for it
(`goal_outcome.rs`):

- kv `goal.outcome.<id>` holds the outcome as JSON: outcome text, status, when it was written,
  rounds (the first pass is 1, plus one per reopen), missions, merges, rejections, salvaged exits,
  metered spend, duration and the implementer agents that worked under it.
- The vault note `01_Projects/Goals/<id>-outcome.md` renders the same facts in plain Markdown,
  beside the goal note and outside the goal folder so the folder's generated-file cleanup never
  touches it. It carries `type: goal-outcome` and `generated_by: agentos-studio`.
- One `goal.outcome` row goes to Reports: the title names the outcome and status, the body carries
  the facts above and the goal's closing note.

The ledger is idempotent: a repeated pass for the same status and goal update writes nothing, so
one finish or pause produces one note and one report row. A goal that is reopened and paused again
overwrites its ledger entry and adds a new report row. The data feeds two places: the agent cards
(`agents` hub tool and Fleet > Agents) show finished goals per agent (`measured.goals_done`), and
the weekly ship summary adds `Goals: N done, N paused, N failed.` for outcomes in the last 7 days.
Deleting a goal removes its ledger entry.

## Budgets

Three ceilings, each on metered spend only (flat subscriptions never count): a mission's budget
stops that mission, a goal's budget pauses the goal and asks, and the global budget in Mission
Control (per day, week or month, read from what Hermes records for every session) stops all
metered work at once and asks once per period. The digest shows spend against the global budget
and against each active goal's budget.

## Digest and fleet pause

- **Digest**, morning and evening (kv `digest.times`, default `07:30,18:00`): what finished, what
  was spent, what is running and what waits on the owner. Written to `04_Agent_Engine/digests/`,
  published to Notion and sent with `hermes send` when a target is set. The times and **Send now**
  are edited in Reports, next to the digest entries they produce.
- **Fleet pause**: one control that runs `hermes pause --reason`, holds Studio's scheduler and
  refuses new worker starts. Resume reverses all three. Work already running finishes.

## What it will not do

- No model call to choose a model or an agent; assignment stays deterministic (`assign.rs`).
- No Hermes worker outside a mission: the planner's kanban database is private and deleted.
- No silent merge outside the rules above, and no merge without an approving reviewer from another
  agent.
- No retry loops: one CI rerun, one stuck retry, one fix mission per failing check, one failed
  automatic review before the mission blocks, and a growing wait between failed merges.
- No reopen loops: one automatic round per failed goal, one goal per scheduler pass and only while
  nothing else is queued, and the next reopen after that waits for the owner's click. A dependency
  outage buys one extra retry when it ends, once per outage, never more.

## Build order (one pull request each)

1. Goal object and autonomy levels (schema 10, `goals.rs`, the Goals view, vault note).
2. Planner and dependencies.
3. Automatic review on another provider.
4. Automatic merge and escalations, with the answer path in Studio.
5. Self-healing CI.
6. Goal completion, report and Notion row.
7. Digest and phone delivery.
8. Fleet pause.
9. The live done check (`tests/live/live_phase_d_done.rs`) and the release.
