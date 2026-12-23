# Storage fixtures

Conformance cases for settings, agent configuration cleanup, output folders and the database (opening, retention and the flow tables, schema version 21). The manifests and input forms follow [spec/README.md](../../README.md#fixtures), and every case has a `name`, a `covers` naming the rule it proves, an `input` and an `expected`.

Every store input takes the `json` form. A case never ships a database file: it says how to build one, and a test builds it from [migrations/0001.sql](../migrations/0001.sql) and the later steps the case names. That keeps the DDL the one source of the store's shape, and keeps every case readable.

## `preferences.json`

`input.text` is the settings file. Each entry in `expected.reads` supplies a `scope` object
and the resolved `values` by dotted key. The identities in those scopes are the ones the
runtime knows. `expected.problems` lists each rejected line as member, line number and reason
in reporting order. These cases exercise [resolution](../settings-file.md#precedence).
The consumers test what happens at the point where they use the value.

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

## `host-cleanup.json`

Adding and removing Overcoil's server in a disposable login home ([host-cleanup.md](../host-cleanup.md)). `input.json` has:

- `host`, `claude-code` or `codex`. A case with no `source` holds for either host.
- `action`: `connect`; `disconnect`, once its revocation is committed; `settings`, a disconnection an accepted settings page made; `retry`, a removal tried again; `uninstall`, or `remove-data` for one with `--remove-data`.
- `source`, the file's bytes just before the action. Without it, a file its person wrote, and for every action but `connect` the server Connect adds to it, run by `/Applications/Overcoil.app`. `{home}` stands for the login home, here and in `expected`.
- `events`, in order: what happened before the action, or for `save-during-edit` another program's save just before the edited file takes its place.

`expected` has `outcome`, a name for what was observed and never a wire code: `added`, `removed`, `absent`, `different` for a server that isn't Overcoil's, `unclear` for a file that can't be edited, `backup` for a copy that couldn't be made, `skipped` when a step before the removal decided against it, and `manual` when no app is left to do it. `file` is the file's bytes afterwards, or `unchanged`, `absent`, `with-entry` or `without-entry` for the source with or without the server, and `saved-with-entry` or `saved-without-entry` for the other program's version. `latest` is the removal copy: the `source`, the `saved` version, or `unchanged`, absence included. `backups` counts the two copies, and `data` says what became of Overcoil's own data. In every case the first copy, the file's permissions and a link at its path stay, and no staged file is left.


## Crash points

[crash-points.json](../crash-points.json) is a registry, not a manifest. A test walks it: for each point it drives the runtime to that point against a store built from the DDL, kills the process there, restarts, and checks the state the registry names. The `policy` area's `recovery.json` covers the same restart from the run's side; the registry here adds every transaction of the store, the keychain and the file-system orderings, and the scheduling consequences. The points of the flow transactions are walked the same way, each transaction the flows section of [transactions.md](../transactions.md#flows) names with its points.

The fixtures are harmless. No case runs a command, opens a keychain, or names a real home folder; paths sit under a fixture support directory, and the only bytes a case supplies are a short string that is not a database.

## `output-folders.json`

Exercise the [registration boundary](../output-folders.md) with a disposable volume and injected identity, presence, requests and chain failures. Each case starts independently. Unless setup is named, the command root is `/work`, the registered output is `/work/Output`, and both exist. The volume has an unrelated directory `/outside`. Use synthetic files and a controllable clock. Perform `steps` in order. Observe exactly the named consequences under `expected`, checking that other registrations, files and results stay unchanged. The [protocol examples](../../protocol/fixtures/output-folders.json) exercise the public shapes separately.

For the creation and subsequent removal case, `anchor` and `folder` supply the directory identity inputs [in canonical order](../output-folders.md#registration-and-identity). Compare the payloads before signing and both presence fingerprints. The initial assertion binds the approved review and cannot attest to the identity of a directory that does not exist yet.
