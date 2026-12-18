# Flow patterns

Five shapes cover most routines. Throughout: give every list a `maxItems` no larger than the `max_items` that reads it; let an agent reach later steps only through declared outputs, with an `enum` wherever it picks among choices; name secrets as `env` slots and never put one in outputs; give every changing command `dry_run`; and name a shared resource, such as a checkout or a desktop app, in the `exclusive` of the work commands that use it. A service refuses `exclusive`: give its scope a lease, so no two live scopes share a port or slot, or name the resource in the `exclusive` of the work commands the scope's steps run.

**A clean-up that runs every morning.** A scan step that changes nothing reports what can go as outputs. Low-risk clearing steps follow it with `needs: [scan]`, beside each other, each bound to its part of the scan and passing `dry_run: false`. The destructive rest is `person: offer`, with the scan's count among its inputs: the person reads the offer's inputs in the app and takes it there, confirming with Touch ID when the child's run setting is `touch_id`, and types nothing but a sensitive input's value again. A file declares no confirmation target: the confirmation shows the run's prepared invocation with its inputs. Every step that runs without a person runs `automatic`, so it can be scheduled; `tidy-caches` in the `flows` section is this shape.

**An hourly triage that hands work off.** A fetch step reads what is new since a mark it keeps in `$OC_STATE_DIR`, a read-only agent step picks a bounded list of issues, each with a stable key, and only when it found any (`when`) a `for_each` step hands each issue to a fix sub-flow with `flow:` and `detach: {dedupe_key: {each: issue, path: /key}, max_live: 3, max_per_day: 6}`. The same key isn't handed off again for 7 days, and an issue over a cap becomes an offer; the step's `offer_seconds: 259200` keeps that offer open 3 days, over a weekend, since the stored mark means the issue is never fetched again. Adding `person: offer` offers every issue instead. A detached sub-flow gets its own scratch folder, where the fix flow's agent steps work and push as the `agent_cli_recipes` section's running in a repository says. Handing off unattended needs the fix flow itself to run unattended. A last step, `when` triage completed, runs the fetch command again with an input that has it store the new mark, since `$OC_STATE_DIR` belongs to one command. Propose an `interval` schedule with `overlap: skip_quietly`.

**A weekly evaluation against a running app.** A step lists the scopes, such as repositories. A scope fans out over them one at a time, leases a slot or port, starts the app as a service that reports it is ready, and fans its inner steps out over the scope's tests: each test a sub-flow that runs an agent with `retry` on `timed_out`, then a scoring step and a judge. A summary step inside the scope reads the tests with `collect`; a top-level report step reads the summaries with `collect`, and `keep` names only it. An `always` step inside the scope stops the app before the next scope starts, and the service also traps `TERM` and stops the app itself, with `stop_grace_seconds` covering that stop, since at the flow's deadline its trap is the only stop that runs. Set `timeout_seconds` to the whole run, at most 86,400. `check-sites` below is the scope part of this shape.

**An on-demand release with polling.** The release step's child is `destructive`, behind `person: wait` with a `wait_seconds`, so the flow is started by hand and nothing ships until the person opens the step in the app and confirms its run with Touch ID. A status command, `low` and approved with any inputs, is polled until it reports it is done, as `poll: {every_seconds: 60, max_seconds: 5400, until: {check: equals, path: /done, value: true}}`, then a check step runs `when` the status says it succeeded. An agent step that explains a failure runs `when` either failed, and the steps it reads declare `on_failure: continue` so their failure doesn't stop the list.

**A weekly multi-source triage.** Fetch steps run beside each other with `needs: []` and `on_failure: continue`, each with its own secret slot; one source can fan out per day with `max_parallel`. They write bulky data to `$OC_FLOW_DIR` and report counts as outputs. An aggregate step with `needs` naming every fetch step reduces everything to a bounded list with stable keys, an agent step picks the issues worth fixing, and a `for_each` step offers each through the fix sub-flow with `detach`, `person: offer` and the issue's key, so an issue isn't offered again while its offer is open or for 7 days after the person takes it; `offer_seconds: 604800` keeps each offer open until the next week's run. A command that reads `$OC_FLOW_DIR` checks that it is set, since a run alone gets none.

````markdown
---
overcoil: 2
id: "72c33d3b-7af1-404d-9362-df46f4aec990"
name: check-page
title: Check a page
risk: low
effects: none
cwd: {workspace: home, path: "."}
timeout_seconds: 60
params:
  - {name: port, type: integer, min: 1024, max: 65535}
  - {name: page, type: text, max_length: 200, pattern: "[a-z0-9/._-]*"}
outputs:
  type: object
  required: [ok, status]
  properties:
    ok: {type: boolean}
    status: {type: integer}
---

# Check a page

## Run

```bash
set -euo pipefail
code=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$OC_PORT/$OC_PAGE" || true)
jq -n --argjson c "${code:-0}" '{overcoil_result: 3, status: "complete", outputs: {ok: ($c == 200), status: $c}}' > "$OC_RESULT"
```
````

````markdown
---
overcoil: 2
id: "642dda63-e634-437a-89d8-a82886c2deca"
name: check-sites
title: Check site folders
risk: low
timeout_seconds: 3600
max_parallel: 2
params:
  - name: sites
    type: json
    schema:
      type: array
      maxItems: 4
      items:
        type: object
        required: [folder, pages]
        properties:
          folder: {type: string, maxLength: 1024}
          pages: {type: array, maxItems: 20, items: {type: string, maxLength: 200}}
---

# Check site folders

## Run

```flow
steps:
  - id: per_site
    for_each: {over: {input: sites}, as: site, max_items: 4}
    on_failure: continue
    leases: {port: {range: [8401, 8410]}}
    services:
      - id: server
        command: {id: "1ac0f019-6336-40e8-879d-c82b2ddd2153", name: serve-folder}
        inputs: {folder: {each: site, path: /folder}, port: {lease: port}}
    steps:
      - id: check
        for_each: {over: {each: site, path: /pages}, as: page, max_items: 20, max_parallel: 2}
        command: {id: "72c33d3b-7af1-404d-9362-df46f4aec990", name: check-page}
        inputs: {port: {service: server, ready: /port}, page: {each: page, path: ""}}
        retry: {attempts: 1, states: [timed_out]}
```
````
