# 0046 — Keep Overcoil up to date with a built-in updater

**Status:** Proposed
**Date:** 2026-12-16
**Supersedes:** —
**Superseded by:** —

## Context

Overcoil had no update channel. A person updated by running a release's `update.sh` by hand, and
`update.sh` refused while the app was open, which it always is once it is the menu bar's
(`ARCHITECTURE.md` §2.4).

Releases now ship notarized: each `v<version>` is one stapled `Overcoil-<version>.zip` on the
public repository's GitHub release, with `Overcoil-<version>.zip.sha256` beside it, installed with
Homebrew's cask or by downloading it. So an update is a download, not a build.

The live alternatives were:

- **A scheduled command in the person's folder.** Each update would be a run every history lists,
  any agent with that folder could propose edits to it, and it would have the run's Full Disk
  Access.
- **Sparkle.** It brings a framework, its own feed and its own signing key into the bundle.
- **A built-in updater in the runtime.** This is the one chosen.

These are the requirements:

1. **No command.** The updater ships inside the app, is never shown as a command, and its checks
   are no runs: no Commands row, no Recent row, no history entry or problem a client lists. The
   person sees it as the settings file's `auto_update` and as a switch in setup. It can't be
   removed, only turned off.
2. **On by default.** Turning it off narrows and applies on save; turning it on again widens and
   takes Touch ID, like every safety key (decision 0032).
3. **Signed release tags.** Each `v<version>` tag is signed with an SSH key only the owner holds,
   and the updater refuses a tag no trusted key signed. Two keys are trusted: the one that signs,
   and a backup kept offline.
4. **The swap waits** until nothing is running and no Overcoil window is open.
5. **The person hears of an install and of a failure**, not of a check that found nothing.
6. **It ships in 0.9.0, a private release walked on the owner's Mac.** The first public release
   is 0.10.0, the first tag signed with the release key, and the walk ends with 0.9.0 updating
   itself to it.

## Decision

**The setting.** `auto_update` is a safety key: boolean, global, default `true`, strict value
`false` (`spec/storage/settings.json`). Like `connections.install_missing_hosts`, its value in force
is the signed chain's:

- a line saying `false` records a `setting_change` on save, with no presence;
- a line saying `true` over a recorded `false` waits under Needs you for one Touch ID;
- in lockdown, or when the chain can't be read, it reads as `false`.

Setup's switch "Keep Overcoil up to date" starts on. Leaving it on writes nothing and needs no
Touch ID, since on is the default in force. Turning it off writes `auto_update: false` through
`settings.set`.

**The timer is the runtime's own**, a task beside the scheduler and apart from it
(`spec/scheduling/auto-update.md`).

- A check is due every day at 03:00 in the Mac's time zone.
- One missed runs once within 20 hours, and is skipped after that.
- The person can have it check now with `Overcoil --check-for-update`, which sends
  `decision.check_for_update` on the approval endpoint. It moves no cursor and is refused while
  the setting reads `false`; no client and no `doctor` report starts a check.
- The cursor and the last outcome live in `<support>/updater.json`, never in the store, so a
  check has no run record, occurrence, problem row or history entry, and no operation a client
  calls lists it.

**A check is a hidden job.**

- It takes one place of the running cap, `runs.at_the_same_time`, while it runs.
- It starts nothing while the runtime drains, is in lockdown or reads `auto_update` as anything
  but `true`; a drain or the runtime's stop ends it.
- It runs `/bin/bash` with the bundle's sealed `Contents/Resources/update/auto-update.sh`, its
  responsibility disclaimed (decision 0029), so nothing it fetches gets Overcoil's Full Disk
  Access.
- The runtime starts it only from `~/Applications/Overcoil.app` or `/Applications/Overcoil.app`
  (decision 0035), the latter where Homebrew's cask installs it.

**What a check does** (`scripts/auto-update.sh`). Each outcome is a code from a closed set, written
as JSON to a file the runtime names.

1. It asks the public repository's tags with `git ls-remote`, which needs no token, and ends
   quietly unless a `v<x.y.z>` is newer than the installed bundle and isn't the version whose
   install last rolled back.
2. It fetches that tag's object alone, with `--depth=1 --filter=tree:0`, into a bare repository
   at `~/Library/Caches/Overcoil/tags.git`. It verifies the tag with `git verify-tag` against the
   allowed signers the bundle carries, `Contents/Resources/update/release-signers`, which names
   every trusted key, and checks that the tag object names itself. So a signed tag of an older
   version, put up under a newer name, is refused. The tag's own message carries the trailers `Overcoil-Release: <version>` and
   `Overcoil-Zip-SHA256: <hash>`, and a tag without a well-formed zip trailer is refused.
3. It downloads `Overcoil-<version>.zip` and its `.sha256` from the tag's GitHub release over
   HTTPS, checks the zip against both the checksum file and the hash the signed tag names, and
   unpacks it with `ditto -x -k`. The bundle must name the tag's version.
4. It leaves the bundle at `~/Library/Caches/Overcoil/staged/<version>/Overcoil.app`.

**Verification.** A staged bundle counts only once one function accepts it: the function checks
its signature against the installed app's own team and designated requirement, and assesses its
notarization with Gatekeeper. The runtime calls it after a check, and the app calls it again just
before the swap, since the staged folder is the person's to write. Until that function is in the
build, a stand-in refuses every bundle, so nothing installs unverified. The runtime also refuses a
release that isn't later than its own version.

**The app swaps.** `update.status`, on the approval endpoint only, tells the app what was staged
and the last failure. The app starts the swap when all of these hold:

- a release is staged and the setting is on;
- the runtime reports nothing running, serving, queued or waiting for the person;
- no Overcoil window is open.

It then starts the staged bundle's sealed `update.sh`, disclaimed, and quits. `update.sh` gains
`--source`, `--after-app-quits <pid>`, `--newer-only`, `--reopen-app` and `--outcome <file>`. When
its drain finds runs still running, it sends `decision.undrain` through `--undrain`, so an update
that loses that race never leaves Overcoil taking no runs. The runtime that starts next reads the
outcome file, `~/Library/Caches/Overcoil/updates/install.json`:

- an install posts "Overcoil <version> is installed";
- a rollback becomes the updater's failure, and that version is skipped until a newer one is
  tagged.

**What the person sees.**

- Nothing for a check that found nothing.
- After an install, the notification.
- After a failure, one Needs you row saying what to do. The next day's check tries again, and a
  check that succeeds, or turning the setting off, clears it.
- The runtime log records each check's outcome, and `doctor`'s `runtime.auto_update` reports the
  value in force, the last check, its outcome and the next due instant.

## Consequences

- **What the checks prove.** The release key's signature proves the key's holder published the
  tag, so a push to the public repository by anyone without the key installs nothing. The hash
  in the signed tag proves the zip is the one the key's holder published. The verification
  proves the bundle is signed by Overcoil's own team and notarized.
  - None of them proves the code is correct or safe.
  - Whoever holds both the release key and the signing identity can make every updating Mac
    install anything.
  - The zip's hash in the signed tag binds the download to the tag, so a release asset swapped on
    GitHub installs nothing; the checksum file beside it adds no trust of its own.
- **Turning it on is the person's decision once.** No release is approved one by one. Approval of
  commands is untouched: the updater runs nothing from the catalogue and grants nothing.
- **Two release keys.** `release-signers` names two keys, both trusted: the one the publishing
  script signs with, and a backup kept offline. Losing one strands no installed copy. Rotating a
  key means shipping a release, signed by a key still trusted, whose list drops the old key and
  names the new one. Only when both keys are lost does a person update once by hand.
- **Homebrew.** An update that replaces a cask's app leaves Homebrew's record at the version it
  installed. The cask declares `auto_updates true`, so `brew upgrade` leaves the app alone unless
  run with `--greedy` or `--greedy-auto-updates`.
- **Folder permissions.** The swap renames bundles in the folder that holds the app, so in
  `/Applications` it needs a user who may write there, as an administrator may; otherwise the
  update ends `install_failed` and says so.
- **A check costs** one download of the release and one place of the running cap for its length.
- **Nothing an updater check does reaches a client.** It is no run, so a command's
  `already_running`, history, retention and the problem log are untouched, and the caller and
  admission gates have nothing to say about it.
- **Required changes.**
  - `ARCHITECTURE.md` §1.4, §2.4 and §9.1.
  - The settings catalogue's key and its `fixed` entries `update.channel`,
    `update.refuse_while_open` and `update.check_time`.
  - `spec/scheduling/auto-update.md` and `spec/storage/layout.md`.
  - `spec/policy/decisions.md` (`decision.undrain`, `decision.check_for_update`, `update.status`).
  - `spec/protocol/operations.md` (`runtime.auto_update`) and `operations.schema.json`.
  - `spec/storage/runtime-log.md` and `spec/design/core-screens.md`.
