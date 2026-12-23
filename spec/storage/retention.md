# Retention

Bounded metadata is kept; payloads follow retention (`ARCHITECTURE.md` §8.5). This document states which columns and files are payloads, the limits, when the retention job runs, what it removes, in what order, and what it never touches. [tables.json](tables.json) marks every payload column and every table whose rows a job may remove.

## Metadata and payloads

A run's row, its dispatch record, its confirmation, its occurrence, its result diagnostics and its artifact rows are metadata: they say what was asked, decided, observed and produced, and they stay for as long as the store exists. A payload is the content: captured output, the normalized result document, artifact bytes, a repair package and the bytes of a source revision. When a payload is removed, its column becomes NULL or its rows are deleted, the matching `_expired_at` column records when, and every surface that asks for it gets `payload_expired` with the metadata intact ([errors.json](../protocol/errors.json)).

| Payload | Where | Removed by |
|---|---|---|
| Captured output | `output_chunks` rows | Deleting the rows; `runs.last_output_seq` and the byte counts stay |
| Result document, a flow's run's flow result included | `run_results.result_json` | NULL, with `result_expired_at` |
| A service's readiness value | `flow_step_runs.ready_json` | NULL, with the run's output and result; `ready_at` stays |
| What a step run that isn't detached reported for its flow: its accepted outputs and its deliverables | `flow_step_runs.outputs_json` and `deliverables_json` | NULL when its flow's run ends ([transactions.md](transactions.md#flowsettle)) |
| Artifact bytes | Files under `<support>/runs/<run id>/artifacts` | Deleting the file, with `removed_at` and `removal_reason` on the row |
| Repair package | `repair_packages.package_json` | NULL, with `package_expired_at` |
| Source revision bytes | `command_revisions.source` | NULL, with `source_expired_at`; `source_bytes` stays |

`runs.payloads_expired_at` is set when a run's output and result are both gone.

## Limits

The first five limits, and metadata only below, are safety keys of the settings file ([settings.json](settings.json)), and each one's value in force is the latest signed record that sets it for its scope: a `retention_settings` the person decided in the app ([decisions.md](../policy/decisions.md#decisionretention)), or a `setting_change` the settings file asked for ([settings-file.md](settings-file.md#safety-values-the-file-asks-the-chain-decides)). A `retention_settings` sets every limit of its scope at once, null putting back the default or the global value. A store whose chain holds neither runs at the defaults below, which are the catalogue's. The file never sets a limit by itself: a line asking for less waits for Touch ID like one asking for more, since what it removes can't come back, and nothing is removed until its record exists. The `settings` and `command_settings` rows an earlier release wrote are no longer read or written.

| Limit | Default | Applies to |
|---|---|---|
| Run payload age, `retention.run_payload_age_days` | 30 days after `ended_at` | Output and result of every terminal run; a repair package, after `created_at`; an unprotected source revision, after `first_observed_at` |
| Run payload count, `retention.run_payload_count` | The newest 100,000 terminal runs | Output and result |
| Captured output budget, `retention.output_budget` | 1,073,741,824 bytes across the runs whose payloads are kept | Output and result |
| Artifact expiry, `retention.artifact_expiry_days` | 30 days after admission | Artifact bytes; the `results` area sets `expires_at` at admission ([run-directories.md](../results/run-directories.md#what-an-artifact-carries)) |
| Artifact budget, `retention.artifact_budget` | 1,073,741,824 bytes | Enforced at admission by the `results` area, which refuses rather than evicts; the job only removes what has expired |
| Deduplication window | `runs.request_dedup_hours` from `submitted_at`, inclusive through the cutoff | `request_dedup` rows ([envelopes.md](../protocol/envelopes.md#request-ids-and-deduplication)) |
| Problem lifetime | The settings file's `problems.keep_days` days after `recorded_at`, 30 by default: a preference no decision or table holds ([settings.json](settings.json)) | `problems` rows, resolved or not ([operations.md](../protocol/operations.md#problems)) |

- **Whichever comes first.** A run's output and result are removed when any of the age, count or budget limits no longer covers it.
- **Per command.** A command's own value of the age, count or budget limit, or of the artifact expiry, applies to its runs where it is lower than the global one: a value larger than the global one has no effect, and the job uses the smaller of the two. The one exception is a looser value the person approved for that command from its line in the settings file, which applies to it alone while the admission generation it was approved with is the command's current one ([settings-file.md](settings-file.md#precedence)): it holds the command's runs in place of the global value, and the global count and budget, which every other command shares, leave those runs out. The command's age limit applies to its repair packages and its revisions too. Agents have no operation that sets either: the person decides in the app, or approves the file's line with Touch ID.
- **Metadata only.** A command with `retention.metadata_only` true in force, its own value or the global one, stores no payload at all: the finish transaction writes its artifact rows already removed with reason `metadata_only`, its result as expired, and no output chunk ([transactions.md](transactions.md#finish)). Byte counts, result state and diagnostics are kept, so the run is still a full record of what happened. The setting as it stood when the run started decides, so a run's output and its finish follow the same one; `run.output`, `result.get` and `artifact.read` answer `payload_expired` for such a run. A step run that isn't detached still records what it reported for its flow, which the flow's later steps and its outputs read ([result-file.md](../results/result-file.md#outputs)), until its flow's run ends.
- **Source revisions.**
  A revision's bytes are kept while any of these holds: it is the current revision of its command in the catalogue; it is the `full_file_revision` of the command's current admission generation; a tombstone names it; a run whose payloads are kept names it; or a flow's run that has not ended captured it ([transactions.md](transactions.md#flowdispatch)). Every other revision's bytes follow the run payload age limit, counted from `first_observed_at`. Only a verified chain says which admission is in force, so a store in lockdown removes no revision's bytes. The row stays, so `command.revisions` still lists it and `command.source` answers `payload_expired` for it.

## The job

The retention job applies the limits in force on the chain, and only a verified chain says what they are: while the store is in lockdown it removes no run's output or result, no repair package, no artifact and no revision's bytes, and admission keeps a run's files under the largest budget and expiry the catalogue allows, so nothing the person may have decided to keep goes before the chain verifies again. Deduplication records, problems and presence challenges, which no retention key covers, follow their limits in lockdown too.

The retention job runs on the writer connection, in batches, each batch one transaction followed by the file deletions it recorded ([transactions.md](transactions.md#retention)). A batch removes the payloads of at most 500 runs, and the job runs batches until none is due. It runs:

- for artifacts alone, before each run's artifacts are admitted ([run-directories.md](../results/run-directories.md#admitting-artifacts));
- at startup, after recovery and directory reconciliation;
- after every finish transaction, for the finished run's command and the global limits;
- after a decision appends a record that changes a limit: `decision.retention`, and `decision.settings` approving a page with a `retention.*` key;
- 24 hours after it last ran, on the runtime's clock, for the age limits.

Its order, for the run payloads:

1. Take every terminal run whose payloads are not yet expired, except a step run that isn't detached and whose flow's run has not ended, ordered by `ended_at` descending, then `run_id`.
2. Walk the list. A run keeps its payloads while it is within the age limit, within the count, and the captured bytes of it and every run kept before it fit the budget, under both the global limits and its command's. The first run that fails a limit loses its payloads and spends that scope, global or its command's: every later run in a spent scope loses too, even one whose own bytes would fit, so a later run that fits its own command's tighter limits still loses when a global limit is already spent.
3. For each run that loses: delete its `output_chunks`, set `run_results.result_json` NULL and, for a service's run, `flow_step_runs.ready_json` NULL, and set the `_expired_at` columns and `payloads_expired_at`.

Then, in the same batch: repair packages past the age limit; artifacts whose `expires_at` has passed, marked `expired`; `request_dedup` rows past the window; `problems` rows past their lifetime, as the settings file's latest read gives it; unconsumed `presence_challenges` rows past `expires_at`; source revisions no longer protected. Commit, then delete the marked files, then delete a run directory whose artifacts are all removed, then delete Fix with's file, `<support>/fixes/<run id>.json`, and any `<run id>.json.partial` beside it, of every run that lost its payloads in the batch and of every run whose repair package expired in it ([fix-handoff.md](../policy/fix-handoff.md#what-is-handed-over)).

## What the job never touches

- **Rows of any table** other than `output_chunks`, `request_dedup`, `presence_challenges` and `problems`. A run, a dispatch record, a confirmation, an occurrence, a skipped group, a verification, a tombstone, a review note and a policy record are never deleted by retention, at any age, at any count.
- **Schedule cursors and the chain.** History pruning never moves a cursor and never reaches `policy_records` (`spec/decisions/0001`, `ARCHITECTURE.md` §8.5).
- **A protected artifact**, whose `expires_at` is NULL, or one the person already removed.
- **The payloads of a step run that isn't detached and whose flow's run hasn't ended**, which step 1 leaves out, so a later step can still read what it reported. When the flow's run ends, the commit that ends it removes the artifacts `keep` doesn't keep with reason `flow_ended` ([transactions.md](transactions.md#flowsettle)), not the job.
- **Verification records.** They carry outcomes and reasons, never values ([verification.md](../results/verification.md#the-record)), so they are metadata.
- **Routine state.** `<support>/state/<command id>` persists until the person resets it ([run-directories.md](../results/run-directories.md#routine-state)), even when the command is archived.
- **Anything outside Overcoil's own directories:** command files, saved examples, deliverables in registered output folders, and any path a command named (`ARCHITECTURE.md` §7.2).
- **The keychain.** Slot values are removed only by the person, in the app.

## What a person may remove

The app lets the person delete an artifact, which marks its row `person` and deletes the file, or protect one, which clears its `expires_at` (`decision.artifact`); reset a routine state directory, which the `results` area defines (`decision.state_reset`); change the limits (`decision.retention`, or approving a settings page with `decision.settings`); and delete a pre-migration backup ([migrations.md](migrations.md#backups)). The decisions are the `policy` area's ([decisions.md](../policy/decisions.md#retention)). None of these removes a row from an evidence table, and none is available to an agent.
