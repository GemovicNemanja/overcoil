# Export fixtures

Conformance cases for the Raycast export. The manifests follow [spec/README.md](../../README.md#fixtures): every case has a `name`, a `covers` naming the rule it proves, and its inputs and expected outcome as members.

## Manifests

**`mapping.json`:** `input` is a JSON list of parameter declarations, as a command file's `params` holds them. A case either has `arguments`, each the `parameter` it carries and its `json` exactly as the shim writes it, in argument order, and `unmapped`, the parameter names no argument carries; or it has `raycast_refusal`, the refusal as `command.show` reports it: the `reason`, `inputs` or `sensitive`, and the `parameters` that stop the export, in declaration order.

**`shims.json`:** `input` is a command file and `cli` the tool path the shim calls. `file_name`, `shim` (the exact text), `schema_revision`, `metadata_revision` and `generated_hash` are what the shim is.

**`states.json`** and **`exports.json`:** `commands` maps a command's `name` to its file, and `cli` is the tool path every shim is generated with. A row is written as the `command` it names, recorded as the shim that command gives, or the shim it gives with another `cli` when the row has one, and with `schema_digest` or `metadata_revision` replaced when the row has them; its path is that shim's file name in the export directory. What is on disk is `recorded` (the row's shim bytes), `edited` (those bytes with `# edited` and a line feed after them), `link` (a symbolic link to a file that doesn't exist), `absent`, or `{"text": ...}`.

- A `states.json` case has one `row`, `disk` for its path, `now` for whether its command gives a shim now, and the `state` expected.
- An `exports.json` case has `rows`, `disk` entries each naming a `command`'s shim path or a `file` in the export directory with its `content`, and `wanted`, the commands asked for. `writes`, `unchanged`, `removals` and `conflicts` name the commands whose shim path the plan puts there, with a write's `change` and a conflict's `reason`, and `rows_after` names the rows afterwards in path order. Once the plan is carried out, every written path holds its shim, every removed path is gone, and every other path holds what it held.

The commands are harmless. The tool paths name no real installation, and a test that runs a shim runs it against a stand-in for the tool in a disposable directory, never against the real tool or Raycast.
