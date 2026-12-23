# 0067 — Start the switch for agents' low-risk runs on

**Status:** Proposed
**Date:** 2026-12-22
**Supersedes:** 0030 in part: that the switch is off until the person turns it on, and that connecting in the Connections window grants nothing
**Superseded by:** —

## Context

[Decision 0030](0030-let-agents-run-without-approval-only-when-the-person-allows-it.md) lets an
agent host start runs without approval only with the person's grant of `runs.without_approval`. It
put a switch where the person connects the host and started it off, because an agent whose own shell
is sandboxed could otherwise write a command and have Overcoil run it outside that sandbox. Connect
in the Connections window had no switch, so a host connected there was allowed afterwards, with
another Touch ID.

[Decision 0062](0062-check-eligibility-at-dispatch.md) then decided that a low-risk command never
asks. Without the grant, Claude Code or Codex can write such a command and Overcoil refuses to run
it for them unless the person approved it. So a person who passes over the switch gets back the
approvals 0062 removed. The same decision also widened the grant: a low-risk run now gets the saved
secrets and profiles its file names, and Overcoil's Full Disk Access when its file names a protected
folder.

The alternatives:

- **Keep the switch off.** The sandbox holds unless the person says otherwise, and most people meet
  a refusal for work the product says never asks.
- **Start it on in setup alone,** where the person picks the tool, and leave it off where an agent
  asks to connect on its own. The same agent would then start with different access by the way it
  was connected, and the refusals would come back for everyone who connects one later.
- **Drop the grant** and let every agent host start low-risk runs. This leaves nothing to withdraw
  for one agent, and gives every connected agent the wider access with no decision by the person.
- **Show the switch, on, everywhere an agent host is connected.** The person sees it, with what it
  allows, before the Touch ID that grants it.

## Decision

**The switch is shown and starts on everywhere an agent host is connected.** The owner decided this
on 22 December 2026, with the risk stated. "Let agents run low-risk commands" is in setup and on the
decision window's Connect page, where an agent asks to connect itself, and the Connections window
shows the same switch, with the agent's name in its title, under each agent not connected. It says that the commands can use saved secrets and protected folders and run
outside the agent's own sandbox. The person can turn it off before connecting, and setup's review
repeats the choice.

**It covers what that connection makes, and nothing else.** Setup's covers the agent hosts connected
there. The other two cover the one agent being connected. With the switch off, the agent connects
without the grant.

**The grant itself doesn't change.** It is still one signed `capability_grant` for each agent host,
made under the Touch ID of the decision that connects it, and the runtime still refuses an agent
host that holds none. That Touch ID is always asked for, whatever the settings file says about
connecting ([presence.md](../policy/presence.md#what-the-settings-file-changes)). The runtime applies
no default: the switch and its first position are the app's, and the decision names the grant. The
person withdraws it or gives it later in the Connections window.

**Nothing is granted silently.** An agent host connected already keeps the grant it has or lacks. No
update, and no opening of setup or the Connections window, adds one.

## Consequences

- **A person who connects an agent and changes nothing gets no approvals for low-risk work** from
  it, however they connect it.
- **An agent kept in its own sandbox can act outside it.** It can write a command it marks low risk
  and run it through Overcoil at once, with the person's files, the network, any saved secret or
  profile it names and, by naming a protected folder, everything Overcoil's Full Disk Access
  reaches. This is the escape 0030 closed by default. The person now closes it by turning the switch
  off, and the words beside the switch are what tells them.
- **A program that asks to connect gets this access unless the person turns it off.** The Connect
  page's pairing code and its Touch ID are what stand between such a request and the grant.
- **Connecting an agent host with the switch on asks for Touch ID** even when the settings file asks
  for none to connect a client or add a folder.
- **Agent hosts connected before keep being refused** if they hold no grant, until the person allows
  them.
- **Spec changes in the same pull request:** `ARCHITECTURE.md` §4.1, §4.7 and its delivery plan;
  `spec/policy/approval.md`, `eligibility.md` and `decisions.md`; `spec/protocol/principals.md`; and
  `spec/design/core-screens.md` and `flows.md`.
