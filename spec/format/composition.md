# Composition

Version 2 only. Some of a flow's rules need the commands it names: whether they exist, what they declare, and whether each binding fits the parameter it sets. This document states those checks. They run over a flow file with no error ([diagnostics.md](diagnostics.md#stages)) and the files the catalogue holds, which resolve its children (`ARCHITECTURE.md` §2.2), and they read nothing else.

- **They don't touch the digest.** The executable digest is the flow file's alone ([digests.md](digests.md#canonical-form-version-2)). Composition diagnostics depend on other files too, so they are computed again whenever a command the flow reaches through its steps, directly or through sub-flows at any depth, changes, appears or disappears.
- **An error blocks the flow.** A flow with a composition error can't be approved or run while the error holds, as the `policy` area applies; a warning never blocks.
- **They are located in the flow.** Every span is an offset into the flow file, and `field` points into its flow block ([diagnostics.md](diagnostics.md#spans)).

## Children

A step's child is the command whose `id` the step's `command` or `flow` member gives, among the valid commands the catalogue holds, of format version 1 or 2. A version 1 command is a work command with no outputs. Approval plays no part: a valid file nobody has approved yet, a proposal included, resolves, and the flow's own approval is what requires every child approved ([policy](../policy/flows.md#what-a-flows-approval-binds)).

| Rule | Code | Span |
|---|---|---|
| The ID names a valid command. An ID that names nothing, an invalid file, or a command several files claim, is unresolved, and no other rule checks that step or service. | `child_unresolved` | The `id` value |
| `command` names a work command, `flow` names a flow, and a service names a service ([runners.md](runners.md)). A child of the wrong kind gets no other check. | `child_conflict` | The child mapping |
| A step with `retry` names a child whose `risk` is `low` | `child_conflict` | The `retry` key |
| A service names a child whose `risk` is `low`, or whose `run` is `automatic` ([parsing.md](parsing.md#the-run-setting)) | `child_conflict` | The child mapping |
| A `name` hint equals the command's name | `child_name_mismatch`, a warning | The `name` value |

A service has no `person` and nobody in front of it, so a service that asks for a confirmation could never start; requiring `risk: low` or `run: automatic` makes that a check error instead of a stuck flow ([People](#people)). A low-risk service that says `run: touch_id` is refused at the flow's approval instead ([flows.md](../policy/flows.md#step-grants)).

**The hint is never the name.** A child's `name` hint is outside the digest, so it can change after approval. Review and every other surface name a child by the resolved command's `name`, and show the hint only beside a `child_name_mismatch` warning.

## Sub-flows

A flow's **depth** counts the flows on the longest chain of `flow` steps below it: a flow whose steps name only commands has depth 0, and a flow that names one of those has depth 1. A flow from which a chain of `flow` steps reaches a cycle has no finite depth.

| Rule | Code | Span |
|---|---|---|
| No chain of `flow` steps leads from the flow back to itself | `flow_cycle` | The `id` value of the first step, in written order, whose child leads back |
| The flow's depth is at most 3. Not checked when the flow is on a cycle, which `flow_cycle` reports. | `flow_depth_exceeded` | The `id` value of the first step, in written order, whose child is a flow of depth 3 or more, or of no finite depth |
| A `flow` step's child has no composition error of its own. Not checked for a step whose child leads back or is too deep. | `child_conflict` | The child mapping |

A step whose child is part of a cycle, reaches one, is too deep or has composition errors of its own isn't type-checked further, so a sub-flow's outputs type is only ever read from a sub-flow with no composition error. Reading a child's own errors never loops: a step whose child reaches a cycle gets `flow_depth_exceeded` and no further check, so the sub-flows whose errors a check reads form chains that end. A child's warnings never count against its parent.

## Parameters

| Rule | Code | Span |
|---|---|---|
| Every member of a step's or service's `inputs` names a parameter the child declares | `binding_unknown` | The member's key |
| Every parameter the child declares without a default is bound | `binding_missing` | The `inputs` key, or the child mapping when there is no `inputs` |

## Type checks

Every value a binding, `over`, `dedupe_key` or flow output reads has a **type**, taken from declarations alone, and every place it goes has one too. Composition compares them.

**What a source reads.**

| Source | Type |
|---|---|
| A literal | Its own value, validated whole against the consumer's declaration |
| `{input}` | The flow parameter's declaration |
| `{from, output}` | The schema the pointer resolves to in the child's `outputs` ([value-schemas.md](value-schemas.md#pointers-into-a-schema)); for a sub-flow, in the sub-flow's outputs type below |
| `{from, collect}` | An array of what the pointer resolves to, with `maxItems` the fan-out's `max_items` |
| `{from, deliverable}` | A string |
| `{each, path}` | What the pointer resolves to in the item type: the `items` of the fan-out's `over` type |
| `{service, ready}` | What the pointer resolves to in the service's `ready` |
| `{lease}` | An integer with `minimum` and `maximum` the lease's range |

A flow's **outputs type** is an object with one member per output the flow declares, each typed by its source, and every one required. A command with no `outputs`, a version 1 command included, has no outputs, so no pointer resolves in them.

**Where it goes.** A child parameter's declaration is a type: `text`, `enum` and `path` are strings, `integer` and `boolean` are themselves, and `json` is its `schema`. `over` needs an array, `dedupe_key` a string or an integer, and a `deliverable` binding a `text` or `path` parameter.

**When a type fits.** A source's type P fits a place's type C unless one of these holds, checked recursively:

- P and C are different types: string, integer, boolean, array or object.
- C lists values, through `enum` or an `enum` parameter's `values`, and P can give one C doesn't list: P lists values that C doesn't, or P lists none.
- P lists values and one of them is invalid against C.
- Both are arrays, and P's `items` doesn't fit C's.
- Both are objects, and C requires a member P doesn't require, or a member both declare doesn't fit.

Every other bound, such as a length, a range, a pattern, `multiline` or `within`, is checked against the actual value when the step binds it, and an invalid value fails the step. A literal is checked whole, against every constraint, because its value is known.

**Sensitive values.** A sensitive child parameter can be bound only with `{input}` naming a sensitive flow parameter, and a sensitive flow parameter can be bound only to sensitive child parameters, so a value a person supplies as sensitive never becomes ordinary data.

| Rule | Code | Span |
|---|---|---|
| Every pointer a source reads resolves, every source's type fits where it goes, and every sensitive value stays sensitive | `binding_type_mismatch` | The binding, `over`, `dedupe_key` or output value |

## Assertions

An `assert` condition reads its step's outputs, an `input` condition the flow parameter's declaration as a type ([Type checks](#type-checks)), and a poll's `until` its own child's outputs. Each assertion is checked against the schema its `path` resolves to:

| Check | Needs a schema of type |
|---|---|
| `exists` | Any |
| `equals`, `not_equals` | One `value` fits, as a literal |
| `contains` | `string`, with a string `value`, or `array`, with a `value` that fits its `items` |
| `count` | `string`, `array` or `object` |
| `matches` | `string` |

| Rule | Code | Span |
|---|---|---|
| The assertion's `path` resolves, and its check suits the schema there | `assertion_type_mismatch` | The assertion mapping |
| An `input` condition names a flow parameter that isn't `sensitive` | `assertion_type_mismatch` | The assertion mapping |

A condition over a sensitive value would let it choose which steps run, and how each step settled is ordinary data in the flow result, so a sensitive flow parameter reaches nothing but the sensitive child parameters it is bound to ([Type checks](#type-checks)).

## People

A child whose `risk` is `high`, or either [earlier word](parsing.md#the-risk), and whose file leaves `run` at its default, `touch_id`, asks for a confirmation every time it runs, so its step must say what happens when no person is there. Such a child that says `run: automatic` runs as any automatic child does and needs no `person` ([parsing.md](parsing.md#the-run-setting)). Which policies need a confirmation, and what each `person` value does, belong to the `policy` area.

| Rule | Code | Span |
|---|---|---|
| A step whose child's `risk` is `high`, or either earlier word, and whose child's `run` isn't `automatic` declares `person` | `person_step_required` | The child mapping |

## Fan-out bounds

| Rule | Code | Span |
|---|---|---|
| The `over` type's `maxItems` is at most the step's `max_items`, so no valid list can be too long | `fan_out_too_large`, a warning | The `max_items` value |

A warning, because a producer may declare a larger bound than it ever reaches. A list that is too long when the step runs fails the step ([flows.md](flows.md#fan-out)).

## What a flow relies on from a child

Composition reads only what a child's file declares: its kind, `risk`, `run`, `params`, `outputs` and `ready`, and for a sub-flow its own composition errors. Everything else about a child, such as its profiles, secrets and effects, is in its own approval, which the flow's approval pins (`ARCHITECTURE.md` §4.9).

A Run block's source is opaque here: the format extracts no facts from an `argv` or `bash` block. An agent CLI's tool list, its permission mode and the prompts it reads are words inside that source, so a change to any of them is a change to the child's Run block like any other, and a new executable digest. The format never reports a child as unchanged because only such words changed. Which changes to a child are trust-relevant, and what the person must review again, belong to the `policy` area.
