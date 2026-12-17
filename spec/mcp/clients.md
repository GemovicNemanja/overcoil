# Clients

Overcoil onboards one MCP client and keeps a second, independently written one working, so the surface stays honest MCP rather than one host's dialect (`ARCHITECTURE.md` §9.3).

## MCP revisions

The server speaks the MCP revisions `2025-11-25` and `2025-06-18`. It answers `initialize` with the revision the client offered when it speaks it, and otherwise with the latest it speaks. Both revisions carry the three things the surface depends on: `tools/list` with cursors, `tools/call` with `isError`, and `structuredContent` with a tool's `outputSchema`.

## The supported client

**Claude Code 2.1.273.** Onboarding connects this client, and it is the one the end-to-end tests drive.

Verified against a probe MCP server on macOS 27.0 on 16 September 2026, by reading what the client sent and what it did with the answers:

| Behavior | Observed |
|---|---|
| Revision offered in `initialize` | `2025-11-25` |
| `clientInfo` | name `claude-code`, title `Claude Code`, version `2.1.273` |
| `tools/list` cursors | Followed: after a first page with `nextCursor`, it asked for the second page and used both tools |
| `structuredContent` | Delivered to the model, matching the tool's `outputSchema` |
| `isError` true | Surfaced as an error, with the structured body preserved rather than replaced |
| A 42-character tool name | Called without truncation, under the host's own `mcp__<server>__<tool>` prefix |

## The compatibility client

**Codex CLI 0.154.0.** The surface must work for a client written by someone else, with no Overcoil-specific accommodation.

Verified the same way, on the same machine and day:

| Behavior | Observed |
|---|---|
| Revision offered in `initialize` | `2025-06-18` |
| `clientInfo` | name `codex-mcp-client`, title `Codex`, version `0.154.0` |
| `tools/list` cursors | **Not followed.** It sent one `tools/list`, received a page with `nextCursor`, and never asked for the second page. Repeated twice, with the same result |

**Not verified on this machine:** how this client handles `tools/call`, `structuredContent`, `isError` and `instructions`. The account signed in to it could not reach a model, so no tool call was ever made. The claims above cover only the part of the exchange that happens before the first model turn.

## What the evidence fixes in the contract

- **`tools/list` is never paginated** ([tools.md](tools.md#what-the-session-offers)). A client that stops at the first page holds an incomplete surface and cannot tell, and one such client is in front of us.
- **`structuredContent` is always mirrored** as JSON text in the result's `content`, so a client that ignores it, or a revision that predates it, still receives the whole answer.
- **A tool name stays short**, at most 48 characters by [surface.schema.json](surface.schema.json), because a host prefixes it with its own server name before the model ever sees it.

## Recording a client

A client belongs in this document only with the exact version whose behavior was observed, the date, and what was observed. [`spec/testing/mcp-clients.md`](../testing/mcp-clients.md) is the walk that observes it. A behavior nobody checked from a real client is written as unverified, with the reason, and never as a claim. When a version changes what it does, the row changes with it.
