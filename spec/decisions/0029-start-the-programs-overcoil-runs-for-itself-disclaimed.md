# 0029 — Start the programs Overcoil runs for itself disclaimed

**Status:** Proposed
**Date:** 2026-12-04
**Supersedes:** 0023 in part: how the downloader and the installer start, and the downloader's configuration file
**Superseded by:** —

## Context

[Decision 0008](0008-probe-full-disk-access-before-dispatch.md) found that macOS judges a process
by its responsible process and attributes the runtime helper, and everything it starts, to the
outer `Overcoil.app`, which the person grants Full Disk Access. The app itself is started by Launch
Services, so it is its own responsible process, judged as the same bundle and holding the same
grant. [Decision 0025](0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md)
showed that `responsibility_spawnattrs_setdisclaim` makes a started process its own responsible
process, that its children inherit that at any depth, and that a disclaimed process is judged by
the bundle holding the program it starts as, or by its path outside every bundle. It applied that
to runs without approval only.

`ARCHITECTURE.md` §4.1 asks that Overcoil never turn same-user file access into access the person didn't
grant. A review of the configurable settings found that the app starts programs of its own under
its responsibility, and that several of them run code any process of the person's can change. An
agent that edits `~/.zprofile`, plants a program on a login shell's `PATH` or writes `~/.curlrc`
would then run with Overcoil's Full Disk Access the next time the person pressed Fix with or
Connect. Nothing in the code disclaimed them. Every place the app and the runtime start a process
was listed:

| Who | What starts | Started as | Runs code the person's files choose |
|---|---|---|---|
| App, Fix with detection | The login shell, `$SHELL -l -c '/usr/bin/printenv PATH'` | Overcoil's | Yes: `~/.zshenv`, `~/.zprofile`, `~/.zlogin` and whatever they start |
| App, Fix with detection | The Codex app's bundled `codex --version` | Overcoil's | Yes: another app's program and its own configuration |
| App, Fix with press | `/usr/bin/open` with a `.command` file, a terminal or a link | Overcoil's | No: a system program; what it opens Launch Services starts as its own responsible process |
| App, Fix with detection | `/bin/kill` on a login shell past its bound | Overcoil's | No: a system program |
| App, Connect | `/usr/bin/curl` fetching the vendor's script | Overcoil's | Yes: `curl` reads `~/.curlrc`, which can turn off certificate checks or add a proxy |
| App, Connect | `/bin/bash` or `/bin/sh` running the vendor's script | Overcoil's | Yes: a script from the network, and what it downloads and starts |
| App, login item | `/bin/launchctl kickstart` | Overcoil's | No: a system program with fixed arguments |
| Shell | `NSWorkspace` opening links, files and the Stream Deck installer | No child process | Launch Services starts the target as its own responsible process |
| Runtime | An approved run | Overcoil's | The approved version, which the person approved to run under the grant |
| Runtime | A run without approval | Disclaimed (0025) | Yes |
| Runtime | An approved run's Bash version probe | Overcoil's | No: the bundle's own Bash with `--noprofile --norc` and no environment |
| Runtime | A run without approval's Bash version probe | Overcoil's | Yes: the copy at `<support>/bash/bash`, which any process of the person's can replace between its hash check and the probe |
| Runtime | A doctor probe, `environment.agent_cli_version` and `environment.agent_cli_sign_in` | Overcoil's | Yes: whatever the stored profile's `PATH` names; an agent may write a profile no approved command uses, and `overcoil doctor --probe` starts it |
| Command-line tool | `overcoil eval live`'s agent | The terminal's | Not Overcoil's grant: the terminal that started the tool is responsible |

`claude --version` is not among them: detection only checks that a `claude` program on the login
shell's `PATH` is executable, and the terminal, not the app, starts it on a press.

The doctor probe is the most direct: an agent can save a profile no approved command uses, put its
own program first on that profile's `PATH`, and run `overcoil doctor --probe
environment.agent_cli_version` from its own shell, with no press of the person's at all.

## Decision

1. **Every program the app or the runtime starts that runs code the person's files, another
   app or a server chooses starts with its responsibility disclaimed**, through the macOS
   adapter's `posix_spawn` with `responsibility_spawnattrs_setdisclaim` that 0025 added
   (`overcoil_platform_macos::spawn::spawn_disclaimed_with`). That is the login shell and the
   version probe of Fix with's detection, `/usr/bin/open` for a press, Connect's downloader and
   installer, a doctor probe, and a run without approval's Bash version probe. macOS then judges
   each as the program it starts as, never as `Overcoil.app`, and Overcoil's Full Disk Access
   reaches none of it or anything it starts.
2. **None of them starts from inside Overcoil's bundle.** 0025 observed that macOS judges a
   disclaimed process by the bundle holding the program it starts as, and a script by its `#!`
   interpreter, so a disclaim alone doesn't cut the grant from a program on a profile's `PATH`
   that is a link into `Overcoil.app` or a script naming its bundled Bash, nor from a "Codex app"
   another app registered under Codex's identifier whose bundled program does the same. A doctor
   probe applies condition 6 of a run without approval (`unapproved::Starter::outside_own_bundles`,
   which the gate now shares), and the app's starter the same rule (`programs::starts_inside`):
   such a program never starts, and one that can't be placed or read doesn't either. An app that
   can't tell its own team, as an ad-hoc build can't, counts every bundle as its own, so such a
   build never offers the Codex app's bundled program.
3. **`open` is disclaimed too,** though it runs no such code, so every program the app starts goes
   one way and no later launch is added under the app's responsibility by default. With no shell
   left to stop on macOS, the group of a program past its bound is ended in the process
   (`spawn::kill_group`), and `/bin/kill` is no longer started there.
4. **Each launch keeps what it did.** The app's launches go through `overcoil_app::programs`,
   whose `Program` states the whole environment, the working directory and the standard streams:
   the login shell, the version probe and `open` get the app's own environment and working
   directory, the null device on standard input and standard error discarded, as the standard
   library gave them before; the downloader and the installer keep their short environment in the
   login home, and the installer reads its script on a pipe. Each starts as the leader of a
   session of its own. Before, the login shell and the version probe led a group of their own and
   the others stayed in the app's group, so a stop past a bound now ends the installer's whole
   group, where before it ended the shell only. The runtime's two probes start
   through `platform::DisclaimedGroups`, which differs from a run's groups only in the disclaim.
5. **The downloader reads no configuration file:** `--disable` is its first argument, so
   `~/.curlrc` can't turn off the HTTPS checks 0023 relies on.
6. **Fail closed.** Where the disclaim call is missing, nothing starts: detection finds no login
   shell `PATH` and no bundled Codex, a press falls back to copying the prompt, the installer
   fails as one that didn't start, and a probe reports that its program didn't start. Nothing is
   ever started under Overcoil's responsibility in its place (`ENGINEERING.md` §4 principle 7).
7. **Approved runs and the approved run's Bash version probe keep the runtime's
   responsibility,** as 0008 and 0025 decided. `launchctl` and the shell's Launch Services calls
   stay as they are.

The alternative of not running the login shell at all, reading `PATH` from `/etc/paths`,
`/etc/paths.d` and the places agent installers write, was rejected: it would miss a `PATH` that
version managers and the person's own startup files build, which is the reason detection asks the
shell, and disclaiming keeps that behavior while taking the grant away.

## Consequences

- **The rule of `ARCHITECTURE.md` §2.5 widens** from runs without approval to everything Overcoil starts
  for itself: only an approved run, and the bundled Bash asked its version for one, run under the
  grant. `ARCHITECTURE.md` §2.5, `spec/policy/fix-handoff.md` (the agent program),
  `spec/environment/checks.md` (how a probe runs) and `spec/testing/integration-tests.md` change
  with this record.
- **A startup file that reads a protected location no longer reads it through Overcoil.** macOS
  judges the login shell as itself: such a read is refused, or meets macOS's own prompt naming the
  shell, and detection then finds nothing if the shell doesn't print its `PATH` within 5 seconds.
  Before, it read silently through Overcoil's grant. The same holds for the vendor's installer and
  a probed agent program.
- **The person's privacy settings may gain entries,** as 0025 noted for the Bash copy: a
  disclaimed program that touches something only Full Disk Access permits is listed under its own
  path or bundle, switched off.
- **A private call carries more of the boundary.** 0025's risk, that a release could keep the call
  and change its effect, now covers the app's programs and the probes too. The `macos` tests of
  the app crate, the runtime and the adapter read the responsible process of each launch, and of a
  program each starts, so such a change fails them; macOS's refusal of a protected read is the
  owner's walk (`spec/testing/matrix.md`, `fix-with-disclaimed` and `doctor-probe-disclaimed`).
- **With [decision 0028](0028-give-each-command-its-own-privacy-identity.md)'s bundles,** a run without
  approval starts from its command's own bundle in the support directory rather than the shared
  copy. Its version probe follows the program the run starts and stays disclaimed, and those
  bundles must not count as signed by Overcoil's team, or `Starter::outside_own_bundles` would
  refuse the programs inside them.
- **Unverified:** whether a disclaimed `/bin/zsh` meets a Documents prompt or a silent refusal on
  the owner's macOS release; that an application a disclaimed `open` asks Launch Services to open
  starts as its own responsible process, as one Launch Services starts otherwise does, which this
  record assumes; and any other macOS release.
