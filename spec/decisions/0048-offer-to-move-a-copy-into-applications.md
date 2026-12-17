# 0048 — Offer to move a copy into Applications, and carry the uninstall in the bundle

**Status:** Proposed
**Date:** 2026-12-16
**Supersedes:** 0035 in part: the menu's note naming `~/Applications/Overcoil.app`
**Superseded by:** —

## Context

[Decision 0047](0047-sign-releases-with-developer-id-and-trust-the-team.md) ships Overcoil as a
notarized `Overcoil-<version>.zip` holding only `Overcoil.app`, and as a Homebrew cask that puts it
in `/Applications`. Only a copy in `/Applications` or `~/Applications` is installed
([decision 0035](0035-touch-the-background-item-only-from-the-installed-copy.md)): a copy anywhere
else leaves the background item alone, so its runtime never starts. That left two gaps for a
person who downloads the zip:

- A double-click in Downloads unpacks and opens the app there. It ran, started nothing, and its
  menu said "This copy of Overcoil isn’t the installed one, so it leaves the background item
  alone. Open ~/Applications/Overcoil.app instead.", which names a copy that doesn't exist yet,
  and the wrong folder for a cask install.
- `scripts/uninstall.sh` shipped only in the release folder `scripts/install.sh` came in. A zip or
  cask install has no release folder, so it had no uninstall.

A quarantined app opened where it was downloaded runs under App Translocation, from a random
read-only folder, and a copy made by any program but the Finder keeps the quarantine attribute,
so it would be translocated again after a move.

## Decision

- **Ask once a launch.** A copy outside the two Applications folders asks "Move Overcoil to
  Applications?" ([core-screens.md](../design/core-screens.md#moving-to-applications)), with Quit
  and Move to Applications. Quit quits; the next launch asks again.
- **Not from a build folder.** `apps/macos/build/Overcoil.app` and `dist/<folder>/Overcoil.app`,
  where `make app`, `make app-signed` and `make release` put the bundle, never ask, judged by the
  path's last components as written (`overcoil_app::core::placement::Placement::Build`), so the
  owner's development build opens beside the installed release without a question. A setting was
  the alternative; a path the build itself chooses needs no switch nobody else should turn.
- **Move as [layout.md](../storage/layout.md#moving-a-copy-into-applications) says** (`overcoil_app::moving`):
  to where an installed copy already is, else `/Applications`, else `~/Applications`; never over
  a newer copy, which opens instead; over an older or the same one, which goes to the Trash; with
  `ditto` beside the destination and a rename into place; the quarantine attribute off only when
  `spctl --assess --type execute` accepts the copy, and kept otherwise for macOS to decide; the
  moved copy opened by `open` once this process has ended; the opened folder to the Trash.
- **Judge the folder the person opened.** `overcoil_platform_macos::process::main_bundle_origin`
  asks Security's `SecTranslocateIsTranslocatedURL` and `SecTranslocateCreateOriginalPathForURL`,
  looked up with `dlsym` since the SDK has no header for them, for the folder a translocated copy
  was opened from. Placement and the move use that folder; a translocated copy is never installed,
  and one opened from an installed location is not copied, only freed of its attribute and opened
  again.
- **The menu's note names no path**: "This copy of Overcoil isn’t in the Applications folder, so
  it leaves the background item alone."
- **The bundle carries the uninstall** as `Contents/Resources/uninstall.sh`, sealed by its
  signature. Run from inside an installed copy, it removes that copy. It runs as one function read
  whole before it starts, so removing the bundle it sits in removes nothing it still has to read.

## Consequences

- A download works with one press, and a cask or zip install uninstalls with
  `/Applications/Overcoil.app/Contents/Resources/uninstall.sh`, with `--remove-data` for the data.
- The move takes the quarantine attribute off a copy Gatekeeper accepts, as the Finder's own move
  frees an app from translocation; it never does so for one Gatekeeper refuses.
- The translocation calls are not public API. Where a macOS release drops them, the lookup finds
  nothing and the app judges the random folder it runs from, which asks to move and copies from
  there; the folder the person opened then stays, and only the Trash step is lost.
- Replacing an older installed copy while its runtime runs leaves that runtime on the old code
  until its next start, as the bundle is renamed, never rewritten in place; an installed copy
  whose app is open is never replaced.
- A copy in a folder that happens to end `apps/macos/build/Overcoil.app` or `dist/<folder>/Overcoil.app`
  outside the repository never asks; it still leaves the background item alone and says so.
