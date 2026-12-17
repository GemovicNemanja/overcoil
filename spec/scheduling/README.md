# Scheduling

This area specifies schedules: what one states, who may change it, how its occurrences are identified and settled exactly once, what happens to the ones the runtime could not run on time, and which instants time zones and daylight saving time produce. It formalizes `ARCHITECTURE.md` §6, with the parts of §2.4, §4.5 to §4.7, §5.5, §5.6, §8.5 and §9.5 that schedules govern. [Decision 0001](../decisions/0001-schedule-by-wall-clock-and-claim-before-spawn.md) fixed the mechanism behind it; this area is the contract the code is checked against.

The rule the whole area exists to keep: **a schedule never creates approval, and never bypasses it.** A schedule is written in its command's file, the version's approval turns it on with everything else the version holds ([schedules.md](schedules.md#schedules-in-the-command-file)), and every occurrence passes every gate at its own dispatch boundary.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Schedule object, and the proposal whose members a command file's `schedule` entry takes | 1 | The `overcoil_schedule` member ([schedule.schema.json](schedule.schema.json)) |

The `overlap` member, the `overlap` occurrence reason, the two flow reasons of `schedule_refused` and the `child_changed` cause belong to version 1 rather than to a new version, since every reader of a schedule, a proposal, an occurrence record or a refusal ships in the one bundle with the runtime that writes them, the CLI, the MCP adapter and the app, and an update replaces them together ([decision 0019](../decisions/0019-add-outputs-and-flow-cases-in-new-versions-and-grow-bundled-formats-in-place.md)). A reader outside the bundle would refuse a proposal or schedule carrying `overlap` and show an unknown reason as its code.

No earlier versions exist. The occurrence record is history the runtime writes and reads, shaped by the same schema. States, reasons, the grace period and the missed-run rules govern behavior rather than stored data, so they carry no version of their own ([spec/README.md](../README.md#versioning)).

## Contract

| Document | States |
|---|---|
| [schedules.md](schedules.md) | What a schedule states, its identity and revisions, its states, who may decide what, what enabling, editing, pausing, resuming and removing require, and what a flow's schedule adds |
| [occurrences.md](occurrences.md) | The time rules, occurrence identity and the cursor, evaluation, how an occurrence becomes a run through the gates, restart, overlap, and how occurrences are recorded |
| [missed-runs.md](missed-runs.md) | Lateness, the grace period, the two missed-run policies, what each event gives, and how a cause is derived |
| [auto-update.md](auto-update.md) | The updater's daily check, which is no schedule and no run: when it is due, what a check does and what its outcome leaves for the app ([decision 0046](../decisions/0046-keep-overcoil-up-to-date-with-a-built-in-updater.md)) |

The schema and the registries are the single source for every shape and every mapping. The documents link to them and never restate them.

| File | Defines |
|---|---|
| [schedule.schema.json](schedule.schema.json) | The timing forms, the missed-run policy, saved inputs, the proposal, the schedule object and the occurrence record |
| [states.json](states.json) | Every schedule state with its fact, causes, whether it is evaluated, and what leaves it |
| [reasons.json](reasons.json) | Every occurrence outcome, and every reason this area owns with its outcomes, causes and run state |
| [errors.json](errors.json) | The error code this area owns: the one a refused schedule decision on the approval endpoint returns |
| [guidance/scheduling.md](guidance/scheduling.md) | The MCP guidance section on scheduling a command in its file ([spec/mcp/guidance.md](../mcp/guidance.md)) |

The schema uses JSON Schema draft 2020-12. Every other error code named here is the `protocol` area's ([errors.json](../protocol/errors.json)) or the `policy` area's.

## Outside this area

- The operations that carry schedules and occurrences, their capabilities, pagination and errors, and the transport of the approval channel: the `protocol` area, which names this area as the owner of schedule objects, states and occurrences.
- The `schedule_enablement` and `revocation` records, the presence requirement of each decision, the gates, the prepared invocation, the dispatch transaction and recovery: the `policy` area.
- Command files, parameter declarations and the executable digest: the `format` area.
- The kqueue timer, the notify(3) registrations and the clock arithmetic that implement waiting and cause labelling: decision 0001, and the runtime's platform module.
- How schedules, cursors, occurrence records and runs are persisted, their transaction boundaries and their retention: the `storage` area.

## Fixtures

Each manifest in `fixtures/` holds cases in the form [spec/README.md](../README.md#fixtures) defines: `name`, `covers`, `input` and `expected`. Every input takes the `json` form, and proposals record their version in `overcoil_schedule` the way real data does. Two manifests are the conformance form of the evidence behind decision 0001, moved here from the spike that produced it; the spike's checkers read them from this directory.

| Manifest | Covers | A test compares |
|---|---|---|
| `occurrences.json` | A timing and a window, across gaps, folds, midnight transitions, a skipped date, half-hour shifts, a zone without daylight saving time and rules in 2040 | Every due instant in the window with its local time, the nonexistent local times, and each fold's chosen and rejected instant |
| `timelines.json` | A start state, schedules and a timeline of clock, power, runtime and person events | The settlements: each occurrence or skipped group with its outcome, reason, cause and run state. The limits a case injects are its `config` |
| `proposals.json` | Proposal objects, whose members a command file's `schedule` entry takes and the runtime stores as a schedule's definition, against the schema and the rules between members, each bound at its limit and one step past it | The verdict, and the offending member's pointer when it is a refusal |
| `decisions.json` | Pausing and resuming a schedule over the approval channel against its state, the command's approval in force and its present file, and the kinds of decision a schedule of a file isn't decided by | Whether the decision is accepted, the refusal's code and `reason`, whether it needs presence, the record kind appended, and the resulting state |
| `flows.json` | Enabling a flow's schedule against its policy, effective risk and unattended verdict | Whether the decision is accepted, the refusal's code and `reason`, the record kinds appended, and each step's forecast |
| `overlaps.json` | An occurrence that comes due while a run of its command may be ahead of it, under each overlap choice | The outcome, the reason, the run's state and whether an attention item is raised |

Every state in `states.json` and every reason in `reasons.json` is walked by a test rather than repeated as a case: the registry carries the mapping, and the fixtures cover the rules and their boundaries.

[fixtures/README.md](fixtures/README.md) describes each manifest's members.
