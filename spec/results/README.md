# Results, artifacts and verification

This area specifies what a run produces and how Overcoil judges it: the result file a command may write, its typed outputs, the `OC_` bindings every run receives, the artifact and state directories, a flow's scratch folder, what a flow reports, a service's readiness, leases, saved example cases, assertions, verifier runs, verification records and repair package content. It formalizes `ARCHITECTURE.md` §7, with the parts of §3.10, §4.8, §4.9, §5.3, §5.5, §5.7 and §8.5 that a run's output governs.

A conforming implementation prepares a run's directories and bindings, reads back what the run left behind, and turns that into a task outcome, a set of artifacts, and — for a verification — a record; for a flow, it composes the flow's report from its steps. It decides nothing about whether a run is allowed to start.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Result file | 3 | The `overcoil_result` member of the file ([result-file.md](result-file.md)) |
| Saved example case, `example.json` | 2 | The `overcoil_example` member of the file ([examples.md](examples.md)) |
| Flow result | 1 | The `overcoil_flow_result` member of the report ([flows.md](flows.md)) |
| Verification record | 1 | The `overcoil_verification` member of the record ([verification.md](verification.md)) |
| Repair package | 1 | The `overcoil_repair_package` member of the package ([corrections.md](corrections.md)) |

Versions 1 and 2 of the result file are still accepted and each is read under its own rules: a command may write any version, and no file is converted to another ([result-file.md](result-file.md#stages-and-diagnostics)). Version 1 of `example.json` is accepted too, for every command but a flow ([examples.md](examples.md#flow-cases)). No other format has an earlier version. Verification record version 1 and repair package version 1 carry the codes of [diagnostic-2.schema.json](diagnostic-2.schema.json), and a repair package a version 3 result, within version 1, because every reader that would refuse them ships in the bundle ([decision 0019](../decisions/0019-add-outputs-and-flow-cases-in-new-versions-and-grow-bundled-formats-in-place.md)); a reader outside it, such as an agent reading a shared repair package, treats a diagnostic code it doesn't know by its `severity`, and a result by its `overcoil_result`. A document that declares a version Overcoil doesn't accept is reported with the matching `_version_unsupported` code and is never read further.

## Contract

The documents state behavior:

| Document | States |
|---|---|
| [result-file.md](result-file.md) | Where the result file is written, its byte and value limits, how it is read, what a missing, invalid, oversized or repeatedly written file means, how deliverable paths resolve, how a link is checked, shown and opened, and how outputs are checked |
| [run-directories.md](run-directories.md) | The `OC_` bindings a run receives, the input directory of `json` parameters, a flow's scratch folder, the artifact and state directories, the artifact budget and expiry, what is kept and what is skipped, and how artifacts are read back |
| [flows.md](flows.md) | What a flow reports: how each step settles, the flow's state, task outcome, summary, links and outputs, polls' and retries' directories, a service's readiness and its stop, leases, what `keep` keeps, and runs taken from an offer |
| [examples.md](examples.md) | The case folder, what `example.json` means, how case inputs bind, dry runs and `effects`, what each assertion states, what a flow case stubs, and what a verifier is |
| [verification.md](verification.md) | What a verification run is, how a repetition is evaluated, how a flow case is played, how outcomes aggregate, what a record holds, and when a record becomes historical |
| [corrections.md](corrections.md) | What a repair package carries and what is omitted or masked |

The schemas are the single source for every shape. The documents link to them and never restate them.

| File | Defines |
|---|---|
| [result.schema.json](result.schema.json) | The result file, version 1 |
| [result-2.schema.json](result-2.schema.json) | The result file, version 2, which adds `links` and references version 1 for every other member |
| [result-3.schema.json](result-3.schema.json) | The result file, version 3, which adds `outputs` and references the earlier versions for every other member |
| [flow-result.schema.json](flow-result.schema.json) | A flow result: the flow's state and each step's settlement |
| [example.schema.json](example.schema.json) | `example.json`, version 1, including every assertion form |
| [example-2.schema.json](example-2.schema.json) | `example.json`, version 2: values for `json` parameters, and a flow case's stubs |
| [verification.schema.json](verification.schema.json) | The verification record, and the outcome of one assertion |
| [repair-package.schema.json](repair-package.schema.json) | The repair package |
| [diagnostic.schema.json](diagnostic.schema.json) | The diagnostic shape and the list of codes |
| [diagnostic-2.schema.json](diagnostic-2.schema.json) | The codes of outputs, readiness, `effects` and version 2 cases, in the same shape |
| [guidance/results.md](guidance/results.md) | The MCP guidance section on result files, artifacts, saved examples and verification ([spec/mcp/guidance.md](../mcp/guidance.md)) |

The schemas use JSON Schema draft 2020-12.

## Claims

Two kinds of statement travel together and are never merged (`ARCHITECTURE.md` §4.8, §7.1).

| Kind | Who establishes it | Examples |
|---|---|---|
| Engine-observed | The runtime | Exit code, signal, spawn failure, duration, output truncation, whether the result file parsed, whether a deliverable resolved, whether a link's URL had the accepted form, whether outputs were accepted, whether an assertion held, whether a verifier's run ended and with what status, how each step of a flow settled and the flow's state |
| Routine-reported | The command, or a verifier | `status`, `summary`, `checks`, `findings`, a deliverable's `label`, a link's `label` and `url`, `outputs`, a service's readiness value, and what a flow result takes from its steps |

- A surface that shows a routine-reported value labels it as the routine's statement. It never renders one as verified, checked or safe.
- An exit code of 0 is never on its own a task outcome. "Process succeeded, task incomplete" is a normal state, and `result.get` carries both sides of it.
- "Verified" means only that the recorded cases passed on that revision with that verifier ([verification.md](verification.md#what-verified-means)).

## Outside this area

- The operations that carry these payloads, their capabilities, errors and exit codes: the `protocol` area, which names this area as the owner of result files, artifacts, `example.json`, verification records and repair package content.
- Command file syntax, parameter declarations, the full-file revision and the executable digest: the `format` area.
- The run environment beyond the bindings below, profiles, protected names and agent CLI recipes: the `environment` area, which also decides whether a command is an agent routine.
- Gates, approval, confirmations, the target challenge and the dispatch boundary: the `policy` area.
- How runs, artifacts, verifications and revisions are persisted, and the retention jobs that remove them: the `storage` area.
- [Registering an output folder](../storage/output-folders.md), a human decision made in the app.

## Fixtures

Each manifest in `fixtures/` holds cases in the form [spec/README.md](../README.md#fixtures) defines: `name`, `covers`, `input` and `expected`. Cases record their version the way the data does.

| Manifest | Covers | A test compares |
|---|---|---|
| `result-valid.json` | Result files with no error, in both versions: the worked examples, defaults, the members a reader drops, bounds at their limit, and links refused on their own | The normalized result and the diagnostics |
| `result-invalid.json` | Every result diagnostic code that makes a file invalid: byte rules, version, shapes, the number and depth rules, and each limit one step past its boundary | The diagnostics in order |
| `presence.json` | Whether a result was required, and what was at the path | The result file's state and the diagnostics |
| `deliverables.json` | Deliverable paths against a run's artifact directory and registered output folders | The resolved absolute path, or the diagnostic code |
| `artifacts.json` | Artifact directory trees against the admission order, the budget and the skip rules | Which entries are kept, which are removed, and the diagnostics |
| `example-valid.json` | Case files with no error: the worked example, every assertion form and the defaults | The normalized case |
| `example-invalid.json` | Every example diagnostic code, including the rules that relate a case to its command's parameters and its verifier | The diagnostics in order |
| `assertions.json` | One assertion against one run's documents | Whether it held, and the reason when it didn't |
| `verification.json` | Repetition outcomes against the aggregation rules, including unevaluated runs and the repetition minimum | Each case's verdict and the verification state |
| `outputs.json` | Version 3 result files for a command that declares outputs and one that declares none: every Outputs code, the order of the rules, and the task outcome each leaves | The normalized result, the diagnostics, and the task outcome |
| `bindings-2.json` | The version 2 bindings by kind of run, and a `json` parameter's file | Each binding's value, and each input file's bytes |
| `readiness.json` | What a readiness file holds at each check, against a service's `ready` | The readiness value and the check that found it, or the diagnostic |
| `flow-outcomes.json` | The stops and top-level failures a flow's run ends with | The flow's state and its `continued_past_failure` |
| `leases.json` | Lease ranges against the integers live items hold | The integers taken, or a wait |
| `keep.json` | A flow's step runs, their artifacts and deliverables, against its `keep` | The artifacts that outlive the flow |
| `example-2.json` | Version 2 cases and cases for version 2 commands: `json` values, stubs, kinds and `effects` | The normalized case, or the diagnostics in order |
| `flow-verification.json` | Flow cases played against their stubs | The flow result, the assertion outcomes and the verdict |

[fixtures/README.md](fixtures/README.md) describes each manifest's members and what the stored files hold.
