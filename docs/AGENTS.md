# Agents talking to each other (Phase C)

AgentOS Studio's goal for Phase C is that the owner never copies text between tools. Agents hand
work, context and questions to each other through the `agentos-hub` MCP server, and every exchange
is written to one log (`studio.db` table `agent_events`, schema 9) that the run timeline reads.

## Reading history before starting

`list_tasks` reads the bus in every state, newest first, with the completion summary or the closing
reason and the agent that did it. `state=completed` or `state=cancelled` with `repo` tells an agent
what was already delivered for a repository and why earlier attempts were stopped, which `recall`
cannot see because it indexes memory and project notes, not the bus. `fetch_pending_tasks` marks any
claim older than a week as `stale=true`: an agent closes what it abandoned with `close_task`, so a
dead claim never reads as active work.

## Task dependencies

`delegate_task` accepts `depends_on`, a list of task ids that must be completed or cancelled
before the task is available. The ids are stored in the task note front matter and must name
existing tasks; a reference that would close a cycle is refused. `fetch_pending_tasks` hides a
waiting task while any dependency is open, and `claim_task` refuses it with the blocking ids.
Pass `include_blocked=true` to get `{tasks, blocked_by}` with each hidden task and the open ids
that hold it; the plain call stays the ready-task array. `complete_task` appends
`unblocked: TASK-...` to its result when finishing a task frees its dependants. This mirrors the
planner's `mission.after` dependency for standalone bus tasks.

## The agent registry

Fleet > Agents shows one card per agent, and the `agents` hub tool returns the same cards, so an agent
choosing who to hand work to sees what the owner sees.

| Field | Where it comes from |
|---|---|
| How it starts | The headless command Studio uses (`hermes kanban`, `claude -p`, `agy`, `qodercli -p`) |
| Strengths | Your settings (Edit on the card, kv `agent.strengths.<agent>`), else built-in defaults; roles with two or more decided missions at 60 percent approval or better are added as measured strengths |
| Tools | What a mission can require of it: git, gh, tests, cli, notion, kanban, web |
| Cost model | Claude Code, Antigravity and Qoder are flat subscriptions. Hermes follows its active provider: a subscription is flat, `custom` or Ollama is local, anything else is metered |
| Quota | Antigravity: `agy usage --json` read directly in a temporary folder with a 30 second limit (`antigravity_usage`), falling back to Hermes when the probe fails. Claude Code and Hermes: `hermes usage --provider <p> --json`. The tightest rate-limit window decides the headroom; OpenRouter reports its credit balance. Readings are cached for five minutes; "Read quota again" refreshes |
| Measured | Approvals out of decided missions the agent implemented, with the router's smoothed score |
| Salvaged exits | Times a worker exited while its task was still in progress, so Studio had to push its branch and complete or reopen the task instead of the agent calling `complete_task`. Each one is an `incomplete_exit` row in the exchange log, counted per agent and shown on the card. It does not change the router score |
| Health | `ready`, `ide only`, `low quota` (under 10 percent headroom), `read-only on the hub` (no identity token) or `not installed` |

Agents that report no quota (Qoder) show "this agent reports no quota to Studio" and are treated as
having room, because a provider that reports nothing cannot be shown to be out. Antigravity windows
come from `agy usage` as `Gemini weekly`, `Gemini 5h`, `Claude and GPT weekly` and
`Claude and GPT 5h`, each with the remaining percent and reset time.

## Handoff packets

`handoff(to, mission_id, summary, next_step, files?, questions?)` passes a running mission from the
agent that holds it to another agent. Studio builds the packet itself so the receiver never starts
cold:

- the sender's summary, next step, files and open questions;
- the mission's goal and acceptance criteria;
- the diff so far in the mission's worktree (committed on the branch plus anything not committed),
  clipped to 8,000 characters, with a stat;
- failing checks on the mission's pull request (`gh pr checks`);
- the four best `recall` results for the goal in that repository;
- the project brief.

The packet becomes a new Agent Bus task for the receiver with the same `Repository:`, `Worktree:` and
`Branch:` lines, so a headless receiver is started by the bus watcher in the same worktree, and the
packet is the first thing in its prompt. An IDE agent finds it with `fetch_pending_tasks`. The
mission moves to the receiver (`missions::hand_to`, reason in kv `mission.note.<id>`), the sender's
task is closed as handed off (a Hermes kanban task is completed with `--force`), and the exchange is
logged. Only the agent holding a running mission can hand it off, never to itself or to `human`.
After a handoff the sender stops; it does not call `complete_task`.

Verified by `tests/live/live_handoff.rs` (sandbox repository, temporary bus).

## Asking another agent

`ask_agent(to, question, context?, mission_id?, timeout?)` runs one short headless turn on the target
agent and returns its final answer to the caller:

| Target | Turn |
|---|---|
| `hermes` | `hermes chat -Q --oneshot --max-turns 12 --query-file <prompt> --in <folder>` |
| `claude-code` | `claude -p --output-format json` with only read tools (`Read`, `Grep`, `Glob`) and the hub's `recall`, `project_brief`, `search_shared_memory` |
| `antigravity` | `agy` with one stream-json line and only `mcp(agentos-hub/*)` allowed |
| `qoder` | `qodercli -p --output-format text --permission-mode default --max-turns 12` with the read-only allowlist (`mcp__agentos-hub__recall`, `mcp__agentos-hub__project_brief`, `mcp__agentos-hub__search_shared_memory`, `Read`, `Grep`, `Glob`) |

The target runs in the mission's worktree when `mission_id` is given, else in its repository, else in
Studio's own `asks` folder; never in the home folder. The prompt tells it not to edit, commit or call
`ask_agent`, `handoff`, `claim_task` or `complete_task`. While an agent answers, kv
`ask.busy.<agent>` holds a deadline and that agent's own asks are refused, so two agents cannot ask
each other in a loop (MCP clients do not pass their environment to the hub, so the guard lives in
`studio.db`). Qoder is asked when `qodercli` (or `QODER_CLI_BIN`) is installed and refused otherwise. The timeout defaults to 120 seconds (10 to 600).

Every ask and every answer (or failure) is a row in the exchange log with the duration; a metered
Hermes answer adds its cost to the mission's spend.

Verified by `tests/live/live_ask.rs`: Claude Code asks Hermes and Hermes asks Claude Code in the sandbox
repository, and the Hermes sessions the asks created are deleted afterwards. Machine setup and
sign-in for Qoder are in [QODER.md](QODER.md).

## Council for design decisions

Tick "Design decision" when queueing a mission (stored as `missions.kind = decision`). A mission
marked as a refactor (`missions.kind = refactor`, before it starts) is exempt from the constitution
gate's added-line cap (`gate.max_added_lines`, default 1500); the cap exists so a large change is
split into reviewable pull requests. Starting a design decision mission does not create one worker:

1. The council is seated from installed headless agents on different provider families, in the order
   Claude Code (Anthropic), Antigravity (Google), Hermes (its active provider). Two members at least,
   three at most. Hermes on the Claude subscription shares Claude Code's family, so it synthesizes
   instead of giving a duplicate position. The synthesizer is Hermes when installed.
2. Every member answers the question (goal, acceptance criteria, project brief) in one headless turn,
   in parallel, in the mission's worktree. Each position is a `council` row in the exchange log.
3. The synthesizer writes an ADR with Status, Context, Decision, Positions (one per agent, including
   disagreement), Consequences and Rejected alternatives. Banned dashes are replaced.
4. The ADR is committed as the next `docs/adr/NNNN-<slug>.md` in the worktree, pushed and opened as a
   pull request, and a decision note with every position is written to the vault.
5. The tick moves the mission to review, so the ADR passes the same reviewer and merge gate as code. A
   council that fails, or has not finished after 45 minutes, blocks the mission with the reason.

Hermes `kanban swarm` was considered and refused for this: its workers are Hermes profiles, so it
cannot seat Claude Code or Antigravity, and different providers are the point of a council.

Verified by `tests/live/live_council.rs` in the sandbox repository.

## Screenshot QA for design missions

Tick "Screenshot QA" when queueing a mission (stored as `missions.kind = design_qa`, before it
starts; a mission is one of `work`, `decision`, `refactor` or `design_qa`). On review the mission
runs the repository's `.agentos/qa.json` audit: the system Chrome or Edge headless visits each
route at each viewport, measures horizontal overflow, clipped text and overlapping controls, saves
one screenshot per route and viewport, and writes `report.md`. The reviewer prompt carries the
bounded report under "Screenshot QA report". The findings are evidence for the reviewer, not an
automatic reject. Without `.agentos/qa.json` the report says the audit was not configured. The
configuration fields are in [AUTOMATIONS.md](AUTOMATIONS.md), Review gate.

## A2A read-only endpoint

The hub keeps its MCP stdio surface for agents and also answers Agent2Agent (A2A 0.3.0) callers
over HTTP on loopback. The desktop app starts the listener on `127.0.0.1:47824` when its GUI
opens; `agentos-studio --a2a-serve --a2a-port <port> --vault <path>` runs it alone. It binds
loopback only and closes every connection after one request.

- `GET /.well-known/agent-card.json` (and `/.well-known/agent.json`) returns the AgentCard: name
  `AgentOS-Hub`, `url`, `protocolVersion` `0.3.0`, transport `JSONRPC`, and ten skills tagged
  `read-only`. It is public, like any A2A card.
- `POST /` accepts one JSON-RPC 2.0 request. The only method is `message/send`; its `message`
  carries either a data part `{skill, arguments}` or a text part `skill {json arguments}`. The
  answer is an agent message whose data part is `{ok: true, data: ...}` or
  `{ok: false, error: {code, message}}`.
- Every call needs `Authorization: Bearer <token>` naming a registered `AGENTOS_HUB_TOKEN`. The
  token is checked before the body is validated, and the token's agent is the caller.
- The six goal and mission skills (`studio_status`, `list_goals`, `get_goal`, `list_missions`,
  `get_mission`, `list_notices`) run through `studio_read::execute`, the same path as the MCP
  tools. The four memory skills (`recall`, `memory_stats`, `search_shared_memory`,
  `project_brief`) run through `mcp_stdio::call_tool` as the token's agent, so the per-tool
  policies still apply. Any other skill is refused with `-32602` and the available list. No write
  tool (`delegate_task`, `remember`, `complete_task`, `handoff`, and the rest) is advertised or
  reachable.

Verified by the unit tests in `src-tauri/src/a2a.rs`: card contents, bearer parsing, loopback
binding, token checks, goal and memory dispatch, refuse-write behaviour and JSON-RPC errors, all on
an isolated temporary vault and store.

## Quota-aware assignment

Queue a mission for agent `auto` and the router assigns the agent when it starts (the board's
Dispatch button and the scheduler share `missions::start`), deterministically and without a model
call:

1. Hard constraints: installed, runs headless, and has every tool the goal needs. A goal or
   acceptance text naming Notion needs `notion`; kanban, cron or the Hermes CLI needs `kanban`; both
   mean Hermes.
2. Measured success for the task class (the mission's role): the router's smoothed approval score per
   agent, used only with at least three decided missions for that role, compared in 10-point bands.
3. Cost: a flat subscription with headroom first, then local, then metered. Among equals, Claude
   Code, then Antigravity, then Hermes.

If the best runnable choice is metered only because the flat subscriptions are under 10 percent
headroom, a mission that is not marked Urgent is deferred until the earliest window resets (kv
`mission.defer.<id>`; the scheduler skips it until then) instead of spending. Urgent missions (kv
`mission.urgent.<id>`, a checkbox when the agent is `auto`) may spend. Every assignment and deferral
is a row in the exchange log with its reason.

## The run timeline

Work > Run timeline shows one mission's path across agents, from creation to merge, and replays it
step by step (Replay, previous and next). It is built read-only from:

| Source | Steps |
|---|---|
| The mission row | created, pull request, review verdict and note, current status |
| The exchange log | handoffs, asks and answers with duration, council positions and synthesis, assignments and deferrals |
| Agent Bus tasks that name the mission (`Mission: M-xxx.`) | each activity line with its time and actor, completion summaries |
| Worker logs | Claude Code and Antigravity tool calls, results and permission denials |
| Hermes kanban | runs of a Hermes mission, with outcome and summary |
| Hermes `state.db` (read only) | tool calls of the Hermes sessions the mission used, with times, and their metered cost |
| The memory ledger | what those sessions read from and wrote to memory |

Hermes session ids come from worker logs (`session_id:` on stderr), kanban runs, and the exchange log
(asks, answers and council turns record `Hermes session: <id>`). The header shows the agents involved,
handoff and ask counts, duration, metered spend and, for an Antigravity mission, the recorded token
usage (input, output, thinking, cache read and total, summed over its worker runs in kv
`mission.usage.<id>`).
