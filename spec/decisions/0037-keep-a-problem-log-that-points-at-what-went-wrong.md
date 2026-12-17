# 0037 — Keep a problem log that points at what went wrong

**Status:** Proposed
**Date:** 2026-12-09
**Supersedes:** —
**Superseded by:** —

## Context

The owner asked on 2026-12-09 that failure messages be clearer and kept somewhere an agent can
read them, so the agent can fix the problem for the person. Today an agent that wants to know why
something didn't run has to piece it together, and for one kind of failure it can't:

- **A run refused at its boundary** keeps its error object, code, message, details and next step,
  as `runs.rejection_json`. `run.status` returns it and `history.list` gives its code and a summary.
- **A run that failed** keeps its state, exit code, signal or spawn error in `runs`, and
  `history.list` builds a summary sentence from them.
- **A blocked schedule occurrence** keeps its reason in `occurrences.reason`, which is a gate's
  code when its run was refused, and `history.list` lists it for a client that may read
  scheduled runs.
- **A refused human decision** is kept nowhere. The approval endpoint answers the app with the
  error, and "a refused decision writes nothing" (`spec/storage/transactions.md`). When the
  runtime refuses the person's approval, say because a child changed after the person looked, the
  agent the person asks to fix it can't see what was refused or why.

None of these says whether the problem is still open. The agent has to work out for itself whether
a later run or a new approval has already dealt with a failure.

The live alternatives:

- **Copy every failure into a new log**, with its code, message and details. The log is then a
  second home for facts `runs` and `occurrences` already hold, which `ENGINEERING.md` §5 forbids, and
  the two copies can disagree.
- **Derive every problem when it is read**, from `runs`, `occurrences` and the chain. That needs
  no table for runs and occurrences, but a refused decision still needs a home. Whether a problem
  is resolved would be worked out again on every read, and an ID that stays the same after a
  restart is harder to give.
- **One table that indexes every problem, holds only the refusals nothing else holds, and records
  when each one was resolved.**

## Decision

**A problem log in the store.** The `problems` table (store schema 26) holds one row per problem,
of four kinds:

| Kind | Recorded when | Points at |
|---|---|---|
| `decision_refused` | The approval endpoint refuses a human decision or its challenge, after reading its parameters | Nothing: it stores the error object the endpoint answered |
| `run_rejected` | A run that a principal, a flow or an offer requested ends `rejected` | The run |
| `run_failed` | A run ends `failed`, `timed_out` or `interrupted_unknown` | The run |
| `occurrence_blocked` | A schedule occurrence is blocked for a reason that isn't quiet | The occurrence |

**Point, don't copy.** A run's problem names the run, and its code, message, details and next step
are read from the run's rejection, or for a failed run from its state and process outcome. An
occurrence's problem names the occurrence, and its reason is read from there. A scheduled run's
refusal is one problem, about its occurrence, which reads the run's rejection through the
occurrence. The only content the table holds is a refused decision's error object, which has no
other home. The row also keeps the command it is about, an index for filtering and resolution
that is written once and never changes.

**What isn't a problem.**

- **The person's own answers:** a run the person declined (`confirmation_declined`), and an
  occurrence blocked because someone paused, edited or removed the schedule or cancelled the run.
- **Quiet occurrences:** those blocked or skipped for `overlap`, as `occurrences.md` already says,
  and skipped groups.
- **Verification runs,** whose outcome is the verification's own record.
- **Touch ID mishaps the person retries on the spot:** `presence_required` with reason `missing`,
  `expired`, `used` or `unknown_challenge`. A Touch ID dialog the person cancels sends no decision,
  so nothing is refused. A `decision_mismatch`, where something changed after the person looked,
  is recorded.
- **Refusals before a decision is read:** a frame, envelope or session failure, a peer the
  endpoint can't verify, and `integrity_lockdown`, since no agent reads anything in lockdown.
- **Reads and preferences:** `run.pending`, `client.pending`, `request.pending`,
  `admission.forecast` and `settings.set`.

**Never a secret.** A refused decision's row stores the error object and nothing from the
decision's parameters. A `decision.secret_set` or `decision.secret_add` carries a value, and the
errors registry already promises that no error member holds a value. The row also stores the
decision's operation, whether it was refused at its challenge, and the command it named.

**When a problem resolves.** The runtime sets `resolved_at` and `resolved_by` once, for the first
of these:

- `later_success`: a run of the problem's command, requested after the problem was recorded, ends
  `succeeded`. This doesn't apply to a refused decision. Like every `succeeded`, it describes the
  process, never the task.
- `approved`: an admission of the problem's command is appended, which means a new version was
  approved.
- `archived`: the problem's command is archived.
- `decided`: for a refused decision only, the same decision operation later commits a decision
  about the same command, or, for a refusal that names no command, any decision of that
  operation.

No client resolves, dismisses or deletes a problem. A resolved problem is still listed when asked
for.

**Lifetime.** A row is deleted `problems.keep_days` days after it was recorded, whether resolved
or not. `problems.keep_days` is a new key of the settings file, 30 by default, a preference rather
than a safety key, because a problem decides nothing. The retention job deletes the rows. The
table is `transient`: losing it loses diagnostics, never a grant or a record of what ran.

**Who reads what.** `problem.list` and `problem.show` take the capabilities `history.list` takes.

- A run's problem is visible to a principal that may read the run with `run.status`.
- An occurrence's problem is visible with `runs.observe_scheduled` or `runs.observe_all`.
- A refused decision about a command is visible to every principal that may call the operations
  and see that command, so the agent the person connected sees what was refused about the
  commands it works on. A button client sees only its button's commands.
- A refused decision that names no command, such as an enrollment, a retention change or a secret,
  is visible with `runs.observe_all` alone.
- The app sees every problem. A problem the principal can't see is `not_found` with resource
  `problem`.

**Recording a refusal grants nothing.** A refused decision still appends nothing to the chain and
changes no row a gate, the review state or an approval reads. Its problem is written in a commit
of its own, before the refusal is answered, to a table no decision reads. A problem is never an
approval, a request or a way to ask for one. The person still decides in the app, and the tool
descriptions say so.

**Readers.** `overcoil problems [--command <command>] [--kind <kind>]... [--all]` and `overcoil
problems show <problem>` send the two operations. MCP gets `problem_list` and `problem_show`,
derived like every tool, and a guidance section, `problems`, tells an agent to read problems
first when something didn't run, and to send the person to the app for whatever only the person
decides.

**Fix with names the problem.** A failed run's fix prompt also names the run's problem, with its
ID and `overcoil problems show <id>`. A refused decision offers no Fix with: the app shows its
next step, and the agent the person asks reads the problem through its own connection.

## Consequences

- An agent gets one place to ask why something didn't run, with the code, the reason, the
  runtime's own sentence and the registry's next step, and whether a later run or approval has
  already dealt with it.
- A refused human decision becomes readable by agents. The agent learns that the person tried to
  approve and why the runtime said no, which is the point, but it is also a fact about the
  person's actions that agents never saw before. Only refusals about commands the agent can see
  reach it.
- The protocol grows within version 1: two operations, the `problem` resource of `not_found`, and
  CLI commands whose results are those operations' results. The store grows to schema 26.
- The table is one more writer path inside the transactions that end runs and settle occurrences,
  and a commit of its own after a refused decision. That costs one row each, and nothing when
  nothing went wrong.
- Resolution is a rule of thumb. A later successful run of the same command resolves a failure
  even when it took other inputs, and an approval resolves every open problem of its command even
  when the new version doesn't touch the cause. An agent that reads a resolved problem can still
  check the record it points at.
- Problems age out. After `problems.keep_days` days only the run and occurrence records remain,
  and a refused decision leaves no trace.
- Specified in `spec/storage/` (schema 26, retention, transactions, the settings key),
  `spec/protocol/` (operations, errors, CLI, guidance and the `problems.json` manifest),
  `spec/mcp/` (the tools and the guidance section), `spec/policy/` (the refusal rule and a failed run's fix prompt)
  and `ARCHITECTURE.md` §7.3, §8.5, §9.2 and §9.3.
