# Diagnostics

A diagnostic has the shape in [diagnostic.schema.json](diagnostic.schema.json), and a diagnostic about a version 2 file the shape in [diagnostic-2.schema.json](diagnostic-2.schema.json), which adds version 2's codes. This document states what the schemas can't: spans, validation stages, how schema failures map to codes, order and messages. Each code's meaning is stated beside its rule in [parsing.md](parsing.md), [parameters.md](parameters.md), [runners.md](runners.md), [value-schemas.md](value-schemas.md), [flows.md](flows.md) and [composition.md](composition.md).

Codes are part of the format. Renaming or removing one, or changing what it covers, is an incompatible change ([spec/README.md](../README.md#versioning)). An error makes the file invalid, so it can't be approved or run; a warning never does; and a note, such as `field_ignored` for a [property the format doesn't define](parsing.md#properties-the-format-doesnt-define), neither does nor asks for any change.

## Spans

- A span is a half-open range of zero-based byte offsets into the original file bytes, with `start ≤ end ≤` the file's length. A zero-length span marks a position.
- Spans are measured before any normalization, so a CRLF file and its LF copy have different spans.
- Line and column are derived for display, never stored. The line is one plus the number of LF bytes before `start`. The column is one plus the number of Unicode scalar values from the start of that line to `start`.
- Every rule states its span. A frontmatter value spans its YAML node ([node spans](parsing.md#node-spans)). A missing top-level member spans the opening `---`, and a missing nested member spans the mapping that lacks it.
- A flow block's values span their YAML nodes the same way, measured in the file, and a missing member spans the mapping that lacks it.
- `field` is a JSON Pointer into the frontmatter for a frontmatter rule. For a rule about a flow block it is `/run` followed by a JSON Pointer into the block's value, so `/run` is the whole value and `/run/steps/0/id` the first step's name. Both versions also have a frontmatter member named `run`, the [run setting](parsing.md#the-run-setting), whose value is a string, so a diagnostic about it has `field` `/run` itself and spans that value in the frontmatter, while one about a flow block's whole value spans the block after the frontmatter: the span tells the two apart. Every other pointer that starts `/run/` is into a flow block.

## Stages

| Stage | Checks | On a problem |
|---|---|---|
| 1. Size | [File size](parsing.md#bytes-and-encoding) | Stop |
| 2. Encoding | [UTF-8, byte-order mark, NUL, bare CR](parsing.md#bytes-and-encoding) | Stop, reporting the lowest offset |
| 3. Structure | [Frontmatter delimiters](parsing.md#file-structure) | Stop |
| 4. Version | [Version detection](parsing.md#version-detection) | Stop |
| 5. YAML | [The YAML subset](parsing.md#yaml-subset), over the frontmatter text | Stop, reporting the first problem in document order |
| 6. Document | [Properties the format doesn't define](parsing.md#properties-the-format-doesnt-define) and near misses, the frontmatter schema, [parameter rules](parameters.md), [the Markdown body and Run section](parsing.md#markdown-body), the Run block; in a version 2 file also [runners and lifetimes](runners.md), [value schemas](value-schemas.md) and a [flow block](parsing.md#flow-blocks) with [its rules](flows.md) | Report every problem |
| 7. Composition | Version 2 flows with no error from the stages before: [composition](composition.md), against the commands the catalogue holds | Report every problem |

Stages 1 to 6 read the file alone, so they decide whether it is valid, and only they decide. Stage 7 reads other files too: its errors block a flow without making its file invalid ([composition.md](composition.md)). A reader without the catalogue, such as an offline check of one file, stops after stage 6.

Stage 6 avoids cascades:

- **One diagnostic per value.** When a value fails several keywords, only the first failing one in this order is reported: `type`; `minimum` and `maximum`; `minLength` and `maxLength`; `minItems`, `maxItems`, `minProperties` and `maxProperties`; `uniqueItems`; `enum` and `const`; `pattern`; `not`.
- **Parameters.** When a parameter's `type` fails, no other member of that parameter is checked.
- **Value schemas.** When a [value schema](value-schemas.md)'s `type` is missing or fails, no other keyword of that schema is checked, reported as unknown or checked against the [rules between keywords](value-schemas.md#rules-between-keywords).
- **Assertions.** When a flow assertion's `check` is missing or fails, no other member of that assertion is checked or reported as missing or unknown.
- **Schedules.** When a timing's `kind` or a missed-run policy's `policy` is missing or fails, no other member of that mapping is checked or reported as missing or unknown, as for an assertion's `check`. A [schedule rule](parsing.md#the-schedule) that refuses the whole `schedule`, a sensitive parameter or a service, is reported alone: no entry's inputs are judged. When `params` isn't a list, no input is judged against it. An entry whose `inputs` names a parameter the command doesn't declare doesn't also report a missing one.
- **Lists.** When a list fails `minItems` or `maxItems`, neither its items nor `uniqueItems` is checked. In a flow block, the steps and services of such a list don't count toward the [limit of 64](flows.md#limits).
- **Declared names.** For `argv_param_undeclared`, a parameter is declared when its entry is a mapping whose `name` is a string, whatever else is wrong with the entry. When `params` isn't a list, references aren't checked.
- **Run block.** When the Run block is missing, its fences are invalid or its info string is unsupported, no runner check runs. `argv_json_invalid` and `limit_exceeded` stop the remaining checks of an `argv` block.
- **Markdown depth.** `limit_exceeded` in the body stops the body's checks. Frontmatter checks still run.
- **Runner rules.** When the Run block is missing, its fences are invalid or its info string is unsupported, the [runner and lifetime rules](runners.md) don't run.
- **Flow block.** A YAML problem in a flow block is reported as stage 5 reports one, the first in document order, and stops the block's checks; the frontmatter's checks still run. When the block's value isn't a mapping, only that is reported.
- **Flow names.** For [references](flows.md#references), a step, service, item or lease is declared when its name is a string, whatever else is wrong with it or its name, so one bad step doesn't make every reference to it unknown. When a `steps` or `services` list fails `type`, `minItems` or `maxItems`, or a `leases` mapping fails `type`, `minProperties` or `maxProperties`, the names it holds are unknown, so no reference rule of the block is checked.
- **Flow order.** When a step's `needs` fails `type` or `maxItems`, holds an item that isn't a string, or names something that isn't a step written earlier in its list, what the step follows is unknown. Then no `from` or `step` reference is reported as `flow_reference_unordered` in that step, in a step that follows it directly or through other steps, or, when it is a scope, in its services and inner steps.
- **Unknown members.** A member is unknown only when no subschema that applies to its mapping declares it. A declared member whose value fails is reported for that failure alone, never also as unknown, and a member reported as unknown takes part in no other rule.
- **Top-level members.** At the frontmatter's top level only a [near miss](parsing.md#near-misses) is unknown, and no required member is reported missing beside one, since the near miss is where the fix is. A property the format ignores takes part in no rule, hides no missing member and is noted alone. Inside a member's value, a mapping with an unknown member doesn't also report a missing one.
- **Composition.** A step whose child is unresolved, of the wrong kind, part of a cycle or too deep gets no further composition check ([composition.md](composition.md)).

## Schema failures

After the YAML subset resolves the frontmatter, it's validated against [frontmatter.schema.json](frontmatter.schema.json) in a version 1 file and [frontmatter-2.schema.json](frontmatter-2.schema.json) in a version 2 file. A flow block's value is validated against [flow.schema.json](flow.schema.json), with `field` starting with `/run` as [Spans](#spans) states. A failing keyword reports this code, spanning the failing value, with `field` set to the value's JSON Pointer (RFC 6901):

| Keyword | Code | Notes |
|---|---|---|
| `required` | `field_missing` | `field` names the missing member |
| `additionalProperties`, `unevaluatedProperties` | `field_unknown` | Spans the unknown member's key. At the frontmatter's top level, a near miss alone: every other member no version defines is set aside before the schema applies ([parsing.md](parsing.md#properties-the-format-doesnt-define)) |
| `type` | `field_type` | `field` is `""` when the whole frontmatter isn't a mapping |
| `minimum`, `maximum` | `value_range` | |
| `minLength`, `maxLength` | `value_length` | |
| `minItems`, `maxItems`, `minProperties`, `maxProperties` | `item_count` | |
| `uniqueItems` | `list_duplicate` | `field` and the span name the later of two equal items |
| `enum`, `const`, `not` | `value_not_allowed` | |
| A `false` subschema for a member | `field_unknown` | Spans the member's key, as for an unknown member |
| `anyOf` whose subschemas each require one member, as a `count` assertion's `min` or `max` | `field_missing` | `field` names the member the first subschema requires, and the span is the mapping that lacks them |
| `pattern` | `value_format` | Under `propertyNames`, spans the failing key |

Three rules complete the schema:

- **Integers.** `integer` matches only values the YAML subset resolves as integers, so `10.0` is a `field_type` failure.
- **Lengths** count Unicode scalar values, as JSON Schema does. Each `cwd` path is also at most 4,096 UTF-8 bytes; a longer one reports `value_length`.
- **Patterns** use ECMA-262 syntax with Unicode semantics, so `\p{Cc}` is the control characters U+0000 to U+001F and U+007F to U+009F.

## Order

Diagnostics are reported sorted by `span.start`, then `span.end`, then `code` compared as bytes.

## Messages

- Say what's wrong and how to fix it, with the actual value or length and the bound.
- Suggest the likely fix where the format knows one: the member a near miss stands for, the closest member name inside a value, or quotes for an ambiguous scalar.
- Never quote an `env` literal or a parameter default, because either can hold a credential. The span locates them.
- Never describe a file as safe, correct or verified. A file with no errors is valid, nothing more.
- Set an apostrophe as the typographic `’` (U+2019), as the runtime's messages do ([errors.md](../protocol/errors.md#rejections-messages-and-secrets)), so the review never shows the two side by side.
- Conformance tests don't compare messages, and improving one doesn't change the format.
