# Command eligibility

Use the same decision for new files, managed writes, direct edits, copies, restores and pulls. The file’s source, owner, internal tag, repository and delivery path confer no privilege and impose no approval requirement. An agent’s claim and a successful run are never authority.
See [decision 0062](../decisions/0062-check-eligibility-at-dispatch.md).

## The rule

**A low-risk command never asks.** A version whose effective risk is `low` needs no approval, confirmation, Touch ID or signing notice, when it is created and after every edit, on demand, on a schedule and from a button. That holds when it uses a saved secret, names a profile or works in a protected location. A `high` version always needs local approval. [One setting](#the-setting-and-setup) lets the person ask for approval of low-risk work that uses such access.

- **Two labels.** `high` is for work a person should decide on: anything destructive, and anything that can't be taken back, such as a production deploy or a message to a customer. Everything else is `low`. A file with an earlier word keeps its meaning ([parsing.md](../format/parsing.md#the-risk)): `destructive` is `high`, and `confirm` is `low` whose `run` defaults to `touch_id`, so it still asks for Touch ID on each run.
- **Effective risk** is the higher of the author's `risk` and every detected effect. A detected effect is one of two facts: a `high` [classification](#script-review) the folder's reviewer recorded for the exact script set the version calls, or, for a flow's step, the child's own effective risk, which is decided [at that step](#schedules-buttons-and-flows). Nothing lowers the author's `risk`.
- **What is not detected.** Overcoil doesn't judge the Run block. The `file_delete` advisory ([advisories.md](../format/advisories.md)) finds words, not harm: it fires as readily on a script that removes its own temporary file. It stays visible and never changes the effective risk. Destructive code in a Run block its author marks `low` runs without asking, and so does one calling a script no reviewer has read. Such a command can use any saved secret by naming its slot, and any file the person can reach, protected locations included.
- **What stays the person's.** The rule is about commands. Saving, importing, replacing and deleting a secret's value, enrolling a client and its `runs.without_approval` grant, registering a folder, granting Full Disk Access in System Settings and loosening a safety setting keep their own decisions.
- **What still stops a low-risk run** is a choice the person or the author made: a stricter safety setting in force, a decline, a revocation, a disable, an archive, a pause, a missing client grant, or a file that says `run: touch_id`, which asks on each run and never for the version. The platform can stop one too ([approval.md](approval.md#commands-that-need-no-approval), when the runtime rules out command bundles).

## One evaluation

Read the current command, registration, dependencies, caller, prepared invocation and verified chain at the same boundary. Preserve [gate order](gates.md). Forecasts can report unknown facts. Dispatch cannot assume them. Recompute on every relevant change and at the last check before launch, including on wake, resumption, verification, retry, flow capture and each child launch.

1. Fail closed on an invalid or conflicting source, lost registration, lockdown, an applicable revocation, a blocked decline, disablement or archive. Enforce independent pauses, current client and button permissions, generation and flow pins. A policy change never converts a stopped request to a new one.
2. Resolve the effective risk, applying [script review](#script-review) even to admitted commands. Keep the author’s original statement visible. No client can lower the result.
3. Use a current [admission](admission.md) only within its covered authority. Do not widen a scope, replace a required confirmation or switch a refused admitted invocation to another route. A changed digest, an added button outside coverage or a flow pin that no longer [holds](flows.md#when-a-pin-holds) leaves the admission behind. A fresh request then qualifies on its own or needs review. Never switch the basis of a queued request.
4. Without admission apply every [condition](approval.md#commands-that-need-no-approval) for the effective risk. A `low` version qualifies unless a stricter setting in force says otherwise. Test schedule and button exposure independently.
5. Give the run [the access its file names](#what-a-run-without-approval-gets) and no other. A `touch_id` invocation still requires its own bound assertion. Never schedule it. Apply `approval.needed_when.always` and the other settings before allowing any route.
6. Record the basis in [the prepared invocation](invocation.schema.json) and dispatch evidence. Bind each relied-on review, the exact content and dependency revision and how the process starts. Recompute the evidence before dispatch. Any change breaks a confirmation, queue entry or review answer that relied on it. Keep admission and policy null for a run without approval. Do not create a generation or alter earlier approvals.

## What a run without approval gets

A run gets what its file names, resolved for that run alone. The person reads it in the file, and no requester can add to it.

| Access | When | What it is |
|---|---|---|
| Saved secrets | The file's `env` references a slot | The value of each named slot, in the named variable, resolved after the dispatch commit as for any run ([dispatch.md](dispatch.md#the-dispatch-transaction)). A slot with no value ends the run `secret_unavailable` |
| Profiles | The file names one | The current revision of each, captured by its record's sequence number and checked again at the boundary ([profiles.md](../environment/profiles.md#revisions-and-grants)) |
| Overcoil's Full Disk Access | The file [fixes](approval.md#what-the-file-fixes) a protected location, or the program resolves inside a bundle signed by Overcoil's team or another command's bundle | The process starts under Overcoil's responsibility, as an approved run does. macOS has no narrower grant to hand on: the run reaches every location the person's Full Disk Access grant to Overcoil covers, never only the folder named |

- **Otherwise the process starts disclaimed,** from its command's own bundle or as its own program. Using a secret or a profile changes nothing about how it starts, since the runtime puts both in the environment itself.
- **Why not always start under Overcoil's responsibility.** Most commands touch no protected location. Disclaiming them keeps a mistake in one of them away from those folders and keeps each command's privacy grants its own.
- **Why not disclaim every run.** macOS would show a consent dialog for the folder, which is the prompt this rule removes, and on a schedule nobody is there to answer it.
- **An input can't widen access.** A protected location only a run's inputs name is refused with `protected_location`, as before. The agent writes the folder into the file, and the next run reaches it.
- **Without the macOS grant** a run that needs Full Disk Access is refused with `full_disk_access_missing` ([gates.md](gates.md#full-disk-access)).
- **Recorded and shown.** The invocation's `env` and `basis.profiles` name the slots and profile records, and `responsibility` in its eligibility evidence says how the process started. `access` reports the three together for a command and for a run ([operations.md](../protocol/operations.md#approval-and-provenance)). Say "Runs without approval" with that access beside it. Never call the run contained, limited, safe, verified or sandboxed.

## The setting and setup

`approval.needed_when.access` is the person's one choice about this rule. It is false by default, for everyone. True brings approval back for every `low` version that references a saved secret, names a profile, or fixes a protected location or another start under Overcoil's responsibility ([what the file fixes](approval.md#what-the-file-fixes)). A `low` version that uses none of these still runs without approval, on a schedule and from a button too. It can be true for one folder or one client alone, such as a folder shared through a repository, and like every safety key it tightens on save and loosens only with Touch ID ([settings-file.md](../storage/settings-file.md#safety-values-the-file-asks-the-chain-decides)). `approval.needed_when.secret` is the same requirement for secrets alone, and `approval.needed_when.always` asks for every version.

**In setup.** First-run setup shows the choice before Set up, on and marked as the default. It says, in the page's own words:

- what it does: commands marked low risk run without asking, also when they use a saved secret or a protected folder, and high-risk commands always ask;
- that low risk is what the command's author says, and Overcoil doesn't check it;
- why a person might turn it off: someone they share a repository with, or any program that can write to the folder, could add a command that uses their saved secrets, with nobody asked.

The choice is separate from letting an agent host run commands without approval, and neither changes the other. The review before Set up lists it, on or off, and says for off that low-risk commands ask before they use that access.

**What setup records.** Left on, nothing is recorded, since on is the default in force. Turned off, `decision.setup` carries the choice and appends a global `setting_change` of the key to true in the same transaction as the folder's registration, ahead of it, under setup's one presence assertion ([decisions.md](decisions.md#decisionsetup)). So nothing in the folder is ever evaluated under the looser value, a schedule included. The settings file setup writes then says `access: true`. Setup opened again once a folder is registered shows the value in force and changes it through the settings file like any safety key.

**On an update.** A person who already uses Overcoil gets the default with the update, with no page, notification or item under Needs you. The release's notes say so. Every stricter value they set or signed stays ([eligibility upgrade](../storage/settings-file.md#eligibility-upgrade)).


## Script review

An authoring agent reads the Run block and every script it invokes before it assigns the risk. No release has a reviewer: `script_review` in the report is always `off`, nothing waits for a review, and the author’s `risk` stands. The rules below are the contract a reviewer would follow.

**When it holds.** A review can only ever hold work that the folder's reviewer can release with no action from the person. With no active grant for the folder nothing waits: the author's `risk` stands and the report says `off`. The same goes for a grant that was withdrawn or no longer matches its agent, provider, command or folder, reported `withdrawn`, and for a script that can't be resolved, reported `unresolved`. While a grant is active, a new or changed script holds the work that calls it, `pending` until the reviewer answers and `unavailable` while the reviewer can't be reached and the runtime retries. A reviewer that only the person can put right, such as one that is signed out, is `unavailable` too and holds nothing. A classification is `low` or `high`, and only `high` raises the effective risk. One recorded for an exact script set keeps raising it after the grant ends, so withdrawing a reviewer never lowers a risk.



## Schedules, buttons and flows

- **Reconciliation.** Apply [schedule requirements](../scheduling/schedules.md#turning-on-and-resuming) on every relevant change, including a new version with no admission. For an entry that qualifies without approval use the actual saved inputs and require an unattended verdict, with no fabricated scope. Track the existing position, identity, revision, cursor and independent pause. Start strictly after the first eligibility boundary or reactivation. Never dispatch a past occurrence newly authorized by an edit, grant, wake or review. Unchanged continuously eligible schedules keep the ordinary missed-run policy. During a hold account for due work once as blocked. Do not queue a catch-up for it. Invalidate earlier queued work when the version, effective timing or authority changes. Removal retires pending occurrences.
- **Editing.** Saving qualifying Markdown is sufficient. The optional schedule and button editors can make the same targeted [managed edit](../protocol/operations.md#proposalupdate), with a fresh revision check. Use the existing decision operations only when approving a version or carrying out their separate narrowing actions. Never carry old grants over on an ordinary edit.
  A button never widens an admission. Retain the separate signed button-coverage setting. Re-read actual membership, enrollment and inputs even for existing exports or keys.
- **Flows.** A flow asks only where a step does. A `low` flow needs no approval, whatever its children are, and decides each step at that step's own boundary for the child, the bound inputs and the original caller, as [flows.md](flows.md#a-flow-without-approval) states. A step whose child qualifies runs without approval. A step whose child needs approval runs under that child's own current admission and run setting, as an ordinary request for the child would, and is refused `not_approved` without one. The flow adds no authority to a child, and an ancestor's grant or admission covers no missing review of a child's scripts. A changed child never sends a `low` flow back to review. A `high` flow needs approval and keeps the existing pin and re-acknowledgment rules. An edit to a child that needs no approval doesn't break its pin, and that child's steps run without approval ([when a pin holds](flows.md#when-a-pin-holds)). Check unattended constraints and all dynamic bindings on the actual invocation. Recheck captured versions before each step. Changes to source, authority or scripts stop stale steps.
