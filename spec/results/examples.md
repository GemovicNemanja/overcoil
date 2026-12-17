# Saved examples

A saved example is a case a person can re-run: inputs the command is known to handle, and what the engine must find afterwards. [example.schema.json](example.schema.json) is the shape of `example.json` version 1, and [example-2.schema.json](example-2.schema.json) of version 2, which adds values for `json` parameters and, for a flow, the stubbed runs of its steps. This document states the folder it lives in, how its inputs bind, what each assertion means, what a verifier is, and what a flow case holds.

## The case folder

```text
reports/
  log-report.md
  log-report.examples/
    staging-known-error/
      example.json
      input/app.log
```

- The examples folder's name comes from the command file's name, as the `format` area's [digests.md](../format/digests.md#saved-examples-folder) defines.
- Each immediate subdirectory is one case. Its name matches the `protocol` area's case name: 1 to 64 characters from lowercase letters, digits and hyphens, not starting with a hyphen.
- A case folder holds `example.json` and whatever input files the case needs, at any depth below it.
- Cases are written through the `protocol` area's `example.put`, which replaces one case whole and bounds it at 1 MiB, and removed through `example.remove`. Both carry the expected examples revision, so two agents can't overwrite each other's work.

### The examples revision

The examples revision names the whole folder's contents, so a verification can say what it ran against.

It is the SHA-256 (FIPS 180-4) of these bytes, written as 64 lowercase hexadecimal digits, for every regular file anywhere under the examples folder, ordered by the file's path relative to the folder compared byte for byte:

1. the path's UTF-8 bytes, with `/` between segments
2. one `00` byte
3. the file's length in bytes, in base-10 ASCII digits with no leading zeros
4. one `00` byte
5. the file's bytes

Symbolic links are neither followed nor included, and no other kind of entry is. A folder that is absent, or holds no regular file, has no revision, which the protocol writes as null. Any change to a file's path, length or bytes changes the revision, and so does adding or removing one.

## Reading a case

Reading runs in stages, and a stage that reports an error stops the rest. The first six stages need only the file; Inputs also needs the command file, and Stubs and Verifier the catalogue, to say what a flow's children and the verifier declare. So `example.put` runs them all, `overcoil check --examples` runs every stage but Stubs and Verifier from the command file alone ([cli.md](../protocol/cli.md#offline-commands)), and a reader without the command runs the first six. [diagnostic-2.schema.json](diagnostic-2.schema.json) adds the codes of version 2 cases and of `effects`.

| Stage | Rule | Code |
|---|---|---|
| Size | `example.json` is at most 1,048,576 bytes | `example_too_large` |
| Encoding | UTF-8 with no byte-order mark | `example_encoding_invalid` |
| Document | RFC 8259 JSON holding a single object, no duplicate member name at any depth, no unpaired surrogate escape, at most 64 levels of nesting | `example_json_invalid` |
| Document | Every number is an integer from -9,007,199,254,740,991 to 9,007,199,254,740,991 | `example_number_unsupported` |
| Version | `overcoil_example` is present and is 1 or 2 | `example_version_missing`, `example_version_unsupported` |
| Shape | The document satisfies the schema of its version, [example.schema.json](example.schema.json) for 1 and [example-2.schema.json](example-2.schema.json) for 2, which are strict: a member the version doesn't define is an error, because the write is validated before it lands | `example_field_missing`, `example_field_unknown`, `example_field_type`, `example_value_not_allowed`, `example_value_length`, `example_item_count` |
| Shape | A case states something: `expect` is non-empty, or `verifier` names a command, or both. A `matches` pattern follows the `format` area's [pattern syntax](../format/parameters.md#pattern-syntax) | `example_assertion_conflict`, `example_pattern_invalid` |
| Inputs | The case suits its command's kind, and a flow case's stubs name what can run, as [below](#flow-cases) | `example_kind_mismatch`, `example_stub_unknown`, `example_stub_missing` |
| Inputs | `params` binds against the command's parameter declarations, as [below](#inputs) | `example_param_unknown`, `example_param_missing`, `example_param_invalid`, `example_param_sensitive`, `example_path_outside_case`, `example_file_missing` |
| Inputs | A verification of the command can bind `dry_run` to `true`, as [below](#dry-runs) | `verification_has_effects` |
| Stubs | Every stub fits what the step's child declares, as [below](#flow-cases) | `example_stub_invalid` |
| Verifier | The command `verifier` names can be used as one, as [below](#verifiers) | `example_verifier_unusable` |

Diagnostics come in the order of the members they name, a diagnostic about the whole case first, and [diagnostic.schema.json](diagnostic.schema.json) and [diagnostic-2.schema.json](diagnostic-2.schema.json) give their shape. `example.put` refuses a case with any error and writes nothing, answering `validation_failed` with the diagnostics; a verification request that names a case with any error is refused with `invalid_params` and the same diagnostics.

## Inputs

`params` supplies typed values, the same values a run request carries, and the `format` area's [parameters.md](../format/parameters.md#values) decides which are valid for a declaration.

- A name no parameter declares is `example_param_unknown`; a parameter with neither a case value nor a declared default is `example_param_missing`; a value its declaration rejects is `example_param_invalid`, and the diagnostic never echoes the value.
- Each supplied value is checked in the order the file writes them. `example_param_missing` is reported only once every supplied value passed, so a misspelled name is one diagnostic, not two.
- **`json` values.** A version 2 case writes a `json` parameter's value as itself, valid against the parameter's `schema`; a version 1 case has no form for one, so a command with a `json` parameter and no default is verified through version 2 cases.
- **No sensitive parameter.** A case never carries a value for a parameter declared `sensitive`, which is `example_param_sensitive`. Sensitive values are supplied by a person on each run (`ARCHITECTURE.md` §3.7), so a command that declares one can't be verified.
- **Paths stay in the case folder.** A `path` value is relative to the case folder, and it is the only place a case path may point: an absolute path, or one that leaves the folder after `.` and `..` are resolved lexically, is `example_path_outside_case`. When the declaration implies existence, the file or directory must already be in the folder, or the case reports `example_file_missing`.
- **A run binds the same paths.** A verification run resolves each case path against the case folder and passes the absolute path, so the command sees a real path and the case stays movable.
- **`within` is checked when the run binds the path,** as for any run ([parameters.md](../format/parameters.md#values)), and never when the case is written. A case path for a version 2 `path` parameter whose `within` roots don't hold the examples folder passes the Inputs stage, and every run of the case is refused for it, so such a case binds that parameter only when a root holds the folder.

A case's inputs aren't a sandbox. A command can read and write anything the person can, whatever its inputs say, so a case that points at a live destination runs against that destination. Review shows when a case's values name something other than files in the case folder, and a command whose effects can't be aimed at fixtures is one to leave without examples (`ARCHITECTURE.md` §7.4).

### Dry runs

A verification run is a real run, and its case paths resolve inside the case folder, so a case for a command that moves, renames or deletes what its paths point at changes its own fixtures: the first repetition rearranges them, the next finds them gone, and the examples revision changes under the verification. Such a command declares a `boolean` parameter named `dry_run` with `default: true`. With it true, the command changes nothing, and reports what it would change as its task outcome: a plan file under its artifact directory listed in `deliverables`, and the same content summarized in `summary` and carried in `findings`. Only `dry_run` false acts. Its cases leave `dry_run` at its default, so their assertions read the plan; a case that must observe the change instead has the command copy the case's inputs under `$OC_STATE_DIR` or `$OC_ARTIFACT_DIR` and change the copy. Nothing here is checked by the engine: `dry_run` is the routine's own behavior and its plan the routine's own statement, like everything in its result file, and distinct from a preview, which forecasts the gates and starts no process. A command whose effects can't be aimed at fixtures or reported without acting is one to leave without examples.

**Version 2 commands.** For a command of format version 2, verification doesn't leave `dry_run` to the case: every run of a verification binds a declared `dry_run` to `true`, whatever its default (`ARCHITECTURE.md` §7.4). Two rules make sure a verification can, each `verification_has_effects`:

- A command declaring `effects: external` declares the `boolean` parameter `dry_run`, since otherwise nothing could keep its verification from acting outside the Mac. The diagnostic's `field` is null: every case of such a command has it.
- A case gives `dry_run` no value but `true`, at `/params/dry_run`.

Review says plainly that this relies on the command honoring `dry_run`, which Overcoil doesn't check: `effects` is the author's statement, and so is everything a run reports with `dry_run` true. A command declaring `effects: none` or `local` without `dry_run` is verified for real, as a version 1 command is.

## Assertions

Every assertion is evaluated by Overcoil, from data alone, with no process of its own. Two runs over the same documents always give the same verdict.

**The document.** With no `artifact`, an assertion reads the run's result file, normalized as [result-file.md](result-file.md#stages-and-diagnostics) defines, or for a flow case the flow result of the flow's run ([flows.md](flows.md)), which an `artifact` can never name. With `artifact`, it reads that admitted artifact of the run, which must be at most 1,048,576 bytes and must satisfy the result file's byte, JSON, number and depth rules, though its top level may be any JSON value. A result file that was missing or invalid, an artifact that wasn't admitted, and a document that breaks any of those rules all fail the assertion for the reason `document_unreadable`.

**The target.** `path` is an RFC 6901 JSON Pointer into that document, and the empty pointer is the whole document. A pointer that doesn't resolve fails for `path_unresolved`, including the array token `-`, which never resolves.

| `check` | Holds when | Reason when it doesn't |
|---|---|---|
| `exists` | The pointer resolves | `path_unresolved` |
| `equals` | The value equals `value` | `not_equal` |
| `not_equals` | The value doesn't equal `value` | `equal` |
| `contains` | The value is a string holding `value`, itself a string, as a substring of Unicode scalar values, or an array holding an element equal to `value` | `not_contained`, or `type_not_searchable` for any other pair of types |
| `count` | The value is an array, object or string, and its element, member or Unicode scalar value count is at least `min` and at most `max`, each inclusive and each optional | `out_of_bounds`, or `type_not_countable` |
| `matches` | The value is a string that `pattern` matches whole | `no_match`, or `not_a_string` |

Two values are equal exactly as the `protocol` area's [envelopes.md](../protocol/envelopes.md#request-ids-and-deduplication) defines for request payloads: objects as sets of members regardless of order, arrays element by element in order, strings by decoded code points, integers by value, and values of different types never.

An assertion reads data, not verdicts. A `checks` entry in a result file is the routine saying a check passed, so an assertion over it states only what the routine claimed, never that the engine confirmed it ([README.md](README.md#claims)).

## Flow cases

A flow's case checks the flow's own logic, its conditions, bindings, order and outcome, without running any of its children (`ARCHITECTURE.md` §7.4). It is a version 2 case whose `steps` stub the run of each step: how the run ends and what it reports. [verification.md](verification.md#a-flow-case) states how a verification plays a flow case.

**What suits which command.** Each is `example_kind_mismatch`, at the member that doesn't suit, or with `field` null when the version doesn't:

- A case for a flow is version 2, names no `verifier` and leaves `repeat` at 1, and no assertion of it names an `artifact`.
- A case for a command that runs a process has no `steps`.

**Which steps take a stub.** `steps` names steps and services of the flow block by their names.

- A stub names a call step or a service whose run the flow can request: `example_stub_unknown` at the stub for a name the block doesn't declare, a scope, a step with `person: offer`, and a detached step, none of which runs a child of the flow.
- Every such step and service has a stub, except a waiting step: `example_stub_missing` at `/steps/<name>` for one that has none. A stub for a waiting step is the person opening it; without one, its wait ends.
- A step that fans out takes one stub for every run, or `items`, one stub per run in item order: the step's own items, and for an inner step of a fan-out scope, the scope's items in order, each one's own items before the next scope item's. How many items a run has is known only when it runs, so a list too short for them is found by the verification, not here.

**What a stub may say.** The Stubs stage checks each stub against what the step's child declares, and reports `example_stub_invalid` at the first value that doesn't fit, as the Outputs stage of [result-file.md](result-file.md#outputs) points at one:

- `outputs`, when not null, is valid against the child's `outputs`, or for a sub-flow against its outputs type ([composition.md](../format/composition.md#type-checks)); a child that declares none takes none.
- `ready` is only on a service's stub, and when not null is valid against the service's `ready`.
- Each `deliverables` path is relative to the case folder and stays in it, as a case's path values do.

A stub with `outputs` null for a child that declares outputs stands for a run whose outputs the engine didn't accept, so it makes that run's task outcome `failed`, as a real one would ([result-file.md](result-file.md#what-a-client-sees)).

## Verifiers

A verifier is an ordinary approved command, named by its command ID, that checks what an assertion can't express. It runs as a real run through every gate, right after the run it checks, and it receives copies of that run's result file, artifact directory and case folder through the `OC_VERIFY_` bindings ([run-directories.md](run-directories.md#verifier-inputs)).

A command can be used as a verifier only when all of this holds, and `example_verifier_unusable` names the first that doesn't:

- It is a different command from the one being verified, and it isn't itself a verifier for that run, so a verifier never triggers another.
- A current admission covers it, as the `policy` area decides. This is checked when a verification is requested, not when a case is written, so an agent can save a case naming a verifier the person has yet to approve: a verification that names one no current admission covers is refused with `not_approved`, recording nothing.
- Every parameter it declares has a valid default and none is sensitive, because a case supplies no inputs to a verifier.
- It declares no parameter named `verify_result`, `verify_artifact_dir` or `verify_case_dir`, whose bindings the runtime sets for a verifier run.
- It is neither a flow nor a service, which runs only in a flow's scope, and when it is a version 2 command, a verification can bind its `dry_run` to `true` by the rules of [Dry runs](#dry-runs), which a verifier run binds as a case run does.

A verifier reports in its own result file, like any command, and what it writes there is the verifier's statement. The engine resolves only whether the verifier's run ended and what `status` it reported ([verification.md](verification.md#evaluating-a-repetition)).

## Repetitions

`repeat` is how many times the case runs. Every repetition is a full run, with its own artifact directory and its own empty state directory.

- A case that doesn't set `repeat` runs once, and a flow case always runs once, since stubs make every run of it the same.
- For an agent routine, the effective count is at least 3, whatever `repeat` says, because the same inputs can give different output on each run. The `environment` area decides whether a command is an agent routine.
- Every repetition must pass for the case to pass ([verification.md](verification.md#aggregating-outcomes)).
