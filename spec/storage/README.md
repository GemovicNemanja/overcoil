# Storage

This area specifies where Overcoil keeps what it must not lose, and how: the SQLite store the runtime writes, the directories beside it, what the keychain holds instead, the transactions that decide what is durable before what, how the store's schema changes across versions, what is backed up, and what a retention job may remove. It formalizes `ARCHITECTURE.md` §8.3 and §8.5, with the transaction order of §4.4, §5.5 and §6 and the durable categories the other areas name.

Three rules hold over everything below.

- **One runtime writes.** The store and every directory beside it are written by the runtime process that holds the singleton lock ([transport.md](../protocol/transport.md#singleton-startup)), and by nothing else: not the app, the command-line tool, the MCP adapter or a shim. The one exception is `<support>/clients/`, which clients and the app write and the runtime never reads ([layout.md](layout.md)).
- **The store never holds a secret value.** Chain keys and secret slot values are keychain items ([layout.md](layout.md#the-keychain)). What the store holds about a secret is its slot name, and what it holds about a sensitive input is a keyed commitment or a mask, so a copy of the store, a backup or a diagnostics export carries no value to protect.
- **A store the runtime cannot trust is a store it does not open.** A refusal ([refusals.json](refusals.json)) stops the runtime from starting; nothing falls back to a cached definition, an earlier version or an empty database over existing data ([migrations.md](migrations.md)).

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Store schema | 28 | `PRAGMA user_version` of the database file ([migrations.md](migrations.md#versions)) |

The settings file in the person's folder carries no version, for the reason [settings-file.md](settings-file.md#where-it-is-and-when-it-is-read) gives. Versions 1 to 27 are migrated forward ([migrations.md](migrations.md#versions)). The database file also carries `PRAGMA application_id` 1331053906, which says the file is Overcoil's and nothing about its version.

## Contract

The documents state behavior:

| Document | States |
|---|---|
| [host-cleanup.md](host-cleanup.md) | Which server in an agent host's configuration is Overcoil's, how it is added and removed, the two backups, and cleanup after disconnection or during uninstall |
| [layout.md](layout.md) | Every path under the application-support directory and who writes it, the keychain items, and what is never persisted |
| [schema.md](schema.md) | Why the schema is stated as DDL, the conventions every table follows, which module owns which table, the categories, and how JSON columns keep their owners' shapes |
| [transactions.md](transactions.md) | The connection settings, every named transaction and what it makes durable before what, the order between the store, the keychain and the file system, and what startup recovery settles |
| [migrations.md](migrations.md) | Versions, how a store is opened and checked, forward-only migration, refusal of downgrades and corrupt stores, backups and restores |
| [retention.md](retention.md) | The retention limits, when the job runs, what it may remove and what it never touches |
| [runtime-log.md](runtime-log.md) | The runtime log in the account's log folder: where it is, its entries and what an entry never holds, rotation, why a failed write stops nothing, who reads it and how uninstall removes it |
| [output-folders.md](output-folders.md) | Signed output registrations, path identity, discovery exclusions and recovery |
| [output-folder-settings.schema.json](output-folder-settings.schema.json) | Output section of the settings file, activated with its reader |
| [settings-file.md](settings-file.md) | The settings file in the person's folder: where it is and when it is read, its keys, sections, comment blocks and scopes, how values from several scopes combine, how a safety value in it becomes a proposal the signed chain decides, validation, size and a broken file, what the runtime writes into it, what agents get, and what stays out of it |

The DDL and the registries are the single source for every shape and every mapping. The documents link to them and never restate them.

| File | Defines |
|---|---|
| [eligibility-settings.json](eligibility-settings.json) | Catalogue changes for schedule and button eligibility under the [upgrade rules](settings-file.md#eligibility-upgrade) |
| [settings.json](settings.json) | The settings catalogue: every key of the settings file with its class, type, default, scopes, how scopes combine, its comment block and the source of its decision, and every value that can't safely change, with the reason |
| [settings-file.schema.json](settings-file.schema.json) | The settings file's shape, generated from the catalogue: each key's type, meaning and the default the runtime uses today, and the scope sections |
| [migrations/0001.sql](migrations/0001.sql) | Every table, column, constraint and index of schema version 1, as the SQL that creates it. Each later version adds `migrations/NNNN.sql`, its version N written as four digits, the step from version N-1 to N |
| [migrations/0002.sql](migrations/0002.sql) | Version 2: the `adoption` origin of `command_revisions` |
| [migrations/0003.sql](migrations/0003.sql) | Version 3: the `app` kind of `principals`, for the app principal's row |
| [migrations/0004.sql](migrations/0004.sql) | Version 4: a principal's name no longer unique across every principal ever made, so a rejected, expired or revoked name can be enrolled again; the note on a rejected enrollment |
| [migrations/0005.sql](migrations/0005.sql) | Version 5: the cause of a blocked occurrence |
| [migrations/0006.sql](migrations/0006.sql) | Version 6: whether a run started from empty routine state, and the last measurement of each command's state directory |
| [migrations/0007.sql](migrations/0007.sql) | Version 7: which verifications are proposal verifications |
| [migrations/0008.sql](migrations/0008.sql) | Version 8: the exit codes each run's command accepts |
| [migrations/0009.sql](migrations/0009.sql) | Version 9: when the person answered a run's confirmation |
| [migrations/0010.sql](migrations/0010.sql) | Version 10: the running cap the person sets |
| [migrations/0011.sql](migrations/0011.sql) | Version 11: flows. A step run's `flow` requester, a flow's `composed` result and the `flow_ended` removal of an artifact; one dispatch record per poll attempt; and the rows a flow's run resumes from: its deadline and captured sources, step instances, step runs' parentage, poll attempt records, offers and leases |
| [migrations/0012.sql](migrations/0012.sql) | Version 12: whether a run is a flow's own run, recorded at its request |
| [migrations/0013.sql](migrations/0013.sql) | Version 13: when lockdown stopped a flow's run |
| [migrations/0014.sql](migrations/0014.sql) | Version 14: whether a run's outputs were accepted, and what a step run reported for its flow |
| [migrations/0015.sql](migrations/0015.sql) | Version 15: when each poll attempt started on the flow's clock |
| [migrations/0016.sql](migrations/0016.sql) | Version 16: whether the person keeps the Mac awake while something runs |
| [migrations/0017.sql](migrations/0017.sql) | Version 17: when a decision that appends no record consumed its presence challenge, and the run a per-run confirmation's challenge was issued for |
| [migrations/0018.sql](migrations/0018.sql) | Version 18: the clients' requests for a decision only the person makes |
| [migrations/0019.sql](migrations/0019.sql) | Version 19: the position in its command file of the entry each schedule holds |
| [migrations/0020.sql](migrations/0020.sql) | Version 20: the one-time move of the schedules stored apart from the files into them |
| [migrations/0021.sql](migrations/0021.sql) | Version 21: the one-time move of the Raycast exports into the command files |
| [migrations/0022.sql](migrations/0022.sql) | Version 22: a client's requests for a command folder and for reduced retention |
| [migrations/0023.sql](migrations/0023.sql) | Version 23: the Stream Deck plugin's kind of client, and the commands its keys name |
| [migrations/0024.sql](migrations/0024.sql) | Version 24: a client's requests to import saved secrets from a file and to save a typed value |
| [migrations/0025.sql](migrations/0025.sql) | Version 25: the title each run's command declared at the revision the run names |
| [migrations/0026.sql](migrations/0026.sql) | Version 26: the problem log, one row per refused decision, refused or failed run and blocked occurrence an agent may read to fix it |
| [migrations/0027.sql](migrations/0027.sql) | Version 27: `setting_lines`, what the runtime last read of each safety line of the settings file and the change proposed from it |
| [migrations/0028.sql](migrations/0028.sql) | Version 28: the request kind and setting scope of [output folders](migrations.md#output-folders), and the unsigned output paths kept as evidence |
| [migrations/0029.sql](migrations/0029.sql) | Version 29: the version a schedule [runs on without approval](migrations.md#independent-schedules) |
| [tables.json](tables.json) | Every table with its owning module, owning area, category, what retention prunes, and the schema each JSON column's content follows |
| [crash-points.json](crash-points.json) | Every named point at which the runtime may be killed, the transaction it sits in, what a restart finds and what recovery settles |
| [refusals.json](refusals.json) | Every reason the runtime refuses to open a store, what it observed and what it leaves behind |

## Outside this area

- The shapes stored in JSON columns: the policy record, prepared invocation, confirmation, dispatch record and presence challenge are the `policy` area's; result files, verification records and repair packages the `results` area's; profiles the `environment` area's; run, error, chunk and principal objects the `protocol` area's; the schedule object the `scheduling` area's. [tables.json](tables.json) names the schema for each column.
- What a gate reads and what it decides: the `policy` area. This area fixes only that the reads and the decision share one transaction.
- Occurrence identity, the cursor rule, missed-run policy and the meaning of a schedule's states: `spec/decisions/0001` and the `scheduling` area. This area fixes the tables and transactions that hold them.
- The layout of a run directory, the artifact admission rules and the routine state directory: the `results` area. This area fixes when those directories are created and removed.
- The keychain mechanism that restricts items to Overcoil's signed executables, and the non-interactive lookup: `spec/decisions/0002` and `0003` and the `policy` area's [gates.md](../policy/gates.md#keychain-reads-on-a-dispatch-path).
- What a flow's run does at each step, the reasons its steps settle with and what it reports: the `policy`, `protocol` and `results` areas ([flows.md](../policy/flows.md)). This area fixes the rows a flow's run resumes from after a restart, the transactions that write them and their crash points ([transactions.md](transactions.md#flows)).
- Discovery, root scanning and identity conflicts (`ARCHITECTURE.md` §8.1) have no area of their own. The catalogue tables here hold what `ARCHITECTURE.md` §8.1 and §8.2 and the `protocol` area's catalogue operations need, and nothing more.

## Fixtures

Each manifest in `fixtures/` holds cases in the form [spec/README.md](../README.md#fixtures) defines. Settings use `text`. The other inputs use `json`. Host cleanup uses disposable host files.
For database cases a test builds the store from the DDL, applies the event and compares the outcome. No case needs a stored database file. Database cases record the schema version the way a store does, in `user_version`.

| Manifest | Covers | A test compares |
|---|---|---|
| [`preferences.json`](fixtures/preferences.json) | Settings text read for different commands, folders, clients and schedules | Resolved preferences and individual line problems |
| `host-cleanup.json` | Adding and removing Overcoil's server in an agent's settings, disconnect and uninstall | Which bytes and backups change, and what each removal answers |
| `output-folders.json` | Joint setup, requests, presence, exclusion and containment | Verified changes, effects on disk, rechecks and preserved links |
| `opening.json` | Stores at a path against the opening procedure: absent, current, older, newer, foreign, corrupt, untrusted, and a migration that fails | Whether the store opened, its version afterwards, the refusal reason, whether a backup was made, and that a refused store's bytes are unchanged |
| `retention.json` | Runs, artifacts and deduplication records against the limits, with small limits per case so the boundaries read plainly | Which payloads are removed and which stay, in the order the job decides them, and that every row the job never touches is still there |
| `flows.json` | Rows of the flow tables written to a fresh store, against the rules their constraints hold: one claim per identity, one run in flight per instance and per poll, one offer per instance, one holder per lease integer, and the members that go together | Whether each row is accepted, and the first one the store refuses |

The crash points in [crash-points.json](crash-points.json) are walked, not repeated as cases: a test kills the runtime at each named point, restarts it, and checks the state the registry names for that point.

[fixtures/README.md](fixtures/README.md) describes each manifest's members.
