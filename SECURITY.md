# Security policy

## Supported versions

AgentOS Studio ships as a desktop app with a built-in updater. Security fixes land in the latest
2.x release; older releases are not patched. Download the current release from the Releases page
and check the Update Center inside the app.

## Reporting a vulnerability

Do not open a public issue for a vulnerability.

Use the "Report a vulnerability" button on the Security tab of this repository (GitHub private
vulnerability reporting). Include:

- the affected version, from About or the Update Center
- the platform and how the app was installed
- steps to reproduce
- the impact you expect

If private reporting is unavailable, open an issue that says only that you have a security report,
without details, and the maintainer will open a private channel.

We aim to acknowledge a report within seven days, agree on a fix window, and credit the reporter
in the release notes unless you ask for privacy.

## Scope

In scope:

- the desktop app and its updater
- the `agentos-hub` MCP server and its tools
- the mission scheduler, worktree handling and review gate
- credential storage, token handling and the permission allowlists
- the React frontend

Out of scope:

- the third-party agent CLIs the app launches (report those to their projects)
- dependency vulnerabilities with no reachable path through Studio

## Handling secrets

Never include tokens, keys, profiles, vault contents or personal data in a report.

Studio keeps no secret in its own store or in the vault:

- **Hub tokens.** Studio generates a random token for each agent, writes it into that agent's
  agentos-hub entry as `AGENTOS_HUB_TOKEN`, and stores only its SHA-256 in the Studio store. No
  command returns a token.
- **GitHub.** When the GitHub MCP server is installed, Studio reads the token from the owner's
  `gh` CLI (`gh auth token`) and writes it, as plain text, into that server's entry in the agent
  configs the owner selects. Those files are the ones the agents read at start-up. Studio does not
  copy the token into its store.
- **Updates.** Release installers are verified by SHA-256 and by their minisign signature against
  the key embedded in the app, before the setup program runs. The embedded key is
  `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`, and a test keeps the two copies
  identical.
- **Audit log.** Audit rows pass through the credential redactor before they are stored, so a token
  echoed by a tool or an error message is recorded as `[redacted: ...]`.