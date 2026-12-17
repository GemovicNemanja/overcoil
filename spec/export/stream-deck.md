# Stream Deck

An Overcoil plugin for the Stream Deck app puts commands on keys: pressing a key asks Overcoil to run its command, and the key shows that run's state (`ARCHITECTURE.md` §9.8, [decision 0024](../decisions/0024-run-commands-as-an-engine-with-one-tap-per-change.md)). [Decision 0026](../decisions/0026-run-stream-deck-keys-through-the-command-line-tool.md) chose the plugin's process, how it reaches the runtime and where its credential lives, and marks which of Stream Deck's behaviors this document relies on are documented by Elgato and which are inferred.

## The plugin

- **Process.** The plugin is a Stream Deck Node.js plugin: Stream Deck starts it with its own Node.js and talks to it over the local WebSocket its plugin protocol defines (<https://docs.elgato.com/streamdeck/sdk/references/websocket/plugin>). It is plain JavaScript modules with no npm package and no build step, and it uses Node's built-in `WebSocket` client and `child_process`.
- **Manifest.** UUID `dev.overcoil.streamdeck`; `SDKVersion` 3; `Nodejs.Version` `"24"`; `Software.MinimumVersion` `"7.1"`, the first Stream Deck with Node.js 24; one `OS` entry, `mac` at `15.0`; `Version` the product version (`ENGINEERING.md` §5) followed by `.0`. It has one action, `dev.overcoil.streamdeck.run`, named "Run command", for keys only (`Controllers` `Keypad`) and not offered in multi-actions.
- **What it never does.** It holds no credential, opens no socket of Overcoil's, reads and writes nothing under `<support>`, starts no shell, takes no path from the environment, and keeps, logs and shows none of a run's output.
- **Installing.** The app bundle carries the plugin's installer at `Contents/Resources/Overcoil.streamDeckPlugin`. Connecting a Stream Deck opens it with the Stream Deck app, which asks the person to install it into `~/Library/Application Support/com.elgato.StreamDeck/Plugins/dev.overcoil.streamdeck.sdPlugin`. The app reads that folder's `manifest.json` only for its `Version`, to tell whether the plugin is installed and whether it is the bundle's, and offers the installer again when it isn't, on setup's Stream Deck card and the Connections window's Stream Deck row ([core-screens.md](../design/core-screens.md#the-connections-window)). It opens the installer with the Stream Deck app by its bundle identifier, `com.elgato.StreamDeck`. Overcoil never writes Stream Deck's folders.

## Reaching the runtime

Every request the plugin makes is the command-line tool, as a Raycast shim's is ([cli.md](../protocol/cli.md#what-shims-rely-on)):

- **The tool** is `~/.local/bin/overcoil`, with `~` the home folder the user database records for the plugin's user, never `HOME`, and never a path inside a versioned app bundle.
- **How it starts.** Directly, never through a shell, with the plugin's environment unchanged, standard input closed and standard error discarded unread. Standard output is read as [cli-output.schema.json](../protocol/cli-output.schema.json)'s documents, one per line.
- **Who it is.** Every invocation begins `--json --schema 1 --client stream-deck`, so it acts as the principal named `stream-deck` and reads JSON output version 1.

| Purpose | Arguments after `--json --schema 1 --client stream-deck` | Sends |
|---|---|---|
| Key settings list the commands, and the plugin checks it is connected and reads each command's title ([below](#what-a-key-shows)) | `list`, then `list --cursor <cursor>` until `next_cursor` is null | `command.list` |
| A key names a command | `key record <command-id>` | `key.record` |
| A key is pressed | `run <command-id> --follow` | `command.show`, `run.request`, `run.watch` |
| The plugin asks to connect | `client enroll --kind stream_deck --name stream-deck` | `client.enroll.begin` |

- **A press** passes no input and no `--expect-schema-digest`, since there is no argument a changed schema could misread: a command that gains an input with no default is refused with `missing_input`. It passes neither `--open` nor `--show`, which need `app.open`; a run that waits for the person waits in the decision window. Each press is a new request ID, the tool's own.
- **States** reach the plugin as `run.state` event lines, the first for the state `run.request` answered with ([cli.md](../protocol/cli.md#json-mode)), so a run that waits for Touch ID says so before the person answers.
- **Output** reaches the plugin as `run.output` event lines, since `--follow` streams them; the plugin parses each line only to drop it.
- **Stopping.** A second press of the same key, or Stream Deck quitting the plugin, stops following with a termination signal, never an interrupt, which the tool answers by cancelling the run ([cli.md](../protocol/cli.md#waiting-and-interruption)). Stopping to follow leaves the run running.

## What a key is

- **A key names one command by its ID,** chosen in the key's settings in the Stream Deck app from the commands whose file lists `stream_deck` in `buttons` ([parsing.md](../format/parsing.md#the-buttons), [decision 0027](../decisions/0027-place-what-the-main-window-held.md)), which the person's agent writes or the Commands window's Stream Deck switch sets. Stream Deck keeps the key's settings, `command_id` and `show_run`, as plain text and puts them in exported profiles (<https://docs.elgato.com/streamdeck/sdk/guides/settings>), so they hold no source, no input value and no credential, as a Raycast shim holds none ([raycast.md](raycast.md)). The key's title is Stream Deck's own title, which the person types and the plugin never sets; the plugin learns it from Stream Deck's `titleParametersDidChange`, which Elgato documents for a change of the title and which is inferred, for the owner's check, to arrive also as a key appears, a title with words and `showTitle` not false counting as the person's, and an idle key's image names the command only while there is none ([below](#what-a-key-shows)).
- **Inputs.** A key's press supplies no input, so every run from a key uses the declared defaults. A command entry's `key_refusal` is why a key can't be given it, with the same shape as `raycast_refusal` ([operations.md](../protocol/operations.md#approval-and-provenance)): `unavailable` when its entry isn't present and valid, `service` for a service, `button` when its file doesn't list `stream_deck`, or `inputs` with every parameter that has no default, in declaration order, the first that applies; it is null when a key can be given it. Key settings list the commands whose file lists `stream_deck`, show one that a key can't be given without letting the person choose it, and say why.
- **A key reaches only what is on Stream Deck.** A `stream_deck` principal sees and may run only the commands whose file lists `stream_deck` ([principals.md](../protocol/principals.md#capabilities)). When a command's file stops listing it, a key that still names it is refused with `command_not_found` when pressed, which the key shows as Stream Deck's alert and then as removed ([below](#what-a-key-shows)), and key settings say the command is no longer on Stream Deck.
- **A press is an ordinary run request** by the plugin's principal, through every gate like any other ([gates.md](../policy/gates.md)). Pressing a key approves, grants and enables nothing.
- **A command on a key is on a button.** It needs an approval in force before a key's press runs it ([approval.md](../policy/approval.md#commands-that-need-no-approval), condition 4): a run requested by a `stream_deck` principal needs one whatever else is true, and a command any key has named needs one from every surface ([below](#key-records)).
- **A `touch_id` command asks on the Mac.** Its run waits in the decision window for the person's Touch ID, and the key shows that it waits for Touch ID until the run is confirmed, declined or expires.

## Key records

A key record says that a Stream Deck key has named a command. The runtime keeps them, and condition 4 reads them.

- **When the plugin records.** Each time it sees a key that names a command: when the key appears, which includes Stream Deck's start for the keys on the page it shows, when the person chooses the command in the key's settings, and before a press. It records a command again freely, since recording is idempotent, and tries again at the key's next appearance when a record fails.
- **`key.record`** takes one command ID and records it, with the principal and the time of the first record. The runtime doesn't look the ID up, so a record reveals nothing about which commands exist, and an ID no file claims yet is on a key once a file claims it. A second record of the same ID changes nothing. It writes the store, so it is refused with `integrity_lockdown` in lockdown. Its capability is `keys.record`.
- **A record is never removed,** whatever the file's `buttons` say: turning the Commands window's Stream Deck switch off removes none. Stream Deck reports no key's removal, shows a plugin only the keys on the page in view, and gives a key a `context` that may change between runs of the app (<https://docs.elgato.com/streamdeck/sdk/guides/actions>), so the plugin can't tell a deleted key from one out of view. Deleting the key, choosing another command for it, disconnecting and removing the plugin all leave the record, and the command needs approval from every surface for good.
- **A record only adds.** It makes a command need approval and never the reverse, so a principal that records commands no key names can only add Touch IDs. A key on a page Stream Deck has never shown isn't recorded until it appears; pressing it is a request by the `stream_deck` principal, which needs approval anyway.

## What a key shows

The key shows the state of the latest run its own press started, and only of runs its principal requested: idle, running, done, failed or waiting for Touch ID. Between runs it shows idle, that Overcoil isn't connected, or that its command was removed. The plugin reads each from the tool's output:

| The tool reports | The key shows |
|---|---|
| A `run.state` event with `requested`, `queued`, `starting` or `running` | Running |
| A `run.state` event with `awaiting_confirmation` | Touch ID |
| A result with exit code 0 and state `succeeded` | Done, for 10 seconds, then idle |
| A result with exit code 10 or 11 | Failed, for 10 seconds, then idle |
| An error with `runtime_unavailable`, `unsupported_schema`, `client_not_enrolled`, `client_revoked`, `authentication_failed`, `enrollment_pending`, `enrollment_rejected` or `enrollment_expired`, or no tool at its path, from any invocation | That Overcoil isn't connected, on every key, until an invocation succeeds |
| An error with `command_not_found` from a press | Stream Deck's alert, then removed |
| Any other result: a refusal, or a run that ends `rejected` | Stream Deck's alert, then idle |

- **Idle names the command.** An idle key's image carries its command's `authored.title`, or its name when it has none, from the plugin's latest successful `list`, cut to fit the key. It carries none while the person's own title stands, which Stream Deck draws over the image, or before a `list` has succeeded.
- **Removed.** A key that names a command the plugin's latest successful `list` leaves out shows that its command was removed: to the plugin's principal no current, valid file of it lists `stream_deck`, as when the file was deleted, archived, stopped listing `stream_deck` or no longer validates ([principals.md](../protocol/principals.md#capabilities)). A press refused with `command_not_found` shows it at once on every key that names that command, and it holds through a `list` that began before the refusal, until a `list` that began after it. Only a `list` that succeeds says a command is gone: before the first one, and while a `list` fails, no key turns removed, and a failure that means Overcoil isn't connected shows as that, so an outage never looks like removed commands. A key returns to idle, named again, at the first `list` that names its command. A key that names no command is idle.
- **The plugin checks without a press.** It lists the commands when a key appears and every 60 seconds while any key is in view, one list at a time, and never while none is. Each list reports whether the plugin can act as its principal, so after a disconnection every key in view shows that Overcoil isn't connected within a minute, and returns to idle, or to removed, at the first list that succeeds; it also refreshes the titles and which commands are removed.

"Show the run on the key" in the key's settings, `show_run`, on unless the person turns it off, decides whether the key shows running, Touch ID, done and failed; with it off the key stays idle through the run, and it still shows the alert, that Overcoil isn't connected and that its command was removed. The words and images are [core-screens.md](../design/core-screens.md#stream-deck)'s; done and failed follow the exit codes the tool gives a waited run ([cli.md](../protocol/cli.md#exit-codes)), never a claim beyond them.

## Connecting

- **The plugin connects as an enrolled client of a new kind, `stream_deck`,** under the name `stream-deck`, with one Touch ID in the decision window, as Raycast and the agent hosts connect (decisions 0012 and 0023): the person approves exactly that enrollment, and the approval channel stays the app's.
- **From the app.** Setup's connect step and the Connections window offer it when the Stream Deck app is installed, which the app reads as `Elgato Stream Deck.app/Contents/Info.plist` in `/Applications` or `~/Applications`. Connect begins the enrollment on the approval endpoint and approves it as [principals.md](../protocol/principals.md#connecting-the-stream-deck-plugin-in-the-app) states, writing `<support>/clients/stream-deck.json`, which the tool reads when the plugin runs it as `--client stream-deck`; then, when the plugin isn't installed or isn't the bundle's, the app opens its installer ([above](#the-plugin)).
- **From the plugin.** Key settings that find Overcoil not connected offer to connect. The plugin then runs `client enroll`, which writes the credential file and answers with a pairing code that key settings show; the request appears in the decision window, and the person approves it by matching the code, as any client's request ([principals.md](../protocol/principals.md#enrollment)). Key settings learn the outcome from their next `list`.
- **The kind's capabilities**, each reaching only the commands whose file lists `stream_deck` ([principals.md](../protocol/principals.md#capabilities)), are `catalogue.read`, to list the commands, `runs.request`, to run the one on a key, `runs.observe_own`, to show its own runs on their keys, and `keys.record`, to record the commands its keys name. It is never offered `proposals.write`, `schedules.propose`, `runs.observe_all`, `runs.cancel_own`, any `repair` capability, `app.open` or `exports.write`, so it can't approve, change or schedule a command, see a secret, read a run it didn't start, or stop a run. No other kind is offered `keys.record`.
- **Disconnecting** is revoking the principal, which ends its sessions and refuses its runs not yet past their boundary ([principals.md](../protocol/principals.md#revocation)). The keys stay in the Stream Deck app and show that Overcoil isn't connected from the plugin's next list ([above](#what-a-key-shows)), and their records stay ([above](#key-records)).

## Registries

The plugin's shapes are registered where every client's are:

| Registry | Holds |
|---|---|
| [capabilities.json](../protocol/capabilities.json) | The `stream_deck` kind with the set [above](#connecting), and the capability `keys.record` |
| [operations.schema.json](../protocol/operations.schema.json) and [operations.md](../protocol/operations.md) | `key.record`, its parameter `command_id` and its empty result, and `key_refusal`, with its reason `button`, on every command entry |
| [cli.md](../protocol/cli.md) | `key record <command-id>`, which sends `key.record` |
| [tables.json](../storage/tables.json) and [migrations/0023.sql](../storage/migrations/0023.sql) | The key records, `key_records`: a command ID, the principal that first recorded it and when |
| [core-screens.md](../design/core-screens.md#capabilities) | The sentence a connect page reads `keys.record` as |
