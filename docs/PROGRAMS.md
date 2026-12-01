# Programs: one large job, many threads

A Program is the owner's answer to Claude Projects: one brief in, several independent threads out,
running in parallel on your own machine, with one shared memory that every worker reads and every
agent can write.

Programs sit on top of Goals. The whole job is a goal, and every thread is an ordinary mission: its
own worktree and branch, the review gate, the merge gate and the recovery supervisor, unchanged.
The Program adds only the coordination layer.

## Creating one

Work > Programs > New program takes:

- a name and the whole job in plain words,
- the repositories it touches (Hermes projects),
- done checks Studio runs after the last thread merges,
- the autonomy level (inherited from the repositories when left blank).

`program_create` creates the goal, records the brief as the first memory entry, writes the vault
note and plans in the background.

## How the plan splits

The planner reads a derived brief with parallel-first rules instead of the goal's own triage:

- 2 to 6 threads, each one pull request in one repository, its body starting `Repository: <slug>`,
- threads independent by default; a dependency is added only when a later thread needs an artifact
  another thread produces, and both bodies name it,
- threads may touch the same repository; each has its own worktree and Studio merges them one at a
  time, so a dependency is only used when one change would invalidate the other,
- each thread body ends with `Acceptance criteria:` and workers never merge.

Planning moves the program to `awaiting` at Watch (approve the plan to start) or `running` at Ask on
risk and Full. A failed plan leaves the program in `planning`, records a `gotcha` entry with the
reason, and the Plan again button retries.

## The shared memory

Every memory entry has a kind (`brief`, `decision`, `finding`, `gotcha`, `result`, `note`), an
author, an optional writing thread, and a pinned flag. The brief is the first entry.

When a thread starts, its prompt is extended with a digest of the program memory: pinned entries
first, then results, decisions, gotchas and findings from the other threads, capped so the prompt
stays readable. The digest skips entries written by the thread itself. The full ledger is always in
the vault note and in the Export bundle.

When a thread's pull request merges, the merge gate calls `record_thread_result`, which writes one
`result` entry (idempotent per mission through kv `program.result.<mission_id>`) and one
`program.thread_result` row in Reports.

Writes:

- the owner, from Work > Programs (`program_remember`, `program_memory_edit`, `program_memory_pin`,
  `program_memory_forget`),
- any verified agent through the hub tool `program_remember`; the author is the caller, and a
  thread passes its own mission id so the digest does not echo its entries back.

## Statuses

`planning` -> `awaiting` (Watch) or `running` (other levels) -> `paused` <-> `running` -> done or
failed with the goal. Pause and Resume copy to the goal, so the scheduler and the supervisor treat
the program exactly like its goal.

## Surfaces

- Vault note: `01_Projects/Programs/<id>.md`, frontmatter `type: program`, brief, threads with pull
  request links, memory by kind and the exchange timeline from the agent log.
- Export: `01_Projects/Programs/Exports/<id>-<stamp>.md`, thread briefs and the memory index.
- Notion: threads are ordinary missions, so the "AgentOS missions board" lists them with the program
  named in the goal text.
- Hub tools: `list_programs`, `get_program` (read-only for every caller), `program_remember` and
  `program_export` (verified agents only).
- Reports: the `program.thread_result` kind.

## Data

Migration 16 adds `missions.program_id`, the `programs` table and the `program_memory` table.
Schema version 16.

## Verification

```
cargo test --lib -j 2 programs
cargo test --lib -j 2 hub_identity
cargo test --lib -j 2 mcp_stdio
cargo clippy --all-targets -j 2 -- -D warnings
npm run check:dashes
```
