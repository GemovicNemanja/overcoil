# Versions, migrations and backups

The store's schema has an integer version, the migration from one version to the next is a file, and a store is opened only after the runtime has established that it is Overcoil's, intact, and at a version this runtime knows. Everything else fails closed: the runtime does not start, and it changes nothing at the path.

## Versions

- **`PRAGMA user_version`** holds the schema version. Version 1 is [migrations/0001.sql](migrations/0001.sql), version 2 adds [migrations/0002.sql](migrations/0002.sql), version 3 adds [migrations/0003.sql](migrations/0003.sql), version 4 adds [migrations/0004.sql](migrations/0004.sql), version 5 adds [migrations/0005.sql](migrations/0005.sql), version 6 adds [migrations/0006.sql](migrations/0006.sql), version 7 adds [migrations/0007.sql](migrations/0007.sql), version 8 adds [migrations/0008.sql](migrations/0008.sql), version 9 adds [migrations/0009.sql](migrations/0009.sql), version 10 adds [migrations/0010.sql](migrations/0010.sql), version 11 adds [migrations/0011.sql](migrations/0011.sql), version 12 adds [migrations/0012.sql](migrations/0012.sql), version 13 adds [migrations/0013.sql](migrations/0013.sql), version 14 adds [migrations/0014.sql](migrations/0014.sql), version 15 adds [migrations/0015.sql](migrations/0015.sql), version 16 adds [migrations/0016.sql](migrations/0016.sql), version 17 adds [migrations/0017.sql](migrations/0017.sql), version 18 adds [migrations/0018.sql](migrations/0018.sql), version 19 adds [migrations/0019.sql](migrations/0019.sql), version 20 adds [migrations/0020.sql](migrations/0020.sql), version 21 adds [migrations/0021.sql](migrations/0021.sql), version 22 adds [migrations/0022.sql](migrations/0022.sql), version 23 adds [migrations/0023.sql](migrations/0023.sql), version 24 adds [migrations/0024.sql](migrations/0024.sql), version 25 adds [migrations/0025.sql](migrations/0025.sql), version 26 adds [migrations/0026.sql](migrations/0026.sql), version 27 adds [migrations/0027.sql](migrations/0027.sql), and version 28 adds [migrations/0028.sql](migrations/0028.sql), version 29 adds [migrations/0029.sql](migrations/0029.sql). Each step's file is named by its version written as four digits, `migrations/NNNN.sql`. Version N is the result of applying `migrations/0001.sql` through `migrations/NNNN.sql`, in order, to an empty database, and `migrations/NNNN.sql` is the step from N-1 to N.
- **Every change to the DDL is a new version**, including one an older reader could tolerate, because a migration step is the only way a change reaches a live store. The step sets `user_version` and inserts its `schema_migrations` row.
- **Every earlier version is migrated forward.** No version is refused for being old, and a step is never removed while a store at the version before it can exist. Removing a step is a decision ([`decisions/README.md`](../decisions/README.md)).
- **A later version is refused.** This runtime never opens a store whose `user_version` is greater than its own, and never downgrades one ([refusals.json](refusals.json), `store_version_unsupported`).
- **`PRAGMA application_id`** is 1331053906 in every version, so a file can be recognized as Overcoil's before its version is read.
- **`schema_migrations`** records every step ever applied to this store with the product version that applied it. It is how a mismatch is explained: the app and the command-line tool can name the Overcoil version the store expects.

## Opening a store

The runtime opens the store once, at startup, after taking the singleton lock and before binding an endpoint ([transport.md](../protocol/transport.md#singleton-startup)). The steps run in this order, and the first that fails is the refusal reported.

1. **Check the path** as [layout.md](layout.md#under-the-application-support-directory) requires: `store_untrusted`.
2. **Create when absent.** When no file exists, or the file is empty, the runtime creates the database and applies every migration in order. The result is a fresh store at the current version with no chain: the `policy` area's first run then generates the key ([chain.md](../policy/chain.md#key-and-head)). A keychain head that already exists beside a fresh store is a chain the store has lost, and verification observes `head_behind`.
3. **Read the header.** A file SQLite does not recognize as a database is `store_corrupt`. A database whose `application_id` is not Overcoil's is `store_foreign`, unless it has `user_version` 0 and no tables, which is an empty database and is treated as absent.
4. **Compare versions.** `user_version` above the runtime's is `store_version_unsupported`.
5. **Check integrity.** `PRAGMA quick_check` must return `ok`: `store_corrupt`.
6. **Migrate when behind.** When `user_version` is below the runtime's: take a backup ([below](#backups)), then apply every pending step inside one transaction, so the store is at the old version or the new one and never between. A failure rolls back: `store_migration_failed`.
7. **Verify the shape.** Every table, index and column the current version's DDL states must exist with the type it states: `store_corrupt`. This is what catches a table dropped by hand or a file from a build that was never released.
8. **Set the connection** as [transactions.md](transactions.md#the-connection) requires, run recovery, and reconcile the directories.

A refused store is closed without a write. The runtime does not start, and reports the reason on standard error, in its log and through `runtime_start_failed`.

### What a refusal never does

- It never creates a new database beside or over an existing one, however broken. An empty store where a chain existed is a lost chain, and it is lockdown, not a fresh start.
- It never deletes, renames or repairs the file. Repair is a person's decision, with the backups in front of them.
- It never opens the store read-only to serve what it can. A store the runtime cannot write is a store it cannot keep consistent, so nothing is served from it.

## Migration steps

A step is a SQL file that SQLite applies as a whole inside the migration transaction.

- **It contains DDL and data moves in SQL**, setting `PRAGMA user_version = N`. The runtime checks that value and inserts the step into `schema_migrations` in the same transaction. It runs nothing outside the transaction: no file moves, no keychain writes, no work the transaction cannot undo. A change that needs such work is a runtime startup task guarded by a marker the step writes, so the step itself stays atomic.
- **It is tested against a store built by the previous steps** and holding representative rows, so a step that loses or mistypes a value fails in a test rather than in a person's store.
- **A step never writes a secret value, a sensitive value or the login-session snapshot into any column**, because a migration is the one moment a table can be rewritten wholesale.
- **A step changes what a JSON column must satisfy only together with the owning area's schema version.** The store holds the documents; their shape is the owner's ([schema.md](schema.md)).

## Output folders

[Version 28](migrations/0028.sql) makes room for [signed output registrations](output-folders.md), which the chain holds and no table does.

- Preserve every path and timestamp from `output_folders` under `legacy_output_folders`. They are inert evidence, never a registration and never input to a result or a scan. Nothing reads the table. Require a fresh [registration](output-folders.md) before linking a new result.
- Rebuild `client_requests` and `setting_lines` with their original keys, constraints and indexes and only the two extended sets. Preserve each row including pending and decided states, notes and failure detail. No proposal becomes effective during migration. Do not rewrite signed records, settings files or result payloads.
- Apply the ordinary backup and transaction rules. Refuse any failed copy or invalid constraint. A failed step leaves version 27 intact and the backup readable. A successful step is refused by a reader supporting only 27.

## Independent schedules

[Version 29](migrations/0029.sql) adds `schedules.eligible_digest`, the version a schedule runs on [without approval](../scheduling/schedules.md#schedules-in-the-command-file) ([decision 0068](../decisions/0068-remember-the-version-a-schedule-runs-on-without-approval.md)). Every earlier row holds null: no schedule ran without approval before it. The step changes no other value, so a schedule its version's approval turned on keeps its state, its pause and its cursor.

## Backups

- **Before every migration**, the runtime writes a copy of the store to `<support>/store/backups/overcoil-v<from>-<instant>.db`, where `<from>` is the version being migrated from and `<instant>` the Unix millisecond it was taken, with `VACUUM INTO`, which produces a consistent single-file copy from a read transaction. The copy has mode `0600`.
- **A backup holds what the store holds and nothing more.** That is: the chain and every replaced chain, principals with their keys, redacted output, normalized results, commitments and masks for sensitive inputs, and every configuration table. It holds no keychain item, so no chain key and no secret value ([layout.md](layout.md#never-persisted)).
- **The two most recent backups are kept.** After a migration succeeds, older backups are deleted. After a failed migration, nothing is deleted, so the backup taken before the failure stays whatever came before it.
- **Backups are never synced or copied to another Mac** while a runtime uses the store they came from, for the same reason the store is not ([layout.md](layout.md#under-the-application-support-directory)).
- **Nothing else is backed up by Overcoil.** Command files and saved examples are the person's, and artifacts and routine state are bounded and reconciled ([layout.md](layout.md)).

## Restoring a backup

A restore is a person's action, taken with the runtime stopped: the backup file replaces `overcoil.db`, and its `-wal` and `-shm` siblings are removed. On the next start the runtime opens the restored file like any other, migrating it forward when it is behind.

An update the person runs restores one backup on its own, when it rolls back (`scripts/update.sh`): the new runtime did not answer after it migrated the store, so the previous runtime, which refuses the migrated store as newer than its own, needs the store from before. It restores only the backup that update's migration took, only when the store's `user_version` is above that backup's version, and only once the new runtime has stopped answering; the migrated store and its `-wal` and `-shm` files are moved beside the backups as `overcoil-update-failed-<instant>.db`, never deleted. A migration that failed rolled back inside its transaction, so the store is left as it is.

What a restore can and cannot do follows from where authority lives:

- **It never reactivates anything by itself.** The restored chain's head is behind the keychain's, so verification observes `head_behind` and Overcoil enters lockdown ([chain.md](../policy/chain.md#lockdown)). Only the person's recovery ends it, and neither resolution brings an approval back: re-trusting the restored store keeps its roots, clients and profiles, resetting keeps nothing, and either way the person approves again what they still want. A restore is therefore never a way to get an old approval back, which is `ARCHITECTURE.md` §4.2's rule for command files applied to the store itself.
- **It never brings back a payload the retention job removed**, because the backup was taken from a store that had already removed it, and it never brings back a secret, because none was ever there.
- **It leaves the file system to reconciliation.** Run directories the restored store does not know are deleted, and artifact rows whose files are gone are marked removed with reason `missing` ([layout.md](layout.md#the-run-directory-over-a-runs-life)).

## Mixed versions

The store's version and the protocol's version are separate, and both are checked. A newer app with an older runtime, or a newer command-line tool, is the `protocol` area's negotiation ([transport.md](../protocol/transport.md#version-negotiation)). A store from a newer runtime is this area's refusal, and the message names the product version `schema_migrations` recorded, so the person knows which Overcoil wrote it.
