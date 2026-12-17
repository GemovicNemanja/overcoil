# Value schemas

Version 2 only. A value schema describes a typed JSON value with a small, bounded subset of JSON Schema. Three members hold one:

- a command's `outputs`, the values its result file reports ([runners.md](runners.md#what-the-members-mean));
- a service's `ready`, the value it writes when it is ready to serve;
- a `json` parameter's `schema`, the values it accepts ([parameters.md](parameters.md#values)).

Its shape is `$defs/value_schema` in [frontmatter-2.schema.json](frontmatter-2.schema.json): every schema names exactly one `type`, and only that type's keywords are allowed. `outputs` and `ready` must have the type `object`. A schema's depth is bounded by the frontmatter's nesting limit ([parsing.md](parsing.md#yaml-subset)). This document states what the keywords mean, the rules between them, how a value is validated, and a value's string form.

## Keywords

| Type | Keywords | A value is valid when |
|---|---|---|
| `string` | `enum`, `minLength`, `maxLength`, `pattern` | It is a string. Its length in Unicode scalar values is within `minLength` and `maxLength`, each inclusive. `pattern`, in the [pattern syntax](parameters.md#pattern-syntax), matches the whole string. With `enum`, it equals one of the listed strings. |
| `integer` | `enum`, `minimum`, `maximum` | It is an integer from -9,007,199,254,740,991 to 9,007,199,254,740,991, within `minimum` and `maximum`, each inclusive. With `enum`, it equals one of the listed integers. `1.0` and `1e2` aren't integers. |
| `boolean` | none | It is `true` or `false`. |
| `array` | `items`, `minItems`, `maxItems` | It is an array whose length is within `minItems` and `maxItems`, each inclusive, and every element is valid against `items`. `maxItems` is required, so every array is bounded. |
| `object` | `properties`, `required` | It is an object. Every member named in `required` is present, and every member `properties` declares that is present is valid against its schema. Members the schema doesn't declare are allowed and unchecked. |

A keyword that is absent sets no bound. Null is never valid: no type admits it, so a member whose value is null is invalid wherever the schema declares it.

**Patterns.** A value schema's `pattern` uses the format's own pattern syntax and matches the whole string, as a `text` parameter's does. It isn't ECMA-262, and it never searches: `[0-9]+` matches `123` but not `a123`.

## Rules between keywords

Each rule reports its code with `field` pointing at the spanned value.

| Rule | Code | Span |
|---|---|---|
| `minLength` is at most `maxLength`, `minimum` at most `maximum`, and `minItems` at most `maxItems` | `schema_conflict` | The lower bound's value |
| Every name in `required` is a member `properties` declares | `schema_conflict` | The name |
| Every `enum` value is valid against the schema's other keywords | `schema_conflict` | The value |
| A `pattern` follows the [pattern syntax](parameters.md#pattern-syntax) | `pattern_invalid` | The pattern |

## Validating a value

A value is valid against a schema when every rule in [Keywords](#keywords) holds for it and, recursively, for every element and declared member it holds. Validation needs nothing but the value and the schema: it reads no file, clock or environment. Where a value is validated, and what an invalid one does to a run, belong to the area that reads it: the `results` area for outputs and readiness values, and binding for parameters.

## String form

A JSON value's string form is its RFC 8785 serialization: no insignificant whitespace, members sorted by the UTF-16 code units of their names, and strings with only the escapes RFC 8785 requires. A value has a string form only when every number in it, in a member a schema declares or not, is an integer from -9,007,199,254,740,991 to 9,007,199,254,740,991, so each is written as base-10 digits with no leading zeros, `-` when negative, and never a fraction or an exponent. Two values have the same string form exactly when they are equal.

The string form is what a `json` parameter's binding file holds, and the form in which two `json` values are compared wherever inputs are compared, such as an approval that grants exact inputs.

## Pointers into a schema

A JSON Pointer (RFC 6901) that a flow reads from a value is checked against the value's schema before any value exists ([composition.md](composition.md#type-checks)). It **resolves** in a schema token by token, starting from the whole schema for the empty pointer:

- in an `object` schema, a token that `properties` declares resolves to that member's schema;
- in an `array` schema, a token that is an array index, `0` or a digit 1 to 9 followed by digits, resolves to `items`;
- every other token resolves to nothing, and neither does any token after it.

A pointer that resolves can still find nothing in a particular value: a member that isn't `required` may be absent, and an array may be shorter than the index.
