# 0038 — Keep a runtime log agents can read

**Status:** Proposed
**Date:** 2026-12-09
**Supersedes:** —
**Superseded by:** 0039 in part: its closed set of events, and its consequence that most of the runtime's standard-error lines stay there

## Context

The owner decided on 2026-12-09 that the background runtime keeps a log file agents can read.
Today it keeps none:

- **Standard error goes nowhere.** The runtime writes its startup line, start failures and about a
  hundred diagnostic lines to standard error. launchd starts the helper with standard error
  pointing nowhere, so in the installed product every one of those lines is lost.
- **No log folder exists.** Only the app writes to the unified log, and nothing the runtime does
  reaches it.
- **The problem log covers some failures** ([decision 0037](0037-keep-a-problem-log-that-points-at-what-went-wrong.md)):
  refused decisions, refused or failed runs and blocked occurrences. It doesn't cover the
  runtime's own life: that it started, which version, a migration, a start that failed, lockdown,
  a panic, a connection a client broke, or schedules that missed their time while the Mac slept.

So when the runtime fails to start, crashes or misbehaves, neither the person nor their agent can
find out why.

The live alternatives:

- **The unified log**, through `os_log`. Agents read it only with `log show` and a predicate, its
  retention is the system's, and a portable crate couldn't write it without a platform seam.
- **A table in the store.** A log that must record a store that won't open, a migration that
  failed or a panic can't live in the store.
- **A file outside the support directory, size-capped and rotated, read through one protocol
  operation and directly by the command line when no runtime answers.**

## Decision

**A file in the account's log folder.** The runtime that serves the account's own support
directory writes `~/Library/Logs/Overcoil/runtime.log`, where `~` is the home folder the user
database records, never `HOME`. A runtime serving another support directory, as a developer's
`overcoil serve --support` or a test does, writes `<support>/logs/runtime.log`, so it never writes
the person's log. The runtime creates the folder with mode `0700` and each file with mode `0600`,
and never opens a file that is a symbolic link. The file isn't in the store, isn't backed up and
isn't part of retention.

**JSON lines.** Each line is one JSON object and a newline, at most 4 KiB:

| Member | Holds |
|---|---|
| `at` | When, as a protocol time |
| `level` | `info`, `warning` or `error` |
| `event` | What happened, from a closed set |
| `message` | The runtime's own sentence about it, at most 1 KiB |
| `code` | A registered error code, reason or cause, or null |
| `ids` | The problem or schedule it is about, as `problem_id` or `schedule_id`, each present only when it applies |

The shape is `log_entry` in `spec/protocol/operations.schema.json`, and `log.read` returns the
same objects.

**What is logged.**

| `event` | `level` | When | `code` |
|---|---|---|---|
| `runtime_started` | `info` | The runtime finished starting; the message names its version, the store's schema and whether launchd or a terminal started it | null |
| `runtime_start_failed` | `error`, `warning` for `runtime_already_running` | The runtime didn't start | `runtime_already_running`, the `runtime_start_failed` reason, `runtime_start_failed` when the peer verifier can't be built, or null |
| `store_created` | `info` | The start created the store | null |
| `store_migrated` | `info` | The start migrated the store; the message names both versions | null |
| `integrity_lockdown` | `error` | The runtime started in lockdown or entered it | The lockdown's cause |
| `runtime_draining` | `info` | A person drained the runtime for an uninstall or update | null |
| `runtime_stopping` | `info` | The runtime was asked to stop | null |
| `runtime_stopped` | `info` | The runtime removed its endpoints and released its lock | null |
| `session_failed` | `warning` | A connection closed because what the client sent broke the framing, or the read failed; the message names the endpoint | `invalid_frame` or null |
| `peer_refused` | `warning` | The approval endpoint refused a peer it couldn't verify | The rejection's kind |
| `problem_recorded` | `warning` | A problem was recorded in the problem log | The problem's code, or its reason when it has none |
| `panic` | `error` | A thread of the runtime panicked; the message names the thread and the source location | null |
| `schedule_missed` | `warning` | The scheduler skipped occurrences that came due while it couldn't run them | The cause: `runtime_not_running`, `asleep`, `clock_moved_forward` or `late` |
| `schedule_unreadable` | `error` | A schedule's timing couldn't be evaluated | null |
| `scheduler_failed` | `error` | An evaluation of the schedules failed | null |

**Point, don't copy.** A refusal or failure is logged as `problem_recorded` with the problem's
ID and code, and its message, details and next step stay in the problem log, read with
`problem.show`. A schedule is named by its ID, read with `schedule.show`.

**Never a secret, and nothing a run carries.** An entry is built only from typed facts: event
codes, registered codes and reasons, problem and schedule IDs, version and schema numbers, counts,
instants, the endpoint's name, an operating system error's kind and number, and a source location.
It never holds free text from an error, the operating system, a command, a client or a file. So it
never holds a secret value, a sensitive input, an argument, an environment value, a run's output
or result, a command's source, a path, a principal's name or a run's ID. A panic's own message is
kept only when it is a string fixed when the runtime was built, which can't carry anything read at
run time. A test runs a command with a fake secret slot, a distinctive argument, environment value
and output, and finds none of them in the file.

**Rotation by size.** Before a write that would take `runtime.log` past the settings file's
`runtime.log_file_megabytes` MiB, 5 by default, the runtime renames it to `runtime.log.1`, moving
each older file one number up, and deletes what would pass the settings file's
`runtime.log_files` files in all, 3 by default. Both are preferences in the settings file's
`runtime` section, since the log decides nothing, and apply from the next write after the read
that finds them. Nothing deletes a file by age.

**A log write never stops anything.** The runtime writes each entry with one `write` call while
it holds the log alone, and a write that fails is dropped: nothing waits for the log, nothing is
refused because of it, and it isn't retried. The next write opens the file again. A runtime that
launchd starts while another holds the lock logs its refusal to the same file; each process checks
that its open file is still `runtime.log` before it writes.

**A panic is logged before the default report.** Both runtime binaries install a panic hook at
the top level that writes a `panic` entry and then calls the hook it replaced.

**Who reads it.** `log.read` reads the kept files, oldest first, and returns the newest `lines`
entries that match, 100 by default and at most 1000, at `min_level` or above, of the `events`
asked for, at `since` or later, oldest first, with `truncated` saying whether older matching
entries were left out. A line that isn't an entry is skipped. It takes `diagnostics.read`, which
the `cli` and `mcp` kinds hold, as `doctor.report` does. Every holder reads every entry: the log
names only problems and schedules, each by an ID whose own read decides who sees it, so it tells
no client about a run it may not read. `overcoil log [--lines <n>] [--level <level>]
[--event <event>]... [--since <time>]` sends it, and MCP gets `log_read`, derived like every tool.
When no runtime answers, `overcoil log` reads the files itself from the folder the runtime would
write, with the same filters, and says so on standard error, since the runtime's own start
failures are what an agent most needs then.

**Uninstall.** `uninstall.sh` keeps the log folder by default and removes it with
`--remove-data`, after the support directory, leaving it when the path is a symbolic link.

## Consequences

- The runtime's start, stop, version, migrations, lockdown, start failures, panics, broken
  connections and missed schedules survive a launchd start, in a file an agent reads with one
  tool call, or with `overcoil log` while no runtime runs.
- The log holds no secret by construction, which costs detail: a failure's own text stays out, so
  an entry says which code and which kind of operating system error, and points at the problem log
  for the rest. Most of the runtime's existing standard-error lines carry free text and stay on
  standard error.
- The log is bounded at `runtime.log_file_megabytes` times `runtime.log_files`, 15 MiB by default,
  and an entry older than what that holds is gone.
- Every client with `diagnostics.read` learns when the runtime started, stopped and failed, and the
  problem IDs and codes of every problem, which it can read only as its own capabilities allow.
- The protocol grows within version 1: one operation and the CLI's `log`, whose result is that
  operation's result. The settings file gains two keys in its `runtime` section. The uninstall
  removes one more folder with `--remove-data`.
- Specified in `spec/storage/` (`runtime-log.md`, the layout, the settings keys), `spec/protocol/`
  (the operation, its shapes, the CLI and an example), `spec/mcp/` (the tool) and `ARCHITECTURE.md` §8.3,
  §9.2 and §9.3.
