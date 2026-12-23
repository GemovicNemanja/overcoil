# Schema

The store's shape is stated once, as the SQL that creates it: [migrations/0001.sql](migrations/0001.sql) for version 1, then each later step, through [migrations/0029.sql](migrations/0029.sql) for version 29. [tables.json](tables.json) is the registry of what each table is: which module owns it, which area gives its rows their meaning, which category it falls in, what retention may prune, and which schema each JSON column follows. This document states what neither can.

## Why DDL

The shape of a relational store is more than the shape of its rows. Primary keys, uniqueness, foreign keys, check constraints, triggers and indexes decide what a transaction can and cannot do, and SQLite itself enforces them. DDL states all of that in one text that SQLite checks, a test applies verbatim, and a reviewer reads without translation. A JSON Schema could describe the rows and nothing else, and a second representation would drift from the first. So the DDL is the single source, and the JSON documents stored inside columns keep the JSON Schemas of the areas that own them.

The DDL is executable: a store at version N is exactly what applying `migrations/0001.sql` through `migrations/NNNN.sql`, with N written as four digits, in order to an empty database produces ([migrations.md](migrations.md#versions)). A test compares a live store's `sqlite_master` with that.

## Conventions

Every table follows the conventions the DDL states at its head: STRICT tables, instants as integer Unix milliseconds in UTC, JSON as canonical bytes, identifiers exactly as the protocol writes them, hashes as 64 lowercase hexadecimal digits, flags as 0 or 1, and payload columns that become NULL when retention removes the payload while the row stays.

Two consequences are worth saying:

- **Times sort as integers.** The protocol's time string sorts wrongly when one value carries a fractional part and another does not, so the store never orders by a time string. A time column converts to the protocol's string without loss, because that string carries at most millisecond precision.
- **A JSON column's content is checked against its owner's schema when it is written**, so the store never holds a document that its area would refuse. The DDL checks only that the column holds JSON.

## Categories

[tables.json](tables.json) puts every table in one of five categories. They decide how a table is protected, what happens when it is lost, and what retention may do.

| Category | Loss means | Retention may |
|---|---|---|
| `authoritative` | Lockdown, because the chain's head no longer matches the keychain ([chain.md](../policy/chain.md#lockdown)) | Nothing |
| `evidence` | Shown as history loss, never as a grant or a success (`ARCHITECTURE.md` §4.6) | Remove payload columns, or, where the registry says `rows`, the rows of a payload table |
| `configuration` | The person sets it again in the app | Nothing |
| `rebuildable` | The next scan rebuilds it, changing no approval (`ARCHITECTURE.md` §8.3) | Replace rows as scans do |
| `transient` | Nothing, once the lifetime has passed | Remove rows past their lifetime |

## Who owns which table

The `owner` in the registry is the `ARCHITECTURE.md` §2.2 module whose code writes the table. Ownership decides where a change to a table is made and tested, not who may read it: every module reads through the `store` crate, and the runtime process is the only writer of all of them ([README.md](README.md)).

- **`store`** owns the chain, the challenges its records consume, and the migration history. It exposes the append and verify operations the `policy` area defines, and no other module writes a policy record.
- **`runtime`** owns principals and enrollments, the clients' requests, the problem log, the move of the Raycast exports into the files, deduplication, runs and their confirmations and dispatch records, verifications, repair packages, schedules and occurrences, review notes, every configuration table, and what a flow's coordinator writes: a flow's run past its boundary, its captures, step instances, step runs' parentage, poll attempt records, offers and leases ([transactions.md](transactions.md#flows)).
- **`engine`** owns what a process left behind: output chunks, results and artifacts.
- **`catalogue`** owns the cache, observed revisions and tombstones.
- **`integrations`** owns the Raycast export manifest.

## The chain in the store

The `policy` area defines the record and how a chain verifies ([chain.md](../policy/chain.md)). The store holds it as `policy_chains` and `policy_records`.

- **A record is stored as the canonical bytes it was hashed over**, so `record_hash` is `SHA-256(record_json)` and the chain can be verified from the rows alone. `kind` is generated from the record, never written.
- **At most one chain is current**: the row of `policy_chains` whose `replaced_at` is NULL, which the partial unique index enforces. Recovery closes the current chain by setting `replaced_at` and `replaced_cause`, then starts a new one whose record 1 is the `integrity_recovery` payload ([chain.md](../policy/chain.md#recovery)), in one transaction ([transactions.md](transactions.md#append)).
- **A replaced chain is evidence.** Its rows are never deleted or verified again as a chain, and grant nothing; a recovery that re-trusts the store copies those that are not approvals into the new chain, whose own codes are what verify. The runtime reads the replaced chain's rows once more only to offer unchanged commands for re-approval, checking each row it reads on its own ([chain.md](../policy/chain.md#unchanged-commands-after-a-re-trust)). A `dispatch_records` row names the chain and head it relied on, so a run's basis stays readable after a recovery.
- **What is not in the chain stays out.** Confirmations, dispatch records, scope uses, run history, output and artifacts are separate tables, as `chain.md` requires; losing or editing them grants nothing. So are `schedule_moves` and `schedule_moves_left`, the record of the one-time move of the schedules into the files: the approval a moved file carries over rests on the chain's `file_move` record alone ([schedules.md](../scheduling/schedules.md#moving-existing-schedules-into-the-files)), and the tables only mark the move done and name the schedules it removed. `raycast_moves`, the record of what the one-time move of the Raycast exports into the files did, decides nothing: the approval a written file keeps is carried over by the move's `file_move` record in the chain ([approval.md](../policy/approval.md#buttons)). `setting_lines`, what the runtime last read of each safety line of the settings file and the change proposed from it, decides nothing either: a safety value is in force only through its `setting_change` record ([settings-file.md](settings-file.md#safety-values-the-file-asks-the-chain-decides)), so a row edited by hand at most asks the person again or forgets to. `key_records`, the commands Stream Deck keys have named, only ever makes a command need approval ([stream-deck.md](../export/stream-deck.md#key-records)); like the export manifest, it is a record outside the chain that condition 4 of the no-approval rule reads, so where `approval.needed_when.button` is true a row removed by hand lets that command run without approval again, which the store's file permissions alone guard against, as they guard the manifest ([approval.md](../policy/approval.md#commands-that-need-no-approval)).

## Presence challenges

`presence_challenges` holds each challenge the runtime issued ([presence.md](../policy/presence.md)).

- **A challenge is consumed one way.** A record consumes it through `consumed_by_chain_id` and `consumed_by_seq`.
  A decision that appends no record also sets `consumed_at`: `decision.secret_set`, `decision.secret_remove`, and `decision.confirm_run` for a run whose run setting in force is `touch_id`. The CHECK keeps the two apart.
- **A row with either set is consumed.** Retention's pruning of unconsumed challenges ([retention.md](retention.md#the-job)) and the restart's deletion of them ([transactions.md](transactions.md#recover)) leave it.
- **`run_id`** names the run a `decision.confirm_run` challenge was issued for. It is null for every other challenge, and a record never consumes a challenge that names a run.

## Facts that live in one place

Several facts could be written in two tables. Each has one home, and the other place reads it.

| Fact | Home | Not repeated in |
|---|---|---|
| Whether a principal is enrolled or revoked, and its capabilities and writable roots | The chain's `client_enrollment`, `capability_grant` and `revocation` records | `principals`, which holds only what the chain lacks: the key, the claims and the creation time |
| Schedule enablement, independent pauses and current authority | [Eligibility](../policy/eligibility.md) from current files and signed policy, with `schedule_enablement` records for pauses and resumptions | `schedules` holds operational state, position, pause cause, activation boundary, cursor and, in `eligible_digest`, the version a schedule last ran on without approval, which grants nothing. No synthetic admission |
| A root's name and path | The chain's `root_registration` records | `catalogue_entries`, `runs` and `tombstones`, which carry the `root_id` |
| A profile's content at a revision | `profile_revisions` | `profiles`, which names the current revision and its preset origin |
| A run's request ID during the deduplication window | `request_dedup`, which the window prunes | `runs.request_id`, which stays with the run as history after the window closes |
| Whether a command may have parallel runs | The chain's `command_settings` records | `command_settings.allow_parallel_runs`, which no transaction writes and nothing reads |
| Which runs post a notification when they finish | The [notification preferences](../policy/decisions.md#notifications) | The chain's `finish_notification` records, which an earlier release appended and nothing posts by, and any table |
| A record's payload kind | The record's own JSON | `policy_records.kind`, a generated column |
| The retention limits in force | The chain's `retention_settings` and `setting_change` records, or the settings catalogue's defaults ([retention.md](retention.md#limits)) | The `settings` and `command_settings` rows' limits and `metadata_only`, which an earlier release wrote and which no transaction writes and nothing reads now |
| The running cap | The settings file's `runs.at_the_same_time` ([settings-file.md](settings-file.md)) | The `settings` row's `running_limit`, which an earlier release wrote and which no transaction writes and nothing reads now, and the chain |
| Whether the Mac is kept awake while something runs | The settings file's `runs.keep_mac_awake` ([settings-file.md](settings-file.md)) | The `settings` row's `keep_awake`, which an earlier release wrote and which no transaction writes and nothing reads now, and the chain |
| A flow's child pins, step grants and verdict, and every re-acknowledgment | The chain's `admission` records, in their `flow` member ([flows.md](../policy/flows.md#what-a-flows-approval-binds)) | Any table |
| Whether a run is a flow's own run | `runs.flow`, written when the run is requested | `flow_runs`, which holds a flow's run only once it passed its boundary |
| The title a run was requested under | `runs.title`, written with the run's row from the catalogue's title for the revision the run names | `catalogue_entries.title`, which holds the title of the command's latest observed revision and changes with the file |
| When lockdown stopped a flow's run | `flow_runs.lockdown_stopped_at`, written once by [flow.lockdown](transactions.md#flowlockdown) | The runtime's own reading of when it observed the lockdown, which `runtime.status` reports and which no restart or recovery keeps |
| The pins a flow's run relied on | Its dispatch record's prepared invocation, in `children` | `flow_captures`, which names only the revision of each child the boundary captured |
| Which running flows a withdrawn requester let finish | The `running_flows` member of the withdrawing `revocation` or `schedule_enablement` record ([flows.md](../policy/flows.md#a-withdrawn-requester)) | Any table |
| A step run's latest attempt, its handed-off run and an instance's offer | `flow_step_runs` and `offers`, which name their instance | `flow_steps`, which holds only the run in flight, in `active_run_id` |
| An offer's reason | Its instance's `reason` | `offers` |
| The run taken from an offer | `offers.taken_run_id` | `runs` |
| A problem's code, message, details and next step, for a run or an occurrence | The run's `rejection_json`, state and process outcome columns, and the occurrence's `reason` and run | `problems`, which names the run or the occurrence and holds an error object only for a refused decision, which has no other home ([operations.md](../protocol/operations.md#problems)) |
| The command a problem is about | The run's `command_id`, the schedule's, or the command the refused decision named | `problems.command_id`, written once with the row from that home as an index for filtering and resolution, and never changed |
| Who holds a detached hand-off's key, and how many hand-offs count against its step's caps | The detached runs' `flow_step_runs` and `runs` rows and the offers' rows, read in the transaction that decides ([transactions.md](transactions.md#stephand_off)) | Any key or counter table |

## Reading the tables from the outside

Nothing but the runtime opens the file ([README.md](README.md)). `doctor`, the app and the command-line tool learn what the store holds through the protocol, and a diagnostics export is built by the runtime from the tables and excludes source, inputs and output unless the person includes them (`ARCHITECTURE.md` §8.5).
