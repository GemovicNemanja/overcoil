# Flows

A flow is a command whose Run block names other approved commands as its steps ([flows.md](../format/flows.md), decision 0013). Only the runtime starts a flow's steps, each as a child run of the flow's run that passes every gate at its own dispatch boundary, so composing commands opens no path around a gate, a confirmation or a person (`ARCHITECTURE.md` §4.9). This document states what a flow's approval binds, the grant each step runs under, how the gates read for a flow and for each step, what a change to a child does to the flows that use it, when a flow can run with nobody there, and what each person step does. [record.schema.json](record.schema.json) is the shape of what an approval records, [invocation.schema.json](invocation.schema.json) the shape of a step's scope, and [decisions.md](decisions.md#flows) the operations that carry the person's decisions.

Approving a flow means a person read it and the grants the runtime derived for it, and accepted them. It never means the flow, a step or an agent's output is correct, contained or safe (`ARCHITECTURE.md` §4.8).

## Terms

- **A child** is the command or flow a call step or a service names, resolved by its ID as composition resolves it ([composition.md](../format/composition.md#children)). A sub-flow is a child; its own steps are its own children, never its parent's.
- **A step run** is the run of one call step or service, the run of one fan-out item, or the run of one retry; a poll is one step run ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)). Each is a child run of the flow's run and follows the run lifecycle (`ARCHITECTURE.md` §5.5).
- **A detached run** is the run a `detach` step hands off ([flows.md](../format/flows.md#people-and-hand-offs)). It is a step run until it passes its dispatch boundary, and independent of its flow afterwards.
- **An unattended flow run** is a flow run a schedule requested, or one the flow-run caller of an unattended flow run requested, as a sub-flow step or a detached hand-off. Every other flow run is **started by hand**, whichever principal asked for it, an agent's included.

## What a flow's approval binds

A flow's approval is an `admission` like any command's ([admission.md](admission.md#what-an-admission-binds)), and adds its `flow` member. Its `profiles` and `secret_grants` are empty: a flow runs no process and adds none, and every profile, secret grant and root a step relies on stays in its child's own admission.

- **Child pins.** `flow.children` names each distinct child the flow's steps and services name, once, ordered by command ID: its ID, the executable digest and the admission generation in force when the person approved the flow.
- **Every child is approved, before the flow or with it.** When the flow is approved, each child's current admission generation, unrevoked, admits the child's current file as the admission gate would judge a run of it now ([gates.md](gates.md#what-each-gate-settles)). A child's approval, profiles, secret grants and root are decided in its own review, never in the flow's, except that a child that needs no approval is approved by the flow's tap with it ([below](#children-approved-with-the-flow)), and then it has no profiles or secret grants to decide.
- **No composition error.** A flow with a composition error ([composition.md](../format/composition.md)) can't be approved, and can't run while the error holds.
- **Step grants.** `flow.step_grants` holds one grant per call step and per service, derived from its child ([below](#step-grants)), except a step whose `person` is `offer`, which never dispatches its child.
- **The engine's verdict.** `flow.effective_risk` and `flow.unattended` record what the engine resolved when the person approved ([below](#effective-risk-and-unattended-runs)). They are a record of the decision; the gates compute both again and never read them.
- **The flow's own policy** records the flow's own run setting, as a script command's does, whatever its effective risk ([admission.md](admission.md#run-policies)). It governs the flow's own run and its inputs; each step runs under its step grant.

### Children approved with the flow

A command that needs no approval ([approval.md](approval.md#commands-that-need-no-approval)) has no page of its own in the decision window, so nothing else would approve it. A flow that names one is approved with it: the flow's one tap approves the child too, and the flow pins the generation that tap gives it ([decision 0033](../decisions/0033-approve-the-children-that-need-no-approval-with-their-flow.md)).

- **Which children.** A child the flow's steps or services name is approved with the flow when, as the flow is approved, it has no approval in force that admits its current file, and it needs no approval as `needs_approval` reads it ([operations.md](../protocol/operations.md#approval-and-provenance)): its file meets conditions 1 to 4 and 7 and condition 6 as far as the file fixes it, and its current revision carries no rejection note. Each child is judged by its own file. A sub-flow is approved with the flow only when each of its own children has an approval in force that admits its file or is approved with it by this same rule, at any depth, and every grant it derives lies within its child. The flow's tap then approves those children too ([decision 0069](../decisions/0069-approve-a-low-risk-sub-flow-with-its-flow.md)).
- **Every other child is approved on its own page first.** A child needs approval of its own as [approval.md](approval.md#commands-that-need-no-approval) says: a `high` one, one a stricter setting covers, and a version the person declined. Until each such child is approved, the flow can't be approved, and that holds for one below a sub-flow too: a `high` command there has its own page, and the sub-flow can't be approved with the flow before it is. A sub-flow that itself needs approval is approved on its own page, with the children it approves with it.
- **What a sub-flow gets.** An admission as its own page's tap would record: its pins at the generations its children have or this tap gives them, the grants derived from them and the engine's verdict. The flow pins the sub-flow alone, never what is below it.
- **What each one gets.** Its own `admission`, at its next generation, 1 for a command never approved, recording its current file as any approval records one ([decisions.md](decisions.md#decisionadmit)): the policy its file's run setting records, the profiles, the secret grants and the buttons its file names, and the status of its saved examples. It has those secrets, profiles and buttons without approval already, so the tap adds none of them. A child whose saved examples failed on its current file isn't approved with the flow: the flow's tap overrides no child's examples.
- **One tap, all or nothing.** The flow's decision lists these children ([decisions.md](decisions.md#approving-a-flow)), and its one presence assertion covers each child's admission with the flow's. Each child's admission is appended before the flow's, in the same append transaction, and the flow pins the generation it records. A refusal appends none of them.
- **Each child's approval is its own.** Once appended it is an ordinary admission. Every run of the child, requested by hand, by a client or by another flow, runs under it, with Overcoil's Full Disk Access, as any approved command's does, instead of without approval ([approval.md](approval.md#commands-that-need-no-approval)). A revocation or a new generation of the flow changes none of these admissions, and a child is revoked, disabled or archived on its own. A change to its file leaves its admission no longer admitting that file, so its runs go back to running without approval while it still needs none, and the flows that pin it and need approval themselves stay approved and run it that way ([below](#when-a-pin-holds)); approving such a flow again approves the changed child with it.

## Step grants

A step grant says how a step's child may run inside this flow: its `policy`, a `target` for `confirm_target`, and a `scope` for `allow_scoped`. The step's child is the grant's `command_id`. The runtime derives each grant from the step's child, and the person neither chooses one nor widens a child from a flow's decision ([approval.md](approval.md#flows)).

**The derived grant** follows the child's run setting in force when the flow is approved: its policy in force, read through [policies.json](policies.json)'s `recorded` table as `inside_scope`, or `outside_scope` for a policy with no scope.

- **An `automatic` child** gives `allow_scoped` with the step's mixed scope, below. A child carried over under `allow_scoped` with an `exact` scope reads as `automatic` here, and its grant lies within it only as [below](#a-grant-never-exceeds-its-child) says.
- **A `touch_id` child** gives `confirm`, or, for a child carried over under `confirm_target`, `confirm_target` with the child's own target, so the target its admission names is still shown on the step run's Touch ID page ([admission.md](admission.md#targets)).
- **A service, and a step with `poll`,** always derive `allow_scoped`: nobody answers a confirmation for a service before its scope starts, or between a poll's attempts. A `touch_id` child there fails the grant's policy, and the flow is refused with `step_grant_exceeds_child` until the child's file runs `automatic` and is approved.
- **A waiting step** derives its grant as any call step does, `allow_scoped` for an `automatic` child. Opening it is the person's own act in the decision window, so its run always raises a confirmation ([below](#waiting-steps)); answering it needs no presence unless the step run's setting is `touch_id`, since the answer can't widen what the child's approval covers.
- **No risk floor is checked on a step grant.** A derived grant is never wider than the child's own approval, which recorded the child's run setting, so a `high` child approved under `touch_id` derives `confirm` and one approved under `automatic` derives `allow_scoped`.

**The scope is mixed.** An `allow_scoped` grant's scope has the kind `mixed` ([invocation.schema.json](invocation.schema.json)), and the runtime derives it from the flow block and the child's declarations alone:

- `exact` holds every child parameter the step binds to a literal, and every one it leaves unbound, at its declared default, each bound as a prepared invocation binds it ([dispatch.md](dispatch.md#preparation)). A sensitive one is held as a commitment, as an `exact` scope holds it ([admission.md](admission.md#scopes)).
- `any_valid` lists every other parameter: each one the step binds from a flow input, an earlier step's output or deliverable, a fan-out item, a readiness value, a lease or a collection. Each is a dynamic edge. The decision window lists every one, and the person accepts each by approving the flow.

A mixed scope covers a step run's bound inputs when every `exact` member equals the bound value byte for byte on its string form ([parameters.md](../format/parameters.md#string-form)), a sensitive one by its commitment, and every `any_valid` member is valid against the child's declaration. A binding is checked against the producer's declaration and the child's when the step binds it ([composition.md](../format/composition.md#type-checks)), so a value that reaches the scope already fits both.

### A grant never exceeds its child

A grant **lies within** the child's policy in force, the policy, target and scope of the child's current generation and any `run_policy` record after it, when all of these hold:

1. **The policy** is the child's or later in [policies.json](policies.json)'s strictness order.
2. **The scope**, when both are `allow_scoped`, covers nothing the child's does not: the child's `any_valid` covers every mixed scope, and the child's `exact` scope covers a mixed scope only when its `any_valid` is empty and its `exact` members equal the child's saved inputs, member for member.
3. **The target**, when the child's policy is `confirm_target`, is the child's.

A flow whose derived grant does not lie within its child's policy, such as one with a dynamic edge into a child carried over with an `exact` scope, is refused with `step_grant_exceeds_child` ([errors.json](errors.json)), naming the step and the first of these rules that fails. So is a decision whose grant isn't the derived one, naming the first member that differs ([decisions.md](decisions.md#approving-a-flow)). Nothing about the child changes in a flow's decision: a child that allows less than the flow needs is widened only by changing its file and approving that version, whose tap can re-acknowledge the flows that pin it ([below](#re-acknowledging-the-flows)).

**At dispatch.** A step run's policy is its step grant while the grant lies within the child's policy in force, and the child's policy in force otherwise. A `run_policy` that makes a child stricter after the flow was approved therefore applies to the flow's steps at once, and no grant ever runs a child more freely than its own approval does. A grant recorded before grants were derived carries over and is read the same way.

## Gates

A flow's run and each step run pass every gate in [gates.json](gates.json)'s order at their own dispatch boundary ([dispatch.md](dispatch.md#the-dispatch-transaction)). This section states how each gate reads for them; every other rule of [gates.md](gates.md) holds unchanged.

### When a pin holds

A pin **matches** its child while the child's current generation is the pinned one, unrevoked, its current file has the pinned executable digest, and its admission still admits that file with its profiles and root. A pin **holds** when it matches, or, in a flow that needs approval itself, when the child as it is now needs none ([decision 0070](../decisions/0070-keep-a-flows-approval-when-a-low-risk-command-it-runs-changes.md)):

- **The child qualifies.** Its current file runs without approval by [the eligibility rules](eligibility.md#the-rule) as a child of a flow without approval does: it is `low`, no stricter setting in force covers it, the person neither declined nor withdrew this version, and its root is registered. What the file says of itself is read again at every check, never what the admission recorded. A sub-flow qualifies when its own file does and every step of it that [runs without a person](#effective-risk-and-unattended-runs) names a child that qualifies too or has its own approval in force, at any depth.
- **It is enabled,** by the person and by its file.
- **The flow still fits it.** The flow has no composition error, so every binding still type-checks against the child's new declarations.

No approval stands in for these rules: a child that is `high` now, or needs approval for any other reason, breaks the pin even once it is approved on its own page, until the flow is re-acknowledged or approved again. Anything the runtime can't read or can't decide breaks the pin. Every reader of a pin uses this one definition: the flow's boundary, its review state, its schedules, its unattended verdict, its preview and the re-acknowledgment rules.

A `low` flow never holds a pin the second way. It leaves its approval behind and runs without one ([below](#a-flow-without-approval)).

**A changed child whose pin holds runs without approval.** Its step runs are decided at their boundary as [a flow without approval](#a-flow-without-approval) decides a child that qualifies: with the access its own file names, under its own file's run setting, with no step grant and no pin. They never run under an admission of the child instead, so a step whose child stops qualifying after the flow's boundary is refused. A `high` command below a changed sub-flow runs under that command's own admission or not at all.

### At the flow's boundary

The flow's dispatch transaction captures the flow's source and the source of every child it pins, and checks each pin, in the same transaction that commits the flow's dispatch. When any check fails, nothing of the flow starts.

| Gate | For a flow's run |
|---|---|
| Valid definition | The flow's current source is valid, has no composition error, and exactly one file claims it; each pinned child's current source is valid and exactly one file claims it |
| Integrity | As for any run, with the admission record of each pinned child among the records the run relies on |
| Admission | The flow's current generation admits the flow; and each pin holds ([above](#when-a-pin-holds)). A pin that doesn't hold is `not_approved` with reason `child_changed`. When a changed child runs without approval, here or below a sub-flow the flow pins, the flow's requester must be one that may run commands without approval ([approval.md](approval.md#commands-that-need-no-approval), condition 8); otherwise `not_approved` with reason `client_not_allowed`, naming the child, and the flow needs no review. For an unattended flow run, the flow can also run unattended now ([below](#effective-risk-and-unattended-runs)); otherwise `not_approved` with reason `not_unattended` |
| Enabled | Neither the flow nor any pinned child is disabled, by the person or by its file |
| Caller | As for any run: the principal, the schedule, or for a sub-flow or a detached flow the flow-run caller ([below](#the-flow-run-caller)) |
| Invocation | The flow's own inputs fall inside the flow's own scope, or a confirmation for its run was used |

A child edited on disk after the boundary changes nothing in a running flow: each step runs the bytes this transaction captured. A sub-flow's run is a step run of its parent and a flow's run of its own, and passes both readings: its parent's capture and grant, and its own boundary's capture of its children. The flow's prepared invocation names the pins that match, and its eligibility evidence names every child with its content revision and whether it runs without approval ([invocation.schema.json](invocation.schema.json)), so a change to a child invalidates a pending confirmation of the flow, like any change to an invocation. A flow's run that waits in `queued` captures its children as they are when it passes its boundary. It rests on the flow's approval throughout.

### At each step's boundary

| Gate | For a step run |
|---|---|
| Valid definition | The source the flow's boundary captured for the child, which was checked against its pin there. An edit saved since reaches no step of the running flow |
| Integrity | As for any run, with the flow's admission, which holds the step grant, among the records the run relies on |
| Admission | The child's current generation is the one the flow pinned, unrevoked, and admits the captured source with its profiles and root as for any run. A generation that isn't the pinned one is `not_approved` with reason `child_changed`; every other failure carries the reason it would for a run of the child. For a changed child the flow's boundary found to run without approval, the captured source still qualifies ([above](#when-a-pin-holds)); otherwise `not_approved` with the reason a run of it without approval would carry |
| Enabled | As for any run of the child |
| Caller | The flow-run caller holds ([below](#the-flow-run-caller)) |
| Invocation | The step run's policy, [above](#a-grant-never-exceeds-its-child): its scope covers the bound inputs, or a confirmation for this run and its fingerprint was used. A changed child that runs without approval has its own file's run setting in place of a grant. A step run of an unattended flow run never raises a confirmation: when the scope does not cover it, it is refused with `confirmation_expired`, as a scheduled run is |

A step run's confirmation, when it needs one, is raised in the app like any run's and answered with `decision.confirm_run`. In a flow started by hand the step waits for it; the flow holds no slot meanwhile.

### The flow-run caller

The runtime requests every step run itself, as the flow-run caller. No socket, credential or request member can present it, on either endpoint, in any build that can ship (`AGENTS.md` §4); a principal can only request a flow, and its steps follow.

The caller gate holds for a step run while its flow run is `running`, nothing has stopped it, and the flow's own requester is in force for it. The requester is in force when it would still pass the caller gate ([gates.md](gates.md#what-each-gate-settles)): for a principal, its enrollment is current; for a schedule, its latest enablement record, when there is one, neither pauses it nor names another command, since the approval in force is the enablement of a schedule of the file; for the flow-run caller of a sub-flow or a detached flow, this same rule holds for its parent, except that the requester of a sub-flow a clean-up step names is in force whatever its parent's, since a withdrawn requester leaves that clean-up step to run ([below](#clean-up-steps-after-a-stop)). The gate reads no admission generation, so a new admission generation of a flow above a detached flow is no stop of the detached flow. A requester withdrawn since the flow's boundary is still in force for the flow when every decision that withdrew it since let the flow finish ([below](#a-withdrawn-requester)). For a clean-up step the gate also holds when the only stops are a cancellation and a withdrawn requester ([below](#clean-up-steps-after-a-stop)). The gate's reads happen inside the step's dispatch transaction, so nothing that stops the flow can commit between the check and the dispatch. **A flow is stopped**, and no later step of it dispatches, once any of these commits:

- a cancellation of the flow's run;
- a withdrawn requester: a revocation of the principal that requested the flow, or a pause of the schedule that requested it, unless that decision let the flow finish;
- the flow's deadline ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md));
- a step run settled `interrupted_unknown` at a restart ([dispatch.md](dispatch.md#recovery-from-an-interrupted-dispatch));
- a new admission generation, or a revocation, of the flow or of any child it pins, a changed child that runs without approval included;
- a disable of the flow or of any child it pins.

A step run claimed but not past its boundary when the flow stops is cancelled before dispatch, as the caller gate's failure always is ([gates.md](gates.md#order-and-outcome)). A step run already past its boundary goes on until it ends, unless the stop is a cancellation or the deadline, which stop it as a run is stopped. A poll's run is past its boundary from its first attempt on, so a later attempt the caller gate refuses for a deadline not yet recorded waits instead of being cancelled, and the deadline's commit ends the run `timed_out` ([transactions.md](../storage/transactions.md#stepdispatch)). A withdrawn requester stops no step run already past its boundary.

**Lockdown** stops every flow too, one let finish included: while it lasts the integrity gate refuses every step run ([gates.md](gates.md#failing-closed)), clean-up steps included, and no recovery lets the flow go on: the caller gate holds only while the current chain is the one the flow's dispatch record names, which a recovery replaces ([chain.md](chain.md#recovery)), so approving the flow and its children again starts nothing of it.

#### A withdrawn requester

The decision that withdraws a flow's requester carries the person's choice for the flows the requester started that are running when it commits: `running_flows` on `decision.revoke_client`, and on a `decision.schedule` that pauses the schedule ([decisions.md](decisions.md#decisionrevoke_client)). A flow is running at the decision when its run passed its boundary before the decision committed; the app lists those flows and asks, with `stop` preselected.

- **`stop`**, which an absent member means, stops each of them as [above](#the-flow-run-caller): no later step dispatches, a step run already past its boundary goes on, and the clean-up steps still run ([below](#clean-up-steps-after-a-stop)).
- **`finish`** lets each of them dispatch its steps to the end, as if its requester were still in force. Its sub-flows and detached flows follow it by the rule for their parent, those it starts after the decision included. Every other stop still stops it, and once a person cancels it its clean-up steps run as after any cancellation.
- **Either way the requester starts nothing new.** A run it requested that hadn't passed its boundary when the decision committed, a flow's run included, is cancelled at its boundary by the caller gate, as any withdrawn requester's run is.
- **What is recorded.** A `finish` is recorded in the decision's own record, the `revocation` or the `schedule_enablement` with `enabled` false, as `running_flows` ([record.schema.json](record.schema.json)); a `stop` records no member, so nothing but a recorded `finish` lets a flow go on. Removing a schedule is approving a version of its command's file without its entry, which appends no record of its own, so it withdraws nothing a running flow relies on.
- **Which flows it lets finish.** The caller gate reads the choice from the chain at each step's boundary, after a restart too: a record withdrew a flow's requester since the flow's boundary when it is later in the same chain than the `chain_head` the flow's dispatch record names ([invocation.schema.json](invocation.schema.json)). Each decision about the requester decides again for the flows running then, so a schedule paused with `finish`, resumed and paused again with `stop` stops the flows the first pause let finish.

#### Clean-up steps after a stop

After a cancellation or a withdrawn requester, the flow's clean-up steps still run once the others settle ([flows.md](../format/flows.md#steps)): the person withdrew the requester, not the approval the clean-up steps rest on. `decision.skip_cleanup` stops the flow and skips them in one decision, which the person makes only on the app's [Skip clean-up](../design/core-screens.md#skip-clean-up) page ([decisions.md](decisions.md#decisionskip_cleanup)). After any other stop none runs: past the deadline or an unknown outcome as decision 0017 states, and after a new generation, a revocation or a disable of the flow or a pinned child because the approval a clean-up step would rest on is no longer the one the person gave.

A detached run's caller gate holds when its hand-off was made while its flow run was running and not stopped, and needs nothing of its flow afterwards.

## A flow without approval

A `low` flow needs no approval ([approval.md](approval.md#commands-that-need-no-approval)), whatever its children are: it asks only where one of its steps does. A `high` flow always needs approval. A flow's own condition 7 reads its own `risk`, never a child's: a `high` child is decided at its step.

Such a run rests on no approval of the flow, pins nothing and holds no step grant.

- **When it applies.** A new or edited flow can qualify under [the eligibility rules](eligibility.md#schedules-buttons-and-flows), including a scheduled flow. An admitted flow whose pins hold runs under its approval. When a pin no longer matches, a `low` flow leaves that approval behind and its next request qualifies on its own, so a changed child never sends it to review. A flow that needs approval keeps it while every pin [holds](#when-a-pin-holds), and otherwise goes back to review. Never move a queued or running flow from one basis to the other.
- **The flow's boundary.** Every gate of [above](#at-the-flows-boundary) holds as written, except the admission gate, which holds without an admission while the flow’s root is registered and every eligibility check holds. It captures the current source of every child the flow names, checked as the valid-definition gate checks each, and pins none. Its prepared invocation has a null generation, null basis `admission` and `policy`, and empty `children` in both the invocation and its basis ([invocation.schema.json](invocation.schema.json)), and its run policy is the one [policies.json](policies.json)'s `run_settings` gives the flow file's run setting, so a `touch_id` flow asks for Touch ID before it starts, as a command without approval does.
- **A missing approval is found before anything runs.** When a step that [runs without a person](#effective-risk-and-unattended-runs) names a child that needs approval and has none in force, the flow's admission gate refuses the run with that child's `not_approved` reason, and the message names the child. The child waits for its own approval in the app, and the flow never does. A step with `wait`, `offer` or `skip` is checked when it is reached, since its child may never run.
- **Each step’s boundary.** Decide the step for its child, with the captured source, the actual inputs and the original caller, while the registration, content, script and authority still match. The caller's button is read for the flow alone, since the child is not what the button names.
  - **The child qualifies without approval.** The step runs without approval, with [the access the child's file names](eligibility.md#what-a-run-without-approval-gets), even when the child also has an admission. Its run policy is the one `run_settings` gives the child's run setting.
  - **The child needs approval.** The step runs under the child's own current admission, which must admit the captured source, with that admission's run policy and scope, as an ordinary request for the child would. Its prepared invocation names the child's admission and no flow admission. A `touch_id` child asks for Touch ID on that run. With no such admission the step is refused with `not_approved`, so its step fails.
- **It widens nothing.** The flow supplies inputs a client could have supplied, to a child the person approved for any input its file accepts. It grants no secret, profile or scope and skips no confirmation.
- **A sub-flow** applies the same rules recursively. Do not replace the original requester with a less restricted principal. Neither the button conditions nor condition 8 is read again for it.
- **Offers and hand-offs.** A `low` flow can make offers and detach runs. An offer or a hand-off records the child's content revision where an approved flow records the pinned generation, with a null generation. Taking the offer is an ordinary request for the child, decided by the child's own rules then. The offer ends when the child's file is there and no longer has that revision; a missing file is no other revision ([offers](#offers)). A detached run is decided at its own boundary with the flow's original requester.
- **Running unattended.** The verdict of [below](#effective-risk-and-unattended-runs) holds when every step that runs without a person names an `automatic` child that either qualifies without approval or has a current admission covering any inputs, and its other rows hold as written. There is no pin to check.
- **Its stops.** A changed authority invalidates dependent work. A disabled child cannot launch. A fresh admission of the flow cannot convert one in flight. Keep the [flow-run caller](#the-flow-run-caller) and cancellation rules.
- **What is recorded.** Its run records `admission` null, and so does each step run without approval, while a step under its child's approval records that admission ([operations.md](../protocol/operations.md#runstatus)). An `automatic` run without approval has `scope_kind` `any_valid`. A `low` flow is reported with `needs_approval` false, and each child reports its own ([operations.md](../protocol/operations.md#approval-and-provenance)).

### The person declined it

A version the person declined never runs without approval ([approval.md](approval.md#commands-that-need-no-approval)). That holds for the flow's own file and for every child's: a rejection note on the current revision of a child a step runs without a person refuses the flow at its boundary, and one on the revision a step run would run refuses that step run with `not_approved` and the reason `rejected`.

## Conflicts and `exclusive`

- **A step queues behind a conflicting run.** The conflict check refuses a run with `already_running` while another run of its command is ahead of it ([gates.json](gates.json)). A step run instead waits in `queued` behind every such run outside its own flow run, and dispatches once none is ahead of it. Runs of the same command inside one flow run, such as a fan-out's items, don't conflict with each other; the step's `max_parallel` bounds them.
- **A flow that allows several runs.** While the person allows a flow several runs ([decisions.md](decisions.md#decisioncommand_settings)), a step run inside one run of it doesn't wait for a run of the same command inside another run of it, at any depth of sub-flows on either side, and neither does a sub-flow's own run ([decision 0071](../decisions/0071-let-the-runs-a-person-allows-side-by-side-run.md)). It still waits for every other run of its command: one requested on its own, one inside another flow, and one inside a detached run, which is a run of its own and sits inside no flow run. The step's boundary reads the setting in force then. The running limit, the queue limit and `exclusive` names hold as for any run.
- **A detached run** waits the same way, and its step's `max_live` bounds how many of its hand-offs are live at once.
- **`exclusive` names hold for every run**, from every surface. A run whose command declares a name waits in `queued` while another run whose command declares the same name is past its boundary, or is waiting and was recorded before it, a run of its own command included. Inside a flow too: two steps whose children share a name never run at once, and neither do two runs of one such child, a fan-out's items included.
- **The queue limit still applies.** A step run that finds the queue full is refused with `queue_full`, and its step fails.
- **Slots.** A flow's own run takes no place in the running limit, and neither does a service's run, a waiting step, a poll between attempts or an offer; every other step run takes one while it is past its boundary, as any run does (`ARCHITECTURE.md` §5.6). A service's run never waits for a place either, so the services of a fan-out scope's live items, however many, leave the places to their scopes' work steps, which wait for them as any step run does. A service still meets every gate at its boundary, and `runtime.status` counts its run in `serving`, apart from the runs that take a place ([operations.md](../protocol/operations.md#runtimestatus)).

## Child revisions

This section governs a flow that needs approval. A `low` flow is never sent back to review for a child ([above](#a-flow-without-approval)).

An edit to a child that needs no approval, before and after it, changes nothing for the flows that pin it: their pins still hold ([above](#when-a-pin-holds)), so they stay approved, their schedules stay on, and their next run runs the edited file.

Any other change to a child sends every flow that pins it back to review: [policies.json](policies.json)'s `child_definition_changed`. That is a new admission generation or a revocation of the one a flow pins, and a change to the child's file its admission doesn't admit, while the child needs approval as it is now, or is declined, disabled, missing or invalid. A flow is back to review while any pin its approval records doesn't hold ([above](#at-the-flows-boundary)): its review state is `needs_review` ([operations.md](../protocol/operations.md#review-state)), so the app puts its page in front of the person as it does a changed command's, and its admission gate refuses its runs with `not_approved` and reason `child_changed` until a person approves the flow again or re-acknowledges it; its schedules need review with cause `child_changed`, and each of their occurrences is blocked before the flow's boundary with `needs_review`, so nothing says the flow will run on its schedule and the person sees what the change costs ([schedules.md](../scheduling/schedules.md#flows)). A running flow stops ([above](#the-flow-run-caller)). A flow's own new revision leaves its children as they are.

**Approving the flow again** pins each child as it is then ([decisions.md](decisions.md#approving-a-flow)), at the flow's next generation:

- **A child approved since on its own page** is pinned at its approval in force, as when the flow was first approved.
- **A changed child approved with the flow** whose file still needs no approval is approved with it again, at its next generation, in the same one Touch ID ([above](#children-approved-with-the-flow)), and the page lists it as approved with the flow, as it lists a child approved with it the first time.
- **A child that needs approval of its own** blocks the flow's approval until it is approved on its own page, and that page's tap can re-acknowledge the flow ([below](#re-acknowledging-the-flows)). That holds for a child approved on its own page whose file changed since, which waits on its own page as before, and for a child approved with the flow whose file now needs approval of its own, such as one that now reads a secret, which gets its own page as any changed command that needs approval does. The flow's page names that child as the one it waits for.

### Re-acknowledging the flows

The decision that gives a child a new generation, its approval or a profile acknowledgment, can re-acknowledge flows that pin the child, under one human-presence assertion ([decisions.md](decisions.md#re-acknowledging-flows)). A re-acknowledgment is a new admission of the flow that copies its admission in force, moves the child's pin to the new generation and records the step grants derived again, which condition 3 lets differ from those in force only by an `exact` member for a new parameter the flow doesn't pass, and nothing else: the person approves no other change through it.

It is offered for a flow only when all of these hold, judged between the child as the flow pinned it and the child as it is now approved, and for a flow whose re-acknowledgment moves several pins ([below](#up-through-the-flows-that-pin-a-flow)), for each of them:

1. **The flow is otherwise in force.** Its current generation is unrevoked and admits its file, and every pin the decision doesn't move holds. The settings keep re-acknowledging: `approval.reacknowledge_flows_with_child` in force for the flow, its value on the signed chain or its default true, isn't false ([settings-file.md](../storage/settings-file.md#safety-values-the-file-asks-the-chain-decides)). With it false, at the top level or for the flow, the flow needs its own review, and the refusal names this condition, `flow_needs_review`.
2. **No trust-relevant fact of the child changed**:
   - `risk`, compared by what it means and not by its word, so `destructive` and `high` are the same, `effects` and `exclusive`;
   - the profiles, by name in order, and the secret grants its admission names;
   - the codes of every warning `check` reports for it, counted: the `format` area's advisories and the `environment` area's findings, which carry the agent CLIs it calls, their write modes and the files they read ([checks.md](../environment/checks.md));
   - when either revision is an agent routine ([recipes.md](../environment/recipes.md#agent-routines)), its Run block source. An agent's tool list, permission mode and prompt are words in that source, which the format extracts no facts from ([composition.md](../format/composition.md#what-a-flow-relies-on-from-a-child)), so for an agent routine no edit to it is told apart from one that changes what the agent may do. The Run block counts only for a child that is an agent routine as `check` detects one, and that detection is textual and best effort ([checks.md](../environment/checks.md#what-the-scan-does-not-claim)): a child that calls an agent CLI in a way the scan misses is no agent routine here, and an edit to its Run block, its tool list included, is not trust-relevant.

   A version 1 command declares no `effects`, so its own is the default, `local`. When the store no longer holds the bytes of the revision the flow pinned and the child's executable digest has changed since ([retention.md](../storage/retention.md#limits)), none of these facts can be compared, and the condition fails naming the first, `risk`.
3. **What the flow passes is granted as before.** The flow has no composition error against the new child, so every binding still type-checks, and each step grant derived again from the flow and the new child's declarations ([above](#step-grants)) lies within the child's new policy and keeps the grant in force:
   - the same policy and target;
   - every member of the scope in force, unchanged: an `exact` member at the same string form, a sensitive one at the same commitment, and an `any_valid` member still `any_valid`;
   - no other member, except an `exact` one for each parameter the new child adds and the step leaves unbound, at its declared default.

   A child revision that only adds an optional parameter the flow doesn't pass is therefore carried. One that removes a parameter, changes the default of one a step leaves unbound, or adds a required one needs the flow's own review.
4. **The verdict is unchanged.** The flow's effective risk and unattended verdict, computed again with the new child, equal the ones its admission recorded, reasons included.

Anything else needs the flow's own review, and the refusal names the first condition that fails ([errors.json](errors.json), `reacknowledgment_refused`). A child edited on disk but not approved changes no admission and affects no running flow.

#### Up through the flows that pin a flow

A re-acknowledgment is a new admission generation of the flow, so it sends every flow that pins that flow back to review, as any child's new generation does. The same decision can re-acknowledge those flows too, and the flows that pin them in turn ([decision 0020](../decisions/0020-carry-a-re-acknowledgment-up-to-the-flows-that-pin-a-flow.md)):

- **The same conditions,** judged between the re-acknowledged flow as each flow pinned it and as the decision re-acknowledges it. A re-acknowledged flow keeps its own file, approval and verdict, and the pin it names changes only by its generation.
- **One re-acknowledgment per flow.** A flow that pins several commands the decision gives a new generation, the child or flows it re-acknowledges, is re-acknowledged once, moving each of those pins; condition 1 asks only that its other pins hold.
- **The chain ends.** Composition admits no cycle and no flow deeper than 3 ([composition.md](../format/composition.md#sub-flows)), so every chain of flows pinning flows above a child ends.

## Effective risk and unattended runs

Both are facts the engine resolves from author statements and the person's grants; neither is ever shown as a judgment that the flow is safe. The decision window says "its author set these steps to run automatically and you approved them", never that the engine showed them to be low risk or safe (`ARCHITECTURE.md` §4.8).

**A step runs without a person** when it is a call step or a service with no `person`, a detached step included. A step with `wait` or `offer` never runs its child without a person, and a step with `skip` never runs in an unattended flow run ([below](#person-steps)). In a flow started by hand a `skip` step runs under its grant like a step with no `person`, so a person is in front of it only when its grant asks for a confirmation.

**The effective risk** of a flow is the highest, `low` below `high`, of its own `risk` and the effective risk of the child of every step that runs without a person, a command's effective risk being its `risk`. It is recorded with the flow's admission and shown, and a change to it is a change of the verdict ([below](#re-acknowledging-the-flows)); it sets no floor under any policy, and scheduling refuses nothing for it ([schedules.md](../scheduling/schedules.md#flows)). Composition puts a `person` in front of every `high` child whose run setting is `touch_id`, and every one its file marks `confirm` ([composition.md](../format/composition.md#people)), so a `high` child that runs without a person says `run: automatic`, and the effective risk then names its `risk`. Skip steps are left out: a `skip` step runs only in a flow started by hand, and its grant is derived from its child, so a `touch_id` child under it still raises its confirmation.

**A flow can run unattended** when every step that runs without a person has an `allow_scoped` grant that lies within the child's policy in force, or a changed child that runs without approval ([above](#when-a-pin-holds)) and whose file says `run: automatic`; no child of such a step declares a `sensitive` parameter; every sub-flow such a step names can run unattended itself; the flow has no step with `person: wait`; and every pin holds. Every child such a step names then runs `automatic`, whatever `risk` its author declared. The verdict lists every reason it fails, in written order of the steps, each naming its step ([record.schema.json](record.schema.json), `unattended_reason`):

| Reason | The step |
|---|---|
| `step_grant` | Runs without a person, and its grant is not `allow_scoped` or doesn't lie within the child's policy in force, or its changed child runs without approval and asks for Touch ID |
| `sensitive_parameter` | Runs without a person, and its child declares a `sensitive` parameter |
| `sub_flow` | Runs without a person, and names a sub-flow that can't run unattended |
| `waiting_step` | Has `person: wait` |
| `child_changed` | Names a child whose pin no longer holds |

The engine computes the verdict when the flow is approved, when its schedule is enabled, and at the boundary of every unattended flow run, where a verdict that fails refuses the run with `not_approved` and reason `not_unattended`. What an unattended flow run may and may not do is `ARCHITECTURE.md` §4.9's; each part of it follows from the rules here and the gates above.

## Person steps

`person` puts a person in front of a step's child ([flows.md](../format/flows.md#people-and-hand-offs)). What each value does when the step would start, its condition holding and its inputs available:

| `person` | In a flow started by hand | In an unattended flow run |
|---|---|---|
| None | The step runs under its grant, raising a confirmation when its policy needs one | The step runs under its grant, which the verdict requires to be `allow_scoped` |
| `wait` | The step parks until the person opens it, skips it, or its wait ends | Never: a flow with a waiting step can't run unattended |
| `offer` | The step makes an offer and settles | The same |
| `skip` | The step runs under its grant, raising a confirmation when its policy needs one | The step settles as skipped, offering nothing |

A step that offers, or is skipped, has no outputs, so a step that reads them doesn't run ([flows.md](../format/flows.md#when-an-input-isnt-available)); a step that only follows it does.

### Waiting steps

- **Parked.** A waiting step parks with no run, no preparation and no confirmation, through the instant `wait_seconds` after it parks, measured on the flow's clock ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)). The park survives a restart and sleep. It ends sooner when the flow reaches its deadline or stops. While it is parked the flow's run is live, so the flow holds its own command's place against a second run of it.
- **Opened.** When the person opens it in the app ([decisions.md](decisions.md#decisionanswer_wait)), the runtime requests the step's run as the flow-run caller, prepares it and raises an ordinary confirmation, whatever the step run's policy, which the person answers with `decision.confirm_run`. Opening and confirming are the person's act; the confirmation carries presence only when the step run's setting in force is `touch_id`, since an answer within the step's grant can't widen what the child's approval covers. A confirmation that expires or is invalidated, or that a restart ends, parks the step on the person again within its original lifetime. A declined confirmation ends the run `rejected`, and the step fails like any step whose run did not succeed.
- **Skipped.** When the person skips it, or its lifetime passes, the step settles as skipped.

### Offers

- **What an offer holds.** The flow run and the step, with its fan-out item; the child and the generation the flow pinned, or for a child that runs without approval, in a flow without approval or [changed](#when-a-pin-holds) in one with it, the child's captured content revision; the bound inputs, each sensitive one as a commitment and never as a value ([dispatch.md](dispatch.md#sensitive-values)); why it needs the person; and when it was made. A step with `person: offer` makes one when it would start, a detached one once its key isn't held ([operations.md](../protocol/operations.md#detached-runs)), and a detached hand-off over its `max_live` or `max_per_day` makes one in place of the run, never dropping the item silently.
- **It authorizes nothing.** Nothing is prepared and no slot or place is held. The step that made it settles at once, so a flow whose remaining work is only offers ends, and its offers outlive it ([decision 0018](../decisions/0018-settle-an-offering-step-when-its-offer-is-made.md)).
- **Taking one** is the person's decision in the app ([decisions.md](decisions.md#decisiontake_offer)): an ordinary run request of the child by the app principal, with the offer's inputs and each sensitive value entered again, a fresh preparation, and a confirmation, with Touch ID, when the child's own run setting in force is `touch_id`. It is not a step run: it passes every gate as the child's own run, under the child's own admission, never under the flow's pin or step grant, so a `low` child runs under its own policy. An offer is taken once. While another run of the child is active and the child doesn't allow several, taking it is refused with `already_running`, with nothing requested and the offer still open.
- **When it ends.** An offer is open until it is taken, the person dismisses it, the instant its lifetime after it was made passes on the flow's clock, or its child changes: the child's current generation is no longer the one the flow pinned, that generation is revoked, for an offer that holds a content revision the child's file has another, or the child is archived, which ends its offers whether or not it was ever approved. Restoring the child brings none back. Its lifetime is the one the step that made it declares ([flows.md](../format/flows.md#people-and-hand-offs)), which the flow's approval covers as it covers the rest of the block. It survives a restart, sleep and the end of its flow, its deadline included, because nothing about it is prepared.
- **While a file is gone.** An open offer waits for the person only while the file of its child and the file of the flow that made it are both there. While either is missing or unavailable, the offer stays open but waits for nobody: `offer.list` leaves it out ([operations.md](../protocol/operations.md#offerlist)), it raises no notification and counts under no attention item, and taking it is refused with `command_unavailable`, with nothing requested and the offer not taken. When the files are back before it ends, it waits again as it did. A missing file never ends an offer, since a folder may be offline for a moment, and never keeps one open: its lifetime goes on, and the child's changes end it as they do any other. Archiving the flow takes its file away, so its offers wait for nobody until it is restored.

## Human decisions

Each of these reaches the runtime only on the approval channel ([decisions.md](decisions.md#flows)), and nothing on the protocol endpoint, the command-line tool, the MCP adapter or a shim can make one (`ARCHITECTURE.md` §4.5):

- approving a flow with the step grants derived from its children, and the children that need no approval with it;
- re-acknowledging flows with a child's new generation, and the flows that pin them;
- pausing or resuming a flow's schedule, which its version's approval turns on ([approval.md](approval.md#schedules));
- opening or skipping a waiting step;
- taking an offer, or dismissing one;
- stopping a flow and skipping its clean-up steps, in one decision, on the app's Skip clean-up page;
- letting a withdrawn requester's running flows finish rather than stop.

Which of them need human presence is [presence.md](presence.md)'s, and for approving a flow [decisions.md](decisions.md#approving-a-flow)'s rule 6.

## Outside this document

- The flow block's grammar, composition checks and digest: the `format` area.
- A flow's outcome composed from its steps', what a skipped or offered step records, outputs in result files, how a taken offer relates to its flow's run, readiness, leases and the shared scratch folder: the `results` and `environment` areas.
- When a flow's schedule can be enabled, and its reasons for refusing: the `scheduling` area, reading the effective risk and the unattended verdict above.
- Run parentage and the requester a step run records, the offer a run was taken from, the reads that list a flow's steps, graph, dependents, open offers and parked waiting steps, step cancellation, deduplication and caps of detached runs, a flow's preview, the names of the reasons a step settles with, and the first of the stops above that a flow's run reports: the `protocol` area ([operations.md](../protocol/operations.md#flows)).
- The rows that hold step instances and attempts, captured flow and child sources, offers, parked waiting steps, deduplication keys and daily counts, the transactions that write them and the coordinator's crash points: the `storage` area ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)).
