# Layout

Everything Overcoil keeps lives under one directory, in the keychain, in the account's log folder, or in the person's own folders. This document names every path and says who writes it. `<support>` is Overcoil's application-support directory, resolved as the `protocol` area's [transport.md](../protocol/transport.md#endpoints) defines: never from `HOME` or any other environment variable.

## Under the application-support directory

| Path | Holds | Written by | Owner |
|---|---|---|---|
| `<support>/store/overcoil.db` | The SQLite store, with its `-wal` and `-shm` siblings while the runtime is open | The runtime | This area |
| `<support>/store/backups/` | Pre-migration copies of the store ([migrations.md](migrations.md#backups)) | The runtime | This area |
| `<support>/run/` | The singleton lock and both endpoint sockets | The runtime | `protocol` ([transport.md](../protocol/transport.md#endpoints)) |
| `<support>/runs/<run id>/` | A run's result file, artifact directory and, for verification and verifier runs, its state and verifier inputs | The runtime creates it; the command writes inside it | `results` ([run-directories.md](../results/run-directories.md)) |
| `<support>/flows/<run id>` | A flow run's scratch folder, shared by its steps and removed when the flow ends | The runtime creates and removes it; the flow's steps write inside it | `results` ([run-directories.md](../results/run-directories.md#a-flows-scratch-folder)) |
| `<support>/state/<command id>` | A command's routine state, and `<command id>.backup` after a reset | The runtime creates it; the command writes inside it | `results` ([run-directories.md](../results/run-directories.md#routine-state)) |
| `<support>/clients/<name>.json` | A client's credential file | The client, and the app for the Raycast and agent host connections it begins; never the runtime | `protocol` ([principals.md](../protocol/principals.md#credential-file)) |
| `<support>/fixes/<run id>.json` | A failed run's repair package, written for Fix with, mode `0600` in a `0700` directory, removed when retention removes the run's payloads or a repair package of the run ([fix-handoff.md](../policy/fix-handoff.md#what-is-handed-over)) | The runtime | `policy` ([decisions.md](../policy/decisions.md#decisionwrite_repair_file)) |
| `<support>/bash/bash` | A copy of the bundled Bash's executable, which each command's bundle below is made from; written beside it and renamed into place at startup when it is absent or its bytes differ from the bundle's, without extended attributes ([decision 0025](../decisions/0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md), [decision 0028](../decisions/0028-give-each-command-its-own-privacy-identity.md)) | The runtime | `policy` ([approval.md](../policy/approval.md#commands-that-need-no-approval)) |
| `<support>/bash/commands/<command id>.app` | A command's own bundle for its runs without approval: `Contents/Info.plist`, whose `CFBundleIdentifier` is `dev.overcoil.run.` followed by the command id and whose `CFBundleName` and `CFBundleDisplayName` are the command's `name`, with `LSBackgroundOnly` true, `Contents/MacOS/bash`, a copy of `<support>/bash/bash`, and `Contents/_CodeSignature`, the whole signed ad hoc under that identifier, about 1.2 MB each; made under `.signing` and renamed into place before a run without approval when absent or different, and never while the runtime can't sign one ([decision 0065](../decisions/0065-sign-each-commands-bundle-ad-hoc.md)), and removed, with the privacy records macOS keeps for its identifier, when the command is archived ([decision 0028](../decisions/0028-give-each-command-its-own-privacy-identity.md)) | The runtime | `policy` ([approval.md](../policy/approval.md#commands-that-need-no-approval)) |
| `<support>/bash/commands/.signing/` | A command's bundle while it is made and signed, and once in a runtime's life a trial bundle that shows one can be; nothing starts from it. It is removed when the signing ends, and one a stopped runtime left is removed by the next signing | The runtime | `policy` ([approval.md](../policy/approval.md#commands-that-need-no-approval)) |
| `<support>/bash/commands/.removing/<command id>.app` | An archived command's bundle while the privacy records macOS keeps for it are removed: the archive moves the bundle here first, so no run starts from it, and deletes it once its records are removed. One whose records couldn't be removed stays, and before the command's next run without approval the runtime tries again; while they stay, that run is refused at the admission gate with `not_approved`, since a new bundle would carry the same identifier and so the same grants | The runtime | `policy` ([approval.md](../policy/approval.md#commands-that-need-no-approval)) |
| `<support>/logs/runtime.log` | The runtime log, with its older files beside it, of a runtime serving a support directory other than the account's own ([runtime-log.md](runtime-log.md#where-it-is)) | The runtime | This area |
| `<support>/exports/raycast/` | The Raycast shims `export.raycast` writes, which the person adds to Raycast as a script directory and which the runtime creates at each start when it is absent ([raycast.md](../export/raycast.md#where-raycast-finds-the-shims)) | The runtime; the person may edit or add files, which an export never overwrites | `export` ([manifest.md](../export/manifest.md)) |
| `<support>/updater.json` | The updater's cursor, the latest due instant it settled, its last check's outcome, its failure and the version an install rolled back ([auto-update.md](../scheduling/auto-update.md#when-it-checks)), mode `0600`, written beside it and renamed into place | The runtime | `scheduling` ([auto-update.md](../scheduling/auto-update.md)) |

- **Modes.** The runtime creates `<support>`, `<support>/store`, `<support>/store/backups`, `<support>/exports`, `<support>/exports/raycast`, `<support>/bash`, `<support>/bash/commands`, `<support>/bash/commands/.removing`, `<support>/bash/commands/.signing`, `<support>/fixes` and `<support>/logs` with mode `0700`, the database file and every backup with mode `0600`, and `<support>/bash/bash` and each bundle's `Contents/MacOS/bash` with mode `0755`. The other directories keep the modes their owners set.
- **The store directory is checked before the store is opened.** `<support>/store` must be a directory, not a symbolic link, owned by the runtime's user, and the database file, when present, must be a regular file owned by the runtime's user with no permission granted to group or others. Otherwise the store is refused with `store_untrusted` ([refusals.json](refusals.json)), and the runtime changes nothing at the path.
- **Never synced.** The store is written by one runtime for one user on one Mac. It is never copied to another Mac while in use and never placed in a synced folder: a second writer, or a stale copy syncing back, would roll the chain behind the keychain head and end in lockdown ([migrations.md](migrations.md#restoring-a-backup)).

## In the account's log folder

| Path | Holds | Written by | Owner |
|---|---|---|---|
| `~/Library/Logs/Overcoil/runtime.log`, with `runtime.log.1` and the older files beside it | The runtime log of the runtime serving the account's own support directory, `0600` in a `0700` folder, size-capped and rotated ([runtime-log.md](runtime-log.md)) | The runtime | This area |

## In the account's caches folder

Everything here can be made again, so the updater keeps it in `~/Library/Caches/Overcoil`, where `~` is resolved as `<support>` is, and out of `<support>`, which the store's checks guard ([auto-update.md](../scheduling/auto-update.md)).

| Path | Holds | Written by | Owner |
|---|---|---|---|
| `~/Library/Caches/Overcoil/tags.git/` | A bare repository holding the release tags a check fetched, each with its commit and no tree | The updater's check, `Contents/Resources/update/auto-update.sh`, and nothing else | `scheduling` ([auto-update.md](../scheduling/auto-update.md#what-a-release-must-be)) |
| `~/Library/Caches/Overcoil/staged/<version>/` | A downloaded release waiting for the app to install it: the `Overcoil.app` its zip holds | The updater's check; the runtime removes it once that version is installed | `scheduling` |
| `~/Library/Caches/Overcoil/tmp/` | The `TMPDIR` of the updater's check, where it downloads a release's zip and checksum, emptied and made `0700` before each one | The runtime creates it; the check writes inside it | `scheduling` ([auto-update.md](../scheduling/auto-update.md#a-check)) |
| `~/Library/Caches/Overcoil/updates/install.json` | The outcome of the last update the app started | `update.sh --outcome`; the runtime reads and removes it at its start | `scheduling` ([auto-update.md](../scheduling/auto-update.md#after-the-swap)) |

Uninstalling with `--remove-data` removes the folder with the rest of Overcoil's caches.

## The run directory over a run's life

The `results` area fixes what a run directory holds. This area fixes when it exists.

1. **Created after the dispatch commit and before the spawn**, with `artifacts` inside it; for a run whose command declares a `json` parameter, `inputs`; and for a verification or verifier run, `state` and `verify` ([transactions.md](transactions.md#dispatch)). A run that never reaches the dispatch boundary has no directory, and neither does a flow's run, which spawns nothing.
2. **Trimmed at the finish transaction.** Once the result file has been read and the artifacts admitted, and the finish transaction has committed, the runtime removes everything in the directory except `artifacts`, and every entry of `artifacts` it did not admit. The result file on disk is the command's unredacted bytes; the redacted, normalized copy in the store is the one every surface reads, so the file has no reason to stay. A run that kept no artifact, a run of a command that keeps metadata only among them, loses the whole directory instead.
3. **Removed when its last artifact is removed**, by the retention job or by the person, and at once when the run's command keeps metadata only ([retention.md](retention.md)).
4. **Reconciled at startup.** A directory under `<support>/runs` whose run the store does not know, or whose run's artifacts are all recorded as removed, which includes a run that admitted none, is deleted. An `artifacts` that is not a real directory is removed as a link or file. A file under `artifacts` with no row for it, or whose row records it removed, is deleted; a row whose file is gone is marked removed with reason `missing`. A directory that is kept is trimmed to `artifacts`, as step 2 would have left it. The store is the authority and the file system is brought to match it, never the other way round.

Cleanup touches only these directories and the scratch folders under `<support>/flows`, whose removal the `results` area states. It never follows a path a command supplied, a deliverable path, a symbolic link or a registered output folder (`ARCHITECTURE.md` §7.2).

## The keychain

The login keychain holds exactly the items `ARCHITECTURE.md` §8.3 lists, and the store holds only names or references to runtime items.

| Item | Content | Stated by |
|---|---|---|
| The chain key | 256 bits, generated on first run | [chain.md](../policy/chain.md#key-and-head) |
| The chain head | The current chain's latest sequence number and record hash | [chain.md](../policy/chain.md#key-and-head), shape `head` in [record.schema.json](../policy/record.schema.json) |
| One item per secret slot | The slot's value | `ARCHITECTURE.md` §8.4; the slot's name is a row in `secret_slots` |

- **Runtime items** are created by the signed runtime through the keychain API, never by another process or tool, so each item's partition list is Overcoil's team from the start ([`decisions/0003`](../decisions/0003-pin-the-designated-requirement-to-the-team.md)).
- **Replacement of unreadable runtime items.**
  An ordinary item the runtime writes or deletes and can't read, such as one a build under another designated requirement created, is deleted by reference without being read, and a write creates the new one in its place, so recovery's new chain key replaces a key nothing can read ([chain.md](../policy/chain.md#recovery)). A keychain that refuses the deletion, as a locked one does, keeps the item, and the write fails ([decision 0047](../decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md)).
- **Not carried over to a Developer ID build.** An item's access list names the designated requirement of the build that created it, and the keychain changes an access list only after asking for the keychain's password, even with interaction disallowed, so Overcoil never rewrites one. An installation that moves from a build whose requirement accepts only the development intermediate, as every build before [decision 0047](../decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md) carries, to a Developer ID build starts once in lockdown with `key_unreadable`: the person recovers with a new key, which takes the place of the items nothing can read ([chain.md](../policy/chain.md#recovery)), saves every secret slot again, and grants Full Disk Access again, which macOS holds to the same requirement.
- **Read non-interactively on every dispatch path** ([gates.md](../policy/gates.md#keychain-reads-on-a-dispatch-path)). A read that would prompt is a failure.
- **Reached through one adapter.** The store uses the platform keychain adapter. Portable code builds and tests on Linux against a fake (`ENGINEERING.md` §4). The uninstall’s deletion pass, below, goes through that adapter by reference without reading contents; when an earlier uninstall already removed the app, `scripts/uninstall.sh --remove-data` deletes the items with the `security` tool instead, again without reading one ([decision 0040](../decisions/0040-refuse-an-uninstall-before-it-changes-anything-and-remove-kept-data-without-the-app.md)).
- **Not backed up by Overcoil.** A backup of the store carries no keychain item, which is why a restored store cannot bring back a key or move the head ([migrations.md](migrations.md#restoring-a-backup)).

## Installing

Overcoil is installed by a Homebrew cask, which puts `Overcoil.app` in `/Applications`, by a download of the release's archive, which the person moves to `/Applications` or `~/Applications`, or by a release folder's `scripts/install.sh`, which copies it to `/Applications` when the person can write to it, as the move below does, and otherwise to `~/Applications`, unless `--to` names the other ([decision 0047](../decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md), [decision 0051](../decisions/0051-keep-one-installed-copy-and-hand-a-second-over.md)). Only a copy at one of those two places is installed ([decision 0035](../decisions/0035-touch-the-background-item-only-from-the-installed-copy.md)), and the script refuses while either already holds one. The script checks the bundle before copying it, and accepts one carrying the download quarantine attribute only when Gatekeeper accepts it; a cask or a download leaves that check to Gatekeeper at the first launch. What the script adds beside the bundle, every launch of an installed copy makes sure of, so the three ways end the same:

| What | `install.sh` | Every launch of an installed copy |
|---|---|---|
| `~/.local/bin/overcoil`, a link to the installed copy's `Contents/Helpers/overcoil`, which the Raycast shims and the Stream Deck plugin start | Made, with `~/.local/bin`; the script refuses when anything is at the path | Made, with `~/.local/bin`, when nothing is at the path; remade when it is a link into the other installed location and that location holds no command-line tool; anything else is left |
| The installed bundle and its runtime helper registered with Launch Services, which the Dock, Finder and notifications take their icon from | `lsregister -f`, bounded | The same, bounded |
| The runtime's background item | Left to the first launch | Registered when the runtime doesn't answer and the item isn't registered ([decision 0004](../decisions/0004-register-the-helper-with-smappservice.md)) |
| The app's own login item | Left to the first launch | Registered while `menu_bar.open_at_login` is true ([decision 0015](../decisions/0015-host-the-menu-bar-extra-in-the-app-as-a-login-item.md)) |

The launch's steps run off the main thread, show nothing and write one line each to standard error; one that fails is said there and stops nothing. A copy anywhere else does none of them, and neither does a second copy, below.

### One installed copy

The account has one background item, one login item for the app, one `~/.local/bin/overcoil` link and one bundle identifier, and the item follows whichever copy last read it ([decision 0035](../decisions/0035-touch-the-background-item-only-from-the-installed-copy.md)). So when `/Applications/Overcoil.app` and `~/Applications/Overcoil.app` both hold the app, as when a cask installs beside an earlier `install.sh`, only one of them is the installed copy ([decision 0051](../decisions/0051-keep-one-installed-copy-and-hand-a-second-over.md)), decided in this order:

1. the copy the runtime runs from, when a process runs the runtime helper inside exactly one of them;
2. otherwise the later version, by `CFBundleShortVersionString` and then `CFBundleVersion`;
3. otherwise the copy in `/Applications`.

The other is a second copy, and it never acts on what the installed copy holds:

- **A launch hands over.** Before anything else, a copy in one Applications folder looks at the other. While the copy there is open or is the installed copy, this one starts a shell that waits for this process to end, at most 30 seconds, and runs `open` on that copy, writes one line and quits: it opens no window, connects to no runtime, and reads, registers and unregisters neither item, makes no link and registers nothing with Launch Services. `open` on a copy that is open brings it forward, and a copy that isn't opens and judges again, so the two never run at once and never give way to each other.
- **Its uninstall leaves the items.** `--unregister-background` from a second copy drains nothing, unregisters neither item, says the installed copy keeps them and succeeds, so removing a second copy by `uninstall.sh` or a cask removes only its bundle and its link. With `--remove-keychain-items` it removes nothing and fails, since the installed copy's runtime uses the keychain items.
- **Its claim refuses**, as from a copy elsewhere, with nothing read.
- **The scripts don't guess.** Without `--app`, `update.sh` updates the copy in whichever folder holds one, and `uninstall.sh` run from a release folder removes it; with a copy in each, both refuse, naming the two, and `--app` names the one. `uninstall.sh --remove-data` is refused while the other folder still holds a copy.

### Moving a copy into Applications

A copy opened from anywhere else, such as `~/Downloads/Overcoil.app` unpacked from the release's archive, offers once a launch to move itself ([core-screens.md](../design/core-screens.md#moving-to-applications), [decision 0048](../decisions/0048-offer-to-move-a-copy-into-applications.md)). A copy in one of the repository's build folders never does, so `make app-signed`'s bundle opens beside the installed release without asking: `apps/macos/build/Overcoil.app` and `dist/<folder>/Overcoil.app`, judged by the path's last components as written. A copy macOS's App Translocation runs from a random read-only folder is judged by the folder the person opened it from, and is never installed, wherever that is. The move:

- **Goes where the installed copy is.** An Overcoil already at `/Applications/Overcoil.app` or `~/Applications/Overcoil.app` is the one replaced or given way to, so the Mac never holds two. Without one, `/Applications` when the person can write to it, and otherwise `~/Applications`, made when missing.
- **Never replaces a newer copy.** One with a higher `CFBundleShortVersionString`, or the same and a higher `CFBundleVersion`, opens instead, and the moving copy stays where it is. An older one, or the same version, is replaced, the person's Move to Applications being the answer, and goes to the Trash. An installed copy that is open is left alone, and the question asks the person to quit it.
- **Copies with `ditto`** beside the destination under a hidden name, keeping the signature and the extended attributes, and renames the copy into place, so the destination never holds half a bundle. A failed step changes nothing else and puts back a copy it set aside.
- **Takes the quarantine attribute off only when Gatekeeper accepts the copy.** A copy made by anything but the Finder keeps the download quarantine attribute, and App Translocation would run it from a random folder again. `spctl --assess --type execute` judges the copy itself; when it accepts it, `xattr -d -r com.apple.quarantine` takes the attribute off, and otherwise the attribute stays and macOS decides at its first open, as it did for the download. A translocated copy opened from where it is installed is not copied: only its attribute comes off this way.
- **Opens the moved copy once the moving one has quit.** A shell started for it waits for the app's process to end, at most 30 seconds, and runs `open` on the copy, so the two never run at once; the folder the person opened goes to the Trash, and the app quits. The moved copy, being installed, makes sure of the table above at its own first launch.

## Uninstalling

`scripts/uninstall.sh` removes Overcoil from the account. The app's own executable first drains the runtime and waits for its running runs within the bound, then unregisters the app's own login item when the person turned on the menu bar extra ([decision 0015](../decisions/0015-host-the-menu-bar-extra-in-the-app-as-a-login-item.md)) and then the runtime's background item ([decision 0004](../decisions/0004-register-the-helper-with-smappservice.md), [decision 0040](../decisions/0040-refuse-an-uninstall-before-it-changes-anything-and-remove-kept-data-without-the-app.md)), so an uninstall refused for runs still running unregisters neither; nothing is removed unless the step succeeds. Then the command-line link and the app go.

Every bundle carries the script as `Contents/Resources/uninstall.sh`, sealed by its signature, so a copy installed by the cask or a download uninstalls with `/Applications/Overcoil.app/Contents/Resources/uninstall.sh`, and with `--remove-data` its data goes too. Run from inside an installed copy, it removes that copy; run from anywhere else, such as a release folder, it removes the copy in `~/Applications` or `/Applications`, refusing when both hold one; `--app` names another installed copy either way. The script runs as one function it reads whole before it starts, so removing the bundle it sits in removes nothing it still has to read.

| What | By default | With `--remove-data` |
|---|---|---|
| The installed `Overcoil.app` and the `~/.local/bin/overcoil` link that points into it | Removed | Removed |
| `<support>`, with everything this document places under it | Kept, so a later installation finds the store, the policy chain and the archived commands | Removed |
| The keychain items above | Kept, since the store's chain needs its key and head | Removed |
| `~/Library/Logs/Overcoil`, the runtime log | Kept | Removed, after `<support>`; a symbolic link at the path is left |
| What macOS keeps for the app and the runtime helper under their bundle identifiers, `dev.overcoil.app` and `dev.overcoil.runtime`: each one's defaults domain, with the window state and other preferences, and its `~/Library/Caches/<identifier>`, `~/Library/HTTPStorages/<identifier>` and `~/Library/Saved Application State/<identifier>.savedState` | Kept | Removed, after the runtime log: each domain with `defaults delete`, skipped when it does not exist and named with that command when it fails, and then its file `~/Library/Preferences/<identifier>.plist`, which cfprefsd writes back emptied after the deletion, looked for again a second after each removal, three times at most, and named when it is still there; a file left for a domain that no longer exists is removed too, and a domain `defaults delete` did not remove keeps its file; a symbolic link at a file's or folder's path is left |
| Registered folders and the command files, saved examples and deliverables in them | Kept | Kept |
| Agent configuration files and [their backups](host-cleanup.md#removing-it) | Kept. [host-cleanup.md](host-cleanup.md#when-it-is-removed) says what becomes of Overcoil's server in them | Same |

- **The keychain items and the support directory go together.** A store whose key and head are gone, or a key and head whose store is gone, puts the next installation in lockdown, so with `--remove-data` the app's step removes the keychain items only once the background item is unregistered and no runtime answers, and the support directory goes only after every item is removed. When the keychain step fails, the support directory, the link and the app stay, and running the script again takes up the rest.
- **Removed by reference.** The step finds each item filed under the two services by reference and deletes it without reading its content, the secret slots first and the chain key and head last, and prints how many it removed under each service.
  It never names a slot or prints a value.
- **Kept data goes without the app.** With `--remove-data` and no `Overcoil.app` at `--app`'s location or at either installed location, an earlier uninstall removed the app and kept its data, so the script removes that data itself: it refuses, removing nothing, while a process named `OvercoilRuntime` or `Overcoil` runs; removes the commands' privacy records as the app's step does, below; deletes every item under `dev.overcoil.secret-slots` and then `dev.overcoil.policy-chain` with `security delete-generic-password -s <service>` until none is found, discarding the tool's output and printing how many of each went, and removes nothing else when one can't be deleted; and then removes the rest of the `--remove-data` column as after the app's step. Without `--remove-data`, or with a copy at an installed location, a missing app is refused with nothing removed ([decision 0040](../decisions/0040-refuse-an-uninstall-before-it-changes-anything-and-remove-kept-data-without-the-app.md)).
- **Only what Overcoil wrote.**
  No agent configuration file is removed.
- **The commands' privacy records go with their bundles.** With `--remove-data`, once no runtime answers and before the keychain items and the support directory go, the app's step, or the script when no app is left, registers each bundle under `<support>/bash/commands/` and its `.removing` folder with LaunchServices, calls `tccutil reset All` with its identifier, `dev.overcoil.run.` followed by the folder's command id, and unregisters it, so no command's grant outlives it, and prints how many bundles' records it removed. A bundle whose records can't be removed is named, with the reason and that the person removes them in System Settings, and the step goes on. A record `tccutil` can't name, such as one for `<support>/bash/bash`, which macOS keeps by path, stays ([decision 0028](../decisions/0028-give-each-command-its-own-privacy-identity.md)).
- **Left to macOS.** Beyond those records, the script changes no privacy setting or notification setting: macOS keeps the notification permission it gave Overcoil, and with `--remove-data` the script says so and that System Settings > Notifications changes it. launchd keeps an inert override for the background item that only an administrator can remove (decision 0004), and macOS may keep an inert entry for the app's own login item (decision 0015).

## In the person's own folders

Command files, saved examples and deliverables written to a registered output folder are the person's files (`ARCHITECTURE.md` §8.3), and so is the settings file, `~/Overcoil/overcoil.yaml` ([settings-file.md](settings-file.md)), which the runtime reads, writes only as that document states, and uninstall keeps. The store keeps observed revisions of command files as evidence ([schema.md](schema.md)) and never moves a file into app storage; uninstall and cleanup never touch them. The one file the runtime removes from a registered root is its own temporary write file left by a crash ([transactions.md](transactions.md#write)).

## Never persisted

Some things the runtime holds in memory are deliberately absent from disk.

| Not stored | Why |
|---|---|
| A secret slot's value, in any form, including a hash | `ARCHITECTURE.md` §8.4. A hash of a secret is a guessable oracle |
| A sensitive input's value | Only a keyed commitment or a mask is written ([dispatch.md](../policy/dispatch.md#sensitive-values)) |
| The login-session snapshot | It can hold API keys from the runtime's own environment. A run records the names of the variables it received, in its prepared invocation, and never their values |
| A pending preparation | Preparation is not durable, and a restart drops it ([dispatch.md](../policy/dispatch.md#preparation)) |
| A value typed into the command line for a request | Only memory holds it until the person saves it into the keychain, declines it or it expires, and a restart drops it and ends the request ([operations.md](../protocol/operations.md#secretadd)) |
| Sessions and subscriptions | They end with their connection. Session IDs are drawn at random from a space large enough that the runtime never draws one twice |
| The runtime's Full Disk Access probe result, queue counts and other `runtime.status` facts | They describe the running process |
| Attention items | They are derived from the tables that hold their causes: runs, occurrences, schedules and the chain's verification result |
| Pairing codes after the enrollment is decided | They carry no authority and mean nothing afterwards |
