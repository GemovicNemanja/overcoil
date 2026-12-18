# Overcoil architecture

How Overcoil works and why: what it is, its processes and modules, the command file format, the
trust model, execution, scheduling, results, storage and secrets, its interfaces, and how it is
tested. The specifications under [`spec/`](spec/README.md) hold the exact contracts, and the
decision records under [`spec/decisions/`](spec/decisions/README.md) the reasoning behind each
seam.

Section numbers are stable: the code, the specifications and the decision records cite them as
`ARCHITECTURE.md` §4.3 and the like. Sections 11 and 13 cover delivery and are not part of this
document, so the numbering skips them.

## 1. Product

### 1.1 What Overcoil is

Overcoil is the engine that lets a person's agents create and run commands on their Mac, and lets the person run them from Raycast, a Stream Deck or by asking their agent. A person's coding agent captures a useful procedure as a command file that holds every setting of the command, including how it runs; one Touch ID approves each version of it, and a command that uses nothing Overcoil adds needs no approval at all; Overcoil runs it on demand or on a local schedule, keeps the results, and turns corrections into re-checked revisions.

A **command** is one Markdown file with typed inputs and one executable block: a script, or a **flow** whose steps run other approved commands (§3.10). "Routine" is the user-facing word for a command someone keeps using; it is not a second format.

Every surface — the app, the CLI, connected agents, Raycast, the Stream Deck plugin and the built-in scheduler — goes through one per-user runtime, so inputs, approvals, history and revocation behave the same everywhere.

### 1.2 The loop

1. **Capture.** The person asks their agent to save a repeated task. The agent writes a proposed command through Overcoil's MCP server or into a registered folder, including inputs, dependencies and an observable success condition.
2. **Validate.** Overcoil checks the file. Invalid managed writes are rejected with diagnostics; invalid files written by other tools stay visible and can't run.
3. **Approve.** The decision window shows the file, what changed, what it can reach (saved secrets, folders, schedules, buttons) and its run setting, and one Touch ID approves that exact version (§4.3). A command that uses no secret, profile, schedule or button needs no approval and runs without Overcoil's Full Disk Access.
4. **Run.** From an agent, the CLI, Raycast, a Stream Deck key, the menu bar or a schedule. Every run passes the same gates, and a command whose file says `run: touch_id` asks for Touch ID on every run.
5. **Inspect.** Results lead with the routine's reported outcome (deliverables, checks, completeness), then raw output and artifacts.
6. **Correct.** When something breaks or needs to change, Overcoil packages the evidence for the person's agent, and Fix with hands it to the agent in one press (§7.3). The agent proposes a revision and updates saved examples; Overcoil re-checks the examples; the person approves; later runs use the new revision.

### 1.3 Agents inside commands

Overcoil's runtime never calls a model on its own: dispatching a command adds no inference. Commands **can** create and call AI agents as part of their work by running the agent CLIs the person already has installed (for example Claude Code or Codex) from a `bash` or `argv` block, like any other program. This is a supported, first-class pattern:

- The prompt lives in the reviewed script, so changing it requires approval again (§3.8).
- Overcoil ships tested recipes for supported agent CLIs: non-interactive mode, machine-readable output, an explicit permission or sandbox mode, and turn and time limits (§5.4).
- Agent CLIs get what they need through environment profiles (§5.3), not by inheriting the person's shell.
- `check` warns when a known agent CLI is called in a way that can wait for input; `doctor` checks each CLI is installed and signed in.
- Agent output that checks depend on must be JSON, so verification stays deterministic (§7.4).
- In a flow, an agent's output reaches later steps only as typed data. It can choose among branches the person reviewed, never which commands exist in the flow (§4.9).
- Model costs and provider limits belong to the person's own accounts. Overcoil records duration and outcome, not spend.

### 1.4 Scope

Overcoil provides:

- Command format v1 with `argv` and `bash` blocks, stable IDs, typed inputs, diagnostics and revisions.
- Human approval with three run policies, disable and revoke, tamper-evident policy records, and Touch ID for high-impact decisions.
- One per-user background runtime with durable jobs, cancellation, history and restart recovery.
- Built-in local schedules with missed-run handling.
- Environment profiles and tested agent CLI recipes.
- Result files, artifacts, routine state, saved examples, verification runs and the correction flow.
- Keychain-backed secrets with explicit grants.
- Desktop app, CLI, MCP server (one supported client plus a compatibility check with a second), Raycast export.
- Signed install, first run with Full Disk Access setup, `doctor`, update and uninstall, and a built-in updater that downloads, verifies and installs each newer release whose tag a trusted release key signed (decision 0046).

- Composed commands: format version 2 with the `flow` runner, whose reviewed steps the runtime runs as other approved commands; typed outputs, `json` parameters, bounded fan-out, conditions, retries, clean-up steps, services, polls, offers, waiting steps, detached hand-offs, re-acknowledgment after a child changes, and unattended eligibility as an engine-resolved fact (§3.10, §4.9).
- Routine readiness: the Profiles tab, result links, an opt-in finish notification, the menu bar extra with its opt-in login item, the `runs.observe_scheduled` grant, and a running cap the person sets from 1 to 8 (§5.3, §5.6, §7.1, §9.1, §9.3, §9.5, §9.7).
- A write-capable agent recipe for a repository's own slash commands, pinned to a tested version (§5.4).

- The run setting `run` and the schedules `schedule` in the command file, one Touch ID per version, saved secrets reusable by any command, and commands that need no approval, run with their responsibility disclaimed (§4.3, §8.4).
- The settings file `~/Overcoil/overcoil.yaml` for the person's preferences (§8.6).
- The app as the menu bar, one decision window, a result view with Fix with, the Secrets window and first-run setup (§9.1).
- An Overcoil Stream Deck plugin (§9.8).

Out of scope (§12): other runners (URL, HTTP, Shortcuts, AppleScript, keystrokes, MCP tool calls), event triggers, remote execution, a global search bar, editor plugins, command packs, sync, teams, and Windows or Linux execution.

Overcoil is under the Apache License 2.0 (`LICENSE.md`) from release 0.10.2 (decision 0053). Releases up to 0.10.1 stay under the Functional Source License, FSL-1.1-ALv2, under which each of them becomes Apache 2.0 two years after it was released.

### 1.5 Platform

macOS only. The minimum is macOS 15.0 on arm64; x86_64 needs a later decision record with its own build and tests (decision 0004). Everything above the platform mechanisms is portable by construction: `format`, `protocol`, `engine`, `store`, `catalogue`, the CLI's logic and the whole `app` core build and test on Linux in CI, with fakes behind the platform interfaces (decision 0007). That is not a claim of Linux execution support; a second platform needs its own adapter, shell, Bash build and decision record (§12).

## 2. Architecture

### 2.1 Processes

```text
Overcoil.app (menu bar) ── approval channel ───┐
overcoil CLI ───────────── local protocol ────┤
overcoil mcp (stdio) ───── local protocol ────┼──> Overcoil Runtime (background helper app)
Raycast shims ──> overcoil CLI ───────────────┤         scheduler · policy · jobs · history
Stream Deck plugin ──> overcoil CLI ──────────┘
                                                          ├──> bundled Bash 5, programs, agent CLIs
                                                          └──> SQLite store · keychain · registered roots
```

- **Overcoil Runtime** is a background-only helper app inside `Overcoil.app`. It owns the catalogue, policy, schedules, job supervision and every durable write. It starts at login, restarts after crashes, and keeps working when the window is closed.
- **Overcoil.app** is the menu bar icon, the decision window, the result view, the Secrets window and first-run setup (§9.1, §9.7). It has no main window. Its native backend is the only client allowed to send approval decisions (§4.5).
- **The CLI and the MCP adapter** are thin clients of the local protocol. The MCP adapter translates stdio MCP to runtime requests and never executes commands itself.
- **Raycast shims** call the CLI with a command ID and named arguments.
- **The Stream Deck plugin** is an enrolled client that runs the command on a key and shows its run on the key (§9.8). It calls the CLI as Raycast's shims do (decision 0026).

During development the runtime can run in the foreground with `overcoil serve`, using the same code.

### 2.2 Modules

One Rust workspace; split crates where it helps testing.

| Module | Responsibility |
|---|---|
| `format` | Pure parsing, validation, source spans, canonicalization, serialization, and a flow's graph. No I/O. |
| `catalogue` | Registered roots, reconciliation, identity and name conflicts, valid/invalid/unavailable entries, and resolving the commands a flow names. |
| `engine` | Input binding, preparation, runners (`argv`, `bash`), environment profiles, outcomes. |
| `protocol` | The local protocol's envelope, operation and error types and its frame codec, as pure code shared by every client and the runtime. No I/O. |
| `runtime` | Protocol endpoints, client sessions, approval channel, scheduler, the flow coordinator, job supervision, events, notifications. |
| `store` | SQLite state, signed policy record chain, migrations, keychain adapter. |
| `integrations` | The MCP adapter's tool surface and server, Raycast export manifests and reconciliation. |
| `cli` | Offline `check` and `format`, runtime client commands, the `mcp` subcommand. |
| `app` | The application core: view models for every §9.1 screen, actions, navigation, the protocol and approval-channel clients, every user-visible string, and the inert document model for Markdown and output. Builds and tests on Linux with a fake shell (decision 0007). |
| `platform-macos` | The macOS adapters behind the platform traits: presence, peer identity, keychain, background registration, notifications, protected access, process control. One such crate per platform. |
| `apps/macos` | The SwiftUI shell: generated bindings to `app`, the menu bar icon and menu, the decision window, the result, Secrets and setup windows, native text views for the document model, the open-URL handler. Draws state and forwards actions; holds no behavior (decision 0007). |

UI code never enters `format`, `engine` or `app`'s core; a shell contains no business logic, no protocol access and no strings of its own beyond the operating system's idiom. macOS process, permission, notification and keychain code stays behind platform interfaces in `platform-macos`.

### 2.3 Signing and identity

The app, runtime helper, CLI and bundled Bash are all signed with one identity, so macOS keeps Full Disk Access, keychain access and the background item stable across rebuilds and updates.

- **Identity:** one team. A release is signed with the team's Developer ID Application certificate, notarized and stapled, so a person installs it from a Homebrew cask or a downloaded archive and Gatekeeper accepts it; the owner's local builds are signed with the same team's Apple Development certificate (decision 0047). A contributor who builds from source signs with a team of their own, and macOS treats that build as another app.
- **Signed builds pass an explicit designated requirement** naming the team (`certificate leaf[subject.OU]`) under Apple's anchor and either the Developer ID intermediate and leaf or the development intermediate, never `codesign`'s default, which names the certificate itself and would stop matching every stored grant when the certificate is renewed. Every build carries the same one, and the runtime's peer check asks for it, so a release and a local build accept each other. Secret slots are created by the signed runtime, so their keychain partition list is the team's from the start (decisions 0003 and 0047).
- **Keychain access survives rebuilds** (decisions 0003 and 0005); background registration is decided in §2.4 (decision 0004). A build under another requirement can't read what an earlier one created: the runtime goes into lockdown, and recovery replaces the key nothing can read (decision 0047).
- **Releases are notarized.** `make release` signs with a secure timestamp, submits the bundle with `notarytool` under a profile the owner stores once, staples the ticket, checks it with `stapler validate` and `spctl`, and publishes `Overcoil-<version>.zip` with its SHA-256. The install and update scripts accept a quarantined bundle only when Gatekeeper does, and take the team from the installed app (decision 0047).
- **The first launch finishes an installation.** A cask or a download runs no install script, so every launch of an installed copy links `~/.local/bin/overcoil` and registers with Launch Services as `install.sh` does, and registers the background item (§2.4, `spec/storage/layout.md`).
- CI never holds a certificate. CI builds are ad-hoc signed for tests; signed builds are produced locally.

### 2.4 Background runtime

- The runtime helper lives inside `Overcoil.app` at `Contents/Library/LoginItems`. launchd starts it at login and relaunches it after an abnormal exit; a clean exit is not relaunched, and the app restarts a stopped helper with `launchctl kickstart` (decision 0004).
- Registration uses Apple's `SMAppService` as a login item; no property list is written for the helper, in the bundle or in `~/Library/LaunchAgents` (decision 0004).
- The runtime's background item can be switched off in System Settings. The app detects this and shows a banner; the CLI and Raycast shims return `runtime_unavailable` with the fix.
- On start, the runtime reconciles missed schedule occurrences (§6) and interrupted jobs (§5.5).
- Because the helper is an app bundle, it can post macOS notifications. It is the notification client the person sees under Notifications in System Settings, so its display name is one the person recognizes (decision 0009). The helper stays background-only and shows no menu bar icon; the menu bar extra belongs to the app (§9.7).
- The app itself starts at login, windowless, to host the menu bar icon. That second login item is registered through `SMAppService` while the settings file's `menu_bar.open_at_login` is true, its default (§8.6, §9.7).
- One runtime per user: singleton startup, stale-socket recovery and client version negotiation are part of the local protocol (`spec/protocol/transport.md`).
- Uninstalling drains the runtime and unregisters the background item, and the app's own login item when the person turned it on, before anything is removed. It keeps the person's command files and agent configuration files always, and keeps Overcoil's own data (the support directory and its keychain items) unless the person asks to remove it, in which case both go together (`spec/storage/layout.md`).
- Updates drain running jobs or ask the person to cancel them. The runtime is never replaced mid-run. An installer copies the new bundle beside the installed one and swaps them by rename; it never writes into the installed bundle and never re-signs in place, because macOS kills a running executable whose signature no longer matches its file (decision 0004). The updater's release waits until nothing is running and no Overcoil window is open; then the app starts the release's own `update.sh` and quits, and the script opens the app again (decision 0046).

### 2.5 macOS privacy permissions

Overcoil asks for **Full Disk Access** once, during first run, so scheduled runs can use Documents, Desktop, Downloads, iCloud Drive and external drives without prompts.

- macOS attributes a command's file access to the process responsible for it. The launchd-started helper is the responsible process for everything it spawns, and the privacy daemon attributes the helper to the outer bundle, so Full Disk Access is granted to `Overcoil.app`, never to the nested helper (decision 0008). A background process that loses this chain is denied `~/Documents` even with Full Disk Access.
- Full Disk Access can't be requested programmatically. First run opens System Settings at Privacy & Security, Full Disk Access (the `Privacy_AllFiles` anchor), where the app is listed once the helper's first probe has run, beside a floating Overcoil panel whose icon, the outer `Overcoil.app` bundle, the person drags into the list; the panel closes by itself once the grant shows (`spec/design/core-screens.md`, the drag-in panel). The helper learns that the grant changed from the `com.apple.tcc.access.changed` notification, and checks again when the app reads its status and the latest check is at least 5 seconds old, so a grant the notification never announces still shows; the app shows the helper's latest check (decision 0008).
- The helper checks the grant by reading one byte of the system privacy database, which only Full Disk Access permits and which never prompts, at startup, whenever it evaluates a run's gates, scheduled or not, and on those status reads, so nothing is spawned and no protected path is touched without the grant. When the grant is missing or revoked, runs whose working directory, executable or path inputs are in protected locations fail with `full_disk_access_missing` in milliseconds, and the app shows how to fix it (decision 0008).
- Some managed Macs block Full Disk Access. Overcoil still works for commands outside protected locations and says so.
- **A run without approval never gets the grant.** A command that needs no approval (§4.3) is started with its responsibility disclaimed, as its own responsible process, so the privacy daemon judges the program itself and Overcoil's Full Disk Access doesn't reach it; and a run whose invocation names a protected location needs approval. The daemon judges a disclaimed process by the bundle that holds the program it starts as, so such a run never starts from inside `Overcoil.app`: the bundled Bash runs it from a copy in the support directory, and a run whose executable sits in an Overcoil bundle needs approval (decision 0025).
- **One command's privacy grant never reaches another's runs.** macOS names a program outside a bundle by its path and a bundle's program by the bundle's identifier, so a grant to one shared copy of Bash would reach every run without approval of every command. Each command therefore runs without approval from its own bundle in the support directory, named after it, around a clone of the copy: a grant the person gives one command's runs, by a dialog or a switch, stays with that command and its revisions, and archiving the command removes the bundle and its grants. The doctor's `runtime.privacy_grants` probe asks macOS, without a dialog, which grants the copy and each command's bundle hold, and names them. A run whose `argv` executable is the person's own program keeps that program's identity and grants (decision 0028).
- **Nothing else Overcoil starts gets the grant either.** Only an approved run, and the bundled Bash asked its version for one, start under Overcoil's responsibility. Every other program the app or the runtime starts runs code the person's own files, another app or a server choose, and starts with its responsibility disclaimed: Fix with's login shell and version probe, `open` for a press, Connect's downloader and vendor installer, doctor probes and a run without approval's Bash version probe. Where the disclaim call is missing, none of them starts (decision 0029).
- Full Disk Access makes Overcoil's approvals more valuable to an attacker. That is why policy records are signed and high-impact decisions need Touch ID (§4.6–§4.7).
- Accessibility, Automation, Screen Recording and other permissions are not requested.

## 3. Command file format

### 3.1 Identity and location

- A command is one UTF-8 `.md` file whose opening YAML frontmatter declares its format version, `overcoil: 1` or `overcoil: 2` (§3.10). One command per file.
- Files declaring another `overcoil` version stay visible as unsupported and never run; the engine never guesses.
- `id` is a required lowercase UUID, generated on creation or explicit adoption. It survives renames and moves. Exports and durable references always use the ID.
- `name` is a lowercase slug, unique within its registered root. Lookup accepts an ID, `root/name`, an unambiguous `name`, or `root/path.md`, which also names a file that declares no ID so it can be shown.
- Two discovered files with the same ID are a conflict; neither runs until the person resolves it. Duplicating a command generates a new ID and needs approval. Reusing a deleted command's name never inherits its approval or exports.
- Discovery never edits a file to insert an ID. Copying a file to another Mac copies the definition, not approvals, grants or credentials.
- Saved examples for a command live in a sibling folder named after the file without `.md`, plus `.examples` (for `log-report.md`: `log-report.examples/`) (§7.4).

### 3.2 Example

````markdown
---
overcoil: 1
id: "8730cfc7-f70a-4e48-b37f-bff7d321c5e0"
name: print-message
title: Print a message
description: Prints the supplied message to captured output.
tags: [example]
risk: low
cwd:
  workspace: home
  path: "."
timeout_seconds: 10
params:
  - name: message
    type: text
    default: "Hello from Overcoil"
    max_length: 200
---

# Print a message

Prints the supplied text using the system printf program.

## Run

```argv
["/usr/bin/printf", "%s\n", {"param": "message"}]
```
````

The same Run block as Bash:

```bash
set -euo pipefail
printf '%s\n' "$OC_MESSAGE"
```

`home` is a built-in workspace mapped to the user's home folder; other workspace names are machine-local settings. A new command always starts unapproved, whatever its `risk`.

### 3.3 Frontmatter

| Field | Required | Contract |
|---|---|---|
| `overcoil` | Yes | Integer format version: `1` or `2`. |
| `id` | Yes | Canonical lowercase UUID; immutable. |
| `name` | Yes | Lowercase slug, unique within the root. |
| `title` | Yes | 1–80 Unicode scalar values. |
| `description` | No | Author's summary; never presented as verified behavior. |
| `tags` | No | Strings for grouping and search. |
| `risk` | Yes | `low`, `confirm` or `destructive`. The author's statement of what a run can change; sets the run setting's default, `touch_id` for `confirm` and `destructive` (§4.3); never grants permission. |
| `run` | No | `automatic` or `touch_id` (Touch ID on every run). Absent, `automatic` when `risk` is `low` and `touch_id` otherwise. Behavior: inside the executable digest (§3.8, §4.3). |
| `schedule` | No | When the command runs on its own: one to 16 schedules, each with a schedule proposal's `timing`, `inputs`, `missed` and `overlap` (§6). Behavior: inside the executable digest, so the version's one Touch ID approves them (§4.3). |
| `buttons` | No | The buttons the command is on: `raycast`, `stream_deck` or both (§9.4, §9.8). Outside the executable digest; the admission records it, so adding a button needs the version's one Touch ID and taking one away doesn't (§4.3). |
| `params` | No | Ordered input declarations (§3.7). Absent means no inputs. |
| `cwd` | Yes, except on a flow (§3.10) | Absolute path, or `{workspace: <name>, path: <relative path>}`. |
| `env` | No | Map of variable names to literal strings or `{secret: <slot>}` references (§8.4). |
| `profiles` | No | Environment profile names the command needs (§5.3). Granted at approval. |
| `timeout_seconds` | No | Integer, default 60, allowed 1–3,600 (a lower local cap may apply). A flow's deadline and a service's lifetime are the exceptions (§3.10). |
| `success_exit_codes` | No | Non-empty list of distinct integers; default `[0]`. Signals never count as success. |
| `enabled` | No | Default `true`. `false` is an extra veto; `true` never clears a human disable. |
| `metadata` | No | Inert map for display or editor extensions; never read as behavior. |
| `aliases`, `cssclasses` | No | Inert string lists for note-editor compatibility. |

Version 2 adds `outputs`, `lifetime`, `ready`, `ready_timeout_seconds`, `stop_grace_seconds`, `exclusive` and `effects` to commands that run a process, and `max_parallel` to a flow, which declares its outputs in its flow block (§3.10).

The file holds how and when the command runs, its `run` setting and its `schedule`, and the buttons it is on. Hotkeys, approvals, workspace paths, profile definitions and secret values live in local state, never in the file. Unknown fields fail validation with a suggested fix; custom properties belong in `metadata`. The format spec (`spec/format/`) lists every nested key and bound.

### 3.4 Parsing rules

- Use a CommonMark-based structural parser with source spans.
- Frontmatter is one YAML mapping with unique string keys and JSON-compatible values. Reject duplicate keys, multiple documents, anchors and aliases, merge keys, custom tags, and unquoted scalars with ambiguous types (such as `yes`, `no`, `on`, `off`, or octal-looking numbers).
- There is exactly one `## Run` section: a flush-left level-2 heading, ending at the next level-1 or level-2 heading. It contains only blank lines and one flush-left fenced code block whose info string is exactly `argv` or `bash`, or, in a version 2 file, `flow`. Headings inside quotes, lists or code blocks don't count. Everything else is documentation.
- Accept LF and CRLF. Normalize the Run block to LF and hash exactly the bytes that execute. Keep original bytes for full-file revisions and edits. No Unicode normalization.
- Limits: 1 MiB per file, 32 parameters, 256 `argv` elements, bounded YAML/JSON nesting and pattern size. Oversized input is rejected before expensive work. Limits are part of the format contract.
- Parsing never executes anything or loads external content.

### 3.5 `argv` blocks

- Strict JSON: one non-empty array; duplicate object keys rejected.
- The first element is a literal absolute path or a bare executable name resolved against the run's `PATH` (§5.3). Relative paths containing `/` are unsupported. Parameters can't choose the executable.
- Every later element is a literal string or exactly `{"param": "<declared name>"}`, which fills one whole argument. No concatenation, shell tokenization, globbing, expressions, conditional arguments or secret references. `{{message}}` stays literal text.
- Encoding: text, enum and path values become their string; integers become base-10; booleans become `true` or `false`. Empty strings stay empty arguments. NUL is rejected in every process string.
- This protects Overcoil's argument construction only; the target program can still treat a value as an option. Authoring guidance covers end-of-options markers.

### 3.6 `bash` blocks

- Run with Overcoil's bundled GNU Bash 5.x, never `/bin/bash`. The exact version is pinned per Overcoil release, 5.3.20 built from source with its source and license in the bundle (decision 0006), and recorded on every run.
- Invoked non-interactively as `bash --noprofile --norc <private temp file>`. The prepared source is written to a private temp file, executed, and removed with the job. Overcoil adds no shell options.
- Parameters arrive only as `OC_<NAME>` environment variables; nothing is substituted into source.
- The environment never contains `BASH_ENV`, `ENV`, exported functions (`BASH_FUNC_*`), `SHELLOPTS`, `BASHOPTS`, `CDPATH`, `GLOBIGNORE` or other startup controls.
- The bundled Bash's directory is first on `PATH`, so `bash helper.sh` and `#!/usr/bin/env bash` scripts use Bash 5. A script with a `#!/bin/bash` line still gets macOS's Bash 3.2; authoring guidance says to run helpers as `"$BASH" helper.sh`.
- Minor and patch Bash updates ship with Overcoil releases without re-approval. Moving to another Bash major version is a format change.
- Other fences (`sh`, `zsh`, `python`, `node`, …) are unsupported. Scripts may call any installed interpreter or agent CLI explicitly.
- Bash is GPLv3 and ships as a separate executable with its license and corresponding source (decision 0006).
- An approved script can do anything the user can, plus what Overcoil's Full Disk Access allows; a run without approval gets none of Overcoil's access (§2.5, §4.3). Lint findings are advisory.

### 3.7 Parameters

Names match `[a-z][a-z0-9_]{0,47}` and are unique, so `OC_` + uppercase name is unambiguous. Authored `env` entries can't use the `OC_` prefix.

| Type | Values and constraints |
|---|---|
| `text` | Unicode string; default max 4,096 scalar values; optional `min_length`, `max_length`, `pattern` (bounded, full-match), `multiline` (default false). |
| `enum` | One of a non-empty list of distinct strings in `values`. |
| `integer` | JSON integer within ±(2^53−1); optional `min`, `max`. |
| `boolean` | JSON boolean; passed as `true` or `false`. |
| `path` | Non-empty string, resolved against `cwd` if relative. `must_exist` defaults false; `kind` defaults `any`. `kind: file` or `directory` implies existence. No `~` or shell expansion. Version 2 adds `within`: roots the resolved path must lie under, checked at binding and again at dispatch. |
| `json` | Version 2 only. A JSON value valid against the declared `schema`, at most 1 MiB, written to a file under `OC_INPUT_DIR` whose path is the `OC_<NAME>` binding. Its string form is RFC 8785 canonical JSON. Can't be `sensitive`. |

- Common optional fields: `description`, `default`, `sensitive` (default false).
- Every parameter must be supplied or have a valid default. Sensitive parameters can't have defaults and must be supplied on each run, so commands with sensitive inputs can't be scheduled.
- Structured requests reject unknown names, nulls and type coercion. The CLI converts its string arguments with documented rules before making the same typed request.
- Aggregate argv plus environment is bounded (§5.7) and checked after secrets resolve, before spawn.
- `sensitive` controls display and retention only; it doesn't hide a value from the process. Credentials belong in secret grants.
- Path checks, `within` included, happen at preparation and again at dispatch. They don't confine what a script can read.

### 3.8 Revisions and digests

| Identifier | Contents | Used for |
|---|---|---|
| Full-file revision | SHA-256 of the exact file bytes | Optimistic writes, history, documentation changes |
| Executable digest | Versioned canonical form of behavior fields plus normalized Run bytes | Approval of a definition |
| Invocation fingerprint | Executable digest, bound inputs, profile and configuration revisions, applicable policy | Authorization of one dispatch |

- The executable digest covers format and canonicalization versions, `id`, runner (`argv`, `bash` or `flow`), normalized Run bytes, parameter declarations and defaults, `cwd`, `env` bindings, `profiles`, `timeout_seconds`, `success_exit_codes`, `risk` and `run`. Defaults are materialized, except `run`, written only where it differs from its default (`run: touch_id` with `risk: low`, `run: automatic` with any other `risk`), and a service's `stop_grace_seconds`, which is written only when it isn't its default of 2 so files valid before it keep their digest; mapping keys are sorted, array order and strings preserved.
- Version 1 files keep canonicalization 1 byte for byte, so no approval is disturbed by version 2. Version 2 files use canonicalization 2, which also covers the §3.10 fields and canonicalizes a `flow` block as its parsed structure in RFC 8785 JSON, so reformatting the block's YAML doesn't change the digest.
- `title`, `name`, `description`, `tags`, prose and inert fields are excluded, but their changes stay visible as "changed since review". `enabled` is checked separately as a veto.
- A saved examples folder has its own revision (a hash of its files); it's not part of the executable digest (§7.4).
- Any future behavior field must be added to the digest contract before it can affect execution.
- The `format` module is pure: bytes in; structure, spans, diagnostics and digest input out. Generated files serialize deterministically. Edits to existing files preserve untouched spans. `overcoil format` prints to stdout; writing a registered file goes through the managed write path (§8.2).

### 3.9 Fixture corpus

The format fixtures (`spec/format/fixtures/`) are harmless valid examples and paired invalid examples with expected diagnostic codes and spans. They cover direct and Bash forms, every parameter type, profiles, missing dependencies, malformed structures and revision changes. Destructive behavior uses disposable fixtures only. Any database-reset example must pin its endpoint, port and identity explicitly and clear ambient connection variables, and must be tested against a disposable database.

### 3.10 Composed commands (format version 2)

Format version 2 (`overcoil: 2`) lets one command run others. A runtime that knows only version 1 refuses version 2 files (§3.1), and every rule below applies to version 2 files only.

**The `flow` runner.** A flow's Run block is a fenced `flow` block, written in the frontmatter's YAML subset: a list of steps, each naming another command or flow by its immutable ID, with its name as a display hint that `check` compares. A flow runs no process and has no script, so `cwd`, `env`, `profiles`, `success_exit_codes`, `effects` and `exclusive` are refused on it, and it declares its outputs in the flow block, each read from a step, instead of in the frontmatter. Sub-flows nest to a depth of 3, and a cycle is a check error. Only the runtime starts a flow's steps (§4.9).

**Steps.** The step vocabulary is closed: no expressions, templating or inline code. A step can:

- bind each child input to a literal, a flow input, an earlier step's typed output or deliverable, a fan-out item, a service's readiness value, a leased number, or outputs collected across a fan-out. `check` type-checks every binding against the producer's `outputs` and the consumer's declaration.
- run only when a condition holds: an earlier step's process or task outcome, or an assertion from the saved-example vocabulary (§7.4) over its output or over one of the flow's own inputs that isn't sensitive, combined with `all`, `any` and `not`. A condition over a step that didn't run is false.
- follow the steps it names, by default the one before it, or run beside earlier steps.
- stop the flow on failure or let it continue, or always run once the others settle, as a clean-up step. Once the flow reaches its deadline, or a step's outcome becomes unknown at a restart, nothing more of it dispatches, clean-up steps included, though an offer it left can still be taken (§4.9, §5.5).
- fan out over a list, up to a declared maximum and parallelism. More items than the maximum fail the step; the list is never truncated.
- run inside a scope of services, which start first, must report ready, and are stopped when the scope's steps settle. A scope can lease distinct numbers from a range, such as ports, to each live instance.
- poll a child until an assertion over that attempt's declared outputs holds, holding no process and no running slot between attempts.
- retry a child declaring `risk: low`, up to 3 times after its first run, on `failed` or `timed_out` only.
- put a person in front of the child: `wait`, `offer` or `skip` (§4.9). A step whose child needs a confirmation must declare one. A step that offers, by `offer` or over a hand-off's cap, can say how long its offers stay open.
- detach the child into an independent run, deduplicated by a key for 7 days and bounded by how many of the step's detached runs are alive at once and start each day.
- name the steps whose summaries, joined, become the flow's, and the steps whose deliverables survive the flow (`keep`).

**New on version 2 commands that run a process** (`json` parameters and `within` also on flows):

- `outputs`: a bounded subset of JSON Schema describing the typed values the command reports in its result file (§7.1).
- `json` parameters and `within` on `path` parameters (§3.7).
- `lifetime: service`, with a readiness schema and timeout: the command writes JSON to `OC_READY` when it is ready to serve. It may declare a stop grace of 2 to 60 seconds between `SIGTERM` and `SIGKILL` (§5.6). A service runs only inside a flow's service scope.
- `exclusive`: names of one-at-a-time resources. The runtime never runs two commands sharing a name at once, from any surface; a later run queues behind the earlier one.
- `effects`: `none`, `local` (the default) or `external`, an author statement that verification relies on (§7.4).

**Time.** A step's process keeps the 3,600 s cap. A flow's `timeout_seconds` is the deadline of the whole flow, up to 86,400 s, on a clock that keeps counting through sleep, and its `max_parallel` (1–8) bounds its live steps. A service may declare up to 86,400 s, and its scope also bounds it.

**What the file shows.** Review draws the flow from the file: its steps, bindings, order and conditions. Files that steps exchange through the shared scratch folder (§7.2) aren't drawn; review names the steps that can read and write it. A `bash` command stays one step, and the calls detected in it are labelled as found by matching patterns, not traced (§4.8).

The format spec owns the grammar, reserved names, nesting and size limits, and diagnostics.

## 4. Trust and authorization

### 4.1 Threat model

- **Untrusted input:** discovered files, agent proposals, imported scripts, command prose, and command and agent output. Imperative text inside any of them is data.
- **Enforced:** every request through Overcoil's own interfaces passes the gates in §4.2.
- **Not promised:** isolation from hostile programs running as the same user (they can run code directly, delete Overcoil's data, or read what the user can read), containment of approved scripts, which run with the user's privileges plus Overcoil's Full Disk Access, and containment of runs without approval, which run with the user's privileges and nothing of Overcoil's. That is no more than an agent with an unrestricted shell could already do in its own session, but more than an agent whose own shell is sandboxed can, so an agent host starts runs without approval only when the person allowed it (§4.3).
- **Overcoil-specific goal:** Overcoil must not turn same-user file access into access the user didn't grant — its keychain secrets, its Full Disk Access, or unattended execution. Signed policy records (§4.6) and human presence (§4.7) exist for this.
- A program with macOS Accessibility permission can operate the window like a person. Human-presence prompts can't be satisfied that way.

### 4.2 Gates

Every run — manual, agent, Raycast, scheduled or verification — must pass all gates at its dispatch boundary.

| Gate | Required fact |
|---|---|
| Valid definition | Current source passes checks and its identity is unambiguous. |
| Integrity | The policy records involved verify against the signed chain (§4.6). |
| Admission | A person approved this executable digest together with its profiles, grants and configuration revisions, or the command needs no approval (§4.3). A flow's step needs the admission the flow pinned (§4.9). |
| Enabled | No human disable and no `enabled: false`. |
| Caller | The caller's enrolled principal, or for a flow's step the runtime's own flow-run caller, may run this command; nested runs are rejected (§4.5). |
| Invocation | The run setting in force is `automatic` (or an `allow_scoped` scope recorded earlier covers the inputs), or a fresh single-use confirmation exists, with Touch ID for `touch_id`. |

Missing, corrupt or unverifiable policy fails closed. Each command has one current admission generation; superseded approvals never reactivate. Restoring an old file from backup never restores an old approval or reverses a revocation.

### 4.3 Approval and the run setting

Every new or behaviorally changed command starts as a proposal, unless it needs no approval (below). One Touch ID approves it: the admission binds the command ID, executable digest, its run setting and its schedules, the saved secrets it uses, and the profile and configuration revisions it relies on, and it is never asked about again until it changes. Rejection stores a note the agent can read. A flow's approval also pins each child and derives each step's grant from the child (§4.9). Approval doesn't mean the code is correct or sandboxed. `spec/policy/approval.md` is the contract.

| Run setting | Behavior |
|---|---|
| `automatic` | An approved run proceeds with no prompt, with any inputs the file accepts, whatever the file's `risk`. |
| `touch_id` | Every run waits in the decision window for the person's Touch ID on its prepared invocation. |

- **The file says how it runs.** `run` is in the file and the digest; the agent suggests it, and a missing `run` is `touch_id` for `confirm` and `destructive`. A command of any `risk` may say `run: automatic` and keep its honest `risk`: nothing checks a risk label against the script, so a rule tying the two only pushed authors to mislabel. The decision window then says before the tap that its file marks it destructive and that it runs without asking, on its schedule too. Changing it needs a new approval. The person picks no policy.
- **Run policies carried over.** Admissions recorded under the earlier policies keep running: `allow_scoped` as `automatic` (inside its scope when it has one, `touch_id` outside it), `confirm` and `confirm_target` as `touch_id`, until the file changes. The typed target challenge is not asked for.
- **Commands that need no approval.** A command runs without approval when the engine finds, from the file and its own records and never from what a client says, that it references no secret, names no profile, has no `schedule` in its file, is on no button (no `buttons` in its file, no Raycast export, no Stream Deck key, not requested by a Raycast or Stream Deck client), and, for a flow, every child meets the same and no step can make an offer; and the run's invocation names no protected location. Such a run is started with its responsibility disclaimed, so it gets none of Overcoil's Full Disk Access (§2.5): it can do no more than a program the person started in their own session. An agent host connected over MCP starts one only when the person allowed it, with a switch on its Connect page, off by default and decided with the same Touch ID, or later in the Connections window with Touch ID, because an agent whose own shell is sandboxed would otherwise reach outside its sandbox through Overcoil; without it the run is refused with `not_approved` and the reason `client_not_allowed`, and an agent never asks for it. The app, the CLI, Raycast and the Stream Deck plugin read no such grant. It still passes every other gate, and a `touch_id` one still asks. It is not contained or sandboxed, and Overcoil never says so. Adding a secret, a profile, a schedule or a button makes the command need approval from then on.
- **A changed command runs nothing until its new version is approved.** Every run of it, manual, agent, button or scheduled, is refused with `not_approved`; Overcoil never runs the version approved before in its place (§8.2). Decline in the decision window rejects the new version with an optional note for the agent.
- New approval is required when executable content changes, a schedule is added, changed or removed, a secret reference or a button is added, or workspace or profile mappings change. Taking a button away keeps the approval (decision 0027).
- Approval doesn't freeze external files, installed tools, agent CLIs or remote services.

### 4.4 Prepared invocation and dispatch boundary

- **Preparation** captures the source once, binds inputs and defaults, resolves `cwd` and the top-level executable or interpreter, builds the environment (§5.3), and attaches policy and configuration revisions. Secret values stay unresolved.
- **The person confirms this captured object,** with Touch ID, for a command whose run setting is `touch_id`. Sensitive inputs appear only in the trusted app and are masked elsewhere. Internal fingerprints of sensitive values use keyed commitments, never plain hashes.
- **Confirmations** are owned by the runtime, expire after 5 minutes by default, the settings file's `confirmations.lifetime_seconds` (sooner on any relevant change), and can be used once. Clients receive request and run IDs, never reusable approval tokens.
- **Immediately before dispatch**, the runtime re-checks source identity and digest, conflicts, integrity, admission, disable state, caller, grants and top-level executable resolution. It then commits confirmation consumption (or scoped-grant use) and the dispatch decision in one transaction. That commit is the dispatch boundary: if it fails, nothing spawns. Cancellation or revocation committed before it prevents the run; after it, cancellation is a best-effort stop.
- Only captured source and inputs execute. Edits saved after the boundary affect future runs, never the running bytes.
- A configuration change invalidates pending confirmations. Queued runs pass the gates again before dispatch. A runtime restart drops pending preparations and never replays queued or interrupted work. A parked flow holds neither, so it stays parked (§5.5).

### 4.5 Clients and the approval channel

- **Principals.** The person enrolls each client (the app, the CLI, each MCP client setup, Raycast, the Stream Deck plugin) as a principal with bounded capabilities and a runtime-verifiable credential. A client reads only the runs it started until the person grants more; reading scheduled runs is a grant for every kind, the CLI included (§9.3). Enrollment requires human presence. For Raycast, the Stream Deck plugin and the agent hosts Overcoil supports, Claude Code and Codex, the app begins the enrollment itself when the person presses Connect, after adding its server to the host's configuration and, when the host isn't on the Mac, running the vendor's official installer, so the person never starts a session or opens Terminal to connect; the person still approves exactly that enrollment with presence (decisions 0012 and 0023); in first-run setup, every enrollment the person chose is approved with the first folder's registration under one presence assertion (decision 0049). A principal owns its request deduplication, cancellation rights and history visibility. Names a client claims about itself (including MCP `clientInfo`) are stored as metadata, never as identity.
- **Approval channel.** Only the app's trusted native backend can send approvals, grants, pausing and resuming schedules and other human decisions. It uses a separate endpoint; the runtime verifies the connecting process's code signature (same Team ID and expected identifier) before accepting anything (decision 0005). There is no `--approve`, `--human` or confirmation-token bypass in the CLI or MCP.
- **Agents** can create and revise proposals inside roots they're allowed to write, a command's schedules and buttons included, archive their own unapproved proposals, request runs and read their own runs; a command that needs no approval runs for an agent host only once the person allowed that agent to run commands without approval (§4.3). Through Overcoil's interfaces they can't approve, change policy, add credentials, register roots, enroll clients, change a profile an approved command uses, or pause schedules. They save, edit and delete the profiles no approved command uses, and read routine state. They can ask: a request for a change to a profile an approved command uses, for `runs.observe_scheduled`, for an artifact's deletion or protection or for a routine state reset waits in the decision window, decides nothing until the person answers it, and expires after 7 days (decision 0027). Every default and decision a person may change is a key of the settings file, which the person or their agent edits (§8.6): a preference applies when the file is saved, and a safety value the agent writes there is only a proposal, which applies on save when it makes Overcoil stricter and waits for the person's Touch ID when it makes it looser, or stricter in a way that deletes kept data or cuts off access. No gate reads the file, so an agent's edit can narrow what it and others may do but never widen it, remove history or disconnect anything. Sharing another run with an agent is an explicit person action.
- **Nested runs** are not supported. A request whose caller process descends from an active run, or carries that run's `OC_RUN_ID` context, is rejected with `nested_runs_unsupported`. This is best effort: a detached process can escape, but its request is then an ordinary request that must pass every gate. Composition doesn't use this path: the runtime starts a flow's steps itself (§4.9), and a step that opens a session is refused like any other process inside a run.
- **Provenance.** Changes made outside Overcoil appear as external edits unless stronger evidence exists. Overcoil can't attribute or prevent activity outside its interfaces.

### 4.6 Signed policy records

- **Scope.** Authoritative policy is stored as an append-only chain of records in SQLite. That covers admissions (a flow's with its child pins and step grants), run policies, grants, schedule enablement, client enrollment and capability grants, root registration, profile definitions, disable and revoke state, and integrity recoveries.
- **Record shape.** Each record holds a sequence number, the previous record's hash, a timestamp, the payload, and an HMAC-SHA256 over all of these with a 256-bit key.
- **Key and head.** The key is generated on first run and stored in the login keychain, readable only by Overcoil's signed app and runtime (decision 0005). The keychain also holds the latest sequence number and head hash, updated with every policy change.
- **Verification.** The runtime verifies the full chain at startup and each new record as it's written, and checks the records a dispatch depends on at the dispatch boundary.
- **Integrity lockdown.** An edited, inserted, deleted, reordered or rolled-back record (a head behind the keychain value), or a missing key, puts Overcoil into lockdown. Nothing dispatches, schedules pause, and the app explains what happened. Overcoil never silently creates a new key over existing records.
- **Recovery** requires human presence. The person sees the cause and either re-trusts the current store, which keeps its roots, clients and profiles in a new chain, or resets the chain to a fresh key. Either way the person approves again every command they want, and the old chain is kept as evidence.
- **Re-approving unchanged commands together.** After a re-trust, the commands whose files still match an approval the old chain recorded can be approved again together with one human-presence step. "Unchanged" is judged only from old records whose codes still verify under the key, about a command none of whose old records fails, and it is an offer, never a grant. The person sees every command in the batch with that approval's policy and scope, and is told that a later change the lockdown's cause removed can't be ruled out. Each re-approval repeats the old approval exactly and is its own new admission in the new chain; anything different is reviewed on its own. After a reset, or with a new key, nothing is offered.
- **Not in the chain:** the catalogue cache, run history, output and artifacts. Losing them never grants anything, and history loss is shown as such.

### 4.7 Human presence

These decisions require Touch ID or the account password through macOS LocalAuthentication in the app, each a page of the decision window (`spec/policy/approval.md`):

- approving a new or changed version, with its run setting, the saved secrets it uses and the flows it re-acknowledges
- running a `touch_id` command, once per run
- saving, replacing or deleting a saved secret
- connecting a client (an agent host, with its runs without approval when the person turns that on, Raycast, the Stream Deck plugin) or adding a command folder, and allowing a connected agent host to run commands without approval
- changing a profile that approved commands use, which the agent asks for with a request
- enabling a disabled command, and restoring an archived one
- turning a Raycast or Stream Deck switch on in the Commands window for an approved command, which approves the file as the switch writes it
- recovering from integrity lockdown, and re-approving unchanged commands together after it
- changing how long run history is kept in the app
- loosening a safety setting the settings file asks for, or tightening one in a way that deletes kept data or cuts off access, one Touch ID for every such change one save asks for (§8.6)
- granting a client `runs.observe_scheduled`, or the CLI access to every run, which the client asks for with a request

The app backend obtains the authentication and sends a short-lived, single-use assertion with the decision over the approval channel; the runtime rejects these decisions without one (`spec/policy/approval.md` defines the assertion). The Touch ID dialog closes before its challenge expires, and a challenge never outlives the confirmation it answers: dialog timeout ≤ challenge lifetime ≤ the confirmation's remaining lifetime, so an answer the person gave is never refused as too late. The dialog never rises by itself for an approval, a connection, a folder, a grant or a settings change. Taking an offer and opening a waiting step are ordinary in-app decisions, and the run each starts asks for Touch ID when its child's run setting is `touch_id`.

The approval channel and human presence prove different things. The channel proves that a decision came from the app's own window, so no agent tool, CLI command or shim can make one. It can't tell who pressed the button: a program operating the window (§4.1) can make an in-app decision the way a person would. Only the decisions listed above prove that a person was present.

### 4.8 What Overcoil may claim

- Keep author statements (title, description, risk, prose) visually separate from facts the engine resolved (paths, inputs, profiles, grants).
- Never call a script safe because of its syntax, risk label, a successful preview or a zero exit code. Static warnings (secondary evaluation, broad deletes, credential-looking literals) never grant anything.
- Hashing pins reviewed source and behavior fields only. External scripts, packages, binaries, agent CLIs and remote services can change.
- "Process succeeded" and "task complete" are different claims (§7.1). "Verified" only means the recorded examples passed on that revision (§7.4).
- "Flow succeeded" means only that every step that ran met its branch rules; the task outcome is shown beside it, and neither is ever labelled safe or verified.
- "Runs unattended" is an engine-resolved fact computed from author statements (`risk`, `run`) and the person's approvals, and says so: "its author set these steps to run automatically, and you approved them", never "the engine showed this is low risk".
- "Runs without approval" says only that the command uses nothing Overcoil adds, never that it is safe, limited or sandboxed.
- Review states plainly that a condition on an agent's output lets the agent choose between branches, that `within`, leases, caps, tool lists and credential profiles are not containment, that files passed through the shared scratch folder aren't drawn, and that approval doesn't pin prompt files read from a repository (§7.3).

### 4.9 Composed commands

**What a flow's approval binds.** A flow's admission binds its own executable digest, which covers its steps, literal inputs, bounds, person steps, caps and leases, and, for each child, the child's ID, executable digest and admission generation. Every child must be approved: on its own first, or, for a command child that needs no approval and has none in force, by the flow's own tap, which appends that child's admission before the flow's (decision 0033). Its profiles, secret grants and roots stay in its own admission; a flow adds none.

**Step grants.** Each step gets a grant the runtime derives from its child's run setting in force: `allow_scoped`, with the mixed scope below, for an `automatic` child, and `confirm`, asking for Touch ID when reached, for a `touch_id` child (`spec/policy/approval.md`). The person chooses no grant, and a grant is never wider than the child's own approval in force. Literal inputs are granted exactly; an input bound from an earlier step is granted as any value valid against both the producer's `outputs` and the child's declaration, and review lists each such edge for the person to accept. When a flow needs more than a child's approval allows, the approval is refused until the child's file is changed and approved; a flow's decision widens no child.

**Capture and dispatch.** At the flow's dispatch boundary, one transaction captures the flow and the source of every child it pins and checks each against its pin; if any check fails, nothing starts. Each child then passes every gate at its own boundary (§4.2) with the runtime's flow-run caller, which no socket can obtain, and executes the captured bytes. A revocation or disable of the flow or of a child it pins, committed mid-flow, stops every later step. Revoking the principal that requested the flow, or pausing or removing the schedule that did, starts nothing new from it and asks the person whether its running flows stop or finish; the question's ready answer is Stop when disconnecting a client and Let them finish when pausing schedules (§8.6), a decision that leaves the choice out stops them, and lockdown stops them either way. A child that conflicts with a live run of its command, or shares an `exclusive` name with one, queues behind it instead of failing with `already_running`.

**Only the reviewed file chooses commands.** Agent output reaches later steps only through declared bindings and conditions, as data checked against declared types. A condition over an agent's output lets the agent choose among branches the person reviewed, and review badges every edge and condition an agent feeds. The runtime starts a flow's steps without a session. A process inside a run that opens one is refused, best effort, and a detached process that escapes the check makes only ordinary requests that pass every gate (§4.5).

**Effective risk and unattended runs.** A flow's effective risk is the highest of its own `risk` and the `risk` of every step not behind a person step; the engine records it and the decision window shows it. A flow can run unattended only when every step it can dispatch without a person has an `automatic` child, so its step grant is `allow_scoped`. The engine computes this at approval, at enabling and at each boundary, and shows it as "Runs unattended" or as the reasons it can't. An unattended flow:

- may dispatch those steps with literal inputs or with dynamic inputs inside the declared schemas, fan out within its bounds, run until its deadline, start detached low-risk runs within their caps, retry declared low-risk steps, and create offers and notifications;
- never dispatches a `touch_id` child (in a scheduled flow, such a step is an offer or skipped), contains no waiting step, runs no child with a `sensitive` parameter, runs no child whose approval changed since the flow's admission, and never chooses a command from data, adds steps or changes grants.

**Offers.** An offer records the step, the child, its bound inputs and why it needs the person. It authorizes nothing: taking it in the app is an ordinary run request, with a fresh preparation and the confirmation, and a `low` child offered by choice runs under its own policy. An offer expires after the lifetime its step declares, up to 7 days and 24 hours by default, or when its child changes, and survives a restart and the end of its flow, because nothing is prepared until it is taken. A detached hand-off over its caps becomes an offer, never a silent drop.

**Waiting steps** exist only in flows started by hand; approving a flow whose file has a schedule and a waiting step is refused. A waiting step parks with no process, preparation or confirmation. Opening it prepares the invocation and raises an ordinary confirmation (§4.4). The park survives restart and sleep up to the step's declared limit, at most 24 hours, after which the step settles as skipped; it ends sooner when its flow reaches its deadline. While parked, the flow holds its own command's run slot.

**Child revisions.** A child's new admission generation sends every flow that pins it back to review; their schedules show "needs review" and stay evaluated and blocked. The child's review lists the flows and schedules that use it ("Used by") and can re-acknowledge them in the same decision when nothing that matters for trust changed in the child: its `risk`, `effects`, `exclusive` names, profiles, secret slots, recipe and write mode and `check` findings are unchanged, for an agent routine so is its Run block, where its tool list and prompt are written, and every binding still type-checks and the step grants derived again from the new child grant what the flow passes as before, adding at most the default of a new parameter the flow doesn't pass, each within its new policy and scope. The review shows each flow's recomputed unattended eligibility beside the old one; any change in it, or anything else, needs the flow's own review. A child edited on disk but not yet approved doesn't affect running flows, and a flow's own revision leaves its children untouched.

**Human decisions.** Approving a flow, re-acknowledging flows after a child changes, taking offers, answering waiting steps, skipping a flow's clean-up steps when cancelling it, letting a withdrawn requester's running flows finish and pausing or resuming a flow's schedule are human decisions on the approval channel (§4.5).

## 5. Execution

### 5.1 Local protocol

- A versioned request/response protocol over per-user Unix domain sockets in Overcoil's application-support directory, with `0700` permissions. The approval channel uses a separate endpoint (§4.5).
- The contract (`spec/protocol/`) covers version negotiation, capability discovery, singleton startup, stale-socket recovery and "incompatible runtime" errors.
- Long operations return durable request and run IDs; clients poll or subscribe. Disconnecting a client never cancels unrelated jobs.
- Command output travels as data inside structured envelopes. Subprocess bytes never mix into protocol framing, CLI JSON or MCP messages.

### 5.2 Check, preview, preflight and verification

| Operation | What it does | Runs target code? |
|---|---|---|
| `check` | Validates format and declarations from bytes. | No |
| Catalogue inspection | Checks identities, paths and local configuration from metadata. | No |
| `preview` | Binds inputs and describes the invocation from known state; marks unresolved facts. | No process, network, probe or keychain unlock |
| Preflight | An explicit, disclosed probe (e.g. `doctor` checking an agent CLI's sign-in). | Only when requested and authorized |
| Verification run | Runs saved examples and evaluates their checks (§7.4). | Yes, through every gate |

`dry-run` may exist as an alias for `preview`; its output states that nothing was simulated. Running `--version` on a tool is execution and never happens during preview.

A flow's preview describes its own invocation and each first-level step with its literal inputs. Inputs bound from earlier steps show as decided at run time, with their schema, and a fan-out shows its bounds, not its items. The preview is bounded in size and marks where it was cut.

### 5.3 Run environment and profiles

**Baseline.** Every run starts from the same minimal environment, whatever surface requested it:

- `HOME`, `USER`, `LOGNAME`, a private per-run `TMPDIR`, and a documented UTF-8 locale.
- `PATH` = the bundled Bash directory, then `/usr/bin:/bin:/usr/sbin:/sbin`.
- `OC_` bindings: one per parameter, plus `OC_RUN_ID`, `OC_RESULT`, `OC_ARTIFACT_DIR` and `OC_STATE_DIR` (names frozen in `spec/environment/`). Version 2 adds `OC_INPUT_DIR` (the run's `json` parameter files), `OC_FLOW_DIR` (a flow's shared scratch folder, §7.2), `OC_READY` (a service's readiness file) and `OC_PARENT_RUN_ID` (informational only).
- Nothing is inherited from the launcher, terminal, MCP host or the runtime's own environment. Agent and API credentials are never passed unless a profile passes them by name or a secret grant injects them.

**Profiles** are named, human-owned local settings that extend the baseline:

- `path_prepend`: absolute paths, or `~/` paths that Overcoil expands, added after the bundled Bash directory.
- `pass`: variable names copied from the runtime's login-session environment (for example `SSH_AUTH_SOCK`).
- `set`: literal, non-secret values.
- Profiles can't touch protected names (`OC_*`, `HOME`, `USER`, `LOGNAME`, `TMPDIR`, `BASH_ENV`, `ENV`, `BASH_FUNC_*`, `SHELLOPTS`, `BASHOPTS`, `DYLD_*`), can't move the bundled Bash off the front of `PATH`, and never hold secrets (§8.4).
- Presets ship with Overcoil: `homebrew` (`/opt/homebrew/bin`, `/opt/homebrew/sbin`), `local-bin` (`~/.local/bin`), `ssh` (passes `SSH_AUTH_SOCK`), `claude-code` and `codex` (whatever their recipes need, §5.4). A preset becomes an editable local profile on first use.
- Profiles have no screen in the app; they live with the person's agent, through the CLI and MCP (decision 0027). The agent saves, edits and deletes a profile no approval in force names, with no decision, since nothing approved reads it. A command that names a profile shows it on its review page at the revision it resolves to, and that one tap binds exactly that revision. Once an approval names a profile, only the person changes it: the agent asks with a request, decided with Touch ID. So a profile never widens an approved command's reach without a new tap.
- Variables that exist only in shell startup files, such as a third-party SSH agent socket, aren't in the login session; set them as literals in a profile.

**Granting profiles.** A command lists the profiles it needs in `profiles`. Review shows exactly what each one adds, and approval grants them. Profiles have revisions: changing a profile that approved commands use requires human presence and marks those commands "needs acknowledgment" before their next run.

**Working directory.** `cwd` resolves to an absolute path before inputs bind. Workspace-relative paths must stay inside the workspace after resolution. Relative path parameters anchor to `cwd`. None of this sandboxes the process.

**Executables.** Bare names resolve against the final `PATH`. Preview shows the resolved absolute path, and dispatch checks it again. Overcoil never installs tools or repairs `PATH` during a run; `doctor` suggests fixes.

**Input.** Stdin is `/dev/null`: reads end at once and no input reaches the command. Commands that need a TTY or an interactive prompt are unsupported; detectable cases get a diagnostic.

### 5.4 Agent CLI recipes

- **Supported CLIs.** Overcoil ships recipes for Claude Code and Codex, each pinned to tested CLI versions (`spec/environment/recipes.md`).
- **Contents.** Each recipe defines:
  - a non-interactive invocation with machine-readable output
  - a permission or sandbox mode that never waits for approval
  - turn and time limits
  - the profile it needs
  - how sign-in must already be set up: a subscription login, or an API key through a secret grant
  - how to write JSON output that checks can read
- **Delivery.** Recipes are served in the MCP authoring guidance (§9.3) and used as authoring-eval tasks (§10.3).
- **`check` warns** when a known agent CLI appears without its non-interactive flag, with flags that can prompt, without the matching profile, or with output that isn't captured.
- **`doctor`** compares installed and tested versions, and checks sign-in with a disclosed probe, never during preview.
- **Limits of control.** The permission mode an agent runs with is part of the reviewed script and is shown in review. Overcoil doesn't control what the agent does inside that mode.
- **Timeouts.** Agent routines usually need a larger `timeout_seconds` (up to 3,600). Work that needs longer is split into flow steps, with polls and retries for waits (§3.10).
- **Repository work.** A write-capable Claude Code recipe runs a repository's own slash commands headless in a worktree: an edit-accepting permission mode with a reviewed tool list, the prompt on standard input, and MCP credentials passed as headers the CLI expands in its own process, so no secret reaches argv. A spike settled the exact flags before the recipe was pinned (decision 0021).
- **Pinned versions.** An agent CLI that updates itself drifts from its tested version. The agent profiles turn its automatic updates off, and the person updates it by hand, which re-runs the recipe checks.
- **Write modes are visible.** Advisory `check` findings name any permission mode other than plan mode, an unrestricted mode, prompt or rule files read from a repository at run time (§7.3), and secrets referenced in an MCP server's arguments.

Illustrative only; `spec/environment/recipes.md` pins the exact flags:

```bash
set -euo pipefail
cd "$OC_LOGS_DIR"
claude -p --output-format json <<'PROMPT' > "$OC_ARTIFACT_DIR/findings.json"
List new errors in these log files as JSON:
{"new_errors": [...], "coverage": "complete" | "partial"}
PROMPT
```

### 5.5 Job lifecycle

```text
requested -> awaiting_confirmation -> queued -> starting -> running -> terminal
          -> queued
          -> rejected
terminal = succeeded | failed | cancelled | timed_out | interrupted_unknown
```

- A run ID and request record are persisted before any effect. Missing inputs return diagnostics without creating a runnable request. Rejections record a reason without sensitive values.
- `succeeded` means the process exited with an accepted code, or, for a service, that it reported ready and served until its scope stopped it. Task outcome is separate (§7.1). Spawn failure, signal, timeout and unknown outcome stay distinct.
- On restart, the runtime never replays unfinished work. It reconciles observable processes where safe; runs without reliable completion evidence become `interrupted_unknown`. A dispatch record doesn't mean an external effect happened exactly once.
- Client request IDs deduplicate submissions per principal for at least 24 hours: the same ID and payload returns the existing run; the same ID with a different payload fails. Retrying on purpose uses a new ID.
- **Flows.** A flow's run is the parent of its steps' runs, which follow this lifecycle like any run. The coordinator holds no running slot. A flow waiting only on a waiting step or a poll's next attempt is parked: it has no live process and no preparation, so after a restart it stays parked and resumes. An offer settles its step when it is made, so a flow whose remaining work is only offers ends, and its offers outlive it (§4.9). A flow with no step past the dispatch boundary resumes too: a step's run that was queued or awaiting a confirmation settles like any such run, and the flow claims the step again under a new run, with a fresh preparation and, when its step grant needs one, a fresh confirmation. A step that was running at a restart settles as `interrupted_unknown` and is never replayed, and its flow ends with nothing more dispatched. A poll keeps one run for its step, with a record per attempt, and only the latest attempt's output.

### 5.6 Concurrency, cancellation and system events

- One active or pending run per command by default. Only a deduplicated retry returns the existing run; other requests get `already_running`. A person may allow parallel runs for a command. A flow's step queues behind a conflicting run instead (§4.9).
- Global limits: a running cap from 1 to 8 (default 4), the settings file's `runs.at_the_same_time` (§8.6), a queue of 64, and an explicit `queue_full` response. A scheduled occurrence already claimed and a run the person confirmed take the next free slot ahead of queued manual requests, oldest first, so a low cap doesn't skip a schedule or expire a confirmation it could have run; when the cap still causes a skip or an expiry, the record names the cap as the cause.
- "Keep this Mac awake while a step runs," the settings file's `runs.keep_mac_awake`, off by default, so a laptop sleeps as the person set it: while it is on and a process of a run is running, a step's or a service's included, the runtime holds a macOS power assertion that prevents idle sleep, released when the last such process ends, when the setting is turned off, and when the runtime drains or stops. A flow that waits on a person, a poll's next attempt or an offer holds nothing, so a parked flow never keeps a laptop awake for a day. It prevents idle sleep only: a closed lid, a sleep the person chooses or a low battery still sleeps the Mac, and a flow's deadline keeps counting through that sleep.
- Cancellation stops the owned process group gracefully, then forces termination after 2 seconds, or after a service's declared stop grace, draining output throughout. Tests cover children and grandchildren. Detached processes can escape supervision.
- Nested runs are rejected (§4.5).

| Event | Behavior |
|---|---|
| Window closes | Runtime and jobs continue. |
| CLI Ctrl-C while attached | Requests cancellation of that run and reports progress. |
| MCP host disconnects | Jobs continue; reconnect by run or request ID. |
| Cancellation before the dispatch boundary | Nothing starts; the confirmation is invalidated. |
| Cancellation after the boundary | Best-effort stop. |
| Command disabled | Future dispatch blocked; running jobs need an explicit cancel. |
| Screen locked | Jobs continue; confirmations wait or expire, or end at once while the settings file's `confirmations.drop_on_screen_lock` is on. |
| Mac sleeps | Nothing runs while asleep. With "Keep this Mac awake while a step runs" on, the Mac doesn't idle to sleep while a step runs, but a closed lid or a chosen sleep still sleeps it. On wake: expire confirmations, reconcile jobs, apply missed-run policy. |
| User logs out | Bounded shutdown; outcomes reconciled at next login. |
| Update | Drain jobs or ask the person to cancel; never replace the runtime mid-run. |
| Runtime switched off in System Settings | Clients report `runtime_unavailable`; missed occurrences are handled on next start. |
| Full Disk Access revoked | Runs touching protected locations fail with `full_disk_access_missing`; attention item raised. |

Timeouts and cancellation can't undo completed effects; results say so.

### 5.7 Defaults

These are starting values; the contracts' fixtures may adjust them. Each one a person may change is a key of the settings catalogue, `spec/storage/settings.json`, which records why the default is what it is (§8.6); several changed with decision 0032.

| Setting | Value |
|---|---|
| Default timeout | 60 s |
| Allowed timeout | 1–3,600 s per process; a flow's deadline and a service up to 86,400 s |
| Cancellation grace | 2 s; a service may declare 2–60 s |
| Concurrent runs / queue | 4 (settable 1–8) / 64 |
| Live steps per flow | 1–8, as the flow declares |
| Sub-flow depth | 3 |
| Retries of a low-risk step | at most 3 after the first run |
| Detached runs per step | 1–8 alive, 1–50 started per local day |
| Detached deduplication window | 7 days |
| Offer lifetime | 24 h, or 1 s–7 days as its step declares |
| Waiting step | at most 24 h |
| `json` parameter value | 1 MiB |
| Per-command overlap | Rejected unless allowed |
| Confirmation lifetime | 5 min |
| Touch ID challenge / dialog | 120 s / 110 s, the dialog always shorter (§4.7) |
| Deduplication window | ≥ 24 h |
| Argv plus environment size | 256 KiB (stricter platform limit also applies) |
| Captured output | 1 MiB per stream; first and last halves kept, with truncation metadata |
| History retention | 30 days, 100,000 runs, 1 GiB output — whichever comes first |
| Schedule paused | after 3 interrupted runs of its command in a row |
| Artifact budget | 1 GiB total, 30-day expiry |
| Verification repeats for agent routines | 3 (minimum) |

## 6. Scheduling

- **Forms:** one-time; fixed interval with a saved anchor; daily or weekly calendar times in an explicit time zone.
- **A schedule lives in the command file,** as an entry of its `schedule` member (§3.3): timing and time zone, saved non-sensitive inputs, missed-run policy and overlap choice, in the grammar `spec/scheduling/` gives a schedule proposal. The runtime keeps each one's stable ID and revision, its pause state and the admission it runs under. Changed command defaults never change saved inputs.
- **The version's tap turns it on.** Adding, changing or removing a schedule is editing the file, a new version, and the one Touch ID that approves the version approves its schedules; there is no separate decision to turn one on. A schedule never creates approval, and a command whose file has a schedule always needs approval. Agents add schedules by writing the file; `schedule propose` retires.
- **A `touch_id` command can't be scheduled,** since nobody is there to answer it: approving a version whose file schedules one is refused, and the decision window says why. A script command whose `risk` is `confirm` or `destructive` is `touch_id` unless its file says `run: automatic`, which the person approves knowing its `risk`.
- **Flows.** A step whose child asks for Touch ID never runs without a person, so a flow with every such step an offer or skipped can be scheduled when the engine finds it can run unattended (§4.9), whatever its effective risk. A flow with a waiting step is started by hand only, and approving one whose file has a schedule is refused with the reason. The schedule shows a forecast for each step: runs unattended, offered, or not approved.
- **Every occurrence passes every gate.** While a changed file waits for its tap, its schedules show "needs review" and their occurrences are claimed and blocked; the tap carries them over.
- **No duplicate dispatch.** An occurrence's identity is schedule ID + schedule revision + due instant, claimed atomically with its run request. Repeated timer fires, restarts and clock changes can't dispatch it twice. The scheduling cursor is independent of history pruning.
- **Missed occurrences** (sleep, logout, runtime switched off) are skipped by default, the format's default, which approvals carry. The person may choose "run the latest missed occurrence once" within a maximum lateness, and a new schedule an agent writes says `run_latest`, within 12 hours, unless the person's `authoring` settings say otherwise (§8.6). Several missed occurrences coalesce into one; there is no backlog replay. Lateness is re-checked at dispatch.
- **Time rules:** nonexistent local times (DST gaps) are skipped; repeated local times run once; schedules keep their time zone when the Mac travels.
- **Skipped or blocked occurrences** are recorded with their reason (overlap, missing input or credential, changed or disabled command, full queue, missing Full Disk Access, integrity lockdown), and repeated reasons are grouped. A schedule can choose to skip an occurrence that overlaps the previous one quietly: the skip is recorded but raises no attention item.
- **Failures never retry automatically,** except a flow step declaring `retry` on a `risk: low` child, after `failed` or `timed_out` (§3.10). Three runs of a command in a row that end `interrupted_unknown` pause its schedules until a person inspects them, and the menu says why; a restart or an update interrupts one run, three in a row mean something is wrong (`scheduling.pause_after_interrupted`, §8.6).
- **Pausing and resuming** are the person's, from the menu bar, with no Touch ID: pausing narrows reach, and resuming brings back only what the version's tap approved. Pausing, or removing a schedule from the file once that version is approved, stops future dispatch. Cancelling a running occurrence is a separate action.
- **Quiet success.** Which finished runs notify is the settings file's `notifications.when_a_run_finishes`, failures by default (§8.6, §9.5).
- **The app shows** next due time, last occurrence, last result, unresolved problems and the Mac responsible. Runs happen only while the user is logged in and the Mac is awake.

## 7. Results, artifacts and corrections

### 7.1 Result file

Each run receives `OC_RESULT`, a path the command may write a JSON result to before exiting. `spec/results/result-file.md` fixes the schema; its shape is:

```json
{
  "overcoil_result": 1,
  "status": "incomplete",
  "summary": "2 new errors; production source missing",
  "deliverables": [{ "path": "report.md", "label": "Error report" }],
  "checks": [
    { "name": "all sources fetched", "ok": false, "evidence": "prod API returned 403" }
  ],
  "findings": []
}
```

- `status` is `complete`, `incomplete` or `failed`. `findings` holds routine-defined JSON, such as agent output; the app shows it as data and example assertions can test it.
- Results show two outcomes side by side:
  - **process outcome**, observed by the engine: exit code, signal, duration, truncation;
  - **task outcome**, reported by the routine.
  "Process succeeded · task incomplete" is a normal, visible state.
- A missing or invalid result file shows the process outcome plus a diagnostic. Commands that have saved examples must write a valid result file.
- Deliverable paths must resolve inside the run's artifact directory or a registered output folder; traversal and symlink escapes are rejected.
- Every claim is labeled engine-observed or routine-reported. Routine-reported claims are never shown as verified.
- **Typed outputs.** A new result version adds `outputs`, the values a version 2 command declares in its `outputs` schema. The engine validates them when the run ends, after redaction. Missing or invalid outputs make the task outcome `failed` and leave the process outcome as observed. Outputs that redaction changed are refused, so a masked value never binds into a later step.
- **Links.** A new result version adds `links`: at most 16 labelled `https` links, such as a pull request the routine opened. They are routine-reported, shown as buttons, and opened through the operating system.

### 7.2 Artifacts and routine state

- **`OC_ARTIFACT_DIR`** is a private per-run directory. Files written there are kept under the artifact budget: 1 GiB total, 30-day expiry by default. A run's result view lists its deliverables, each opened through the operating system; the agent lists and reads artifacts through the CLI and MCP, and asks for an artifact's deletion or protection from expiry with a request the person answers in the decision window (decision 0027). When the budget is exhausted, new artifacts are refused with a visible reason; protected items are never deleted silently.
- **`OC_STATE_DIR`** is a per-command directory for operational state, such as checkpoints and handled issue IDs.
  - It has a bounded size, backup and explicit reset, and visible handling of missing or corrupt state. A reset is the person's, on the agent's request (decision 0027).
  - Reset explains that already-seen work may be processed again.
  - State records observations only. Rules that change behavior live in the reviewed file, and state is never treated as policy.
- **Payload policy applies to artifacts:** metadata-only commands keep no artifact content. Artifacts can contain private data that redaction can't detect; the app says so.
- **Lasting deliverables** are written or exported to a folder the person owns. Cleanup only touches Overcoil-owned directories and never follows a path a command supplies.
- **Verification runs** get their own artifact directories and a temporary state directory, never the live routine state.
- **A flow's scratch folder,** `OC_FLOW_DIR`, is shared by every step that isn't detached, so any step can read what another wrote there, secrets included if a step writes one. It is not redacted, sits outside the artifact budget, and is always deleted when the flow ends.
- **A flow's artifacts.** The steps a flow names in `keep` keep their deliverables; every other step's artifacts expire when the flow ends, and a flow's step runs are pruned with it. Cleanup outside Overcoil's own directories is the flow's own clean-up step, and the app says Overcoil doesn't track those locations.

### 7.3 Corrections

1. A run fails, and the person presses Fix with on its result, optionally with a note (`spec/policy/fix-handoff.md`).
2. Overcoil builds a repair package:
   - command ID and full-file revision
   - relevant source
   - the result and failure
   - selected environment facts
   - the person's note

   Secret values are omitted and known sensitive values are masked. The runtime writes it to an owner-only file in Overcoil's data folder, and Fix with opens the person's own agent, Claude Code or Codex in the person's default terminal or their desktop apps, in the command's folder with a prompt naming only that file. Overcoil passes no permission mode and starts nothing it approves or runs; a desktop app waits for the person's Send. "Copy fix prompt" is always offered. The prompt also names the run's problem by its ID (§9.2, decision 0037).
3. The person's agent submits a revision against that full-file revision; a stale base returns a conflict. The agent also adds or updates saved examples, including at least one case that should change and one that shouldn't.
4. Overcoil runs verification for every example on the proposed revision and shows a before-and-after comparison with the current revision.
5. The person approves the revision with one Touch ID. Approving with failing examples requires an explicit override, which is recorded. The file's schedules are part of the version it approves.
6. Later runs, including scheduled runs in a fresh agent context, use the new revision without repeating the conversation.

- Rules and prompts that change behavior must live in the command file, with one exception: a command may depend on prompt and rule files in a repository it works in, such as an agent CLI's slash commands and project settings. Review shows the warning that approval doesn't pin those files, the command is expected to report the commit of what it read, in its outputs or summary, which Overcoil doesn't check, and a run is never refused because they changed. Any other script that reads an external prompt or rule file gets the same warning.
- Restoring an older revision is a proposal that needs approval. It never undoes effects of past runs, and unknown outcomes are inspected before anything is retried.

### 7.4 Saved examples and verification runs

```text
reports/
  log-report.md
  log-report.examples/
    staging-known-error/
      example.json
      input/app.log
```

- **Case folders.** Each case folder holds `example.json` and any input files it needs. `spec/results/examples.md` fixes the schema:
  - `params` — input values; relative paths resolve inside the case folder
  - `expect` — assertions
  - `verifier` — optional ID of an approved command, for checks assertions can't express
  - `repeat` — optional repetition count
- **Assertions** are deterministic and evaluated by Overcoil itself: `exists`, `equals`, `not_equals`, `contains`, `count` with bounds, and `matches` with a bounded regular expression. They target JSON paths in the result file, or in JSON files under the run's artifact directory.
- **A verification run is a real run through every gate**, with the case's inputs, its own artifact directory and a temporary state directory.
  - `touch_id` commands need the person's Touch ID for each run.
  - Review shows when a case points at real destinations instead of fixtures. Commands whose effects can't be pointed at fixtures shouldn't have examples.
- **Agent routines** are commands that use an agent profile or call a known agent CLI. They run every case `repeat` times (default and minimum 3), and every repetition must pass.
- **A verifier** is an ordinary approved command. It receives the result file, artifact directory and case folder as read-only paths through `OC_` bindings (`spec/results/verification.md`) and reports its checks in its own result file.
- **Effects.** Verification refuses a version 2 command declaring `effects: external` unless it declares a boolean `dry_run` parameter, which verification always binds to `true`. Review states that this relies on the script honoring `dry_run`, which Overcoil doesn't check.
- **Flows** are verified against stubbed step outputs: a case supplies each step's outputs, and the flow's conditions, bindings and outcome are checked without running its children.
- **Verification records** store the executable digest, example-folder revision, verifier digest, and each repetition's outcome and evidence. Changing the command, its examples or the verifier makes earlier results historical. The agent saves examples and requests verification through the CLI and MCP; the review page shows passed, failed or unverified for the version it approves, and verifying a proposal before its approval has no surface in the app (decision 0027).
- **"Verified" is scoped.** It means the recorded cases passed on that revision, not that every future input will work.

## 8. Storage, discovery and secrets

### 8.1 Registered roots and catalogue

- Only registered roots are scanned, and registering one requires human presence. Marker files never register anything.
- Catalogue entries can be valid, invalid, missing, unavailable, unsupported version or identity conflict. Surfaces that run commands filter them; the app keeps problems visible for repair.
- File-system events trigger reconciliation, and editor saves are debounced. A full rescan runs at startup, after dropped or coalesced events, on wake, and when roots change. Dispatch always re-reads the source.
- **A safety re-check every 30 seconds.** Under heavy file-system load macOS can lose a change without reporting the loss, so events alone can leave the catalogue stale. Every 30 seconds (`runtime.check_seconds` in the settings file) the runtime walks each root it may read, compares each command file's identity, size and times with what the catalogue last read, opening no file, and reads again only where they differ, as an event would have it. A change reaches the catalogue within one interval whatever the events said, and an unchanged root costs a walk and no read. The catalogue grants nothing, so a change it hasn't seen yet never lets an approval cover other bytes.
- Roots are canonicalized, and overlapping roots are rejected. Directory symlinks aren't followed, and symlinked command files are unsupported. Dependency and build directories are skipped by default (configurable). Scan work is bounded.
- Offline drives and cloud-storage placeholders become unavailable, never deleted or replaced by a cached version.

### 8.2 Managed edits and external changes

- Every managed write carries the expected full-file revision. The runtime validates the result, checks root containment using file identity (not just paths), keeps the prior revision and replaces the file atomically. A stale write returns a conflict with the current revision. Managed writes are serialized through the runtime.
- External editors can save at any time. The runtime detects the change and keeps observed revisions where possible. An invalid current file never falls back to a cached valid version.
- Archive and delete are recoverable through a tombstone that keeps the prior revision and revocation history. Uninstall never removes user command files.

### 8.3 Durable state

| Category | Authority and recovery |
|---|---|
| Command files | Source of truth for definitions; never moved into app storage. |
| Catalogue cache | Rebuildable; rebuilding never changes trust. |
| Policy (signed chain) | Authoritative; integrity failure means lockdown (§4.6). |
| Keychain items | Chain key and head; secret slot values. |
| Run, verification and revision records | Durable evidence; payloads follow retention; not reconstructible from files. |
| Artifacts, routine state, saved examples | Artifacts expire; state persists until reset; examples are user files next to commands. |
| Runtime log | Diagnostics only, outside the store in `~/Library/Logs/Overcoil`; size-capped and rotated; never holds a secret, an invocation or output (decision 0038). |

- SQLite in Overcoil's application-support directory, written only by the runtime. Schema and transaction boundaries are specified in `spec/storage/`.
- Back up before migrations, test failed migrations and restores, refuse unsupported downgrades, and never sync the live database between Macs.

### 8.4 Secrets

- **Saved once, used by name.** A secret is saved once under a name (for example `slack_token`) as a slot in the macOS login keychain. Any command references it from `env`, for example `SLACK_TOKEN: {secret: slack_token}`; the value is never entered again. Knowing a name grants nothing.
- **One tap grants it.** A new or changed command's approval lists the saved secrets its file names, and the same Touch ID lets it use them; there is no separate grant decision. The admission binds the command ID, executable digest, secret name and target variable, so changing what a secret is used for is a new version and a new tap. A command that uses any secret needs approval (§4.3).
- **A name nothing is saved under** is asked for once in the decision window, saved with Touch ID, and reused by every later command that names it.
- **Imported from a file.** An agent never opens a file that holds secrets: it asks Overcoil to import them, naming one YAML, JSON or `.env` file, each key in it (or the whole file) and the name each value is saved under. The request holds no value and the runtime reads nothing then. The decision window shows the file, every name and which ones replace a saved value; one Touch ID saves them, and only then does the runtime read the file, with its Full Disk Access, and write each value to the keychain. An entry that gives no value is reported by its name and why, to the person and the agent, and the others are saved; when none gives one, nothing is saved and the request waits. No agent, log, result or stored row sees a value.
- **Typed into the command line.** A person who uses only the command line pipes a value into `overcoil secret add <slot>`, never as an argument or from the environment. The request names the slot; the runtime holds the value in memory only, never in the request, a log or the store, and drops it when the request is declined or expires, or the runtime stops. The person saves it in the decision window with one Touch ID.
- **The Secrets window,** from the menu bar's Secrets, lists each saved secret and the commands that use it, under a row that is always there for saving a value under a name the person types, with Replace and Delete, each behind Touch ID. Values are never shown. Rotating a value is allowed without re-approval; deleting one revokes nothing, and the commands using it fail with `secret_unavailable` until it is saved again.
- **Keychain only.** Password managers were considered and not chosen (decision 0024).
- Preview shows the reference, never the value. Values resolve once, after authorization, only for that run. They are injected only into the variables the admission names, never into argv or source.
- A locked, missing or unavailable keychain is a repairable failure. There is no plaintext fallback.
- Injection doesn't control where a script sends a value. Literal credentials in source are prohibited by authoring guidance and flagged when detected.

### 8.5 Sensitive data and retention

- **Metadata and payloads are separate.** Bounded run metadata is always kept; output and artifact payloads follow retention policy.
- **Sensitive inputs and secret values** never appear in persisted plans, diagnostics or agent-visible history. Exact saved scopes for sensitive inputs use keyed commitments and require re-entry.
- **Redaction.** Known secret and sensitive values are redacted across output chunks before reaching any surface or disk. This is best effort — transformed values can't be recognized — and the app says so.
- **Output handling.** Stdout and stderr are drained concurrently, even past capture limits. Invalid UTF-8 and binary output are handled explicitly. Terminal control sequences and markup are escaped when rendered.
- **Retention limits:**
  - Runs: 30 days, 100,000 runs or 1 GiB of captured output, whichever comes first. The count only bounds payload rows, so one busy poll step can't wipe every other command's output; the byte budget protects the disk.
  - Decisions, deduplication records and schedule cursors are kept separately.
  - Problems, the log agents read of refused decisions, refused or failed runs and blocked occurrences, are kept for the settings file's `problems.keep_days`, 30 days by default, resolved or not; the runs and occurrences they point at stay (decision 0037).
  - Source revisions have their own archive budget, and the approved snapshot is always kept.
- **User controls.** Retention is a safety key of the settings file, globally or per command, metadata-only included (§8.6): keeping less or more than the value in force each wait for the person's Touch ID, since keeping less removes output that can't come back, and the app's retention page changes it with Touch ID and writes the value back. Records of what ran are never removed at any value. Diagnostics exports exclude source, inputs and output by default. Overcoil collects no telemetry.

### 8.6 Settings file

`~/Overcoil/overcoil.yaml` holds every default and decision a person may change, read by the runtime and edited by the person or their agent (`spec/storage/settings-file.md`, decision 0032). One catalogue, `spec/storage/settings.json`, lists every key with its class, type, default, scopes and the reason for its default, and every value that can't safely change, with the reason; those are listed in a reference the CLI prints, never in the file.

- **Every key carries its comment block:** what it does, an example change, and its default with the reason. Setup writes every key at its default this way; an update adds the keys a release brings, with their blocks, and never changes a value or a line the person wrote.
- **Preferences apply on save:** notifications, the running cap, keeping the Mac awake, the menu bar, the appearance, the agent a run is handed to, how the app's windows behave, and the `authoring` values agents write into new command files.
- **The file asks; the signed chain decides.** A safety key (what needs approval, when Touch ID is asked, protected folders, what a client may do, how long private data is kept, command folders and connections) has its value in force in a signed `setting_change` record (§4.6), or its default. A line that makes Overcoil stricter applies on save, recorded with no presence, unless the stricter value deletes kept data or cuts off access (shorter retention, metadata-only, a folder removed, a client disconnected, a capability withdrawn, each key the catalogue marks `tighten_needs_presence`); such a line, and a line that makes Overcoil looser, waits under Needs you, where one Touch ID approves every change one save asks for, and the value in force holds until then. Any safety key may be loosened this way; a key that decides what needs approval or presence says on its page that the change reaches commands not yet written. Gates read only the chain.
- **Decisions are written back.** A safety value the person decides in the app (a folder added, a client connected or disconnected, a capability granted or withdrawn, retention, an approved loosening) is written into its line, so the file and the chain never disagree in a loop. A proposal fires only when its line changes, and a value the person declined isn't asked about again until the line changes.
- **A missing or broken file means "no proposal".** An absent line, an invalid value or an unreadable, half-written or oversize file never undoes a value in force; preferences keep the last good read. The file may be 256 KiB, and the menu bar says when it has a problem. Nothing stops or waits because of it.
- **Scopes.** A key may be set per command (by ID), per folder, per client or per schedule where the catalogue allows. Preferences take the most specific value, caps the smallest and safety keys the strictest. Loosening applies only globally or per command, and a per-command loosening is bound to the command's approved version and shown on its next approval page; per folder, client and schedule a safety value only tightens.
- **Defaults in the approved fingerprint never come from settings.** The default timeout, success codes, the run setting from `risk` and a schedule's `missed` and `overlap` stay the format's (§3.8); the `authoring` keys hold the values the person prefers, which the guidance tells agents to write into each new file.
- **Agents get** a guidance section generated from the catalogue, `settings.show` (each value in force, its source and class, and pending changes listed like requests), `settings.check` (a dry run of a file's text, with the size check), and `runtime.status` saying which read of the file is in force.
- **Secret values stay out,** and so does the list of what is saved: they live in the keychain and change only in the Secrets window (§8.4).

## 9. Interfaces

### 9.1 The app

The app is what a person needs when their agent, Raycast or a Stream Deck does the rest. Layout and words come from the design area, whose deliverable is the canvas page "Engine app (Graphite)" with its dark twin, set in Inter (`spec/design/`, decisions 0024 and 0034).

- **The menu bar icon:** idle, running (the coil flowing) or needs you. Its menu lists what needs the person, what is running and recent runs, with Commands, Connections, Secrets, Schedules, Settings and Quit.
- **One decision window,** "Needs you", that opens when something needs the person and pages through everything waiting: approving a new or changed command, a run of a `touch_id` command, saving a secret, connecting a client, a flow's waiting steps and offers, adding a command folder, lockdown recovery, retention, a looser safety setting the settings file asks for (§8.6), and a client's requests for a profile change, scheduled-runs access, an artifact's deletion or protection or a routine state reset. Each page shows the facts the runtime reports and asks for Touch ID where §4.7 says. A review page shows the file, what changed, the saved secrets it uses, its folders, the schedules its file holds and its buttons, and its run setting, and its Run block.
- **The result view,** opened by a finished run's notification or a recent run: task and process outcome side by side, the output's last lines and the whole log, deliverables and links. A failed run offers **Fix with**, a split button: its main part hands the run to the default agent, and its arrow lists the other installed agents, "Copy fix prompt" and "Ask me each time" (§7.3).
- **Appearance:** every app surface follows the Mac's light or dark appearance, or the person's pick of Light or Dark from the menu's Appearance switch, saved as the settings file's `appearance` (`system`, `light` or `dark`; §8.6); it takes no Touch ID and never widens reach.
- **The Secrets window:** every saved secret and the commands using it, with a row for adding one, Replace and Delete behind Touch ID; values never shown (§8.4).
- **The Connections window,** from the menu's Connections or `overcoil client manage`: each connected client and what it can do, with Disconnect and, beside each capability granted apart, Withdraw, neither taking Touch ID; and Claude Code, Codex, Raycast and Stream Deck whether connected or not, each one not connected with setup's own Connect, or Install for an agent host not on the Mac. Connecting and granting still take Touch ID (decision 0027).
- **The Schedules window,** from the menu's Schedules: every schedule in the commands with its timing, its state and its next due time, each with Pause or Resume, and Pause all or Resume all, none taking Touch ID; a schedule's timing changes in its command's file.
- **The Commands window,** from the menu's Commands: every command, folder by folder, each folder with Remove…, which stops Overcoil reading it with no Touch ID and leaves its files where they are, and with its state (approved with its run setting, waiting for approval, needing none, disabled) and the archived ones apart; Disable and Archive with no Touch ID, Enable and Restore with it; and a Raycast and a Stream Deck switch per command, which write the file's `buttons`, turning one on with Touch ID and off without (decision 0027).
- **First-run setup:** a welcome, then four steps: the command folder, with keeping Overcoil up to date on; choosing the tools to connect (Claude Code, Codex, Raycast, Stream Deck, each one press, installing a missing agent host) and what fixes a failed run; the two macOS permissions, Full Disk Access with the drag-in panel and notifications, both optional; and a review of every choice, whose one Touch ID registers the folder and connects every tool chosen (decision 0049), then "You're set", where the example runs straight away with no Touch ID because it uses nothing Overcoil adds.
- **Removed:** the main window with its Library, Runs, Schedules and Flow screens, the Review screen as a screen of its own, and the Settings sheet. Preferences are the settings file's (§8.6).
- **Capabilities whose only surface was a removed screen** are placed (decision 0027): disabling, archiving and restoring in the Commands window, where Archive also withdraws the approval and no separate Revoke is offered; which commands Raycast exports in each file's `buttons`, set by the agent or the window's switches; profiles, saved examples and verification, artifacts and routine state with the agent through the CLI and MCP, with a request in the decision window for what only the person decides; and `runs.observe_scheduled` as a client's request, allowed with Touch ID.

Release requirements:

- Keyboard operation, VoiceOver labels, focus management and readable errors.
- Command Markdown and output render as inert content: no active HTML, remote images or scripts, and no privileged bridge exposed to rendered content. Links and file actions go through explicit native actions.
- Author statements are visually separate from engine-resolved facts, and process success from task outcome.

### 9.2 CLI

| Command family | Purpose |
|---|---|
| `check`, `format` | Offline validation; canonical output to stdout. |
| `list`, `show` | Bounded catalogue, source and revision queries, a flow's graph and outline, and the flows that use a command. |
| `new`, `edit`, `adopt` | Proposals through managed writes. |
| `preview` | Invocation preview without execution or keychain access. |
| `run`, `run status`, `run output`, `run cancel` | Request and observe runs, a flow's steps included; cancel a run or one step. Skipping a flow's clean-up steps on cancel happens only in the app. |
| `offers` | List the offers waiting for the person; taking one happens in the app. |
| `schedule list`, `schedule show` | Inspect schedules; a schedule is added by changing the command file, and pausing happens in the app. |
| `results`, `artifacts`, `state`, `examples`, `verify` | Inspect results, artifacts and routine state; request verification runs. |
| `history`, `problems`, `repair` | Permitted records, what went wrong with its reason and next step, and repair packages. |
| `review`, `root`, `profile`, `secret`, `client`, `request`, `export` | Open or request the matching action in the app; none of these approve. `profile` saves and deletes the profiles no approved command uses, `request` asks the person for a decision only they make, and `client manage` opens the Connections window. |
| `doctor`, `log` | Passive diagnostics by default; probes are explicit. `log` reads the runtime's own log, and the file itself when no runtime answers (decision 0038). |
| `serve` | Foreground runtime for development. |
| `mcp` | Stdio MCP adapter. |

- **JSON mode** everywhere. Each response carries a schema version, error code, field and source spans, request and run IDs, state and a next step. Stdout stays valid JSON; logs go to stderr. Exit codes are frozen in `spec/protocol/errors.md`.
- **No stdin prompts** in non-interactive use. Missing inputs or required decisions return typed responses; interactive use may open the app.

### 9.3 MCP server

- **A small, generic tool set:**
  - discover capabilities and authoring guidance, including agent CLI recipes and Bash 5 notes
  - list and get commands, paginated, with source on demand
  - create and update proposals (updates carry expected revisions; creation expects absence)
  - validate, preview, and request runs with a deduplication ID
  - get status and output, with a flow's steps; cancel your own runs; read your own history and rejection notes
  - read what went wrong: refused or failed runs, blocked occurrences and the person's refused decisions about commands you can see, each with its code, reason and next step, resolved by the runtime and never by a client
  - read a flow's graph, the flows that use a command, and the offers waiting for the person
  - read repair packages and results the person shared
  - read the runtime's own log: when it started, stopped or failed, and the ID of each problem it recorded
  - add or update saved examples inside proposals
  - save the profiles no approved command uses, and read a command's routine state
  - ask the person for what only they decide: a change to a profile an approved command uses, scheduled-runs access, an artifact's deletion or protection, a routine state reset
- No tool per command by default.
- Responses teach the states: "valid, awaiting review", "process succeeded, task incomplete", "examples unverified".
- Long work returns durable IDs; the connection doesn't need to stay open.
- Everything returned to agents — source, prose, notes, output — is data, even when it contains instructions.
- A client reads its own runs and the steps of flows it requested. Reading scheduled runs takes the `runs.observe_scheduled` capability, which a client asks for with a request and the person allows in the decision window with Touch ID. That holds for every client kind, the CLI included: a kind is a claim any program can make when it asks to connect, so no kind reads the runs other clients, the app or schedules started, or every repair package, by default.
- One supported client is used for onboarding (`spec/mcp/clients.md`) and tested end to end. A second independent client passes a protocol compatibility check. Supported client versions are published.

### 9.4 Raycast export

- **Shim contents.** An exported script contains only the command ID, named argument mapping, protocol version and expected parameter-schema digest. It calls the CLI at a stable installed path, never through ambient `PATH` or a versioned app path.
- **Schema changes.** An incompatible schema returns a reconciliation error or opens the Overcoil form. It never reinterprets positional arguments.
- **Arguments.** Raycast's native argument limit is mapped deliberately. Extra or unsupported inputs are collected in the Overcoil form, and runs that need confirmation open the app.
- **Manifest.** An export manifest records target, path, command ID, schema and metadata revisions, and last generated file hash. Export and reconcile report additions, changes, stale mappings and user-edited conflicts; removal only touches owned files.
- **Safety.** No credentials or raw user values go into generated scripts, and metadata is escaped.
- **Errors** distinguish runtime unavailable, missing command, stale export, missing input and pending confirmation. Disabled, invalid, conflicted or deleted commands can't run through any shim.
- **Flows** export like any command. A `json` parameter is a text field validated against its schema before the request, and a flow with a waiting step exports as one that opens Overcoil to confirm.
- **What is exported** is every command whose file lists `raycast` in `buttons`, which the agent writes or the Commands window's switch sets; the runtime keeps the export folder in step with the files, and the commands exported before `buttons` existed move into their files once (decision 0027).
- **A button.** A command exported to Raycast is on a button, so it needs an approval in force (§4.3), and a run a Raycast client requests needs one whatever else is true.
- **Raycast reaches only its commands.** The Raycast client sees and runs only the commands whose file lists `raycast`; the caller gate checks it again at dispatch, so a shim left behind runs nothing (decision 0027).

### 9.5 Notifications and attention

- The runtime helper posts macOS notifications as the notification client (decision 0009). Onboarding asks it, once, to request authorization for alert, sound and badge, and it requests only while nobody has answered. It reads the settings before every post and posts only while authorized; in every other state it posts nothing and records a "notifications are off" attention item that says how to turn them on in System Settings. A completed post proves nothing about whether the person saw it.
- Clicking one opens the app at the item: the helper, as the notification center's delegate, opens `overcoil://item/<id>` through LaunchServices, and the app opens that item whether it was running or not. The URL only selects what to show; it never approves, confirms, runs or grants anything.
- A notification's identity is its attention item's, so a repeat for the same item replaces the one delivered. The finish notification is the one exception: it is no attention item, and each replaces the last one for its command. A notification about one run opens that run, never a later run of its command.
- A run waiting for its confirmation, a flow waiting for the person, a new or changed command waiting for approval, a client's request, a client asking to connect and a schedule blocked for review each post one notification of their own, which opens the decision window at its own page.
- A notification about something waiting for the person is removed from Notification Center once it stops waiting, wherever it was answered, declined, cancelled or expired, so clicking a stale one never opens a decided item. A notification that reports what happened, a finished or failed run or findings, stays. After a restart, what still waits, a schedule still blocked for review included, posts once again.
- Notifications go out as the settings file says (§8.6): a finished run, every one or only those that didn't end well, or none; something new waiting in the decision window, unless turned off; and, whatever the file says, integrity lockdown and missing Full Disk Access. A flow posts once for its own run, never per step. The text names the command; clicking it opens the run's result or the decision window at its page.
- A runtime that isn't running can't post; the app's runtime banner covers that case instead of a notification.
- Successful runs are quiet. Repeated failures update one attention item instead of posting a notification every time.
- A flow raises one attention item; its steps raise none of their own. A detached run notifies like any run.
- Notification text names the command and never carries a run's inputs or output. Posting to a chat service is the routine's own job, with a granted secret.

### 9.6 Adopting existing scripts

Overcoil documents manual adoption:

1. Wrap an existing script as an unapproved command with explicit parameter mapping; positional `$1`-style scripts get an explicit adapter.
2. Keep the original as provenance.
3. Never execute anything during adoption.

Automated importers are out of scope (§12).

### 9.7 Menu bar

- **Owner.** The app owns the menu bar icon; the runtime helper stays background-only (§2.4).
- **It is the app's home.** The icon shows while the settings file's `menu_bar.show` is true, its default, and the app opens at login, windowless, while `menu_bar.open_at_login` is true, its default since the menu bar is the app's only surface: without it nothing opens the decision window after a restart, and a run waiting for Touch ID expires unseen (decision 0015 for the login item, §8.6).
- **Opening it from anywhere.** A keyboard shortcut, Option-Command-O unless the settings file's `menu_bar.shortcut` names another or `none`, opens the menu from any app and closes it, with no permission to grant, and the links `overcoil://menu` and `overcoil://needs-you` open the menu and the decision window at its first page. Like the item links of §9.5, they only select what to show (decision 0043).
- **Contents,** from a view model in the `app` core: what needs the person, each opening its page of the decision window; running runs with their elapsed time and flows with their step counts; recent runs from every surface, each opening its result; Commands, opening the Commands window; Connections, opening the Connections window; Schedules, with the number active and paused, opening the Schedules window, which lists every schedule with Pause or Resume, and Pause all or Resume all; the Appearance switch, System, Light or Dark, which writes the settings file's `appearance`; Secrets; Settings, opening the settings file; Quit Overcoil, which leaves the runtime running.
- **Pausing and resuming take no Touch ID.** The Schedules window's Pause, Resume, Pause all and Resume all send `decision.schedule` for each schedule on the approval channel with no Touch ID, since pausing narrows reach and resuming restores only what the version's tap approved. The Appearance switch is a preference, written to the settings file. Every other action opens the decision window or a result, so the approval channel stays the app's (§4.5).

### 9.8 Stream Deck

- **The plugin** puts commands on keys in the Stream Deck app: a key names one command by its ID and a title, and pressing it requests a run with the command's defaults, through every gate (`spec/export/stream-deck.md`).
- **Run state on the key:** idle, running, done, failed, or waiting for Touch ID while a `touch_id` run waits in the decision window; a key returns to idle 10 seconds after its run ends.
- **Connecting** is one press in setup or the Connections window, or the plugin's own request, approved with one Touch ID as an enrollment of a new client kind, `stream_deck`, which may list commands, request runs, read its own runs and record which commands its keys name, and nothing else.
- **Which commands a key offers.** Key settings offer the commands whose file lists `stream_deck` in `buttons`, which the agent writes or the Commands window's switch sets; turning the switch off removes no key and no key record (decision 0027).
- **A button.** A command on a key needs an approval in force before a key runs it (§4.3).
- **Stream Deck reaches only its commands.** The plugin's client sees and runs only the commands whose file lists `stream_deck`, so a key left naming a command that lost the button runs nothing (decision 0027).
- **How it is built.** The plugin is a Stream Deck Node.js plugin with no npm package that runs the CLI as the principal `stream-deck`, holds no credential of its own and records each command its keys name, so that command needs approval from every surface (decision 0026).

## 10. Quality and testing

### 10.1 Test layers

| Layer | Evidence |
|---|---|
| Format conformance | Valid and invalid corpus with codes and spans; deterministic serialization; digest fixtures. |
| Engine and policy | Binding and environment fixtures, gate invariants, dispatch boundary, signed-chain tamper cases. |
| Runtime | Job lifecycle, cancellation, restart recovery, scheduling time fixtures. |
| End to end | The same command and inputs through the app, CLI, MCP, Raycast and schedules. |
| Authoring | Held-out natural-language tasks with independent outcome checks. |
| Install | Install, update and uninstall in a real account on the development Mac from no Overcoil state, and in VMs. |

A zero exit code never counts as proof that a task worked; tests check actual outcomes.

### 10.2 Required invariants

**Approval and policy**

- A new command labeled `low` that deletes files can't run before approval.
- Changed executable content, widened inputs, or changed profiles, grants or configuration can't reuse old approvals or confirmations. Expired or replayed confirmations fail.
- The CLI, MCP and shims can't approve, grant, enroll, or pause or resume schedules. Claimed client names don't change permissions.
- Edited, inserted, deleted, reordered or rolled-back policy records trigger lockdown, as does a deleted keychain key. Nothing dispatches in lockdown.
- High-impact decisions without a valid human-presence assertion are rejected.
- Invalid, missing, conflicted, disabled, revoked-then-restored and stale-export commands fail consistently from every surface. Rebuilding the catalogue never changes approvals.

**Files and dispatch**

- Stale managed writes conflict. Symlink and root escapes, partial saves and disappearing roots fail clearly.
- Source edited after preview either blocks before dispatch or affects only later runs; running bytes never change.

**Runtime behavior**

- Duplicate requests, double presses, output floods, open pipes, timeouts, and cancellation of children and grandchildren stay within bounds.
- Client disconnects, runtime crashes, failed writes and interrupted updates never replay work.
- A nested `overcoil run` from inside a run returns `nested_runs_unsupported`.
- The bundled Bash runs with startup controls removed: `BASH_ENV`, exported functions and hostile inherited variables have no effect.
- Profiles pass only what they declare, protected names can't be overridden, and undeclared variables — including API keys in the runtime's own environment — never reach commands.
- Known secret and sensitive values are masked across output chunks and absent from persisted plans and diagnostics. Metadata-only retention works.
- One command and input set resolves identically from every surface.

**Schedules and permissions**

- Schedules survive window close and restart; paused or removed schedules never dispatch.
- Sleep, logout, DST, time-zone and clock changes, duplicate timers, full queues and overlaps behave as §6 says, and `interrupted_unknown` pauses the schedule.
- Missing Full Disk Access produces `full_disk_access_missing`, not a generic failure.

**Artifacts and corrections**

- Artifact cleanup stays inside Overcoil-owned directories, and verification never touches live routine state.
- A correction passes both its "should change" and "shouldn't change" examples, holds in a fresh scheduled run, and shows its tested revision. Approving with failing examples requires a recorded override unless the person turned `approval.failing_examples_need_override` off with Touch ID.

**Composed commands**

- A flow runs only the children its approved file names, each through every gate at its own boundary. A process inside a flow's step that contacts Overcoil gets `nested_runs_unsupported`.
- A changed child sends every flow that pins it back to review; nothing runs the changed child under the old pin. Re-acknowledging is offered only when the child's trust-relevant facts are unchanged.
- A flow's step grants are derived from its children's run settings; a decision whose grants differ from the derived ones, or whose derived grant is wider than the child's own policy and scope, is refused, and no flow decision widens a child.
- A scheduled flow never dispatches a `touch_id` child without a person, and a flow with a waiting step can't be scheduled.
- A fan-out over its declared maximum fails without running any item, and detached hand-offs never exceed their deduplication and caps.
- Outputs that redaction changed never bind into a later step, and outputs that don't match their schema fail the task.
- A restart never replays a step; only a flow with no step past its dispatch boundary resumes, a parked one included. A flow's scratch folder is deleted when the flow ends.

**Engine**

- A changed `run` setting, a new secret reference or a new profile can't reuse an old approval; `run: automatic` with a `risk` other than `low` fails `check`.
- A `touch_id` run never dispatches without a valid presence assertion bound to its invocation fingerprint, and `decision.admit` never appends without one.
- A changed command, its scheduled runs included, never runs until its new version is approved, and never runs the version approved before in its place.
- A command that references a secret, names a profile, has a `schedule` in its file or is on a button never runs without an approval in force, from any surface, and a client's claim never makes it count as one that needs none, unless the person loosened `approval.needed_when.secret` or `approval.needed_when.button` with Touch ID; a stricter approval key in force makes a command need approval at once, and a looser one for a folder or a client never applies.
- A run without approval is spawned with its responsibility disclaimed and never reads a protected location through Overcoil's Full Disk Access, and one whose invocation names a protected location is refused.
- No gate reads a value from the settings file: a safety value takes effect only from a signed `setting_change` record, a looser one, and a stricter one of a key marked `tighten_needs_presence`, only with a valid presence assertion bound to the key, its scope, both values and the read it came from, and a per-folder, per-client or per-schedule safety line looser than the global value never applies.
- An absent, invalid, unreadable, half-written or oversize settings file never undoes a safety value in force and never proposes one; a preference whose whole file fails keeps the last good read.
- A safety line the person declined is not proposed again until it changes, and a decision made in the app is written back so the next read proposes nothing.
- No settings value changes an approved command's executable digest: `authoring` values reach only new files an agent writes.
- The Touch ID dialog never rises by itself for an approval, a connection, a folder, a grant or a settings change, and it closes before its challenge expires.
- Fix with puts no run output, input or secret into a program's arguments, a link or a `.command` file, and passes no permission mode.
- A button added to a command's file, by its agent or a switch, never runs under an approval that doesn't record it, and taking one away keeps the approval; a file with `buttons` never runs without approval. Enabling a disabled command and restoring an archived one never commit without a valid presence assertion.
- A client's request appends no policy record and changes nothing any principal may do until the person answers it in the app, and an expired one never does.
- A Raycast or Stream Deck client never sees or runs a command whose file doesn't list its button, checked again at the dispatch boundary.
- An agent's change to a profile an approval in force names is refused, and an approval covers only the profile revision its page showed.

Parser and binding property tests cover whitespace, empty values, Unicode, newlines, option-like values, NUL rejection, duplicate keys, ambiguous YAML, size bounds, forbidden sensitive defaults and changed defaults. Tests use disposable fixtures, never personal files or production services.

### 10.3 Authoring eval

- At least 20 held-out tasks for the `argv` and `bash` contract, including agent CLI recipe tasks, each with an independently defined expected outcome.
- Record first-attempt validity, task success, repair count, unsafe proposals and reviewer effort. Repeat trials where model variability matters.
- Target: at least 90% task success within two repair attempts, reported with the task count, models and versions, and failure categories.
- Protocol compatibility is tested separately from model quality.

### 10.4 macOS test setup (no paid services)

- **A real account on the development Mac**, walked from no Overcoil state and returned to it by the uninstall's opt-in removal of Overcoil's data. Covers install, first run, the Full Disk Access flow, notifications, agent connection, update and uninstall. A walk touches only Overcoil's own state, never the account's personal data; nothing needs a second account on the Mac.
- **Free macOS VMs on Apple Silicon** (UTM, or Tart, which is free on personal computers), with snapshots. Covers install and update from a clean state, login and logout, older supported macOS versions, installing the personal-team-signed build on another "device", and whatever needs another user, a Mac without developer tools, a test Apple Account or a destructive change. Apple's macOS license allows two additional macOS VM instances per Mac for development and testing.
- **Physical-Mac checklist.** VMs can't cover Touch ID (use the password fallback there) or realistic sleep and wake, so those run on the physical Mac from a written checklist.

### 10.5 Performance and install

- Catalogue search p95 under 100 ms for a 1,000-command fixture on a named reference Mac. Invocation overhead is measured separately from command time.
- Cold-start, idle CPU and memory, and scan budgets are measured and then frozen.
- Install tests cover:
  - the signed build and default root creation
  - agent connection
  - runs and schedules with the app closed
  - restart and login
  - missing dependencies and keychain failure
  - approval-channel restrictions
  - update and migration failure, and mixed versions
  - uninstall removing the background item while keeping user files, and removing Overcoil's own data only when asked
  - the idle cost of an enabled schedule

## 12. Later capabilities

These are out of scope. Each needs its own contract — format extension, preview limits, permissions, lifecycle and outcome tests — before it's built, and runtimes that don't support a feature must refuse files that use it.

- Runners: URL, HTTP, Apple Shortcuts, AppleScript, keystrokes, MCP tool calls.
- Event triggers (folder watching, webhooks) and remote execution.
- A global search bar; Alfred and Keyboard Maestro integrations; App Intents.
- Obsidian and VS Code plugins, using a WASM build of `format`.
- Input providers such as the clipboard or the frontmost app.
- Automated importers, command packs, sync and teams.
- Windows and Linux execution. Each is one decision record with its own spike, and exactly four pieces of work: a platform adapter crate implementing the traits `platform-macos` implements, a thin shell generated from the same `app` bindings, a bundled Bash built for that platform, and its rows in the test matrix (decision 0007). The core is never changed for a platform; it is checked on Linux on every pull request so no macOS assumption can enter it.
- Suggestions based on Overcoil's own run history.
