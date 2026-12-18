# 0051 — Keep one installed copy, and hand a second one over

**Status:** Proposed
**Date:** 2026-12-17
**Supersedes:** 0035 in part: that a copy at either installed location is the installed copy
**Superseded by:** —

## Context

[Decision 0035](0035-touch-the-background-item-only-from-the-installed-copy.md) made a copy
installed when its bundle is `~/Applications/Overcoil.app` or `/Applications/Overcoil.app`, and
let only the installed copy read, register, start or unregister the runtime helper's background
item and the app's own login item, because the item follows whichever copy last read its status.
It assumed one copy at a time. Three ways of installing then put the app in different folders:
`scripts/install.sh` in `~/Applications` by default, the Homebrew cask in `/Applications`, and the
app's own move ([decision 0048](0048-offer-to-move-a-copy-into-applications.md)) in
`/Applications` when the person can write to it. Nothing refused a second copy beside the first.

On the owner's Mac on 2026-12-17, with 0.10.1 installed at `~/Applications/Overcoil.app` by
`install.sh` and `update.sh`, `brew install --cask` put a second 0.10.1 at
`/Applications/Overcoil.app`. Spotlight then listed both. Afterwards the menu bar app from
`~/Applications` was no longer running and the runtime helper still was. The code shows what such
a pair does, though not which step ended that app:

- Both copies were installed by 0035's rule, so each did everything the installed copy does at
  launch: `lsregister -f` on its own bundle (so Launch Services and Spotlight hold both), a read of
  the app's own login item and a registration of its own while `menu_bar.open_at_login` is true,
  and, whenever its connection to the runtime failed, a read of the helper's item, which moves the
  item to that copy, followed by a registration or a start from it. Two such copies take the item
  from each other at every outage.
- Nothing stops the second copy from running beside the first. Launch Services starts a copy at
  another path as a process of its own, the bundle declares nothing against it, and the app looks
  for no other instance, so two identical menu bar icons run against one runtime.
- No step in either app quits the other: the core quits only on Quit Overcoil, after a move and
  when an update starts. The cask's uninstall does: `quit: "dev.overcoil.app"` quits every process
  with the identifier, and its `--unregister-background`, run from the cask's copy, would have
  drained the runtime and unregistered the items the other copy uses.

## Decision

- **One installed copy.** When both Applications folders hold the app, only one is the installed
  copy: the one the runtime runs from, when a process runs the helper inside exactly one of them;
  otherwise the later version, by `CFBundleShortVersionString` and then `CFBundleVersion`;
  otherwise the copy in `/Applications` (`overcoil_app::copies::other_is_installed`). The runtime
  comes first because it is the one fact that says where the item points without reading the item,
  a read that would move it. The version comes next because a later copy is the one an update
  would have brought. `/Applications` decides a tie because every way of installing now puts a copy
  there first, and a fixed side keeps two copies from both giving way to each other.
- **A second copy hands over at launch.** A copy in one Applications folder looks at the other
  before anything else, in the app's launch step (`overcoil_app::background::launch_command`).
  While that copy is open or is the installed copy, this one has a shell wait for its process to
  end and `open` that copy, then exits. It never quits the other copy, reads or changes either
  item, links, or registers with Launch Services. Waiting for the exit keeps the opened copy from
  seeing this one still open and giving way back.
- **A second copy's removal leaves the items.** Its `--unregister-background` succeeds with both
  items untouched and nothing drained, so a cask or `uninstall.sh` removing it can't break the
  installed copy; with `--remove-keychain-items` it removes nothing and fails. Its
  `--claim-background` refuses.
- **One default folder.** `install.sh` installs into `/Applications` when the person can write
  to it and otherwise into `~/Applications`, as the move does, and refuses while either folder
  holds a copy. `update.sh` without `--app`, and `uninstall.sh` from a release folder, take the
  copy in whichever folder holds one and refuse when both do; `uninstall.sh --remove-data` is
  refused while the other folder holds a copy. A `~/Applications` installation keeps working.
- **The cask quits only its own copy** with `pkill -f` on its executable's path instead of a quit
  by identifier, and its zap removes nothing while `~/Applications/Overcoil.app` remains.

## Consequences

- An installation from before keeps its folder; a new one shares the cask's and the download's.
- A second copy is inert but stays on disk and in Spotlight until the person removes it, with its
  own `Contents/Resources/uninstall.sh`.
- A later second copy never takes over a runtime that runs from the other copy; the installed
  copy's own updater brings it up to date instead. With no runtime running, a later second copy is
  the installed one at its next launch and takes the item over by its first read, as 0035
  describes.
- Each launch of an installed copy looks once for an executable in the other folder; only when
  one is there does it read two property lists and look for two processes with `pgrep`.
- Two copies from before this decision both still act as installed until one is updated.
