# Self-healing fleet: the roadmap after 2.0

AgentOS Studio 2.0 finished the Beyond roadmap (B0 to B7). This roadmap closes the gap the owner
named after it shipped: models and providers are the weakest link, and when one misbehaves the
fleet cannot fix itself. The goal is a fleet that notices a broken provider, a stalled task or a
silent repository, repairs what it safely can, steers around what it cannot, and tells the owner
only what truly needs him.

Owner: Kone Tshivhinda, K-ONE IT SOLUTIONS. Written 2026-11-17 from the live fleet's records.

## Evidence (2026-11-17)

| Finding | Effect | Source |
| --- | --- | --- |
| Claude worker failures logged as `[Errno 32] Broken pipe` were classified `other` | No fix offered, no retry, provider shown as healthy | `provider.health` in `studio.db`, `errors.log` |
| Antigravity fallback replies "No reply" and "entitlement is exhausted" | 4 kanban tasks blocked for 4 to 8 days with `repeated_crashes` diagnostics | `hermes kanban diagnostics` |
| A finished task sat in kanban `review` for 25 hours | Its goal (G-028) and the next mission (M-097) stalled; the dispatcher logged `respawn_guarded: blocker_auth` every minute, which Studio counted as activity | `hermes kanban show t_1de25653` |
| 7 repositories opted in on GitHub never started a goal | The pass read the opt-in from a stale `origin/` ref and only fetched repositories already opted in | `autonomy.rs`, `git show origin/main:.agentos/routing.json` |
| 19 of 106 missions failed, every one "Stopped: E-n stop" | Infrastructure questions reached the owner and timed out into stop | `missions.review_note` |
| Vigil disallows squash merges | Its merge would have failed on every PR | GitHub GraphQL error |

## Phases

| Phase | Name | Ships as |
| --- | --- | --- |
| S0 | Honest health and the first repairs | 2.0.1 |
| S1 | Canary probes: know a provider is broken before a mission does | 2.1.0 |
| S2 | Fleet doctor: kanban diagnostics become actions | 2.4.0 |
| S3 | Self-built fallback chain | 2.3.0 |
| S4 | Troubleshooter agent for what rules cannot fix | 2.3.0 |
| S5 | Daily fleet health report | 2.3.0 |
| S6 | Dependency outages: probe, hold, replay | 2.8.0 |
| S7 | External update state: stale Hermes leases, IDE plugin drift | 2.12.0 |
| S8 | Repeated walls and obsolete fix missions | unreleased |

## S0: Honest health and the first repairs (2.0.1)

- [x] S0.1 Broken pipes, timeouts and upstream 5xx are provider failures with a "Troubleshoot & fix"
  action (`provider_health::classify`).
- [x] S0.2 Auto-heal on every health check, cooldown 15 minutes per provider: enable a disabled
  plugin, refresh and reset credentials, learn spent models; mark a provider that cannot be
  restored degraded for 30 minutes so the quota grid steers to a healthy lane; log every action.
- [x] S0.3 Never claim a fix that did not happen: `hermes auth reset` exits 0 on an empty pool, so
  only a reset that touched a credential counts, and a transient failure with no fallback leaves
  the lane open for the mission retry instead of holding every mission.
- [x] S0.4 Transient worker deaths (broken pipe, connection reset, 502, 503, 504, overloaded) are
  retried instead of escalated (`automation::model_failure`).
- [x] S0.5 Merge fallback from squash to merge commit to rebase on `merge_method_not_allowed`.
- [x] S0.6 Opt-ins merged outside Studio are found: a repository that reads as not opted in is
  fetched again every half hour.
- [x] S0.7 A kanban review that never starts hands the work to Studio's reviewer after 30 minutes;
  `respawn_guarded` events are not counted as activity.

## S1: Canary probes (2.1.0)

Health today is read from logs after a mission has already failed. A canary asks first.

- [x] S1.1 Every 30 minutes, one tiny prompt per flat-rate lane (`hermes -z` with the lane's
  provider and model pinned, a fixed question with a known answer, 60 second cap). Never on a
  metered provider unless the owner turns it on (`canary::step`, `canary::run_probe_in`,
  `automation.rs`, unit tests in `canary::tests`, live test `live_canary`).
- [x] S1.2 Result per lane: ok, slow, wrong answer, malformed tool call, no reply, auth, quota.
  Two failures in a row close the lane in the quota grid with the reason; one success reopens it
  (`canary::record_in`, `quota_grid::lanes`, `QuotaGridCard.tsx`).
- [x] S1.3 A canary failure runs S0.2 auto-heal for that provider immediately, outside the cooldown
  (`provider_health::auto_heal_one_in`).
- Done when: verified 2026-11-18 by `live_canary::canary_closes_unreachable_lane_and_reopens_when_restored`
  on a throwaway profile (`outcome=no_reply` x2 closed lane and `quota_grid::steer` held/avoided it;
  subsequent `outcome=ok` in 18 s reopened it).

## S2: Fleet doctor (2.4.0)

Originally targeted for 2.1.0; the diagnostic, verdict and idle features landed after the 2.2.0
release, and automatic recovery through scheduler controls ships in 2.4.0. Live diagnostic
acceptance is the one item still open; its owner-facing status is recorded with that box below.

- [x] Diagnostic foundation: parse Hermes' diagnostics task array, match raw task IDs to Studio's
  `kanban:<id>` links, and report one advisory per task. Actual errors take precedence over generic
  recovery hints. Unknown, ambiguous, held and terminal mission links need review. Doctor requests
  no repin, reclaim, archive, credential repair, or provider probe. It is not strictly read-only:
  Hermes' diagnostics entry point may initialize, migrate or repair its own board database.
  Today warns about that boundary; isolated acceptance must account for those maintenance writes.
- [x] S2.1 Automatic recovery through the scheduler's existing policy and retry controls.
  The direct doctor mutation path was removed during stabilization: it bypassed pinned routes,
  retry budgets, owner holds and provider repair cooldowns. Recovery now runs only through
  `automation::recover_blocked`, which re-checks the fleet pause, requires the mission to be
  `blocked`, requires the recorded failure to be a model or provider failure, and then honors
  automations, the global and per-mission budget, the goal hold, the lane deferral and the
  `MODEL_RETRIES` budget before calling the existing `model_failure_retry`. Hermes reclaim is
  still never called and archive stays removed, so no worker is terminated and no worktree is
  removed. Routes and provider settings are never changed. `fleet_doctor::recover` re-reads the
  mission and refuses recovery if the `kanban:<id>` link changed. Covered by
  `automation::tests::recovery_queues_a_blocked_model_failure_within_the_retry_budget`,
  `automation::tests::recovery_holds_anything_the_scheduler_would_not_start`,
  `fleet_doctor::tests::blocked_model_failures_route_to_the_scheduler_retry` and
  `fleet_doctor::tests::doctor_requeues_a_blocked_model_failure_once_then_holds`.
- [x] S2.2 Non-terminal missions with no state change for 6 hours receive a verdict on Today.
  Verdicts describe recorded state and proposed checks, not unperformed heartbeat or PR checks.
  Invalid diagnostics, query errors or more than 300 missions produce a visible incomplete report,
  not an all-clear. Manual checks run off the desktop command thread; the diagnostics subprocess
  has a 30-second timeout. Doctor uses a strict mission query without changing the scheduler's
  existing tolerant query (`fleet_doctor::compute_stalled_verdicts`, `Today.tsx`).
- [x] S2.3 Report opted-in, unpaused registered Git repositories with no current goal,
  running/review mission, or goal start within the past hour. Failed/blocked mission updates and
  error log entries do not hide idle repositories. Ordinary project folders are excluded, while
  missing or broken repository paths and registry/state/query errors are reported. Local Git reads
  share a 15-second deadline with lazy fetching disabled. Unregistered repositories are not
  inspected by this pass (`fleet_doctor::compute_idle_repos`).
- [x] Acceptance: replay recorded blocked cards. `src-tauri/tests/fixtures/kanban-diagnostics-2026-11-23.json`
  holds the board rows read read-only on 2026-11-23: the two cards from the 2026-11-17 Gemini
  episode that were still blocked (`t_456f2788`, three crashed runs ending in `No reply:
  gemini-4-hydrogen-high didn't produce a reply`, and `t_9b07991f`, two consecutive failures ending
  in `entitlement is exhausted` for the same model) plus the three blocked `needs_input` cards
  (`t_5ab40e3d`, `t_15d6f0b8`, `t_7a10afcb`). `task_runs` and `tasks.last_failure_error` were read
  with `mode=ro&immutable=1`; no Hermes command ran. The 2026-11-17 cards that were resolved are no
  longer on the board, so this replay proves what the recorded rows still contain: the model
  failures become `retry_mission` and the scheduler queues them (`retried`), while the work and
  owner-input cards stay `needs_review` and keep their status
  (`fleet_doctor::tests::recorded_blocked_board_replays_with_only_model_failures_requeued`).
- [ ] Live diagnostic acceptance: run `live_fleet_doctor::isolated_diagnostics_produce_a_linked_advisory`
  under the live-machine lock after the pre-test backup. A caller must provision a `doctor-*`
  profile with a model-error task on its `agentos-doctor-test` board, then set
  `AGENTOS_DOCTOR_TEST_PROFILE` and `AGENTOS_DOCTOR_TEST_TASK`. The ignored test invokes diagnostics
  and checks the advisory; Hermes may perform maintenance writes on that isolated board. It does
  not create missions, write Studio state, or run a model. This is not automatic recovery acceptance.
  Status on 2026-11-23: not executed. The session implementing 2.4.0 runs beside the live fleet and
  its standing rule forbids invoking Hermes from a parallel session, so the test stays ignored until
  an owner-authorized run provisions the throwaway profile.

## S3: Self-built fallback chain (2.3.0)

- [x] S3.1 Build Hermes' `fallback_providers` from lanes the canary proves healthy, flat-rate
  first, through `hermes fallback` (never by editing `config.yaml`), and show the owner the change
  (`fallback_chain::build_chain`, `fallback_chain::sync_now`, `QuotaGridCard.tsx`).
- [x] S3.2 Demote a fallback that produces malformed tool calls or empty replies in long tool loops
  (the Gemini pattern) below one that does not, using canary and mission outcomes
  (`fallback_chain::collect_demoted`).

## S4: Troubleshooter agent (2.3.0)

- [x] S4.1 When rules find no fix, start a read-only Hermes session on a healthy lane with the
  failing provider's recent log lines, `hermes doctor`, `hermes auth status` and the kanban
  diagnostics, and ask for a diagnosis and one proposed command (`troubleshooter::run_for_provider`).
- [x] S4.2 Run the proposed command only if it is on a fixed allow list (`hermes auth refresh`,
  `hermes auth reset`, `hermes plugins enable`, `hermes kanban reclaim`, `hermes kanban
  dispatch`); anything else becomes an escalation with the diagnosis attached
  (`troubleshooter::is_allowed_command`, `troubleshooter::troubleshoot_with`).

## S5: Daily fleet health report (2.3.0)

- [x] S5.1 One message to the phone each morning: lanes open and closed, repairs made, missions
  stalled and why, repositories that moved (`fleet_report::step`, `fleet_report::build_report`).

## S6: Dependency outages (2.8.0)

The GitHub account restriction of 2026-11 showed the gap the owner named: when GitHub or the
network went away, the fleet recorded every failure as final and never looked back. Two goals were
stopped and eleven missions failed in one burst, and after the account came back nothing retried
them. The sign-in hold also had a deadlock of its own: it lifts only on a successful `gh` call, and
while it is on nothing that calls `gh` starts, so a repaired sign-in was never noticed.

- [x] S6.1 The recovery supervisor (`recovery.rs`) records each dependency outage once (kv
  `recovery.outage.<dep>`), keeps the first failure time, and writes one `recovery.outage` report
  row that explains the hold. Dependencies: the GitHub sign-in and the network.
- [x] S6.2 While a GitHub outage lasts, the supervisor probes the sign-in with
  `gh auth status --json hosts` at most every 2 minutes (kv `recovery.probe.github`). A successful
  probe clears the hold through `github::clear_auth_broken`, so the fleet lifts by itself instead
  of waiting for the owner to press Refresh. It never opens a sign-in window: re-authentication
  stays the owner's action, and the standing connection notice says what to run.
- [x] S6.3 When an outage ends, failed goals and standalone failed missions that failed inside the
  window are queued again, once per outage (kv `recovery.retried.<id>` holds `<dep>@<since>`).
  Goals follow the whole-goal rule (`reopen::hold_reason`), so one is never half opened; a goal
  with more failed missions than the pass budget still waits for the owner. The replay writes one
  `recovery.replayed` row naming the outage start, the counts and the mission ids.
- [x] S6.4 The supervisor runs in the scheduler pass after controlled reopening and respects the
  fleet pause. Its results reach the tick report (`recovered`).
- Covered by `recovery::tests`: outage recorded once, probe success lifts the hold, probe failure
  keeps it and waits for its interval, replay of a goal and a standalone mission, per-outage
  repeat guard, the mission-budget hold, the network class, and the silent pass.

## S7: External update state (2.12.0)

On 2026-12-11 a crashed Hermes updater left `.hermes-update-in-progress.10224.b28ef1f0.tmp`
behind, and every later update refused to start while it existed. The same day the Antigravity
IDE could not finish one plugin upgrade on Windows: it renames the plugin folder aside, the
running IDE holds files inside it, the rename fails with Access is denied, and the installer
retries on every launch because `config.json` still records the old version. Both failures lived
outside `studio.db`, so nothing in Studio could see or fix them.

- [x] S7.1 A five-minute pass (`env_repair::run_now`, `env_repair::sweep_markers`) quarantines a
  marker whose pid is gone or whose expiry passed, into `backups/hermes-markers`; the long-lived
  `.lock` is never touched, and a marker that cannot be parsed is reported once it is an hour old
  instead of being deleted.
- [x] S7.2 The same pass reconciles Antigravity IDE plugins (`env_repair::plugin_drifts`,
  `env_repair::reconcile_plugins`): the install is compared with the newest cached package and
  with the `installedFrom.version` record. A stale record is corrected in place. A newer cached
  package is installed only after the old folder renames aside, so a folder the IDE holds is
  deferred untouched; a failed copy restores the old folder, and the previous install is kept
  under `backups/ide-plugins`.
- [x] S7.3 Repairs and undecidable files raise one coalesced notice (`env_repair.outcome`) and an
  OS alert; a repair the IDE currently blocks stays quiet until it can run. The last report is in
  kv `repair.last_report` and behind `env_repair_status` / `env_repair_run_now`.
- [x] S7.4 An unknown sign-in state no longer reads as "Not set up" while the canary is answering
  on that provider: a successful lane probe in the last hour sets the provider to ok with the
  probe time (`provider_health::apply_canary`).
- Covered by `env_repair::tests`: the real marker shape, dead and expired leases, a young
  unreadable marker left alone, drift against a newer cached package, record-only repair,
  idempotence, a clean tree, and a Windows folder held with no share mode deferred without
  damage; `provider_health::tests` covers the canary override and that it never masks a known
  sign-out.

## S8: Repeated walls and obsolete fix missions (unreleased)

On 2026-12-12 the owner reported that events were running but nothing progressed. One fix mission
(M-309, goal G-090 in `diary`) explained it. Its done check `python -m pytest` failed at creation
(22:39), pytest was installed into the user site six minutes later (22:46), and the check has
passed in a normal shell since. The worker runs inside Hermes' own environment, where `python`
resolves to an interpreter without pytest, so every run ended `blocked` with the same
"Host capability wall" summary, and Hermes' decomposer respawned the task within seconds: 61 runs
over three days. Every respawn, heartbeat and session message bumped `last_activity`, so the
15-minute staleness rule never fired. Activity was real; progress was not.

The lesson is general: heartbeat time cannot tell a loop from work. Both halves below treat
content (what happened) as the signal, not timestamps.

- [x] S8.1 A task whose trailing runs all ended `blocked` with the same text, three runs in a row,
  is a loop: run numbers are folded before comparing, a task that is running again does not reset
  the count, and a successful run in between does. The task is halted through the scheduler's
  existing `needs_input` block (the same one Pause uses, reusable by Resume) and the mission is
  blocked with that wall (`stuck::repeated_wall`, `stuck::WALL_RUNS`, `stuck::check_kanban`).
- [x] S8.2 A goal whose only unfinished missions are its own fix missions (mission text
  "Make the done checks of goal <id> pass.") gets the done checks run again, at most every
  15 minutes. When they pass, the fix was already in place: the fix mission is settled as done,
  its worker halted, an outcome recorded, and the goal finishes normally. A fix mission in review
  keeps its path, because its pull request may still be wanted
  (`completion::only_fix_missions_left`, `completion::recheck`, `completion::recheck_due`,
  `missions::settle_fix`).
- Covered by `stuck::tests`: run-number folding, a respawned running run, fewer than three runs,
  different walls, short summaries, and a successful run between walls; `completion::tests`: only
  fix missions left, ordinary open work and a fix mission in review keep their normal path.

Which half handles which case: S8.1 stops the infinite respawn loop whatever its cause and puts
the wall in front of the owner; S8.2 closes the narrower case where the check itself now passes,
so a fix that happened elsewhere can never strand a goal again.

## What this roadmap will not do

- It will not let a model choose or run arbitrary commands to repair the system. Repairs are a
  fixed set of reversible CLI actions; anything else goes to the owner with a diagnosis.
- It will not spend metered money to probe providers unless the owner turns that on.
- It will not edit Hermes' own files to repair it; every change goes through the Hermes CLI.
- It will not count a repair as done until the next check shows the provider working.
