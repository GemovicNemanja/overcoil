# Writing a flow

A flow is a version 2 file whose Run block is a fenced `flow` block: steps in the frontmatter's YAML subset, each running another command by its ID. It is data: no expressions, templating or code.

**Frontmatter.** `overcoil: 2`, `id`, `name`, `title`, `risk` and `timeout_seconds`, the whole flow's deadline, up to 86,400 seconds, counting through sleep. Optional: `description`, `tags`, `params` (`json` included; a relative `path` resolves against the home folder) and `max_parallel`, 1 to 8 and 1 by default, the step runs live at once, fan-out items counted and services not. `cwd`, `env`, `profiles`, `success_exit_codes`, `outputs`, `effects`, `exclusive` and `lifetime` are refused: they belong to the children.

**Steps.** Every step has an `id` of a lowercase letter then lowercase letters, digits and `_`, at most 32, unique across the block with every service, fan-out item and lease. A call step names its child in `command` (a work or version 1 command) or `flow` (a sub-flow) as `{id: "<command ID>", name: <its name>}`, the name a hint checked with a warning. `inputs` sets the child's parameters, every one without a default. A scope holds inner call steps in `steps` instead; scopes don't nest.

**Bindings.** A string, integer, boolean or list is a literal, written as itself; a mapping literal is `{literal: ...}`. Every other value names its source:

- `{input: <flow parameter>}`;
- `{from: <step>, output: <pointer>}`, from that step's outputs, a pointer being a JSON Pointer such as `/files/0`, `""` the whole value;
- `{from: <step>, collect: <pointer>}`, a list of that value from every item of a fan-out;
- `{from: <step>, deliverable: <label>}`, the absolute path of the step's first deliverable with that label;
- `{each: <item>, path: <pointer>}`, from the current fan-out item;
- `{service: <service>, ready: <pointer>}`, from a scope's service's readiness value;
- `{lease: <lease>}`, the integer the current scope item leased.

Composition checks each binding's type against both declarations. A sensitive child parameter takes only a sensitive flow parameter.

**Order.** A step follows the one written before it; `needs: [a, b]` names earlier steps of its list instead, and `needs: []` runs it beside them. It starts once those settled: ran and ended, or were skipped. `from` in a step's bindings and `step` in its conditions read only a step it follows, directly or through earlier steps, an inner step of a scope it follows, or, inside a scope, what the scope can read (`flow_reference_unordered` otherwise), so a step beside others with `needs: []` reads none of them.

**Conditions.** `when` runs the step only when it holds: `{step: s, process: [succeeded]}` over its run state, `{step: s, task: [complete]}` over its task status, `{step: s, assert: {check: count, path: /files, min: 1}}`, any saved-example assertion over its outputs, `{input: dry_run, assert: {check: equals, path: "", value: true}}`, the same over one of the flow's own parameters, which can't be a `sensitive` one, and `all`, `any`, `not`. One over a step that didn't run, or has no outputs there, doesn't hold, and the step is skipped. So a step that records an offer or acts only when the flow isn't a dry run takes `when: {not: {input: dry_run, assert: {check: equals, path: "", value: true}}}`.

**Failure.** A step fails when its run didn't succeed or its task outcome is `failed`, refused outputs included. `on_failure: stop`, the default, starts no further step of its list; `continue` goes on, and the flow reports it went past a failure. A step whose input isn't available, because its producer was skipped, offered or reported nothing there, is skipped, not failed, and so are only the steps reading it.

**Clean-up steps.** `always: true` runs a step once the rest of its list settled, after a failure or cancellation too. Write them last and bind only literals, non-sensitive flow parameters, items, leases and readiness values. None runs past the deadline, after an unknown outcome at a restart, or once an approval the flow rests on changes.

**Fan-out.** `for_each: {over: <source>, as: <item>, max_items: <1 to 1000>, max_parallel: <1 to 8>}` runs the step per element. A longer list fails it, never cut, so keep the producer's `maxItems` within it. Read a fan-out from outside with `collect`; two nested fan-outs can't be read from outside both, and a condition can't read a fan-out.

**Scopes, services and leases.** A scope's `services`, up to 4, each `{id, command, inputs}`, start first; its inner steps start once all reported ready, and the services stop when they settle. `leases: {port: {range: [8401, 8410]}}` gives each live item an integer no other live item of any flow holds under that name, reserving nothing outside Overcoil. With `for_each`, each item runs the whole scope.

**Polls and retries**, on a `command` step only. `poll: {every_seconds, max_seconds, until: <assertion>}` reruns the child until the assertion holds over its outputs, with no process between attempts, failing once `max_seconds` passes or an attempt fails; not with `for_each`, `retry`, `detach` or `person`. `retry: {attempts: <1 to 3>, states: [failed, timed_out], delay_seconds}` runs a child declaring `risk: low` again. Later steps read the last attempt.

**People.** `person` is required on every step whose child's `risk` is `confirm` or `destructive` and whose child doesn't say `run: automatic`: `wait` parks the step, up to `wait_seconds`, which it requires, until the person opens and confirms it in the app, in a flow started by hand only; `offer` records an offer the person may take within its lifetime, and the step settles at once; `skip` runs under its grant when started by hand and is skipped on a schedule. A step that offered or was skipped has no outputs. On a step with `person: offer` or `detach`, `offer_seconds` sets how long each offer it makes stays open, from 1 second to 604,800 (7 days), and an offer lasts 24 hours when the step leaves it out.

**Hand-offs.** `detach: {dedupe_key: <source>, max_live: <1 to 8>, max_per_day: <1 to 50>}` starts the child as an independent run the flow neither waits for nor reads. A key this step handed off, or saw taken from its offer, in the last 7 days, or holds in an open offer, starts nothing, in any run of the flow. Over either cap a hand-off becomes an offer; with `person: offer` every one does.

**What the flow reports.** `outputs: {<name>: {from: <step>, output: <pointer>}}` (or `collect`) declares the flow's outputs; when one isn't available, its task outcome is `failed`. `result` names the step, or a list of steps, whose report the flow gives: the first that ran gives its status and links, and the summaries of all that ran are joined in the list's order, so `result: [caches, worktrees]` reports both when both ran. `keep` lists the steps whose deliverables outlive the flow; every other step artifact is removed when it ends.

**Limits and checks.** At most 64 steps and services, and sub-flows at most 3 deep, with no cycle. In the catalogue, `command_show` reports the file's diagnostics, composition ones included; those of flows are `member_conflict`, `schema_conflict`, `flow_reference_unknown`, `flow_reference_unordered`, `flow_reference_unavailable`, `child_unresolved`, `child_conflict`, `binding_unknown`, `binding_missing`, `binding_type_mismatch`, `assertion_type_mismatch`, `person_step_required`, `flow_cycle` and `flow_depth_exceeded`, with the warnings `child_name_mismatch` and `fan_out_too_large`. An error blocks approval and every run while it holds.

The flow below runs the first file of the `version_2` section and offers the person the next file, which deletes what it is given and so declares `risk: destructive`.

````markdown
---
overcoil: 2
id: "487fb612-1df3-4afc-9e25-4e48ff113f95"
name: clear-caches
title: Clear cache folders
description: Empties each listed folder under ~/Library/Caches.
risk: destructive
effects: local
cwd: {workspace: home, path: "."}
timeout_seconds: 600
params:
  - name: folders
    type: json
    schema: {type: array, maxItems: 20, items: {type: string, maxLength: 1024}}
  - {name: count, type: integer, min: 1, max: 20}
  - {name: dry_run, type: boolean, default: true}
---

# Clear cache folders

Refuses a list whose length isn't `count`, the number the person reads among the offer's inputs before taking it. With `dry_run` true it only lists what it would empty.

## Run

```bash
set -euo pipefail
[ "$(jq length "$OC_FOLDERS")" -eq "$OC_COUNT" ] || { echo "count mismatch" >&2; exit 2; }
jq -r '.[]' "$OC_FOLDERS" | while IFS= read -r dir; do
  case "$dir" in */..|*/../*) exit 2;; "$HOME"/Library/Caches/?*) ;; *) exit 2;; esac
  if [ "$OC_DRY_RUN" = true ]; then echo "would empty $dir"; else find "$dir" -mindepth 1 -delete; fi
done
```
````

````markdown
---
overcoil: 2
id: "64170504-da96-4019-8ed5-43ecb5b1f8cd"
name: tidy-caches
title: Tidy caches
description: Measures the caches and offers to clear the large ones.
risk: low
timeout_seconds: 1800
params:
  - {name: min_mb, type: integer, default: 500, min: 1, max: 100000}
---

# Tidy caches

## Run

```flow
steps:
  - id: measure
    command: {id: "65f5cea6-3dbc-4abc-b460-5e184ef3153f", name: measure-caches}
    inputs: {min_mb: {input: min_mb}}
  - id: clear
    when: {step: measure, assert: {check: count, path: /folders, min: 1}}
    command: {id: "487fb612-1df3-4afc-9e25-4e48ff113f95", name: clear-caches}
    inputs:
      folders: {from: measure, output: /folders}
      count: {from: measure, output: /count}
      dry_run: false
    person: offer
outputs:
  found: {from: measure, output: /count}
result: measure
```
````
