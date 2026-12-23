# What the states mean

**Catalogue state** says whether a file can be read as a command: `valid`, `invalid` (the current source fails validation), `missing` (the file is gone), `unavailable` (its root cannot be read, such as an offline volume), `unsupported_version` (it declares a format version other than 1 or 2) or `identity_conflict` (several files claim one command ID). An invalid file never falls back to an earlier valid revision.

**Review state** says what the person decided, not whether a run will pass:

- `proposed`: no approval has ever covered the command.
- `approved`: the current approval names the file's executable content and parameter declarations.
- `needs_review`: it was approved, but its executable content changed or the approval was revoked.
- `rejected`: the person left a rejection note on the current revision; `history_list` carries the note.
- `archived`: the file was archived.

A `low` command is usually `proposed` and runs: `needs_approval` says whether one needs approval. An approved command can still be refused, for example when it is disabled.

**Run state.** `requested`, then `awaiting_confirmation` (the person must confirm in the app) or `queued`, then `starting` and `running`. A run ends `succeeded`, `failed`, `cancelled`, `timed_out`, `interrupted_unknown` or `rejected` (refused before any process started; the rejection names the code). `interrupted_unknown` means the runtime stopped while the run was in flight and cannot say what happened; it is neither success nor failure.

**Process outcome and task outcome are separate.** `succeeded` means only that the process exited with one of the command's success exit codes. What the routine says about its task is `task_outcome`: `status` is `complete`, `incomplete`, `failed` or null, and `result_file` is `valid`, `invalid` or `missing`. A process that exited zero with an incomplete task is a normal outcome. Never report a run as having done its job from the exit code alone.

**Verification** is `in_progress`, `passed`, `failed`, `incomplete` (some run ended without being evaluated) or `rejected`. `example_list` reports `passed`, `failed` or `unverified` per executable content and examples revision.

**Schedule state** is `enabled`, `paused` or `needs_review`; the scheduling section explains each.
