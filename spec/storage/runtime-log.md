# The runtime log

The runtime keeps a log of its own life in a file the person's agents read: when it started and stopped, which version, migrations, start failures, lockdown, panics, connections a client broke, missed schedules, evaluations held while the Mac slept, the failures of its own work, and a pointer to each problem it recorded ([decision 0038](../decisions/0038-keep-a-runtime-log-agents-can-read.md), [decision 0039](../decisions/0039-log-the-runtimes-own-failures-as-typed-events.md)). It is a diagnostic. Nothing reads it to decide anything, and losing it loses nothing a grant, a gate or a record of what ran depends on.

## Where it is

| Path | When |
|---|---|
| `~/Library/Logs/Overcoil/runtime.log`, with `runtime.log.1`, `runtime.log.2` and so on beside it, older as the number grows | The runtime serves the account's own support directory. `~` is the home folder the user database records, resolved as `<support>` is ([layout.md](layout.md)), never from `HOME` |
| `<support>/logs/runtime.log`, with the same older files | The runtime serves another support directory, as `overcoil serve --support` or a test does, so it never writes the person's log |

- **Modes.** The runtime creates the folder with mode `0700` and each file with mode `0600`.
- **No link is followed.** The runtime opens a file only when it isn't a symbolic link; otherwise the write is dropped ([below](#a-write-never-stops-anything)).
- **Outside the store.** The log isn't in the store, isn't backed up, and isn't part of retention ([retention.md](retention.md)). It is the one file the runtime writes outside `<support>` and the person's folders.

## Entries

Each line is one entry: a JSON object of the shape `log_entry` in [operations.schema.json](../protocol/operations.schema.json), then a newline. A line is at most 4 KiB and its `message` at most 1 KiB; a longer message is cut at a character boundary. `at` is when the runtime wrote it, `level` how much it matters, `event` what happened, `message` the runtime's own sentence, `code` a registered code, reason or cause, and `ids` the problem or schedule it is about.

| `event` | `level` | Written when | `code` | `ids` |
|---|---|---|---|---|
| `runtime_started` | `info` | The runtime finished starting and serves. The message names the product version, the store's schema version and whether launchd or a terminal started it | null | none |
| `runtime_start_failed` | `error`; `warning` for `runtime_already_running` | The runtime didn't start | `runtime_already_running`; the `details.reason` of `runtime_start_failed` ([errors.json](../protocol/errors.json)); `runtime_start_failed` itself when the runtime can't build the verifier of the app's peers; or null for any other failure | none |
| `store_created` | `info` | The start created the store | null | none |
| `store_migrated` | `info` | The start migrated the store ([migrations.md](migrations.md)). The message names the version it found and the one it migrated to | null | none |
| `integrity_lockdown` | `error` | The runtime started in lockdown, or a store operation put it there ([chain.md](../policy/chain.md#lockdown)) | The lockdown's cause, as `runtime.status` reports it | none |
| `runtime_draining` | `info` | A person drained the runtime for an uninstall or update ([decisions.md](../policy/decisions.md#draining)) | null | none |
| `runtime_stopping` | `info` | The runtime was asked to stop | null | none |
| `runtime_stopped` | `info` | The runtime removed its endpoints and is about to release its lock | null | none |
| `runtime_quit_refused` | `warning` | The runtime helper refused a quit Apple event that didn't end the session, so the runtime goes on serving ([transport.md](../protocol/transport.md#singleton-startup)) | null | none |
| `notification_service_lost` | `warning` | macOS's notification service no longer knows the runtime helper, so the runtime stops for launchd to start it again ([transport.md](../protocol/transport.md#relaunching)) | null | none |
| `session_failed` | `warning` | A connection closed because a frame broke the framing or wasn't a single JSON object ([transport.md](../protocol/transport.md)), or reading it failed. The message names the endpoint, `protocol` or `approval`, and for a failed read the operating system error's kind | `invalid_frame`, or null for a failed read | none |
| `peer_refused` | `warning` | The approval endpoint refused a peer it couldn't verify ([transport.md](../protocol/transport.md)) | The rejection's kind: `identity_unavailable`, `user_differs`, `code_not_found`, `dynamic_check_failed`, `static_check_failed`, `peer_replaced` or `no_verifier` | none |
| `problem_recorded` | `warning` | A problem was recorded in the problem log ([operations.md](../protocol/operations.md#problems)). The message names its kind | The problem's `code`, or its `reason` when it has no code | `problem_id` |
| `panic` | `error` | A thread of the runtime panicked. The message names the thread, the source file, line and column, and the panic's own message only when it is a string fixed when the runtime was built | null | none |
| `schedule_missed` | `warning` | An evaluation skipped occurrences of a schedule as missed ([missed-runs.md](../scheduling/missed-runs.md)). The message names how many and the first and last due instants | The cause: `runtime_not_running`, `asleep`, `clock_moved_forward` or `late` | `schedule_id` |
| `schedule_unreadable` | `error` | A schedule's timing couldn't be evaluated, so the evaluation passed over it | null | `schedule_id` |
| `scheduler_failed` | `error` | An evaluation of the schedules failed, so the scheduler waits until its next one | null | none |
| `schedules_held` | `info` | An evaluation found the Mac not in the person's wake, so it settled nothing, while at least one schedule had an occurrence due ([missed-runs.md](../scheduling/missed-runs.md#events), [decision 0042](../decisions/0042-read-a-wake-the-system-has-not-recorded-as-sleep.md)). The message names how many schedules it held and whether the Mac was in a dark wake or read as asleep | null | none |
| `power_state_stuck` | `warning` | Evaluations in a row read the Mac as asleep for 2 minutes of the time it was awake, so the scheduler evaluates as on a full wake until another state is read ([decision 0042](../decisions/0042-read-a-wake-the-system-has-not-recorded-as-sleep.md)). Logged once for each such row | null | none |
| `processes_left_running` | `warning`; `error` when a group still held a process | The start stopped the process groups of runs an earlier runtime left running ([baseline.md](../environment/baseline.md#stopping-a-run)). The message names how many groups it found and how many it stopped | null | none |
| `run_record_failed` | `error` | Recording part of a run in the store failed. The message names which: its start, its end, its output, that a service is ready, or the measured size of its command's state | null | none |
| `dispatch_failed` | `error` | Dispatching or advancing work failed. The message names which: a flow's dispatch, a flow's step run's dispatch, a running flow's evaluation, reading the step of a run that ended, or a verification's next repetition | null | none |
| `store_read_failed` | `warning` | A read the runtime makes for its own notices, the menu's Needs you or keeping the Mac awake failed, so what it would have opened, posted or held waits for the next read. The message names which read | null | none |
| `housekeeping_failed` | `error` | A clean-up the runtime does on its own failed, and it tries again at its next turn. The message names which: ending confirmations that can no longer be used or that a decision invalidated, dropping the typed secret values of ended requests, closing the offers that ended, the retention job ([retention.md](retention.md)), removing expired artifacts, reconciling the run directories at the start, or resolving the refusals a decision made again | null | none |
| `problem_not_recorded` | `error` | A refused decision's problem couldn't be committed, so the problem log doesn't hold it | null | none |
| `catalogue_scan_failed` | `error` | Reading the registered roots, scanning them again, or scanning the roots of a recovered chain failed, so the catalogue serves what it last read. The message names which | null | none |
| `watch_failed` | `warning` | The platform refused a watch: of the registered roots, so changes are found only at the runtime's checks; of the settings file's folder; or of Full Disk Access changes, so the grant is checked only before each run and when `runtime.status` is read. The message names which | null | none |
| `keychain_item_left` | `warning` | A removed secret slot's keychain item couldn't be deleted, so it stays in the keychain | null | none |
| `keychain_restore_failed` | `error` | A refused import couldn't put back the keychain items it had replaced ([transactions.md](transactions.md#secret-slots)). The message names how many | null | none |
| `file_move_failed` | `error` | Moving the schedules, or the Raycast exports, out of the store into their command files failed at the start. The message names which | null | none |
| `raycast_export_failed` | `warning` | Creating the Raycast export folder at the start, recording the Raycast export, or following the command files in it, failed ([raycast.md](../export/raycast.md)). The message names which | null | none |
| `unapproved_bundle_failed` | `error`; `warning` for an archived command's bundle | What a run without approval starts from couldn't be made ready, so the command it was for runs nothing without approval until it can: the copy of the bundled Bash, a command's bundle, or the privacy records of its earlier bundle; or an archived command's bundle kept its privacy records ([layout.md](layout.md)). The message names which | null | none |
| `keep_awake_failed` | `warning` | The platform refused the power assertion that keeps the Mac awake while a run is under way. Logged once for each reason the platform gives, never with the reason | null | none |
| `update_checked` | `info` for `up_to_date` and `staged`; `warning` for every other outcome | An updater check ended ([auto-update.md](../scheduling/auto-update.md#a-check)). The message names the version it staged, when it staged one | The check's outcome | none |
| `update_installed` | `info` | The runtime found that the update the app started installed its own version ([auto-update.md](../scheduling/auto-update.md#after-the-swap)). The message names the version it replaced | null | none |
| `update_rolled_back` | `error` | The runtime found that the update the app started rolled back or changed nothing. The message names the version it tried | `install_rolled_back` or `install_failed` | none |

- **Point, don't copy.** A refused or failed run, a blocked occurrence and a refused decision are logged as `problem_recorded`, with the problem's ID and code. Everything else about it stays in the problem log, read with `problem.show` by the principals that may read it. A schedule is named by its ID, read with `schedule.show`.
- **A problem is logged once,** after the commit that recorded it.
- **A failure of the runtime's own work is logged by kind.** Its standard-error line, which names the run, command, slot or path with the error's own text, stays on standard error, and the entry keeps only which failure it was and its counts. Nothing waits for that entry: the work goes on, or tries again, as it would without it.
- **Everything else stays on standard error.** A line about a single file the runtime couldn't remove or create, a run's artifacts or scratch folder, an example written into a new root, an item the app couldn't open, a notification request, the command line's usage and the line naming the sockets is written to standard error only.

## What an entry never holds

An entry is built only from typed facts: the event, a registered code, reason or cause, a problem or schedule ID, version and schema numbers, counts, instants, an endpoint's name, an operating system error's kind and number, a thread's name and a source location. It never holds free text from an error, the operating system, a command, a client or a file. So no entry holds:

- a secret slot's value, in any form, or a sensitive input's value ([dispatch.md](../policy/dispatch.md#sensitive-values));
- an argument, an environment variable's value or name, a working directory or any other part of an invocation;
- a run's output, result, artifact or routine state;
- a command's source, name or ID, a path, a principal's name or a run's ID.

A panic's own message is kept only when it is a string fixed when the runtime was built, which can't carry anything the runtime read; any other panic message is left out and the entry says so.

## Rotation

Before a write that would take `runtime.log` past the settings file's `runtime.log_file_megabytes` MiB ([settings.json](settings.json)), the runtime renames `runtime.log` to `runtime.log.1`, after moving each older file one number up, and deletes every file numbered `runtime.log_files` or more, so at most `runtime.log_files` files are kept. A file that is empty is never rotated, so an entry is always written. Both keys are preferences: they apply from the next write after the read that finds them. Nothing deletes a file by its age.

## A write never stops anything

- **One write per entry.** The runtime writes each entry with one `write` call, appending, while it holds the log alone.
- **A failed write is dropped.** Nothing waits for the log and nothing is refused because of it; a run, a decision and a start go on as if the entry were written. The entry isn't retried, and the next write opens the file again.
- **Two processes.** A runtime launchd starts while another holds the lock writes its `runtime_start_failed` to the same file. Before each write a process checks that the file it holds open is still `runtime.log`, and opens it again when it isn't.
- **A panic is logged first.** Both runtime binaries, `overcoil-runtime` and `overcoil serve`, install a hook at their top level that writes the `panic` entry and then calls the hook it replaced, so the default report still reaches standard error.

## Reading it

- **`log.read`** reads the kept files, oldest first, with the filters it takes, under `diagnostics.read` ([operations.md](../protocol/operations.md#logread)). A line that isn't an entry, such as one a crash cut short, is skipped, and so is a file that can't be read. Every principal holding the capability reads every entry, since the log names only problems and schedules, each by an ID whose own read decides who sees it.
- **`overcoil log`** sends it ([cli.md](../protocol/cli.md)). When no runtime answers, `overcoil log` reads the files itself, from the folder the runtime serving its support directory writes, with the same filters, and says on standard error that it read the file.
- **MCP's `log_read`** sends it ([surface.json](../mcp/surface.json)).
- **Directly.** The files are the person's, mode `0600`, and anything running as the person can read them.

## Uninstalling

`scripts/uninstall.sh` keeps the log folder by default and removes it with `--remove-data`, after the support directory, and leaves it when the path is a symbolic link ([layout.md](layout.md#uninstalling)).
