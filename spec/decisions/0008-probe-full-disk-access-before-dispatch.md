# 0008 — Probe Full Disk Access before dispatch and grant it to the app bundle

**Status:** Proposed
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** —

## Context

`ARCHITECTURE.md` §2.5 has Overcoil ask for Full Disk Access once, so scheduled runs reach Documents,
Desktop, Downloads, iCloud Drive and external drives without prompts. It expects the runtime helper
to be the process macOS holds responsible for everything it spawns and the identity the grant
names, wants a harmless read as the detection probe at startup and before scheduled runs, and a
first run that opens the right System Settings pane. Record
[0001](0001-schedule-by-wall-clock-and-claim-before-spawn.md) watched a launchd-started process
block for 826 s on a Documents consent dialog instead of failing, and records
[0002](0002-sign-everything-with-one-identity.md) and
[0003](0003-pin-the-designated-requirement-to-the-team.md) left the Full Disk Access step of their
runbook unrun. The prototype in `spikes/full-disk-access/`
answers with evidence.

**What was built.** `OvercoilFdaSpike.app`: a helper registered as an `SMAppService` login item as
[0004](0004-register-the-helper-with-smappservice.md) lays down, a grandchild tool under
`Contents/Helpers`, and the Bash 5.3.20 that [0006](0006-bundle-a-pinned-bash-built-from-source.md)
builds under `Contents/Resources/bash`, all four signed once with the identity and explicit team
requirement of 0003 and installed under `~/Applications` by rename swap. The helper performs one
job from a file and exits 0; `launchctl kickstart` stands in for the scheduler's dispatch, so a
launchd-started process does every protected read. The grant probe reads one byte of
`/Library/Application Support/com.apple.TCC/TCC.db`, a file with mode `0644` that only Full Disk
Access covers, so a refusal can only be the privacy system's and never a dialog. The `chain` job
reads it from the helper, from Bash's `read` builtin, from the grandchild and from `/bin/cat`, each
reporting its pid and the pid `responsibility_get_pid_responsible_for_pid` returns. The `dispatch`
job classifies a target inside the helper and starts a Bash listing of it only when the
classification allows. The `dialog` job lists `~/Documents` through Bash with no probe first, under
a 15 s wait that ends with `SIGKILL` of the process group.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro), macOS 27.0 (26A428), arm64, launchd
`libxpc_executables-3298.1.1~67`, Xcode 27.0 (27A266a) with SDK 27.0, Rust 1.98.0, team
`8XXACAU7T2`, deployment target 15.0. No external volume was mounted; iCloud Drive was present. The
run was made three times; only the second included the `dialog` job, and its evidence is the
`dialog-*` and `tccd-dialog` files. Everything else comes from the third run.

**Observed.** The records are `evidence/results.jsonl`; the privacy daemon's lines are
`evidence/tccd-*.txt`.

1. **The helper is its own responsible process, its children inherit that, and the privacy daemon
   attributes all of them to the outer app bundle.** The helper started with parent pid 1 and a
   responsible pid equal to its own; the grandchild Bash started reported the helper's pid as its
   responsible pid. `tccd` logged one request per helper process, with the helper as the accessing
   process, `BUNDLE_ATTRIBUTION: executable path .../OvercoilFdaSpikeHelper resolves to attributed
   bundle: .../OvercoilFdaSpike.app/`, and `Handling access request to
   kTCCServiceSystemPolicyAllFiles, from Sub:{dev.overcoil.spike.full-disk-access}Resp:{... identifier=
   dev.overcoil.spike.full-disk-access.helper ...}`. The subject it judged and the requirement it
   matched on later requests are the outer app's identifier and designated requirement, the explicit
   team requirement. The reads by Bash, the grandchild and `/bin/cat` were refused with `EPERM` and
   produced no `tccd` line at all: the helper's first probe took 26.6 ms, the grandchild's 50 µs, so
   the kernel answered the children from the verdict already reached for the responsible process.
2. **A missing grant blocks a scheduled run before anything starts, in about 20 ms, and nothing
   prompts.** The grant probe returned `EPERM` on the `0644` file. Dispatches to `~/Documents`,
   `~/Library/Mobile Documents/com~apple~CloudDocs` and `/Volumes/OvercoilSpikeNoSuchVolume/reports`
   were each blocked with `full_disk_access_missing` in 19.6 to 21.9 ms with `spawned: false`, and
   the only requests `tccd` saw from the spike in that window were the three
   `kTCCServiceSystemPolicyAllFiles` probes (`tccd-dispatch.txt`). The 8 to 10 s between each
   `kickstart` and the helper's start is launchd's minimum run time from 0004, paid because the
   helper exits within a second, not the probe.
3. **Without the probe the dialog comes, and it names the outer app.** In the second run, at
   15:48:20 local time (13:48:20Z), Bash listed `~/Documents` and `tccd` logged `Handling access
   request to kTCCServiceSystemPolicyDocumentsFolder, from Sub:{dev.overcoil.spike.full-disk-access}
   Resp:{... helper ...}, ReqResult(Auth Right: Unknown (None)` and raised the dialog, having noted the
   request came from a background session. A person at the Mac answered it 3.9 s later
   (`CFUserNotification response: 0x0`); the listing then returned 12 entries, a second listing was
   `Allowed (User Consent)` against the stored requirement `identifier
   "dev.overcoil.spike.full-disk-access" and anchor apple generic and certificate leaf[subject.OU] =
   "8XXACAU7T2" ...` with status 0, and the run ended `exit 0` after 3,993 ms. The bounded wait and the
   kill were never exercised. `tccutil reset SystemPolicyDocumentsFolder
   dev.overcoil.spike.full-disk-access` removed the record at cleanup.
4. **The first probe writes a record, and every record change posts a notification.** The first
   refused probe of a run carried `DB Action:Update`; later ones carried `DB Action:None` and matched
   the stored requirement. The Darwin notification `com.apple.tcc.access.changed`, a string in
   `tccd`, arrived through `notifyutil -w` at that update, twice per `tccutil reset`, and at the
   moment the person answered the dialog (`notifications.txt`, `dialog-notifications.txt`).
   `com.apple.tcc.registry.changed` never arrived.
5. **`tccutil reset <service> <bundle identifier>` removes the user's own records without root**
   once the bundle is installed; for an identifier no installed bundle carries it fails with
   `-10814`. `Privacy_AllFiles` is an anchor in the System Settings privacy pane's search terms;
   whether the `x-apple.systempreferences` URL with it lands on Full Disk Access was not tried.
6. **The volume check is safe before the grant.** `statfs` on `/Volumes/<name>` reported
   `mounted: false` for the unmounted name without any protected access. Which privacy service
   protects `~/Library/Mobile Documents` for an unsandboxed process was not observed: `tccd` carries
   no path strings and the platform policy is not on disk, and the probe never touched the path
   without the grant.

## Decision

**Go**, pending the owner's runbook in the spike's README: the grant itself, the reads with it, the
list entry, a rebuild and a revocation.

1. **The grant names `Overcoil.app`.** The privacy daemon attributes the helper and everything it
   spawns to the outermost bundle that contains the helper's executable, judges that bundle's
   identifier and designated requirement, and stores its records under that identifier. First run
   therefore has the person switch on `Overcoil.app`, never the nested helper, and the requirement
   the record matches is the explicit team requirement of 0003.
2. **The helper probes before every scheduled dispatch and at startup**, by reading one byte of
   the system privacy database from its own process. `EPERM` is a missing grant: the occurrence is
   recorded as blocked with `full_disk_access_missing` and nothing is spawned. Any other failure of
   the probe is treated the same way, so the check fails closed.
3. **Without the grant nothing touches a protected path.** With it, the probe classifies a target
   in this order and stops at the first blocking cause: volume mounted (`statfs` on
   `/Volumes/<name>`), exists, reads; the prototype names them `volume_not_mounted`, `missing`,
   `volume_unreadable` and `denied`. The scheduling and results specifications own the final names.
4. **The app learns that the grant landed from `com.apple.tcc.access.changed`**, registered through
   `notify(3)`, and re-probes on each arrival and whenever it becomes active. It never polls on a
   timer. The runtime's startup probe writes the record that lists Overcoil in the Full Disk Access
   pane before the person opens it; the runbook confirms what the pane shows.
5. **The run timeout stays the second line.** A grant revoked between the probe and a read still
   reaches the dialog; the job lifecycle work measures whether `SIGKILL` ends a process blocked
   there, which needs one dialog this spike did not spend.
6. **The spike is kept** until the runbook has run, and it replaces the fourth step of the signing
   spike's runbook, which named the nested helper as the executable to add.

## Consequences

- **`ARCHITECTURE.md` §2.5 changes.** "Full Disk Access is granted to that identity (expected: the runtime
  helper)" becomes the app bundle, with the attribution rule above; the grant-flow bullet names the
  pane, Privacy & Security then Full Disk Access, the `Privacy_AllFiles` anchor and the notification
  that ends the wait; the probe bullet names the privacy database read, the helper as the reader,
  and that a scheduled dispatch checks before it spawns, which §6's blocked reason already covers.
  §2.3's sentence that the signing spike confirms Full Disk Access across rebuilds moves to this
  spike's runbook.
- **Only helper-started runs get the grant.** A process the terminal starts, the command-line tool
  included, is attributed to the terminal, so the parity rule loses nothing: clients never spawn.
- **Uninstall resets before it deletes.** The runtime's first probe leaves a row for `Overcoil.app`
  in the privacy database; `tccutil reset SystemPolicyAllFiles <bundle identifier>` removes it only
  while the bundle is still installed.
- **A consent dialog on a scheduled run is a defect of the probe, not of the person.** The run's
  records name `full_disk_access_missing` before any spawn, so a stall can only follow a revocation
  between probe and read, and the timeout is what ends it.
- **Cost.** One privacy daemon round trip of about 20 to 27 ms per helper process for the first
  probe, and about 50 µs after; a notification name that Apple does not document, whose loss would
  fall back to the re-probe on activation.
- **Unverified.** The grant, the reads with it, the list entry, the rebuild and the revocation are
  the runbook's. Whether `SIGKILL` ends a process blocked on the dialog, which service protects
  iCloud Drive for an unsandboxed process, what the removable-volume prompt does, and anything on
  another macOS release, an Intel Mac, a second account or a virtual machine.
