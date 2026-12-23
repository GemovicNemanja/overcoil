# 0066 — Recognize Overcoil's server by its values

**Status:** Proposed
**Date:** 2026-12-22
**Supersedes:** 0060
**Superseded by:** —

## Context

Connect adds an `overcoil` server to Claude Code's or Codex's configuration, and disconnecting
should take it out. Decision 0060 let the app remove only an insertion it could prove it had made: a
keychain item per host held fingerprints of the file's identity and the server's exact bytes, and
Connect stopped where it couldn't record them.

Building it showed what that costs:

- **The proof seldom lasts.** A host that saves its configuration by writing a new file and renaming
  it over the old one ends the proof, and one that lays the file out anew changes the bytes. Claude
  Code 2.1.355 carries the text of such a save ("Writing to temp file"); its saves were not observed.
  For that host nearly every disconnection would have asked for a cleanup by hand.
- **Connect refused more than before:** a keychain that can't be written, a configuration that is a
  link, and a file already at a copy's name.
- **Servers earlier releases added had no proof,** so none of them could be removed.

What the proof protected is small. An `overcoil` server that runs an installed Overcoil's own tool
as that host's client can do nothing once the host is revoked, whoever typed it.

## Decision

A server is Overcoil's when its parsed values are exactly what Connect writes, with the program at
either place Overcoil is installed. The owner chose this over the fingerprints and accepts that a
server the person typed with the same values is removed too. The rules are
[host-cleanup.md](../storage/host-cleanup.md)'s.

Nothing is recorded: no keychain item, no receipt and no step that ties an insertion to an
enrollment. Connect refuses nothing it accepted before.

The edit still runs only in the signed app, on its own list of two files, after a committed
revocation or during an uninstall. No client operation, command or setting removes a server.

Two alternatives were turned down. Fingerprinting the values alone would keep the keychain item and
its failures and still not cover what earlier releases wrote. Accepting any program named `overcoil`
would remove a server the person pointed at a build of their own.

## Consequences

- A server Connect wrote while the app ran from anywhere but the two Applications folders stays, and
  the report says so.
- A change to what Connect writes has to keep recognizing what earlier releases wrote.
- A file at the removal copy's name is replaced without asking whose it is.
- The two copies are still the person's files after an uninstall, and still bounded at two.
- The removal reads the whole TOML file with a parser, since the server may be written in any layout.
