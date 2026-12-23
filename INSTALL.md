# Installing Overcoil

Overcoil ships as one app, signed with Developer ID and notarized by Apple. Install it with Homebrew or from the download on the release page. Homebrew puts the app in `/Applications`, and the download moves itself there too, or to `~/Applications` in your home folder when you can't write to `/Applications`. This page covers both ways, setup, where Overcoil keeps its files, updating, uninstalling, and what to do when something goes wrong.

- [Requirements](#requirements)
- [Install with Homebrew](#install-with-homebrew)
- [Install from the download](#install-from-the-download)
- [First run and setup](#first-run-and-setup)
- [Where Overcoil keeps things](#where-overcoil-keeps-things)
- [Updating](#updating)
- [Uninstalling](#uninstalling)
- [Troubleshooting](#troubleshooting)
- [Getting help](#getting-help)

## Requirements

- **A Mac with Apple silicon.** Intel Macs are not supported.
- **macOS 15 Sequoia or later.**

Installing needs no Xcode, developer tools or certificate. To build Overcoil yourself instead, see [building from source](CONTRIBUTING.md#building-from-source).

## Install with Homebrew

```sh
brew install --cask gemovicnemanja/tap/overcoil
```

The cask comes from Overcoil's own tap, `gemovicnemanja/tap`, not from Homebrew's official casks. Homebrew loads a cask from a tap like this only once you trust it, and installing it by its full name, as above, trusts that one cask. In Terminal, Homebrew first names the cask and asks "Do you want to proceed with the trust change? [y/n]": press `y`, and it says `Trusted cask gemovicnemanja/tap/overcoil` and installs; `n` stops without installing. To answer yes in advance, add `--yes` to the command. If it refuses, see [Homebrew refuses the tap](#homebrew-refuses-the-tap).

Homebrew puts `Overcoil.app` in `/Applications`. When it finishes, it shows the cask's note:

```text
Open Overcoil once after installing, reinstalling or upgrading it with Homebrew:
opening it starts its background runtime and adds it to your login items.
```

Open Overcoil from your Applications folder, from Spotlight or with `open -a Overcoil`, and follow [setup](#first-run-and-setup).

## Install from the download

1. Download `Overcoil-<version>.zip` from the [latest release](https://github.com/GemovicNemanja/overcoil/releases/latest).
2. Unzip it, which gives you `Overcoil.app`.
3. Open Overcoil. macOS asks once whether to open an app downloaded from the Internet; choose Open. The app is signed with Developer ID and notarized by Apple, so macOS asks nothing more.

Overcoil runs from an Applications folder: `/Applications`, or `~/Applications` in your home folder, and from one copy. When you open it from anywhere else, such as your Downloads folder, it asks once:

> **Move Overcoil to Applications?**
>
> Overcoil runs from your Applications folder, where it starts at login and keeps itself up to date.

Choose **Move to Applications**, and Overcoil moves itself:

- **Where.** To the Applications folder that already holds Overcoil, so the Mac never has two. Otherwise to `/Applications` when you can write to it, and to `~/Applications` when you can't. `/Applications` is where Homebrew and a release folder's `install.sh` put it too.
- **Over an older copy.** An installed Overcoil of an older or the same version is replaced and goes to the Trash. A newer one is never replaced: it opens instead, and this copy stays where it is. An installed copy that is open is left alone, and the question asks you to quit it first.
- **Then** it quits, opens the moved copy from the Applications folder, and puts the copy you opened in the Trash.

**Quit** quits and moves nothing; the next time you open that copy, it asks again. You can also drag `Overcoil.app` into either Applications folder in the Finder before opening it. If the move fails, the question stays open and says why under its message; see [Overcoil couldn't move itself](#overcoil-couldnt-move-itself).

## First run and setup

Setup opens the first time you open Overcoil. A welcome page says what Overcoil does, and four steps follow. Your folder and the tools you connect are only recorded until the last step, where one Touch ID sets them all up; closing the window before then sets up nothing. Every connection and permission can be skipped.

1. **Where should commands live?** The folder your commands live in, one Markdown file each. `~/Overcoil` is the default; Change picks another. Three checkboxes sit below the folder, all checked:
   - **Add an example command**, "Print a message", so you can try a run at the end.
   - **Keep Overcoil up to date**: "Each night it installs the newest signed release, once nothing is running." Unchecking it makes Set up write `auto_update: false` to the settings file; see [updating](#updating).
   - **Run low-risk commands without asking**: the default for everyone, even when a command uses your saved secrets or protected folders. High-risk commands always ask. Whoever writes a command sets its risk, and Overcoil doesn't check it. Turn it off if other people can edit the folder: low-risk commands that use a saved secret, a profile or a protected folder then wait for your Touch ID, once per version. It is `approval.needed_when.access` in the settings file.

   Continue moves on, with no Touch ID.
2. **Connect your tools.** "Choose what to connect. One Touch ID at the end connects them all." A card for Claude Code, Codex, Raycast and, when the Stream Deck app is on the Mac, Stream Deck. Connect chooses a tool: its card shows a check and "Connects when you finish", and the check, named "Don’t connect", takes the choice back. Install installs an agent that isn't on the Mac and chooses it. Here you also choose whether connected agents may run your low-risk commands without asking you, outside the agent's own sandbox (**Let agents run low-risk commands**, on unless you turn it off), and under Your agent, which agent a failed run is handed to. Until you pick one, it is the first agent you chose to connect.
3. **Two macOS permissions**, both optional:
   - **Full Disk Access** lets commands reach Documents, Desktop, Downloads and iCloud Drive, including low-risk ones that run without asking you. Open System Settings opens Privacy & Security, Full Disk Access, beside a small panel: drag Overcoil from it into the list, or switch Overcoil on if it is already listed. The panel closes once the runtime sees the grant ([decision 0008](spec/decisions/0008-probe-full-disk-access-before-dispatch.md)).
   - **Notifications**, asked once, are how Overcoil tells you a run finished or something needs you.
4. **Ready to set up.** "One Touch ID sets up everything you chose." It lists what Set up will do: the command folder, the example command, updates, the tools to connect, whether low-risk commands run without asking, whether agents can start them, and your agent. **Set up** asks for Touch ID once, then registers the folder, writes the example and the settings file, `overcoil.yaml`, when they are absent, and connects every tool you chose ([decision 0049](spec/decisions/0049-set-up-with-one-touch-id.md)). If something can't be set up, nothing is: the page says why, and you can try again or go back and leave that tool out. Then **You're set**: try the example command, and Finish closes setup. From then on the menu bar icon is the app.

When your settings turn Touch ID off for these steps, step 2 reads "Choose what to connect. They all connect when you finish." and the review "Set up sets up everything you chose."

After setup, restart open agent sessions and the agent's app, so they pick up the connection. For Raycast, add the folder setup shows in Raycast's settings (Extensions, the + button, Add Script Directory), since no other app can add it. If you open setup again once a folder is registered, it has no review page, and each tool connects on its own, with its own Touch ID, as in the Connections window.

Every time Overcoil opens from an Applications folder, it also makes sure of two things:

- **The `overcoil` command-line tool** at `~/.local/bin/overcoil`, a link to the tool inside the app, which Raycast and the Stream Deck plugin start. It makes the link when nothing is at that path, and never replaces a file or link of yours.
- **Its background runtime**, which runs your commands and schedules, registered with macOS so it starts at login. The first time, macOS shows a notice that a background item was added; the item is listed in System Settings > General > Login Items & Extensions.

After setup, Option-Command-O opens Overcoil's menu from any app, and the links `overcoil://menu` and `overcoil://needs-you` open the menu and what waits for you. Run `overcoil doctor` in a terminal to see where the runtime stands.

## Where Overcoil keeps things

| What | Where |
|---|---|
| The app, with its runtime, command-line tool and bundled Bash inside | `/Applications/Overcoil.app`, or `~/Applications/Overcoil.app` when it was installed in your home folder |
| A link to the command-line tool | `~/.local/bin/overcoil` |
| Your commands | The folder you chose in setup, `~/Overcoil` by default |
| The settings file | `~/Overcoil/overcoil.yaml`, whichever folder you chose |
| The store (run history, policy records, archived commands), client credentials and the Raycast export | `~/Library/Application Support/Overcoil` |
| The runtime log | `~/Library/Logs/Overcoil/runtime.log` |
| Downloaded updates and the release tags they were checked against | `~/Library/Caches/Overcoil` |
| Saved secrets and the policy chain's key | The login keychain, under `dev.overcoil.secret-slots` and `dev.overcoil.policy-chain` |
| The background item | System Settings > General > Login Items & Extensions |

[`spec/storage/layout.md`](spec/storage/layout.md) describes the support directory in full.

## Updating

Overcoil updates itself while the settings file's `auto_update` is on, as it is unless you turn it off ([decision 0046](spec/decisions/0046-keep-overcoil-up-to-date-with-a-built-in-updater.md), [the updater](spec/scheduling/auto-update.md)).

- **When it checks.** Every day at 3:00 in your Mac's time zone, and each time Overcoil opens, at login too. A Mac asleep at 3:00 checks once later that day. While the last check's failure stands, Overcoil's background runtime also checks again when it starts. Overcoil checks at most once in 10 minutes when it opens or starts, so opening it again and again doesn't ask GitHub again and again. A check that finds nothing newer shows nothing.
- **What it takes.** Only a release whose tag, `v<version>`, is signed by one of Overcoil's release keys, which the app carries. It downloads `Overcoil-<version>.zip` from that release, checks it against the checksum the signed tag names, and installs it only when the app in it is signed and notarized as the installed copy is. [`SECURITY.md`](SECURITY.md#how-releases-are-verified) says what these checks prove and what they don't.
- **When it installs.** Once nothing is running or waiting for you and no Overcoil window is open. The app quits, the new version takes its place, and Overcoil opens again, with a notification: "Overcoil \<version\> is installed". Your approvals, schedules, secrets, Full Disk Access grant and background item stay as they were.
- **When the new version doesn't start**, the earlier version is put back, and Overcoil waits for a release newer than the one that failed.
- **When something fails**, the menu's Needs you shows "Overcoil couldn’t update" with the reason; see [update messages](#update-messages).

To check now instead of waiting for 3:00, run the app with `--check-for-update`:

```sh
/Applications/Overcoil.app/Contents/MacOS/Overcoil --check-for-update
```

Use `~/Applications/Overcoil.app/Contents/MacOS/Overcoil` when Overcoil was installed in your home folder's Applications folder. It answers "Overcoil is checking for an update. If it finds one, it installs it once nothing is running."

**Turning updates off.** Choose Settings in Overcoil's menu (⌘,), which opens the settings file, and set `auto_update: false`, or uncheck Keep Overcoil up to date in setup. Turning it off applies when the file is saved. Turning it on again waits in the app for your Touch ID, since it lets each new release install itself. With updates off, install a newer release yourself: `brew upgrade --cask --greedy overcoil`, or quit Overcoil and replace the app in its Applications folder with the newer download.

**Homebrew.** The cask is marked `auto_updates`, so a plain `brew upgrade` leaves Overcoil to its own updater, and Homebrew's record keeps the version it installed. `brew upgrade --greedy` or `brew upgrade --greedy-auto-updates` upgrades it through Homebrew; open Overcoil once afterwards, as the cask's note says.

## Uninstalling

Uninstalling never removes your command folders, the command files and settings file in them, or the agent configuration files Overcoil edited, with their `.before-overcoil` copies. Remove the `overcoil` server entry from an agent's configuration yourself if you want it gone.

### Installed with Homebrew

```sh
brew uninstall --cask overcoil
```

Homebrew has Overcoil unregister its background item, which first waits for running runs to end, then quits it and removes the app. Your data stays, so a later installation finds it.

```sh
brew uninstall --zap --cask overcoil
```

With `--zap` it also deletes your saved secrets and the policy chain's key from the keychain, the support directory with your run history and approvals, the runtime log, the downloaded updates, and the preferences, caches and saved window state macOS keeps for Overcoil. The `~/.local/bin/overcoil` link is left pointing at nothing; delete it with `rm ~/.local/bin/overcoil`. While another copy of Overcoil is in `~/Applications`, its runtime still uses that data, so `--zap` stops with a message before removing anything, this copy included; uninstall the other copy first.

### Installed from the download

Quit Overcoil first (Quit Overcoil, in the menu bar item's ⋯ menu), then run the uninstall script inside the app. It removes the copy it sits in, with no options needed:

```sh
/Applications/Overcoil.app/Contents/Resources/uninstall.sh
```

When Overcoil was installed in your home folder's Applications folder, run `~/Applications/Overcoil.app/Contents/Resources/uninstall.sh` instead. When both Applications folders hold a copy, each copy's own `uninstall.sh` removes that copy; removing the [copy not in use](#two-copies-of-overcoil) leaves the other's background item and data alone, and `--remove-data` waits until only one copy is left.

The app's own step asks the runtime to take no new runs and waits for the running ones, 120 seconds unless you pass `--wait <seconds>` (0 to 3600), then unregisters the background item and the app's own login item. Only then are the command-line link and the app removed. If runs are still running at the end, nothing is removed.

By default it keeps your data, so a later installation finds it: the support directory with the run history, policy records and archived commands, the keychain items and the runtime log. The script prints what it kept.

```sh
/Applications/Overcoil.app/Contents/Resources/uninstall.sh --remove-data
```

With `--remove-data` it also deletes the keychain items, the privacy records macOS keeps for each command, the support directory, the runtime log, the downloaded updates, and the preferences, caches and saved window state macOS keeps for the app and the runtime. The keychain items and the store go together: when a keychain item can't be deleted, nothing else is removed, and running the script again takes up the rest.

Other options: `--app <path>` names another installed `Overcoil.app` to remove, and `--bin <folder>` the folder of the `overcoil` link.

### What no uninstall removes

The notification permission macOS keeps for Overcoil (change it in System Settings > Notifications), an inert override `launchd` keeps for the background item, which only an administrator can remove, and possibly an inert login item entry ([decision 0004](spec/decisions/0004-register-the-helper-with-smappservice.md)).

Don't delete `~/Library/Application Support/Overcoil` or Overcoil's keychain items by hand, one without the other: a store without its keychain items, or keychain items without their store, starts the next installation in lockdown.

## Troubleshooting

Each entry gives what you see, why, and how to fix it.

### Installing and opening

#### Homebrew refuses the tap

Homebrew says it refuses to load the cask `gemovicnemanja/tap/overcoil` from the untrusted tap `gemovicnemanja/tap`, and suggests `brew trust`.

**Cause.** Homebrew loads casks from taps other than its own only once you trust them. Installing by the full name, `gemovicnemanja/tap/overcoil`, trusts the cask; a short name such as `overcoil`, after `brew tap gemovicnemanja/tap`, trusts nothing.

**Fix.** Install by the full name:

```sh
brew install --cask gemovicnemanja/tap/overcoil
```

Or trust the cask yourself with `brew trust --cask gemovicnemanja/tap/overcoil`, then install again. To trust every cask in the tap, run `brew trust --tap gemovicnemanja/tap` instead.

#### macOS asks before opening Overcoil

macOS says Overcoil is an app downloaded from the Internet and asks whether to open it.

**Cause.** Gatekeeper asks once for every app downloaded from the Internet, including one Homebrew installs. Overcoil is notarized, so this is the only question.

**Fix.** Choose Open. If macOS instead says it can't check the app for malicious software or that the app is damaged, the copy isn't the one Overcoil published, or was changed after it was unzipped: delete it, download it again from the [release page](https://github.com/GemovicNemanja/overcoil/releases/latest), and if it happens again, [open an issue](#getting-help).

#### Overcoil isn't in an Applications folder

The menu says: "This copy of Overcoil isn’t in the Applications folder, so it leaves the background item alone."

**Cause.** This copy runs from outside `/Applications` and `~/Applications`. Only a copy in one of them starts the runtime, adds the background item and checks for updates, so a copy that is later moved or deleted can't leave Overcoil unable to start.

**Fix.** Quit it and open it again, then choose Move to Applications, or drag `Overcoil.app` into `/Applications` or `~/Applications` in the Finder and open it from there. If an Applications folder already holds Overcoil, quit this copy and open that one.

#### Two copies of Overcoil

Spotlight lists Overcoil twice, and opening one of them brings up the other.

**Cause.** Both `/Applications` and `~/Applications` hold Overcoil, as when Homebrew installs it beside a copy a release folder's `install.sh` put in your home folder. Only one copy is in use: the one the runtime runs from, or else the later version, or else the one in `/Applications`. Opening the other copy opens the one in use and quits, so the two never run at once or take the background item from each other.

**Fix.** Remove the copy not in use with its own uninstaller, for example `/Applications/Overcoil.app/Contents/Resources/uninstall.sh` or `brew uninstall --cask overcoil` for the copy in `/Applications`, or `~/Applications/Overcoil.app/Contents/Resources/uninstall.sh` for the one in your home folder. It removes only that copy and its command-line link; your commands, history and secrets stay with the copy in use.

#### Overcoil couldn't move itself

The question "Move Overcoil to Applications?" stays open and says why under its message:

| The question says | Fix |
|---|---|
| Overcoil can’t write to /Applications or ~/Applications. Drag it to your Applications folder in the Finder. | Drag it there in the Finder, which asks for an administrator's password where it needs one. |
| The Overcoil in your Applications folder is open. Quit it, then try again. | Quit the installed Overcoil (Quit Overcoil, in its menu bar item's ⋯ menu), then choose Move to Applications again. |
| Overcoil couldn’t be copied to your Applications folder. Drag it there in the Finder. | Drag it there in the Finder. Nothing was changed. |
| The Overcoil already in your Applications folder couldn’t be replaced. Drag this one there in the Finder. | Drag it there in the Finder and choose to replace the copy already there. |
| Overcoil is in your Applications folder now, but couldn’t be opened from there. Quit, then open it from your Applications folder. | Quit, then open Overcoil from your Applications folder. |
| This copy of Overcoil can’t move itself. Drag it to your Applications folder in the Finder. | Drag it there in the Finder. |

#### `overcoil` says Overcoil isn't running

The tool reports `runtime_unavailable` with "Overcoil isn't running.", or Raycast and Stream Deck can't reach it.

**Cause.** The runtime isn't answering. Right after installing, reinstalling or upgrading with Homebrew, the app hasn't been opened yet, so its background item isn't registered.

**Fix.** Open Overcoil. If the menu then says why the runtime is away, follow the entries below; `overcoil doctor` reports the same.

#### The background item is switched off

The menu says: "Runs and schedules wait until Overcoil’s background item is turned back on."

**Cause.** Overcoil's background item is off in System Settings, so macOS doesn't start the runtime.

**Fix.** Open System Settings > General > Login Items & Extensions and switch Overcoil on.

#### The background item couldn't be added

The menu says: "Overcoil couldn’t add its background item, so the runtime can’t start. Runs and schedules wait until it is added."

**Cause.** macOS refused or hasn't recorded the registration the app asked for.

**Fix.** Quit Overcoil and open it again, which asks again. If it stays, [open an issue](#getting-help) with the output of `overcoil doctor` and the end of `~/Library/Logs/Overcoil/runtime.log`.

#### `overcoil` is not found in a terminal

```text
zsh: command not found: overcoil
```

**Cause.** The tool's link is `~/.local/bin/overcoil`, and your shell doesn't search `~/.local/bin`. Raycast and the Stream Deck plugin start the link by its full path, so they work either way.

**Fix.** Add the folder to your `PATH`, then open a new terminal:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile
```

If `~/.local/bin/overcoil` itself is missing, open Overcoil once from an Applications folder, which makes the link. It never replaces something already at that path: if another tool's file or link is there, move it away and open Overcoil again, or call the tool by its full path, `/Applications/Overcoil.app/Contents/Helpers/overcoil`.

#### A command can't reach Documents, Desktop or Downloads

A run fails because it can't read or write a protected folder, or the menu says a command needs Full Disk Access.

**Cause.** Overcoil has no Full Disk Access, which commands need for Documents, Desktop, Downloads and iCloud Drive. A command that runs without approval gets it only when its file names such a folder, for example as its `cwd`.

**Fix.** Open System Settings > Privacy & Security > Full Disk Access, and drag `Overcoil.app` from its Applications folder into the list, or switch Overcoil on if it is listed. Setup's Open System Settings opens the same place with the drag-in panel beside it.

### Update messages

When an update fails, the menu's Needs you shows **Overcoil couldn’t update** over the reason's short form, the row below. Its page gives the whole line, the **Installed** and **Newest release** versions when the failure names a release, and "Turn updates off with auto_update in Settings." Lines marked † end with "Overcoil tries again tomorrow." Done dismisses the row. It stays dismissed until a later check fails again, and it shows again the next time Overcoil opens, until the check Overcoil makes as it opens ends: when that check finds nothing newer or a release to install, the row goes. Otherwise it stays until a later check finds nothing newer or installs a release, or `auto_update` is turned off. A row about an install that didn't happen or was put back stays until you dismiss it, a release installs, or the next day's check; opening Overcoil doesn't check while that failure stands, even once dismissed.

#### The release couldn't be fetched

| Row | Line |
|---|---|
| Not enough free space | There isn’t enough free space to download the update. Free some space on this Mac. † |
| GitHub didn’t answer | GitHub didn’t answer. † |
| Download failed | Overcoil \<version\> couldn’t be downloaded from its release. † |
| Download took too long | Downloading Overcoil \<version\> took more than an hour, so it was stopped. † |
| Download couldn’t be unpacked | Overcoil \<version\> was downloaded but couldn’t be unpacked. † |

**Cause.** The Mac is short of space or offline, or GitHub didn't serve the release in time. Nothing was installed.

**Fix.** Free some space or check the connection. Overcoil tries again the next time it opens, and at the next day's check; to try now, run the app with `--check-for-update`, as in [updating](#updating).

#### The release wasn't trusted

| Row | Line |
|---|---|
| Not signed by the release key | Overcoil \<version\> isn’t signed by Overcoil’s release key, so it wasn’t downloaded. † |
| Release doesn’t match its tag | Overcoil \<version\>’s release doesn’t match its tag, so it wasn’t installed. † |
| Tag names no checksum | Overcoil \<version\>’s signed tag names no checksum for its download, so it wasn’t downloaded. † |
| Download doesn’t match its checksum | The download of Overcoil \<version\> doesn’t match its checksum, so it wasn’t installed. † |
| Not signed and notarized as this copy | Overcoil \<version\> isn’t signed and notarized as this copy is, so it wasn’t installed. † |

**Cause.** The release failed one of the checks in [updating](#updating): its tag isn't signed by a release key the app carries, the tag names another version or no checksum, the download differs from the checksum the signed tag names, or the app in it isn't signed and notarized as the installed copy is. Overcoil didn't trust that release, and nothing was installed.

**Fix.** Nothing to do on your Mac: the installed version keeps running. A published release that fails these checks is worth reporting; report it privately, as [`SECURITY.md`](SECURITY.md) describes. A copy you built yourself is signed by your own team, so it refuses every official release with "Not signed and notarized as this copy"; turn `auto_update` off in such a build.

#### This copy can't trust any release

| Row | Line |
|---|---|
| No release key in this copy | This copy of Overcoil carries no release key, so it can’t trust any release. Install the newest release from github.com/GemovicNemanja/overcoil. |

**Cause.** The app's list of release keys is missing or empty, so no tag can be checked.

**Fix.** Install the newest release with Homebrew or from the [release page](https://github.com/GemovicNemanja/overcoil/releases/latest).

#### Downloaded, not installed yet

| Row | Line |
|---|---|
| Downloaded, not installed yet | Overcoil \<version\> is downloaded but wasn’t installed. It installs once nothing is running. |

**Cause.** The release was downloaded and checked, but the swap didn't happen. Runs were still running when it began; macOS didn't let it replace the app, since replacing an app in `/Applications` needs a user who may write there, as an administrator may; or the app couldn't start the update, because the downloaded copy failed the check the app makes again just before the swap, or the update script didn't start. In that last case the app stays open and tries again the next time it opens.

**Fix.** Let running runs finish; the update installs once nothing is running and no Overcoil window is open. Quitting Overcoil and opening it again has it try again. If it stays, install the release yourself, signed in as a user who may write to its Applications folder: `brew upgrade --cask --greedy overcoil`, or quit Overcoil and replace the app with the newer download.

#### The new version didn't start

| Row | Line |
|---|---|
| The new version didn’t start | Overcoil \<version\> didn’t start, so the earlier version is back. Overcoil waits for a newer release. |

**Cause.** The new version's runtime didn't answer after the swap, so Overcoil put the earlier version back and skips this one.

**Fix.** Nothing is needed to keep working. [Open an issue](#getting-help) with the end of `~/Library/Logs/Overcoil/runtime.log`; the next release installs as usual.

#### The check couldn't run

| Row | Line |
|---|---|
| The check couldn’t run | The update check couldn’t run. Run overcoil doctor to see why. † |

**Cause.** The check failed to start, or ended without saying how.

**Fix.** Run `overcoil doctor` and read its `runtime.auto_update` line, below. If the next day's check fails the same way, [open an issue](#getting-help) with that output and the end of the runtime log.

#### What `overcoil doctor` says about updates

| Line | Means |
|---|---|
| Overcoil checks for a newer signed release every day at 3:00. | Updates are on, and no failure stands. |
| Overcoil doesn’t update itself: auto_update is off. | `auto_update` is off; see [updating](#updating) to turn it on. |
| Overcoil’s last update ended with \<reason\>; the next check tries again. | The last check or install failed; \<reason\> names one of the messages above, such as `network_unreachable` or `hash_mismatch`. |
| This runtime doesn’t run from Overcoil in ~/Applications or /Applications, so it never checks for updates. | The running copy is outside an Applications folder; see [Overcoil isn't in an Applications folder](#overcoil-isnt-in-an-applications-folder). |

## Getting help

If something fails in a way this page doesn't cover, or a fix here doesn't work, please [open an issue](https://github.com/GemovicNemanja/overcoil/issues/new/choose). Include:

- what you did and what you saw, with any message word for word;
- how you installed Overcoil, with Homebrew or the download, and its version (`overcoil --version`);
- your macOS version (`sw_vers`);
- the output of `overcoil doctor`.

Report security problems privately, as [`SECURITY.md`](SECURITY.md) describes.
