# Results, artifacts and examples

**The result file.** A command reports its task outcome by writing one JSON object to the path in `$OC_RESULT`, at most 1 MiB, for example `{"overcoil_result": 1, "status": "complete", "summary": "Processed 12 files."}`. `overcoil_result` (`1`, `2` with links or `3` with outputs, below) and `status` are required; `status` is `complete`, `incomplete` or `failed`. Optional members: `summary` (one line for the person), `deliverables` (files the routine says it produced, each a `path` relative to `$OC_ARTIFACT_DIR` with an optional `label`), `checks` (entries of `name`, `ok` and `evidence`) and `findings` (any JSON; numbers must be integers). The runtime reads the file once, after the process ends. Without a file the task outcome is `missing`; that is normal for a command with no saved examples, and an error for one with any and for every verification run.

**Links.** To point the person at a page the routine made, such as a pull request, write version 2 (`"overcoil_result": 2`): the same members plus `links`, up to 16 entries of `label` (1 to 100 characters) and `url`. A `url` must be a lowercase `https://` address in printable ASCII, at most 2,048 characters, with a plain host name or dotted IPv4 address and no credentials; any other is refused alone, and the rest of the file stays valid. The person sees the label beside the host and opens a link themselves; Overcoil never fetches one. Never put a secret in a URL: one that carried a known value is refused. `links` in a version 1 file is dropped.

**Outputs.** Version 3 (`"overcoil_result": 3`) carries the same members as version 2 plus `outputs`, which count only for a version 2 command that declares them (the `version_2` section): they are what later steps of a flow read. A command that declares none has them dropped with a warning, and so is `outputs` in a version 1 or 2 file.

Everything in the result file is the routine's own statement. The runtime observes only the process outcome and whether the file, its deliverables and its links are well formed. Report `checks` and `summary` as what the routine claimed, never as verified.

**Artifacts** are the files a run leaves in `$OC_ARTIFACT_DIR`: regular files only, kept for a limited time, and not redacted, so avoid writing secrets there. Read them with `artifact_list` and `artifact_read`. **`$OC_STATE_DIR`** persists across runs of one command for checkpoints and similar state; read it with `state_list` and `state_read`.

**Saved examples.** A case, written with `example_put`, is an `example.json` plus any input files: inputs for the command and what must hold afterwards, as assertions (`exists`, `equals`, `not_equals`, `contains`, `count`, `matches`) over the result file or an artifact, or an approved verifier command, or both. A case has no value for a sensitive parameter.

**Version 2 cases** write `"overcoil_example": 2` and give a `json` parameter its value as itself. Every run of a version 2 command's verification binds a declared `dry_run` to `true`, so a case gives it no other value.

**A flow's case** checks the flow's own logic, its conditions, bindings, order and outcome, without running any child. Its `steps` stub how each step's run ends, by step or service name: `run_state` (`succeeded`, `failed` or `timed_out`), `task_status`, `summary`, `outputs`, valid against what the child declares or null for outputs the engine refused, and for a service `ready`; an empty stub is a run that succeeded with a complete task. A step that fans out takes one stub for every item, or `{"items": [...]}` with one per item. Every call step and service the flow can run needs a stub, except a waiting step, which a stub opens; an offering or detached step takes none. Its assertions read the flow result: `/state`, `/outputs/<name>`, and for each step `/steps/<name>/settled` (`ran`, `skipped`, `offered`, `handed_off` or `refused`), `failed`, `run_state` and `task_status`. A flow case runs once, names no verifier and reads no artifact, and its passing says nothing about the children, whose own cases verify them. A case of `tidy-caches` from the `flows` section:

```json
{
  "overcoil_example": 2,
  "params": {"min_mb": 500},
  "steps": {
    "measure": {"outputs": {"folders": ["/tmp/example-cache"], "count": 1}}
  },
  "expect": [
    {"check": "equals", "path": "/steps/clear/settled", "value": "offered"},
    {"check": "equals", "path": "/outputs/found", "value": 1}
  ]
}
```

**Routines that change files.** A verification run is a real run, and a case's path inputs resolve inside the case folder, so a case for a routine that moves, renames or deletes what its paths point at runs against its own fixtures, and the next repetition finds them changed. Give such a routine a `boolean` parameter named `dry_run` with `default: true`. With it true, change nothing; write the moves or deletions the routine would make to a plan file under `$OC_ARTIFACT_DIR`, list it in `deliverables`, and state what it would do in `summary` and `findings`. Only `dry_run` false acts. Save cases with `dry_run` left at its default, so their assertions read the plan, or have the routine copy the case's inputs under `$OC_STATE_DIR` or `$OC_ARTIFACT_DIR` and change the copy. Overcoil checks none of this, and `dry_run` makes nothing safe.

**Verification** re-runs the cases through every gate, as real runs with real effects. Agent routines repeat each case at least three times, and every repetition must pass. A passed verification says only that those cases passed on that revision then; it never says the command is correct or safe. It becomes historical when the command's executable content, its examples or a verifier changes. An unverified saved example proves nothing.
