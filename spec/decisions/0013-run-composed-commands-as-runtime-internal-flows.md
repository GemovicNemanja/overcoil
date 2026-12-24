# 0013 — Run composed commands as runtime-internal flows that pin their children

**Status:** Proposed
**Date:** 2026-10-14
**Supersedes:** —
**Superseded by:** 0018, in part: what a flow does while its offers are open; 0024, in part: which of a flow's steps run without a person; 0033, in part: that every child is approved on its own before the flow; 0070, in part: that every changed child sends its flows back to review

## Context

An Overcoil command is one `argv` or `bash` block, and the format gives it no way to start
another command. The runtime refuses sessions opened from inside a run, best effort
(`spec/protocol/principals.md`, nested runs), and each process stops at 3,600 seconds
(`spec/format/frontmatter.schema.json`, `timeout_seconds`). The routines the owner wants to
run every day need more than that:

- one routine hands each item it finds to another routine, once, and ends;
- a routine fans out over many items, some of them for hours, against a service it starts;
- a routine waits for an outside system, such as a build, without holding a process;
- a routine needs a person for one destructive step, but should run the rest on a schedule;
- an agent reads untrusted text, such as messages or traces, and its output decides what happens
  next.

Every one of these crosses a trust rule: approval of an exact digest, the dispatch boundary,
fail closed on any change, "destructive never runs without a person", and the honest separation
of author statements from engine-resolved facts (`ARCHITECTURE.md` §4). Three shapes were weighed.

- **Runtime call.** A run calls Overcoil to start other commands, through an authenticated
  session path that uses the run's process ancestry as its credential, with a `called_by` scope
  on each callee. Rejected:
  - every process an agent's tools spawn would inherit the right to call the declared callees
    with any inputs, so a prompt injection in untrusted text gets a direct path to choose and
    start commands;
  - control flow lives in Bash, so review can show at best a derived outline, never the order
    and conditions that will run;
  - `called_by` is a standing blank check: any valid inputs, from the parent, at any time;
  - long hand-offs would need a per-process cap of hours, so a stuck agent burns half a day;
  - it changes the most sensitive part of the principals contract.

  Its strength is cheap fan-out written in the script itself.
- **Pure declarative flows, with children pinned in the file.** A flow file names each child
  with the digest it expects, and waiting steps can park any flow. Rejected as the base:
  - every edit to a child needs a repin of every flow file that uses it, each reviewed again;
  - a scheduled flow parked on a person holds its command's run slot for up to a day, so the
    next occurrence is blocked.

  Its typed outputs, `json` parameters, services, polls and graph are taken whole.
- **Declarative flows run by the runtime, with child pins in the admission.** Chosen.

## Decision

**A flow is a third runner.** Format version 2 adds a `flow` Run block: a closed, declarative list
of steps, each naming another approved command or flow by ID, with no expressions, templating or
inline code (`ARCHITECTURE.md` §3.10). The parser stays pure in `format`, which returns the flow's graph
with spans. Version 1 files keep their validation and canonicalization byte for byte.

**Only the runtime starts a flow's steps.** A coordinator in `runtime` dispatches each step as a
child run with a runtime-internal flow-run caller that no socket can obtain. Each child passes every
gate at its own dispatch boundary. No step needs a session, and a process inside a run that
opens one, a flow's step included, is refused, best effort, exactly as
`spec/protocol/principals.md` states it. A process that detaches and clears `OC_RUN_ID` still
escapes that check, and its requests are ordinary requests that pass every gate, under any
principal whose credential it can read.

**The approval pins the children, not the file.** A flow's admission binds its own digest and,
for each child, the child's ID, executable digest and admission generation. Every child must
already be approved on its own, and its profiles, secrets and roots stay in its own admission.
Each step gets a step grant that is never wider than the child's own policy and scope; a flow that
needs more widens the child's approval in the same decision. At the flow's boundary one
transaction captures the flow and every pinned child's source and checks each against its pin;
children execute the captured bytes.

**A changed child sends its flows back to review.** A child's new admission generation fails
Admission for every flow that pins it. The child's approval sheet lists those flows and can
re-acknowledge them in the same decision when nothing that matters for trust changed in the
child, with each flow's recomputed unattended eligibility shown beside the old one.

**Agents supply data; the file chooses commands.** An agent step's output is typed JSON, validated
after redaction and bound into later steps through declared, type-checked bindings. A condition on
it lets the agent choose among branches the person reviewed, and review badges every edge and
condition an agent feeds.

**Unattended runs are an engine-resolved fact.** A flow runs unattended only when every step it
can dispatch without a person declares `risk: low` and has an `allow_scoped` step grant. A
`confirm` or `destructive` step in a scheduled flow is an offer or skipped: an offer authorizes
nothing, and taking it is an ordinary run request in the app. Waiting steps exist only in flows
started by hand, so no scheduled flow parks on a person.

**The coordinator holds no running slot.** Polls and offers hold no process, and a flow parked on
them resumes after a restart; a step that was running settles as `interrupted_unknown` and is
never replayed.

## Consequences

- **Every trust rule holds for composed work.** Approval of exact digests, the gates at each
  child's boundary, fail closed on any change and app-only human decisions apply to each step as
  they do to a single command. The nested-run refusal is unchanged.
- **Review can show the order and conditions that will run,** because they are in the file, not
  in a script. A `bash` command inside a flow is still one opaque step.
- **A fix to a child costs one review, not one per flow.** Re-acknowledgment brings the flows
  back with the child's approval when its trust-relevant facts are unchanged. The price is a new
  kind of decision, and a child whose facts did change sends every flow that uses it to a full
  review.
- **Script-native fan-out is lost.** A flow fans out and hands off through `for_each` and
  detached steps, inside declared bounds, and a script gets no call path of its own beyond the
  ordinary, gated requests any process can make. Composition that a closed vocabulary can't
  express needs a format change.
- **Not every path out of a run is closed.** The flow design removes the standing blank check a
  declared callee would carry, but the nested-run refusal stays best effort: a process that
  detaches and clears `OC_RUN_ID`, such as one a prompt-injected agent step spawns, can still make
  an ordinary request under any principal whose credential it can read, such as the CLI's. That
  request passes every gate, so it can't take a human decision or skip a confirmation, but it is
  not refused.
- **Not everything a flow does is drawn.** Steps share a scratch folder the graph can't show,
  and review names the steps that can read and write it. An agent's output still reaches its
  children as data, and the badge discloses that without reducing it.
- **"Runs unattended" rests on author statements.** The engine checks only that grants and
  policies match the declared `risk`, and says so.
- **The policy and storage surface grows:** composite admissions, step grants, child pins,
  offers, parked flows, step rows and attempt records. Each needs its spec, migration and
  invariants before it is built.
- **`ARCHITECTURE.md` changes in the same pull request:** composition leaves §12 and gains §3.10 and
  §4.9; §4.2, §4.4, §4.5, §5.5, §6, §7 and §13 say how flows meet the gates, restarts, nested
  runs, scheduling and results.
