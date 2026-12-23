# Scheduling fixtures

Conformance cases for schedules, version 1. The manifests and input forms follow [spec/README.md](../../README.md#fixtures): every case has a `name`, a `covers` naming the rule it proves, an `input` in the `json` form, and its expected outcome. Instants are UTC on whole seconds, as [schedule.schema.json](../schedule.schema.json) writes them.

`occurrences.json` and `timelines.json` are the evidence behind [decision 0001](../../decisions/0001-schedule-by-wall-clock-and-claim-before-spawn.md), moved here from `spikes/scheduler-timing/` in the spec's form; the spike's checkers still read them from this directory, so the two implementations that agreed on them can be run again.

## `occurrences.json`

`input.json` holds a `timing` from the schema and a window from `after` (exclusive) to `until` (inclusive). `expected` holds:

| Member | Expected |
|---|---|
| `due` | Every due instant in the window, in order, each as `due_at`; for a calendar timing also `local`, the local time with its offset |
| `nonexistent` | The local times in the window that fall in a gap and have no occurrence |
| `folds` | The local times in the window that happen twice, each with the `chosen` instant and the `not_chosen` one |

A test generates the window from the timing and compares all three members. The cases were written against tz database 2026c, and the dates they use are decided by rules that database and its successors carry.

## `timelines.json`

`defaults` holds the parameters every case starts from: `config` with the grace period (`grace_seconds`), the wait cap (`wait_cap_seconds`) and the running and queue limits (`max_running`, `max_queued`), the Mac's starting time zone in `start.zone`, and `timer_latency_seconds`, the delay before the simulated kernel delivers each timer. The grace period and the limits are the contract's values; a test injects them into the scheduler under test. A case's `input.json` overrides `config` and `start` key by key, and holds:

- `start.wall`, the wall-clock instant the runtime starts at;
- `schedules`, each with a case-local `id` and `command` that stand for a schedule ID and a command ID, a `timing`, an optional `missed` policy and an optional `exit_code` the simulated command exits with. Each command's schedules are the entries of its file's `schedule`, in this order, and every one is turned on at `start.wall` by approving that version;
- `events`, in order:

| `type` | Means |
|---|---|
| `advance_to` | Awake with the runtime up until `wall`; every timer the scheduler arms fires on the way |
| `sleep_until` | Asleep until `wall`; the continuous-time timer fires on wake |
| `dark_wake` | Asleep until `wall`, when the Mac makes a maintenance wake without its display and the continuous-time timer fires; the scheduler settles nothing and looks again within the grace period. The next event finds the Mac fully awake |
| `set_clock` | The wall clock is set to `wall`; the clock notification wakes the scheduler |
| `set_zone` | The Mac's time zone becomes `zone`; the time zone notification wakes the scheduler |
| `down` | The runtime is not running until `until`, as after logout or when switched off |
| `reboot` | The Mac restarts and the runtime starts again at `until`; the continuous and uptime clocks start from zero |
| `repeat_timer` | The same timer fires again at the same instant |
| `pause`, `resume` | A person's decision on `schedule` |
| `edit` | A version of the command's file whose entry for `schedule` has `timing` is approved; `from_revision` is the schedule's revision before it |
| `remove` | A version of the command's file without the entry for `schedule`, its last, is approved |
| `revoke` | A person revokes `command`'s admission |
| `prune` | History retention deletes the settled occurrences and runs due before `before` |

`expected` lists every settlement of a crash-free run, ordered by schedule, revision and due instant. A settlement is an occurrence record ([schedule.schema.json](../schedule.schema.json)) with the case-local `schedule` in place of the schedule ID, and `run_state`, the run's final state, in place of `run_id` for a dispatched occurrence. `through_at` and `count` appear only on a group of more than one skipped occurrence.

## `proposals.json`

`input.json` is a proposal object. `expected` gives the `verdict`, `accepted` or `refused`; the `code`, which is `invalid_params` for every refusal; the `field`, the JSON Pointer of the member at fault; and `missed`, the policy in force after defaults apply, null when refused. Every bound has a case at the limit and one past it, and the two rules the schema can't hold, the time zone's existence and a one-time schedule in a gap, each have a case.

## `decisions.json`

`worlds` maps a name to a `schedule`, with its `state`, `cause`, `generation`, `revision` and saved `inputs`, and its `command`, with the `current_generation` of its approval in force (null when a revocation withdrew it), the run `policy` in force, the `scope`, and `file_admitted`, whether its present file is the version that approval admits. A case's `input.json` names its `world`, may override members of `schedule` and `command`, and gives the `decision`: its `kind`, and the `generation` a resume names. `expected` gives whether the decision was `accepted`, the `code` and `reason` of a refusal, `code` being `invalid_params` with no `reason` for a kind a schedule of a file isn't decided by, whether an accepted decision is `presence_required` (null for a refusal), the `record` kind appended or null, and the schedule's `state`, `cause` and `revision` afterwards.

## `flows.json`

`worlds` maps a name to the `flow`, with its `effective_risk`, the `current_generation` of its approval in force, the run `policy` and `scope` in force, the engine's unattended `verdict` as [record.schema.json](../../policy/record.schema.json) shapes it, and its call `steps` in written order, each with its `person` or null; and to the `schedule` decided about, as in `decisions.json`. A case's `input.json` names its `world`, may override members of `flow`, and gives the `decision`. `expected` gives whether the decision was `accepted`, the `code` and `reason` of a refusal, the record kinds `appended` in order, and the `forecast`, one `$defs/step_forecast` of [schedule.schema.json](../schedule.schema.json) per step, which the schedule shows whether or not the decision is accepted.

## `overlaps.json`

`input.json` has the schedule's `overlap` choice, whether the command allows parallel runs, and whether a run of the command is ahead of the occurrence at its claim and at its run's boundary. `expected` gives the occurrence's `outcome` and `reason`, the `run_state` of its run when the claim made one (`starting` for a dispatched run, as the dispatch transaction leaves it), and whether it raises an `attention` item.

## `services.json`

A schedule whose command became a service in a later revision ([schedules.md](../schedules.md#services)). A decision case's `input.json` has `kind` `decision`, the `decision`, and the facts the enabling requirements read: `generation_current`, whether the generation the decision names is the command's approval in force; `service`, whether the command that generation admits declares `lifetime: service`; the run `policy` in force; `scope_covers`; and `state_left`, whether the schedule's state is one the decision leaves. `expected` gives whether the decision is `accepted`, the `schedule_refused` `reason`, null when accepted, and the `enable_refusal` that `schedule.show` forecasts from the same facts. A claim case's `input.json` has `kind` `claim` and what the claim reads, in order: `file_present`, `service`, and the `input_code` a binding failure gives, null when the saved inputs bind. `expected` gives the occurrence's `outcome` and `reason` and whether the claim created a `run`.

