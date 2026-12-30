# Local protocol and CLI

This area specifies how clients talk to the Overcoil runtime and how the `overcoil` command-line tool behaves. It formalizes `ARCHITECTURE.md` §2.4 (singleton runtime), §4.5 (clients, the approval channel and nested runs), §5.1 (local protocol) and §9.2 (CLI), and the parts of §5.5, §5.6, §8.2 and §9.4 that clients observe.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Local protocol: framing, envelopes, operations and error codes | 1 | The `protocol` member of every frame, agreed in `session.hello` ([transport.md](transport.md#version-negotiation)) |
| CLI JSON output, including the exit code table | 1 | The `overcoil_cli` member of every JSON document the CLI writes ([cli.md](cli.md#json-mode)) |
| Client credential file | 1 | The `overcoil_credential` member of the file ([principals.md](principals.md#credential-file)) |

No earlier versions exist.

The protocol's closed sets, and the CLI JSON output's, may gain a value within these versions ([`spec/README.md`](../README.md#versioning)): the runtime, the CLI, the MCP adapter and the app ship in one bundle, so each reads frames and documents only from its own release, except while an update drains the runtime still installed: the new bundle's app then reads that runtime's answers to `session.hello`, `decision.drain` and `runtime.status` ([decisions.md](../policy/decisions.md#draining)). `runtime.status` gained the `notifications` values `asking` and `refused` this way, `subscription.ended` the reason `event_too_large`, and a diagnostic's `severity` gained `note`. Its run counts gained the member `serving` the same way, and a reader reads it as 0 where it is absent, as it is in an earlier runtime's answer, which counts the services' runs in `running`. Flows joined protocol 1 and CLI JSON output version 1 the same way, as decisions 0016 and 0019 reason: the operations `run.steps`, `offer.list`, `command.graph` and `command.dependents` and the event `run.step`; JSON values in inputs; `flow` among the requesters; the members `parent`, `offer` and `flow` of a run, `flow` of a command's approval, `outputs_accepted` of a task outcome, `flow_result` of `result.get`, `flow` of a preview, `step_runs` of `run.cancel` and `step_forecasts` of `schedule.show`, each present only where it applies, so a reader of the earlier revision still reads every other run as it did; the parameters `step` and `items` of `run.cancel`, null by default; and in the CLI's JSON output the `run.step` event and the members `graph` and `dependents` of `show`'s result, which every `show` document carries, null unless `--graph` or `--used-by` asked for them, as `source` and `revisions` are. `profile.list` gained the member `stored` the same way, when it began listing the shipped presets no profile stores. `proposal.update` gained the parameter `edits`, and the results of `proposal.create` and `proposal.update` the member `advisories`, with `diagnostics_omitted` and `advisories_omitted` where the review's bound left some out, the same way. A command summary gained the member `title` the same way, the title a run was requested under or the catalogue's ([operations.md](operations.md#rules-for-every-operation), command summaries); none of the answers an update reads from the runtime it drains carries a command summary. The problem log joined them the same way ([decision 0037](../decisions/0037-keep-a-problem-log-that-points-at-what-went-wrong.md)): the operations `problem.list` and `problem.show`, the resource `problem` of `not_found`, and the CLI's `problems` and `problems show`, whose results are those operations' results. The runtime log joined them the same way ([decision 0038](../decisions/0038-keep-a-runtime-log-agents-can-read.md)): the operation `log.read` and the CLI's `log`, whose result is that operation's result. A reader outside the bundle, such as a script reading `overcoil check --json` or an agent reading a tool result, treats a value it doesn't know as asking nothing of it: only an `error` diagnostic makes a file invalid, and `valid` says whether the file is.


[Output folders](output-folders.schema.json) extends the bundled version 1 operations with one paginated read and one request kind. The fragment keeps them out of the active operation and request registries until the runtime and its clients implement them together. These [closed sets](../README.md#versioning) grow together within one bundle. A client outside it must refuse unknown operation and request names. Apply the same version negotiation and drain as for other bundled operations. The [examples](fixtures/output-folders.json) cover the additional shapes independently of the envelope.

## Contract

The documents state behavior:

| Document | States |
|---|---|
| [transport.md](transport.md) | Endpoints and the socket directory, framing, singleton startup and stale-socket recovery, sessions, version negotiation, and the approval channel's transport requirements |
| [principals.md](principals.md) | Principals and capabilities, session authentication, the credential file, enrollment, revocation and nested-run rejection |
| [envelopes.md](envelopes.md) | Member rules, identifiers, request deduplication, pagination, output data and streaming |
| [operations.md](operations.md) | What every operation does: meaning, capability, side effects, ordering, idempotency and errors |
| [cli.md](cli.md) | The CLI's grammar, commands, input conversion, JSON mode, stdout and stderr, prompts, waiting and exit codes |
| [errors.md](errors.md) | How the runtime chooses an error code, and what the registry's values mean |

The schemas and the registries are the single source for every shape and mapping. The documents link to them and never restate them.

| File | Defines |
|---|---|
| [envelope.schema.json](envelope.schema.json) | Request, response and event envelopes; the error object, spans, diagnostics, next steps and output chunks; which operations carry a request ID |
| [operations.schema.json](operations.schema.json) | Every operation's parameters and result, and every event's data |
| [cli-output.schema.json](cli-output.schema.json) | The CLI's JSON documents and the results it composes itself |
| [credential.schema.json](credential.schema.json) | The client credential file |
| [capabilities.json](capabilities.json) | The capability set proposed for each enrollable client kind, which is also the most an enrollment of that kind grants, and the capabilities no enrollment grants, which the person grants apart to a client of a listed kind whose enrollment holds what each `requires`, and whether a client may ask for it (`requestable`); the retired capabilities enrollments recorded earlier still hold, and what a capability a set no longer proposes is read as (`narrowed`) |
| [errors.json](errors.json) | Every error code with its exit code, retry class, request-ID consumption, surface, usual next step, meaning and details schema; the exit code table; the next-step actions |
| [guidance/states.md](guidance/states.md) | The MCP guidance section that teaches what each state means ([spec/mcp/guidance.md](../mcp/guidance.md)) |
| [guidance/problems.md](guidance/problems.md) | The MCP guidance section that teaches an agent to read the problem log to find out why something didn't run, and what it may and may not do about it |

The schemas use JSON Schema draft 2020-12.

## Payloads owned by other areas

Some results carry an object whose inner shape another area defines. This area fixes the operation around the payload, and the payload follows its owner.

| Payload | Owning area |
|---|---|
| Command file syntax, parameter declarations, diagnostic codes, the full-file revision, the executable digest, the parameter-schema digest, the saved examples folder's name, a flow block and the value schemas its types take | `format` |
| Gates, run policies, the prepared invocation, confirmations, human-decision operations, presence assertions, and the enrollment and revocation records | `policy` |
| Schedule objects, states, occurrences and a flow's step forecasts | `scheduling` |
| Result files, artifacts, `example.json`, the examples revision, verification records, repair package content and the flow result | `results` |
| Profile objects, presets and agent CLI probes | `environment` |
| How IDs, deduplication records, sessions and retention are persisted | `storage` |
| The MCP tools built on these operations | `mcp` |

The [`export`](../export/README.md) area specifies Raycast shims and the export manifest. This area fixes the CLI behavior a shim relies on ([cli.md](cli.md#what-shims-rely-on)) and `export.status`.

## Fixtures

Each manifest in `fixtures/` holds cases in the form `spec/README.md` defines: `name`, `covers`, `input` and `expected`. Cases record their version the way the data does: frames and requests in `protocol`, CLI documents and argument cases in `overcoil_cli`, and authentication and deduplication cases in a top-level `protocol` member. `fixtures/files/` holds the byte inputs that JSON text can't express, such as length prefixes with bytes above 127.

| Manifest | Covers | A test compares |
|---|---|---|
| `examples.json` | A request and response for every operation, and the events `run.watch` and `events.watch` deliver | That each request, response and event validates against the envelope schema, the operation's parameter and result schemas, the event data schemas, and the registry's details schema for each error |
| `framing.json` | Byte streams: length prefixes, frame bounds and consecutive frames | The payloads a receiver decodes, or `invalid_frame` and whether the receiver read past the length prefix |
| `envelopes.json` | Frame payloads: the JSON rules, the envelope schema and the rules between members | The verdict: the envelope kind, or the code and `field` |
| `negotiation.json` | `session.hello` offers against the versions a runtime speaks | The selected version, or the error with its next step or `field` |
| `authentication.json` | Session proofs computed with fake keys | The proof message's bytes and the verdict |
| `arguments.json` | CLI `--param` strings and `--inputs-json` values against parameter declarations | The typed inputs the CLI sends, or the error's code, `field` and constraint |
| `exit-codes.json` | CLI JSON documents whose exit code the CLI derives from state rather than from the registry | The exit code, which the document's `exit_code` also carries. The registry's own mapping is checked against every code in `errors.json`, not case by case |
| `deduplication.json` | Ordered submissions by principal and request ID | Each submission's outcome: created, refused, replayed or conflict |
| `nested-runs.json` | `session.hello` requests with the caller's process ancestry | Accepted, or refused with the signal |
| `redaction.json` | Known values and the writes a stream receives | The redacted bytes released after each write and at the end of the stream |
| `flows.json` | A request and response, with their events, for each operation flows added and for each member flows add to another operation: steps, a step run, a flow's run, one a withdrawn requester stopped, a detached run, a run taken from an offer, step cancel, a flow's result and preview, refused outputs, a flow's `command.show` with its step grants, the graph, dependents, offers, a flow's schedule and `json` inputs | That each request, response and event validates against the envelope schema and the operation's parameter, result and event schemas, every error against the registry's details schema, and every payload another area owns against that area's schema |
| `detached.json` | Hand-offs of one detached step in order, with the runs they started ending and the offers they made being taken, dismissed or expiring | Each hand-off's outcome: a run, deduplicated with what holds its key, or an offer with its cap |
| `flow-observation.json` | Which runs a flow relates to a principal reads and stops: a step run or a detached run of a flow it requested, a scheduled flow or another principal's flow, and a run the app took from an offer of its flow. `run` names the run as the file's `description` defines it, and `history.list` cases list every kind of run | The same verdict `observation.json` gives the run's origin with the same capabilities, `run.steps` read as `run.status`; for `history.list`, the entries its origin lists, without a step run that isn't detached |
| `problems.json` | The problem log: which refusals, runs and occurrences record a problem and which don't, the members each one reads from its record, what resolves one, and which problems a principal reads with its capabilities and kind. `event` names what happened in the form the file's `description` defines, and visibility cases name each problem by what it is about | Whether a problem is recorded, its `kind`, `code`, `reason`, `next_step` action and the members read from its record, with every value the case lists as never stored absent from the row; `resolved_by` after the events in order; for `problem.list`, the problems listed |
| `observation.json` | Which runs and what of them a principal reads with its capabilities: its own runs, scheduled runs with and without `runs.observe_scheduled`, other principals' and verification runs. `run` is `own` (the principal requested it), `scheduled` (`requested_by.kind` is `schedule`), `other` (another principal requested it) or `verification`. A `history.list` case lists every kind of run and an occurrence | Whether the operation serves the run, or the error's code and, for `capability_denied`, its `capability`; for `run.watch`, whether `run.output` events are sent; for `history.list`, the entries listed |
