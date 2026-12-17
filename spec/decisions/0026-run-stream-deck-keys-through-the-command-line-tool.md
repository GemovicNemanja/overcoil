# 0026 — Run Stream Deck keys through the command-line tool, from a plugin with no packages

**Status:** Proposed
**Date:** 2026-11-24
**Supersedes:** 0023 in part: that the approval endpoint begins enrollments for exactly three kind and name pairs
**Superseded by:** 0027 in part: that a key's settings offer every command its principal may list; they offer those whose file lists `stream_deck`

## Context

Decision 0024 adds a Stream Deck plugin that runs a command from a key and shows its run on the
key, connected as an enrolled client of a new kind, `stream_deck`, and left five questions to a
spike: the plugin's process and language, how it reaches the runtime, where it keeps its
credential, how the app begins its enrollment, and how keys are recorded so condition 4 of
[approval.md](../policy/approval.md#commands-that-need-no-approval) can read them.

The spike read Elgato's Stream Deck SDK documentation as published in November 2026 (SDK 3.0.6,
Stream Deck 7.6) and built a plugin under
`spikes/stream-deck/` whose 26 tests run under Node.js
24.22.0 on macOS 27.2.1 (arm64) against a stand-in Stream Deck and a stand-in command-line tool.
Nothing was installed: no Stream Deck app, no plugin, no package, and nothing downloaded. Each
claim about Stream Deck is marked **documented**, with its source, or **inferred**, with what it
rests on; the inferred ones are what the owner's check in the spike's README confirms on a Mac
with Stream Deck.

What the documentation settles:

- **A plugin is a process Stream Deck starts.** The manifest's `CodePath` "is executed when the
  Stream Deck application starts the plugin"; `Nodejs.Version` is `"20"` or `"24"`, and Node.js 24
  needs Stream Deck 7.1 or later; every Node.js plugin is started with `--enable-source-maps` and
  `--no-global-search-paths`, and `--no-addons` on 6.4 only (documented:
  <https://docs.elgato.com/streamdeck/sdk/references/manifest/>,
  <https://docs.elgato.com/streamdeck/sdk/references/changelog>, 7.1.0).
- **It talks to Stream Deck over a local WebSocket.** It gets `-port`, `-pluginUUID`,
  `-registerEvent` and `-info`, connects to the port and sends `{event, uuid}`; events such as
  `willAppear`, `keyDown` and `didReceiveSettings` arrive with a `context` naming one action
  instance, and commands such as `setImage` and `showAlert` go back. Elgato calls speaking this
  protocol from a native program "an advanced technique" it does not recommend (documented:
  <https://docs.elgato.com/streamdeck/sdk/references/websocket/plugin>). Node.js's built-in
  `WebSocket` client is no longer experimental from 22.4.0 (documented:
  <https://nodejs.org/api/globals.html>).
- **What a plugin learns about keys.** `willAppear` and `willDisappear` fire when an action appears
  or disappears through navigation; a plugin can enumerate only its visible actions; the event
  lists name none for an action's removal; and a `context` is not guaranteed to stay the same
  between runs of the app (documented:
  <https://docs.elgato.com/streamdeck/sdk/guides/actions>, the plugin WebSocket reference).
- **Where a plugin can keep things.** Action settings "are stored as plain-text and are included
  when exporting Stream Deck profiles"; global settings are stored on the Mac but "users can access
  them" (documented: <https://docs.elgato.com/streamdeck/sdk/guides/settings>).
- **Distribution.** `streamdeck pack` "creates a `.streamDeckPlugin` installer file", for
  Marketplace "or directly to users" (documented:
  <https://docs.elgato.com/streamdeck/cli/commands/pack>,
  <https://docs.elgato.com/streamdeck/sdk/introduction/distribution>). Installed plugins live in
  `~/Library/Application Support/com.elgato.StreamDeck/Plugins` (documented: Elgato's help article
  on uninstalling plugins, <https://help.elgato.com/hc/en-us/articles/11434818801293>).

The alternatives:

1. **Process and language.** (a) Elgato's TypeScript SDK, `@elgato/streamdeck`, bundled with
   rollup and packed by `@elgato/cli`: the recommended path, but a tree of npm packages runs inside
   a process that can request runs as an enrolled principal, and every build fetches it. (b) A
   native executable as `CodePath`: Elgato advises against it, and it would be a second signed
   program to build and ship. (c) A Node.js plugin in plain JavaScript modules with no package,
   speaking the documented WebSocket protocol with Node's own client.
2. **Reaching the runtime.** (a) The local protocol, directly: the plugin would implement framing,
   version negotiation, the HMAC proof, the credential file's trust checks and the starting retry a
   second time, in another language, and an older plugin left installed in Stream Deck after an
   update would speak an older protocol. (b) The command-line tool, as Raycast's shims do: one
   implementation of the client, a JSON output format with its own version (`--schema 1`), and a
   process per press.
3. **The credential.** (a) Stream Deck's action or global settings: plain text, exported with
   profiles or readable by the person, and a second home for a key. (b) The keychain: a prompt the
   plugin can't explain, and a store no other client uses. (c) `<support>/clients/stream-deck.json`,
   the credential file every client keeps (`spec/protocol/principals.md`, credential file), read
   only by the command-line tool.
4. **Key records.** The plugin can't know every key that names a command: it sees only visible
   keys, no event says a key was removed, and a key's `context` can change. A record can only be
   made when the plugin sees a key.

## Decision

- **Process and language:** option 1(c). The plugin is a Stream Deck Node.js plugin in plain
  JavaScript modules with no npm package and no build step: UUID `dev.overcoil.streamdeck`, one key
  action `dev.overcoil.streamdeck.run`, `SDKVersion` 3, `Nodejs.Version` `"24"`,
  `Software.MinimumVersion` `"7.1"` and macOS 15.0. Stream Deck's own Node.js runs it, so Overcoil
  ships no runtime for it and no program of its own that needs signing.
- **Reaching the runtime:** option 2(b). Every request is the command-line tool at
  `~/.local/bin/overcoil`, the home folder read from the user database, started without a shell as
  `--json --schema 1 --client stream-deck`; a press is `run <command-id> --follow`, whose `run.state`
  events tell the key when the run waits for Touch ID, starts and ends. The plugin never opens a
  socket.
- **The credential:** option 3(c). The plugin holds no credential and reads no file of Overcoil's;
  Stream Deck's settings hold only a key's command ID and its "Show the run on the key" choice.
- **Enrollment:** the app begins it on the approval endpoint as it does Raycast's, for the kind
  `stream_deck`, the name `stream-deck` and the display name `Stream Deck`, writes
  `<support>/clients/stream-deck.json` and approves exactly that enrollment with presence; the
  approval endpoint begins enrollments for four pairs. Connect also offers the plugin's installer,
  `Overcoil.streamDeckPlugin` in the app bundle's resources, opened with the Stream Deck app. The
  plugin can ask on its own with `client enroll --kind stream_deck --name stream-deck`, approved by
  its pairing code.
- **Key records:** the plugin reports each command a key names whenever it sees the key, with a new
  operation `key.record` behind a new capability `keys.record` that only the `stream_deck` kind is
  offered, reached as `overcoil key record <command-id>`. The runtime keeps every command ID it is
  given, without looking it up, and never removes one. Condition 4 reads these records.
- **Which commands fit a key:** a command entry gains `key_refusal`, the runtime's reason a key
  can't run it, beside `raycast_refusal`.
- [stream-deck.md](../export/stream-deck.md) states the contract; `spec/protocol/principals.md` and
  `spec/protocol/operations.md` state the enrollment.
- **The spike code is kept** as the prototype the plugin is built from; it stays outside the
  workspace and CI.

## Consequences

- **One protocol client.** Credential handling, socket checks, negotiation and the starting retry
  stay in the Rust client the CLI already tests. The plugin depends on the CLI's JSON output
  version 1 and the commands it names, so a plugin left installed after an update keeps working
  while those hold, and reports `unsupported_schema` as not connected once they don't.
- **A press costs a process.** Each press, each key record and each refresh of key settings starts
  the tool. That is the cost Raycast's shims already pay.
- **Output passes through the plugin.** `run --follow` streams `run.output` events, and the CLI
  has no follow that leaves them out, so the plugin parses each line and drops it, keeping, logging
  and showing none. A run with heavy output costs the plugin that parsing.
- **Stopping never cancels.** The tool cancels a followed run on an interrupt (`cli.md`, waiting
  and interruption), so the plugin stops following only with a termination signal.
- **No package to trust, and no SDK conveniences.** The plugin speaks a documented protocol Elgato
  supports but steers makers away from, so a change Elgato makes to it reaches Overcoil without an
  SDK release absorbing it, and key settings are a plain page, without the SDK's ready-made
  controls.
- **Records only grow.** A command once named on a key needs approval from every surface for good:
  deleting the key, choosing another command, disconnecting or removing the plugin leaves its
  record. That is the fail-closed reading of condition 4; the cost is a Touch ID for a command that
  could have run without one. A key on a page the plugin has never shown isn't recorded until it
  appears, and a press of it is the requester case of condition 4 anyway.
- **A record is a client's report that only adds.** Condition 4 reads the runtime's records, and a
  record makes a command need approval and never the reverse, so a principal that records keys it
  doesn't have can only add Touch IDs.
- **Overcoil reads one Stream Deck file.** The app reads the installed plugin's `manifest.json`
  version to tell whether the plugin is there and current; it never writes Stream Deck's folders.
- **A new toolchain.** Building the plugin brings Node.js 24 to the repository for its tests, which
  needs a standards subsection in `ENGINEERING.md` §5 and the check loop's targets.
- **Inferred, for the owner's check** (README):
  that Stream Deck loads a Node.js plugin that uses no SDK package; that `child_process` works under
  its Node.js flags; that opening the `.streamDeckPlugin` file asks the person to install it; that
  a zip of the `.sdPlugin` folder is such a file, with `streamdeck pack` at a pinned version the
  fallback; that deleting a key sends at most `willDisappear`; that the Stream Deck app's bundle
  identifier is `com.elgato.StreamDeck`; and that installed plugins are folders named
  `<UUID>.sdPlugin`.
- **Spec changes:** [stream-deck.md](../export/stream-deck.md), the export area's README,
  `spec/protocol/principals.md`, `spec/protocol/operations.md` (`client.enroll.begin`) and
  `ARCHITECTURE.md` §2.1 and §9.8. The registries follow with the plugin: `capabilities.json`,
  `operations.schema.json`, `cli.md`, the design's `keys.record` sentence,
  `tables.json` and a migration, as stream-deck.md lists them.
