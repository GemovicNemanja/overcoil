# Flows

Version 2 only. A flow is a command whose Run block is a `flow` block: a closed, declarative list of steps, each running another command or flow by its ID (`ARCHITECTURE.md` §3.10, decision 0013). It holds no code. The block is parsed as [parsing.md](parsing.md#flow-blocks) states, and [flow.schema.json](flow.schema.json) is its shape.

This document states what the block means and the rules a flow file can be checked against on its own. [composition.md](composition.md) states the checks that need the commands a flow names. How the runtime runs a flow, which gates each step passes, what an approval pins and what a person decides belong to the `policy`, `results` and `protocol` areas; this document names them only where the meaning of a member depends on them.

A flow block is data. It has no expressions, templating or inline code, and nothing in it is evaluated except the references, bindings and conditions below.

## Steps

The block's `steps` is the flow's top-level list. A step is one of two things:

- A **call step** names one child, a command in `command` or a flow in `flow`, by its ID, with `inputs` binding the child's parameters. Its run is a child run of the flow's run.
- A **scope** holds a list of inner steps in `steps`, and may start `services` before them and lease numbers to them. A scope runs no child of its own, and scopes don't nest: an inner step is always a call step.

**Names.** Every step, service, fan-out item (`as`) and lease in a block has a name from one namespace, so each name is unique across the whole block, inner steps included. A repeated name is `list_duplicate`, spanning the later one.

**Order.** `needs` lists the steps of the same list that a step follows, and they must be written before it. A step that doesn't say follows the step written before it in its list; the first step of a list follows nothing; `needs: []` follows nothing, so the step can run beside the steps before it. A step starts only once every step it needs has **settled**: it ran and ended, or it was skipped. A step that a stop or a cancellation keeps from starting settles as skipped, so every step of a list settles in the end. The first inner steps of a scope start once the scope's services are ready.

**Failure.** A step **fails** when its run ends in any state other than `succeeded`, or its task outcome is `failed`: its result reports the status `failed`, or the engine accepted none of the outputs its child declares ([result-file.md](../results/result-file.md#what-a-client-sees)). A result reporting `incomplete` isn't a failure. A step with `for_each`, or a scope, fails when one of its items or inner steps fails, and with `on_failure: stop` no further item of it starts. With `on_failure: stop`, the default, a failed step stops its list: no further step of the list starts except clean-up steps. A step with `for_each` has started once its list was read, so another step's failure leaves its items to go on. With `on_failure: continue`, the list goes on. A skipped step never fails. How a flow's own outcome is composed from its steps' belongs to the `results` area ([flows.md](../results/flows.md#the-flows-state)).

**Clean-up steps.** A step with `always: true` is a clean-up step. Clean-up steps are written after every other step of their list, so no other step ever follows one, by default or through `needs`. A clean-up step starts once every step of its list that isn't a clean-up step has settled, whether the list stopped, its steps failed, or the flow was cancelled, and once the steps it follows have settled; its `when` still applies. So the clean-up steps of a list run one after another in written order, or beside each other with `needs: []`. Only a person, in the app, can skip clean-up steps when cancelling a flow (`ARCHITECTURE.md` §4.9).

## Bindings

Each member of `inputs` sets the child parameter of the same name. A string, integer, boolean or list is a literal, written as itself. A mapping names where the value comes from, in exactly one of these forms:

| Form | Value |
|---|---|
| `{literal: <value>}` | The value itself. A literal mapping can only be written this way, since any other mapping is a form. |
| `{input: <name>}` | The flow's own parameter `<name>`. |
| `{from: <step>, output: <pointer>}` | The value at `<pointer>` in the step's outputs. |
| `{from: <step>, collect: <pointer>}` | A list of the values at `<pointer>` in the outputs of every item of a fan-out, in item order, leaving out items whose value isn't available. |
| `{from: <step>, deliverable: <label>}` | The resolved absolute path of the first deliverable with that label in the step's result, as the `results` area resolves it. |
| `{each: <name>, path: <pointer>}` | The value at `<pointer>` in the current item of the fan-out named `<name>`. |
| `{service: <name>, ready: <pointer>}` | The value at `<pointer>` in the readiness value of the scope's service `<name>`. |
| `{lease: <name>}` | The integer the current scope item leased under `<name>`. |

Pointers are JSON Pointers (RFC 6901), and the empty pointer is the whole value. A binding passes data, never a command: a value an agent produced reaches a child only through a binding or a condition the flow declares, and composition checks each against the child's declaration ([composition.md](composition.md#type-checks)).

The same forms appear in four places, each accepting some of them:

| Place | Accepts |
|---|---|
| A step's or service's `inputs` | Every form |
| `for_each.over` | Every form except `deliverable` and `lease` |
| `detach.dedupe_key` | Every form except `deliverable` |
| The block's `outputs` | `{from, output}` and `{from, collect}` |

## Conditions

`when` holds one condition, and the step runs only when it holds. A condition is one of:

| Form | Holds when |
|---|---|
| `{step: <step>, process: [<state>, ...]}` | The step's run ended in one of the listed run states (the `protocol` area's `run_state`). A condition reads only settled steps, so a state a run passes through on its way never matches. |
| `{step: <step>, task: [<status>, ...]}` | The step's task outcome has one of the listed statuses ([result-file.md](../results/result-file.md#what-a-client-sees)). |
| `{step: <step>, assert: <assertion>}` | The saved-example assertion holds over the step's outputs ([examples.md](../results/examples.md#assertions)). Its `path` points into the outputs, and it never reads an artifact. |
| `{input: <name>, assert: <assertion>}` | The saved-example assertion holds over the flow's own parameter `<name>`, the value `{input: <name>}` binds. Its `path` points into that value, and the empty pointer is the whole value, as in `{input: dry_run, assert: {check: equals, path: "", value: true}}`. |
| `{all: [...]}`, `{any: [...]}` | Every listed condition holds, or at least one does. |
| `{not: <condition>}` | The condition doesn't hold. |

A `step`, `process`, `task` or `assert` condition doesn't hold when the step didn't run, or when its outputs aren't available, and an `input` condition doesn't hold when the parameter has no value; `all`, `any` and `not` then combine the results as usual. A condition is evaluated once every step it reads has settled, and an `input` condition reads no step, so it is evaluated when the step would start. A step whose condition doesn't hold is skipped.

A condition over an agent's outputs lets the agent choose among branches the flow declares; review marks every such condition and binding (`ARCHITECTURE.md` §4.9).

An assertion, in a condition's `assert` or a poll's `until`, is checked with the file:

| Rule | Code | Span |
|---|---|---|
| A `pattern` follows the [pattern syntax](parameters.md#pattern-syntax) | `pattern_invalid` | The pattern |

## Fan-out

`for_each` runs a step once per element of a list, called an item. `over` gives the list, `as` names the item for `{each}` bindings, `max_items` bounds the list and `max_parallel` bounds how many items are live at once. On a scope, each item runs the whole scope: its services, leases and inner steps. A list longer than `max_items` fails the step without running any item; it is never truncated (`ARCHITECTURE.md` §10.2). An empty list runs no item, and the step settles without failing.

## Scopes and services

A scope's `services` each name a command declaring `lifetime: service`. They start before the scope's inner steps, in written order, and the inner steps start once every service has reported ready. The runtime stops the services when the scope's inner steps have all settled. A service binds its inputs like a step but can't read another service. Readiness, the stop and their timeouts belong to the `results` and `environment` areas ([runners.md](runners.md#what-the-members-mean)).

`leases` gives each live item of a scope one integer from each declared `range`, inclusive, distinct from the integers every other live item holds under the same lease name, in this flow or any other. A lease suits a resource such as a port number or a profile slot, and it reserves nothing outside Overcoil: another program can still take the port.

## Polls and retries

- **`poll`** runs a command step's child again, every `every_seconds`, until the assertion in `until` holds over that attempt's outputs, or `max_seconds` has passed since the first attempt started, which fails the step. No attempt starts once it has passed, so the step fails when an attempt ends whose next attempt would be due by then. Nothing runs between attempts. An attempt that fails, as [Failure](#steps) defines, fails the step at once, and no further attempt starts, so an attempt whose outputs the engine didn't accept fails it too. `until` reads outputs, never the rest of the result file, so a polled child reports what it waits on as an output. Later steps read the last attempt's outputs.
- **`retry`** runs a command step's child again, after `delay_seconds`, when an attempt ends in one of the run states `states` lists, up to `attempts` more times. Only `failed` and `timed_out` can be listed: an `interrupted_unknown` run is never retried. Later steps read the last attempt's outputs.

## People and hand-offs

- **`person`** puts a person in front of a call step's child: `wait`, `offer` or `skip` (`ARCHITECTURE.md` §4.9). What each value does, and which steps need one, belong to the `policy` area; composition requires one wherever the child's `risk` asks for a confirmation ([composition.md](composition.md#people)). A waiting step names how long it may stay parked in `wait_seconds`, after which it settles as skipped. A step that can make an offer, one with `person: offer` or `detach`, may name how long each offer it makes stays open in `offer_seconds`, up to 7 days; an offer of a step that leaves it out stays open 24 hours.
- **`detach`** hands a call step's child off as an independent run, so the flow doesn't wait for it, and nothing the run reports ever reaches the flow. `dedupe_key` names the hand-off for deduplication, and `max_live` and `max_per_day` cap the step's hand-offs alive at once and started per day. Deduplication, the caps and what happens above them belong to the `policy` and `protocol` areas.

## Outputs

- **`outputs`** declares the flow's own outputs: each member names an output and reads it from a step. A flow's outputs are **available** only when every output it declares is, so a flow used as a step has outputs exactly when all of them could be read.
- **`result`** names the step whose report becomes the flow's, or a list of steps: the first that ran gives the flow's task status and links, and every one that ran adds its summary to the flow's, in the list's order ([flows.md](../results/flows.md#the-flows-task-outcome-summary-links-and-outputs)).
- **`keep`** names the steps whose deliverables outlive the flow. What happens to every other step's artifacts belongs to the `results` area.

## References

A name in a block refers to something only from where it can be seen.

- **`needs`** names steps of the same list, written earlier.
- **A step is readable** from step X when it is a step X follows, directly or through other steps' `needs` or defaults; or an inner step of a scope X follows that way; or, when X is an inner step, a step readable from its scope. `from` in X's bindings and `step` in X's conditions read only readable steps.
- **A service's inputs** read as its scope would: `from` in them reads only the steps readable from the scope, never the scope's own inner steps, and they can read the scope's item and leases but no service.
- **The block's `outputs`, `result` and `keep`** can read every step.
- **`input`**, in a binding or a condition, names a parameter the flow's frontmatter declares.
- **`each`** names the fan-out item of the step itself, or of the scope around it. A step's own `over` can't read its own item.
- **`service`** and **`lease`** name a service or a lease of the scope around the step.

A step's outputs exist once per run of it, so a step that **fans out** relative to a reader has many. It fans out relative to X when it has its own `for_each`, or it is inside a fan-out scope that X isn't inside. A service's inputs read from inside their scope, as its inner steps do, and the block's `outputs`, `result` and `keep` read from the block, inside no scope. A binding reads such a step with `collect`, which gathers one level of fan-out; a step that fans out two levels relative to X can't be read at all. A condition reads one run, so it never names a step that fans out relative to it. A scope has no run, outputs or deliverables of its own, and a detached step's run never reports back, so neither can be read: `needs` alone may name them.

| Rule | Code | Span |
|---|---|---|
| A name refers to nothing. A step name in `needs`, `from`, `step`, `result` or `keep` names no step anywhere in the block, which includes naming a service, item or lease; `each`, `service` or `lease` names no item, service or lease where the name can see it; `input` names no flow parameter. | `flow_reference_unknown` | The name |
| A step name refers to a step the block declares that the reference can't see: `needs` names a step that isn't written earlier in the same list, including a step of another list, or `from` or `step` names a step that isn't readable from where it is used | `flow_reference_unordered` | The name |
| A step that isn't a clean-up step is written after a clean-up step of its list ([Clean-up steps](#steps)) | `flow_reference_unordered` | That step's `id` value |
| A reference reads what can't be read: `from`, `step`, `result` or `keep` names a scope or a detached step; `output` or `deliverable` reads a step that fans out relative to the reader; `collect` reads a step that doesn't fan out relative to the reader, or fans out two levels; a condition's `step` names a step that fans out relative to the step whose `when` holds it; `result` names a step that fans out | `flow_reference_unavailable` | The name |

## When an input isn't available

A value a binding reads may not exist when the step is about to start: the step it reads was skipped or didn't end with outputs, a waiting step expired, the step made an offer, a deliverable with that label isn't in the result, a pointer finds nothing in the value, or it is a sensitive flow input and the runtime restarted since the flow's request. The runtime holds a sensitive value only in memory and never stores it ([layout.md](../storage/layout.md#never-persisted)), so no restart keeps one.

- A step's outputs are **available** once its run, the last attempt for a poll or a retry, has ended and its outputs were accepted, as the `results` area decides. A sub-flow step's outputs are available when the sub-flow's are. A `collect` binding is always available, even when it gathers nothing.
- **A step with an input that isn't available doesn't run.** It settles as skipped, with the reason `input_unavailable`, and doesn't fail, so `on_failure` doesn't apply. The same holds for an unavailable `over` or `dedupe_key`.
- **Unless it already requested a run.** A step that needs a sensitive flow input a restart lost for its next run, after it had requested one, as when it is claimed again after the restart, at a retry's or a poll's next attempt, or when a waiting step is opened again, doesn't run again and fails, as a step whose run didn't succeed does.
- **The skip spreads only through data.** A step that reads the skipped step's outputs finds them unavailable and is skipped the same way; a step that only `needs` it runs, since a skipped step has settled; a condition over it doesn't hold.
- **Conditions come first.** A step whose `when` doesn't hold is skipped for its condition, whatever its inputs.
- **Clean-up steps too.** An `always` step with an unavailable input is skipped, so a clean-up step that must run binds only literals, flow inputs that aren't sensitive, and readiness values, leases and items.

How a skip is recorded, and how it counts in the flow's outcome, belong to the `results` area ([flows.md](../results/flows.md#how-a-step-settles)).

## Members that go together

| Rule | Span |
|---|---|
| A step has exactly one of `command`, `flow` and `steps` | The step's mapping when it has none; otherwise the key of the second one written |
| `inputs`, `person`, `wait_seconds`, `offer_seconds` and `detach` appear only on a call step | The key |
| `services` and `leases` appear only on a scope | The key |
| `poll` and `retry` appear only on a step with `command` | The key |
| `poll` appears without `for_each`, `retry`, `detach` and `person` | The key of the second one written |
| `detach` appears without `always`, whatever its value, `retry` and `person: wait` | The key of the second one written |
| `wait_seconds` appears only with `person: wait` | The key |
| `offer_seconds` appears only with `person: offer` or `detach` | The key |
| A binding, `over`, `dedupe_key` or output has exactly the members of one form its place accepts | The mapping |
| A condition has exactly the members of one form | The mapping |
| A lease's `range` doesn't start above its end, and a poll's `every_seconds` is at most its `max_seconds` | The lower bound's value |

Each is `member_conflict`. `person: wait` without `wait_seconds` is a schema failure, `field_missing`.

A step that breaks the first rule is judged by the children it holds: `inputs`, `person`, `wait_seconds`, `offer_seconds` and `detach` are reported only on a step with `steps` and neither `command` nor `flow`, and `services` and `leases` only on a step without `steps`. So a step with no child reports its mapping, and not also each member a call step takes.

## Limits

The schema bounds each list and number. One limit spans lists: a block holds at most 64 steps and services in all, inner steps included. The 65th, in written order, is `limit_exceeded`, spanning its mapping. Sub-flows nest at most 3 deep, which composition checks ([composition.md](composition.md#sub-flows)).
