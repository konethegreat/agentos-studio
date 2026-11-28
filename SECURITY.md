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

Never include tokens, keys, profiles, vault contents or personal data in a report. The app stores
the GitHub token in the OS keyring and writes no secrets to the Studio store or the vault.