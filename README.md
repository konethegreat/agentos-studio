<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="112" alt="AgentOS Studio" />
</p>

<h1 align="center">AgentOS Studio</h1>

<p align="center">
  <b>Stop copy-pasting prompts between terminals and IDEs.</b><br />
  Turn Hermes, your Claude subscription, Qoder, Antigravity, Obsidian and Notion into one autonomous engineering fleet.<br />
  A sovereign AI workstation: chat, providers, MCP and the CLI in one native app.
</p>

<p align="center">
  <a href="https://github.com/konethegreat/agentos-studio/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/konethegreat/agentos-studio/actions/workflows/ci.yml/badge.svg" /></a>
  <img alt="Tauri v2" src="https://img.shields.io/badge/Tauri-v2-24c8db" />
  <img alt="Rust" src="https://img.shields.io/badge/Rust-native%20MCP%20bus-dea584" />
  <img alt="React 19" src="https://img.shields.io/badge/React-19-61dafb" />
  <img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-10b981" />
</p>

---

Wiring a multi-agent setup by hand means hours of `PATH` fixes, CLI installs, OAuth logins, Python virtualenvs and hand-edited JSON in four different config files. Then you still end up pasting prompts from one tool into another and opening a terminal for every `hermes` or `claude` command.

**AgentOS Studio replaces all of that with one native desktop app and one Rust binary.** Everything the `hermes` and `claude` CLIs do in a terminal, Studio does in a window.

- **Hermes Chat Studio.** A Claude-Desktop-style chat over Hermes (or Claude Code), bound to any of your repositories. Replies stream in with rendered Markdown, highlighted code blocks with Copy and Apply-to-file, and expandable cards for every MCP and tool call. An Execution record panel beside the conversation lists every tool call, every structured file or web read as a source, and every delegation, each opening the input and result that was actually recorded. Your whole Hermes history is in the sidebar, read straight from `state.db`, with rename, delete and export to Obsidian.
- **Hot-swap provider switchboard.** Run on your Claude Pro or Max subscription today, then move to OpenRouter, Gemini, the Anthropic or OpenAI APIs, DeepSeek, Nous Portal or a local Ollama model from a dropdown. Keys go into Hermes's own `.env`, and every switch can be checked with a live test turn.
- **Universal MCP router.** One table of every MCP server across Hermes, Claude Code, Qoder and Antigravity: which agent has it, whether it answers, how fast, and every tool it exposes. Add servers from a one-click catalog, sync them to all four agents, toggle them per conversation, or run OAuth sign-in.
- **Native Rust MCP bus.** The same binary run with `--mcp-stdio` is `agentos-hub`: 26 tools for a shared task queue, typed memory, ranked recall, agent identity, the agent registry, handoffs and asks between agents, the public-apis catalog, Programs (parallel threads with one shared memory ledger), and six read-only views of the Studio store, no Python, a full initialize plus tools/list round trip in about 35 ms.
- **Real terminals.** A docked panel with true PTY terminals (ConPTY on Windows) for interactive Hermes, the Hermes TUI, Claude Code or your shell, plus a one-shot command runner. Any chat can be continued in a terminal with one click.
- **Workspaces and folders.** Organise chats into workspaces, folders and sub-folders with drag and drop, pins, tags, archive and file attachments. Map a folder to a repository and every chat run there lands in it automatically; link it to a Hermes project.
- **GitHub.** Pull requests (diff, checks, review, merge, create), issues, Actions runs (failed logs, re-run), branches and commits, all through your `gh` login, with "Ask Hermes" hand-offs into chat.
- **Artifacts with a selection customizer.** Describe an app and a headless agent researches the brief and writes the whole thing in plain HTML, CSS and JavaScript; there are no templates. Each artifact previews in a live frame over a token-guarded loopback server; click any element, describe the change, and a headless agent answers with an exact patch you review before it is written. A deterministic publish check blocks placeholder text, banned dashes, broken tags, missing assets and machine-only URLs, so nothing unverified reaches GitHub Pages. Install as its own window, keep data per artifact, and publish to one Pages site with a gallery and a URL per app. [docs/ARTIFACTS.md](docs/ARTIFACTS.md).
- **Update Center.** Hermes, Claude Code, the Antigravity and Qoder CLIs, every Hermes plugin (each one listed with its installed and available version) and Studio are checked automatically, with an in-app alert, an OS notification and a readable changelog. Update, Skip this version or Remind me later; a reminder applies only to the version it was set on, so a newer release is never hidden by it. Every update is recorded first, with rollback where the tool supports one.
- **Safety.** Per-action permission policies (allow, ask, deny) enforced in the Rust core, approval prompts for anything destructive, an audit log, and a **Needs attention** bell that lists refused tool calls, failed connectors and failed capabilities until you acknowledge them.
- **Public APIs catalog.** The public-apis list (about 2,700 APIs across 50 categories) is fetched once from GitHub, cached on disk and searchable in Code > Public APIs and by agents through the `search_public_apis` hub tool: filter by category, auth and HTTPS, then copy a ready prompt for any entry. [docs/PUBLIC-APIS.md](docs/PUBLIC-APIS.md).
- **Agent Bus, fleet manager and constitution studio.** The live queue board over your vault with mission search, status filters and a waiting line that names the reason a mission has not started, rule sync for every local repository, and one-click broadcast of your agent constitution, all from v0.1.

## What is new in 2.15.1

Antigravity is no longer reported as rate limited while its subscription still has quota.

- **Quota confirms a rate limit before it is reported.** A single Hermes 429, for example for one model, used to mark the whole Antigravity subscription rate limited for an hour or until a reset, show "Usage limit reached recently" in the bell, close quota grid lanes and degrade the provider. Studio now reads the live `agy usage --json` result when a recent 429 is logged. With more than 10% headroom the provider stays usable and the detail says the limit came from a single call, not an exhausted subscription.
- **Docs.** [docs/CONNECTIONS.md](docs/CONNECTIONS.md) explains the check and names the DirectSDK provider in the Antigravity sign-in fix.

## What is new in 2.15.0

The orchestrator now shows what it is doing, load failures are visible in every screen instead of looking like empty data, and decision handoffs are spelled out.

- **Orchestrator records every pass.** Each pass and the last scheduler tick are stored with their outcome and any error, and Today shows them, including the errors. When Automations are off and no goal is active, Today says "Idle: scheduler not ticking" and explains why instead of looking like a silent failure.
- **Decisions stay with the owner.** The orchestrator no longer chooses on the owner's behalf, and Today lists which decisions reach you and why.
- **Merge backoff checks its assumptions.** A merge that is backing off probes for conflicts and pull request status before retrying, so a conflicting or closed pull request is not retried forever.
- **Nothing hides behind an empty state.** Every screen that loaded data now separates loading, failure and empty: a failed load shows an amber banner with the reason and a Retry button, a failed refresh keeps the last data on screen, and false empty lists or endless spinners are gone. This covers Today, Missions, Goals, Agents, Fleet, Projects, GitHub, Updates, Update Center, Memory, Time Machine, Model Layer, Reports, Constitution, Diagnostics, Skills, Control Plane, Safety, Help, Timeline, Programs, Artifacts, Public APIs, Agent Bus, Setup and the status bar.
- **Smaller fixes.** Chat routes slash actions to the right backend and title; goal checks clear stale repositories; changing a mission agent clears stale pack and model choices; saved custom artifact domains can be cleared; prompts keep their draft when delete fails; and unused Tauri command wrappers are removed.

## What is new in 2.14.0

Updates are visible, Antigravity usage is direct, Studio picks the model, and Qoder can work headless. The autonomy and memory overhaul landed in the same release.

- **Update Center shows every step.** Each product update runs as a tracked job with a bounded log and live `update-job` events, and a second start for the same product is refused while one is running. Hermes plugins are listed one by one with their own installed and available versions; partial plugin failures report as partial. Hermes reports its real version, auto-applies write a visible record, the last check time survives a reload, skip errors surface, Roll back appears only where it works, and a source build explains that it updates by rebuilding.
- **Antigravity usage and token totals.** Studio reads quota straight from `agy usage --json` instead of waiting on Hermes, so the Agent card shows every window (Gemini weekly, Gemini 5h, Claude and GPT weekly, Claude and GPT 5h) with remaining percent and reset time. Worker runs record input, output, thinking, cache-read and total tokens per mission.
- **Studio picks the model.** A static catalog classifies the live `agy models` list by family, tier and effort. At mission start a deterministic `choose_model` weighs the task, role, current quota windows and recorded per-model outcomes, passes the choice to `agy --model`, persists it on the mission, and records the reason. Explicit choices always win. Missions default to Auto (best), show the resolved model and reason, and the Agents screen labels the global model as the fallback default.
- **Qoder runs headless.** Studio starts Qoder tasks through `qodercli` with an explicit tool allowlist and never `--yolo`; `ask_agent` accepts Qoder with read-only tools; the Agent card and frontend copy show the CLI; and [docs/QODER.md](docs/QODER.md) covers install, hub MCP registration and sign-in.
- **Diagnostics explains the attention chip.** The top bar count and the Diagnostics System checks card now read the same live list. Each failing required check shows its label, pillar, detail and a **Fix in Setup** button, and **Re-check** refreshes it.
- **Autonomy and memory.** The goal supervisor records outcomes and pauses stranded goals with a reason; conflicting PRs and failing checks get fix missions; the constitution gate rejects removed tests, oversized diffs and hard-coded hex colors under a DESIGN.md contract; screenshot QA runs for design missions; memory quality covers the full vault, has a `memory_stats` tool and a weekly schedule, and recall marks terms, dedupes and expands aliases; bus tasks support dependencies and a stale-task reassignment pass; the loopback read-only A2A endpoint exposes goals and memory.

## What is new in 2.13.1

A reminder can no longer hide a newer release.

- **Snoozes are version-scoped.** Remind me later now records the version it was set on, and only that version stays quiet. When a newer version arrives, the alert shows up as normal.
- **Old snoozes are cleaned up.** A snooze set on an earlier release, including the bare-timestamp form earlier builds wrote, is dropped the first time it is read, so an invisible update cannot survive an upgrade.
- **A reminder needs a checked version.** Studio reads the version from its last update report when you snooze, and says "run Check now first" if there is no fresh report to scope the reminder to.

## What is new in 2.13.0

A worker loop can no longer pass as progress, and a fix that landed outside the worker cannot strand its goal.

- **Repeated walls stop the loop.** When a task's last runs all ended blocked with the same text three or more times in a row, Studio halts the task through the same needs-input block Pause uses and blocks the mission with that wall, whatever the timestamps claim. Run numbers are folded before comparing, so a respawn loop is seen for what it is: one wall, not three failures. Resume releases it when you have fixed the cause.
- **Obsolete fix missions settle themselves.** A goal whose only unfinished mission is its own "make the done checks pass" mission gets the checks re-run, at most every 15 minutes. If they pass, the fix was already in place: Studio closes the fix mission, halts its worker, records the outcome and finishes the goal. A fix mission in review keeps its pull request.
- **Why it matters.** One diary fix mission respawned 61 times over 11 days with an identical blocked summary while the check it was created for had passed six minutes after its birth. The heartbeat was live the whole time; nothing measured the content.

## What is new in 2.12.0

Update state outside Studio now repairs itself, and a live canary answer counts as a sign-in.

- **Five-minute repair pass.** Studio scans for two failures it used to leave to you: Hermes update leases left behind by a killed install (`.hermes-update-in-progress.<pid>.<hash>.tmp`), and Antigravity IDE plugins whose recorded version no longer matches the files on disk. Dead or expired leases are quarantined under `backups/hermes-markers`, keeping the long-lived `.lock`; a drifted plugin is reinstalled from the marketplace cache and its record corrected. The pass starts 120 seconds after launch and repeats every five minutes.
- **Visible in Diagnostics.** A new External update state card lists every outcome (repaired, waiting, needs a decision) with the file or plugin it touched, updates live through an `agentos://env-repair` event, and offers Repair now. A pass that repaired something raises one coalesced notice and an OS notification; a clean pass stays quiet.
- **Waiting is reported, never silent.** A plugin folder Windows will not release is retried next pass and shown as waiting. A failed copy puts the old install back, and says so plainly when it cannot.
- **A live canary counts as a sign-in.** When a provider's stored state is unknown but its canary is answering inside the trust window, the health check reads it as signed in with canary evidence instead of "Not set up". A known sign-out is never masked.

## What is new in 2.11.0

The Agent Bus records what happened, and a dead claim can no longer pass as active work.

- **Mission tasks close themselves.** Completing, stopping, pausing, cancelling or rejecting a mission now closes its bus task: completed when the work landed, cancelled with the reason otherwise. At start-up the hub also closes tasks whose mission already ended, including retries a running mission no longer tracks. The board gains a Cancelled state with its own dashboard column, and `close_task` is a hub tool every agent can call.
- **Read task history.** The new `list_tasks` hub tool reads every state across the vault, newest first: what was delivered, what was stopped and why, filterable by state, repository, text and date. `recall` cannot see the bus, so agents now check history before re-attempting work that may already exist.
- **Stale claims are flagged.** `fetch_pending_tasks` and `list_tasks` mark any claim sitting in progress for over a week as `stale`, so an abandoned claim is visible instead of reading as activity.
- **An updater feed with every platform.** The four build jobs used to write `latest.json` in turn, and the last job to read could drop another platform (2.10.2 shipped without its Windows keys). A final feed job now writes the union from the release assets and fails when the public feed does not serve the version for every platform.

## What is new in 2.10.2

A Studio installer now has to prove where it came from before it runs, and the audit log stops storing anything that looks like a credential.

- **Signature required on every update path.** Both install paths (the published updater feed and the GitHub API) download the installer's `.sig` file and verify it with minisign against the public key embedded in the app. A tampered installer, a missing signature or a signature made for a different release version is refused, and nothing is installed.
- **Release asset names are validated.** Names that could escape the download folder (`/`, `\`, `:`, `..`) are refused before any file is written.
- **Audit log redaction.** Audit rows pass through the same credential redactor as the rest of Studio, so a token echoed by a tool call or an error message is stored as `[redacted: ...]` instead of in plain text.

## What is new in 2.10.1

Updates that work when GitHub's anonymous API quota is spent.

- **Update check fallback.** When the GitHub API refuses a Studio check (an exhausted anonymous quota returns 403), the published updater feed on github.com supplies the newest version, so the card shows the update instead of "Could not check".
- **Installer verification fallback.** If the API cannot supply the asset digest, the installer is downloaded from the release tag and verified against the published `SHA256SUMS` file, which ships beside every release. Either way the minisign signature ships beside the installer and is verified against the embedded key before anything runs.
- **Honest apply errors.** Pressing Update when the version cannot be confirmed now says "Could not confirm the latest AgentOS Studio version: ... Nothing was changed." It no longer claims the app is already up to date.
- **Quota-friendly focus checks.** A window that regains focus checks at most once every 10 minutes; checks at start and every 3 hours are unchanged.

## What is new in 2.10.0

Attention, a working API catalog, and a skills storefront.

- **Needs attention.** The bell now collects refused tool calls, failed connectors, failed capabilities and audit denials in one panel, with optional Windows alerts. Events coalesce per source with a ten minute quiet period, so a retry loop does not flood you, and an item stays until you mark it read. Choosing an item opens the screen that can fix it.
- **Public APIs.** The public-apis catalog (about 2,700 APIs across 50 categories) is fetched from GitHub, cached on disk and searchable in Code > Public APIs. Filter by category, auth and HTTPS, copy a ready prompt or open the API home page. Agents read the same cache through the new `search_public_apis` hub tool, which never touches the network.
- **Skills storefront.** Skills now has Installed and Discover tabs: search the hub, see the source and trust level for each result, and install without leaving the screen. Update all still runs from the header. The hub is now 26 tools.

No store migration: notices and the catalog cache live in kv and a JSON file.

## What is new in 2.9.0

Programs: one large job becomes 2 to 6 independent threads that run in parallel on your machine and share one memory ledger.

- **A Program is a goal that plans for parallelism.** The threads are ordinary missions, so each keeps its own worktree, branch, review gate, merge gate and the recovery supervisor. The plan rules make independence the default and only order threads when one change would invalidate another.
- **One shared memory.** The brief is the first entry. Any agent posts decisions, findings, gotchas and results with the `program_remember` hub tool; every worker prompt starts with a digest of the pinned entries plus what the other threads learned or shipped. Pin, correct or remove an entry and the next prompt carries it.
- **Results and artifacts that outlive the threads.** A merged thread records a result entry and a `program.thread_result` row in Reports. The vault keeps a readable note at `01_Projects/Programs/<id>.md`, the Export button writes a portable bundle, and Obsidian and the Notion missions board see the work without Studio.
- **Work > Programs.** Create with repositories, done checks and autonomy, approve the plan at Watch, pause and resume the goal, and follow threads, pull requests and the ledger on one screen. The hub is now 23 tools. See [docs/PROGRAMS.md](docs/PROGRAMS.md).

Upgrading from 2.7 or 2.8 migrates the Studio store to schema 16 on first start; the migration only adds the `programs` and `program_memory` tables and a nullable `missions.program_id`.

## What is new in 2.8.0

Studio now recovers from dependency outages by itself, and the GitHub sign-in hold no longer deadlocks.

- **A dependency outage is recorded, probed and replayed.** When the GitHub sign-in breaks or the
  network drops, the recovery supervisor runs on every scheduler pass. It records the outage once
  with its first failure time and puts a **Dependency down** row in Reports with what to run.
- **The sign-in hold lifts by itself.** While the sign-in is down Studio probes `gh auth status`
  every 2 minutes, so a repaired sign-in is noticed without pressing Refresh. It never opens a
  sign-in window on its own; re-authentication stays your action.
- **Work that failed during the outage gets one new attempt.** When the dependency is back, failed
  goals are reopened whole under the same budget rule as the Reopen button, and standalone failed
  missions are queued again with their retry and rejection state cleared. One retry per outage,
  never more, and a **Recovered** row in Reports names what was queued again.
- **Pause still wins.** The supervisor does nothing while the fleet is paused, and it never runs a
  worker outside a mission.

## Programs: one large job, many threads

Claude Projects splits a big job into cloud threads that only find each other at merge time. A
Program does the same split on your machine, where the work actually lives.

- **The planner splits for parallelism, not for count.** The brief becomes 2 to 6 threads that name
  their files and do not overlap; the plan rules make independence the default and only use an
  ordering when one piece truly blocks another. Every thread is an ordinary mission underneath, so
  it inherits its own worktree and branch, the review gate, the merge gate and the recovery
  supervisor unchanged.
- **One memory ledger, written and read by everyone.** The brief is the first entry. Any agent adds
  decisions, findings, gotchas and results with the `program_remember` hub tool; each entry is
  stored with its author and thread, and every worker prompt starts with a digest of the pinned
  entries plus what the other threads already learned or shipped. Pin what must never be missed,
  correct an entry in place, or remove it: the next prompt carries the correction.
- **Memory survives the threads.** When a thread's pull request merges, the gate writes a result
  entry and a `program.thread_result` report row. The program keeps a plain Markdown note at
  `01_Projects/Programs/<id>.md` in the vault with the brief, the threads and their pull requests,
  the memory by kind and the exchange timeline, so Obsidian shows it without Studio, and the Notion
  missions board lists every thread with its program named in the goal. The Export button writes a
  portable bundle to `01_Projects/Programs/Exports/`.
- **Anything that speaks the bus can join.** `list_programs`, `get_program`, `program_remember` and
  `program_export` are hub tools, so a thread, a cron job or Hermes can read the board and post to
  the ledger without opening the window. Reads are open to every caller; writes only happen as the
  verified agent.
- **Work > Programs.** Create a program with its repositories, done checks and autonomy; approve the
  plan at Watch, then follow threads, pull requests and the ledger on one screen. Pause and Resume
  move the goal behind it, and the threads pause with it. See [docs/PROGRAMS.md](docs/PROGRAMS.md).

## What is new in 2.7.0

A dead GitHub sign-in stops the fleet instead of failing every run, and quiet repository chats tidy themselves.

- **A dead GitHub sign-in names itself and holds work.** Studio reads the actual `gh` failure (invalid
  keyring, bad credentials, HTTP 401, invalid token, authentication failed), records it, and shows one
  "GitHub: sign-in expired" notice in Today that opens the GitHub view. While the marker is set the
  scheduler starts no new mission and skips automatic review, because no worker could push or read a
  pull request. The first working `gh` call clears the marker and queued work resumes on the next pass.
- **`gh auth status` is allowlisted.** The app can check the sign-in without a permission prompt.
- **Idle repository chats archive themselves.** The orchestrator pass archives the chats of a
  repository that has gone quiet, leaves pinned chats, chats filed by hand, unfiled chats and running
  worktrees alone, records a report, and Today shows how many were archived today.

## What is new in 2.6.10

Every view carries one job, and the cleanup pass removes the leftovers.

- **Today is the daily loop.** One fleet pause in the status bar, one Running agents list, goal
  rows that open the goal in Goals, and the digest and report tiles live on Reports.
- **Reports page instead of one long feed.** Reports loads 50 rows, shows "50 of 60 reports", and
  a Show 50 more older reports button brings the next page in. The summary tiles filter the feed
  when clicked and clear when clicked again, and the digest schedule lives here next to the feed.
- **Agent packs moved to Capabilities.** The installed packs card now sits under Capability packs
  on Capabilities, where packs are installed, and the Agents screen only shows the registry, its
  strengths and one quota summary per agent.
- **One replay toolbar on the Timeline.** Previous, Replay and Next are a single segmented
  control with the handoffs and asks filter beside it; Export is an icon button.
- **The Prompts project filter sets the draft.** Choosing a project in the saved list also sets a
  new draft's project, so Draft from the project reads the project you just picked.
- **Fleet sync needs a selection.** Sync Constitution stays disabled until repositories are
  ticked, and the Last sync card has a Dismiss button.
- **Computer Use reports a failed read.** When the activity log cannot be read the view shows an
  error card with Retry instead of "Hermes has not used the computer yet".
- **Setup leads with its title.** Setup starts with the 1-Click Setup heading, the Windows login
  checkbox and Re-check, and one primary button: Set up everything, or Repair what is broken when
  everything passes.
- **Diagnostics filters the log.** The log header has a filter box and shows "2 of 5" while a
  filter is active.

## What is new in 2.6.9

The board tells you the truth, and the shell is calmer.

- **The Agent Bus and Missions board say why work is not running.** A queued mission the
  scheduler deferred now shows the time and the reason ("waiting until 11:00 PM: the flat
  subscriptions are out of headroom"), a mission the scheduler is still trying says so, and
  automations off is named. The reason comes from the deferral the scheduler already writes,
  so nothing new is stored.
- **Search and status filters on both boards.** Filter missions by All, Waiting, Running,
  Review, Blocked and Finished with live counts, or search by id, goal, repository and agent.
  The Agent Bus gets the same search, a "No match" empty state and a worker count.
- **One clear action per task card.** Cards lead with Run in Hermes (or the assigned agent), a
  Running chip, or Spec and logs; run in the other agent, move state and open logs sit behind a
  More actions menu.
- **A seven-place rail and a larger type floor.** Today, Chat, Work, Fleet, Code, Brain and System
  each carry one job, the items inside a place appear as a labeled list instead of an icon row,
  and the smallest text was raised to 11px so it reads at a normal viewing distance.
- **Quota waits are released when the lane reopens.** The scheduler revalidates a deferral each
  pass and clears it once headroom returns, instead of always waiting out the full window.

## What is new in 2.6.8

Artifacts are built from a description, not from templates.

- **Describe an app and a headless agent builds it.** Code, Artifacts > New artifact takes a name
  and a brief; Antigravity (default), Claude Code or Hermes researches the brief with web search
  and the hub memory tools, then answers with a complete HTML, CSS and JavaScript app. There are
  no templates. Studio validates every path and file, writes the set to a staging folder, runs the
  full publish check, and only then creates the artifact, so a refused answer leaves nothing
  behind.
- **A selection customizer.** Select any element, describe the change, and a headless agent
  answers with an exact patch you review before Studio writes it.
- **Pages publishing with a publish check.** Broken tags, missing assets, placeholder text,
  banned dashes and localhost URLs are refused before anything reaches the GitHub Pages site,
  which keeps a gallery and a URL per app, with per-artifact data kept in the browser.
  [docs/ARTIFACTS.md](docs/ARTIFACTS.md) covers the customizer, the check, install, publishing
  and custom domains.

## What is new in 2.6.7

Stopped and failed work is no longer a dead end.

- **A stop pauses instead of failing the goal.** A `stop` answer pauses the mission and its goal,
  so the queued siblings that used to be cancelled with it keep their state. Resume goal returns
  the goal to running, and each paused mission resumes on its own. Only budget, planner and
  done-check stops still fail the goal.
- **Failed goals reopen in capped rounds.** When nothing else is queued, the scheduler reopens one
  failed goal per pass, oldest first and one per repository, with the previous round cleared and
  the spend kept. Each goal gets one automatic round; the Reopen button on a failed goal queues
  every failed mission at once. `AGENTOS_REOPEN_BUDGET` (`<goals>/<missions>`, default `1/6`) caps
  an automatic pass. [docs/GOALS.md](docs/GOALS.md) has the full rules.

## What is new in 2.6.6

One subscription going dark no longer stops the fleet.

- **Any working provider can take the work.** Every chooser (mission start, assignment, council
  seats, asks, automation reassignment, stuck handoffs, automatic review) now asks one question:
  can this agent take work right now? An agent whose organization disabled Claude subscription
  access, or whose plan is spent, is skipped instead of being picked and failing.
- **Reviews fall through instead of failing the mission.** The automatic reviewer tries the next
  usable agent on another provider, then the same family. A reviewer that is revoked or rate
  limited is put aside with its reason and does not count as a failed review. Only the second real
  failure blocks the mission.
- **The board stops naming a default reviewer.** Agent review asks the backend who can judge now,
  the owner's Approve and Reject record the verdict as `owner`, and the Agents cards show
  `unavailable` with the reason until a turn succeeds or you read the cards again.

## What is new in 2.6.5

Two retry loops that burned GitHub calls and agent runs every few minutes are gone.

- **A reviewer that keeps failing is blocked.** The scheduler marked a review `running` the moment
  it started one, and that marker erased the round's failure count, so a mission whose reviewer
  could not run was reviewed again ten minutes later, for ever. The count now survives the start
  marker: the second failure blocks the mission with the reason, which is the escalation the goal
  rules already describe.
- **A merge that keeps failing backs off.** An approved pull request that cannot be merged (a
  conflict, a protection rule, a gate blocker that persists) was retried on every scheduler pass:
  one `gh` call and one audit row every few seconds, thousands a day, with nothing to show for it.
  Failures are now recorded per mission (kv `mission.mergefail.<id>`) and retried after 5 minutes,
  30 minutes, 2, 12, then 24 hours. A successful merge clears the record, the reason and the next
  wait are written to the timeline, and the manual Merge button is never delayed.

## What is new in 2.6.4

Finished work reaches GitHub even when the worker does not.

- **Delivery on worker exit.** When a mission worker exits without calling `complete_task`,
  Studio reads its branch: commits ahead of the base are pushed and opened as a pull request, and
  only then is the task completed. A branch with uncommitted edits or no changes leaves the task
  open for the stuck retry, and the note names the denied command from the output tail. Nothing a
  worker produces is left sitting only on a local branch.
- **Shadow never answers a missing pull request.** `no_pr` joins `budget`, `destructive` and
  `merge_allow_list` as a class Shadow refuses, so a completion with no pull request waits for a
  real decision instead of being retried away.
- **The brief demands the push.** Mission instructions now say to commit and push even when
  `gh pr create` fails, because Studio opens the pull request from the branch.
- **Fewer self-inflicted denials.** Headless workers may run `rg`, `gh search` and read another
  repository's README through `gh api repos/*/readme`, read-only calls that previously ended a run
  at the first use.
- **Nothing grows without a bound.** A long-lived task reaches its worker as its head and tail
  (12,000 characters) with a trim marker, worker logs rotate at 5 MB and the drawer reads the last
  256 KB, and the store prunes audit rows and answered escalations after 30 days and agent events,
  context events and the memory ledger after 90 days. Open questions are never pruned.

## What is new in 2.6.3

The scheduler no longer leaves work in the queue for ever.

- **Oldest mission first.** Queued missions start in the order they last changed, so a busy
  repository cannot starve the mission that has waited longest for its slot.
- **Dead queues stop with their goal.** A queued mission whose goal was failed or done can never
  start, so the tick stops it with the goal and records the reason instead of leaving it in the
  queue.
- **Stop answers always land.** A stop escalation answer now blocks before it cancels, so it takes
  effect even when a retry restarted the mission while the question waited.
- **Start failures are visible.** Three refused starts write one `mission.start_failed` row to the
  Reports feed; a start that works clears the count.
- **Workers can run their own checks.** Headless workers get the goal's command checks and the
  repository's build runners (npm, pnpm, yarn, bun, cargo, go, python, dotnet) in their allowlist,
  still limited to named runners, never a general shell.
- **Verification resumes.** A goal left in `verifying` by a closed app or a check error is picked
  up again, and a running mission whose bus task vanished is requeued once and then blocked.

## What is new in 2.6.2

A Studio update is now one click and a short restart, not a wizard.

- **Silent install on Windows.** The saved setup runs with `/S /R`: it closes the old window,
  installs over it and starts the new version by itself. The destination page, the "Do not
  uninstall" page, the "Studio is running, kill it?" dialog and the Finish page are all gone, and
  the relaunch no longer depends on the installer's own checkbox. A failed install keeps Studio
  open and names the installer in the error.
- **The update shows in Reports.** The installer launch writes an `update.started` row before the
  old window closes, so a silent update is still visible in the feed after the restart.
- **macOS and Linux** keep the existing download, install and explicit relaunch path.

## What is new in 2.6.1

The orchestrator stops cycling stuck work on the same agent.

- **Stuck missions move to a different executor.** A `stuck` escalation (a mission blocked after
  its retry, including one that keeps finishing without a pull request) was answered with its safe
  answer, which stopped the mission and failed its goal. Now the orchestrator answers `retry` and
  moves the mission to another usable headless executor, clearing its retry and no-PR counters, so
  the work gets a real second and third chance on a different agent. After two orchestrator answers
  the safe answer stands, so one failing mission cannot retry forever. Each reroute is a report row.

## What is new in 2.6.0

An orchestrator that keeps the fleet moving without you, a report feed to read instead of a queue to work, and one update path that no longer stalls.

- **Orchestrator.** A pass runs after every scheduler tick. It answers routine escalations on your
  behalf, routes queued missions to an agent, and unsticks running missions that never got a task
  id: retry once, then block with the reason, so nothing sits in Running forever. Status is one
  call: enabled and paused state, running, queued and blocked counts, auto-answers today, and the
  short list of things that genuinely need you. The only escalations it passes to you are the ones
  that would destroy production data or need credentials. Turn it off from Today or Goals.
- **Reports feed.** Every step the fleet takes is now written to a `reports` table: mission started,
  routed, reviewed, merged, blocked and unstuck, start failures, escalations the orchestrator
  answered, autonomy passes, digests, fleet reports and applied updates. A new **Reports** view
  under Work is a read-only feed with kind and repository filters, a "since you last looked"
  summary whose repository tiles toggle the filter, and unread counts, which drive the new badge on
  the Work icon. Reading it marks it read. The digest schedule and **Send now** sit here too.
- **Today leads with the orchestrator.** The "Waiting on you" card is gone. Today shows the
  orchestrator's state, its running, queued, blocked and answered counts, the schedule (digest
  times, next Studio check, the weekly ship), the work that is in flight now, and a link into the
  reports feed. A goal row opens that goal in Goals. Goals keeps a **Needs you** card for the Law 1
  escalations the orchestrator will not answer, plus the goals you chose to hold.
- **Update flow fixed.** Applying an update no longer asks for an approval object, so the path is
  the same from the banner, the StatusBar chip and the Update Center: one click, download, verify,
  install, relaunch. AgentOS Studio checks on start, every three hours and when the window regains
  focus (throttled to once a minute). A new auto-apply policy sets what updates itself:
  `cli` (default) keeps Hermes, Claude Code, the Antigravity and Qoder CLIs and every Hermes plugin
  current and lets Studio wait for a click, `all` also installs and restarts Studio, `off` waits for
  a click on everything. A plugin that fails its batch update is retried on its own, so one broken
  plugin no longer holds the rest. Studio updates now run the installer, wait for it, start the
  installed exe and exit the old process, which is what makes an in-place update complete instead
  of leaving two windows.

## What is new in 2.5.0

Runs you can replay anywhere, and work that keeps moving when the network does not.

- **Replayable run exports.** Export writes a mission's full record to
  `04_Agent_Engine/runs/<id>.md` in the vault: the prompt and acceptance criteria, the provider next
  to the model, the reviewer verdict and note, the pull request, the step count, metered cost and
  duration, and every timeline step with its agent, tool calls and results. Every text field is
  redacted first, the mission id is validated before it becomes a file name, and the write goes
  through the same vault writer as every other note, so the traversal guard and the atomic write
  apply.
- **Offline mode pins a local model.** When the network is gone and Ollama has a model pulled,
  Studio switches Hermes to that local model through the provider switch it already verifies, keeps
  the scheduler and the stuck watchdog running, and puts the previous provider back when the
  network returns. The previous provider is kept in the store, so a restart mid-episode still
  restores, and if you switch providers during the episode the record is dropped and your choice
  stands. The banner states the live condition and offers one control: turn automatic pinning off.
- **One rule for "can work run".** The scheduler gate and the stuck watchdog share a single rule,
  the network is up or a local model is pinned, so with no network and no local model nothing new
  starts and nothing is marked stuck, exactly as before.

## What is new in 2.4.0

Self-healing reaches the fleet, and the Update Center covers every tool that runs it.

- **Blocked work repairs itself through the scheduler (S2.1).** When the doctor finds a blocked
  mission whose recorded failure was its model or provider, not its work, it asks the scheduler to
  queue it again. The scheduler still decides: a paused fleet, automations off, a spent metered
  budget, a held goal, a lane deferral or a spent retry budget all leave the card blocked. Routes
  and provider settings are never changed, no worker is reclaimed and no worktree is archived.
- **Recorded failures drive the verdict.** Diagnostics now separate a model or provider stop from
  work that genuinely failed. In the agentos-studio board recorded on 2026-11-23, the two cards
  from the 2026-11-17 Gemini episode (`No reply` and `entitlement is exhausted`) are queued again,
  while the three cards waiting on owner input stay blocked and are shown for review. The replay
  test reads the captured rows; it does not invoke Hermes.
- **Every tool in the Update Center.** The Antigravity CLI (GitHub releases plus `agy update`), the
  Qoder CLI (npm `@qoder-ai/qodercli` plus `qoder update`) and every Hermes plugin now have their
  own card, next to Hermes, Claude Code and Studio. The plugins card lists each plugin with its
  installed and available version instead of one summary line. Checks run at start and every 3
  hours, and a source that could not be reached is retried after 15 minutes.
- **Live diagnostic acceptance still needs its own run.** The isolated `doctor-*` profile test
  stays ignored until an owner-authorized session provisions the throwaway profile; see
  [the S2 checklist](docs/SELF-HEALING.md#s2-fleet-doctor-240).

## What is new in 2.0.1

Self-healing providers and a fleet that no longer stalls silently.

- **Provider auto-heal.** Broken pipes, timeouts and upstream 5xx errors are classified as provider failures. Every health check troubleshoots unhealthy providers on its own (enable a disabled plugin, refresh and reset credentials, learn spent models) with a 15 minute cooldown, marks a provider that cannot be restored as degraded for 30 minutes so the quota grid steers missions to a healthy fallback, and logs every action. Connections has a Troubleshoot & fix button and the recent actions. An empty credential pool is never reported as fixed.
- **Transient provider errors are retried.** Missions that die on a broken pipe, connection reset, 502, 503, 504 or an overloaded provider get a fresh attempt instead of an escalation.
- **Repositories that disallow squash merges.** The merge gate falls back from squash to merge commit to rebase only when GitHub rejects the method (Vigil).
- **Opt-ins merged on GitHub are seen.** A repository that reads as not opted in is fetched again every half hour, so an opt-in merged outside Studio starts its plan goal instead of sitting idle.
- **Finished work no longer waits on a stalled kanban review.** A worker that asked for review whose kanban review never starts goes to Studio's reviewer after 30 minutes, and dispatcher guard events no longer count as worker activity.

## What is new in 2.0.0

Completes the Beyond roadmap (docs/BEYOND.md) from Shadow Kone and the Dreaming Brain to Proof-carrying Work, Ouroboros, and Agency in a Box.

- **Shadow Kone judge and voice escalation (B1.6, B1.7).** Novel questions are judged against constitution rules, and urgent blocks can trigger an opt-in voice call via Hermes outside quiet hours.
- **Quota forecast and Dreaming Brain proof (B2.6, B2.7, B3.2, B3.4).** Per-lane login forecast, near-duplicate memory merging, and a proof-of-learning chart.
- **Public proof ledger and prove-it probes (B5.3, B5.4).** Anonymized public ledger for public repositories with Ed25519 verification on the website (`/verify/` and `/api/ledger`), plus git commit and clean-tree probes in receipts.
- **Ouroboros candidate releases and weekly ship (B6.2, B6.3).** Automated candidate installer build/verify/PR flow and weekly ship summaries sent to the owner's phone, including goals finished, paused or failed in the last 7 days.
- **Agency in a box (B7.1-B7.4).** Client intake (`/intake/` and `POST /api/intake`), scorecard-based quotes with owner phone approval, GitHub repository invitation handling with `ask` autonomy enforced, and delivery reports with signed receipts.

## What is new in 1.6.1

- **Antigravity DirectSDK support.** AgentOS Studio now uses `antigravity-subscription-directsdk` as the primary Antigravity provider across quota reading, provider health, usage, and Time Machine replays, while keeping `antigravity-oauth` as a fallback.

## What is new in 1.6.0

- **Proof of every merge.** Each merge the gate makes leaves a receipt: the reviewed commit, the merge commit, every CI check, who did the work and who approved it, the verify result and the spend. Receipts are hash-chained and signed with a key made on your machine, so changing, deleting or reordering any of them is caught. Safety: Proof of every merge, with Verify the chain.
- **Fences for the fleet working on Studio itself.** On the Studio repository the gate sends back any pull request that touches the CI and release workflows, the agent rule files, dependencies, the updater config, capabilities, or the gate, merge, receipt, Shadow, budget and fence code. A Studio mission starts only when no other Rust build runs on the machine.

## What is new in 1.5.1

Fixes found by running 1.5.0 on the live fleet.

- **Refused models are avoided.** The quota grid now reads Hermes' own log for models a provider refused for billing or credits, including refusals a fallback covered, and keeps workers off them for 5 hours. Before, it only learned from mission errors and missed an Antigravity outage that refused every Gemini model.
- **The time machine measures models, not outages.** A model being refused is not replayed, and a replay that hit a refusal mid-run is requeued instead of scored. A new context-size variant (such as a [1m] model) is measured as its base model, once.

## What is new in 1.5.0

Beyond phases B3 and B4 (docs/BEYOND.md): the fleet learns from its work and measures new models on it.

- **Playbooks.** What the fleet learned in a repository (conventions and gotchas from every reviewed mission) is ranked and delivered to every worker that starts there, Hermes workers included, who received none of it before. A generated Playbook.md per repository in the vault is rewritten each night, and Today shows what was learned in the last day.
- **The time machine (Brain tab).** Approved missions are a benchmark set. A new model on your Claude or Antigravity subscription is replayed on three of them, in a sandbox that never pushes, and scored on the tests and a second agent's review; the scores feed the model router. One replay at a time, at most six a day, never on a metered provider.

## What is new in 1.4.0

The first release of the Beyond roadmap (docs/BEYOND.md): a fleet that does not wait on its owner.

- **Shadow Kone (Autonomy screen).** When you have answered the same kind of question the same way three times in a row, or set a standing answer, Shadow answers it for you after a window (10 minutes by default). It tells you on Today and on your phone first, your own answer inside the window always wins, and it never answers a budget, a destructive approval or a merge outside the allow list. Design: docs/SHADOW.md.
- **The quota grid (Agents screen).** Hermes' primary and fallback models as lanes, each open or closed from live quota. A model that runs out of credits or entitlement is avoided for 5 hours; a Hermes mission runs on the first open lane, or waits for the soonest reset instead of failing.
- **Nothing waits on a crash.** A worker lost to its provider (a spent fallback, a lost managed worker, a gateway failure) is retried instead of escalated; a goal whose planner failed is planned again after 5, 15 and 45 minutes.
- **The fleet keeps running with the window closed.** Closing Studio hides it to the system tray; the tray opens it, pauses or resumes the fleet, or quits.

## What is new in 1.3.0

- **Pause and resume missions without cancelling.** Running missions can be paused (halting kanban or stopping the bus worker while keeping the worktree and progress) and resumed back into work or review.
- **Markdown run export.** Export any mission's prompt, acceptance criteria, provider and model, reviewer verdict and note, pull request, step count, cost, tool calls, and results to `04_Agent_Engine/runs/<id>.md` in the vault, with secrets redacted.
- **Eval-gated model scorecards (Providers, Model layer).** Scorecards combine real mission approval rate and cost with evaluation replays per role, provider, and model, and gate folder default promotions on at least 3 improving eval replays.
- **Antigravity reviews with PR context.** Antigravity reviewers can read the pull request diff and history when answering review questions.

## What is new in 1.2.9

- **Explorer (Code, Explorer).** A read-only window into any repository and the worktree each mission works in: the file tree, a code viewer with syntax highlighting, search, and the working changes with their diffs. Pick lines and ask about them in Chat, or open the file in VS Code at that line. Chat's header has a Files button that opens the chat's folder here.
- **A model that stops replying no longer blocks work.** When a Hermes worker stops because its model failed (a usage limit, a fallback that sent no reply or a broken tool call), the mission is queued again for a fresh attempt on the primary model, up to twice, before it asks you.

## What is new in 1.2.8

- **Antigravity (OAuth) in Chat and full provider descriptions.** Pick your Antigravity subscription directly in the Chat provider switcher (no API key needed), and read full provider descriptions without clipping.

## What is new in 1.2.7

- **Sessions filed by repository.** Every Hermes session that worked in a repository (a chat, a mission, a review, a kanban task, the CLI) is filed under that repository's folder in the sidebar, created on first sight in a Repositories workspace.
- **Antigravity's model.** Pick the Gemini model Antigravity workers and reviewers run on (Work, Agents). Each model has its own quota, so when one runs out another keeps working.
- **Real reset times.** When a provider says when a limit resets, Studio waits exactly that long before sending work back.

## What is new in 1.2.6

- **Usage limits do not stop the fleet.** When an agent hits its plan's limit (Claude's 5-hour window, for example), its mission goes to the next free agent at once, and new work goes elsewhere until the limit resets. A worker that goes quiet is retried on a different agent.
- **Offline mode.** With no network and no local model, nothing new starts and nothing is marked stuck; work resumes when the network returns. When Ollama has a model pulled, Studio pins it in Hermes and keeps queued work running until the network returns, then restores the previous provider. The status bar and banner say which.
- **Failed goals restart.** An opted-in repository whose goal failed starts a fresh goal for what is left, at most twice a day.
- **Fix.** No false "Hermes did not finish within 4s" warning at launch.

## What is new in 1.2.5

- **Fix.** A repository's policy (merge allow list, tools, roles) is read from what is merged on GitHub, so an old or diverged local checkout no longer makes an approved pull request wait for you.

## What is new in 1.2.4

- **Workers can read the facts.** Mission workers may run read-only GitHub queries (repositories, issues, releases, CI runs), and Opt in allows each repository's own build and test commands.
- **No dead ends.** A worker that reports done without a pull request is retried once with another agent, then the goal asks you; nothing waits in review with nothing to review.

## What is new in 1.2.3

- **A direction per repository.** Opt in with a standing direction ("keep the design, update the content"); every goal carries it and the reviewer enforces it.
- **Fix.** The reviewer saw only the first 12,000 characters of a diff, so on a pull request with a large doc first, it rejected correct code it never saw. Diffs are now fitted per file with code first, and every changed file is listed.

## What is new in 1.2.2

- **Opt-in that sticks.** Autonomy reads a repository's opt-in from GitHub, where Opt in merges it, and keeps a clean checkout of the default branch current so the merge gate sees it.

## What is new in 1.2.1

- **Every repository, not only projects.** Work, Autonomy lists every git repository under the scan roots, and Opt in makes it a Hermes project first.

## What is new in 1.2.0

- **Prompts that hand work on.** Work, Prompts writes a prompt from what Studio knows about a project (commits, open tasks and phases, missions, pull requests, AGENTS.md, the project note, or a Hermes session to carry forward), checks it, sharpens it, and hands it to Claude Code, Antigravity, Qoder, Cursor, Claude Desktop or any chat app. Every prompt is saved with its project and every version is kept. See [docs/PROMPTS.md](docs/PROMPTS.md).
- **Repositories that keep themselves busy.** Opt a repository in and it keeps docs/agentos/PHASES.md and TASKS.md; Studio keeps one goal in flight for it, agents open a pull request per task, the review gate merges it, and the repository and the vault get a report. See [docs/AUTONOMOUS-REPOS.md](docs/AUTONOMOUS-REPOS.md).

## What is new in 1.1.1

- **Connections that stay working.** Setup shows whether each subscription Hermes runs on can run right now (signed in, plugin on, usage limit with its reset time, recent failures, a fallback chain), with the one command that fixes it; a provider in use that stops raises a bell item and a Windows notification. See [docs/CONNECTIONS.md](docs/CONNECTIONS.md).
- **Updates you do not miss.** Hermes plugins (the Claude and Antigravity providers) are checked with Hermes, Claude Code and Studio; checks run at start, every 3 hours and on window focus (at most once every 10 minutes), and retry in 15 minutes when a source was unreachable.
- **Fix.** A signed-out Claude no longer reads as connected.

## What is new in 1.1.0

- **Set up everything.** One button on Setup installs every missing tool after a single admin prompt (winget on Windows, Homebrew on macOS, pkexec on Linux), then Hermes, the vault and the hub, then opens the sign-ins. See [docs/ONE-CLICK-SETUP.md](docs/ONE-CLICK-SETUP.md).
- **More apps.** Claude Desktop, Cursor, VS Code, Windsurf and Codex get the hub, read-only, and follow every update.
- **Notifications.** A bell lists every question, finished goal, blocked mission and review, plus a running goal whose missions are all paused and a finished mission whose merge keeps failing, each linking to its screen, with Windows alerts you can switch off. Rail badges now say what they count.
- **Fix.** `hermes verify` never runs in your own checkout (#117).

## What is new in 1.0.0

The first public release. Download it from https://agentos-studio-website.erictshivhinda.workers.dev
or from [Releases](https://github.com/konethegreat/agentos-studio/releases/latest).

| Area | 1.0.0 |
|---|---|
| Home | Today: what waits on you, what runs and what it costs, the last digest |
| Safety | Tool permissions per agent and project, unattended worker profile, budgets with a hard stop, constitution gate, merge policy |
| Capabilities | One index of every skill, plugin, agent and MCP server; signed packs with trust tiers; skill bridge; agent packs; browser runtime |
| Context | A context ledger of every compaction, with a per-mission context file in the worktree |
| Extensions | Hook, command and MCP bundle packs run only in a scoped sandbox, behind approval, with an audit log |
| First run | No owner-specific setup; install instructions for unsigned builds; docs for new users |

## What is new in v0.3.0

| Area | v0.2 | v0.3 |
|---|---|---|
| Terminal | Line-based command runner | Real PTY terminals (interactive Hermes, Hermes TUI, Claude Code, shell) next to the runner; "Continue in terminal" for any chat |
| Organisation | Flat session list | Workspaces > folders > sub-folders > chats, drag and drop, pins, tags, archive, attachments, folders mapped to repos and Hermes projects |
| GitHub | Token helper for the GitHub MCP server | Full GitHub view: PRs, reviews, merges, issues, Actions, branches, commits; `/gh` in chat; "Ask Hermes" hand-offs |
| Updates | None | Update Center for Hermes, Claude Code and Studio with notifications, changelogs, skip and snooze, backups and rollback |
| Safety | Ad-hoc confirms | Permission policies enforced in Rust, approval modal, audit log |
| Navigation | Sidebar | Command palette (Ctrl+K), Alt+1 to Alt+9, tooltips on every new control |

Design docs: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (diagram, components, data model), [docs/ROADMAP.md](docs/ROADMAP.md) (phases, and what each depends on), [docs/BEYOND.md](docs/BEYOND.md) (after 1.3: Shadow Kone, the quota grid, the dreaming brain, replay, proof-carrying work, Studio building itself and the agency), [docs/SELF-HEALING.md](docs/SELF-HEALING.md) (after 2.0: providers and stalled work that repair themselves), [docs/ARTIFACTS.md](docs/ARTIFACTS.md) (small web apps built in Studio: preview, install, and the GitHub Pages site), [docs/SHADOW.md](docs/SHADOW.md) (Shadow Kone: answers you have already given, with a window to overrule), [docs/PARITY.md](docs/PARITY.md) (capability scorecard against the tools users compare us to), [docs/MODEL-ROUTER.md](docs/MODEL-ROUTER.md) (design for automatic model selection in v0.6.0), [docs/PUBLIC-APIS.md](docs/PUBLIC-APIS.md) (the public-apis catalog in Studio and `search_public_apis`), [docs/adr/0001-v0.3-stack.md](docs/adr/0001-v0.3-stack.md) (stack changes and what was refused). User guides: [docs/CHAT.md](docs/CHAT.md) (chat over ACP, approvals, plan first, forks), [docs/ROUTING.md](docs/ROUTING.md) (how a mission's model is chosen), [docs/NOTION.md](docs/NOTION.md) (publishing, inbox, and the two-way missions and goals boards), [docs/COMPUTER-USE.md](docs/COMPUTER-USE.md) (what Hermes did on the desktop), [docs/AGENTS.md](docs/AGENTS.md) (the agent registry, handoffs, asks, council, assignment and the run timeline), [docs/QODER.md](docs/QODER.md) (installing the Qoder CLI, hub MCP connection, sign-in and headless runs) and [docs/GOALS.md](docs/GOALS.md) (one sentence in, finished work out: goals, autonomy levels, escalations and the digest).

## What is new in v0.2.0

| Area | v0.1 | v0.2 |
|---|---|---|
| Talking to agents | Fire-and-forget missions | Streaming chat with session history, resume, tool cards, code Apply, slash commands |
| Model choice | Whatever `hermes model` set | Visual switchboard for 8 providers with key storage, model lists and live tests |
| MCP | Wire `agentos-hub` into four tools | Manage every server in every agent, catalog, native latency and tool inspection |
| CLI access | External terminal | Terminal drawer inside the app |
| Status | 6-pillar health pill | Live heartbeat: Hermes version, provider, model, MCP servers |

## How it fits together

```mermaid
flowchart LR
    subgraph Studio["AgentOS Studio (Tauri v2)"]
        UI["React 19 UI<br/>Chat Studio - GitHub - Artifacts - Updates - Safety - Mission Control<br/>Control Plane - Fleet - Constitution - Terminal (xterm.js)"]
        Core["Rust core<br/>hermes_engine - chat_stream - pty - updates - org - github<br/>permissions - mcp_manager - cli_runner - bus - fleet"]
        UI <-- "invoke / events" --> Core
    end

    Hub["agentos-studio --mcp-stdio<br/>(agentos-hub MCP server)"]
    Vault[("Obsidian vault<br/>02_Agent_Bus - 03_Memory - DASHBOARD.md")]
    HermesHome[("Hermes home<br/>config.yaml - .env - state.db")]

    Core -- "stream-json chat turns" --> Hermes["Hermes"]
    Core -- "stream-json chat turns" --> Claude["Claude Code"]
    Core -- "sessions (SQLite), settings" --> HermesHome
    Core -- "interactive PTY" --> Hermes
    Core -- "gh --json" --> GH[("GitHub")]
    Core -- "workspaces, policies, audit" --> StudioDb[("studio.db")]
    Core -- "MCP registry + native probes" --> Configs[("~/.claude.json - ~/.qoder/settings.json<br/>~/.gemini/config/mcp_config.json")]
    Core -- "read/write + notify watcher" --> Vault
    Hub -- "tasks + memory" --> Vault

    Hermes -- "MCP stdio" --> Hub
    Claude -- "MCP stdio" --> Hub
    Qoder["Qoder"] -- "MCP stdio" --> Hub
    AG["Antigravity"] -- "MCP stdio" --> Hub
    Hermes -- "provider of your choice" --> LLM[("Claude subscription - OpenRouter - Gemini<br/>Anthropic - OpenAI - DeepSeek - Nous - Ollama")]
    Hermes -- "Notion MCP" --> Notion[("Notion")]
```

The vault is the single source of truth for work: every task is a Markdown file with YAML frontmatter that moves `Pending/ -> In_Progress/ -> Completed/`, or to `Cancelled/` when an attempt is stopped, failed or replaced. A mission that ends always closes its bus task, and the scheduler reconciles at start-up, so an agent never claims work that is already over. Every tick (and the minute scheduler when Automations are off) runs the bus rules pass: a pending task older than `bus.stale_hours` (kv, default 24 hours) assigned to a headless agent that is not ready (not installed, out of quota or disabled) moves to a ready headless agent through `reassign_pending`, which records `reassigned_from` and logs the reason; when no ready headless agent is free the task stays with its assignee and the digest lists it under **Bus**. Tasks assigned to a human are never moved; Qoder is treated as a headless agent and judged by whether `qodercli` is installed. On the same tick the goal supervisor writes a deterministic verdict for every active goal to kv `goal.verdict.<id>` (done when the checks passed, continue while open work exists, pause when the budget is spent, the reopening round is used with nothing queued, or no work is open and the checks failed), shows it on the goal in Work > Goals, and asks a headless agent for an advisory answer only when the facts conflict (for example approved green pull requests with nothing running or queued). Hermes stays the source of truth for conversations and settings: Studio reads its files directly and changes them through the `hermes` CLI, so Hermes's own validation always runs.

## Download

Grab the latest installer from the [download site](https://agentos-studio-website.erictshivhinda.workers.dev)
or from [Releases](https://github.com/konethegreat/agentos-studio/releases/latest):

| Platform | File |
|---|---|
| Windows 10 / 11 | `AgentOS.Studio_<version>_x64-setup.exe` (NSIS) or `_x64_en-US.msi` |
| macOS | `_aarch64.dmg` (Apple Silicon) or `_x64.dmg` (Intel) |
| Linux | `.AppImage`, `.deb` or `.rpm` |

Builds are not code-signed with a paid certificate, so Windows SmartScreen asks for confirmation
on the first launch: click **More info**, then **Run anyway**. Every release also attaches
`SHA256SUMS-<platform>.txt` so you can compare the hash of the file you downloaded.
[docs/INSTALL.md](docs/INSTALL.md) has the exact clicks for SmartScreen and Gatekeeper, the
Smart App Control note, and the hash commands for each platform. Every `v*` tag is built for all
three platforms by [`.github/workflows/release.yml`](.github/workflows/release.yml).

New here? [docs/GETTING-STARTED.md](docs/GETTING-STARTED.md) goes from download to a finished piece
of work in ten minutes. [docs/GLOSSARY.md](docs/GLOSSARY.md) explains the words,
[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) covers the logs and common failures, and
[docs/PRIVACY.md](docs/PRIVACY.md) lists what stays on your machine, and
[docs/CONNECTIONS.md](docs/CONNECTIONS.md) explains how Studio keeps your subscriptions working, and
[docs/PROMPTS.md](docs/PROMPTS.md) how to hand work to another agent or app with a saved prompt.
[docs/AUTONOMOUS-REPOS.md](docs/AUTONOMOUS-REPOS.md) explains how opted-in repositories keep themselves busy.
[docs/OVERHAUL-2026-12.md](docs/OVERHAUL-2026-12.md) is the autonomy and memory overhaul plan,
with the research compared against what the code already does.
[docs/UPGRADE-2026-12.md](docs/UPGRADE-2026-12.md) is the update, Antigravity usage, model
routing and Qoder plan that followed it.

## Build from source

Prerequisites: [Rust](https://rustup.rs) (stable), Node.js 20+, and the [Tauri v2 system dependencies](https://v2.tauri.app/start/prerequisites/) for your OS (WebView2 is already present on Windows 10 and 11).

```bash
git clone https://github.com/konethegreat/agentos-studio.git
cd agentos-studio
npm install
npm run tauri dev        # run the desktop app with hot reload
npm run tauri build      # produce an installer in src-tauri/target/release/bundle
```

On first launch open **System, then Setup** and press **Auto-Setup and Repair Everything**. Anything missing gets installed, and sign-in windows open where one is needed (Claude, GitHub and, if you want it, Notion). When it finishes, the health pill turns green: **All 6 Systems Connected**.

## The six pillars

| # | Pillar | What Studio checks | What the fix button runs |
|---|---|---|---|
| 1 | Claude Subscription Bridge | `claude --version`, `claude auth status`, Hermes plugin | `winget install Anthropic.ClaudeCode` or `npm i -g @anthropic-ai/claude-code`, `claude auth login`, `hermes plugins install claude-subscription-directsdk` |
| 2 | Hermes Agent Engine | `hermes --version`, default model in `config.yaml` | Official Hermes installer, `hermes model` |
| 3 | Obsidian Shared Brain | `00_Inbox` to `04_Agent_Engine` tree | Scaffolds the vault and seed files at any folder you pick |
| 4 | Notion Cloud Sync | Notion MCP server configured and authorized in Hermes | `hermes mcp install notion`, `hermes mcp login notion` |
| 5 | AgentOS Rust MCP Bus | Self-test over stdio (`initialize` + `tools/list` returns 26 tools), Hermes registration | `hermes mcp add agentos-hub --command <studio> --args --mcp-stdio --vault <vault>` |
| 6 | IDE Fleet Connectors | `agentos-hub` in `~/.claude.json`, `~/.qoder/settings.json`, `~/.gemini/config/mcp_config.json` | `claude mcp add` and JSON merges (existing files are backed up once) |

Foundations (Git, GitHub CLI, Node, user `PATH` entries for `~/.local/bin`, npm and Cargo) are checked and repaired the same way. Studio also resolves tools through the persisted user `PATH`, so a freshly installed CLI works without restarting the app.

## Today

Studio opens on **Today**, which leads with the **Orchestrator**. It shows whether the orchestrator is
running or paused, with one control to turn it on or off, and the list of anything that genuinely
needs you (the Law 1 escalations that need credentials, payments, or a destructive action). When
nothing needs you it says so plainly. Four tiles count what is running, queued, blocked and
answered today, and the schedule line shows the digest times, the next Studio update check and the
weekly ship. Under the tiles, one row sets auto-archive: repository chats idle past the window (72
hours by default) are archived, keeping the newest few per repository (3 by default). Pinned and
hand-filed chats and running-mission worktrees are left alone; Unarchive in Chat restores any chat.

- **Goals in progress** shows each goal's missions done against missions planned, a budget bar, its autonomy level and its spend. A row opens that goal in Goals, the same focused panel a notification opens.
- **Running agents** is the one list of missions being worked on now, plus the worker processes this machine started.
- **Spend** totals metered spend across goals and says plainly that flat subscriptions are not counted.
- **Last digest** renders the newest note from `04_Agent_Engine/digests` as written. The digest schedule and **Send now** live in Reports, next to the digest entries they produce.

The status bar holds the one fleet pause control: paused, nothing new starts or merges and Hermes
stops its own cron, kanban and gateway work; running work finishes.

## Hermes Chat Studio

Pick a working directory (any of your repositories, or any folder), choose **Hermes** or **Claude Code**, and type.

- Each message runs one `hermes chat --format stream-json` turn inside that folder (or `claude -p --output-format stream-json --include-partial-messages`). Continuing a conversation resumes the same session, so context carries over.
- The Rust parser turns the stream into `token`, `tool_start`, `tool_result`, `error` and `complete` events. Tool calls render as cards showing the MCP server, the tool, its input, its result and how long it took. MCP calls that Hermes routes through its `tool_call` wrapper are shown under the real server and tool.
- Code blocks have **Copy** and **Apply**. Apply writes the block to a file inside the working directory (paths outside it are refused) and keeps the file's line endings.
- **Stop** ends the turn immediately and keeps the partial reply.
- The chat list shows every Hermes conversation from `state.db` with search, and each one can be renamed, deleted or exported to `03_Memory/Hermes_Sessions/` in your vault, where `search_shared_memory` can find it.
- The header pill switches provider, model and the MCP servers Hermes loads, without leaving the conversation.
- Slash commands: `/doctor` runs `hermes doctor` in the terminal, `/mcp-test` pings every MCP server, `/delegate-to-kanban <task>` queues a task on the Agent Bus, and `/sync-notion` has Hermes update your AgentOS Command Center page in Notion.

## MCP and provider switchboard

**Providers.** One card per provider: Claude Subscription (DirectSDK), OpenRouter, Google Gemini, Anthropic API, OpenAI API, DeepSeek, Nous Portal and Local (Ollama, llama.cpp or vLLM; Ollama is detected on `localhost:11434`). Each card shows whether it is ready, suggests models from Hermes's model caches or Ollama, accepts an API key, and has **Activate Provider**, **Test connection** and, for subscription and OAuth providers, **Sign in**.

- Switching runs `hermes config set model.provider`, `model.default` and `model.base_url`. Keys are passed to `hermes config set <NAME>_API_KEY`, which stores them in Hermes's `.env`. Studio only ever displays key names, never values.
- Switching to a provider without a key is refused before anything is written.
- **Test connection** runs one real turn on that provider and model, reports the reply and latency, then deletes the probe session so your history stays clean.

**MCP Server Hub.** Every server from all four agents in one list, with H, C, Q and A badges for Hermes, Claude Code, Qoder and Antigravity. Amber means that agent points somewhere else, and clicking a missing badge adds the server there.

- Stdio servers are tested by a native Rust MCP client (`initialize`, then every page of `tools/list`). HTTP and OAuth servers are tested through `hermes mcp test`.
- **Test and Inspect** opens every tool with its JSON schema.
- **Add from Catalog** installs AgentOS-Hub (Rust), Notion, GitHub, Filesystem, Brave Search, Postgres, SQLite or Playwright, optionally into all four agents at once. The GitHub token can be filled from your `gh` login.
- Hermes and Claude Code are changed through their CLIs (`hermes mcp add/remove`, `claude mcp add/remove`). Qoder and Antigravity JSON files are merged in place with a one-time backup and their original line endings.
- **Update agentos-hub in every agent** copies this app's exe to `%LOCALAPPDATA%\AgentOS Hub\<version>\` and points Hermes, Claude Code, Qoder and Antigravity at that copy. It appears whenever an agent runs the old Python server or a hub from another version. The app's own install folder is never registered, so updates can always replace it; sessions already open keep the hub they started with.

## Startup and diagnostics

Every launch runs nine bounded checks and shows them on a boot screen: app folders, the tool
search path, settings, `studio.db`, the vault structure, the connected tools (git, node, gh, hermes,
claude), the Hermes configuration, whether `agentos-hub` is registered with the agents, and whether
each registered agent has its own hub identity.

- Safe repairs run automatically: missing folders, database migrations, PATH entries, and missing
  vault folders. Anything that writes another tool's configuration, installs software or signs in
  is listed with a **Fix** button instead of being changed behind your back.
- **First run without a fleet:** with no vault on the machine, the first launch creates one (a
  folder in Documents, or `AGENTOS_VAULT` when set), saves it as your vault and continues. Claude
  Code, Qoder, Antigravity and Notion are optional rows: when an agent is not installed its rows
  say so and never count against the Setup health.
- **Diagnostics** (sidebar) opens with a **System checks** card listing the same live failing checks
  behind the top-bar attention chip, with a **Fix in Setup** button and **Re-check**. Below it are
  every startup check with its duration, the boot log, the crash log, and a **Re-run checks** button.
  Panics are written to `logs/crash.log` with a backtrace, and the next launch surfaces them, so
  nothing dies silently.
- **One instance only:** launching again focuses the window you already have instead of starting a
  second copy of the app and all its background work.

Logs live in `%APPDATA%\agentos-studio\logs` (`boot.log`, `crash.log`); the **Logs folder** button
opens them.

## Terminal

Press **Terminal** in the status bar (or `` Ctrl+` ``) for the panel docked under the app. It has two kinds of tabs:

- **Commands**: one-shot commands through PowerShell (or `sh`) in the folder you pick, with live stdout and stderr, Stop, history and quick actions (`hermes doctor`, `hermes mcp list`, `hermes status`, `claude auth status`, `claude mcp list`, `git status`, `gh auth status`).
- **Real terminals** (press **+**): a pseudo terminal (ConPTY on Windows, openpty on macOS and Linux) rendered with xterm.js. Pick **Shell**, **Hermes** (the interactive REPL, with live reasoning, slash commands and typed approvals), **Hermes TUI** or **Claude Code**. Terminals keep running while the panel is hidden, survive a UI reload, and are stopped when Studio exits.

**Continue in terminal** in the chat header opens the current conversation with `hermes --resume <id>` (or `claude --resume <id>`) in a new terminal tab. Only these programs can be started this way, and session ids are validated before they reach the command line.

## Workspaces and folders

The chat sidebar is a tree: **workspaces > folders > sub-folders > chats**, plus **Pinned** and **Unfiled**.

- Drag chats onto folders or workspaces, and folders into other folders or workspaces (cycles are refused). F2 renames, the row menu has everything else: tags (search with `#tag`), pin, archive (hidden until **Archived** is ticked), export to Obsidian and delete.
- **Map to a directory**: chats whose working directory is inside a folder's directory appear in it automatically (longest match wins, marked `auto`). **New chat** on a mapped folder starts in that directory and files the chat there.
- **Link to a Hermes project**: reuses the Hermes project that already contains the directory, or runs `hermes project create`.
- **Attach files** to a chat or a folder. When you send a message, the attached paths of the chat and every parent folder are listed at the top of the prompt for the agent, and the chat shows which files were included. Files are referenced, never copied.
- Deleting a folder or workspace never deletes chats; they return to Unfiled. Hermes sessions stay in Hermes's `state.db`; placement lives in Studio's `studio.db`.

## Missions

A mission is a durable unit of work that can authorise a merge, and a chat never can. Create one in
Mission Control with a repository, a goal and acceptance criteria, pick a role (planner, implementer,
reviewer, gatekeeper, memory), a provider (Claude subscription, Antigravity subscription or metered
OpenRouter) and a budget. Queue it, dispatch it to the Agent Bus, and when the work comes back a
second agent approves or rejects it with a note. The reviewer prompt carries the diff with a
file-level stat, the CI check list, bounded tails of failing check logs (1,500 characters per
failing run, 4,000 in total) and the verify result. Approval is refused when the reviewer is the
implementer, and the merge gate reports every reason a merge is not allowed.

Antigravity workers report their token counts in the `result` event of their stream-json output.
When such a worker exits, Studio adds that run's input, output, thinking, cache-read and total
tokens to the mission's record (kv `mission.usage.<id>`), so retries sum with earlier runs. The
mission row shows the total with the breakdown on hover, the run timeline header shows it beside
metered spend, and the exported Markdown run report has a Tokens line.

The design, including the cost model and the status machine, is in [`docs/AUTOMATIONS.md`](docs/AUTOMATIONS.md).

Finished missions feed the learning loop. When a reviewer approves a mission, one headless turn in
the background writes the decisions, conventions and gotchas into `03_Memory`, tagged with the
repository and the session that produced them; "Extract lessons" in Memory runs the same turn by
hand. A repository whose reviews keep rejecting work for the same blockers gets one convention note
that names the missions, and the next mission started there carries that note in its instructions.
Both paths are additive and idempotent: rerunning a mission or the reject check writes nothing.

Memory also audits itself. A note that names a repository and points at a backticked path or
function that the repository no longer has is stale; two active notes with the same topic and type
whose content opposes are contradiction candidates, resolved by one short Hermes turn. The losing
note is marked `superseded` with a link or a reason and is never deleted, and a note edited in the
last seven days is reported instead of changed. The Quality panel also has a Studio weekly toggle
(kv `memory.quality.schedule`, off by default) that runs the same check inside Studio when a week
has passed, and the digest carries one Memory line from the last report. The same check runs
headless, which is what the weekly job calls:

```bash
agentos-studio --memory-quality --vault "/path/to/your/vault"
agentos-studio --memory-quality --vault "/path/to/your/vault" --dry-run
```

Three approved missions that share a role and a task class also become a skill proposal. The draft
`SKILL.md` carries the normalised procedure, steps taken from the memory ledger, pitfalls and the
missions as evidence. Approve creates the skill through one Hermes turn, behind a permission that
defaults to ask; Dismiss records the group so it is not proposed again.

## Navigation

A five-group icon rail replaces the old twelve-item list: **Chat**, **Work** (Projects, Mission
Control, Fleet), **Brain** (Memory, Skills, Constitution), **Code** (Explorer, GitHub, Artifacts)
and **System** (MCP and Providers, Updates, Safety, Setup, Diagnostics). The rail is 56 px, expands
on hover, and stays open if you pin it. Badges count open bus tasks on Work, waiting updates on System and failing CI runs on
Code. `Alt+1..5` jumps between groups and `Ctrl+K` reaches every tab.

Chats never start in a system folder: the working directory comes from the last folder you used,
then the active project, then your home directory. Anything under `%WINDIR%` or `System32` is
rejected.

**Brain** shows both memory stores. The Vault side lists the notes agents read and write through the
hub, with their type, link count and last change, and the recent read and write activity under it. A
Quality panel shows the last check, stale and superseded counts, each change, and the weekly job
with a Remove button. A Learning panel lists finished missions and extracts their lessons into
notes. The Hermes side shows
`MEMORY.md` and `USER.md` read-only, and the journey nodes Hermes builds from skills and memory
cards, with a permission-gated delete. Below 1280 px wide the two become tabs.

**Why is this here?** takes a repository, file and line and blames it: the commit, the mission
trailers in its message (`Mission`, `Agent`, `Model`, `Reviewer`, `Cost`) or, for a commit without
trailers, the merged pull request mapped to a mission, then the mission with its agent, model,
reviewer, cost and Hermes sessions, and a link to the run timeline. The GitHub diff view has the
same action on hover over any new line. When Studio merges a mission's pull request it appends those
trailers to the squash body itself, so a mission merged from the app resolves without a manual step.
A lookup that cannot run (no `gh`, no GitHub remote) is reported as a note, not an error.

**Replaying a mission.** The Evaluations panel under Brain replays a finished mission on another
agent or model: it starts at the pull request's base commit in a detached worktree, gives the agent
the same goal and acceptance criteria, then runs the repository's own test command and a reviewer
over the replay's diff. The score is out of 100 (tests 50, reviewer 50) and each replay writes one
note to `03_Memory/evals/` that compares it with the original run. The replay never pushes and never
opens a pull request, and the worktree is removed even when the run fails. Replays are behind the
`eval.run` permission (Ask by default) because they spend agent time. The router reads them too: a
model becomes a route default only after three of its own replays score higher than the mission they
replayed, so approval history alone does not move a default.

## Projects, branches and skills

- **Projects** are Hermes projects: a named workspace over one or more folders (`hermes project`).
  The Projects view lists each project with its folders and every chat that ran inside them,
  matched with the same longest-prefix rule Hermes uses. Create, rename, add a folder, archive or
  restore, and start a new chat directly in the project folder.
- **Session branches.** Any chat in a project can spin off a separate one with its own parent link,
  so "one chat per concern" does not mean losing where it came from. The child is a real Hermes
  session in the same folder; Studio records the relationship in `studio.db` and nothing else.
- **Fork at a message.** Hover any message in a Hermes chat and press the fork icon. Forking at a
  reply starts a new session with the conversation up to and including that reply; forking at one
  of your messages keeps everything before it and puts that message back in the composer to edit
  and resend. The fork is created by `hermes sessions import` (Hermes's gateway is the only writer
  of `state.db`), read back to check every turn landed, titled "Fork of ...", and linked to its
  parent as a branch. It carries the text of each turn plus a `[ran tool: name]` line per tool
  call; tool outputs and reasoning are not copied. The original chat is never changed.
- **Skills.** The Skills view reads the installed skills tree (`SKILL.md` frontmatter plus the full
  body), searches the registries and installs through `hermes skills`, and removes or updates them.
  **Use in a chat** attaches a skill to the conversation, which passes `-s <skill>` to Hermes on
  every turn, so the agent loads it on purpose instead of hoping it notices.
- **Capabilities.** One read-only index of every skill, plugin, agent, command and MCP server on the
  machine across Hermes, Qoder and Claude Code (Brain, Capabilities). Each entry shows where it
  lives, its publisher and license, a copyable content hash, what it asks for (file reads and
  writes, network, shell, MCP tools, secrets, hooks, models) and compatibility notes. A skill that
  exists in several stores is one duplicate group, listed in the order a runtime should prefer:
  Hermes, Studio's bridge, Qoder, Claude Code. Studio never writes to any of these stores.
- **Skill bridge.** "Bridge to Hermes" on a Qoder or Claude Code skill links it into one folder
  Hermes reads (`skills.external_dirs`), with its source, license and author kept, Hermes' own
  skills winning on a name clash, and nothing written to the source. A broken link is reported.
- **Agent packs.** Tailored agents (planner, code reviewer, security auditor, docs writer,
  researcher) with a persona, a model policy and a tool ceiling Studio enforces when the worker
  starts. Pick one when you create a mission; Agents shows what each pack gets and why.
- **Capability packs and the trust model.** Packs (skills, agent packs, MCP bundles, hook packs,
  command packs) install from a folder or a git URL only after Studio checks them: a strict
  manifest, a signature that decides the trust tier (official, verified, community), a quarantine
  scan for hidden text, payloads, undeclared scripts and path tricks, and a permission sheet that
  shows what the pack asks for against what your policy allows. Community packs never get shell,
  network, secrets or hooks. Every install is pinned by hash in a lockfile, can be rolled back, and
  a changed copy is refused. See docs/CAPABILITIES.md.

## GitHub

The GitHub view works through your `gh` login (Studio never sees the token). Pick a repository (local clones found by the fleet scan are marked) and use the tabs:

- **Pull requests**: state filter, check status, diff, files, reviews and comments; **Submit review** (comment, approve, request changes), **Merge** (squash, merge or rebase, optional branch delete), comment, and **New PR** from a local clone.
- **Issues**: create, comment, close as completed or not planned.
- **Actions**: runs with job and step status, the failed-step log, **Re-run failed jobs** or all jobs.
- **Branches** and **Commits** per branch.

**Ask Hermes to review / fix / diagnose** hands a PR, issue or failed run to Chat Studio with a prepared prompt, inside the local clone when there is one. In chat, `/gh <args>` runs any `gh` command in the terminal. Writes go through the permission policies below.

## Update Center

Hermes (`hermes update --check` plus its GitHub release notes), Claude Code (the npm registry plus its `CHANGELOG.md`), the Antigravity CLI (its GitHub releases plus `agy --version`), the Qoder CLI (npm `@qoder-ai/qodercli` plus `qoder --version`), every Hermes plugin (`hermes plugins check-updates --json`, listed one by one with its installed and available version) and AgentOS Studio (GitHub releases) are checked at start, every 3 hours and when the window regains focus (a focus check runs at most once every 10 minutes, so an unattended window cannot spend the anonymous GitHub quota); a source that could not be reached is retried after 15 minutes. A new version shows a banner and, once per version, an OS notification with a short summary. Each product card shows the changes grouped by section, and offers **Update**, **Skip this version** and **Remind me later**. Offline or failed checks say "Could not check", never "Up to date". GitHub release reads send a token from `GITHUB_TOKEN` or `GH_TOKEN` when one is set, which raises the anonymous API rate limit that otherwise turns every card into "Could not check" after a few checks in an hour; a rate limit now reads as one. When the GitHub API refuses a Studio check, the release feed (`releases/latest/download/latest.json`) gives the version instead, so the card still shows the update. When `hermes update --check` gives no verdict, the GitHub release list decides instead. Hermes shows the real version the update check names (for example `stable v1.1.0`); when the check only counts commits behind a branch, the newest GitHub release is shown only if it is newer than the installed build, and the card never invents a `+` suffix. The plugins card has no single version: it says how many plugins have updates, every plugin row shows its own installed and latest version, and **Skip** follows the pending plugin set, so the alert returns when another plugin joins or changes.

An **auto-apply policy** at the top of the screen decides what updates without a click:

- `cli` (default): Hermes, Claude Code, the Antigravity and Qoder CLIs and every Hermes plugin update themselves; Studio waits for a click.
- `all`: everything updates itself, including Studio, which installs the new release and restarts on its own.
- `off`: nothing auto-applies; every product waits for a click.

Each automatic update writes one record per product to kv `updates.last_auto` (product, policy, action, state `started` or `refused`, time, job id, detail) and one row in the exchange log (`agent_events`, kind `note`, from `studio`), so an automatic Hermes or plugin update is never silent.

Updates run one path from the banner, the StatusBar chip and the Update Center: download, verify,
record, install, and for Studio run the installer, wait for it, start the installed app and exit the
old process. A plugin that fails its batch update is retried on its own. Studio installers are
signed with minisign, and the app verifies that signature against its embedded public key before
the setup program runs, so a checksum served by a different account is not enough to install
anything.

Every update or rollback is one job with its own id, state (`running`, `done`, `partial` or `failed`), start and
finish time and a bounded log (the last 200 lines; the newest 30 jobs are kept). A plugin update that
only partly succeeds ends as `partial`, not `done`, and its result keeps the `updated` and `failed`
plugin names; the job says so in amber instead of green. `update_jobs`
returns them and `agentos://update-job` fires on start and finish, so Update Center lists **Recent
jobs** with each log line on click, and a job that was still running when the window reloaded keeps
showing instead of vanishing. A second update or rollback for the same product is refused while one
is running.

Every update is recorded first, under `%APPDATA%\agentos-studio\backups` (or the platform config directory). Update Center offers **Roll back** only for products Studio can roll back (Hermes, Claude Code and Studio); the table below lists what each backup can do. A reloaded window restores the last check, products and check time, so it does not start blank:

| Product | Backup | Update | Roll back |
|---|---|---|---|
| Hermes | `hermes backup --quick` state snapshot plus the exact code commit | `hermes update --yes` (restarts the gateway) | Pins the code to the recorded commit; **Restore state** opens a Hermes terminal with `/snapshot restore <id>` typed in |
| Claude Code | The installed version is recorded | `claude update` | `claude install <version> --force` |
| Antigravity CLI | The installed version is recorded | `agy update` | Not from Studio; install the previous release again from the Antigravity CLI releases |
| Qoder CLI | The installed version is recorded | `qoder update`, or `qodercli update` when that is the installed binary | `npm install -g @qoder-ai/qodercli@<version>` |
| Hermes plugins | The installed versions are recorded | `hermes plugins update`, then `hermes plugins update <name>` for any plugin the batch missed | Not from Studio; Hermes keeps each plugin's previous commit in its own history |
| Studio | The installed version is recorded | Downloads the release installer, verifies its SHA-256 against GitHub's digest (or the published `SHA256SUMS` file when the GitHub API is unavailable) and its minisign signature against the key embedded in the app, runs it, waits for it to finish, starts the installed app and exits the old process. If the latest version cannot be confirmed, nothing is downloaded and the card says so | Installs the previous release the same way |

Studio copies built from source (running out of `target\release`) are not replaced by an installer; the card says to pull and rebuild instead and the update banner stays quiet for them, since Studio cannot install a source build. Agents do not run the app exe itself: their `agentos-hub` registration points at a versioned copy (see MCP and Providers), so an installed app updates in place.

Some update state lives outside Studio. A crashed Hermes updater leaves a `.hermes-update-in-progress.<pid>.<hash>.tmp` lease in the Hermes home that blocks every later update, and the Antigravity IDE can hold a plugin folder open so its installer fails with Access is denied while its record still names the old version. A five-minute pass repairs both: it quarantines a lease whose process is gone or whose expiry passed, keeping the long-lived `.lock` and the `backups/hermes-markers` copy intact, and it aligns each IDE plugin's record and files with the newest cached package only after the old folder renames aside, so a folder the IDE holds is left untouched and retried later. Repairs raise one notice and an OS alert; the last report is on Diagnostics.

## Safety

**Safety** lists every sensitive action with a policy of **allow**, **ask** or **deny**: merging, reviewing and creating PRs, creating, commenting on and closing issues, re-running workflows, installing updates and rollbacks, deleting workspaces and folders, linking Hermes projects, deleting Hermes sessions, running a capability pack's hooks, commands or MCP servers, and writing the skill bridge folder into Hermes' config. The same view sets MCP tool permissions at three scopes, resolved repo > agent > global: one policy for every agent (global), one per agent (`qoder`, `claude-code`, ...) and one per project, applied inside the agentos-hub server. A denied tool disappears from an agent's tool list and is refused with the scope that decided it. Safety also shows **Unattended runs**: the environment a mission worker inherits, one row per guarantee, and which guarantees the Rust core enforces and which wait on Hermes. The check runs in the Rust core before the action, so it covers buttons, chat commands and the palette alike. **Ask** shows an approval prompt that says exactly what will run; ticking "Always allow" switches that action to allow. Every guarded action, its outcome and policy changes are written to the audit log, which is searchable in the same view.

## Command palette and keyboard

`Ctrl+K` opens the command palette: every screen, new terminals, Hermes diagnostics, update checks and more. `Alt+1` to `Alt+7` switch groups, `` Ctrl+` `` toggles the terminal, F2 renames in the chat tree.

## Themes

Dark, light, or follow Windows, from the button in the status bar. Colours, type sizes and motion
come from semantic tokens in `src/index.css`; [`docs/DESIGN.md`](docs/DESIGN.md) lists them and the
rules for new screens.

## Help and tips

Help renders the Markdown in `docs/`, searchable by title and body. The docs ship inside the
installer as a Tauri resource, so Help works in an installed build as well as from a checkout.

Tips appear one at a time when your own state makes them relevant: a chat nearly out of context, a
reply running long, missions queued with Automations off, a mission waiting for review. Each one
offers the action it describes and disappears once handled. Help has a Tips switch and a Show tips
again button. The full list is in [`docs/GUIDES.md`](docs/GUIDES.md).

## The native MCP server

The desktop binary doubles as the MCP server. No GUI starts in this mode, and stdout carries only JSON-RPC.

```bash
agentos-studio --mcp-stdio --vault "/path/to/your/vault"
```

Register it with any MCP client. Studio's Setup view does this for you; manually it looks like this:

```bash
claude mcp add agentos-hub --scope user -- /path/to/agentos-studio --mcp-stdio --vault "/path/to/vault"
```

```json
{
  "mcpServers": {
    "agentos-hub": {
      "command": "C:\\Program Files\\AgentOS Studio\\agentos-studio.exe",
      "args": ["--mcp-stdio", "--vault", "C:\\Users\\you\\Obsidian\\My vault"]
    }
  }
}
```

| Tool | Purpose |
|---|---|
| `delegate_task(title, assigned_to, creator, project, context_files, instructions, priority, depends_on?)` | Create a task in `02_Agent_Bus/Pending/` for `hermes`, `claude-code`, `qoder`, `antigravity` or `human`. Optional `depends_on` task ids are stored in the note front matter; unknown ids and cycles are rejected |
| `fetch_pending_tasks(agent_name, include_blocked?)` | Ready tasks for one agent or `all`, sorted by priority; waiting tasks stay hidden while a dependency is open, `stale=true` marks a claim untouched for over a week, and `include_blocked=true` returns `{tasks, blocked_by}` with the held tasks and their open dependency ids |
| `claim_task(task_id, agent_name)` | Move a task to `In_Progress/`; refuses a task whose dependencies are still open |
| `complete_task(task_id, agent_name, summary_of_work)` | Move a task to `Completed/` with a completion summary and report waiting tasks that became ready (`unblocked: ...`) |
| `close_task(task_id, agent_name, outcome, reason)` | End a task you own: `completed` records delivered work, `cancelled` moves it to `Cancelled/` with a reason (stopped, failed or replaced attempts) |
| `list_tasks(state?, repo?, q?, since?, limit?)` | Task history across the four states, newest first: what was delivered, what was stopped and why, and which claims went stale. `state=completed` or `state=cancelled` with `repo` narrows to one project |
| `write_shared_memory(topic, content, category, type?)` | Create or append a note in `03_Memory/`. Only `type=decision` (the default) reaches `DECISION_LOG.md` |
| `search_shared_memory(query)` | Simple keyword search across `01_Projects/` and `03_Memory/` |
| `recall(query, repo?, k=8, max_tokens=1500)` | Ranked recall from the FTS5 index: bm25 plus recency and wikilink in-degree, superseded notes last, chunks with path and line. Query terms are marked `**like this**` in the snippet and listed in `matched`; duplicate paragraphs across notes collapse to the best-ranked note; `aliases` front matter expands the query and surfaces the aliased note |
| `memory_stats()` | Vault memory health: note counts by kind, status and category, superseded notes, connected near-duplicate groups, stale references and the last recorded quality run |
| `remember(type, topic, content, supersedes?)` | Typed write: decision, fact, convention, episode or gotcha, with optional supersede |
| `project_brief(repo)` | One page: purpose, stack, commands, open tasks, last five decisions, gotchas |
| `whoami()` | Which agent this hub session belongs to, and whether it is verified or read-only |
| `ask_agent(to, question, context?, mission_id?, timeout?)` | Run one short headless turn on another agent (Hermes, Claude Code, Antigravity) and return its answer; logged on the mission |
| `handoff(to, mission_id, summary, next_step, files?, questions?)` | Pass the running mission you hold to another agent with a packet Studio assembles (brief, acceptance, diff so far, failing checks, recall); the receiver starts in the same worktree |
| `agents(name?, refresh?)` | The agent registry: how each agent starts, strengths, tools, cost model, live quota headroom, measured outcomes and health. See [docs/AGENTS.md](docs/AGENTS.md) |
| `studio_status()` | Server version, schema version, the verified identity of this session, and the persisted fleet pause state |
| `list_goals(repo?, status?, limit?, cursor?)` | One page of goals, filtered by repository and status, with `next_cursor` for the next page |
| `get_goal(id)` | One authorized goal with its checks and linked mission IDs |
| `list_missions(repo?, status?, goal_id?, limit?, cursor?)` | One page of missions, filtered by repository, status and parent goal |
| `get_mission(id)` | One authorized mission with its kind and parent goal ID |
| `list_notices(repo?, limit?, cursor?)` | The same attention list the Studio bell shows |

**Reading the Studio store.** The six `studio_*` and `list_*`/`get_*` read tools let another agent see what Studio sees: goals, missions and notices, plus the server's own status. Each one requires a registered `AGENTOS_HUB_TOKEN` revalidated on every call, reads one existing SQLite snapshot with no writes and no runtime commands, and obeys the same per-tool policies as the rest of the hub. Listings return at most 100 rows per page and hand back a cursor for the next page. Errors come back as `INVALID_ARGUMENT`, `NOT_FOUND`, `FORBIDDEN`, `APPROVAL_REQUIRED` or `STORE_UNAVAILABLE`, never as a bare transport failure. These tools are only listed for a verified token, so an unverified caller never sees them.

**Agent identity.** AgentOS Studio gives each agent its own token, set as `AGENTOS_HUB_TOKEN` in that agent's agentos-hub entry, and keeps only the token's SHA-256. A verified agent claims, completes, delegates and remembers as itself only; a caller without a valid token is read-only (`agents`, `fetch_pending_tasks`, `search_shared_memory`, `recall`, `memory_stats`, `project_brief`, `whoami`). Studio provisions missing tokens at start-up.

**A2A read-only endpoint.** The GUI also listens on loopback at `http://127.0.0.1:47824` for Agent2Agent (A2A 0.3.0) callers. The AgentCard at `GET /.well-known/agent-card.json` is public and advertises ten read-only skills: the six Store read tools and `recall`, `memory_stats`, `search_shared_memory` and `project_brief`. `POST /` accepts JSON-RPC 2.0 `message/send` with a data part `{skill, arguments}` or a text part `skill {json}`, and requires `Authorization: Bearer <token>` from a registered `AGENTOS_HUB_TOKEN`. Each skill runs through the same authorization path as the MCP tool of that name, and no write tool is advertised or dispatched. Run it without the GUI with `agentos-studio --a2a-serve --a2a-port 47824 --vault <path>`.

Every state change regenerates the task section of `DASHBOARD.md`. Writes are atomic and guarded by a cross-process lock, so the GUI, the MCP server and other tools can share one vault safely. The file format is compatible with the original AgentOS Python server.

## Mission Control

Type a one-line goal in the command bar, pick a repository and an agent, and press **Dispatch Mission**.

- **Hermes / Auto** and **Claude Code** missions are claimed and run immediately as headless workers (`hermes chat --oneshot --query-file`, `claude -p --output-format stream-json`). Output streams live into the slide-over worker drawer, which also has **Stop Worker**.
- **Qoder** and **Antigravity** missions are queued on the bus. When the agent's CLI is installed (`qodercli` or `QODER_CLI_BIN` for Qoder, `agy` for Antigravity) Studio starts a headless worker; the rule files also tell the IDE agents to call `fetch_pending_tasks` at the start of every session.
- Every card has **Run Now (Hermes)**, **Run Now (Claude)**, **Move State** and **View Spec / Logs**. Worker logs are kept in `04_Agent_Engine/worker_logs/`.

Claude Code workers run with `--permission-mode acceptEdits` and access to the `agentos-hub` tools. Tool permissions beyond that follow your own Claude Code settings.

## Fleet and constitution

- **Fleet Repositories** scans your home folder (plus OneDrive Desktop and Documents) for Git repos and shows stack, branch, status, uncommitted files and whether the rules are synced.
- **Sync Constitution** writes managed blocks into `CLAUDE.md`, `AGENTS.md` and `GEMINI.md` (your own text outside the block is preserved), plus `.qoder/rules/agentos.md`, `.agents/rules/agentos.md` and a `.gitignore` section for local agent caches. With **Commit rule files only**, the commit is built from `HEAD` plus those files in a private index. Your staged and unstaged work stays exactly where it was.
- **New AgentOS Project** creates the folder, runs `git init`, lays down a Rust, TypeScript or Python starter, injects the rules, makes the first commit, optionally creates the GitHub repo with `gh`, writes the `01_Projects/<name>.md` note and queues a Notion sync task for Hermes.
- **Save and Broadcast** writes `CONSTITUTION.md` and `SYSTEM_CONTEXT.md`, regenerates the vault templates, updates `~/.claude/CLAUDE.md`, `~/.qoder/AGENTS.md` and `~/.gemini/GEMINI.md`, and syncs every repository. Disabled laws are left out of every generated file.

## Project layout

```
src/                      React 19 + TypeScript + Tailwind 4 UI
  views/                  ChatStudio, GitHubView, UpdateCenter, SafetyCenter, MissionControl, ControlPlane, FleetManager, ConstitutionStudio, SetupWizard
  components/             WorkspaceTree, PtyTerminal, CliDrawer, CommandPalette, ApprovalProvider, Updates, StatusBar, ProviderSwitcher, Markdown, ToolCard, CommandBar, TaskCard, WorkerDrawer, UI kit
  lib/api.ts              Typed bindings for the v0.1 and v0.2 Rust commands and events
  lib/studio.ts           Typed bindings for terminals, updates, organisation, GitHub and safety
  lib/chat.ts             Stream event reducer and history loader
src-tauri/src/
  main.rs                 GUI by default, MCP server with --mcp-stdio, memory quality with --memory-quality
  hermes_engine.rs        Heartbeat, provider switchboard, model discovery, state.db sessions
  chat_stream.rs          Streaming chat turns for Hermes and Claude Code, event parsers, Apply
  mcp_manager.rs          MCP registry across four agents, native MCP client, catalog, catalog_entries
  cli_runner.rs           One-shot command runner
  pty.rs                  Real terminals (portable-pty) with replayable scrollback
  updates.rs              Version checks, changelogs, backups, updates and rollback
  env_repair.rs           Five-minute repair of update state outside Studio: stale Hermes update leases and Antigravity IDE plugin drift
  org.rs                  Workspaces, folders, chat placement, tags, attachments, Hermes projects
  github.rs               gh wrappers for repos, PRs, issues, Actions, branches, commits
  permissions.rs          Permission policies, approval guard, audit log
  store.rs                studio.db (SQLite) and migrations
  ops.rs                  Tauri commands for the v0.3 modules
  mcp_stdio.rs            JSON-RPC 2.0 MCP server (agentos-hub)
  vault.rs                Task bus, shared memory, dashboard, cross-process lock
  bootstrapper.rs         Stack detection, installers, OAuth launchers, registrations
  bus.rs                  notify watcher, mission dispatch, headless workers
  fleet.rs                Repo scanner, rule sync, rules-only commits, project creator
  constitution.rs         Managed blocks, law toggles, line-ending safe writes
  broadcast.rs            Save and Broadcast
src-tauri/tests/          Native MCP probe against the real binary, plus opt-in live tests
docs/                     Architecture, roadmap, parity and ADRs
templates/CONSTITUTION.md Default constitution bundled into the binary
```

## Development

```bash
npm run build                 # tsc + vite
npm run check:dashes          # repository-wide em-dash / en-dash gate
npm run test:guides           # contextual tip rules and explorer (node test runner)
npm run test:chat             # chat turn helpers (node test runner)
npm run test:attention        # attention badge helpers (node test runner)
cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test                    # unit tests plus the native MCP probe

# Opt-in checks against a real Hermes and Claude Code install on this machine
cargo test --test live -- live_smoke:: --ignored --nocapture
cargo test --test live -- live_chat:: --ignored --nocapture
cargo test --test live -- live_v3:: --ignored --nocapture --test-threads 1   # PTY, updates, GitHub
cargo test --test live -- live_fork:: --ignored --nocapture --test-threads 1 # fork a real session, then delete it
```

The live tests read your Hermes sessions, providers and MCP servers, run real chat turns on both backends (then delete the session they created), and re-apply your active provider without changing it. `live_v3` runs PowerShell and interactive Hermes inside a real PTY, checks all three update channels against the network, and reads PRs, diffs, branches, commits, runs and issues of this repository through `gh` (read-only).

Contributions follow the AgentOS constitution in [`CLAUDE.md`](CLAUDE.md): branch, atomic conventional commits, PR, self-review, squash merge.

## Built by

Kone Tshivhinda at **K-ONE IT SOLUTIONS**.

AgentOS Studio exists because running four agent tools, a vault and a Notion workspace by hand is a full time job. It is built to be the last control plane you need for a fleet of agents.

## License

[MIT](LICENSE), Copyright 2026 Kone Tshivhinda and K-ONE IT SOLUTIONS.
