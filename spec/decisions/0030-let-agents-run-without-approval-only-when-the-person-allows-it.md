# 0030 — Let agents run without approval only when the person allows it

**Status:** Proposed
**Date:** 2026-12-04
**Supersedes:** 0024 and 0025 in part: that every client starts runs without approval
**Superseded by:** 0067 in part: that the switch is off until the person turns it on, and that connecting in the Connections window grants nothing

## Context

[Decision 0024](0024-run-commands-as-an-engine-with-one-tap-per-change.md) lets a command that uses
nothing Overcoil adds run without approval, and [decision
0025](0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md) starts such a run
disclaimed, so it gets none of Overcoil's Full Disk Access. Both justified it as "no more than the
agent that wrote it could already do in its own session" (`ARCHITECTURE.md` §4.1).

That holds for an agent whose shell is unrestricted. It fails for one whose shell runs in a
sandbox, such as Codex's default `workspace-write` sandbox without network, or Claude Code's
sandbox mode, while its Overcoil tools are allowed, which hosts often remember. Such an agent
writes a command with `proposal_create` and runs it with `run_request`. The run starts outside
its sandbox, with the network and every unprotected file the person can reach. A review of the
defaults on 2026-12-04 found this, and the owner decided it the same day.

The live alternatives:

- **Keep runs without approval for every client** and qualify the claim. Honest, but it leaves
  the escape open for every agent host whose sandbox the person relies on.
- **One Touch ID per command the first time an agent host runs it.** That asks the person about
  commands that use nothing Overcoil adds, the thing decision 0024 removed, and an approval
  would also give the command Overcoil's Full Disk Access, a widening.
- **A per-client switch, off by default.** The person says once, per agent host, whether its
  runs without approval may start, knowing whether that host runs sandboxed.

## Decision

**An agent host starts runs without approval only with the person's grant.** A new capability,
`runs.without_approval`, is granted apart (`spec/protocol/capabilities.json`'s
`granted_by_decision`) to kind `mcp`, requiring `runs.request`. `spec/policy/approval.md` gains
condition 8: the run's requester isn't a principal of kind `mcp` without it in force. The app,
the command-line tool, Raycast and Stream Deck read no grant: the person runs those themselves, and
condition 4 already makes every button need approval.

**Granted with the connection's own Touch ID, off until turned on.** The Connect page gets a
switch, off by default. `decision.enroll_client` gains `grants`, and one presence assertion,
whose fingerprint covers the enrollment and its `capability_grant` together, decides both. A
connected agent host is allowed later in the Connections window with Touch ID
(`decision.grant_capability`), and withdrawing takes none. Making it granted apart, rather than a
member of the kind's set, keeps withdrawal cheap and reuses the grant records, checks and
lockdown rule decision 0016 built.

**No agent asks for it.** The registry's new `requestable` member is false for it, so
`request.create` refuses it and no page asking to run anything is put in front of the person by
an agent. `runs.observe_scheduled` stays requestable.

**The refusal says what to do.** Without the grant, a run every other condition lets through is
refused with `not_approved` and the new reason `client_not_allowed`, read last so another reason
wins. The message names the Connections window and running the command oneself. Nothing offers
the command's one tap for it. `needs_approval` stays the command's own fact, so the decision
window and the Commands window don't change with who asks.

**Connections made before keep working without it.** No record is written for them: an `mcp`
enrollment with no grant reads as not allowed.

## Consequences

- **A sandboxed agent host no longer reaches outside its sandbox through Overcoil** unless the
  person turned that on for it. Approved commands are unaffected.
- **Existing agent hosts lose runs without approval at the update** until the person allows them
  in Connections, and the refusal tells the agent so.
- **A hostile program running as the person is still not stopped** (`ARCHITECTURE.md` §4.1): one that can
  read another client's credential file can request runs as that client. The grant protects
  against an agent host's own sandboxed shell, not against the same user.
- **The registry and the decision grow** by one capability value, the `requestable` member, a
  `grants` member on the enrollment decision and one reason of `not_approved`. Every reader ships
  in the one bundle, as decision 0016 sets out, so protocol 1 and record version 1 keep their
  numbers.
- **Spec changes in the same pull request:** `ARCHITECTURE.md` §4.1, §4.3, §4.5 and §4.7;
  `spec/policy/approval.md`, `flows.md`, `decisions.md`, `decisions.schema.json`, `presence.md`
  and the approval guidance; `spec/protocol/principals.md`, `operations.md`, `capabilities.json`,
  `operations.schema.json`, `errors.json` and the protocol README; `spec/mcp/orientation.md`; and
  `spec/design/core-screens.md`'s capability sentence. The Connect page's switch and the
  Connections window's line are drawn on the canvas and specified with the app's change.
