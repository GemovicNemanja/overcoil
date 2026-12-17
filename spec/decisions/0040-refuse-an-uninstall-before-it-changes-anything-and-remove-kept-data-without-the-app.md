# 0040 — Refuse an uninstall before it changes anything, and remove kept data without the app

**Status:** Proposed
**Date:** 2026-12-11
**Supersedes:** 0015 in part: the order of its seventh point, which unregistered the app's own login item before the drain
**Superseded by:** —

## Context

`scripts/uninstall.sh` has the installed app's executable do the part only it can, with
`--unregister-background`. [Decision 0015](0015-host-the-menu-bar-extra-in-the-app-as-a-login-item.md)
made that step unregister the app's own login item, when the person turned on the menu bar extra,
before it drains the runtime and unregisters the helper's background item
([decision 0004](0004-register-the-helper-with-smappservice.md)). With `--remove-data`, the same
step removes the commands' privacy records ([decision 0028](0028-give-each-command-its-own-privacy-identity.md))
and deletes the keychain items the runtime created, through the platform's keychain adapter, and
the script then removes the support directory, the runtime log and what macOS keeps for the two
bundle identifiers (`spec/storage/layout.md`, uninstalling).

The release walk of 0.8.9 in the owner's account found two gaps:

- **A refused uninstall changed the installation.** With a run in progress, `uninstall.sh --wait 5`
  said "Overcoil no longer opens at login: its own login item is unregistered", then refused
  because the run was still running and left the background item registered. The person got back
  an installation that no longer opened at login, though nothing was uninstalled.
- **Kept data could not be removed without installing again.** After a default uninstall, which
  removes the app and keeps the store, the log, the keychain items and the defaults, running
  `uninstall.sh --remove-data` refused, since no installed app was left to run the step. The
  owner-account walk said to install the release again first, which starts the runtime again in
  an account the person is cleaning.

The alternatives for each:

- **Register the app's login item again on refusal.** It keeps 0015's order, but a registration
  can fail or be shown to the person by macOS as a new login item, and the step would then end in
  a state neither before nor after the uninstall.
- **Drain first.** The drain is the only step that can refuse for runs still running, and it
  unregisters nothing, so doing it first leaves both login items as they were on that refusal.
- **Keep data removal in the app only.** Every removal stays behind the adapter, at the cost of a
  reinstall, which starts the runtime again, to clean an account.
- **Run the release package's own bundle.** The package beside the script carries an app, but it
  is not at an installed location, so [decision 0035](0035-touch-the-background-item-only-from-the-installed-copy.md)
  keeps its steps off the background item, and the package may already be gone.
- **Have the script remove the kept data itself**, with the tools macOS ships, once nothing of
  Overcoil's runs.

## Decision

- **The drain comes first.** The app's `--unregister-background` step reads the helper's item;
  when it is registered, the step drains the runtime and waits for the running runs within the
  bound; only then does it unregister the app's own login item, when macOS reports it registered,
  and then the helper's item. A drain that fails, or runs still running at the bound, end the step
  with neither item unregistered. A platform that refuses to unregister the app's login item ends
  it before the helper's item is unregistered. Either way the runtime takes no new runs until it
  stops, as after any refused uninstall. When the helper's item is not registered, nothing is
  drained and the app's login item still goes.
- **Kept data goes without the app.** With `--remove-data`, when no `Overcoil.app` is at `--app`'s
  location or at either installed location (`~/Applications/Overcoil.app`,
  `/Applications/Overcoil.app`), the script removes the data an earlier uninstall kept itself:
  1. It refuses, removing nothing, while a process named `OvercoilRuntime` or `Overcoil` runs,
     since no app is left to drain a runtime or ask whether one answers.
  2. It removes each command bundle's privacy records as the app's step does: `lsregister -f`,
     `tccutil reset All dev.overcoil.run.<command id>` and `lsregister -u`, naming a bundle whose
     records stay and going on.
  3. It deletes every item under `dev.overcoil.secret-slots` and then `dev.overcoil.policy-chain`
     with `security delete-generic-password -s <service>`, one at a time until the tool finds none,
     discarding the tool's output, which names the item, and prints how many of each it removed.
     The items are deleted, never read. When one can't be deleted, nothing else is removed and
     running the script again takes up the rest.
  4. It removes the support directory, the runtime log folder and what macOS keeps for the two
     bundle identifiers exactly as after the app's step, and leaves registered folders, command
     files and agent configuration files.

  Without `--remove-data`, or with another copy at an installed location, a missing app is still
  refused with nothing removed.
- **A defaults domain's file goes after it.** After `defaults delete` succeeds, cfprefsd writes the
  domain's file under `~/Library/Preferences` back emptied, in its own time, so the script removes
  the file, looks again a second later and removes it again, three times at most, and says the
  file is still there when it is. A file left for a domain that no longer exists is removed too; a
  domain `defaults delete` did not remove keeps its file, and a link in a file's place is left.

## Consequences

- **A refused uninstall changes nothing the person sees.** Both login items stay registered, and
  only the drain, which the next start of the runtime clears, remains.
- **A refusal of the app's login item now comes after the drain.** Before, it stopped the step with
  nothing drained; now the runtime takes no new runs until it stops in that case too.
- **A second tool removes keychain items.** `spec/storage/layout.md` said the uninstall's removal
  goes only through the app's adapter. The script's `security` call is a second path, for deletion
  only, used when no app is left. Whether macOS lets `security` delete items whose partition list
  names Overcoil's team without asking for the login keychain password is unverified; when it
  asks, the person answers in that dialog, and when it refuses, the script stops with the support
  directory in place and says so. The owner's walk of the `uninstall-remove-data` scenario after a
  default uninstall checks it.
- **A running Overcoil is told by its process name.** Any process named `OvercoilRuntime` or
  `Overcoil`, from any copy, refuses the removal, including a build the owner runs from the
  repository.
- **What changed with it.** `spec/storage/layout.md` (uninstalling and the keychain's adapter),
  `spec/testing/matrix.md` (`uninstall`, `uninstall-remove-data`, `uninstall-running`) and
  `spec/testing/owner-account.md` describe the new order and the removal without the app;
  `scripts/uninstall.sh`, `crates/app/src/background.rs` and their tests implement them.
