# Parameters

A parameter declaration's shape is `$defs/parameter` in [frontmatter.schema.json](frontmatter.schema.json) for version 1 and in [frontmatter-2.schema.json](frontmatter-2.schema.json) for version 2: its members, types, defaults and bounds for each type. Version 2 adds the `json` type and `within` on `path` parameters, and reserves more names. This document states what the schemas can't: rules between members, which values are valid, the string form of a value, environment bindings, reserved names and the pattern syntax.

## Rules between members

Each rule reports its code with `field` pointing at the spanned value.

| Rule | Code | Span |
|---|---|---|
| Parameter names are distinct | `list_duplicate` | The later name |
| `min_length` is at most `max_length`, and `min` at most `max`. A defaulted bound counts, so `min_length: 5000` alone conflicts with the default `max_length` of 4,096. | `param_conflict` | The lower bound's value |
| `kind: file` and `kind: directory` imply existence, so neither may appear with `must_exist: false` | `param_conflict` | The `must_exist` value |
| A sensitive parameter has no default, so it's supplied on every run | `param_conflict` | The default |
| A default is a valid value for its declaration. It's checked only against constraints that are themselves valid, a `path` default only for its shape, and a `json` default only against a `schema` with no error. | `param_default_invalid` | The default |
| A `pattern` follows the [pattern syntax](#pattern-syntax) | `pattern_invalid` | The pattern |

## Values

A run supplies a typed value for each parameter by name. These rules decide whether a value is valid; binding applies them on every run, and the format applies them to defaults.

| Type | A valid value |
|---|---|
| `text` | A string whose length in Unicode scalar values is within `min_length` and `max_length`. With `multiline: false` it contains neither LF nor CR. With a `pattern`, the pattern matches the whole string. |
| `enum` | A string exactly equal to one of `values`. |
| `integer` | An integer from -9,007,199,254,740,991 to 9,007,199,254,740,991, within `min` and `max` when present. `1.0` and `1e2` aren't integers. |
| `boolean` | `true` or `false`. |
| `path` | A string of at least one Unicode scalar value. |
| `json` | Version 2 only. A JSON value valid against `schema`, as [value-schemas.md](value-schemas.md#validating-a-value) defines, that has a [string form](value-schemas.md#string-form) of at most 1,048,576 bytes. |

- **No value contains U+0000,** because every value becomes a process string.
- **No coercion.** The string `"5"` isn't the integer `5`, and null is never valid. A supplied name that no parameter declares is rejected, never ignored.
- **Every parameter is bound,** by a supplied value or its default. A parameter with neither can't run.
- **Paths aren't expanded:** `~`, `$HOME` and `*` are literal. A relative path resolves against the run's working directory. `must_exist`, `kind: file` and `kind: directory` are checked when a run is prepared and again at dispatch, and none of them confines what a command can read or write.
- **`within`** (version 2) requires the path, once resolved with every symbolic link followed, to lie under one of its roots, each resolved the way `cwd` is. It's checked when the value binds and again at dispatch, like `must_exist`, and it confines nothing either: the command can still read and write anywhere the person can. A default is checked against it only when a run binds it.

How a run request reports invalid values, and how the CLI turns its arguments into typed values, belong to the `protocol` area. The CLI accepts, for each type, exactly the string form below.

## String form

| Type | String form |
|---|---|
| `text`, `enum`, `path` | The string itself; empty text is the empty string |
| `integer` | Base-10 ASCII digits with no leading zeros, preceded by `-` when negative. Zero is `0`, never `-0`, and there's never a `+`. |
| `boolean` | `true` or `false` |
| `json` | The value's [string form](value-schemas.md#string-form): RFC 8785 canonical JSON |

An `argv` parameter reference becomes exactly one argument, the value's string form, except a `json` parameter's, which becomes its binding below: an empty string stays an empty argument, and nothing is split, trimmed or expanded.

## Environment bindings

Every run, with either runner, receives each parameter as the environment variable `OC_` followed by the parameter's name in ASCII uppercase, with the value's string form. `message` binds `OC_MESSAGE`, and `max_age_2` binds `OC_MAX_AGE_2`. Everything else about the run environment belongs to the `environment` area.

A `json` parameter's value can be far longer than an environment variable should hold, so it binds the absolute path of a file named `<name>.json` that holds its string form, in the run's input directory. A flow passes inputs to its steps as bindings, never as variables of its own, so these bindings belong to `argv` and `bash` commands. Where the input directory is, and when the file is written and removed, belong to the `environment` and `results` areas.

## Reserved names

A parameter named after one of the run's own variables would collide with it, so the schemas refuse these names, with `value_not_allowed`:

| Version | Reserved | Because the run sets |
|---|---|---|
| 1 and 2 | `run_id`, `result`, `artifact_dir`, `state_dir` | `OC_RUN_ID`, `OC_RESULT`, `OC_ARTIFACT_DIR`, `OC_STATE_DIR` |
| 2 | `input_dir`, `flow_dir`, `ready`, `parent_run_id` | `OC_INPUT_DIR`, `OC_FLOW_DIR`, `OC_READY`, `OC_PARENT_RUN_ID` |

In version 2, `dry_run` is reserved for a `boolean` parameter, because verification binds it to `true` ([runners.md](runners.md#what-the-members-mean)): a `dry_run` of any other type is `value_not_allowed` at its `type`. A version 1 file keeps version 1's reserved names, so no existing file becomes invalid.

## Pattern syntax

A `pattern` is a regular expression in a small syntax with no feature that needs backtracking, so a match runs in time linear in the value's length.

- A pattern always matches the whole value, over Unicode scalar values, with no case folding or normalization.
- A leading `^` and a trailing unescaped `$` are allowed and add nothing. Anywhere else both are rejected.

| Construct | Meaning |
|---|---|
| A character other than a metacharacter | Itself. The metacharacters are `.` `+` `*` `?` `(` `)` `\|` `[` `]` `{` `}` `^` `$` and the backslash. |
| `.` | Any Unicode scalar value except LF |
| A backslash and a metacharacter or `-` | That character |
| A backslash and `n`, `r` or `t` | LF, CR or tab |
| A backslash and `d`, `w` or `s` | An ASCII digit; an ASCII letter, digit or `_`; one of space, tab, LF, CR, form feed and vertical tab |
| A backslash and `D`, `W` or `S` | Any Unicode scalar value the lowercase form doesn't match |
| `[...]`, `[^...]` | A class or its complement, holding characters, ranges such as `a-z` whose end isn't below their start, and the backslash escapes above. Inside a class, `.` `+` `*` `?` `(` `)` `\|` `{` `}` and `$` are literal; `^` is literal except first; `-` is literal first or last; `[`, `]` and the backslash are escaped. An empty class is rejected. |
| `(...)`, `(?:...)` | A group; nothing is captured |
| `a\|b` | Either alternative; an alternative may be empty |
| `*`, `+`, `?` | Zero or more, one or more, zero or one |
| `{n}`, `{n,}`, `{n,m}` | Counted repetition, with decimal `n` and `m` and 0 ≤ `n` ≤ `m` ≤ 1,000 |

Rejected with `pattern_invalid`:

- Syntax errors, such as an unbalanced group or class, a quantifier with nothing to repeat, two quantifiers in a row (`a*?`, `a++`), or an unescaped `{` or `}` outside a quantifier.
- Backreferences, lookaround, named groups, inline flags such as `(?i)`, Unicode property classes, word boundaries, anchors other than the two above, POSIX classes such as `[[:alpha:]]`, and any other backslash escape.
- Groups nested more than 16 deep.
- A repetition weight above 1,000. An atom's weight is the product of the largest finite count of every counted quantifier on it or on a group containing it: `m`, or `n` for `{n}` and `{n,}`. `(a{10}){100}` weighs 1,000 and is allowed; `(a{10}){101}` isn't.
