# Bindings, artifacts and routine state

Every run receives four `OC_` bindings, a verifier run three more, and a run of a version 2 command up to four more. This document fixes their names, where they point, what a run may leave in the directories they name, and what Overcoil keeps afterwards.

`<support>` is Overcoil's application-support directory, resolved as the `protocol` area's [transport.md](../protocol/transport.md#endpoints) defines. Every directory here is created by the runtime with mode `0700` and owned by the runtime's user.

## Bindings

| Name | Value | On which runs |
|---|---|---|
| `OC_RUN_ID` | The run's ID, as the `protocol` area writes it | Every run |
| `OC_RESULT` | `<support>/runs/<run id>/result.json`, where the runtime puts no file ([result-file.md](result-file.md)) | Every run |
| `OC_ARTIFACT_DIR` | `<support>/runs/<run id>/artifacts`, created empty | Every run |
| `OC_STATE_DIR` | `<support>/state/<command id>` for an ordinary run; `<support>/runs/<run id>/state`, created empty, for a verification or verifier run | Every run |
| `OC_VERIFY_RESULT` | `<support>/runs/<run id>/verify/result.json` | A verifier run only |
| `OC_VERIFY_ARTIFACT_DIR` | `<support>/runs/<run id>/verify/artifacts` | A verifier run only |
| `OC_VERIFY_CASE_DIR` | `<support>/runs/<run id>/verify/case` | A verifier run only |
| `OC_INPUT_DIR` | `<support>/runs/<run id>/inputs`, holding one file per `json` parameter ([below](#the-input-directory)) | A run of a version 2 command that declares a `json` parameter |
| `OC_FLOW_DIR` | The scratch folder of the flow the run is a step of ([below](#a-flows-scratch-folder)) | A step run of a flow, other than a detached run |
| `OC_READY` | `<support>/runs/<run id>/ready.json`, where the runtime puts no file ([flows.md](flows.md#readiness)) | The run of a service |
| `OC_PARENT_RUN_ID` | The run ID of the flow run the run is a step of, or that handed it off | A step run of a flow, a detached run included |

Every value but `OC_RUN_ID` and `OC_PARENT_RUN_ID` is an absolute path with no `..` segment, and the directory or its parent exists when the process starts. The rest of the run environment, including `TMPDIR`, the baseline and profiles, belongs to the `environment` area, and each parameter's own `OC_` binding to the `format` area's [parameters.md](../format/parameters.md#environment-bindings).

### What a command can't set

- **The runtime sets these last**, after the baseline, the granted profiles and the command's own `env`, so nothing earlier can displace them.
- **No command can declare a colliding binding.** The `format` area reserves the parameter names `run_id`, `result`, `artifact_dir` and `state_dir`, and in version 2 also `input_dir`, `flow_dir`, `ready` and `parent_run_id` ([parameters.md](../format/parameters.md#reserved-names)), and forbids an authored `env` name with the `OC_` prefix. The three verifier names are reserved only for a command a case names as its verifier ([examples.md](examples.md#verifiers)), so every other command may declare a parameter that binds them.
- **Nothing is read back.** The runtime uses the paths it chose. A script that exports `OC_RESULT` or `OC_ARTIFACT_DIR` changes only what its own children see, and changes nothing Overcoil reads or keeps.
- **No other `OC_` name is set.** A command that reads one gets an unset variable, in every version.

## The input directory

A `json` parameter's value can be far longer than an environment variable should hold, so it reaches the command as a file ([parameters.md](../format/parameters.md#environment-bindings)).

- **What it holds.** One regular file per `json` parameter the command declares, named `<name>.json` after the parameter, holding exactly the bound value's string form ([value-schemas.md](../format/value-schemas.md#string-form)): UTF-8 with no byte-order mark and no final newline. The parameter's own binding, `OC_` and its name in uppercase, holds the file's absolute path.
- **When.** The runtime creates `inputs` with mode `0700` inside the run directory and writes each file with mode `0600`, after the dispatch commit and before the spawn. A run whose command declares no `json` parameter has no `inputs` and no `OC_INPUT_DIR`.
- **Nothing is read back.** The command may read, change or delete the files; the runtime uses the values it bound, which the run record keeps. The directory goes when the run directory is trimmed at the finish ([layout.md](../storage/layout.md#the-run-directory-over-a-runs-life)), and it is never an artifact.
- **Nothing in it is sensitive.** The format refuses a sensitive `json` parameter, since a file escapes the display and retention rules for sensitive values. A value that holds private data is as private here as in the run record.

## A flow's scratch folder

A flow's steps can hand each other files that no binding carries through one folder they share, so a bulky intermediate such as a checkout, a dump or a transcript never passes through the artifact budget (`ARCHITECTURE.md` §7.2).

- **Whose folder.** A flow run that a principal or a schedule requested, and a flow run a `detach` step handed off, owns a scratch folder: `<support>/flows/<run id>`, named after the flow's run, which the runtime creates empty with mode `0700` after the flow's dispatch commit and before it claims its first step. A sub-flow that isn't detached owns none: its steps use the folder of the flow that started it, so every step of one flow and of its sub-flows, at any depth, shares one folder.
- **Who receives it.** `OC_FLOW_DIR` names the folder to every step run of those flows, a service's included. A detached run never receives its flow's folder: a detached command gets none, and a detached flow owns its own. A run taken from an offer is no step run and gets none, and neither does any run outside a flow, so a command that reads the variable when it runs alone finds it unset. A flow's verification run starts no step ([verification.md](verification.md#a-flow-case)) and owns no folder.
- **What it isn't.** It is not an artifact directory: no walk reads it, no budget or expiry applies, and nothing in it is listed, kept, exported or shown. It is not redacted, since Overcoil never reads it. Every step can read what another wrote there, a secret included when a step writes one, and review names the steps that can read and write it. It confines nothing.
- **Removal.** When the flow run that owns the folder ends, however it ends, the runtime waits until no step run of it has a process left in its group, then removes the folder and everything in it, removing a symbolic link inside it as a link and never following one. At startup, once recovery has settled every run ([dispatch.md](../policy/dispatch.md#recovery-from-an-interrupted-dispatch)), it removes every folder under `<support>/flows/` whose flow run is not running, so a flow that resumes after a restart keeps its folder and a flow that ended loses it. Nothing in the folder outlives its flow: a step that makes something lasting writes it to its artifact directory or to a folder the person owns.
- **No bound.** Overcoil measures nothing in the folder and sets no limit on it; a step can fill the disk there as any process can.

## The artifact directory

A run writes whatever it likes into `OC_ARTIFACT_DIR` while it runs. Overcoil doesn't police those writes: the directory is an ordinary directory on the same file system as everything else the person's account can write, and no budget is enforced while a process is running.

### Admitting artifacts

After the result file is read, the runtime walks the artifact directory once and decides what it keeps.

1. **Bounded walk.** At most 10,000 entries and 32 directory levels. Every entry counts towards the entry bound, a directory included, and an entry's level is the number of segments in its path, so a file directly in the directory is at level 1. Entries past either bound, in the order of step 3, are not admitted, and the run gets one `artifact_count_exceeded` warning. The walk stops one entry past the entry bound and never descends below the level past the depth bound, so its work stays bounded.
2. **Regular files only.** Symbolic links aren't followed and aren't admitted, and neither is any other kind of entry. A run with at least one such entry gets one `artifact_entry_skipped` warning naming how many. A directory is walked into and is never an artifact itself. An `OC_ARTIFACT_DIR` that is no longer a real directory yields nothing, and a link there is removed as a link.
3. **Order.** Remaining entries are admitted in order of their path relative to the directory, compared byte for byte, so the same tree always yields the same decision.
4. **Reclaim, then admit.** The runtime first removes every artifact whose expiry has passed, through the `retention` transaction ([transactions.md](../storage/transactions.md#retention)), then admits entries while the total size of everything kept, across every run, stays within the budget: 1,073,741,824 bytes, or the lower budget the person set ([retention.md](../storage/retention.md#limits)). Reclaiming and admitting happen while the runtime holds the store, so two runs that end together never spend the same bytes.
5. **Refuse rather than evict.** The first entry that doesn't fit, and every entry after it, isn't admitted, and the run gets one `artifact_budget_exhausted` error naming the budget. Nothing already kept is deleted to make room, so a protected artifact is never lost to a later run.
6. **What isn't admitted is removed**, once the finish transaction has committed, with its reason in the diagnostics. A run that keeps no artifact loses its whole run directory then ([layout.md](../storage/layout.md#the-run-directory-over-a-runs-life)). Nothing Overcoil kept is removed without a person asking or its expiry passing.

These diagnostics travel with the result file's, in `result.get`'s `result_diagnostics` ([result-file.md](result-file.md#what-a-client-sees)).

With metadata-only retention for the command, as it stood when the run started, nothing is kept and the whole run directory is removed at run end, so the run keeps size and count but no content (`ARCHITECTURE.md` §8.5). The walk and steps 1 to 3 still decide, with no budget to spend, so the finish records one row for each regular file the run left, already removed with reason `metadata_only`, and the diagnostics of steps 1 and 2.

### What an artifact carries

- **Expiry** is 30 days from admission, or sooner when the command's retention says so. A person can protect an artifact in the app, which clears its expiry; protection and removal are the person's, never an agent's.
- **Type** comes from the file name's final extension, compared without regard to ASCII case, and never from content; a name that is only an extension, such as `.md`, has none: `.txt` and `.log` are `text/plain`, `.md` is `text/markdown`, `.json` is `application/json`, `.csv` is `text/csv`, `.html` is `text/html`, `.png` is `image/png`, `.jpg` and `.jpeg` are `image/jpeg`, `.pdf` is `application/pdf`, `.zip` is `application/zip`, and every other name has no type. A surface treats the type as a hint about the name, never as evidence about the bytes.
- **Artifacts aren't redacted.** Output redaction covers captured streams and the result file, not artifact content, and an artifact can hold private data no redaction could recognize. A surface that offers to open, export or share an artifact says so (`ARCHITECTURE.md` §7.2).
- **Reading back.** The `protocol` area's `artifact.list` and `artifact.read` name an artifact by its path relative to the artifact directory, list them in that same byte order, and re-check file identity on every read, so a link or rename made after admission can't redirect a read out of the directory: every directory from the run directory down must be a real directory, the file is opened without following a link and must be a regular file, and the path must still name the file that was opened once it is open. A read serves no byte past the size the file was admitted with, so a file that grew after admission never spends budget it was not given. Content that is gone, whether retention, the person or reconciliation removed it, answers `payload_expired` while the listing keeps the metadata with `removed_at` and `removal_reason`.

## Routine state

`OC_STATE_DIR` is one directory per command, kept across runs and across revisions of that command, for operational state such as checkpoints and the identifiers of issues already handled.

- **Observations only.** The runtime never reads the directory and never derives a decision from it. Rules that change behavior live in the reviewed command file, so state is never policy (`ARCHITECTURE.md` §7.2).
- **Bounded.** After each run the runtime measures the directory: its regular files and their total size, with no link followed, counted until either bound is passed. Over 67,108,864 bytes or 10,000 files it deletes nothing, because the contents are the routine's and only the person decides what goes. The measurement is the command object's `state` in `command.list` and `command.show` ([operations.schema.json](../protocol/operations.schema.json)), and the app raises an attention item for a command whose state is over the bound.
- **Missing state is visible, never reconstructed.** When the directory is absent at run start, the runtime creates it empty and records that the run started from empty state, as the run's `state_started_empty`. It never rebuilds contents and never substitutes another run's state.
- **Reset is explicit.** Resetting is a human decision made in the app, `decision.state_reset` ([decisions.md](../policy/decisions.md#decisionstate_reset)). The runtime copies the directory to `<support>/state/<command id>.backup`, replacing one earlier backup, then leaves an empty directory. The app says plainly that a reset can make the command process already-seen work again.
- **Verification runs never touch it.** A verification run and a verifier run get an empty per-run state directory instead, removed with the run directory, so a trial run can neither read nor spoil the live state.

## Verifier inputs

A verifier run receives copies, not the originals: the verified run's result file, its artifact directory and the case folder are copied into the verifier's own run directory before it starts, and are removed with it.

- **Copies, so the evidence survives.** The verifier runs as the person's own user, so no permission bit could stop it from rewriting the verified run's files. Overcoil relies on the copy for that, not on the mode bits it sets.
- **The result file is the stored one**: the checked run's normalized result, redacted as it was stored ([result-file.md](result-file.md)), since the run directory keeps only artifacts once the run ends. A run with no valid result leaves no file at `OC_VERIFY_RESULT`. The case folder is copied as it is when the verifier run starts.
- **Only regular files are copied**, with symbolic links neither followed nor recreated, and the total is bounded at 268,435,456 bytes. Past that nothing is copied, the repetition reports `verify_input_too_large` and stays unevaluated ([verification.md](verification.md#evaluating-a-repetition)).
- **What the verifier writes goes to its own result file** and its own artifact directory, like any other run.
