# Results fixtures

Conformance cases for result files, versions 1 to 3, for artifacts, saved examples and verification, and for what a flow reports. The manifests and input forms follow [spec/README.md](../../README.md#fixtures), and every case has a `name`, a `covers` naming the rule or code it proves, and an `input`.

Diagnostics are shaped by [diagnostic.schema.json](../diagnostic.schema.json), or [diagnostic-2.schema.json](../diagnostic-2.schema.json) for the codes it adds, without `message`, and a test compares them member by member, in order.

## Result files

**`result-valid.json`:** valid files, in both versions. `expected.result` is the normalized result, which satisfies `$defs/normalized` in the schema of the case's version, [result.schema.json](../result.schema.json) or [result-2.schema.json](../result-2.schema.json). `expected.diagnostics` lists every diagnostic in order: the warnings, and the errors of links refused on their own, which leave the file valid. Every case reads with no known secret or sensitive value, so redaction changes nothing in them.

**`result-invalid.json`:** files with at least one error. `expected.diagnostics` lists every diagnostic in order.

**`presence.json`:** whether a result was required, and whether one was there. Nothing here is a byte sequence, so the cases are decisions rather than files. `input.json` has `has_examples`, `run_kind` (`ordinary`, `verification` or `verifier`) and `path`, which is `absent`, `regular`, `symlink` or `directory`. `expected.result_file` is the value the protocol's `task_outcome` carries.

**`deliverables.json`:** one deliverable path against one run. `input.json` has the run's `artifact_dir`, the `output_folders` the person registered, the `path` as the routine wrote it, and `exists`, which says whether a file is at the resolved path. `expected.resolved` is the absolute path, or null when the path was refused, and `expected.code` is the diagnostic code or null.

**`artifacts.json`:** one artifact directory against the admission rules. `input.json` has `entries`, each with a `path` relative to the directory, a `kind` (`file`, `symlink`, `fifo` or `directory`) and a `size`, plus the three limits the case runs against: `budget_remaining`, `max_entries` and `max_depth`. The limits are per case so the rules can be shown with small numbers; the values Overcoil uses are in [run-directories.md](../run-directories.md#admitting-artifacts). `expected.kept` and `expected.removed` list paths in the order the runtime decides them.

## Saved examples

`example-valid.json` and `example-invalid.json` share a top-level `commands` object: each entry is a command the cases belong to, with its `command_id`, whether it is an `agent_routine`, and its parameter declarations as the `format` area writes them. A case names its command in `command` and lists its case folder's regular files in `folder`.

- **`example-valid.json`:** `expected.case` is the case with every default materialized, satisfying [example.schema.json](../example.schema.json).
- **`example-invalid.json`:** `expected.diagnostics` lists every diagnostic in order.

A valid `example.json` of exactly the size limit isn't among the cases: reaching 1 MiB takes tens of thousands of bytes of parameter values, which proves nothing the bounds on those values don't already. The over-limit case pins the bound.

**`assertions.json`:** one assertion against one run's documents. The top-level `documents` object holds each set the cases use: `result` is the run's normalized result, and `artifacts` maps an artifact path to its parsed document. A null document is one a reader couldn't use, whether it was missing, invalid or never admitted. A case's `input.json` names the set in `documents` and holds the `assertion`. `expected` is `passed` and the `reason`, which is null when the assertion held.

**`verification.json`:** repetition outcomes against the aggregation rules. `input.json` has `agent_routine`, the case's `repeat`, and `cases`, each with its name and its `repetitions`. A repetition has the `run_state` its run reached, `assertions` as one boolean per assertion, an optional `verifier` with its own `run_state` and the `status` it reported, and any `diagnostics`. `expected` is the `effective_repeat`, each case's verdict and the verification's `state`.

## Typed outputs, bindings and flows

**`outputs.json`:** `commands` maps a command's name to its file, one declaring `outputs` and one declaring none. A case names its `command`, lists the `known` secret and sensitive values redaction removes, and gives the result file's bytes as its `input`, or `{"json": null}` for a run that left no file at the path. `expected` has the `result_file` and `task_status` of the run's task outcome, the normalized `result` of the file's version or null, and the `diagnostics` in order.

**`bindings-2.json`:** `input.json` names the kind of `run` (`alone`, `step`, `sub_flow_step`, `service`, `detached` or `taken_offer`) and the values of its `json_params`. `expected.bindings` gives each version 2 binding, and each `json` parameter's own binding, with the placeholders the manifest's `description` defines, null for a binding the run doesn't receive; `expected.files` maps each file under the run directory to its exact text.

**`readiness.json`:** `service` is the service whose `ready` the cases read. `input.json` holds the `known` values and `checks`, what the readiness path held at each check until the readiness timeout, null for nothing there. `expected` is the readiness value, the index of the check that found it, both null when the service never became ready, and the diagnostics.

**`flow-outcomes.json`:** `input.json` holds the `stops` that committed, in order (`cancellation`, `withdrawn_requester`, `deadline` or `unknown_outcome`), and the top-level `steps`, each with whether it `failed`, its `on_failure` and whether it is a clean-up step. `expected` is the flow's `state` and `continued_past_failure`.

**`leases.json`:** `input.json` holds the scope item's `leases`, each a name with its inclusive range, and the integers live items already `held` under each name. `expected.taken` maps each name to the integer the item takes, or is null when it waits.

**`keep.json`:** `input.json` holds the flow's `keep` and its step `runs`, each with its `step`, its `kind` (`step`, `earlier_attempt` for a retried step's earlier attempt, `sub_flow`, `detached` or `taken_offer`), its admitted `artifacts` and the `deliverables` its valid result names among them, and for a sub-flow the artifacts it `kept_by_sub_flow`. `expected.kept` lists every artifact that outlives the flow, by run and path, in the order of the runs.

**`example-2.json`:** `catalogue` lists the command files the catalogue holds, the stored flows and every child they name. A case names its `command` by name, lists its case folder's regular files in `folder`, and gives `example.json`'s bytes as its `input`. `expected` has the normalized `case`, every default materialized, and the `diagnostics` in order; `case` is null when a diagnostic is an error.

**`flow-verification.json`:** `catalogue` is as above. A case names its flow in `command` and gives its `example.json` as its `input`. `expected` has the `run_state` the flow's run ended in, its `flow_result`, `passed`, the `assertions` as a verification record holds their outcomes, and the repetition's `diagnostics`. When the repetition isn't evaluated, nothing reads its flow result, so `flow_result` is null, `passed` is null and `assertions` is empty.

## Stored files

| Kind | Files in `files/` |
|---|---|
| Worked examples | `plan-example.json`, `example-worked.json` |
| Byte-level cases | `bom.json`, `invalid-utf8.json`, `example-bom.json` |
| Bounds too long to read inline | `deliverables-at-limit.json`, `deliverables-over-limit.json` |
| Worked flows and the children they name | `tidy-downloads.md` with `list-old-files.md`, `archive-files.md`, `remove-files.md`, `write-report.md` and `post-note.md`; `check-pages.md` with `serve-site.md`, `check-page.md` and `summarize-checks.md` |

`.gitattributes` marks every file `-text`. Never let an editor or tool rewrite their line endings, trailing whitespace, final newlines or encodings.

Inputs in the `generate` form carry the SHA-256 of the bytes they describe, and a test that builds one compares that digest before it runs the case, so a manifest can't quietly describe different bytes ([spec/README.md](../../README.md#how-tests-load-fixtures)).

The fixtures are harmless. No case runs a command: every one is data in, verdict out. Paths name a fixture home folder that no Mac has, the one parameter declared `sensitive` carries a value that is plainly not a credential, and no fixture holds a secret, a real credential or personal data.
