# 0039 — Log the runtime's own failures as typed events

**Status:** Proposed
**Date:** 2026-12-10
**Supersedes:** 0038 in part: its closed set of events, and its consequence that most of the runtime's standard-error lines stay there
**Superseded by:** —

## Context

[Decision 0038](0038-keep-a-runtime-log-agents-can-read.md) gave the runtime a log file agents
read, at `~/Library/Logs/Overcoil/runtime.log`, whose entries are built only from typed facts, so
none holds a secret, an invocation, a run's output, a path, a command or a run. It named a closed
set of fifteen events: the runtime's start, stop and version, migrations, lockdown, start failures,
panics, broken connections, refused peers, missed schedules and a pointer to each problem.

The runtime also writes about a hundred free-text lines to standard error, which launchd points
nowhere for the helper. 0038 left them there, because each one formats an error's own text and
often a run's ID, a command's ID, a slot's name or a path into its sentence. So when the helper
failed to record a run's end, refused to start a run without approval because its bundle couldn't
be written, couldn't watch the roots, or stopped processes an earlier runtime left running, nothing
the person or their agent could read said so.

The owner approved a follow-up that turns the important ones into typed events. The live
alternatives:

- **Copy each line into the log with its text redacted.** Redaction by pattern misses what it
  doesn't know: an operating system message can quote a path, and a store error can quote a value.
- **One generic event with the line's text.** The same leak, and nothing to filter by.
- **A typed event for each kind of failure that matters, whose entry keeps only which failure it
  was and its counts,** built by the same constructor as 0038's events.

## Decision

**A typed event for each important failure.** The runtime logs these fourteen events beside
0038's fifteen, each with no code and no IDs, and a sentence fixed for its variant:

| `event` | `level` | When |
|---|---|---|
| `processes_left_running` | `warning`; `error` when a group still held a process | The start stopped process groups an earlier runtime left running; the message counts them |
| `run_record_failed` | `error` | Recording a run's start, end, output, readiness or measured state failed |
| `dispatch_failed` | `error` | Dispatching a flow or a step run, evaluating a flow, reading an ended step, or advancing a verification failed |
| `store_read_failed` | `warning` | A read for the runtime's own notices, Needs you or keeping the Mac awake failed |
| `housekeeping_failed` | `error` | A clean-up failed: confirmations, typed secret values, ended offers, retention, expired artifacts, run directories or a decision's refusals |
| `problem_not_recorded` | `error` | A refused decision's problem couldn't be committed |
| `catalogue_scan_failed` | `error` | Reading or scanning the registered roots failed |
| `watch_failed` | `warning` | The platform refused the watch of the roots, the settings file or Full Disk Access changes |
| `keychain_item_left` | `warning` | A removed slot's keychain item couldn't be deleted |
| `keychain_restore_failed` | `error` | A refused import couldn't put back the items it replaced; the message counts them |
| `file_move_failed` | `error` | Moving the schedules or the Raycast exports into their command files failed |
| `raycast_export_failed` | `warning` | Recording or following the Raycast export failed |
| `unapproved_bundle_failed` | `error`; `warning` for an archived command's bundle | What a run without approval starts from couldn't be made ready |
| `keep_awake_failed` | `warning` | The platform refused the power assertion, once per reason |

`spec/storage/runtime-log.md` holds the registry, with each event's message variants, and
`log_event` in `spec/protocol/operations.schema.json` the closed set.

**The same redaction by construction.** Each event is a variant of one `Failure` type whose
members are only closed enumerations and counts, so its entry can't take a run's or command's ID,
a slot's name, a path, or an error's, the operating system's or the platform's text. The
standard-error line keeps its detail for a developer who runs the runtime in a terminal.

**Both are written.** The standard-error line stays; the entry is written beside it. A failed
write is dropped as 0038 says, and nothing waits for it.

**What stays noise.** A line about a single file the runtime couldn't remove or create, a run's
artifacts or a flow's scratch folder, an example written into a new root, an item the app couldn't
open, a notification request, the binary's usage and its line naming the sockets stay on standard
error only. Each concerns one item a later attempt or the problem log covers, or is the developer's.

**Two of 0038's events gain sources.** A start that fails because the async runtime or the serving
thread can't be created is logged as `runtime_start_failed` with no code, and a frame refused
because the approval endpoint's peer was replaced is logged as `peer_refused` with
`peer_replaced`, as 0038's table already names.

## Consequences

- An agent reading the log after a misbehaving launchd start learns which kind of the runtime's
  own work failed, and roughly how often, without a terminal.
- The detail costs: an entry says a run's end wasn't recorded, not which run, and points at
  nothing, since a run's ID never enters the log. The standard-error line still holds it.
- A failure that repeats, such as a store that refuses every read, writes an entry each time,
  bounded by the log's rotation; a run's refused output is logged once per run.
- The protocol's closed set of log events grows within version 1, as `spec/protocol/README.md`
  allows. `AccessProbe::watch` says why a watch didn't start, and the keep-awake holder, the
  settings file holder and the starter of runs without approval each take the log.
- Specified in `spec/storage/runtime-log.md` and `spec/protocol/operations.schema.json`.
