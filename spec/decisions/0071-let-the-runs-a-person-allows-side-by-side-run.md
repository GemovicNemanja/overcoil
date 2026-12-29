# 0071 — Let the runs a person allows side by side run

**Status:** Proposed
**Date:** 2026-12-28
**Supersedes:** —
**Superseded by:** —

## Context

A command runs one at a time unless the person allows it several ([decisions.md](../policy/decisions.md#decisioncommand_settings)). Two rules made that setting less than it says.

**An offer was spent on a run that couldn't start.** Taking an offer marked it taken whatever a gate decided. A person who took eight offers of one flow, whose runs last up to a day, got one run and seven refused with `already_running`, and the seven offers were gone. Nothing about those offers was wrong; they only came too early.

**A flow allowed several runs still ran one after the other inside.** A step run waited behind every run of its command outside its own flow run ([flows.md](../policy/flows.md#conflicts-and-exclusive)). Two runs of one flow run the same commands, so the second waits at its first step for as long as the first holds that command. A flow whose service lasts its whole run holds it to its end.

## Decision

**Taking an offer behind a run of its command requests nothing.** When every gate passes and only the conflict check refuses, no run is recorded, the offer stays open, and the answer is `already_running` with the active run. The request's own transaction decides it, so two takes at once can't both pass. Any other refusal still takes the offer: it says something about the command that a later take of the same offer would meet again.

**A flow's setting reaches the steps inside its runs.** While a flow allows several runs, a step run inside one of its runs doesn't wait for a run of the same command inside another, at any depth of sub-flows. The person who lets a flow run beside itself has let its steps do so. The setting is read at the step's boundary, so turning it off holds the steps not yet dispatched.

**Everything else still waits.** A run of the command requested on its own, inside another flow or handed off by a detached step is not inside another run of the flow. Neither the running limit nor the queue limit changes, and an `exclusive` name holds between two runs of one flow as between any two runs. That name is how a command says it can't run beside itself, whoever asks.

**The person decides it, in the app.** The Commands window has a button for it, and an offer refused this way offers to turn it on and take the offer again. No client, file or setting turns it on.

## Alternatives

- **Queue the taken offer behind the active run.** The person would see a run waiting for up to a day, and it would hold a place in the queue. An offer that stays open waits as long and says so where the person looks.
- **Allow the step commands several runs instead.** The person would have to turn it on for every command a flow uses, and each could then run beside itself from everywhere.
- **Let a taken offer always run beside the others.** One run at a time is the default because most commands assume it. Only the person knows this one doesn't.

## Consequences

- A flow whose steps share a file, a port or a branch between runs has to name it in `exclusive` before the person allows it several runs. Overcoil doesn't check that, and the app claims nothing about it.
- A detached step's `max_live` and `max_per_day` count the runs the step handed off. A run taken from an offer the step made is no step run, so neither counts it.
- Protocol operations, error codes, records and the store's tables stay as they are.
