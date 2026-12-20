# Qoder as a headless agent

Qoder joins the fleet through its official CLI (`@qoder-ai/qodercli`), not only the IDE. Studio
runs it like Claude Code or Antigravity: a board mission, a scheduler tick or the bus watcher can
start it headless, and agents can ask it a read-only question with `ask_agent`.

## Install and sign in

```powershell
npm install -g @qoder-ai/qodercli
qodercli --version
qoder login
qoder status
```

`qoder login` opens the browser sign-in. Headless machines can set the environment variable
`QODER_PERSONAL_ACCESS_TOKEN` instead. Never write the token into this repository, the Obsidian
vault or Notion; reference the variable name only. `qoder status` prints the version and whether an
account is signed in.

On this machine (2026-12-20): `qodercli --version` prints `1.2.1`; `qoder status` shows
`Not logged in`, so the owner signs in once through the browser. Studio still reports the CLI as
installed.

## Hub MCP connection

The CLI reads the same user config as the IDE at `%USERPROFILE%\.qoder\settings.json`. Studio's
MCP sync and **Update agentos-hub in every agent** keep the `agentos-hub` server there pointed at
`%LOCALAPPDATA%\AgentOS Hub\<version>\agentos-studio.exe --mcp-stdio --vault <vault>`, so an update
never breaks the server path. Check it with:

```powershell
qoder mcp list
qoder mcp get agentos-hub
```

On this machine `qoder mcp list` shows `agentos-hub` connected as a direct stdio server.

## How Studio starts Qoder

- **Worker:** `qodercli -p --output-format stream-json --permission-mode accept_edits
  --no-session-persistence --allowed-tools <comma list>`, with the prompt on stdin. Optional
  `--model` and `--reasoning-effort` are passed when the mission sets them. The binary is
  `qodercli`, then `qoder`, or the path in `QODER_CLI_BIN`.
- **Ask:** `qodercli -p --output-format text --permission-mode default --max-turns 12` with the
  read-only allowlist (`mcp__agentos-hub__recall`, `mcp__agentos-hub__project_brief`,
  `mcp__agentos-hub__search_shared_memory`, `Read`, `Grep`, `Glob`).
- Studio never passes `--dangerously-skip-permissions`, `--yolo` or a bypass permission mode, and
  agent packs are refused for Qoder.
- Qoder reports no quota to Studio, so its card says so and the router treats it as a flat
  subscription with headroom.
- **Missing CLI:** when `qodercli` is not installed, Studio offers Qoder missions first for the
  pickup wait (`missions.ide_wait_minutes`, default 30) and then reassigns them to the best
  installed headless agent with a note. Bus rules never move a human task and judge Qoder by
  whether the CLI is installed.

## Updates

`updates.rs` checks `@qoder-ai/qodercli` from npm (latest seen 1.2.1) and runs the CLI's own
`qoder update`; rollback reinstalls the recorded npm version with
`npm install -g @qoder-ai/qodercli@<version>`. The Update Center shows Qoder as its own card with
its own job record.

## Fleet notes (2026-12-20)

- Hermes Agent v1.0.8 is current: shared projects, faster CLI streaming, queued webhooks and
  session search; v1.0.0 "Olympus" shipped 2026-12-08.
- Nous Research: Gemini 4 pilot for AI Ultra subscribers through 2027-01-09, Gmail connector and
  Kling 4.5 through Nous Portal. Local Hermes runs on the Antigravity subscription provider;
  Nous Portal is not logged in.
- Qoder is connected as its own agent process. It never touches, restarts or edits Hermes
  conversations or settings, and Hermes never restarts Qoder.

See [AGENTS.md](AGENTS.md) for the agent registry, assignment and asks, and
[AUTOMATIONS.md](AUTOMATIONS.md) for the headless rules.
