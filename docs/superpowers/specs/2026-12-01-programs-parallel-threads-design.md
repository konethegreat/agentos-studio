# Programs: many threads, one job, shared memory

Date: 2026-12-01
Status: approved for implementation

## What Claude shipped, and where it stops

Anthropic's Projects (public beta 2026-09-17, Team and Enterprise 2026-11-30) turns one large job
into a coordinator and a set of threads. Each thread is a full Claude Code session on its own
branch and repository copy, running in the cloud. A thread can split further with subagents and
loops. All threads share one memory that every thread writes to and reads from. Overlap between
threads surfaces only as a pull request merge conflict. The 2026-11-13 update added a proactive
coordinator, `/btw` and `/fork`, reminders, read-only thread sharing and an artifacts row.

The documented limits, from Anthropic's own page and two independent write-ups:

- Shared memory is opaque. It cannot be inspected, corrected, pinned, exported or versioned.
- Overlap is detected after the fact, never prevented. Two threads can burn an hour before a
  conflict shows up.
- Threads are expensive. Each is a separate cloud session against the same usage limits, and a
  coordinator plus workers hits those limits faster.
- Cloud only at launch, with the owner's code leaving the machine.
- Nothing in the loop talks to the tools the owner already runs: no local file vault, no task bus,
  no external knowledge notes.

## What Studio already has

The execution half of the concept is already proven here and does not need rebuilding.

- Goals decompose into missions through Hermes `kanban decompose`, dependency order lives in
  `mission.after.<id>`, and `automation::tick` starts each mission in its own git worktree and
  branch when its dependencies are done.
- A reviewer agent judges each pull request, the merge gate checks CI and the autonomy level, and
  the recovery supervisor replays work that a dependency outage lost.
- Every exchange is already recorded: `agent_events` for handoffs, asks and notes, `reports` for
  the read-only feed, and one vault note per goal with a mission graph canvas.
- The hub MCP server is the communication surface between agents, backed by the Obsidian vault.

## What is missing

There is no first-class unit for "one big job, several parallel threads, one shared memory". A Goal
serialises same-file tasks by rule, and its plan time brain cannot see what the threads learned
once they run. Nothing records the shared findings somewhere the owner can read, edit, pin or
export. That is the layer Programs adds.

## Design

A Program is one large job. Threads are missions that belong to it. Memory is a table the owner and
every agent can read and write, rendered into the vault.

### Name

`Projects` in Studio already means the Hermes project registry (`projects.rs`, `projects.db`), so
the new unit is called a **Program**, id `P-001`. Threads keep their mission ids `M-###`.

### Data

Migration 16 adds three things.

`programs`:

| column | meaning |
| --- | --- |
| `id` | `P-###` |
| `name` | short label |
| `brief` | the one-paragraph job statement |
| `repos` | JSON array of repository slugs |
| `goal_id` | the Goal that executes the plan |
| `status` | `planning`, `awaiting`, `running`, `paused`, `done`, `failed` |
| `autonomy` | `watch`, `ask`, `full`, copied to the goal |
| `created_at`, `updated_at` | epoch seconds |

`program_memory`, the shared memory:

| column | meaning |
| --- | --- |
| `id` | autoincrement |
| `program_id` | `P-###` |
| `thread_id` | `M-###` or empty for program-level notes |
| `kind` | `brief`, `decision`, `finding`, `gotcha`, `result`, `note` |
| `title`, `body` | the entry |
| `author` | `you`, an agent name, or `agentos-studio` |
| `pinned` | pinned entries lead every worker prompt |
| `created_at`, `updated_at` | epoch seconds |

`missions.program_id` tags a thread. An index covers `(program_id, updated_at)`.

### Planning

`programs::create` writes the program row and a Goal in `planning` with the same outcome and repos.
`programs::plan` builds its own triage body (parallel-first rules below), asks Hermes to decompose
through the existing private kanban database, and mirrors the tasks into missions tagged with the
program id, keeping the same dependency machinery.

Parallel-first rules replace the goal rules that serialise same-file tasks:

- Threads are independent by default. A dependency is used only when a later thread needs an
  artifact another thread produces.
- Threads may touch the same repository. Each runs in its own worktree; Studio's merge gate lands
  them one at a time and later threads branch from the updated main.
- Every thread names its repository and its acceptance criteria exactly as goal tasks do.

### Shared memory, the difference

- `programs::remember` writes an entry. `forget` deletes one, `set_pinned` pins one, `edit` corrects
  one. The owner uses the same table the agents do, so memory is inspectable and correctable.
- `programs::memory_block(program, mission)` renders the brief, every pinned entry, and the newest
  results, decisions and gotchas not written by this thread. `missions::bus_instructions` appends
  it to every worker prompt, so a thread starting after another finished reads that thread's
  result before it plans its own work. This is the cross-thread awareness Claude does not have.
- `missions::context_files` adds the program note, so an agent reads the whole board, not only the
  injected digest.
- When a thread's pull request merges, `goal_loop` calls `programs::record_thread_result`, which
  appends one `result` entry (pull request URL, thread title) and one `reports` row. The next
  thread's prompt carries it. Recording is idempotent per mission through kv
  `program.result.<mission>`.

### The vault note, Obsidian and Notion

`programs::write_note` renders `01_Projects/Programs/<id>.md`: frontmatter (`type: program`, id,
status, repos, goal), the brief, the memory ledger grouped by kind with author and thread, the
thread table with status and pull request links, and the exchange timeline from `agent_events` for
the program's missions. The existing vault-to-Notion sync picks the note up unchanged, so the owner
sees Programs in Obsidian and in the Notion fleet table. `programs::export` writes the same content
plus the full memory as a portable Markdown bundle under `01_Projects/Programs/Exports/`.

### Communication surfaces

- Hub MCP: `list_programs`, `get_program`, `program_remember`, `program_export`. Reads are open to
  every caller, `program_remember` writes only as the verified caller, matching hub identity rules.
- `agent_events` is untouched: thread asks, answers and handoffs already belong to missions, and
  the program note aggregates them per thread.
- `reports` gains `program.thread_result`, so the Reports feed and the digest carry thread results.

### UI

Work > Programs. The list shows name, status, thread counts, memory counts. Creating a program takes
a name, a brief, repositories and an autonomy level. The detail panel shows the threads with status
and pull request links, the memory ledger with add, pin and delete, plan and export actions, and a
link to the vault note.

## Non-goals

- No second scheduler. Programs ride Goals and `automation::tick` unchanged.
- No cloud execution. Threads run locally in worktrees.
- No new agent runtime or model call. Planning still goes through Hermes' decomposer.
- No editing of Hermes projects; the name Program keeps that registry untouched.

## Verification

- Unit tests: memory CRUD and ordering, pinned-first prompt rendering with a character cap,
  idempotent result recording, export content, note rendering, triage rules, migration 15 to 16,
  and `bus_instructions` carrying the memory block.
- `cargo test -j 2` targeted suites and `cargo clippy --all-targets -j 2 -- -D warnings`.
- Manual: create a program against a sandbox repository, plan it, confirm threads start in
  separate worktrees, confirm a merged thread's result appears in the next thread's prompt and in
  the vault note.
