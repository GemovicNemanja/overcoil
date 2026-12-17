# Errors

[errors.json](errors.json) is the single registry of error codes, exit codes and next-step actions. For each code it gives the exit code, whether it is retryable, whether it consumes a request ID, its surface, its usual next step, its meaning and the schema of its `details`. This document states the rules the registry can't hold. [envelope.schema.json](envelope.schema.json) defines the error object. Codes for human decisions on the approval endpoint belong to the `policy` area, and diagnostic codes for command file content to the `format` area.

## Choosing the code

The runtime checks a request in this order, and the first failing check decides the code:

1. **Frame:** the framing and JSON rules ([transport.md](transport.md#framing)) give `invalid_frame`, and the connection closes.
2. **Envelope:** a failure against the envelope schema or rules gives `invalid_envelope`.
3. **Session:** the session's state, its in-flight limit and the runtime's state give `session_not_ready`, `session_busy`, `runtime_starting` or `shutting_down`, except that a drained runtime refuses the human decisions that would record runs with `shutting_down` later, where [decisions.md](../policy/decisions.md#draining) says.
4. **Operation:** an operation the runtime doesn't know gives `unknown_operation`; a human decision, or another operation only the approval endpoint serves ([decisions.md](../policy/decisions.md#where-they-are-served)), on the protocol endpoint, `approval_channel_required`; any other operation on the protocol endpoint while Overcoil is in integrity lockdown, `runtime.status` excepted, `integrity_lockdown`, whatever the session's state after its hello ([operations.md](operations.md#integrity-lockdown)); a missing capability, `capability_denied`.
5. **Parameters:** a failure against the operation's parameter schema or rules gives `invalid_params`.
6. **The operation's own checks,** in the order [operations.md](operations.md) gives: references, then, for a run request or preview, the command's availability and whether it is a service, then expected revisions and digests, then inputs against the command's declarations, then the gates in the order the `policy` area gives.

**One code per kind of failure.** Every schema failure in an envelope is `invalid_envelope`, and every one in parameters is `invalid_params`, whichever member failed. Every input that breaks its declaration is `invalid_input`, with `details.constraint` naming the declaration member it breaks. Inputs are checked for `missing_input` first, then `unknown_input`, then `invalid_input`.

**`field`** is a JSON Pointer (RFC 6901) into the request: for a member that is missing, where it belongs; for an unknown member, that member; otherwise, the member whose value failed. It is null when no single member is at fault.

## What the registry values mean

- **Frozen.** A code's name, exit code, retry class and meaning belong to protocol version 1 and CLI JSON output version 1. Renaming, removing or changing any of them is an incompatible change, and so is adding a code, because an existing client can't map it to an exit code.
- **Branch on codes.** A client distinguishes conditions by `code`, never by `message`.
- **`retryable`** is true when repeating the same submission later can succeed without anyone changing the request, a command file, configuration or policy.
- **`consumes_request_id`** is true when the runtime records the refusal: a rejected run request or verification. A deduplicated submission refused that way consumes its request ID and replays, and its error carries `details.run_id` or `details.verification_id` naming the record. A refused write is never recorded, so it consumes nothing whatever its code ([operations.md](operations.md#proposals-and-examples)).
- **`surface`** says who returns the code: `protocol` codes come from the runtime, `cli` codes only from the CLI process, and a code that also lists `approval` is returned for human decisions on the approval endpoint too.
- **`details`** is the schema of the code's details. Clients ignore details members they don't know.
- **`next_step`** is the usual action. The runtime may choose another registered action when it knows better, and `next_step.command` suggests a CLI command line or is null.

## Rejections, messages and secrets

- **Rejections are records.** A run request refused at a gate keeps its error object as the run's rejection, visible in `run.status` and history.
- **Messages** are English sentences for people. Clients never parse them. The app shows a message the runtime returns beside its own words, so the runtime sets an apostrophe as the typographic `’` (U+2019), as the app does, never the straight `'`. For a `presence_required` reason the design words, the app shows its own sentence in place of the message ([core-screens.md](../design/core-screens.md#refused-decisions)). The messages the CLI and the MCP adapter write themselves, such as `runtime_unavailable`'s "Overcoil isn't running.", are outside this rule.
- **Never secrets.** No member of an error, and no log line about one, contains a secret value, a sensitive input's value, a key, a proof or a credential. Errors name inputs by pointer and never echo their values (`ARCHITECTURE.md` §8.5).

## Exit codes

The CLI exits with the registry's exit code for the error code it reports, and [cli.md](cli.md#exit-codes) maps outcomes that aren't errors. The exit code table is frozen with CLI JSON output version 1.
