# 0025 — Start runs without approval disclaimed, from outside the bundle

**Status:** Proposed
**Date:** 2026-11-24
**Supersedes:** —
**Superseded by:** 0028, in part: the copy a run without approval starts from; 0030 in part: that every client starts runs without approval; an agent host needs the person's grant; 0062 in part: that a run without approval always starts disclaimed

## Context

[Decision 0024](0024-run-commands-as-an-engine-with-one-tap-per-change.md) lets a command that uses
nothing Overcoil adds run without approval, and has the helper start such a run with its
responsibility disclaimed, so macOS judges the run as the program itself and Overcoil's Full Disk
Access doesn't reach it (`spec/policy/approval.md`, commands that need no approval). It left the
mechanism, and what macOS attributes to such a run, to a spike. [Decision
0008](0008-probe-full-disk-access-before-dispatch.md) found that the launchd-started helper is its
own responsible process, that everything it spawns inherits that, and that the privacy daemon
attributes the helper to the outer `Overcoil.app`, which the grant names. The questions: can the
helper make a spawned run its own responsible process; what is then judged for the bundled Bash,
which sits inside `Overcoil.app`, and for a plain `argv` program; can such a run read through
Overcoil's grant; does it raise a dialog; and do its children inherit the disclaim.

**What was built.** `spikes/spawn-spike/`: a C spawner that
calls `posix_spawn` as the engine would (new process group or session, every descriptor but 0 to 2
closed, default signals) with or without `responsibility_spawnattrs_setdisclaim`, and a probe that
reports its pid, the pid `responsibility_get_pid_responsible_for_pid` returns and the result of
decision 0008's grant probe, one byte of `/Library/Application Support/com.apple.TCC/TCC.db`, which
only Full Disk Access permits and which never prompts. `OvercoilSpawnSpike.app` copies
`Overcoil.app`'s layout: the helper under `Contents/Library/LoginItems/`, the Bash 5.3.20 of
[decision 0006](0006-bundle-a-pinned-bash-built-from-source.md) at `Contents/Resources/bash/bash`,
the probe under `Contents/Helpers/`, and byte-identical copies of the Bash and the probe outside the
bundle, each signed once with the explicit team requirement of
[decision 0003](0003-pin-the-designated-requirement-to-the-team.md) and the same identifier inside
and out. Nothing was started by launchd: the launcher, started from the terminal, either runs the
matrix itself, its ordinary children then being attributed to the terminal application, iTerm2,
which holds Full Disk Access, or starts the helper disclaimed, which makes the helper what launchd's
start makes it, its own responsible process attributed to the outer bundle. Nothing touched
`~/Documents`, `~/Desktop` or iCloud Drive, and nothing raised a dialog.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro), macOS 27.2.1 (26B131), arm64, Xcode 27.0
(27A266a), Apple clang 21.0.0, deployment target 15.0, team `8XXACAU7T2`.

**Documented.** Nothing by Apple. `responsibility_spawnattrs_setdisclaim(posix_spawnattr_t *, bool)`
has no header; it is exported by `/usr/lib/system/libquarantine.dylib` and listed in the SDK's
`libquarantine.tbd`, and `posix_spawnattr_setresponsibility_np`, the name the ticket guessed, does
not exist. Apple's forum answer on responsible processes says there is no general API for managing
responsibility, and that TCC works from the responsible code, the bundle, which can exist without a
responsible process ([Apple Developer Forums 731504](https://developer.apple.com/forums/thread/731504)).
LLVM's debugger calls the function to launch the program under debug
([`PosixSpawnResponsible.h`](https://codebrowser.dev/llvm/lldb/source/Host/macosx/objcxx/PosixSpawnResponsible.h.html)),
Chromium behind `LaunchOptions::disclaim_responsibility`
([`launch_mac.cc`](https://chromium.googlesource.com/chromium/src/+/lkgr/base/process/launch_mac.cc)),
and Firefox for native messaging helpers
([bug 1576733](https://bugzilla.mozilla.org/show_bug.cgi?id=1576733)); the Qt Creator write-up
describes the inheritance it undoes
([Qt blog](https://www.qt.io/blog/the-curious-case-of-the-responsible-process)). Every claim below
about what the privacy daemon judges is observed, not documented.

**Observed.** The records are `evidence/run-*.jsonl` and `evidence/first-*.jsonl`, joined with the
privacy daemon's verdicts in `evidence/*-summary.txt`; its lines are `evidence/*-tccd.txt`.

1. **The disclaim works, and it composes with the engine's spawn.** The call returned 0, and every
   disclaimed child reported itself as its own responsible process, still the spawner's child, in
   its own process group, with descriptors limited by `POSIX_SPAWN_CLOEXEC_DEFAULT`. With
   `POSIX_SPAWN_SETSID` instead of a process group, the child led its own session and was its own
   responsible process (`evidence/session.jsonl`).
2. **Children inherit it, at any depth.** A disclaimed Bash's child, grandchild, background
   subshell child and `/usr/bin/head` all reported the Bash as responsible and were judged as it;
   a probe inside the bundle started by a disclaimed Bash outside it was judged as that Bash.
3. **The disclaim cuts the grant off.** From the terminal, every ordinary child read the probe
   through iTerm2's grant; every disclaimed child was refused with `EPERM`, `Auth Right: Denied
   (Service Policy)`, no dialog.
4. **A disclaimed process is judged by the bundle that holds its executable.** For the probe and
   the Bash inside the bundle, disclaimed, the daemon logged `BUNDLE_ATTRIBUTION: executable path
   .../OvercoilSpawnSpike.app/Contents/Resources/bash/bash resolves to attributed bundle:
   .../OvercoilSpawnSpike.app/` and `Handling access request to kTCCServiceSystemPolicyAllFiles, from
   Sub:{dev.overcoil.spike.spawn}`: the subject was the outer bundle, the one the helper is judged
   as. For the same bytes outside the bundle the subject was the file's path, `Sub:{<spike>/build/
   outside/bash}`, with no bundle attribution.
5. **The subject is fixed by the program a process starts as.** The daemon tracks a
   `responsible_path` beside the current `binary_path`. A disclaimed Bash inside the bundle that
   replaced itself with the probe outside kept the bundle as its subject; a Bash outside that
   replaced itself with the Bash inside kept its path. A disclaimed script whose `#!` line names the
   Bash inside the bundle was judged as the bundle, since the kernel starts the interpreter.
6. **Each new subject's first refusal writes a record.** It carried `DB Action:Update` for the
   bundle and for each path outside it, and left a denied Full Disk Access row for each, which
   System Settings lists switched off. `tccutil reset` resets the bundle's once LaunchServices knows
   it; it can't name a path, so a path's row is removed in System Settings.

**Not observed.** The reads with the spike bundle granted, and anything in `~/Documents`: both are
the owner's runbook in the spike's README. A launchd start: the terminal-started helper's requests
carry `background_session=false`.

## Decision

**Go, with one change to the planned spawn:** a run without approval is started disclaimed from a
program outside `Overcoil.app`, and the bundled Bash runs it from a copy outside the bundle. Pending
the owner's runbook for the reads with a grant and the Documents dialog.

1. **The call.** The macOS platform module spawns a run without approval with `posix_spawn` and
   `responsibility_spawnattrs_setdisclaim(attrs, true)`, looked up with `dlsym` so its absence is
   a value, beside `POSIX_SPAWN_SETSID` and the descriptor and signal setup of every run. A
   standard-library `Command` with a `pre_exec` hook forks and can't carry the attribute. When the
   symbol is missing or the call fails, nothing is spawned and the run needs approval, refused at
   the admission gate with `not_approved` (`ENGINEERING.md` §4 principle 7).
2. **The first program is never inside an Overcoil bundle.** macOS judges a disclaimed process by
   the outermost bundle holding the program it starts as, so a run started from anything inside
   `Overcoil.app` would carry Overcoil's grant whatever the disclaim says. A run meets condition 6
   of the no-approval rule only when its resolved executable, and the interpreter its `#!` line
   names when it has one, lie in no application bundle signed by Overcoil's team. The engine
   resolves symbolic links first, so the command-line tool's link names the bundle.
3. **The bundled Bash runs from a copy.** The runtime keeps the bundled Bash's executable at
   `<support>/bash/bash`, mode `0755` in a `0700` directory, written beside it and renamed into
   place at startup when absent or when its bytes differ from the bundle's, without extended
   attributes. A `bash` block, or an `argv` executable that resolves to the bundled Bash, without
   approval starts the copy, after checking that its code directory hash is the bundled Bash's;
   when it isn't and can't be rewritten, the run needs approval. The copy is never started for an
   approved run.
4. **Children need nothing more.** What a run without approval starts inherits its responsible
   process, wherever the child's executable sits, `PATH`'s bundled Bash and the command-line tool
   included, so only the first program is placed.
5. **The spike is kept** until the owner's runbook has run and its results are written here.

## Consequences

- **The rule holds as 0024 states it.** A run without approval is judged as the copy of Bash or as
  its own program, by path, or by the bundle that holds it when it sits in another app, which
  reaches only that app's grants; Overcoil's grant reaches none of it.
- **`spec/policy/approval.md`, `spec/storage/layout.md` and `ARCHITECTURE.md` §2.5 change** with this
  record: condition 6 gains the bundle placement, the disclaimed spawn names this mechanism and the
  copy, and the layout gains `<support>/bash/`.
- **A private interface carries a security rule.** The call is undocumented and could change or go
  in any release. Its absence fails closed, but a release that kept the call and changed its effect
  would not be noticed by the runtime. The engine's macOS integration tests therefore read the grant
  probe from a disclaimed child of the bundle and from the copy, so that a change fails them.
- **The copy is the person's own file.** Anything running as the person can replace it; that gains
  nothing beyond the person's own reach, since the copy carries no grant, and the hash check keeps
  runs on the pinned Bash.
- **The person's privacy settings gain an entry.** A run without approval that touches something
  only Full Disk Access permits lists `bash` at `<support>/bash/bash`, switched off, under Full Disk
  Access, and a Documents request may list it under Files & Folders. Switching it on is the
  person's grant, not Overcoil's. Uninstalling with `--remove-data` removes the file but can't
  remove that path's row.
- **Rejected: a trampoline.** Starting a platform program such as `/usr/bin/env` disclaimed and
  letting it `exec` the bundled Bash would also leave the bundle, by observation 5, with no copy;
  but every run without approval would then be judged as `env`, a subject other software shares
  and a person may have granted, and Overcoil's rule would rest on `exec` never moving the
  subject, which nothing documents.
- **Decision 0006's one Bash becomes two files** with the same bytes and signature, the bundle's
  for approved runs and the copy for runs without approval.
- **Unverified:** the reads with a granted bundle, whether a disclaimed run meets a Documents
  dialog and what it names, a launchd-started helper, a copy of `Overcoil.app` elsewhere with the
  same identifier and team, a platform binary as the first program, and any other macOS release,
  Intel Mac, second account or virtual machine.
