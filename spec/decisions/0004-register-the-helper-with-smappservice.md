# 0004 — Register the helper with SMAppService

**Status:** Proposed
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** 0072 in part: the helper exits 0 only when asked to stop

## Context

`ARCHITECTURE.md` §2.4 wants the runtime helper, an app nested at `Contents/Library/LoginItems` inside
`Overcoil.app`, started by launchd at login, restarted after crashes, detectable when the person
switches it off in System Settings, and stable across updates. It names `SMAppService` if a
personal-team-signed app can use it, and a property list written to `~/Library/LaunchAgents`
otherwise. §1.5 leaves the minimum macOS version and the CPU architectures to this record, and
§10.5 wants an idle baseline. The prototype in
`spikes/background-helper/` answers with evidence.

**What was built.** A Rust app bundle, `OvercoilSpike.app`, whose main executable calls
`SMAppService` through the Objective-C runtime and measures the helper with `proc_pid_rusage`, and a
helper that logs how it was started and then blocks in `kevent` with no timer. Both are signed with
the owner's Apple Development identity and the explicit team requirement of record 0003. The helper
was registered three ways in turn: as an `SMAppService` login item, as an `SMAppService` agent from a
property list inside the bundle, and from a property list in `~/Library/LaunchAgents` loaded with
`launchctl bootstrap`. The agent and legacy property lists ask for `KeepAlive` with `SuccessfulExit`
false and `ProcessType` `Background`.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro), macOS 27.0 (26A428), arm64, launchd
`libxpc_executables-3298.1.1~67`, Xcode 27.0 (27A266a) with SDK 27.0, Rust 1.98.0, team
`8XXACAU7T2`, deployment target 13.0. Only this release and this architecture were exercised.

**Observed.** The transcripts are `evidence/login-item.txt`, `evidence/agent.txt` and
`evidence/legacy.txt`; launchd's view of each job is in `evidence/launchctl-print-*.txt`.

1. **A personal-team-signed app registers a login item without any approval step.** `status` read
   `SMAppServiceStatusNotFound` before the helper had ever been registered and
   `SMAppServiceStatusNotRegistered` after an `unregister`. `register` returned success, `status`
   became `SMAppServiceStatusEnabled`, and launchd started the helper within about one second, with
   `XPC_SERVICE_NAME` set to the helper's bundle identifier. A second `register` while registered also
   returned success, not `kSMErrorAlreadyRegistered`. launchd holds the job under the helper's bundle
   identifier, `managed_by com.apple.xpc.ServiceManagement`, with a lightweight code requirement of
   `signing-identifier`, `team-identifier` and `validation-category 3`. The login item runs with
   `spawn type interactive`; the agent variant, which honors `ProcessType`, and the legacy agent run
   with `spawn type background`. Every registration also wrote an `enabled` override for its label
   into the user domain's disabled list (`evidence/launchctl-final.txt`), which `unregister` leaves
   there.
2. **launchd relaunches after every abnormal end and never after a clean one**, identically in all
   three variants: about 1 s after SIGABRT, about 9 s after SIGKILL and about 10 s after exit code 3,
   the difference being launchd's 10 s minimum runtime, which a run shorter than that waits out.
   After exit code 0 the job stays loaded in state `not running`, `status` stays `Enabled`, and
   `launchctl kickstart gui/<uid>/<label>` starts it again within about one second. A SIGSEGV sent
   from outside does not end a Rust process, because its standard library handles that signal to
   detect stack overflow. Each SIGABRT wrote a crash report and put a "quit unexpectedly" dialog on
   the screen (`evidence/crash-reports.txt`, part A), so the spike's script now simulates a crash
   with SIGKILL, which launchd relaunches the same way and which shows nothing.
3. **The registration survives an update signed by the same identity.** With the helper running, the
   bundle was swapped for a rebuild by copying it beside the old one and renaming, so no file a
   running process had mapped was written. The old helper kept running from its unlinked executable,
   `status` stayed `Enabled`, and after a SIGKILL launchd relaunched the new build from the same path
   with the same lightweight code requirement. `register` after the update returned success, and
   `unregister` killed the helper and removed the job. The two builds differ only in code directory
   hashes (`evidence/signature-diff.txt`). Writing into a running signed executable is not survivable:
   the same day, another spike's bundle re-signed in place while running was killed by the kernel
   with termination namespace `CODESIGNING`, indicator `Invalid Page`, six times
   (`evidence/crash-reports.txt`, part B).
4. **`statusForLegacyURL:` lags the property list.** It read `NotFound` for a written but unloaded
   property list and immediately after `launchctl bootstrap`, `Enabled` about five minutes later,
   still `Enabled` after `launchctl bootout` while the file remained, and `NotRegistered` once the
   file was deleted.
5. **Versions and architectures.** Every `SMAppService` selector used is available from macOS 13.0
   in the SDK's `SMAppService.h`; the `SMAppServiceErrorDomain` symbol is available from 15.0. The
   executables record `minos 13.0`, `sdk 27.0` and `arm64` (`evidence/signature-first.txt`). The
   toolchain has only the `aarch64-apple-darwin` target installed, so no x86_64 build was made.
6. **A waiting helper costs nothing measurable.** Over 300 s, `proc_pid_rusage` read 0 µs user and
   0 µs system CPU time, 0 package idle wakeups and 0 interrupt wakeups for all three variants, with
   about 6.26 MB resident and a physical footprint of about 2.1 MB (`evidence/idle-*.txt`). Record
   0001 measured the scheduler's own wait at about 20 µs of CPU per 10 minutes, so the scheduler is
   the whole idle cost.

## Decision

**Go**, pending two checks only a person at the Mac can make, written in the spike's runbook: that
switching the item off in System Settings turns `status` into `SMAppServiceStatusRequiresApproval`
and ends the helper, and that the helper starts at the next login.

1. **The helper is an `SMAppService` login item.** `Overcoil.app` registers
   `Contents/Library/LoginItems/<helper>.app` with `loginItemServiceWithIdentifier:` and
   `registerAndReturnError:`, and reads `status` at launch and whenever the protocol connection
   fails. No property list is written for the helper, in the bundle or in `~/Library/LaunchAgents`.
2. **Restart.** launchd's relaunch on abnormal exit is the crash recovery. The helper exits 0 only
   when asked to stop, and the app starts a stopped helper again with
   `launchctl kickstart gui/<uid>/<helper bundle identifier>`.
3. **Updates.** An installer copies the new bundle beside the installed one and swaps them by
   rename. It never writes into the installed bundle and never re-signs in place. The registration
   needs no re-registration after the swap; the app asks the running helper to drain and exit, then
   kickstarts it.
4. **Minimum macOS 15.0, arm64 only.** 15.0 is the oldest release on which every scenario in
   `spec/testing/matrix.md` runs in a virtual machine, and it lets code use the
   `SMAppServiceErrorDomain` symbol. x86_64 is added by a later record if it is ever built and
   tested; `spec/testing/matrix.md` already says what that record must cover.
5. **The spike is kept** until the runbook's two checks have run, and is deleted in the pull request
   that records them.

## Consequences

- **`ARCHITECTURE.md` §2.4 changes.** The registration sentence names `SMAppService` and drops the
  property-list fallback and the sentence about quarantined property lists; "restarts it after
  crashes" gains that a clean exit is not restarted and how the app restarts one; the update bullet
  gains the rename swap and the ban on writing into a running bundle. §1.5 records macOS 15.0 and
  arm64. §10.5's idle budget is the scheduler's from record 0001; the helper adds nothing.
- **Detection is app-only.** Only the process whose main bundle contains the helper can read the
  login item's `status`, so the app is what shows the banner. The CLI and the shims can only report
  `runtime_unavailable` and point at the app; they cannot name the switch as the cause.
- **The helper runs as `spawn type interactive`**, not background. Whether its priority needs
  lowering for scheduled runs is a measurement for the job lifecycle work; the agent variant would
  give `ProcessType Background` at the cost of a property list in the bundle.
- **Uninstall leaves a trace.** The `enabled` override `SMAppService` writes into the launchd
  disabled list stays after `unregister`, and removing it needs root. It is inert, and uninstall
  documentation says so rather than promising a clean domain.
- **A crash test is SIGKILL from outside.** SIGSEGV is swallowed by Rust's runtime, and SIGABRT
  raises the crash reporter's dialog every time, so tests that check restart behavior use neither.
- **Cost.** Two checks wait on the owner; a `launchctl` subprocess is the only way found to start a
  cleanly exited helper.
- **Unverified.** The System Settings toggle and login start; what the person sees at registration
  and at a crash; a different identity or bundle identifier after registration; a second account, a
  virtual machine, any other macOS release and any Intel Mac; whether the helper a previous run of
  this ticket started from a bundle under `/private/tmp`, which the kernel killed with
  `CODESIGNING Launch Constraint Violation` (`evidence/crash-reports.txt`, part B), died because of
  that location.
