# MCP server

This area specifies `overcoil mcp`, the stdio MCP server an agent talks to. It formalizes `ARCHITECTURE.md` §9.3, the delivery of the agent command-line recipes in §5.4, and the parts of §9.2 an MCP client observes.

Everything here sits on the local protocol. The adapter is a client like any other ([`spec/protocol/`](../protocol/README.md)): it opens one session, sends requests and returns what the runtime answered. It executes nothing, holds no durable state and reaches no human decision.


## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Tool surface: which tools exist, and how each one's schemas follow from its operation | 1 | The `tool_surface` member of [surface.json](surface.json) and of every guidance document |
| Guidance document | 2 | The `overcoil_guidance` member of the document ([guidance.md](guidance.md)) |

No earlier tool surface version exists. Version 1 of the guidance document returned every section from every call; the adapter no longer writes it ([guidance.md](guidance.md#sections)). The MCP revisions the server speaks are not Overcoil versions: they are negotiated with the client and listed in [clients.md](clients.md).

## Contract

| Document | States |
|---|---|
| [tools.md](tools.md) | The tools, the operation behind each, what no tool reaches, how a tool's schemas are derived, which tools a session offers, connecting and first-connection enrollment, pagination, and that everything returned is data |
| [errors.md](errors.md) | Where an error appears in an MCP exchange, which codes the adapter itself can report, which faults are JSON-RPC errors, and what a retry means |
| [guidance.md](guidance.md) | What the runtime tells an agent so it can use a command correctly, and how the sections are owned |
| [clients.md](clients.md) | The supported client and the compatibility client, the versions whose behavior was observed, and what that evidence fixes in the contract |

| File | Defines |
|---|---|
| [surface.json](surface.json) | The registry: every tool with its operation, title and description; the operations the adapter keeps to itself, with the reason; and the guidance sections with their owning areas |
| [orientation.md](orientation.md) | The orientation: the server's `instructions` and the guidance document's `orientation` |
| [guidance/workflow.md](guidance/workflow.md), [guidance/flow_workflow.md](guidance/flow_workflow.md), [guidance/limits.md](guidance/limits.md) | The prose of the three guidance sections this area owns; the other sections' prose lives in their owning areas ([guidance.md](guidance.md#sections)) |
| [surface.schema.json](surface.schema.json) | The shape of that registry |
| [adapter.schema.json](adapter.schema.json) | The body of every tool result, the guidance document, and the parameters and result of the two operations the adapter serves itself |

The schemas use JSON Schema draft 2020-12.

**A tool's input and result are written nowhere in this area.** They are derived from the operation the registry names, by the rules in [tools.md](tools.md#deriving-a-tools-schemas), so an operation and its tool cannot disagree.

## Payloads owned by other areas

| Payload | Owning area |
|---|---|
| Every tool's parameters and result, the error object, cursors, request IDs and states | `protocol`, and through it the areas that own what an operation carries |
| The `text` and `data` of each guidance section | The area named in that section's `owner` in [surface.json](surface.json) |
| The agent command-line recipes the `agent_cli_recipes` section carries | `environment` |

## Fixtures

Each manifest in `fixtures/` holds cases in the form [`spec/README.md`](../README.md#fixtures) defines, and records its version in `tool_surface`.

| Manifest | Covers | A test compares |
|---|---|---|
| `input-schemas.json` | One case for each rule that derives a tool's schemas | The derived `inputSchema` or `outputSchema` for the named tool, member for member |
| `tool-list.json` | Operation lists a session may report | The tool names `tools/list` offers, and that it carries no cursor |
| `calls.json` | A tool call with what the runtime answered, or with nothing to answer it | The protocol request the adapter sent, apart from the message ID it chose, and the `tools/call` result or the JSON-RPC error. Every case also checks that the result's single text block parses back to its `structuredContent` |

Three claims are checked against the registry itself rather than against a fixture, because the registry is the input:

- Every operation in [operations.schema.json](../protocol/operations.schema.json) is either a tool or listed under `internal_operations` with a reason, and every tool's name is its operation's name with each `.` replaced by `_`.
- Every tool's derived schemas are valid JSON Schema documents with no reference pointing outside them.
- A guidance document's `contents` lists every registered section exactly once, in the registry's order, and so does its `sections` when every section was asked for.
