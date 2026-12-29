# MCP client check

The owner's walk that observes a real MCP host in front of `overcoil mcp`: the compatibility client of [`spec/mcp/clients.md`](../mcp/clients.md) before a release that changes the MCP server (`ARCHITECTURE.md` §9.3), and either client whenever its version changes.

The automated side plays each host as `clients.md` records it, without the host: `crates/cli/tests/it/mcp_clients.rs` drives `overcoil mcp` with the recorded revision and `clientInfo`, reading the tool list the way the host was seen to read it, through negotiation, the tool list, paging, the MCP layer's faults and the first-connection enrollment. This walk is what those tests can't show: what the host itself sends and does with the answers. Nothing in `make check`, CI or the test suite starts a host. In a pass, the owner approves the connection.

## Rules

- **The owner's account**, with the host the owner already uses there and its sign-in. The walk changes only the host's `overcoil` server entry, and the reset removes it.
- **The host's own version.** The walk records the version the host reports and observes that version; a row in `clients.md` names it. A version other than the installed one is checked once the host in the account is at that version.
- **The owner's sign-in.** Tool calls need the host to reach a model, through the sign-in the host already has. It is never recorded in evidence. Without one that reaches a model, items C4 to C7 are recorded as not run, with that reason, and `clients.md` keeps those behaviors unverified.
- **Evidence** is the exchange the wrapper below records, trimmed to the lines an item names, and what the host showed. It holds no credential file, key or sign-in token. A pairing code expires with its enrollment and may appear.
- **Results go to the pull request that updates `clients.md`**, never into this directory. A behavior becomes a row there only with the exact host version, the date and what was observed ([Recording a client](../mcp/clients.md#recording-a-client)).

## Before you start

1. Install the build under test, and check that `~/.local/bin/overcoil version` runs.
2. Record `codex --version` or `claude --version`.
3. Make the evidence folder: `mkdir -p ~/overcoil-mcp`.
4. Check that the host has no `overcoil` server already, such as one onboarding's Connect added; remove one as the [reset](#reset) does, so the host starts only the wrapper below.
5. For Codex, save the configuration before changing it, so the reset restores it byte for byte: `cp ~/.codex/config.toml ~/overcoil-mcp/config.toml.before`. A file that doesn't exist is recorded as absent. Claude Code rewrites `~/.claude.json` by itself while it runs, so that file is not restored from a copy.
6. Record the header: `sw_vers`, the build's version and commit, the host and its version, and the date, time and time zone.

## Connecting the host

The host starts `overcoil mcp` through a wrapper that copies each direction of the exchange to a file, one JSON-RPC message per line, and sends the adapter's standard error, where it logs the pairing code, to a third. Each host gets its own credential name with `--client`, because two hosts started without one would share the credential `mcp` and one principal ([`spec/protocol/principals.md`](../protocol/principals.md#credential-file)).

The wrapper, with `<home>` replaced by the account's home folder as `echo "$HOME"` prints it, since a host may start its servers with a reduced environment:

```sh
tee -a <home>/overcoil-mcp/sent.jsonl \
  | <home>/.local/bin/overcoil mcp --client codex \
      2>><home>/overcoil-mcp/stderr.log \
  | tee -a <home>/overcoil-mcp/answered.jsonl
```

- **Codex:** add to `~/.codex/config.toml` a table `[mcp_servers.overcoil]` with `command = "/bin/sh"` and `args = ["-c", "<the wrapper>"]`.
- **Claude Code:** `claude mcp add overcoil -- /bin/sh -c '<the wrapper>'` from the empty folder C1 starts the host in, with `--client claude-code` in the wrapper.

## Items

Each item names what to do, what must happen, and the evidence. "The exchange" means `sent.jsonl` and `answered.jsonl`.

**C1. Negotiation**

- **Do:** start the host in an empty folder and let it connect.
- **Must happen:** the host's `initialize` offers a revision `clients.md` lists, and the answer carries that revision; otherwise the answer carries `2025-11-25` and the host either continues or disconnects, and which one is recorded.
- **Evidence:** the `initialize` request whole, including `capabilities` and `clientInfo`, and the answer's `protocolVersion`.

**C2. The tool list**

- **Must happen:** the host sends `tools/list`; the answer carries no `nextCursor` and every tool the session offers. Before enrollment that is `client_enroll_status`, `command_validate` and `guidance_get`.
- **Evidence:** how many `tools/list` requests the host sent, whether any carried a `cursor`, and the tool names the host shows for the server.

**C3. First connection**

- **Do:** open Overcoil and approve the request the host's connection created, as a person does, with Touch ID or the password.
- **Must happen:** the request shows the host's `clientInfo` title and version as claims, under the credential name from the wrapper; the pairing code in `stderr.log` matches the one the app shows. After approval, `answered.jsonl` holds one `notifications/tools/list_changed` once the host's next call returns.
- **Evidence:** the request as the app shows it, and whether the host sent `tools/list` again after the notification. If it didn't, quit and restart the host: the new `initialize` must bring the full list, with no second request in the app.

**C4. A call and its structured result**

- **Do:** ask the agent to list the Overcoil commands.
- **Must happen:** the host sends `tools/call` for `command_list`, and the agent's reply names the commands the result holds.
- **Evidence:** the `tools/call` request whole, including any `_meta`, and whether the agent's reply shows it read the result, which it can from either `structuredContent` or the mirrored text.

**C5. An error result**

- **Do:** ask the agent to propose a harmless command, then to run it before the person reviews it.
- **Must happen:** the answer has `isError` true and the error code `not_approved`, and the host shows it as an error to the agent, which reports that the command needs the person's approval.
- **Evidence:** the answer, and what the host and the agent showed.

**C6. Paging a listing**

- **Do:** with at least three commands in the catalogue, ask the agent to list them one per page until the listing ends.
- **Must happen:** the agent sends each `next_cursor` back unchanged in `page.cursor`, and stops at a null `next_cursor`.
- **Evidence:** the cursors sent and received.

**C7. Tool names**

- **Must happen:** the agent can call the longest tool name `answered.jsonl`'s last `tools/list` holds, under whatever prefix the host adds.
- **Evidence:** the name as the host shows it to the model.

**C8. Revocation**

- **Do:** revoke the client in Overcoil, then ask the agent for anything that calls a tool.
- **Must happen:** the call answers `client_revoked` as an error result, and nothing the agent does restores access.
- **Evidence:** the answer.

## Reset

1. Remove the `overcoil` server. For Codex, restore `~/.codex/config.toml` from the saved copy, or delete it when it was absent, and check with `cmp` that it matches. For Claude Code, run `claude mcp remove overcoil` from the folder the server was added in, and check that `~/.claude.json` holds no `overcoil` server for that folder.
2. Leave the host installed and signed in: it is the owner's.
3. Delete `~/overcoil-mcp` once its evidence is in the pull request.
4. Revoke the client in Overcoil if C8 didn't run, and delete its credential file under the support directory's `clients` folder; `uninstall.sh --remove-data` removes the folder with the rest.
