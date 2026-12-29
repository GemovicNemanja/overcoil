# Trust, authorization and dispatch

This area specifies what has to be true before Overcoil runs anything, and how the runtime records the decisions that make it true. It formalizes `ARCHITECTURE.md` §4.2 to §4.7 and §4.9, with the parts of §4.8, §5.2, §5.5, §5.6 and §8.4 that authorization governs.

Two rules hold over everything below.

- **Fail closed.** A fact the runtime cannot establish is a fact that blocks dispatch. There is no cached definition, no default grant, no plaintext secret and no prompt on a dispatch path.
- **Human decisions reach the runtime only through the approval channel.** The transport requirements are the `protocol` area's ([transport.md](../protocol/transport.md#approval-channel)); what a decision contains and what it needs is this area's.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Policy record | 1 | The `policy_record` member of every record ([chain.md](chain.md#record-shape)) |
| Prepared invocation canonical form | 1 | The `canonicalization` member of the canonical form ([dispatch.md](dispatch.md#invocation-fingerprint)) |
| Human-presence assertion | 1 | The `presence_assertion` member of the assertion ([presence.md](presence.md#the-assertion)) |

No earlier versions exist. [Decision 0062](../decisions/0062-check-eligibility-at-dispatch.md) extends the paired readers with eligibility records and invocation evidence.
A flow's admission member, the mixed scope, the `running_flows` member of a revocation and a schedule enablement, and the `file_move` kind joined policy record version 1, and a flow's prepared invocation canonical form version 1, for the reason decision 0016 gives for its own additions: every reader of either ships in the one bundle with the runtime that writes it, so no conforming reader of the earlier revision is left to meet them, and no invocation or record written before them changes a byte.


[Decision 0064](../decisions/0064-register-output-folders-for-result-links.md) extends version 1 with a signed output registration, its revocation subject and the corresponding app decisions. These are bundled readers and writers. Existing records keep their exact encoding. Outside readers must refuse unknown decisions and records rather than infer authority. Activate writers together with the [store migration](../storage/migrations.md#output-folders) that older readers refuse.

## Contract

The documents state behavior:

| Document | States |
|---|---|
| [approval.md](approval.md) | The run setting as the gates read it, what one tap approves, the commands that need no approval and how their runs start, saved secrets, every decision that takes Touch ID, and how admissions recorded under the run policies read. Where another document here states a rule it changes, it decides |
| [eligibility.md](eligibility.md) | The rule, the setting and setup, what a run gets, script review and rechecks |
| [fix-handoff.md](fix-handoff.md) | "Fix with" on a failed run: the agents it can hand a run to, what it hands over, what it starts and what it never does |
| [gates.md](gates.md) | The gates, their order, what each one establishes, what blocks dispatch and what a keychain read may not do |
| [admission.md](admission.md) | Admission generations, the three run policies admissions record, what a scope covers, when a scope stops applying, and what needs a new approval |
| [dispatch.md](dispatch.md) | The prepared invocation, the invocation fingerprint, confirmations, the dispatch transaction and recovery from an interrupted dispatch |
| [chain.md](chain.md) | The signed policy chain: signing input, append-only rule, the keychain head, lockdown and recovery |
| [presence.md](presence.md) | Which decisions need human presence, what the assertion carries and how the runtime checks one |
| [decisions.md](decisions.md) | The human-decision operations the approval endpoint serves, what each one appends, and the rules their shapes can't hold; the pending-run and pending-enrollment reads and the forecast of an approval, enrollment and revocation, disabling, revoking, archiving and restoring a command, and when a confirmation ends without an answer |
| [flows.md](flows.md) | What a flow's approval binds, step grants and the mixed scope, how the gates read for a flow and its steps, the flow-run caller, conflicts and `exclusive`, child revisions and re-acknowledgment, effective risk and unattended runs, waiting steps and offers |

The schemas and the registries are the single source for every shape and every mapping. The documents link to them and never restate them.

| File | Defines |
|---|---|
| [record.schema.json](record.schema.json) | The policy record and every payload kind |
| [invocation.schema.json](invocation.schema.json) | The prepared invocation canonical form, the scope, the confirmation and the dispatch record |
| [presence.schema.json](presence.schema.json) | The presence challenge and the presence assertion |
| [decisions.schema.json](decisions.schema.json) | The parameters and result of every operation only the approval endpoint serves |
| [gates.json](gates.json) | Every gate in evaluation order, with the fact it establishes and the error codes it can produce |
| [records.json](records.json) | Every payload kind, with its presence requirement and what it supersedes |
| [policies.json](policies.json) | The policy and scope a new admission records for each run setting, the run setting each recorded policy and scope runs as, the policy a proposal verification proposes for each `risk`, and what forces a new admission generation, a changed child of a flow included |
| [errors.json](errors.json) | The error codes this area owns: the ones a human decision on the approval endpoint can return |
| [guidance/approval.md](guidance/approval.md) | The MCP guidance section on approval, run policies and confirmations ([spec/mcp/guidance.md](../mcp/guidance.md)) |
| [guidance/flow_approval.md](guidance/flow_approval.md) | The MCP guidance section on approving a flow, its step grants, its confirmations and running it unattended ([spec/mcp/guidance.md](../mcp/guidance.md)) |

The schemas use JSON Schema draft 2020-12. Every other error code named here is the `protocol` area's ([errors.json](../protocol/errors.json)), which owns the codes the protocol endpoint and the command-line tool return.

## Outside this area

- Framing, envelopes, capabilities, principals, enrollment mechanics and the code-signature check that guards the approval endpoint: the `protocol` area.
- The command file, the executable digest, the parameter schema digest and the string form of a value: the `format` area.
- The environment baseline, the profile object and profile revisions: the `environment` area.
- Schedule objects, occurrence identity and missed-run policy: the `scheduling` area.
- How records, dispatch decisions and confirmations are persisted, and their transaction boundaries: the `storage` area.
- The keychain mechanism that restricts the chain key to Overcoil's signed executables, and the macOS LocalAuthentication call the app backend makes: platform work recorded in [`spec/decisions/`](../decisions/README.md).

## Fixtures

Each manifest in `fixtures/` holds cases in the form [spec/README.md](../README.md#fixtures) defines. Every input here takes the `json` form, and a manifest that varies one base object gives that base a name and lists each case's `edits` as JSON Pointer assignments. Manifests record their version the way the data does: `chain.json` and `folder-history.json` in `policy_record`, `invocations.json` in `canonicalization`, `presence.json` in `presence_assertion`.

| Manifest | Covers | A test compares |
|---|---|---|
| `gate-cases.json` | A world state per case against the gate order | The first gate that fails and its error code, or that every gate passes. The gate list and its codes are checked against [gates.json](gates.json), not case by case |
| `policy-cases.json` | Changes to a command and its configuration | Whether the change needs a new admission generation, and the refusal until one exists. The risk mapping is checked against [policies.json](policies.json), not case by case |
| `invocations.json` | A prepared invocation and edits to it | The canonical bytes, the fingerprint, and whether the edit changed it |
| `scopes.json` | Bound inputs against a saved scope | Whether the scope covers the invocation, and which inputs the requester must supply again |
| `confirmations.json` | Confirmation lifecycles against a timeline of events | The confirmation's end state and the resulting error code, null when the run ends without one |
| `folder-history.json` | A shared registration binding plus each case’s `transition`, forming a `folder_history` payload of [record.schema.json](record.schema.json), which no release appends | SHA-256 of its canonical payload bytes. The chain cases cover the envelope |
| `chain.json` | Chains built with a fake key, whole and tampered | The signing input bytes, the record hash, the verdict and the lockdown cause |
| `recovery.json` | A crash at each step of a dispatch | The run's recovered state and whether anything may dispatch afterwards |
| `prior-approvals.json` | After a recovery, one command against the replaced chain's records, each marked whether its code verifies under the key in force, the recovery's resolution and key, the current chain, the file and whether it is a flow, the profiles, the examples status and the command's schedules, whose records count toward its rule 2 ([chain.md](chain.md#unchanged-commands-after-a-re-trust)) | The command's prior approval as `command.list` reports it to the app, or null |
| `readmissions.json` | A re-approval of several commands after a re-trust ([decisions.md](decisions.md#re-approving-unchanged-commands-together)), against given prior approvals. The files accept every decision a case sends under `decision.admit`'s own rules, so a case varies only this step's rules. `presence` is `valid` for an assertion bound to the step, or null | Whether the step is accepted; the refusal's code, `reason`, `command_id` and `field`, each null when it has none; and the records appended in order, each by kind with its command or schedule |
| `eligibility.json` | A request, file change or upgrade and its effective restrictions | The basis, script status, how a permitted dispatch starts, a step’s own basis, review or retry |
| `presence.json` | Decisions with and without an assertion, by payload kind and whether its condition holds ([presence.md](presence.md#the-conditions)), and `decision.confirm_run` by the run setting in force, the answer and, for an assertion, whether its challenge names the run ([decisions.md](decisions.md#decisionconfirm_run)) | Whether the decision is accepted, and the refusal. The presence requirement per payload kind is checked against [records.json](records.json), not case by case |
| `step-grants.json` | A child's policy in force, a step grant and a step run's bound inputs, against the `declarations` the manifest names ([flows.md](flows.md#a-grant-never-exceeds-its-child)) | Whether the grant lies within the child's policy and the first rule it fails; the policy and target the step run is under; whether it needs a confirmation; and the policy a call step derives from that child ([flows.md](flows.md#step-grants)) |
| `flow-admissions.json` | `decision.admit` of a flow ([decisions.md](decisions.md#approving-a-flow)) against the children the world names, by risk, generation and policy in force, with its pins and grants, a step with `poll` naming one. `presence` is `valid` for an assertion bound to the decision, or null | Whether the decision is accepted; the refusal's code, `details` and `field`, each null when it has none; and the admissions appended in order |
| `reacknowledgments.json` | A child's new generation, its trust-relevant facts as pinned and as approved, and the flows a decision re-acknowledges with what the runtime derives for each ([flows.md](flows.md#re-acknowledging-the-flows)), each flow naming the generation of the child it pins in `pins_child_at`, null when it pins none, and the flows of the world it pins in `pins_flows`, whose facts as pinned and as re-acknowledged are the same, so its `verdict_with_the_new_child` is computed with every pin the decision moves, where a flow's `step_grants_derived_again` compares the grants derived again with those in force under that section's third condition: `equal`, `add_defaults_of_unpassed_parameters` when they differ only by an `exact` member at its default for each parameter the new child adds and the step leaves unbound, which the condition carries, and `change_what_the_flow_passes` for any other difference, which it refuses. The decision carries a valid presence assertion, which `presence.json` covers | Whether the decision is accepted; the refusal's code and `details`, and its `field` when it has one; and the admissions appended in order. A trust-relevant fact has a case for a frontmatter fact, the `check` findings and an agent routine's Run block; the implementation's own test walks every fact `reacknowledgment_refused` lists in [errors.json](errors.json) |
| `forecasts.json` | `admission.forecast` ([decisions.md](decisions.md#admissionforecast)) against the children the world names, by risk, generation and policy in force, a flow's steps, and the flows `command.dependents` lists for each child and, under the flow's `name`, for each flow it lists, up the chain, with whether each has an approval in force and what the runtime derives for it as `reacknowledgments.json` gives it, its `verdict_with_the_new_child` computed with every pin the decision would move; a case forecasts the flow, or one child alone | The refusal's code, `details` and `field`, each null when it has none, or the whole result: each step's scope, derived grant and the rule it exceeds, the verdict, and the command's re-acknowledgments, each naming the listed flows it pins. The test also checks that each grant carries its step's scope exactly when it is `allow_scoped`, and that the re-acknowledgments hold the flows the world lists with an approval in force, up the chain above the flows that could be re-acknowledged, each once, in the order [decisions.md](decisions.md#admissionforecast) gives |
| `unattended.json` | A flow's own `risk` and its steps: each step's `person`, whether it is detached or names a sub-flow, its grant and whether that lies within the child's policy, whether its child declares a sensitive parameter, and whether its pin holds ([flows.md](flows.md#effective-risk-and-unattended-runs)) | The effective risk and the unattended verdict, every reason in order |
| `flow-gates.json` | A world at a flow's boundary or at a step's ([flows.md](flows.md#gates)), with whether the flow, and each child as its file is now, needs approval | The outcome, `dispatch`, `reject`, `cancel` or `queue`; the gate or boundary check that decided it; and the code and `not_approved` reason, each null when it has none |
| `person-steps.json` | A step's `person`, how its flow run started, its grant's policy, `wait_seconds` and `offer_seconds`, and a timeline of events in seconds after the step would start: `open`, `skip`, `confirm`, `decline`, `confirmation_expired`, `restart`, `deadline`, `flow_ends`, `child_changed`, `child_archived`, `child_file_gone`, `child_file_back`, `flow_file_gone`, `child_runs` (a run of the child requested on its own is active), `child_run_ends`, `allow_several` (the person allows the child several runs), `take`, `dismiss`, and `observe`, which changes nothing ([flows.md](flows.md#person-steps)) | What the step is after the last event, its offer's state, null when it made none, and the code the last event was refused with, or null |
| `flow-recovery.json` | A flow's run and its steps' runs as a restart finds them, a sub-flow step with its own steps' runs in `sub_flow` and a hand-off past its boundary marked `detached`, with how many offers are open ([dispatch.md](dispatch.md#recovery-from-an-interrupted-dispatch)) | The flow's state, each step's run and step afterwards, a sub-flow's steps in the same form, the offers left open, and whether the flow may dispatch again |
| `capability-grants.json` | `decision.grant_capability` and `decision.withdraw_capability` ([decisions.md](decisions.md#capabilities-granted-apart)) against the principals the manifest names, by state and client kind, and by the capabilities their enrollment granted where those aren't the kind's proposed set, with the principal's earlier `capability_grant` and `revocation` records for that capability in `records`. A grant case carries a valid presence assertion, which `presence.json` covers | The refusal's code, `field` and `resource`, each null when it has none, or the payload kind appended |


In `eligibility.json`, start each case with a unique valid low-risk command declaring `run: automatic`, an ordinary executable, a healthy chain and registration, an authorized caller, no admission, no secrets or profile, and default settings. `secret` references a saved slot and `profile` names a stored profile. `protected` is `file` when the file fixes a protected location and `input` when only a bound input names one. `strict` names an `approval.needed_when` key the person set to true, in every folder unless `scope` says otherwise, and `setup` that first-run setup recorded it. `run: default` leaves `run` out of the file. `inline` is what the Run block itself does. Repeat each case for hand-written, agent-written and pulled files, with and without a separate automatic proof where the block permits. No difference in decision. Use fixtures for keys, providers, paths and slots. A `trusted` proof is current personal evidence from an independently trusted teammate. `partial_local` is local evidence without a committed admission. Use the named change after capture for `queued`. A `child` turns the command into a flow with that one step, and the expected `step` is the basis the child is decided on. `approval` says whether a `high` child has its own approval in force, and a child behind `person` runs only when the person opens it. Upgrades start from catalogue version 1. `untouched_twice` repeats the upgrade with no intervening edits.

For `external` cases use a referenced script with a current grant for this folder unless the input says otherwise. `grant` names a fault in that grant. `recovered` is a low-risk classification after an outage. `current` admissions cover declared low risk. Inject the stated interruption or mutation and check the final state before another retry. `send` and `accepted` count provider calls and accepted replies during that event. `latest` retries only current work and `backoff` follows the bounded retry rule. A missing `spawn` permits no launch of the requested command. `spawn` on scheduled work describes the next eligible occurrence. `spawn` is the evidence’s `responsibility`. Check no prompts or new grants on any run without approval.




`chain.json` carries a fake key and, for every record, its signing input as hexadecimal bytes and its record hash, so the construction in [chain.md](chain.md#record-shape) can be reproduced with any HMAC-SHA256 and SHA-256 implementation. `scopes.json` carries the same key and the commitment of each sensitive value it uses. Both keys are fixture keys and protect nothing.
