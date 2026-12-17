# Changelog

The notes of each published version of Overcoil, newest first. Each version's section says what changed since the published version before it: what you can do now and what was fixed. Its GitHub release page shows the same notes.

## 0.10.1 - 2026-12-17

The first public release. Overcoil turns the things you repeat on your Mac into commands your agents write and you approve, and runs them for you on demand or on a schedule.

**Write and approve**

- Claude Code or Codex writes each command over MCP as a plain Markdown file in a folder you choose, checks it against Overcoil, and can save example cases that show it works.
- One Touch ID approves each exact version, and changing the file asks again. A command that uses no secret, profile, schedule or button can run without approval for the agents you allow; it gets nothing Overcoil adds.

**Run**

- Run a command from the Commands window, the `overcoil` command line, Raycast, a Stream Deck key or your agent, or on a schedule you can pause and resume in the Schedules window.
- Flows chain approved commands into steps with typed outputs, conditions, retries and clean-up steps.
- The menu bar shows what needs you, what is running and your recent runs with who started them. Stop ends a run from the menu or its result: what it already did stays done, and a flow still runs its clean-up steps.

**Results and fixes**

- Every run keeps its output, a structured result and its artifacts. Notifications tell you when a run fails or something needs you.
- Fix with hands a failed run to your agent, and its fix comes back to you for one Touch ID.

**Secrets and settings**

- Secrets are kept in your Keychain and saved in the Secrets window. A command you approve can use one by its name, and values are never shown.
- Every default lives in `~/Overcoil/overcoil.yaml`. Preferences apply when you save it; a change that loosens Overcoil's checks, deletes kept data or cuts off access waits in the app for your Touch ID.
- Overcoil keeps itself up to date: each night it installs the newest release signed by its author, once nothing is running. Turn it off with `auto_update` in the settings file.

Install it with `brew install --cask gemovicnemanja/tap/overcoil`, or download Overcoil-0.10.0.zip from this release. It needs a Mac with Apple silicon and macOS 15 or later.
