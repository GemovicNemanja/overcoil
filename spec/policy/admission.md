# Admission, run policies and scopes

Admission is the person's decision that a particular executable content may run, together with everything it relies on (`ARCHITECTURE.md` §4.3). [record.schema.json](record.schema.json) defines the `admission` and `run_policy` payloads; [policies.json](policies.json) is the registry of how each run setting is recorded and of what forces a new admission generation.

Approval means a person read this and accepted it. It never means the code is correct, contained or safe (`ARCHITECTURE.md` §4.8).

## Generations

- **One current generation per command.** An `admission` record carries a `generation`, which starts at 1 for a command ID and increases by 1 with each new admission. The current generation is the highest one in the chain for that command ID.
- **Superseded generations never authorize anything again**, and neither does a revoked one. A file restored from a backup carries an older executable digest, which the current generation does not name, so it is refused with `not_approved`. Reversing a revocation takes a new approval, not a restore.
- **Rebuilding the catalogue changes nothing here.** Admission lives in the chain, not in the catalogue.
- **A rejected proposal stores the person's note** for the agent to read, and appends no record.

## What an admission binds

The `admission` payload names the executable digest, the parameter schema digest, the source root and path, the full-file revision the person reviewed, the run policy, the scope when there is one, the root registration, each profile with the revision the person saw, each secret grant as a slot and the variable it fills, and the buttons its file lists ([approval.md](approval.md#buttons)), which are outside the digest. When the command has saved examples it also records what they said of that digest and whether the person approved over a failure ([decisions.md](decisions.md#decisionadmit)), which the gates never read. The admission gate ([gates.md](gates.md#what-each-gate-settles)) passes only when every one of those still holds, the buttons as a set every button the file lists falls within.


A flow's admission also pins each child it names and grants each step ([flows.md](flows.md#what-a-flows-approval-binds)).

[policies.json](policies.json) lists what forces a new generation. A lost generation cannot support another admitted run. Apply [eligibility](eligibility.md) to fresh requests, including the script checks. A `low` version needs no new generation to run again.

- **A profile's own revision is one of them.** Editing or deleting a profile that an admitted command names requires human presence ([presence.md](presence.md)) and supersedes the revision the admission holds, so those commands need the person's acknowledgment before their next run ([decisions.md](decisions.md#what-a-profile-decision-changes-for-commands)). The acknowledgment is a new `admission` record with the same executable digest and the new profile revision.
- **Approval freezes nothing outside the file.** External scripts, packages, installed tools, agent command-line tools and remote services can change under an unchanged digest (`ARCHITECTURE.md` §4.8).

## Run policies

The file's run setting replaced the person's choice of a run policy ([approval.md](approval.md)). A new admission records the run setting in its policy member as [policies.json](policies.json)'s `run_settings` gives it, and every admission, those recorded before included, runs as [policies.json](policies.json)'s `recorded` table maps it ([approval.md](approval.md#admissions-recorded-under-the-run-policies)). This section states the policies as the chain records them.

The three policies are `confirm`, `allow_scoped` and `confirm_target` (`ARCHITECTURE.md` §4.3). [policies.json](policies.json) gives their strictness order and, for each `risk` value, the policy a proposal verification proposes ([decisions.md](decisions.md#decisionverify_proposal)), under the canonical form's words, so a `high` command takes `destructive`'s ([digests.md](../format/digests.md#the-risk)). No `risk` sets a floor under a policy: a new approval records the file's run setting whatever its `risk`, so a `high` command's approval records `confirm` for `touch_id` and `allow_scoped` for `automatic` ([decision 0052](../decisions/0052-let-a-command-of-any-risk-run-automatically.md)). An admission recorded before the run setting met the floor its `risk` then set, and runs as recorded.

| Policy | What it records |
|---|---|
| `confirm` | Every run waits for the person's confirmation |
| `allow_scoped` | A run proceeds with no prompt when its bound inputs fall inside the scope |
| `confirm_target` | Every run waits for the person's confirmation, and the admission names a target |

- **Running with no prompt means editing `run`,** which changes the executable digest and needs a new approval.
- **A `run_policy` record only makes things stricter** inside the current generation: a policy later in the strictness order, a narrower scope, or a target where there was none. Anything that would cover an invocation the current policy does not is a widening, and widening takes a new admission generation with human presence.
- **Only an approval widens.** An approval's `decision.admit` widens with everything else it decides. Approving a flow never widens a child: its step grants are derived from its children ([approval.md](approval.md#flows)).

## Targets

A `confirm_target` admission names a target: the bound values of named parameters, or a configured label. It runs as `touch_id` ([approval.md](approval.md#admissions-recorded-under-the-run-policies)), and the decision window names the target on the run's Touch ID page. Nothing is typed: `decision.confirm_run` refuses a target response with `invalid_params` ([decisions.md](decisions.md#decisionconfirm_run)), whatever the admission recorded.

- **A target is shown as the string form of each named value** ([parameters.md](../format/parameters.md)), or the label's text; `run.pending` reports it with the bound inputs ([decisions.md](decisions.md#runpending)).
- **No target is invented.** When no meaningful target can be derived, `target` is null; the person still sees the prepared invocation and confirms it.

## Scopes

A scope is the part of an `allow_scoped` decision that says which invocations may run without a prompt. [invocation.schema.json](invocation.schema.json) defines its two kinds, and a third, `mixed`, that only a flow's step grant holds ([flows.md](flows.md#step-grants)).

- **`any_valid`** covers every invocation whose bound inputs satisfy the command's parameter declarations. It is the explicit choice of "every schema-valid value".
- **`exact`** covers an invocation when every declared parameter's bound value equals the saved one. Equality is byte-for-byte on the string form of the value.
- **A scope authorizes; it never supplies a value.** The requester provides the inputs on every run.
- **A sensitive parameter is saved as a keyed commitment**, never as a value ([dispatch.md](dispatch.md#sensitive-values)). The invocation must supply that input again, and its commitment must equal the saved one, so a sensitive value is re-entered rather than stored.

### When a scope stops applying

A scope is standing, not single-use. Each dispatch inside a scope records that it was used ([invocation.schema.json](invocation.schema.json)), which is history, not a budget.

- **It has no time expiry.** Nothing in a scope ages out.
- **It stops applying** when a later `run_policy` or `admission` record for that command supersedes the record that carries it, when the generation it belongs to is superseded or revoked, or when the command is disabled.
- **A superseded scope never returns.** Presenting the earlier record's sequence number as a dispatch basis fails the integrity gate, because that record is no longer current, and the run is refused rather than run unattended.
