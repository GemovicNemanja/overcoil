# Specs

`spec/` holds Overcoil's contracts: the behavior, formats and interfaces that `ARCHITECTURE.md` describes, stated precisely enough to implement and test against, with the fixtures that show conformance. Code implements these contracts. When a contract is missing, ambiguous or wrong, the contract changes before the code (`AGENTS.md` §4).

**Everything under `spec/` is gated** (`AGENTS.md` §7). Contracts, fixtures, design deliverables and decision records merge only after the owner signs off.

## Areas

Each area is one directory under `spec/`, created by the pull request that writes its first contract.

| Area | What it specifies | `ARCHITECTURE.md` |
|---|---|---|
| `format` | Command files: fields, parsing rules, limits, diagnostics, canonicalization and digests | §3 |
| `protocol` | The local protocol and the CLI: operations, envelopes, version negotiation, client enrollment, error and exit codes | §2.4, §4.5, §5.1, §9.2 |
| `mcp` | The MCP server: tools and their schemas, pagination, errors, guidance delivery and supported clients | §9.3 |
| `policy` | Gates, the run setting and approval, prepared invocations and the dispatch boundary, signed policy records, human presence and Fix with's hand-off | §4, §7.3 |
| `scheduling` | Schedules, occurrence identity, missed runs, time zones and daylight saving time | §6 |
| `results` | Result files, `OC_` variable names, artifacts and routine state, saved examples, assertions, verifiers, verification records and repair packages | §7 |
| `environment` | The run environment baseline, profiles and presets, protected names, agent CLI recipes and `check` warnings | §5.3, §5.4 |
| `storage` | The SQLite schema, transactions, migrations, backups and retention, and the settings file | §8.3, §8.5, §8.6 |
| `export` | Raycast shims, their argument mapping, and the export manifest's reconciliation; the Stream Deck plugin's keys | §9.4, §9.8 |
| `testing` | The list of opt-in macOS integration tests, the check of a real MCP client, and the authoring evaluation | §10.1, §10.3, §10.4, §10.5 |
| `design` | The approved UI and UX design deliverables and flows | §9.1, §9.5 |

[`decisions/`](decisions/README.md) holds architecture decision records. Its README defines their format and immutability.

## What an area holds

Contracts are kept compact. A shape is defined once, a rule is stated once, and fixtures prove each rule with the fewest cases that show it.

```text
spec/<area>/
  README.md        the area's entry point
  *.md             further contract documents, when one file would be too long
  *.schema.json    JSON Schemas, the single source for every data shape the area defines
  guidance/
    <id>.md        the prose of an MCP guidance section the area owns (spec/mcp/guidance.md)
  fixtures/
    <group>.json   one manifest per group of cases
    files/         stored inputs: byte-level cases, base files and whole worked examples
```

- **`README.md`** names the `ARCHITECTURE.md` sections the area formalizes and the versioned formats it defines, with each one's current version (see [Versioning](#versioning)). It links the documents and schemas that state the contract, and lists the area's fixture groups: what each one covers and what a test compares.
- **Schemas come first.** When a contract defines structured data, such as frontmatter fields, parameters, message envelopes, or an operation's parameters and results, a JSON Schema (draft 2020-12) beside the documents is the single source for its shape: members, types, required members, defaults, allowed values and bounds. Documents link to the schema and never restate it in tables or prose.
- **Documents state what a schema can't.** That means parsing and byte-level rules, meaning and behavior, rules that relate several members, canonical forms, ordering, and how each failure is reported. Each kind of schema failure, such as a missing member or a value out of range, maps to its diagnostic or error once, not once per member.
- **Examples are fixtures.** A document may show a short example to explain a rule. Conformance examples, such as a request with its response, are fixture cases, so tests check them.
- **`testing` and `design`** hold test lists, checklists and design deliverables rather than contracts Overcoil implements, and their READMEs describe what they hold. The one exception is the authoring evaluation in `testing`, whose task set, transcripts and reports are versioned formats with a schema and fixtures.
- Contracts use time-stable language, like every file (`AGENTS.md` §5).

## Versioning

Contracts are versioned through the data they govern.

- **Each versioned format carries its version.** Every file format, message schema, record format and database schema a contract defines has an integer version, starting at 1, and the contract says where the data records it: for example, the `overcoil` field in a command file's frontmatter. Rules that govern behavior rather than data, such as a gate or a missed-run policy, have no version of their own.
- **A compatible change keeps the version.** A change is compatible when everything that conformed before still conforms with the same meaning, and every conforming reader of the previous revision still handles everything the new one allows. Clarifying wording and adding fixtures are compatible.
- **Every other change is incompatible and increments the version.** That includes renaming, removing or retyping a field; changing a default, bound, code or meaning; and adding anything an existing reader would reject or misread. The contract states how Overcoil treats each earlier version: accepted, migrated, or refused with a diagnostic.
- **A closed set may gain a value within a version** when every reader that would reject or misread the value ships in one bundle with the data's writer, so it never meets data from another release. The area says so beside its versions, and says how a reader outside the bundle treats a value it doesn't know.
- **A format may gain an optional member within a version** when data that leaves the member out keeps its meaning and digests, and every reader that predates the member refuses data that writes it with a diagnostic, so none misreads it. A decision record says why the format grows in place rather than taking a new version, and the area says so beside its versions. A command file's top-level members are the exception the `format` area states: its readers ignore one they don't define, so one grows in place only when a reader that ignores it does nothing the file forbids ([format/README.md](format/README.md#versions)).
- **An incompatible change to a merged contract is a seam change**, so a decision record comes with it ([`decisions/README.md`](decisions/README.md)).
- **Contract documents cover every version Overcoil still accepts.** A rule that differs between versions says which version it applies to, and no version's rules are deleted while Overcoil accepts that version. Git history keeps the rest.

## Fixtures

Fixtures are a contract's conformance evidence: concrete inputs with their expected outcomes, loaded by the tests of every crate that implements the contract.

- **One manifest per group.** An area's fixtures are JSON manifests under `spec/<area>/fixtures/`, one per group of cases, such as `valid.json` and `invalid.json`. Each case in a manifest has:
  - a `name` in lowercase words joined by hyphens
  - `covers`, the rule or code it proves
  - its `input`, or a list of inputs under a name of their own, such as `files`, when a case needs several and the area's fixtures README says so
  - its expected outcome

  Expected codes, spans, digests and outputs are data in the manifest, never files of their own. A reviewer reads a case in one place, and a test only compares.
- **Inputs.** A case's `input`, and each element of a list of inputs, takes exactly one of these forms:

  | Form | For |
  |---|---|
  | `{"text": "..."}` | A short input, given exactly as a JSON string |
  | `{"json": <value>}` | A JSON document whose content, not its byte layout, is under test, such as a message envelope |
  | `{"file": "files/<name>"}` | A stored file: a case whose exact bytes matter (line endings, a byte-order mark, NUL, invalid UTF-8), or a whole worked example worth reading in full |
  | `{"base": "files/<name>", "edits": [{"replace": "...", "with": "..."}]}` | A stored base file with edits applied in order. Each `replace` string must occur exactly once in the text it applies to. A family of small variants then reads as the one thing each case changes |
  | `{"generate": {"prefix": <input>, "repeat": "...", "suffix": <input>, "length": <bytes>, "sha256": "..."}}` | An input too large to store. `prefix` and `suffix` use the `text`, `file` or `base` form. Between them, copies of the ASCII string `repeat` are cut so the result is exactly `length` bytes. `sha256` is the hexadecimal digest of the result |

- **Store small, generate large.** A stored file is at most 64 KiB. A larger input is generated, and its recorded SHA-256 proves a test built exactly the specified bytes.
- **Coverage, not enumeration.**
  - A rule with its own code or error gets at least one case.
  - A generic rule applied the same way to many members, such as a type, length or range check, gets two or three representative cases, not one per member.
  - A limit gets a case at the limit and one just past it.
  - Exhaustive and randomized variation belongs in the implementation's property tests (`ARCHITECTURE.md` §10.2), not in fixtures.
- **Exact bytes.** Stored files are bytes, not text. Line endings, trailing whitespace, a missing final newline or a byte-order mark can be what a case tests. A `.gitattributes` file in `fixtures/` marks every file `-text`, and no editor or tool may normalize them.
- **Versions.** A case records its format version the way real data does, such as a command file's `overcoil` field, so cases for every accepted version sit side by side in the same manifests, unless an area keeps a version's cases in manifests of their own and its fixtures README says so.
- **Harmless and fake.** Fixtures never hold real secrets, credentials, personal data or paths from a real home folder. They use fake secret slots and disposable targets (`AGENTS.md` §4, `ARCHITECTURE.md` §3.9).
- **Checked text.** The repository's emoji check covers fixtures, including the symbol and dingbat ranges it rejects (`AGENTS.md` §5). A case that needs those characters writes them as JSON escapes, such as `\ud83d\ude00`. The plan-identifier check skips `fixtures/` directories, because a case may need such text as data.

## How tests load fixtures

Tests read fixtures from `spec/` when they run. A fixture, or its content, is never copied into a crate, a test source file or a snapshot, so the contract stays the one source of truth (`AGENTS.md` §6).

- **Find the tree from the crate.** Cargo sets `CARGO_MANIFEST_DIR` to the crate's directory, and every crate sits at `crates/<crate>/`, so an area's fixtures are at `Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/<area>/fixtures")`. Workspace crates aren't published (`publish = false` in the workspace `Cargo.toml`), so the path always resolves inside the repository.
- **Build every input from its manifest.** A test builds each case's input as its form describes. It fails that case, naming it, when an edit's `replace` string doesn't occur exactly once or a generated input's SHA-256 differs. Such a failure means the manifest is wrong, not the implementation. The input forms are the same in every area, so one loader serves every crate.
- **Run every case.** A conformance test runs every case in the manifests it loads, so a new case is a new test without a change to test code. It names every failing case before it fails.
- **Check examples against schemas.** Where an area has schemas, its tests validate every conforming `json` input and expected output against them, so examples can't drift from the shapes they illustrate.
- **Fail on an empty corpus.** A conformance test fails when a manifest it loads is missing or holds no cases, so a renamed or moved manifest can't pass by testing nothing.
- **Only tests read files.** A pure crate's library code still takes bytes, never paths (`AGENTS.md` §4). The test builds the input and passes its bytes in.
- **Record the dependency.** A crate's `CLAUDE.md` lists the manifests its tests load, so a contract change shows which crates must follow.
