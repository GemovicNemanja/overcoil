# Version 2: typed commands, services and when to compose

**One command or a flow.** Write one command when one script does the job. Write a flow (the `flows` section) when parts need to be reviewed, granted and seen apart: a part that runs on its own beside one the person must take, a step repeated per item, a service other steps need, a wait on something outside the Mac, or an agent whose output picks which reviewed step runs next. A flow runs no code: each step runs a command approved on its own, so write those first.

**Version 2 files.** `overcoil: 2` makes a file a work command (`argv` or `bash`), a service (`lifetime: service`) or a flow (a `flow` block). A version 1 command can be a step too, but reports no outputs, so later steps read only how it ended. The `command_file` section holds for a version 2 work command, plus:

- **`outputs`**: a value schema of `type: object` describing the typed values the command reports. A flow reads these and nothing else of a result. A value schema names one `type`, `string`, `integer`, `boolean`, `array` or `object`, with only that type's keywords: `enum`, `minLength`, `maxLength`, `pattern`; `enum`, `minimum`, `maximum`; `items`, `minItems` and `maxItems`, which every array needs; `properties` and `required`. No type admits null or a fraction, and an object may hold members its schema doesn't declare.
- **`json` parameters**: `type: json` with a value `schema` and an optional `default`, never `sensitive`. The value reaches the run as a file in `$OC_INPUT_DIR`, and `OC_` plus the name holds that file's path: read it with `jq`, never as text.
- **`within`** on a `path` parameter: roots, written as `cwd` is, the value must lie under. It is checked, and confines nothing.
- **`effects`**: `none`, `local` (the default) or `external`, your statement of what a run changes. Nothing checks it.
- **`dry_run`** is reserved for a `boolean`. Verification binds it to `true` on every run of a version 2 command, so a command that changes anything declares it with `default: true`, changes nothing while it is true, and reports what it would have done. A command declaring `effects: external` without it can have no saved example (`verification_has_effects`). A flow passes `dry_run: false` to a step that must act.
- **`exclusive`**: up to 8 names of one-at-a-time resources, each a lowercase letter then lowercase letters, digits and `_`, at most 32. Two runs whose commands share a name never run at once, from any surface; the later one queues. Only a work command declares them.
- **`timeout_seconds`** stays at most 3,600.

**The result file.** A command that declares `outputs` writes `"overcoil_result": 3` (the `results` section). Outputs that are missing, invalid, or held a known secret or sensitive value are refused: the task outcome is `failed` and no step can read them. Keep outputs small; put bulky data in files.

**Variables a version 2 run may get.** `OC_INPUT_DIR` holds the `json` input files. `OC_FLOW_DIR` is a scratch folder that every step run of one flow run shares, its sub-flows' included and detached runs' not: it is removed when the flow ends, has no size limit, is never redacted, and its path holds a space, so quote it. `OC_PARENT_RUN_ID` is the flow run's ID, and `OC_READY` is a service's readiness file. A command run alone gets none of the last three, so check that `OC_FLOW_DIR` is set before relying on it.

**Services.** A service serves while the steps of a flow's scope run. It declares `lifetime: service`, `cwd`, `timeout_seconds` (required, up to 86,400), a `ready` value schema of `type: object` and optionally `ready_timeout_seconds` (default 60, up to 1,800). Once it serves, it writes one JSON value valid against `ready` to `$OC_READY`, whole: write another name, then rename it. It needs `risk: low` or `run: automatic`, declares no `outputs` or `exclusive` (its scope's `leases` keep services apart), and runs only inside a scope: it is never requested, scheduled or previewed alone. When the scope's steps settle, or a cancellation or the flow's deadline stops it, the runtime sends its process group `SIGTERM`, then `SIGKILL` once `stop_grace_seconds` pass (default 2, up to 60). A process that leaves the group, such as an app a harness starts detached, gets neither signal: trap `TERM` in the service, stop what it started and wait for that, and set `stop_grace_seconds` to cover the wait. The trap is the one stop that still runs at the flow's deadline, where no clean-up step runs.

Two complete files follow; how a version 2 file gets its `id` is in the `flow_workflow` section.

````markdown
---
overcoil: 2
id: "65f5cea6-3dbc-4abc-b460-5e184ef3153f"
name: measure-caches
title: Measure caches
description: Lists cache folders larger than a size. Changes nothing.
risk: low
effects: none
cwd: {workspace: home, path: "."}
timeout_seconds: 300
params:
  - {name: min_mb, type: integer, default: 500, min: 1, max: 100000}
outputs:
  type: object
  required: [folders, count]
  properties:
    folders: {type: array, maxItems: 20, items: {type: string, maxLength: 1024}}
    count: {type: integer, minimum: 0}
---

# Measure caches

Reports up to 20 folders under `~/Library/Caches` of at least `min_mb` megabytes.

## Run

```bash
set -euo pipefail
du -sm "$HOME"/Library/Caches/* 2>/dev/null | awk -F '\t' -v min="$OC_MIN_MB" '$1 >= min {print $2}' | head -n 20 > "$TMPDIR/big.txt" || true
jq -Rn '[inputs]' "$TMPDIR/big.txt" | jq '{overcoil_result: 3, status: "complete",
  summary: "\(length) large caches", outputs: {folders: ., count: length}}' > "$OC_RESULT"
```
````

````markdown
---
overcoil: 2
id: "1ac0f019-6336-40e8-879d-c82b2ddd2153"
name: serve-folder
title: Serve a folder
description: Serves a folder on the loopback interface until its flow scope stops it.
risk: low
lifetime: service
effects: none
cwd: {workspace: home, path: "."}
timeout_seconds: 7200
ready_timeout_seconds: 60
params:
  - {name: folder, type: path, kind: directory}
  - {name: port, type: integer, min: 8401, max: 8410}
ready:
  type: object
  required: [port]
  properties:
    port: {type: integer, minimum: 8401, maximum: 8410}
---

# Serve a folder

## Run

```bash
set -euo pipefail
python3 -m http.server "$OC_PORT" --bind 127.0.0.1 --directory "$OC_FOLDER" > /dev/null 2>&1 &
until curl -sf "http://127.0.0.1:$OC_PORT/" > /dev/null; do sleep 1; done
printf '{"port":%s}\n' "$OC_PORT" > "$OC_READY.part" && mv "$OC_READY.part" "$OC_READY"
wait
```
````
