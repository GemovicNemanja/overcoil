# Command file format

This area specifies Overcoil's command file: one UTF-8 Markdown file with YAML frontmatter and one executable Run block. It formalizes `ARCHITECTURE.md` §3, composed commands (§3.10) included, with the parts of §1.3, §4.3, §4.8, §4.9, §5.3, §7.4 and §8.4 that the file itself governs.

A conforming implementation takes a file's bytes and returns a parsed command or diagnostics, plus the identifiers in [digests.md](digests.md). It reads nothing else and executes nothing.

## Versions

| Versioned format | Version | Recorded in |
|---|---|---|
| Command file format | 1 and 2 | The frontmatter's `overcoil` member |
| Executable digest canonical form, and the parameter-schema digest's schema form drawn from it | 1 for a version 1 file, 2 for a version 2 file | The canonical form's `canonicalization` member |
| Static advisories registry | 1 | The `advisories` member of [advisories.json](advisories.json) |

Overcoil accepts format versions 1 and 2. Version 2 adds flows, typed outputs, `json` parameters, `within`, services, `exclusive` and `effects`. A version 1 file keeps every version 1 rule, its canonical form and its digest, so no approval changes because version 2 exists, and the documents say which rules belong to one version only.

Version 2 gained a step's `offer_seconds` in place ([decision 0022](../decisions/0022-let-a-step-set-its-offers-lifetime-within-format-version-2.md)): a file that leaves it out reads as before, with the same digest, and a runtime that predates the member refuses a file that writes it with `field_unknown`.

Both versions gained `run`, the run setting, in place ([decision 0024](../decisions/0024-run-commands-as-an-engine-with-one-tap-per-change.md), [parsing.md](parsing.md#the-run-setting)): a file that leaves it out reads as before, with the same digest, its default following `risk`; the canonical form holds `run_setting` only when the file's `run` differs from that default; and a runtime that predates the member refuses a file that writes it with `field_unknown`.


Both versions gained the `risk` value `high` in place ([decision 0062](../decisions/0062-check-eligibility-at-dispatch.md), [parsing.md](parsing.md#the-risk)): every earlier word reads as before, with the same digest, `high` hashes as `destructive` does, and a runtime that predates the value refuses a file that writes it with `value_not_allowed`, so none misreads it.

Both versions gained `schedule` in place the same way ([decision 0024](../decisions/0024-run-commands-as-an-engine-with-one-tap-per-change.md), [parsing.md](parsing.md#the-schedule)): a file that leaves it out reads as before, with the same digest; the canonical form holds `schedule` only when the file has one; and a runtime that predates the member refuses a file that writes it with `field_unknown`. A schedule's value grammar is the scheduling area's proposal, so neither version adds a grammar of its own.

Both versions gained `buttons` in place too ([decision 0027](../decisions/0027-place-what-the-main-window-held.md), [parsing.md](parsing.md#the-buttons)): a file that leaves it out reads as before, it is outside the executable digest, so no canonical form changes, and a runtime that predates the member refuses a file that writes it with `field_unknown`.

Both versions came to ignore the [properties they don't define](parsing.md#properties-the-format-doesnt-define) in place ([decision 0055](../decisions/0055-ignore-frontmatter-properties-the-format-doesnt-define.md)): a top-level member no version defines, such as a note editor's `created`, is noted with `field_ignored` and is outside every digest, while a near miss of a member stays `field_unknown`. Every file that was valid reads as before, with the same digest, and a runtime that predates the change refuses a file with such a property with `field_unknown`. Since then a runtime ignores a top-level member it doesn't know rather than refusing it, so a later top-level member grows a version in place only when a runtime that ignores it does nothing the file forbids, as for a member outside every digest; any other takes a new format version. A nested member still grows in place as `offer_seconds` did.

A file that declares another version is reported with `format_version_unsupported` and never runs ([parsing.md](parsing.md#version-detection)). An implementation of version 1 alone reports a version 2 file the same way, so a runtime that doesn't support version 2 refuses it rather than guess (`ARCHITECTURE.md` §12).

## Contract

| File | States |
|---|---|
| [frontmatter.schema.json](frontmatter.schema.json) | Every frontmatter member and parameter declaration of version 1: types, required members, defaults, allowed values and bounds |
| [frontmatter-2.schema.json](frontmatter-2.schema.json) | The same for version 2, referencing version 1's declarations it keeps, with value schemas |
| [parsing.md](parsing.md) | Encoding and line endings, the frontmatter delimiters, version detection, the YAML subset, the Markdown body and Run section, `argv` and `bash` blocks, the run setting and the schedule |
| [parameters.md](parameters.md) | Rules that relate a parameter's members, valid values, the string form of values, `OC_` bindings, reserved names and the pattern syntax |
| [runners.md](runners.md) | Version 2's three kinds of command, work command, service and flow, the members each accepts or requires, and what the members only one kind takes mean |
| [value-schemas.md](value-schemas.md) | Value schemas, the bounded JSON Schema subset of `outputs`, `ready` and `json` parameters: keywords, rules between them, validation, a value's string form and pointers into a schema |
| [flows.md](flows.md) | What a flow block means: steps, order, failure, clean-up steps, bindings, conditions, fan-out, scopes and services, leases, polls, retries, people, hand-offs, outputs, references, unavailable inputs and the rules a flow file is checked against alone |
| [flow.schema.json](flow.schema.json) | The flow block's members, types, defaults and bounds |
| [composition.md](composition.md) | The checks that need the commands a flow names: children, sub-flows, parameters, type checks, assertions, people and fan-out bounds |
| [diagnostics.md](diagnostics.md) | Spans, validation stages, how each kind of schema failure is reported, order and messages |
| [diagnostic.schema.json](diagnostic.schema.json) | The diagnostic shape, the list of codes and the severity each carries |
| [diagnostic-2.schema.json](diagnostic-2.schema.json) | A version 2 file's diagnostics: version 1's codes and the codes version 2 adds |
| [advisories.md](advisories.md) | The static advisories the review shows beside the executable text: remote hosts, file moves and deletions, and credential-looking literals, what they don't claim, and their order |
| [advisories.json](advisories.json) | The advisory kinds, and the programs, flags, patterns and bounds the rules read |
| [digests.md](digests.md) | The full-file revision, the executable digest's canonical bytes, the parameter-schema digest, and the saved examples folder name |
| [canonical.schema.json](canonical.schema.json) | The members of the version 1 canonical form |
| [canonical-2.schema.json](canonical-2.schema.json) | The members of the version 2 canonical form |
| [guidance/command_file.md](guidance/command_file.md) | The MCP guidance section on writing a command file ([spec/mcp/guidance.md](../mcp/guidance.md)) |
| [first-run-example.md](first-run-example.md) | The harmless example command `decision.register_root` writes into a root when the person asks for it during first run ([decisions.md](../policy/decisions.md#decisionregister_root)), as `print-message.md` with a new command ID in place of the one here. It references no secret, names no profile and no protected path, so it runs without approval ([approval.md](../policy/approval.md#commands-that-need-no-approval)), and its `risk: low` makes its run setting `automatic` |
| [guidance/adopting.md](guidance/adopting.md) | The MCP guidance section on wrapping a script the person already has as a command (`ARCHITECTURE.md` §9.6) |
| [guidance/version_2.md](guidance/version_2.md), [guidance/flows.md](guidance/flows.md), [guidance/flow_patterns.md](guidance/flow_patterns.md) | The MCP guidance sections on version 2 work commands and services, on writing a flow, and on the common shapes of flows, with complete files that a runtime test parses and composes ([spec/mcp/guidance.md](../mcp/guidance.md#examples)) |

## Outside this area

- How Bash starts, the run environment, protected variable names, profiles and agent CLI recipes: the `environment` area.
- Whether programs, profiles, workspaces and secret slots exist: `check` and preflight (`ARCHITECTURE.md` §5.2).
- The invocation fingerprint, admission and grants: the `policy` area, which consumes the executable digest.
- How the protocol and the CLI carry diagnostics, and how CLI arguments become typed values: the `protocol` area.
- Result files, saved example contents and the examples folder revision: the `results` area.
- Discovery, registered roots, name uniqueness and identity conflicts (`ARCHITECTURE.md` §8.1).
- How a flow runs: its approval and child pins, step grants, gates, offers, waiting steps, parked flows and detached hand-offs, in the `policy` area; its outcome, artifacts, outputs in result files, readiness and leases, in the `results` and `environment` areas; and its operations and records, in the `protocol` and `storage` areas.

## Fixtures

| Manifest | Covers | A test compares |
|---|---|---|
| `fixtures/valid.json` | Worked examples, every parameter type, line endings, Unicode, escapes, and every limit at its boundary | Warnings, revision, canonical bytes, executable digest and parameter-schema digest |
| `fixtures/invalid.json` | Every diagnostic code, each generic rule two or three times, and every limit one step past its boundary | Diagnostics and revision |
| `fixtures/revisions.json` | Edits to a base file that do and don't change the executable digest and the parameter-schema digest | Revision, both digests, and whether each changed |
| `fixtures/examples-folder.json` | Command file names and their saved examples folder names | The folder name |
| `fixtures/valid-2.json`, `fixtures/invalid-2.json`, `fixtures/revisions-2.json` | The same for version 2: every runner and lifetime, value schemas, `json` and `within`, flow blocks, the version 2 limits, and canonicalization 2 | As their version 1 counterparts |
| `fixtures/composition-2.json` | Flows against the commands they name: every composition code, and flows that compose cleanly | The composition diagnostics |
| `fixtures/adoption.json` | Existing scripts wrapped as commands the way [guidance/adopting.md](guidance/adopting.md) describes: embedded with a positional adapter, and called where they stand | The expanded command line, or the embedded body and what the command prints against what the original prints |

[fixtures/README.md](fixtures/README.md) describes each manifest's members and reproduces every expected hash with `shasum -a 256`.
