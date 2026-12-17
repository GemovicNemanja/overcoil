# Errors

[errors.json](../protocol/errors.json) is the one registry of error codes, and the adapter adds none. This document says where an error appears in an MCP exchange and what the adapter may produce itself.

## An Overcoil error is a tool result

Every error the runtime returns, and every error the adapter produces for a call it accepted, comes back as a successful `tools/call` response whose result has `isError` true. Its `structuredContent` is the `tool_result` body from [adapter.schema.json](adapter.schema.json), with `ok` false and the runtime's error object under `error`, carried unchanged: its `code`, `message`, `field`, `spans`, `diagnostics`, `retryable`, `next_step` and `details` are what the runtime sent.

- **No mapping.** The adapter maps no code to another code, no code to a JSON-RPC code, and no code to a sentence of its own. An agent branches on `code` and reads `next_step`, exactly as any other client does ([`spec/protocol/errors.md`](../protocol/errors.md#what-the-registry-values-mean)).
- **No exit codes.** A tool call is not a process, so the registry's exit codes say nothing here. They still apply to the `overcoil mcp` process itself, which exits with the registry's exit code for the error that stopped it.
- **A refusal is still a record.** A run request the runtime refused at a gate is a rejected run, and the error that reports it names the record in its details, as it does everywhere ([`spec/protocol/errors.md`](../protocol/errors.md#rejections-messages-and-secrets)).
- **Never a secret.** The error object carries no secret value, sensitive input value, key, proof or credential, and the adapter writes nothing into it (`ARCHITECTURE.md` §8.5).

## What the adapter itself can report

The registry's `surface` says which codes come from the runtime and which from the CLI process; `overcoil mcp` is that process. Of the codes the process can raise, the adapter raises exactly two, and it raises one runtime code in the runtime's place:

| Code | When |
|---|---|
| `runtime_unavailable` | The adapter cannot reach the runtime, or the connection ends mid-call. Its `details.reason` is the registry's reason. |
| `internal_error` | A defect in the adapter, including a response it cannot read. |
| `invalid_params` | `command_validate` in `create` mode was given content that holds an `id`. `details.reason` is `id_present`, as `proposal_create` answers the same content, so an agent learns it before it writes ([tools.md](tools.md#one-tool-one-operation)). |
| `invalid_params` | `guidance_get` was asked for a section the registry doesn't hold. `details.unknown_sections` names each one, and `field` is `/params/sections` ([guidance.md](guidance.md#fetching)). |

An error the adapter produces carries the registry's action as its `next_step`, with a null `next_step.command`: an agent here has no command line to run.

No other `cli` code reaches an MCP client: there is no command line to misuse, no output schema version to negotiate and no run to interrupt.

## Faults in the MCP layer

A fault in the MCP exchange itself is a JSON-RPC error, not a tool result, and nothing is sent to the runtime.

| Fault | JSON-RPC code |
|---|---|
| A `tools/call` for a name the server does not offer, including a name an agent invented for a human decision | -32602 |
| Arguments that fail the tool's derived `inputSchema` | -32602 |
| A method the server does not implement | -32601 |
| A request before `initialize` completed | -32600 |

Arguments that satisfy the input schema but not the operation are not faults here: they go to the runtime and come back as `invalid_params`, `invalid_input` or whatever the operation's own checks decide, with the `field` pointer the runtime set.

## Retrying

- **`retryable` decides**, and it is the registry's value.
- **A deduplicated tool's `request_id` decides what a retry means** ([`spec/protocol/envelopes.md`](../protocol/envelopes.md#request-ids-and-deduplication)). Repeating a call with the same `request_id` and the same arguments returns the earlier submission, with `deduplicated` true in the tool result; with different arguments it is `request_id_conflict`. An agent that means a second submission uses a new `request_id`.
- **Which refusals end the client.** A hello refused with `incompatible_runtime` ends it for good; a hello refused with `shutting_down` or `session_busy` answers the call, and the next call connects again. [tools.md](tools.md) lists every case.
- **The adapter never retries a call by itself**, except while the runtime answers `runtime_starting`, which records nothing and consumes no request ID: it sends the request again as every client does ([`spec/protocol/transport.md`](../protocol/transport.md#connecting)), and after the bound the call returns `runtime_starting`, and the next call connects again ([tools.md](tools.md)). Any other retry is a submission, and only the caller knows whether it meant one.
