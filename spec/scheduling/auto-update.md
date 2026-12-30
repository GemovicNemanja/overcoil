# The updater

The runtime keeps Overcoil up to date on its own timer, apart from every schedule
([decision 0046](../decisions/0046-keep-overcoil-up-to-date-with-a-built-in-updater.md)). This
document states when it checks, what a check does, what it leaves for the app, and what a person
and a client can see of it. A check is no run: nothing here creates a run, an occurrence, a problem
or a history entry, and no gate applies to it.

## The setting

The updater works only while the settings file's `auto_update` in force is `true`
([settings.json](../storage/settings.json)). The value is the signed chain's
([settings-file.md](../storage/settings-file.md#safety-values-the-file-asks-the-chain-decides)): its
default, `true`, until a `setting_change` records another. In lockdown, or when the chain can't be
read, it reads as `false`. The runtime reads it at each evaluation below and when a check would
start. A check under way when the value turns `false` goes on to its end, and what it stages is
left for the app, which installs it only while the value is `true`.

## When it checks

- **Due instants.** One a day, at 03:00 in the time zone the Mac is set to, resolved by the time
  rules of [occurrences.md](occurrences.md#time-rules): a 03:00 that daylight saving time skips is
  that day's first instant after the gap, and one it repeats is its first.
- **The cursor.** The runtime keeps the latest due instant it settled in `<support>/updater.json`
  ([layout.md](../storage/layout.md)). A missing or unreadable file is a cursor at the start of the
  runtime's first evaluation, so a new installation checks first at the next 03:00.
- **Evaluation.** 5 minutes after the start, then at most every 5 minutes, and whenever the
  settings file is read or a decision is made, the runtime takes the latest due instant at or before now. When it is after the cursor:
  - it is checked now when it is at most 20 hours late;
  - otherwise it is settled without a check.

  Either way the cursor moves to it, so missed days make at most one check, and a Mac asleep at
  03:00 checks once within the day. The cursor moves only while the setting is `true`, the runtime
  doesn't drain and the chain verified.
- **One at a time.** A check never starts while another runs.
- **A check the person asks for.** `Overcoil --check-for-update` sends
  [`decision.check_for_update`](../policy/decisions.md#decisioncheck_for_update), which has a
  check start at the next evaluation, which it brings forward, whatever the cursor says. The
  cursor stays where it was, so the next 03:00 still checks. It is refused while the setting reads
  `false`, the runtime runs from no installed copy or drains, and while a check is under way or
  already asked for. No client and no `doctor` report starts one.
- **When the app opens.** Each launch of the app, at login too, sends
  `decision.check_for_update` once with `opened`, never on a refresh or a menu's opening. It starts
  a check as the person's does, refused for the same reasons, and moves no cursor. It is also
  refused while the failure kept is an install's, `install_failed` or `install_rolled_back`, which
  a check would clear before the person reads it, and within the minimum gap below. The app shows
  nothing of the answer; what the check finds reaches it through `update.status`, and a release it
  stages installs as any check's does ([the swap](#the-swap)).
- **At the runtime's start.** While the failure kept is a check's, any but `install_failed` and
  `install_rolled_back`, the first evaluation after the start at which the setting is `true` and
  the runtime doesn't drain starts a check, without waiting for 03:00, unless the minimum gap
  holds. It moves no cursor.
- **The minimum gap.** 10 minutes. A check the app's opening asks for, or the runtime's start,
  doesn't start less than 10 minutes after the last check ended, as `last_check` records it, or
  after a check this runtime started began, so an app or a runtime started again and again asks
  the repository at most once in 10 minutes. An instant after the clock's now, as after the clock
  was set back, holds nothing. The daily check and the person's own aren't held by it.

## A check

- **Its place.** A check takes one place of the running cap, `runs.at_the_same_time`, before it
  starts, and waits for one behind the runs that hold them all, like a queued run; it holds the place
  until its process group ends. It takes no place in the queue and is never refused with
  `queue_full`.
- **What it starts.** `/bin/bash` with `Contents/Resources/update/auto-update.sh` from the installed
  bundle the runtime runs from, and its arguments: the installed bundle, the staged folder, the
  bare repository the tags are fetched into, the allowed signers file
  `Contents/Resources/update/release-signers`, and the file its outcome goes to. The runtime starts it only when it runs from an installed copy,
  `~/Applications/Overcoil.app` or `/Applications/Overcoil.app`, compared as written; from anywhere
  else the updater does nothing and `doctor` says why.
- **How.** As the leader of a new session, with its responsibility disclaimed
  ([decision 0029](../decisions/0029-start-the-programs-overcoil-runs-for-itself-disclaimed.md)), so
  Overcoil's Full Disk Access reaches none of what it fetches; with standard input the null device
  and both output streams discarded; in `HOME`; and with `HOME`, `USER`, `LOGNAME`
  and `LANG` as [baseline.md](../environment/baseline.md#the-baseline-variables) gives them, `PATH`
  `/usr/bin:/bin:/usr/sbin:/sbin`, and `TMPDIR` the folder `~/Library/Caches/Overcoil/tmp/`, emptied
  and made `0700` before each check, and nothing else. Where the disclaim call is missing, no check starts, and the updater's failure
  is `not_started`.
- **Its bound.** 3,600 seconds from its start. Past it, the runtime stops the group as a timeout stops
  a run's ([baseline.md](../environment/baseline.md#stopping-a-run)), and the outcome is `timed_out`.
- **Stopping.** A drain, and the runtime's stop, stop the group as a cancellation stops a run's.
  The outcome is not recorded, and the cursor stays where the check found it, so the next runtime
  checks again within the 20 hours.
- **Its outcome.** The script writes one JSON object to the outcome file before it ends:
  `{"outcome": <code>, "version": <x.y.z or null>}`. The code is one of
  those below. A missing, unreadable or malformed outcome, or one with another code, is
  `script_failed`.

| Outcome | Means | The app |
|---|---|---|
| `up_to_date` | No newer signed release | Shows nothing |
| `staged` | The release `version` is downloaded, checked and unpacked in the staged folder | Installs it once verified ([below](#the-swap)) |
| `disk_full` | Less free space than a download needs | A Needs you row |
| `network_unreachable` | The repository didn't answer | A Needs you row |
| `release_key_missing` | The bundle carries no release key, so no tag can be trusted | A Needs you row |
| `tag_not_signed` | The newest tag isn't an annotated tag a key in the bundle's `release-signers` signed | A Needs you row |
| `tag_inconsistent` | The tag object names another tag, or the downloaded bundle another version | A Needs you row |
| `tag_missing_hash` | The signed tag names no hash for the zip, or one that isn't 64 lowercase hexadecimal digits | A Needs you row |
| `download_failed` | The release's zip or its checksum couldn't be downloaded | A Needs you row |
| `hash_mismatch` | The zip doesn't match its checksum or the hash its signed tag names | A Needs you row |
| `stage_failed` | The zip couldn't be unpacked into a bundle in the staged folder | A Needs you row |

The runtime adds `timed_out`, `script_failed` and `not_started` for a check, `verification_failed`
for a staged release the verifier refuses ([below](#verification)), and `install_failed` and
`install_rolled_back` for a swap ([below](#after-the-swap)).

## What a release must be

A check stages a release only when its tag `v<x.y.z>` is newer than the installed bundle's
`CFBundleShortVersionString`, isn't the version the last install rolled back, and:

1. its tag object, fetched with its commit and no tree into the bare repository
   `~/Library/Caches/Overcoil/tags.git`, is an annotated tag that `git verify-tag`, with
   `gpg.ssh.allowedSignersFile` set to the bundle's `release-signers`, accepts: a signature by any
   key the file names;
2. that object's own `tag` line names `v<x.y.z>`, so a signed tag of another version under this
   name is refused;
3. the tag's own message, never its commit's, is "Overcoil <x.y.z>", a blank line, then the
   trailers `Overcoil-Release: <x.y.z>` and `Overcoil-Zip-SHA256: <hash>`, the hash 64 lowercase
   hexadecimal digits and given once; a tag whose release trailer names another version is
   `tag_inconsistent`, and one without a zip trailer, or with a malformed one, is
   `tag_missing_hash`;
4. `Overcoil-<x.y.z>.zip` and `Overcoil-<x.y.z>.zip.sha256`, downloaded over HTTPS from
   `https://github.com/GemovicNemanja/overcoil/releases/download/v<x.y.z>/`, agree with each other
   and with the tag: the zip's SHA-256 is the first word of the checksum file and the hash the
   signed tag names, which binds the download to the tag;
5. `ditto -x -k` unpacks the zip into one `Overcoil.app` whose `CFBundleShortVersionString` is
   `x.y.z`.

Tags of another form are ignored. The script that publishes a release makes signed tags of this form.

## Verification

A staged bundle counts only once the release verifier accepts it: one function that checks its
signature against the installed app's own team and designated requirement and assesses its
notarization with Gatekeeper, `verify_release_bundle` of the installed bundle's own sealed
`Contents/Resources/update/bundle-checks.sh`, never a copy the staged bundle brought
([decision 0047](../decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md), point 5). The runtime calls it when a check ends `staged`; a refusal removes the
staged folder and is the outcome `verification_failed`. The runtime also removes a staged release
that isn't later than its own version, and the outcome is then `up_to_date`. The app calls the same
verifier again just before the swap, since the staged folder is the person's to write. A build that
carries no verifier, as on a platform without the check, refuses every bundle, so nothing installs
unverified.

## The swap

`update.status` ([decisions.md](../policy/decisions.md#updatestatus)) reports a staged release to the
app. The app installs it when all of these hold:

- `auto_update` in force is `true`;
- `runtime.status` reports no run running, serving or queued, and nothing waits for the person;
- no Overcoil window is open.

It first has the release verifier judge the staged bundle again. Then it starts the staged bundle's `Contents/Resources/update/update.sh` with
`--source`, `--app`, `--after-app-quits`, `--newer-only`, `--reopen-app` and `--outcome`, disclaimed
and in its own session, and quits. `update.sh` drains, swaps and starts the new runtime as it does
when a person runs it.

Once the new bundle is in place, `update.sh` registers it and its runtime helper with Launch Services
before it starts the new runtime, so the helper doesn't start while macOS's record of the app still
describes the version before. A rollback does the same for the previous bundle, before its runtime
starts. The registration is bounded, and one that fails or doesn't finish is said and stops nothing.

Once the new bundle's registration succeeds, `update.sh` restarts macOS's notification service, so
notifications take the icon the new version carries. It does so before the new runtime starts and
never after one has: a helper that connected to the service before the restart can't post until it
starts again. So it also waits for the service that ran before to end, and not for the new one, which
macOS starts when it is next needed. The restart and the wait are bounded, and one that fails or
doesn't finish is said and stops nothing.
A rollback restarts nothing again.

When its drain finds runs still running, it sends `decision.undrain` and stops
with nothing changed.

When the verifier refuses the staged bundle again or the script doesn't start, the app stays open,
logs that the staged update didn't start, and shows the release in Needs you as the failure
`install_failed` until it opens again, which is when it next tries; the later of that failure and
the one `update.status` reports is the one shown.

## After the swap

`update.sh --outcome` writes `~/Library/Caches/Overcoil/updates/install.json`:
`{"outcome": "installed" | "rolled_back" | "not_updated", "from": <version>, "to": <version>}`. At its
start, the runtime reads and removes it:

- **`installed`** with `to` equal to its own version: it posts "Overcoil <to> is installed", clears
  the updater's failure and removes `~/Library/Caches/Overcoil/staged/<to>`;
- **`rolled_back`**: the failure is `install_rolled_back`, and the version is skipped until a newer
  one is tagged;
- **`not_updated`**: the failure is `install_failed`; the staged release stays, and the app tries
  again once nothing is running.

## What can be seen of it

- **No client lists it.** No operation on the protocol endpoint reports a check, its outcome or a
  staged release, except `doctor` and `log.read` below.
- **The app** reads `update.status` on the approval endpoint: the setting in force, the staged release,
  the last check and the updater's failure, which it shows as one Needs you row until the person
  dismisses it with its page's Done, a later check ends `up_to_date` or `staged`, an install
  succeeds, or the setting reads `false`. A dismissed failure stays dismissed until a later check
  ends in a failure again ([core-screens.md](../design/core-screens.md#updates)).
- **`doctor`**'s passive check `runtime.auto_update` ([operations.md](../protocol/operations.md#diagnostics-and-events)).
- **The runtime log**'s `update_checked`, `update_installed` and `update_rolled_back`
  ([runtime-log.md](../storage/runtime-log.md)).
