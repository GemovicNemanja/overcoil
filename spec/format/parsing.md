# Parsing

How a command file's bytes become a parsed command, for format versions 1 and 2. A rule that applies to one version says so; every other rule applies to both. Parsing never executes anything, resolves no path and loads no external content. Codes and spans are reported as [diagnostics.md](diagnostics.md) describes.

## Bytes and encoding

- **Size.** A file longer than 1,048,576 bytes is rejected with `file_too_large` before any other work, spanning from offset 1,048,576 to the end of the file.
- **Encoding.** The file must be well-formed UTF-8 (RFC 3629), must not begin with a byte-order mark, and must contain no NUL byte and no CR that isn't followed by LF. Otherwise it's rejected with `encoding_invalid`, spanning the byte-order mark or the first offending byte: the first byte of an ill-formed sequence, the NUL or the CR. Only the problem at the lowest offset is reported.

## Lines

- A line terminator is LF or CRLF, and a file may mix them. A line's content excludes its terminator, and the last line may have none.
- Spans and the full-file revision use the original bytes. Only the [Run block source](#run-block-source) is normalized.
- There is no Unicode normalization. Strings are compared, measured and hashed as the exact Unicode scalar values the bytes encode, so `é` written as U+00E9 and as U+0065 U+0301 are different strings.

## File structure

1. The first line's content is exactly `---`.
2. The frontmatter ends at the first later line whose content is exactly `---`.
3. The **frontmatter text** is the lines between the two, and the **body** is every byte after the closing line.

Otherwise the file is rejected with `frontmatter_invalid`. The span is the first line's content when it isn't `---` (zero-length at offset 0 for an empty file), or the opening `---` when no line closes the frontmatter.

## Version detection

Version detection runs before YAML parsing, so a file for another version is reported as unsupported even when version 1's YAML rules would reject it.

1. Find the first frontmatter line whose content starts with `overcoil:`.
2. If the rest of that content is optional spaces, one or more ASCII digits, optional spaces and an optional `#` comment, the digits are the declared version.
3. A declared version other than `1` or `2`, including `0`, `01` and `3`, is rejected with `format_version_unsupported`, spanning the digits, and parsing stops. An implementation of version 1 alone rejects `2` the same way ([README.md](README.md#versions)).
4. Otherwise parsing continues under the declared version's rules, or version 1's when no line declares one, and the schema validates `overcoil` like any other member.

## YAML subset

The frontmatter text, and in a version 2 file a [`flow` block](#flow-blocks)'s source, is parsed as YAML 1.2.2 with the restrictions below. Text that isn't valid YAML 1.2.2 is rejected with `yaml_syntax`, spanning the whole frontmatter text, or the Run block's content lines for a flow block. The first problem in document order is reported, and parsing stops.

**Allowed:** block and flow mappings and sequences; plain, single-quoted and double-quoted scalars; literal (`|`) and folded (`>`) block scalars with an optional chomping indicator; and comments.

| Rejected | Code | Span |
|---|---|---|
| A directive, such as `%YAML 1.2` | `yaml_unsupported` | The directive's line content |
| A document marker: `---` or `...` at the start of a line, then a space, a tab or the line's end | `yaml_unsupported` | The three marker bytes |
| An anchor (`&name`), an alias (`*name`) or a tag (including `!!str` and `!`) | `yaml_unsupported` | The anchor, alias or tag |
| A merge key `<<`, in any scalar style | `yaml_unsupported` | The key |
| An explicit key (`? `) or a key that is a collection | `yaml_unsupported` | The `?` or the key |
| A block scalar indentation indicator, such as `\|2` | `yaml_unsupported` | The header |
| An escape that produces U+0000 or a surrogate, such as `\0` | `yaml_unsupported` | The quoted scalar |
| Two keys in one mapping with equal values; `name` and `"name"` are equal | `yaml_duplicate_key` | The later key |
| An ambiguous plain scalar, or a plain key that doesn't resolve to a string | `yaml_ambiguous_scalar` | The scalar |
| A number outside the ranges below | `yaml_number_out_of_range` | The scalar |
| Frontmatter nested deeper than 8 levels in a version 1 file or 12 in a version 2 file, or a flow block nested deeper than 16; each mapping and sequence is one level, and the top-level collection is level 1 | `limit_exceeded` | The first byte of the collection that exceeds it |

### Plain scalars

Quoted and block scalars are strings. A plain scalar resolves by the first matching rule, applied to its value after YAML line folding. The expressions match the whole value.

| # | Value | Resolves to |
|---|---|---|
| 1 | Empty, as in `key:` with nothing after it | null |
| 2 | `true` or `false` | boolean |
| 3 | `null` | null |
| 4 | `-?(0\|[1-9][0-9]*)` | integer, from -9,007,199,254,740,991 to 9,007,199,254,740,991 |
| 5 | `-?(0\|[1-9][0-9]*)(\.[0-9]+)?([eE][-+]?[0-9]+)?` | number, finite as an IEEE 754 double |
| 6 | `y`, `yes`, `n`, `no`, `on`, `off`, `true`, `false` or `null`, in any ASCII case | ambiguous |
| 7 | `~` | ambiguous |
| 8 | Starts with an optional `-` or `+`, then an ASCII digit, or `.` and an ASCII digit | ambiguous |
| 9 | `[-+]?\.(inf\|nan)`, in any ASCII case | ambiguous |
| 10 | Anything else | string |

Rule 8 means a value that starts like a number but isn't one must be quoted: `0755`, `1_000`, `1.0.0`, `2026-09-15`, `12:30`, `+1`, or a UUID that starts with a digit.

### Node spans

- **Plain scalar:** its first byte through its last non-space byte.
- **Quoted scalar:** its opening quote through its closing quote.
- **Block scalar:** its `|` or `>` through the end of its last content line, excluding the terminator.
- **Empty node:** zero-length, immediately after the `:` or `-` that introduces it.
- **Flow collection:** its opening bracket or brace through its closing one.
- **Block collection:** the first byte of its first entry through the last byte of its last entry's value. A sequence entry starts at its `-`, and a mapping entry at its key.

The resolved frontmatter is then validated against [frontmatter.schema.json](frontmatter.schema.json) in a version 1 file and [frontmatter-2.schema.json](frontmatter-2.schema.json) in a version 2 file ([schema failures](diagnostics.md#schema-failures)), once the [properties the format doesn't define](#properties-the-format-doesnt-define) are set aside. In a version 2 file, [runners.md](runners.md) then decides which members the command's runner and lifetime accept.

## Properties the format doesn't define

A note editor writes properties of its own into a note's frontmatter, such as the `created` and `updated` its timestamp plugins set on every save ([decision 0055](../decisions/0055-ignore-frontmatter-properties-the-format-doesnt-define.md)). A top-level frontmatter member whose key no format version defines is a **property the format doesn't define**, unless it is a [near miss](#near-misses) of a member.

- **It is ignored.** It is set aside before the schema applies and takes part in no other rule. It is outside every canonical form ([digests.md](digests.md)), so adding, changing or removing it changes only the full-file revision and never what an approval covers.
- **It is noted.** It gets the note `field_ignored`, spanning its key, with `field` its pointer. A note asks for no change, and the file stays valid.
- **Its value is read leniently.** In the value of a top-level member no version defines, a near miss's included, a plain scalar that [the table](#plain-scalars) resolves as ambiguous (rules 6 to 9), or as a number outside the ranges of rules 4 and 5, is a string, the folded text as written, since nothing reads it. So `created: 2026-12-17` and `seen: [yes, 2026-12-17T10:00]` need no quotes. Every other rule of the [YAML subset](#yaml-subset) holds in the value, a plain key that resolves to a non-string scalar such as `1` included, and every top-level key is judged as any key is.

`metadata` stays the place for properties a person writes on purpose: it is defined, inert and outside the digest, and its value is read strictly.

### Near misses

A top-level key the file's version doesn't define is a **near miss** of a member when its distance from the member's name is at most 2 for a key of 5 or more Unicode scalar values, or at most 1 for a shorter key.

- **Distance** is the optimal string alignment distance, the restricted Damerau-Levenshtein distance, over Unicode scalar values: the fewest insertions, deletions and substitutions of one scalar value, and swaps of two adjacent ones, that turn the key into the name, where no scalar value is edited again after a swap moved it.
- **Case.** ASCII letters in the key are compared as lowercase. Every member's name is lowercase ASCII.
- **Members.** The key is measured against the members of the file's version first, then against the members of every version, so `effects` in a version 1 file is a near miss of version 2's member.

A near miss is reported with `field_unknown`, spanning its key, and its message names the member: the nearest one, and the earlier in [frontmatter-2.schema.json](frontmatter-2.schema.json)'s order among members equally near. So `shedule`, `rnu`, `parms` and `Title` are near misses of `schedule`, `run`, `params` and `title`, while `tilt`, a 4-character key 2 from `title`, and `timeout`, 8 from `timeout_seconds`, are properties the format ignores.

No member is a near miss of another, and none of the properties note editors most often write is a near miss of a member: `created`, `updated`, `modified`, `date`, `publish`, `permalink`, `author`, `source`, `status`, `type` and `category`. `tags`, `aliases`, `cssclasses` and `title`, which editors write too, are members.

### Inside a member's value

Only the frontmatter's top level has properties the format ignores. An unknown key in any mapping inside a member's value, such as a parameter declaration, a schedule entry, a timing, a secret reference or a `cwd` mapping, and in a [flow block](#flow-blocks), is `field_unknown` whatever its name: a key there is almost always a mistyped member, which would otherwise fall back to its default unnoticed. Its message suggests the nearest member where one is close.

## Markdown body

The body is parsed with the block structure of CommonMark 0.31.2. Inline content is never interpreted, and everything outside the Run block is documentation.

- Block quotes and list items nested more than 32 deep are rejected with `limit_exceeded`, spanning the first byte of the container marker that exceeds the limit.
- A block is at the top level when no block quote or list item contains it.

### Run section

- **Run heading.** A body line whose content is exactly `## Run`, optionally followed by spaces or tabs, that starts a top-level ATX heading. The `#` is the line's first byte.
- **Exactly one.** A second or later Run heading is rejected with `run_section_duplicate`, spanning its line content.
- **Look-alikes.** A level-2 heading whose text is `Run` but isn't a Run heading gets the warning `run_heading_ignored`, spanning its line content, or its text line for a setext heading. That covers a heading inside a block quote or list, an indented heading, `## Run ##` and a setext heading. Other heading text, such as `## run`, gets nothing.
- **Extent.** The section runs from after the Run heading's line to before the next top-level ATX or setext heading of level 1 or 2, or to the end of the file.
- **Contents.** The section holds only blank lines and exactly one fenced code block, the **Run block**. Any other block, including a second fenced code block, is rejected with `run_section_content`, spanning that block's first line content.

### Run block

- **Opening fence:** a line of three or more backticks or tildes, immediately followed by the info string, with nothing before the fence or after the info string.
- **Closing fence:** the first later line of the same character, at least as long as the opening fence, optionally followed by spaces or tabs, with no indentation.

| Code | When | Span |
|---|---|---|
| `run_block_missing` | The body has no Run heading | Zero-length at the end of the file |
| `run_block_missing` | The Run section holds only blank lines | The Run heading's line content |
| `run_block_missing` | Every content line of the Run block is blank | The opening fence's line content |
| `run_fence_invalid` | The opening fence is indented, or the block has no closing fence. Under CommonMark an unclosed fence runs to the end of the file, so a later heading neither closes it nor ends the section. | The opening fence's line content |
| `run_runner_unsupported` | The info string isn't exactly `argv` or `bash`, or in a version 2 file `flow`: such as `sh`, `Bash`, an empty string, `argv` beside a space, or `flow` in a version 1 file | The opening fence's line content |

### Run block source

The source is the Run block's content lines, each with its terminator replaced by LF. For an `argv` or `bash` block it's what the executable digest covers, what an `argv` block is parsed from, and exactly the bytes a `bash` block runs. A `flow` block's digest covers its parsed value instead ([digests.md](digests.md#canonical-form-version-2)). Nothing else is normalized: tabs, trailing spaces, a shebang line and non-ASCII characters are kept.

## `argv` blocks

The source is parsed as one JSON text (RFC 8259). Arrays and objects nested more than 8 deep are rejected with `limit_exceeded`, spanning the bracket that exceeds the limit. An array with more than 256 elements is rejected with `limit_exceeded`, spanning the 257th element.

| Code | When | Span |
|---|---|---|
| `argv_json_invalid` | The source isn't valid JSON (such as a trailing comma, a comment or content after the array), an object has two equal keys, or a `\u` escape produces U+0000 or a lone surrogate | The Run block's content lines: from the first content byte to the start of the closing fence line |
| `argv_shape_invalid` | The value isn't a non-empty array; an element after the first is neither a string nor a parameter reference; or an object has a member other than `param`, or a `param` that isn't a string | The value |
| `argv_program_invalid` | The first element isn't a string, is a parameter reference, contains `/` without starting with it, or is empty, `.` or `..` | The first element |
| `argv_param_undeclared` | A reference names no declared parameter, compared exactly | The name's string |

- **Program.** The first element is an absolute path, which starts with `/`, or a bare name, which contains no `/`. Parameters can't choose it. Whether it exists, and what a bare name resolves to, are decided when a run is prepared, as the `environment` area specifies.
- **Arguments.** A string is one literal argument, never tokenized, expanded or interpolated: `{{word}}`, `$HOME`, `~` and `*` stay literal. A parameter reference, `{"param": "<name>"}`, becomes exactly one argument, its value's [string form](parameters.md#string-form), or for a `json` parameter the path its [binding](parameters.md#environment-bindings) holds. A parameter may be referenced any number of times or not at all.

## `bash` blocks

The source is the script, byte for byte. Parameters are never substituted into it; each reaches the script only as an [environment binding](parameters.md#environment-bindings). Shell syntax isn't validated, and lint findings never make a file invalid. How Bash starts and the environment it runs in are specified by the `environment` area.

## `flow` blocks

Version 2 only. A flow block holds no code: its content is one YAML document in the [YAML subset](#yaml-subset), the steps a flow runs ([flows.md](flows.md)).

- **Parsed in place.** The YAML is read from the Run block's content lines in the original bytes, so every node's span is an offset into the file, and a CRLF file and its LF copy differ only in their spans.
- **Nesting.** The block's top-level value is level 1, and nesting deeper than 16 levels is `limit_exceeded`, as the YAML subset's table says.
- **Shape.** The resolved value is validated against [flow.schema.json](flow.schema.json) ([schema failures](diagnostics.md#schema-failures)), then by the rules in [flows.md](flows.md). A diagnostic about the block has a `field` that starts with `/run` ([diagnostics.md](diagnostics.md#spans)).
- **No expressions.** Every string in the block is data. Nothing is interpolated, evaluated or looked up beyond the references [flows.md](flows.md#references) defines.

## The risk

`risk` is the author's statement of whether a person should decide on the command. Write `low` or `high`.

- **`high`** is for anything destructive, and anything else a person should decide on because it can't be taken back, such as a production deploy or a message to a customer. Every version of it needs the person's approval.
- **`low`** is everything else. It never asks ([eligibility.md](../policy/eligibility.md#the-rule)).
- **The earlier words still read,** in both format versions, with no diagnostic and no rewrite ([decision 0062](../decisions/0062-check-eligibility-at-dispatch.md)). `destructive` means `high`. `confirm` means `low` whose `run` defaults to `touch_id`, so it asks for Touch ID on each run unless its `run` says otherwise. A message about a value outside the set names only `low` and `high`.
- **It is behavior,** inside the executable digest under the words the canonical form has always used ([digests.md](digests.md#the-risk)). `high` and `destructive` give the same digest.
- **Composition reads the word as written.** Where a rule there names `confirm`, it holds for a file that writes it.

## The run setting

`run` says how an approved run of the command proceeds: `automatic`, with no prompt, or `touch_id`, with the person's Touch ID on every run ([approval.md](../policy/approval.md#the-run-setting)). The schemas declare its values. Both format versions take it, every kind of version 2 command included.

- **Every `risk` takes either value.** `risk` is the author's statement of what a run can change, and `run` says whether the person is asked before each run; a `high` command may say `run: automatic` and keep its honest `risk` ([decision 0052](../decisions/0052-let-a-command-of-any-risk-run-automatically.md)).
- **A missing `run` means `automatic` when `risk` is `low`, and `touch_id` when it is `high`,** or either earlier word. Writing that default and leaving `run` out mean the same and give the same digest ([digests.md](digests.md#the-run-setting)).
- **It is behavior.** It is inside the executable digest, so changing it is a new version checked for [eligibility](../policy/eligibility.md), and nothing outside the file sets it.
- **It grew both versions in place** ([README.md](README.md#versions)): a file that leaves it out reads as it did before the member existed, and an implementation that predates it refuses a file that writes it with `field_unknown`.

## The schedule

`schedule` says when the command runs on its own: a list of one to 16 entries, each one schedule ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)). An entry has the members of a schedule proposal but `overcoil_schedule`, which the file's own `overcoil` member stands in for: `timing`, `inputs`, `missed` and `overlap`, with the value grammar of [schedule.schema.json](../scheduling/schedule.schema.json) except for the file-only alternative in [file_timing](frontmatter.schema.json#/$defs/file_timing). `timing` is required; `inputs` is `{}`, `missed` skips and `overlap` blocks when left out, as a proposal's do. The frontmatter schemas declare the shape; these rules relate it to other members. Both format versions take it, every kind of version 2 command but a service included.

```yaml
schedule:
  - timing: {kind: weekly, days: [monday, wednesday, friday], times: ["09:00"], time_zone: Europe/Belgrade}
    inputs: {channel: feedback}
```

| Rule | Code | Span |
|---|---|---|
| An entry's `inputs` names a parameter the command doesn't declare | `field_unknown` | The input's key |
| An input's value isn't valid for its parameter's declaration, as a default's value must be ([parameters.md](parameters.md#values)) | `value_not_allowed` | The input's value |
| A parameter with no default that an entry's `inputs` leaves out | `field_missing` | The entry's `inputs`, or the entry when it has none |
| The command declares a `sensitive` parameter, which has no saved form | `value_not_allowed` | The value of `schedule` |
| The command declares `lifetime: service`, which no schedule runs ([runners.md](runners.md#what-the-members-mean)) | `value_not_allowed` | The value of `schedule` |

- **Quote times and instants.** A plain scalar that starts with a digit is ambiguous in the [YAML subset](#yaml-subset), so `times`, `local` and `anchor` values are written quoted, as above.
- **What the format can't check.** Whether a time zone is in the runtime's tz database, whether a `once` timing falls in a gap of its zone, and whether the command's run setting and `risk` let it run with nobody there are the runtime's to judge when the version is approved ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)). They don't make the file invalid.
- **It is behavior.** It is inside the executable digest ([digests.md](digests.md#the-schedule)), so adding, changing or removing a schedule is a new version checked for [eligibility](../policy/eligibility.md), and nothing outside the file adds a schedule to a command.
- **It grew both versions in place** ([README.md](README.md#versions)), as `run` did.

### Daily timing from settings

A daily timing that writes `from_settings`, a form [file_timing](frontmatter.schema.json#/$defs/file_timing) holds, is refused: no release reads a timing from the settings file.


## The buttons

`buttons` says which buttons a person can press the command from: `raycast` for the Raycast export ([raycast.md](../export/raycast.md)) and `stream_deck` for Stream Deck keys ([stream-deck.md](../export/stream-deck.md)), each at most once, in any order ([decision 0027](../decisions/0027-place-what-the-main-window-held.md)). The frontmatter schemas declare its values; this rule relates it to other members. Both format versions take it, every kind of version 2 command but a service included.

```yaml
buttons: [raycast, stream_deck]
```

| Rule | Code | Span |
|---|---|---|
| The command declares `lifetime: service`, which no button runs ([runners.md](runners.md#what-the-members-mean)) | `value_not_allowed` | The value of `buttons` |

- **It is not behavior.** It is outside the executable digest ([digests.md](digests.md#executable-digest)), as `enabled` is, and affects the full-file revision.
  Adding a button can exceed [admission coverage](../policy/approval.md#buttons). A run without approval must qualify independently.
- **It names kinds of button, never a key.** It holds no Stream Deck key, Raycast argument or hotkey; which keys have named the command are the runtime's records ([stream-deck.md](../export/stream-deck.md#key-records)).
- **It grew both versions in place** ([README.md](README.md#versions)), as `run` did: a file that leaves it out reads as before, and an implementation that predates it refuses a file that writes it with `field_unknown`.

## Creation content

Creation content is a command file without its `id`: what a creation proposes, since the runtime generates a new command's ID and inserts it (`ARCHITECTURE.md` §3.1). It is judged as the file it becomes.

1. **Content whose frontmatter can take no member** is judged as it is: one that fails a stage before the schema is validated, or is neither a mapping nor empty.
2. **An `id` member, valid or not, means it isn't creation content.** The operation that takes it refuses it ([`proposal.create`](../protocol/operations.md#proposalcreate)), and no diagnostic is reported.
3. **The ID is inserted** as a new line at the end of the frontmatter text, `id: ` and the ID ended by the file's line terminator, and no other byte changes. The ID is written plain when it begins with a letter, `id: bc22a7d9-…`, and in double quotes when it begins with a digit, `id: "716627e9-…"`, which a plain scalar could read as a number.
4. **The resulting file is parsed.** A missing `id` is never reported. Every other diagnostic is the file's, located in the content as given: a span after the inserted bytes moves back by their length, and a span inside them lands where they were inserted. An empty frontmatter becomes a mapping that holds the `id`, so it reports the other required members as missing instead of its own type.

The file a creation writes is exactly that file, with the generated ID, so content that is valid here is valid when it is written, and its executable digest is the written file's.
