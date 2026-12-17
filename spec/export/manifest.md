# The export manifest

The manifest remembers every shim Overcoil wrote, so an export can tell its own files from the person's and a report can say which shims no longer match their commands (`ARCHITECTURE.md` §9.4). Its rows are the `raycast_exports` table ([tables.json](../storage/tables.json)); `export.status` reports them ([operations.md](../protocol/operations.md)).

## A row

A row describes one shim as Overcoil last wrote it:

- **`path`**: the shim's absolute path, which is the row's identity.
- **`command_id`**: the command it runs.
- **`target`**: `raycast`.
- **`schema_digest`**, **`metadata_revision`** and **`generated_hash`**: the schema revision, metadata revision and generated file hash of the bytes written ([raycast.md](raycast.md#revisions)).
- **`generated_at`**: when they were written.

`export.status` reports a row's `path` relative to the export folder ([layout.md](../storage/layout.md)), and its `schema_digest` as `schema_revision`.

## State

A row's state compares it with the file at its path and with the shim its command would give now. The first that applies is the state:

| State | When |
|---|---|
| `missing` | No regular file is at the path |
| `user_edited` | The file's SHA-256 isn't the row's `generated_hash` |
| `stale` | The command has no present, valid entry with this ID that can be exported, or the shim it would give now has another schema revision or metadata revision than the row |
| `current` | Otherwise |

A link at the path is never followed: it is not a regular file, so the row is `missing`. Reading a file is the only thing a state takes from disk; nothing is written, run or opened.

## Following the files

Which commands the export holds is the files' `buttons` ([parsing.md](../format/parsing.md#the-buttons), [decision 0027](../decisions/0027-place-what-the-main-window-held.md)): the runtime exports every present, valid command whose file lists `raycast` and that can be exported ([raycast.md](raycast.md#which-commands-can-be-exported)), and no other. It plans an export of exactly those commands, by the rules below, at start, after each catalogue change that adds, removes or changes a command whose file lists `raycast` or that a row names, and when `export.raycast` asks ([operations.md](../protocol/operations.md#exportraycast)). Whether the command is approved is not a question for the export: a shim's runs pass every gate.

- **A command whose file lists `raycast` but can't be exported** gets no shim, and its `raycast_refusal` says why.
- **A command that leaves the export**, because its file no longer lists `raycast`, is gone or can't be exported, has its shim removed as **Removal** below says, so an edited shim stays and is reported.
- **Commands exported before `buttons` existed** move into their files once ([approval.md](../policy/approval.md#buttons)), so the person's exports carry over.

## Exporting

An export is asked for one directory and every command that directory should hold, and plans every change before it makes one. For each command asked for, with the shim it gives now:

- **Addition.** Nothing is at the shim's path, and no row names it for another command: the shim is written and a row recorded. A row for the same command whose file went missing is written again.
- **Change.** A row names the path for the same command and the file there is unedited (its SHA-256 is the row's `generated_hash`), but the bytes differ from the shim: the shim replaces it and the row is updated.
- **Unchanged.** The file there already holds exactly the shim's bytes, and no row names the path for another command: nothing is written, and the row is recorded or kept.
- **Conflict.** Anything else is left as it is and reported: with the reason `user_edited` when a row names the path for this command and the file's SHA-256 isn't the row's, and `not_owned` when no row names it for this command, another command's row does, or the path holds anything but a regular file. A conflict keeps the row it had.

A command that can't be exported is reported with the parameters that stop it, and nothing is written for it.

**Removal.** A row in the directory whose command the export wasn't asked for, or whose command is gone, is removed: the file only while it is unedited, then the row. An edited file is left in place, reported as a `user_edited` conflict, and keeps its row, so a later report still shows it. Anything but a regular file at the path is left the same way, reported as `not_owned`. A missing file's row is dropped. Nothing else in the directory is ever touched.

**Writing.** Each shim is written to a new file beside its path and then renamed over it, so a reader sees the old file or the new one, never a partial file. A path that holds anything but a regular file, such as a link or a directory, is never followed or replaced. Each write and removal first looks again: a path that no longer holds what the plan saw is left alone and reported.

An export writes files and manifest rows and nothing else. It approves, grants, enables and enrolls nothing; a shim's runs pass every gate when they happen.
