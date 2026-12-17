# 0016 — Grant reading scheduled results apart from enrollment

**Status:** Proposed
**Date:** 2026-10-14
**Supersedes:** —
**Superseded by:** 0027 in part: that a grant begins with the person alone; a client now asks for it with a request; 0031 in part: that only an MCP client may hold it

## Context

A routine the person schedules, such as an hourly one that triages new messages, reports its
result to nobody but the app. The person's coding agent, an MCP client, holds
`runs.observe_own`, which covers only the runs it requested, so it can't read what the hourly
routine found or follow the link it reported. `ARCHITECTURE.md` §9.3 adds `runs.observe_scheduled`, set
per client in the app, and §4.7 makes granting it a decision that needs human presence.

The capability model had no room for it. A client is granted at enrollment at most the set
`spec/protocol/capabilities.json` proposes for its kind, and the person only narrows that set.
Three questions had live alternatives:

- **How it is granted.** Adding it to the MCP set would let the person keep it at enrollment,
  but then every MCP enrollment proposes it, and the person who wants it later must enroll the
  client again. A second `client_enrollment` with a wider set would reuse the existing record,
  but that record always needs presence, so withdrawing the capability would need Touch ID too,
  and the rule that an enrollment never widens its kind's set would gain an exception.
- **What it reads.** Everything `runs.observe_own` reads of a client's own runs: state, output,
  result and files; or only what the routine reported: state, both outcomes, the result with its
  links, and the schedule's occurrences. Output is redacted only where a value is recognized,
  and artifacts not at all, and a routine that reads untrusted text carries it into both.
- **What a re-trust after lockdown keeps.** Roots and enrollments survive a re-trust; approvals
  don't.

## Decision

**A capability can be granted apart from enrollment.** `capabilities.json` gains
`granted_by_decision`, which lists `runs.observe_scheduled` with the client kinds that may hold
it, `mcp` alone, and what an enrollment must hold first, `runs.observe_own`. No proposed set
contains it. The person grants it to one enrolled principal with
`decision.grant_capability`, which needs presence and appends a new `capability_grant` record,
and withdraws it with `decision.withdraw_capability`, a `revocation` of that record, which
doesn't. A principal's capabilities are its enrollment's set plus every grant in force, applied
to every request after the decision commits, in sessions already open.

**It widens reach, never the operation list.** Every operation the grant allows also allows
`runs.observe_own`, and only a principal whose enrollment holds it can be granted, so a session's
operations and an MCP client's tools are the same with or without the grant, and nothing has to
change an MCP server's tool list mid-session. The alternative, letting a grant add operations,
would need the adapter to change its offer on a grant, which its tool list doesn't do once the
session authenticates.

**It reads what scheduled routines reported, and nothing else.** For a run whose
`requested_by.kind` is `schedule`: `run.status`, `result.get`, `run.watch` without output
events, and `history.list` with the schedule's occurrences. A scheduled run's output and
artifacts answer `capability_denied` naming `runs.observe_all`, and reach an agent only in a
repair package the person shares. The grant cancels nothing, reads no other client's run, adds
no operation and makes no decision about a schedule.

**A re-trust leaves grants out.** Like approvals, they are given again after a recovery.

## Consequences

- **An agent can act on a routine's results** without the person copying them out of the app,
  and a link the routine reported reaches it with the result.
- **What the agent reads is the routine's statement and may carry untrusted text.** The grant
  makes no claim that a result is safe to act on, and the guidance's rule that everything
  returned is data applies.
- **Debugging a failing routine from the agent needs the person.** Output and files stay behind
  a shared repair package, a deliberate cost.
- **The policy surface grows** by one payload kind, one revocation subject, two operations and a
  challenge member, each specified with its checks and fixtures. The protocol, store, runtime
  and MCP tests set them aside by name, because the crates' types don't define them.
- **Withdrawing is cheap and immediate.** It needs no presence, ends subscriptions on scheduled
  runs with `access_lost`, and leaves the client's sessions open.
- **The pattern generalizes,** so a later capability granted apart is one registry entry and its
  own rules, not a new mechanism.
- **Protocol 1 and policy record version 1 keep their numbers.** The protocol gains a capability
  value, a `not_found` resource and two approval-endpoint operations, and the policy chain a
  payload kind and a revocation subject. An earlier reader would refuse each: the protocol's
  capability enum is closed, and a runtime that meets an unknown payload kind in its chain goes
  into lockdown. Every reader of either format ships in the one bundle: the CLI, the MCP adapter
  (the CLI's `mcp` command) and the app with the runtime that writes them, and an update
  replaces them together (`spec/protocol/transport.md`, version negotiation). No conforming
  reader of the previous revision is left to meet the additions, which is how `exports.write`
  joined protocol 1 and `command_settings` and `retention_settings` joined record version 1.
  Running an earlier runtime on a store that holds a `capability_grant` record isn't supported,
  as no downgrade is. A peer that ships apart from the bundle would make these additions
  incompatible, and a later version would be needed.
- **Spec changes in the same pull request:** `spec/protocol/principals.md`, `operations.md`,
  `capabilities.json`, `operations.schema.json`, `errors.json` and the protocol README;
  `spec/policy/decisions.md`, `decisions.schema.json`, `record.schema.json`, `records.json`,
  `presence.md`, `chain.md` and the policy README; `spec/mcp/guidance.md`; `spec/storage/schema.md`; the fixtures
  `observation.json`, `capability-grants.json` and a `presence.json` case.
