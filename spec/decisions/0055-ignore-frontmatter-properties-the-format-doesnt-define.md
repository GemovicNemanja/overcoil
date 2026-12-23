# 0055 — Ignore frontmatter properties the format doesn't define, and refuse near misses of its members

**Status:** Proposed
**Date:** 2026-12-17
**Supersedes:** —
**Superseded by:** —

## Context

A command file is a Markdown note, so a person may keep commands in a note editor's vault and
register the vault as a root. Note editors and their plugins add properties to every note's
frontmatter: Obsidian's templates and timestamp plugins write `created`, `updated`, `modified` or
`date` on each save, and people add `status`, `author`, `source` and the like. Until now every
top-level member the frontmatter schema doesn't define was `field_unknown`, an error, so such a
save made the command invalid: it couldn't be approved or run, and a scheduled command stopped.
The format already defines `aliases` and `cssclasses` as inert members for this reason (`ARCHITECTURE.md`
§3.3), and `metadata` holds custom properties, but an editor doesn't know to write under it.

The values make it worse. An editor writes a date or a time unquoted, `created: 2026-12-17`, and
the YAML subset refuses an unquoted value that starts like a number but isn't one with
`yaml_ambiguous_scalar` at stage 5, before any member is judged. Accepting the key alone would
change nothing for the most common property.

The strictness protects against typos: `shedule` or `parms` silently ignored would leave a command
without the schedule or inputs its author meant. The owner decided on 2026-12-17 that an unknown
top-level key is accepted and ignored, never enters the executable digest and shows as a note; that
a near miss of a defined key stays an error with a suggestion, by a bound of Damerau-Levenshtein 2
for keys of 5 or more characters and 1 for shorter ones, compared without case; and that nested
mappings stay strict.

Three questions had live alternatives.

- **How the bound is measured.** The unrestricted Damerau-Levenshtein distance, the optimal string
  alignment distance (its restricted form), or plain Levenshtein. Plain Levenshtein counts a swap of
  two adjacent letters, the commonest typo (`rnu`), as two edits, which the bound of 1 for a short
  key would miss. The two Damerau forms differ only where a swapped pair is edited again, which no
  key near a member's short name reaches; the restricted one is simpler to state and to compute.
- **What a near miss is measured against.** The file's version's members only, or every version's.
  A version 2 member in a version 1 file, such as `effects`, is today's `field_unknown` and almost
  always a missing `overcoil: 2`; ignoring it would drop what the author meant.
- **What happens to the value.** Read by the subset unchanged, so `created: 2026-12-17` stays an
  error; read as plain text with no YAML rule at all; or read by the subset with its ambiguity rules
  waived, since nothing reads the value and the rules exist so that no value is read as a type its
  author didn't mean.

## Decision

**A top-level member no version defines is a property the format ignores, unless it is a near miss
of a member** (`spec/format/parsing.md`, properties the format doesn't define).

- It is set aside before the schema applies and takes part in no rule. It is outside every
  canonical form, so the executable and parameter-schema digests never follow it: adding, changing
  or removing one changes only the full-file revision and never asks for approval again.
- It gets a new diagnostic, `field_ignored`, with a new severity, `note`, spanning its key. A note
  asks for no change and leaves the file valid. The protocol's diagnostic already has the severity
  `note`, which the findings `check` adds use, so validation, `check`, MCP and the CLI carry it as
  they carry those.
- **Its value is read leniently.** In the value of a top-level member no version defines, a plain
  scalar the subset would refuse as ambiguous or as a number out of range is a string. Every other
  rule of the subset holds there (anchors, tags, duplicate keys, depth), and every top-level key is
  judged as before, so the leniency reaches no member the format reads.

**A near miss stays an error.** A key is a near miss of a member when, with ASCII letters compared
without case, its optimal string alignment distance from the member's name is at most 2 for a key
of 5 or more Unicode scalar values and at most 1 for a shorter key. It is measured against the
file's version's members first and then every version's, and reported as `field_unknown` naming
the closest member, the earlier in the schema's order among equally close ones. No two members are
within the bound of each other, and none of `created`, `updated`, `modified`, `date`, `publish`,
`permalink`, `author`, `source`, `status`, `type` and `category` is within it of a member; a
fixture and a unit test hold both. A required member isn't reported missing beside a near miss,
which is where the fix is, while an ignored property hides nothing.

**Inside a member's value nothing changes.** An unknown key in a parameter declaration, a schedule
entry, a secret reference, a `cwd` mapping or a flow block is `field_unknown` whatever its name:
there a key is almost always a typo whose member would otherwise fall back to its default. `metadata`
holds anything, as before.

**The format grows in place.** Both versions accept a file they refused before, which conforms with
the same meaning, and a runtime that predates this decision refuses such a file with
`field_unknown`, as `spec/README.md` asks of a reader that meets what it doesn't know. A new format
version would make every person editing in a vault rewrite `overcoil:` for a change no approval
covers. `field_unknown` now covers, at the top level, a near miss of a member only.

## Consequences

- A command kept in a note editor's vault survives the editor's saves: its digest, its approval and
  its schedules hold, and validation, `check` and MCP show each property as a note.
- **Top-level members can no longer be added in place as a refusal.** A runtime from this decision
  on ignores a top-level member it doesn't define, rather than refusing the file, so the rule
  `run`, `schedule` and `buttons` grew by, that an earlier runtime refuses the new member, no longer
  holds for the frontmatter's top level. A later top-level member is added in place only when a
  runtime that ignores it does nothing the file forbids, as a member outside every digest that only
  adds a place to press a command; any other takes a new format version, which an earlier runtime
  refuses with `format_version_unsupported`. Nested members still grow in place as before.
- A typo more than the bound from its member is ignored with a note rather than refused: `timeout`
  for `timeout_seconds` or `succes` for `success_exit_codes`. The member falls back to its default,
  a required member is still reported missing, and the note names the key, so `check` and the
  agent's validation show it.
- The fixtures `field-unknown` and `field-unknown-crlf-offsets` change: the first now pins a near
  miss, and the second becomes `field-ignored-crlf-offsets` in `valid.json`, since `timeout` is no
  near miss of any member.
