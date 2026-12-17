# Storage fixtures

Conformance cases for opening a store, for retention and for the flow tables, schema version 21. The manifests and input forms follow [spec/README.md](../../README.md#fixtures), and every case has a `name`, a `covers` naming the rule it proves, an `input` and an `expected`.

Every input takes the `json` form. A case never ships a database file: it says how to build one, and a test builds it from [migrations/0001.sql](../migrations/0001.sql) and the later steps the case names. That keeps the DDL the one source of the store's shape, and keeps every case readable.

## `opening.json`

A store at a path, opened by a runtime. `input.json` has:

- `store`: `"absent"`, `"empty"` for a zero-length file, `"bytes"` with `content` for a file that is not a database, or an object with `apply_through` (the last migration step to apply), `user_version` and `application_id` to set afterwards, `drop_tables` to drop afterwards, `mode` as an octal string, and `symlink` for a path that is a symbolic link to such a store.
- `runtime`: `schema_version`, the version this runtime creates. The shipped steps come first; when it is above the last of them, the test supplies trivial steps up to it, and `migration_fails` makes the last one fail.

`expected` has `opened`, `reason` (a name from [refusals.json](../refusals.json), or null), `user_version_after` (null when the path holds no database afterwards), `backup_made`, and `unchanged`, which says the file's bytes are the same after the attempt as before it.

## `retention.json`

The retention job against one store, at one instant. `input.json` has:

- `now`, an instant in Unix milliseconds.
- `limits`: `run_max_age_ms`, `run_max_count`, `run_max_output_bytes`, `dedup_window_ms`, the global values the case runs against. They are per case so the rules can be shown with small numbers; the values Overcoil uses are in [retention.md](../retention.md#limits).
- `command_settings`: per command, any of `run_max_age_ms`, `run_max_count`, `run_max_output_bytes`: the command's own retention decision, which only tightens the global limits.
- `runs`: each with `run_id`, `command_id`, `state`, `ended_at`, `output_bytes` (the captured bytes of both streams), `has_payloads`, and `artifacts`, each with `path` and `expires_at` (null when protected).
- `dedup`: each with `request_id` and `submitted_at`.

`expected` has `payloads_removed`, the run IDs that lose their output and result, in the order the job decides them; `artifacts_removed`, as `run_id` and `path`; `dedup_removed`, the request IDs; and `rows_deleted`, which is always the list of tables whose rows the job deleted, so a case that removes everything still shows that no evidence row went with it.

## `flows.json`

Rows of the flow tables against the constraints that hold them to the rules of [transactions.md](../transactions.md#flows). `base` lists rows every case writes first: a flow's run past its boundary, a step run in flight, a poll's run with an ended attempt, two pending fan-out items, and an offering step with its open offer. A case's `input.json` has `rows`, written after them in order. Each row names its `table` and its column `values`, each text, an integer or null, and is inserted; a column whose name ends in `_hex` is the column without the suffix, written as the bytes its hexadecimal gives. A row with `set` and `where` in place of `values` is an update of the rows whose columns equal `where` to the values in `set`. `expected` has `refused_at`, the index of the first row the store refuses, every row before it accepted, or null when every row is accepted; and `constraint`, the kind of constraint that refuses it, `check`, `unique`, `primary_key` or `trigger`, or null. The cases cover what one constraint holds together; which values each constraint admits is checked against the lists the `protocol` and `results` areas define, which no case repeats.

## Crash points

[crash-points.json](../crash-points.json) is a registry, not a manifest. A test walks it: for each point it drives the runtime to that point against a store built from the DDL, kills the process there, restarts, and checks the state the registry names. The `policy` area's `recovery.json` covers the same restart from the run's side; the registry here adds every transaction of the store, the keychain and the file-system orderings, and the scheduling consequences. The points of the flow transactions are walked the same way, each transaction the flows section of [transactions.md](../transactions.md#flows) names with its points.

The fixtures are harmless. No case runs a command, opens a keychain, or names a real home folder; paths sit under a fixture support directory, and the only bytes a case supplies are a short string that is not a database.
