# Revisions and digests

The format computes three identifiers from a command file. Each is SHA-256 (FIPS 180-4), written as 64 lowercase hexadecimal digits. The invocation fingerprint, which binds an executable digest to one dispatch, belongs to the `policy` area.

| Identifier | Input | Defined for | Changes when |
|---|---|---|---|
| Full-file revision | The file's exact bytes | Every byte sequence, valid or not | Any byte changes |
| Executable digest | The canonical form's bytes | Files with no error diagnostics | Behavior changes |
| Parameter-schema digest | The schema form's bytes | Files with no error diagnostics | A parameter declaration changes |

## Full-file revision

The SHA-256 of the file's bytes exactly as stored, with no decoding or normalization: a byte-order mark, CRLF and trailing whitespace all count. It's defined for invalid files too, so a managed write can name the revision it replaces. Any edit changes it.

## Executable digest

The SHA-256 of the canonical form. Two valid files have the same executable digest exactly when their canonical forms are byte-for-byte equal.

- **Covered:** the format and canonical form versions, `id`, the runner, the Run block source, every parameter declaration except its `description`, `cwd`, `env`, `profiles`, `timeout_seconds`, `success_exit_codes`, `risk`, the [run setting](#the-run-setting) and the [schedule](#the-schedule). In a version 2 file also `outputs`, `lifetime`, `ready`, `ready_timeout_seconds`, `stop_grace_seconds`, `exclusive`, `effects` and `max_parallel`, and for a flow the flow block's value in place of its source.
- **Excluded:** `title`, `name`, `description`, `tags`, `enabled`, `buttons`, `metadata`, `aliases`, `cssclasses`, every [property the format doesn't define](parsing.md#properties-the-format-doesnt-define), parameter descriptions, YAML comments, key order and style, and every byte of the body outside the Run block's content lines, including the Run heading and the fences. In a flow block also the `name` hint of each child, and the block's YAML comments, key order and style.
- Excluded changes still change the full-file revision, so they stay visible as "changed since review". `enabled` is checked as a separate veto at dispatch, and `buttons` against the buttons the admission records ([approval.md](../policy/approval.md#buttons)), so adding a button can exceed coverage without changing this digest.

### Canonical form, version 1

The canonical form's members are [canonical.schema.json](canonical.schema.json). It's built from the parsed command:

- `canonicalization` is `1`, and `format` is the value of `overcoil`.
- **Defaults are materialized.** An absent member takes the `default` that [frontmatter.schema.json](frontmatter.schema.json) declares for it. A parameter member without a schema default (`default`, `pattern`, `min`, `max`) is null when absent. `must_exist` is `true` whenever `kind` is `file` or `directory`.
- `cwd` is `{"path": <path>, "workspace": null}` for the absolute form, and holds both strings for the workspace form.
- An `env` value is its literal string or `{"secret": <slot>}`.
- `run` holds the runner and the [Run block source](parsing.md#run-block-source).
- `params`, `profiles`, `success_exit_codes` and enum `values` keep their written order.
- `run_setting` is a member only when the file's `run` differs from its default ([The run setting](#the-run-setting)).
- `schedule` is a member only when the file has one ([The schedule](#the-schedule)).

So writing a default and omitting it give the same digest, and so do reordering keys or `env` entries, changing YAML style, CRLF line endings, and changing the fence character or length. Any change to the Run block source, including whitespace or reformatting an `argv` array, changes the digest, and so does reordering `params`, `profiles`, `success_exit_codes` or enum `values`.

### Serialization

The canonical form is written as JSON (RFC 8259) with exactly one byte sequence per value:

- **Encoding:** UTF-8 with no byte-order mark, no whitespace outside strings and no final newline.
- **Objects:** members sorted by the UTF-8 bytes of their names, which are all ASCII, as `"name":value` separated by `,`.
- **Arrays:** elements in the order above, separated by `,`.
- **Integers:** base-10 digits with no leading zeros, `-` when negative, never `+`, a fraction or an exponent. Zero is `0`.
- **Literals:** `true`, `false` and `null`.
- **Strings:** a `"`, the characters, and a `"`. Every Unicode scalar value is written as its UTF-8 bytes, including `/`, U+007F, U+2028 and all non-ASCII characters, except these:

| Character | Written as the bytes |
|---|---|
| U+0022 quotation mark | `5C 22` |
| U+005C backslash | `5C 5C` |
| U+0008, U+0009, U+000A, U+000C, U+000D | `5C` followed by `62`, `74`, `6E`, `66` or `72` (`b`, `t`, `n`, `f`, `r`) |
| Any other U+0000 to U+001F | `5C 75 30 30` followed by the value as two lowercase hexadecimal digits |

For every version 1 canonical form this is the JSON Canonicalization Scheme (RFC 8785), because every number is an integer within ±(2^53−1) and every member name is ASCII.

### Canonical form, version 2

A version 2 file's canonical form has the members of [canonical-2.schema.json](canonical-2.schema.json). It's built as version 1's is, with these differences:

- `canonicalization` is `2`, and `format` is `2`.
- **Defaults are materialized** from [frontmatter-2.schema.json](frontmatter-2.schema.json), for the members version 2 adds as for the others: `effects` is `local`, `exclusive` is empty and `lifetime` is `run` when absent, and so on. A path parameter's `within` is null when absent, and each root in it is written as `cwd` is. A `json` parameter's `default` is null when absent.
- **A member the command's kind refuses is null** ([runners.md](runners.md#members-by-kind)), never its schema default. A flow's `cwd`, `env`, `profiles`, `success_exit_codes`, `effects`, `exclusive`, `lifetime`, `outputs`, `ready` and `ready_timeout_seconds` are null; a work command's `ready`, `ready_timeout_seconds` and `max_parallel` are null; a service's `outputs` and `max_parallel` are null. A service's `exclusive` is the one exception: the kind refuses it, and its canonical form holds the schema default, an empty list, so every valid service keeps the canonical form and digest canonicalization 2 gives it ([Versions](#versions)). `outputs` is also null when a work command leaves it out.
- **`run_setting` is a member only when the file's `run` differs from its default**, and **`schedule` only when the file has one**, as in version 1 ([The run setting](#the-run-setting), [The schedule](#the-schedule)).
- **`stop_grace_seconds` is a member only when it isn't 2.** A service whose `stop_grace_seconds` is above its default of 2 has it as a member; every other canonical form has no such member, a service that writes `stop_grace_seconds: 2` included. So writing the default and leaving it out give the same digest, and every canonical form a file without the member had keeps its bytes ([Versions](#versions)).
- **Value schemas are taken as written.** `outputs`, `ready` and a `json` parameter's `schema` are their resolved values, with no default added and no keyword reordered beyond the serialization's own member order.
- `run` holds the runner and the Run block source for `argv` and `bash`. For a flow it holds `runner` and `flow`: the flow block's resolved value as written, with no default added and the `name` member removed from every child reference (each `command` and `flow` mapping of a step or service).

So reformatting a flow block's YAML, reordering its keys, adding comments or correcting a child's `name` hint leaves the digest unchanged, and so does writing a frontmatter default or omitting it. Writing a flow block's default explicitly, such as `on_failure: stop`, changes the digest, because the block is taken as written; so does any change to a value schema, including adding a bound it already implied.

The version 2 form is serialized by RFC 8785, the JSON Canonicalization Scheme: the rules in [Serialization](#serialization), except that object members are sorted by the UTF-16 code units of their names. Every number in it is an integer, written as Serialization says. A flow block's literals and a `json` parameter's `default` and `schema` can name object members with any characters, which is where the two orders can differ, in the canonical form and, for a parameter, in the schema form too; for member names that are all ASCII they agree.

### Versions

- A version 1 file always has the version 1 canonical form and a version 2 file the version 2 form, so moving a file to version 2 is a new digest, and no version 1 approval changes because version 2 exists.
- Both versions are inside the hashed bytes, so digests from different versions never compare equal.
- A change to what the canonical form includes, how a default is materialized, or how it's serialized is a new canonical form version. One kind of addition keeps the version: a member that is left out of the canonical form at its default, and that only a file with a member the format refused before can set, such as `stop_grace_seconds`. No file valid before it has a different canonical form, so no approval changes, and no two forms with different meanings compare equal.
- A behavior field added in a future format version enters the canonical form before it can affect execution.

### The risk

The canonical form's `risk` keeps the words it had before `high` existed: `low`, `confirm` or `destructive`. A file that writes `high` has `"destructive"` there, and every other file has the word it writes. So:

- every file that was valid keeps its canonical form, its digest and its approval, and no file is rewritten;
- changing `destructive` to `high` changes no digest, so it asks for no new approval;
- changing `confirm` to `low` with `run: touch_id`, which means the same, does change the digest, since both forms existed before. A `low` version needs no approval either way.

The canonical form version stays. Only a file with a value the format refused before can write `high`, and what it hashes to is the form of a file that means the same.

### The run setting

The file's `run` enters the canonical form of either version as the member `run_setting`, named apart from `run`, which holds the runner and the Run block. Its default depends on `risk` ([parsing.md](parsing.md#the-run-setting)), so `run_setting` is a member exactly when `run` is written and differs from that default: `"touch_id"` when `risk` is `low`, and `"automatic"` when it is anything else. Every other valid file has no such member, one that writes its default included.

So leaving `run` out and writing its default give the same digest, every canonical form a file had before the member existed keeps its bytes, and changing a command between `automatic` and `touch_id` changes its digest, whatever its `risk`. A file with `run: automatic` and a `risk` other than `low` was refused before [decision 0052](../decisions/0052-let-a-command-of-any-risk-run-automatically.md), so its member's value `"automatic"` changes no canonical form a valid file had. This is the addition [Versions](#versions) lets keep the canonical form version: a member left out at its default that only a file with a member the format refused before can set. `risk` is in both forms, so a change of `risk` that moves the default changes the digest through `risk`.

### The schedule

The file's `schedule` ([parsing.md](parsing.md#the-schedule)) enters the canonical form of either version as the member `schedule`, an array of one object per entry in written order. Each object has `timing` as written, and `inputs`, `missed` and `overlap` with their defaults materialized from the frontmatter schema: `{}`, `{"policy": "skip"}` and `"block"`. Within `timing`, `times` and `days` keep their written order; within `inputs`, member order is the serialization's own. A file with no `schedule` has no such member.

So a file without a schedule keeps the canonical form and digest it had before the member existed, writing a default in an entry and leaving it out give the same digest, and adding, removing, reordering or changing a schedule changes the digest, which makes it a new version subject to [eligibility](../policy/eligibility.md). This is the addition [Versions](#versions) lets keep the canonical form version: a member left out when absent that only a file with a member the format refused before can set.


## Parameter-schema digest

The SHA-256 of the schema form: the canonical form, of [version 1](#canonical-form-version-1) or [version 2](#canonical-form-version-2), with every member removed except `canonicalization`, `format` and `params`, serialized by that version's rules. Those three members keep their meaning and shape from [canonical.schema.json](canonical.schema.json) or [canonical-2.schema.json](canonical-2.schema.json), so the schema form is an object with exactly those members, written in that order.

- **Covered:** the format and canonical form versions, and every parameter declaration as the canonical form carries it: each member except `description`, with defaults materialized, in written order.
- **Excluded:** every other member of the canonical form, and everything the executable digest excludes, parameter descriptions included.

So two valid files of the same versions have the same parameter-schema digest exactly when their `params` members are byte-for-byte equal in their canonical forms. Adding, removing, renaming or reordering a parameter, or changing any member of one other than its `description`, changes it; nothing outside the declarations does. A change that leaves the executable digest unchanged leaves this one unchanged too, because the declarations are part of the canonical form.

This is the property a client's expected schema digest relies on (`stale_schema` in the `protocol` area): inputs converted or checked against one set of declarations are never bound against another set under the same digest. The digest names declarations, not behavior, so it never stands in for the executable digest, and an approval covers both.

The schema form follows the canonical form's version: a new canonical form version is a new schema form version, and its `canonicalization` member is inside the hashed bytes.

## Saved examples folder

- A command file named `<stem>.md` keeps its saved examples in the sibling directory `<stem>.examples`.
- The stem is the file name without its final three bytes, `.md`, compared and written byte for byte with no case folding or Unicode normalization. A file name that doesn't end in `.md`, or whose stem is empty, has no examples folder.
- The folder name comes from the file name, not from `name` or `id`.
- The folder's contents and revision, and which paths are command files, are outside this area.
