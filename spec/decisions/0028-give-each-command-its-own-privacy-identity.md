# 0028 — Give each command its own privacy identity, and look for grants to the shared copy

**Status:** Proposed
**Date:** 2026-12-04
**Supersedes:** 0025, in part: the copy a run without approval starts from
**Superseded by:** 0056 in part: that a `bash` run without approval starts from its command's bundle whatever signs the bundled Bash; 0065 in part: that the runtime signs nothing and a bundle's program keeps the bundled Bash's signature

## Context

[Decision 0025](0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md) starts
every run without approval disclaimed, from the copy of the bundled Bash at `<support>/bash/bash`,
or from the `argv` program itself, so Overcoil's Full Disk Access doesn't reach it. That leaves one
privacy identity for every `bash` run without approval. If the person once answers Allow to a
dialog such as "bash would like to access files in your Documents folder", or switches the copy on
in Full Disk Access, every later run without approval, of any command, gets that grant. This record
asks whether one person's grant to one command can be kept from the others, and whether Overcoil
can tell when the shared copy holds a grant.

**What was built.** `spikes/run-identity/`: the engine's
disclaimed spawn (`posix_spawn` in a new session with `responsibility_spawnattrs_setdisclaim`), a
probe that reads one byte of the system privacy database or asks `TCCAccessPreflight`, a first
program that enters a sandbox profile and replaces itself, and a lab of first programs built from
the pinned Bash of [decision 0006](0006-bundle-a-pinned-bash-built-from-source.md): one copy signed
with the explicit team requirement of [decision 0003](0003-pin-the-designated-requirement-to-the-team.md),
standing in for `<support>/bash/bash`; APFS clones of it at three more paths; an ad-hoc signed
copy; a copy re-signed in place; and two per-command bundles, one ad-hoc signed as a whole and one
that is only an `Info.plist` around an unchanged clone of the team-signed copy. Every case was
started disclaimed from `/` with only `HOME`, `PATH` and `LANG` set. Nothing touched Documents,
Desktop, Downloads or iCloud Drive, no dialog was raised, and the privacy database was never read
or written directly: the reads were of the grant probe of
[decision 0008](0008-probe-full-disk-access-before-dispatch.md), which only Full Disk Access permits
and which is refused without a dialog, and the questions were preflights, which the daemon answers
without asking. Each read by a subject the daemon hadn't seen left a denied Full Disk Access
record: five for paths, which stay in System Settings until the person removes them, and two for
the bundles, which `tccutil` removed. No later experiment writes a privacy record on a Mac whose
settings someone keeps.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro), macOS 27.2.1 (26B131), arm64, Apple clang
21.0.0, Bash 5.3.20, team `8XXACAU7T2`, APFS startup disk.

**Documented.** Nothing by Apple about how the privacy daemon identifies a command-line program,
and neither `responsibility_spawnattrs_setdisclaim` nor `TCCAccessPreflight` has a header.
`TCCAccessPreflight` is exported by the private `TCC.framework`; the public calls
`CGPreflightScreenCaptureAccess` and `IOHIDCheckAccess` answer the same question for one service
each. `tccutil` has one verb, `reset SERVICE [BUNDLE_ID]`. Every claim below about what the
daemon judges is observed in its log.

**Observed.** The records are `evidence/<group>.jsonl`, joined with the daemon's verdicts in
`evidence/<group>-summary.txt`; its lines are `evidence/<group>-tccd.txt`.

1. **A program outside any bundle is identified by its path, and its record is checked against
   its signature.** For each copy the daemon logged `candidateBundle(...) is nil`, `IDENTITY_ATTRIBUTION:
   identifier = <path>, type 1`, and stored the program's designated requirement with the record:
   the explicit team requirement for the team-signed copies, `cdhash H"..."` for the ad-hoc one.
   Two clones with the same bytes, signature and identifier at `lab/cmd-a` and `lab/cmd-b` were two
   subjects, each with a record of its own (`identity`). A second read at the same path matched the
   stored requirement (`status: 0`, `DB Action:None`).
2. **Re-signing at the same path keeps the subject and replaces the record.** Re-signed with
   another identifier, then ad-hoc, `lab/resign/bash` stayed the subject `<path>`; each time the
   stored requirement failed (`status: -67050`) and the record was written anew with the new one
   (`DB Action:Update`). The ad-hoc copy re-signed ad-hoc with a new cdhash did the same (`resign`).
   So a grant to a path is a grant to whatever at that path satisfies the stored requirement: for
   the team-signed copy, any Bash Overcoil's team signs with that identifier, across updates; for
   an ad-hoc copy, those exact bytes only.
3. **A program that is a bundle's main executable is identified by the bundle's identifier, even
   when the bundle's signature doesn't seal it.** `RunCmdC.app`, ad-hoc signed as a whole, was the
   subject `dev.overcoil.spike.runid.cmd-c`, type 0, with its cdhash as the requirement.
   `RunCmdD.app`, an `Info.plist` and a clone of the team-signed Bash that `codesign --verify`
   rejects as a bundle (`code has no resources but signature indicates they must be present`), was
   the subject `dev.overcoil.spike.runid.cmd-d`, its identifier taken from the unsealed
   `Info.plist`, with the clone's team requirement stored (`identity`).
4. **A preflight from a disclaimed copy tells granted, refused and undecided apart, raises no
   dialog and writes no record.** Asked from the terminal, which holds Full Disk Access, it answered
   `0`; from a copy with a denied record, `1`; for Documents, Desktop, Downloads, removable and
   network volumes, Contacts, Calendars, Reminders, Photos, Camera, Microphone, Accessibility, Screen
   Recording and Input Monitoring, which the copy had never asked for, `2`. Every request carried
   `preflight=yes`, every verdict `DB Action:None`, and a copy that had only ever been preflighted
   (`lab/cmd-e`) gained no record. The probe asked after `exec` from the copy and was judged as the
   copy, as 0025's observation 5 found for reads. Sixteen services took 37 ms (`preflight-*`,
   `doctor`).
5. **The copy's hardened runtime already keeps some services from a dialog.** For Contacts,
   Calendars, Photos, Camera and Microphone the daemon logged `Prompting policy for hardened
   runtime; service: ... requires entitlement ... but it is missing for responsible=` the copy
   (`doctor-tccd.txt`). Those grants can't reach a run without approval through a dialog. The
   folder and volume services carry no such rule.
6. **A sandbox profile entered before the run denies the read before the privacy daemon is asked.**
   A disclaimed first program that entered `(deny file-read* (literal ".../TCC.db"))` and then
   replaced itself with the copy got `EPERM` with no request in the daemon's log; the same program
   with a profile that denies nothing produced the request, judged as the first program's path
   (`sandbox`).
7. **`tccutil` removes a bundle's records, never a path's.** `tccutil reset SystemPolicyAllFiles
   <identifier>` failed with `-10814` for both bundles until LaunchServices knew them, and removed
   the record once `lsregister -f` had registered the bundle (`TCCDEvent: type=Delete`). For a path
   it fails with `-10814` (`reset`, `reset-verify`).
8. **A per-command identity costs milliseconds and no measurable disk.** Over 200 copies: an APFS
   clone of the 1.2 MB Bash took 6.8 ms and no measurable free space; a per-command bundle around a
   clone 9.1 ms and none; a byte copy 10.4 ms and 1.2 MB; an ad-hoc signed bundle 30.9 ms and
   1.8 MB, since signing rewrites the file. A fresh copy's first start, disclaimed, took 84 to 165
   ms while the system's policy daemon assessed it, and 3 to 5 ms after (`cost.jsonl`). Nothing
   needs the owner's key: clones keep the team signature, and only the ad-hoc bundle signs at all.

**Not observed.** An Allow: every record here was a denial, and whether a granted record is kept
and checked as observations 1 to 3 describe is the owner's runbook in the spike's README. The
words of a Documents dialog for a per-command bundle. A launchd-started helper. Apple Events.

## Decision

**Both, as the owner chose on 2026-12-04, pending the owner's runbook: each command runs without
approval from a bundle of its own, named after it, and a doctor probe looks for grants to the
copies.**

1. **A run without approval starts from its command's own bundle.** For each command that runs
   without approval, the runtime keeps `<support>/bash/commands/<command id>.app`: an `Info.plist`
   whose `CFBundleIdentifier` is `dev.overcoil.run.` followed by the command id, whose
   `CFBundleName` and `CFBundleDisplayName` are the command's `name`, and which marks the bundle
   `LSBackgroundOnly`; and `Contents/MacOS/bash`, an APFS clone of `<support>/bash/bash`. The
   runtime writes both before the command's first run without approval, and again before a run
   when the `Info.plist` differs from what it would write or the clone's code directory hash isn't
   the bundled Bash's, renaming each into place. A `bash` block, and an `argv` executable that
   resolves to the bundled Bash, start the clone. When the bundle can't be written, nothing is
   spawned and the run is refused at the admission gate with `not_approved`, as 0025 refuses a
   copy that doesn't match. The clone keeps the bundled Bash's signature, so the record a grant
   leaves requires Overcoil's team and the Bash's identifier and survives updates of the Bash, and
   the runtime signs nothing. `<support>/bash/bash` stays as the source of the clones and is no
   longer started.
2. **The identity follows the command, not its revision.** A grant the person gives to one command
   reaches that command's later revisions, which an agent can write without approval, and no other
   command's. A renamed command keeps its identifier; its bundle's name follows the file.
3. **Overcoil removes a command's records with its bundle.** When a command is archived
   (`decision.archive_command`), and when `uninstall.sh --remove-data` removes the support directory, the
   runtime, or the app's uninstall step, registers each bundle with LaunchServices, calls `tccutil
   reset All` with its identifier, unregisters it and deletes it, so a restored command starts
   with no grant. The shared copy's records are a path's, and only the person removes them, in
   System Settings.
4. **The bundle form degrades to the path form.** If a later macOS stops naming a bundle by an
   unsealed `Info.plist`, the clone's own path is still one per command (observation 1), so a
   grant still reaches only that command, and only the reset of item 3 is lost.
5. **A doctor probe looks for grants.** `doctor.probe` gains `runtime.privacy_grants`. For the
   shared copy and each command's bundle, it starts the program disclaimed, from `/`, with the
   baseline environment, and has it replace itself with a probe program in `Overcoil.app` that asks
   `TCCAccessPreflight` about Full Disk Access, Documents, Desktop, Downloads, removable volumes,
   network volumes, Accessibility, Screen Recording and Input Monitoring. Each answer of `0` is a
   warning naming the program, its command and the service: every run without approval that
   starts from it has that grant, and the person removes it in System Settings. Other answers find
   nothing, and the check never says a run is safe or limited. When `TCCAccessPreflight` can't be
   found, or the probe can't start, the check reports that it can't tell. The probe writes no
   privacy record and raises no dialog (observation 4).
6. **`argv` programs keep their own identity.** A run without approval whose first program is the
   person's own program, `python3` or a tool on `PATH`, is judged as that program, which holds the
   same grants inside and outside Overcoil. Giving those a per-command identity needs a per-command
   first program that replaces itself with the person's, and so rests on `exec` keeping the subject,
   which 0025 declined to rely on.
7. **A sandbox profile is a follow-up spike.** Observation 6 shows that a profile denying the
   protected locations would keep every run without approval from both a dialog and a grant for
   them, enforcing condition 6 of `spec/policy/approval.md` at the file system rather than from
   the invocation. It needs `sandbox_init`, deprecated, in a first program that then replaces
   itself; it changes what such a run can do, a script that reads `~/Documents` failing instead of
   asking; and it adds a confinement mechanism to a product whose rule is not to claim one. A
   separate spike weighs it, and this record decides nothing about it.
8. **Rejected: a separate macOS user or App Sandbox.** A second user needs an administrator to
   create it, its own home, keychain and launchd session, and leaves the run's files owned by
   someone else. App Sandbox needs the first program signed with the entitlement, so not the
   bundled Bash unchanged, and moves `HOME` into a container that breaks the person's scripts.
9. **The spike is kept** until the owner's runbook has run and its results are written here.

## Consequences

- **`ARCHITECTURE.md` §2.5, `spec/policy/approval.md`, `spec/storage/layout.md` and the `protocol` area's
  checks change** with this record: the disclaimed spawn names the command's bundle, the layout
  gains `<support>/bash/commands/` and the uninstall's reset, and `runtime.privacy_grants` joins the
  runtime's checks as a probe. `ARCHITECTURE.md` §11.8 gains the ticket that builds it and the sandbox
  spike.
- **The person's privacy settings gain at most one entry per command** that asks for something,
  named by the command rather than `bash` if the runbook confirms what the dialog shows, and
  removed by Overcoil with the command. Entries for `<support>/bash/bash` that earlier releases
  caused stay until the person removes them; the probe names them.
- **A second private interface carries a check.** `TCCAccessPreflight` could change or go; the
  check then says it can't tell. The engine's macOS integration tests preflight from a disclaimed
  clone, which writes no record, and expect an answer, so a release without the call fails them.
  No test writes a privacy record: the attribution to the bundle, and a granted answer, are the
  owner's walk.
- **The first run of each command pays about 0.1 s** for the system's assessment of a new program,
  and each command adds a directory and an `Info.plist` but no measurable disk for the clone.
- **A grant spreads across an agent's revisions of one command.** The owner chose this over a
  dialog after every edit.
- **Unverified:** an Allow and its check against the stored requirement, the dialog's words for a
  per-command bundle, a preflight's records for a bundle subject, a launchd-started helper, Apple
  Events, and any other macOS release, Intel Mac, second account or virtual machine.
