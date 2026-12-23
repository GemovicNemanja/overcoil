# 0060 — Remember only proven host edits

**Status:** Superseded
**Date:** 2026-12-19
**Supersedes:** —
**Superseded by:** 0066

## Context

Connect inserts a server before enrollment (decision 0023). It can also find one already present.
A cancelled setup can leave an insertion behind (decision 0049). Neither the name, the credential,
the original copy nor an enrollment proves that Overcoil inserted the entry. Even an identical
server can belong to the user. A writable marker beside it could falsely claim it.

The same question applies to replacing a previous removal backup. A new name per removal clutters
the account and leaves copies of potentially sensitive data. The signed app must be able to
make the distinction during uninstall after the runtime has stopped (decision 0040).

## Decision

The signed app's Rust host editor records only fingerprints
in one protected, local login keychain item per supported host through the existing platform
adapter. This is a narrow exception to runtime ownership of durable state. The editor owns the
external edit, can record it before enrollment and still runs after drain. The runtime alone owns
the database, policy, secret slots and dispatch. A receipt cannot enroll, grant, revoke or launch
anything.

Use the existing policy service for the same full-removal lifecycle, with separate accounts.
Apply the [host cleanup contract](../storage/host-cleanup.md). Never recreate an unreadable receipt
to make a match. The replacement rule for existing runtime items in decision 0047 would erase
the very evidence cleanup needs. Removal of all data still deletes by reference.

An ordinary command could request a change but could neither authenticate an app edit nor run
after uninstall drains the runtime. Editing these external files is a platform mechanism tied to
Connect, committed revocation and uninstall. There is no command, client operation, settings
override or new helper for removing an entry.

## Consequences

The receipt is **authoritative** evidence of an edit the current file cannot prove. Its integrity
depends on keychain protection and the signed app's identity. Verify both and compare the current
objects with the recorded fingerprints. Losing evidence can require manual cleanup. A replacement
file, including an atomic rewrite by a host, may therefore need attention even if it looks similar.
No new proof is inferred from a legacy installation, a backup or a restored store.

The two backup files are **disposable** history. Loss costs a recovery copy. Fingerprints detect
changes when the editor relies on a copy. After a full data removal there is no remaining
authenticator. Both copies survive as user files. A later collision needs manual resolution.
These copies can contain sensitive information and require private handling.

The ownership check relies on the same trusted OS and login keychain as the chain head. It cannot
detect a rollback of that trusted system itself. Nor can a file prove the history of an in-place
change that restores the exact bytes between observations. No edit claims otherwise.
