# 0023 — Connect agent hosts in one press, installing them first when they are missing

**Status:** Proposed
**Date:** 2026-11-23
**Supersedes:** 0012 in part: that the app begins an enrollment for Raycast only
**Superseded by:** 0026 in part: that the approval endpoint begins enrollments for exactly three kind and name pairs; 0029 in part: how the downloader and the installer start, and the downloader's configuration file; 0032 in part: the folders where the app looks for an agent host

## Context

Decision 0012 let the app begin Raycast's enrollment on the approval endpoint, because no Raycast
process reaches the runtime. It kept every other client beginning its own enrollment, and said that
extending the in-app begin to another kind needs its own record.

The agent hosts did begin their own. Setup's Connect added an `overcoil` server to the host's
configuration file, then asked the person to open Terminal, start a `claude` (or `codex`) session,
wait for the host to start the server, which began its enrollment as `overcoil mcp --client
claude-code`, and approve that request by its pairing code in the step. Walking 0.4.3, the owner
asked why connecting needs a session in Terminal at all. Their goal for setup: the person never
clicks anything outside Overcoil, and Overcoil does everything macOS allows. A host that isn't on
the Mac yet should be installed from the same card.

The constraints are 0012's:

- **The human decision stays the one that exists:** `decision.enroll_client` with presence.
- **The approval covers exactly the request the person started,** never one another process began
  under the same name.
- **The key stays out of everything but the credential file,** and the runtime never writes
  `<support>/clients/`.
- **The app connects only to the approval endpoint.**

Two more come with installing:

- **Installing runs another vendor's code as the person.** Overcoil can't make that safe, and must
  not claim to.
- **A GUI app has no shell `PATH`,** so it can't ask a shell where a host is without starting one.

For the enrollment, the options were 0012's, and the same one wins for the same reasons: the app
running the host or its CLI as a child and parsing what it prints binds the approval to another
program's output; a new decision that creates a principal outright is a second enrollment path.

For installing, the options were:

1. **Send the person to the vendor's page.** Nothing runs, but the person leaves Overcoil, which
   the owner ruled out.
2. **Install through a package manager** (`brew install --cask`, `npm install -g`). Each needs
   another app the person may not have, and npm's global folder often needs an administrator.
3. **Run the vendor's official installer script,** which each vendor documents as the
   recommended macOS install: one command, no administrator password, no other app.

## Decision

The approval endpoint begins an enrollment for exactly three kind and name pairs: `raycast` with
`raycast` (0012), and `mcp` with `claude-code` or `codex`, the names the server the app writes
into each host's configuration selects with `--client`. Any other kind is `invalid_params` at
`/params/kind`, a name its kind doesn't pair with at `/params/name`
(`overcoil_runtime::enrollment::APP_BEGUN`). `spec/protocol/principals.md` (connecting an agent host
in the app) states the flow:

- **Detect.** For each host the app reads, without starting anything, whether its configuration
  file is there or its executable is where it is usually installed: `~/.local/bin` (both vendors'
  installers), `~/.claude/local` (Claude Code's older local install), `/opt/homebrew/bin` and
  `/usr/local/bin` (Homebrew), npm's global `bin` as `~/.npmrc` names its `prefix`, and each Node
  version nvm keeps (`overcoil_app::hosts::detect`, behind `HostFiles`).
- **Install,** when the host isn't found and the person presses "Install Claude Code": the
  vendor's official installer, through `overcoil_app::installer`:
  - Claude Code: `https://claude.ai/install.sh`, run by `/bin/bash`, as
    `https://code.claude.com/docs/en/setup` documents (`curl -fsSL https://claude.ai/install.sh | bash`).
    The script downloads the release manifest and the binary from `downloads.claude.ai`, checks the
    binary's SHA-256 against the manifest, and installs the launcher at `~/.local/bin/claude`.
  - Codex: `https://chatgpt.com/codex/install.sh`, run by `/bin/sh` with `CODEX_NON_INTERACTIVE=1`,
    as `https://github.com/openai/codex` and `https://learn.chatgpt.com/docs/codex/cli` document
    (`curl -fsSL https://chatgpt.com/codex/install.sh | sh`). The address redirects to
    `releases.openai.com`; the script downloads the release from there or from GitHub Releases,
    checks its SHA-256, installs `~/.local/bin/codex` and adds a `PATH` line to the person's shell
    profile. The variable makes it answer no to its two questions, starting Codex now and removing
    another install of it.
  - The system's `/usr/bin/curl` fetches the script into memory with `--fail --location --proto
    =https --proto-redir =https` and a 4 MiB limit, then the shell reads it on its standard input,
    as the documented pipe feeds it. Two steps instead of the pipe tell a failed download from a
    failed install.
  - **Overcoil does not verify the vendor's script beyond HTTPS.** Whatever those addresses serve
    runs as the person. This is the owner's explicit choice.
  - The installer runs in the login home with a fixed environment: `HOME`, `PATH` set to the
    system folders, the app's own `USER`, `LOGNAME`, `SHELL`, `TMPDIR` and `LANG` when it has them,
    and the vendor's variable. It may download for 2 minutes and run for 10; past either it is
    stopped. Its output stays in the process runner: each line only moves the progress on, and a
    failure is one of six typed reasons the card words.
  - The shell starts it off its main thread through the bindings (`install_agent`, with a listener
    for its phases); Swift holds no logic of it. Then detection runs again, and a host still not
    found is the install's failure.
- **Configure, Begin, Store, Decide, Cancel,** as 0012 does for Raycast, with the kind `mcp`, the
  host's name and display name, the credential file `<support>/clients/claude-code.json` or
  `codex.json`, and a decision granting the whole `mcp` set and every root registered when the
  person pressed Connect as a writable root. A folder registered later needs a reconnect, which
  the connected box says when there was none. No pairing code is shown.
- **0012's rules hold:** only the enrollment the app's own begin returned; a request of the name
  begun elsewhere holds it, the begin is refused with `already_exists`, the card says so and offers
  to reject that request, which General still decides by its pairing code; disconnecting is
  `decision.revoke_client`.
- **Setup draws no request pane** and no session box: Connect is the whole flow. A request a host's
  session begins itself still appears in Needs you and General.

## Consequences

- **One press, no Terminal.** A found host connects with Connect and Touch ID; a missing one with
  "Install Claude Code" and Touch ID. The host's next session uses the server; one already open
  doesn't, which the connected box says.
- **No new human decision,** as in 0012: presence binds the same `client_enrollment` payload, and
  the runtime's checks on `decision.enroll_client` are unchanged. The approval endpoint's begin
  widens by two named pairs and nothing else.
- **The app now starts processes:** `curl` and the vendor's script, as the person, only on the
  person's press. That is a Security boundaries concern from now on. The script can do anything the
  person can; Overcoil labels none of it safe, and describes installing as running the vendor's
  installer, nothing more.
- **Trust in the vendors' HTTPS endpoints.** A compromised script or a hijacked address installs
  whatever it serves. The vendors' own scripts check the binaries they download; Overcoil checks
  only that every hop is HTTPS.
- **The Codex installer edits a shell profile** (a marked `PATH` block in `~/.zprofile` or the
  profile for the person's shell). The Claude Code installer may too. Neither is Overcoil's edit.
- **Detection can be wrong both ways:** a host installed somewhere else is offered an install,
  which the vendor's script handles as an update; a configuration file left behind after an
  uninstall counts as found, and the server then never starts until the host is back.
- **The writable roots are fixed at the press,** so a folder added later is not writable for the
  host until the person connects it again.
- **Tests:** the runtime's over the approval endpoint; the `app` crate's over the fake channel, with
  the credential file in a disposable support directory, detection over a fake disk, and the
  installer over stand-in processes that never reach the network.
- **Spec changes:** `spec/protocol/principals.md`, `spec/protocol/operations.md`,
  `spec/policy/decisions.md`, `spec/storage/layout.md`, `spec/mcp/tools.md`,
  `spec/design/core-screens.md` (setup's agent step and General) and `ARCHITECTURE.md` §4.5.
