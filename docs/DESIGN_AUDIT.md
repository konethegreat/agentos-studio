# Design audit and revamp plan

Audited 2026-11-28 with three read-only passes over every view: the daily loop (Today, Chat,
Goals, Reports), operations (Mission Control, Fleet, Agents, Timeline, Autonomy, Projects,
Prompts, Computer Use) and the brain and system surfaces (Memory, Context Ledger, Skills,
Capabilities, Constitution, Help, Explorer, GitHub, Artifacts, Control, Updates, Safety, Setup,
Diagnostics). Paths are relative to `src/`.

## Shell

| Finding | Where |
|---|---|
| 27 views in 6 groups; Work alone holds 10 tabs, so the rail reads as a settings menu, not a workspace. Claude Code, ChatGPT and Qoder keep 3 to 6 top-level places. | `App.tsx:101-112` |
| The collapsed rail shows 6 icons only; a pinned rail with Work open runs past a 768 px screen. | `components/NavRail.tsx:121-145` |
| The fleet pause appears twice: a banner on Today and a chip in the status bar. | `views/Today.tsx:220` vs `components/StatusBar.tsx:84` |
| Page chrome differs per view: header size, padding, empty state and action placement all drift. | every view |
| The type scale bottoms out at 9.5 to 10.5 px, so dense metadata is unreadable at laptop distance. | `index.css:39-44` |
| `components/ui.tsx` primitives exist but are underused; views hand-roll buttons, cards and search inputs. | `views/FleetManager.tsx:87-89` |

## Daily loop

**Today** has ten blocks on one scroll and five competing actions above the fold (Refresh, Turn
off, Answer, Read today's reports, Run doctor) while its own copy says answering is the one job
left (`views/Today.tsx:69`). "Working now" duplicates Running agents (`:305` vs `:383`). Goal rows
navigate to Goals without selecting the goal (`:354`). Every metadata strip is 9.5 to 11 px.

**Chat** carries three to four simultaneous panels; the real thread is about 600 px wide. The
header holds nine same-weight ring buttons (`views/ChatStudio.tsx:679-756`). Three separate ways
to start input (starter grid, slash chips, typed slash) compete with the composer.

**Goals** hosts digest controls that belong to Reports (`views/Goals.tsx:722`), repeats
escalations three times across Today and Goals, and isolates Delete at the card bottom.

**Reports** is the cleanest view: one column, one primary, honest empty copy. Its summary tiles
are repo filters styled as stats and only a tooltip says so (`views/Reports.tsx:114-129`), and 300
rows sit in one card without paging (`:58`).

## Operations

**Mission Control** renders Agent Bus tasks, not missions, under a "Live Mission Control" title
(`views/MissionControl.tsx:10-19`). It is the third stacked region of the view (missions strip,
command bar, board, `App.tsx:528-541`). Every card ships four equal-weight buttons
(`components/TaskCard.tsx:68-84`). There are no filters or search, the board has no waiting lane,
and a queued card cannot say why it is not running: the Task payload has no reason field
(`lib/api.ts:7-24`).

**Fleet** makes the primary escalate to every repository when nothing is selected
(`views/FleetManager.tsx:80-82`), and "Last sync" is a permanent dead end.

**Agents** shows quota twice (card bars plus the grid), buries the Windows autostart switch inside
the Quota card, and keeps agent packs that belong to Capabilities.

**Timeline** carries a six-control toolbar whose two filter options are nearly indistinguishable,
and a read-only view exports to the vault.

**Autonomy** packs seven controls into one card, including an unlabeled filter select, and
"Opt in at" reads as global but applies only to future opt-ins.

**Prompts** has two unsynced project selects (left filter and draft), a state trap.

**Computer Use** turns a failed activity fetch into an empty list, so an error renders as "Hermes
has not used the computer yet".

## Brain and system

**Memory** stacks seven panels inside the list column. **Context Ledger** leads with a jargon
paragraph and ties two primaries. **Skills** offers hub search only when nothing is selected.
**Capabilities** puts four heavy cards before any capability meaning. **Constitution** hides a
plain save behind Save and Broadcast. **Help** jams tips toggle and reset beside doc search.
**Explorer** has four header selectors and a FileBar of three tabs plus four ghost buttons.
**GitHub** gives New issue and New PR equal weight. **Artifacts** is a monolith with an
eight-control action strip. **Control** puts the Hermes tab under a providers headline and uses
cryptic H/C/Q/A chips. **Updates** prints the update note twice and auto-expands available cards.
**Safety** carries two near-identical policy editors over different data. **Setup** buries its
title after three cards and duplicates its primary. **Diagnostics** pushes the log below a long
checks card and has no filter.

## Ranked fixes

1. Regroup the rail into seven places with one job each: Today, Chat, Work, Fleet, Code, Brain,
   System. Work drops from ten tabs to five; Projects joins Chat; Fleet, Agents and Computer Use
   form Fleet; Prompts joins Code.
2. Raise the type floor: no token below 11 px; metadata moves up with it.
3. One primary per view. Remove the duplicate fleet pause, Today's duplicate working list, the
   digest controls in Goals and the duplicate escalation surfaces.
4. Make the Agent Bus board tell the truth: rename the tab to Missions, show the wait reason on
   queued cards, add search and a waiting lane, and fold four card buttons into one menu plus the
   primary action.
5. Connect the parts: Today goal rows select the goal in Goals, tasks and reports open the run
   timeline, agents link to the quota grid.
6. Per-view cleanups: Reports filter tiles and paging, Agents pack move, Timeline toolbar, Prompts
   select sync, Fleet destructive default, Computer Use error state.
7. A shared page header and card grammar so every view starts the same way.

## Delivery

Each slice ships as its own pull request: the rail regroup and type floor first, then the daily
loop focus pass, then the board truth pass, then per-view cleanups. Every slice runs `npm run
build`, the dash gate and the affected Rust suites, and is checked visually in both themes before
it is opened for review.

## Delivered

- Slice 1 (PR #244): rail regrouped into seven places, 11 px type floor.
- Slice 2 (PR #245): Agent Bus board truth. Renamed tab, wait reason and wait time on queued
  cards, search and filter chips with counts, one primary card action plus a More actions menu.
- Slice 3 (PR #247): daily loop focus. One fleet pause (the status bar), one running list
  (Running agents), goal rows open the goal in Goals, the digest controls move to Reports, and
  the report summary tiles are a toggle filter.
- Slice 4 (v2.6.10): per-view cleanups. Reports pages 50 rows at a time with a Show 50 more
  button, the agent packs move from Agents to Capabilities (Agent packs card), the Timeline
  toolbar is one segmented replay control with a handoffs and asks filter, the Prompts project
  filter syncs a new draft, Sync Constitution stays disabled until repositories are selected and
  the Last sync card can be dismissed, Computer Use shows an error card with Retry instead of a
  false empty state, Setup leads with its title and keeps one primary, Startup at Windows login
  sits in the Setup header, Diagnostics filters log lines with a count, and each agent shows
  quota once in the Quota grid.