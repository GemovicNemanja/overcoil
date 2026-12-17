# Runners and lifetimes

Version 2 only. A version 2 command is one of three kinds, decided by its Run block's info string and its `lifetime`, and each kind accepts a different set of frontmatter members. [frontmatter-2.schema.json](frontmatter-2.schema.json) declares every member; this document states which kinds accept or require it, and what the members that only one kind takes mean. A version 1 file has no such rules: every member its schema declares applies to its `argv` or `bash` block.

| Kind | Run block | `lifetime` |
|---|---|---|
| **Work command** | `argv` or `bash` | `run`, the default |
| **Service** | `argv` or `bash` | `service` |
| **Flow** | `flow` | refused |

## Members by kind

| Member | Work command | Service | Flow |
|---|---|---|---|
| `cwd` | Required | Required | Refused |
| `env`, `profiles`, `success_exit_codes` | Accepted | Accepted | Refused |
| `timeout_seconds` | Accepted, at most 3,600 | Required | Required |
| `outputs` | Accepted | Refused | Refused; a flow declares its outputs in its block ([flows.md](flows.md#outputs)) |
| `ready` | Refused | Required | Refused |
| `ready_timeout_seconds` | Refused | Accepted | Refused |
| `stop_grace_seconds` | Refused | Accepted | Refused |
| `lifetime` | Accepted | Accepted | Refused |
| `exclusive` | Accepted | Refused | Refused |
| `effects` | Accepted | Accepted | Refused |
| `max_parallel` | Refused | Refused | Accepted |

Every other member is accepted by every kind.

| Rule | Code | Span |
|---|---|---|
| A member the kind refuses is present | `member_conflict` | The member's key |
| A member the kind requires is absent | `field_missing` | The opening `---`, as for any missing top-level member |
| A work command's `timeout_seconds` is above 3,600 | `value_range` | The value |

`field` names the member, such as `/cwd`. The schema itself requires `ready` and `timeout_seconds` when `lifetime` is `service`, so those two absences are schema failures with the same code and span. When the Run block is missing, its fences are invalid or its info string is unsupported, the kind is unknown and none of these rules runs.

## What the members mean

- **`timeout_seconds`.** For a work command, how long its process may run, as in version 1. For a service, how long it may serve at most; the scope that started it also stops it when the scope's steps settle, whichever comes first. For a flow, the deadline of the whole flow, measured on a clock that keeps counting while the Mac sleeps (`ARCHITECTURE.md` §3.10). A step's own process keeps its own limit.
- **`lifetime: service`.** A command that serves, rather than works, until its scope stops it. It reports that it is ready by writing a JSON value valid against `ready` to the readiness file, and it runs only inside a flow's service scope ([flows.md](flows.md#scopes-and-services)). `ready_timeout_seconds` bounds how long it may take to report ready, and `stop_grace_seconds` how long it has to stop once the runtime asks it to, between `SIGTERM` and `SIGKILL`: long enough for a service to stop what it started outside its process group, which the runtime never reaches. Where the readiness file is, and how the runtime stops a service, belong to the `environment` and `results` areas.
- **`outputs`.** A [value schema](value-schemas.md) whose type is `object`, describing the `outputs` member of the command's result file. What happens when a result's outputs are missing, invalid or changed by redaction belongs to the `results` area (`ARCHITECTURE.md` §7.1).
- **`exclusive`.** Names of one-at-a-time resources, such as a lock a test harness holds. The runtime never runs two commands that share a name at once, from any surface, and a later run waits for the earlier one. Names are shared by every command on the Mac, and only a work command declares them. A flow declares none: each child declares its own, and a flow holding a name one of its children also declares would wait on itself. A service declares none either: it serves for its whole scope, so a name it held would keep every run sharing it waiting until the scope ends, its own scope's steps included. A scope's `leases` share out what its services use ([flows.md](flows.md#scopes-and-services)), and when its steps need a one-at-a-time resource, the work commands they call name it in their own `exclusive`.
- **`effects`.** The author's statement of what a run changes: `none`, `local` for this Mac only, or `external` for anything outside it. Overcoil never checks it. Verification of saved examples relies on it, together with a boolean parameter named `dry_run` (`ARCHITECTURE.md` §7.4), so the format reserves `dry_run` for a boolean ([parameters.md](parameters.md#reserved-names)).
- **`max_parallel`.** How many of a flow's step runs may be live at once, counting each fan-out item and leaving out services.
- **A flow's `path` parameters.** A flow has no working directory, so a relative value of one of its `path` parameters resolves against the home folder, the built-in `home` workspace, and its checks run there. A step receives the resolved absolute path.
