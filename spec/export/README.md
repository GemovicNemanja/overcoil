# Export

This area specifies the buttons a person runs commands from: Overcoil's Raycast export, with the shim script Overcoil generates for a command, how the command's parameters map onto Raycast's arguments and the manifest that tells a current export from a stale, edited or missing one; and the Stream Deck plugin's keys. It formalizes `ARCHITECTURE.md` §9.4 and §9.8. Which buttons a command is on is its file's `buttons` ([parsing.md](../format/parsing.md#the-buttons), [decision 0027](../decisions/0027-place-what-the-main-window-held.md)), set by the person's agent or the Commands window's switches. A command whose file lists a button, that is exported to Raycast or that a Stream Deck key has named is on a button, so it must meet the effective button requirement ([approval.md](../policy/approval.md#commands-that-need-no-approval)). A Raycast or Stream Deck connection sees and runs only the commands on its own button ([principals.md](../protocol/principals.md#capabilities)).

A conforming implementation turns a parsed command into a shim's exact bytes, and compares a manifest with the files on disk and the commands as they are now. It decides nothing about whether a run may start: a shim runs a command through `overcoil run`, which passes every gate like any other client ([cli.md](../protocol/cli.md#what-shims-rely-on)). Generating, writing or removing a shim approves, grants and enables nothing.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Raycast shim | 1 | The `# overcoil.export 1` line of the shim ([raycast.md](raycast.md#the-shim)) |

No earlier version exists. The manifest's rows are the `storage` area's `raycast_exports` table, versioned with the database schema, and the report of them is the `protocol` area's `export.status`.

## Contract

| Document | States |
|---|---|
| [raycast.md](raycast.md) | The shim's file name and exact bytes, how metadata is escaped, how parameters map to Raycast arguments, which commands can't be exported, and what the shim tells the person for each outcome |
| [stream-deck.md](stream-deck.md) | The Stream Deck plugin's process and manifest, how it reaches the runtime through the command-line tool, what a key names and supplies, what a press requests, the key records, what a key shows, and how the plugin connects and with which capabilities |
| [manifest.md](manifest.md) | What a manifest row records, the revisions it compares, an export's state, how the export follows the files' `buttons`, and how exporting and removing touch only files Overcoil wrote and nobody edited |

## Outside this area

- The CLI behavior a shim relies on, its exit codes and error codes: [cli.md](../protocol/cli.md#what-shims-rely-on) and [errors.json](../protocol/errors.json).
- The manifest's table: [tables.json](../storage/tables.json) and the migrations.
- Connecting Raycast, which the person does once in the app, the capabilities its kind gets and what they let it do: [principals.md](../protocol/principals.md#connecting-raycast-in-the-app) and [capabilities.json](../protocol/capabilities.json).
- The export folder, `<support>/exports/raycast/`: [layout.md](../storage/layout.md). The operations that export and report, `export.raycast` and `export.status`, which the CLI, the MCP server and the app all reach: [operations.md](../protocol/operations.md). The `export` transaction: [transactions.md](../storage/transactions.md#export).

## Fixtures

| Manifest | Covers | A test compares |
|---|---|---|
| `fixtures/mapping.json` | Parameter lists and the Raycast arguments they map to, and the lists that can't be exported | The arguments, the unmapped names, or the refusal |
| `fixtures/shims.json` | Commands and the exact shim each becomes | The file name, the bytes, and the three revisions |
| `fixtures/states.json` | A manifest row, the file at its path and whether its command gives a shim now | The row's state |
| `fixtures/exports.json` | Manifest rows, files on disk and the commands an export is asked for | The writes, unchanged paths, removals, conflicts and rows afterwards, and the files once the export is carried out |

[fixtures/README.md](fixtures/README.md) describes each manifest's members.
