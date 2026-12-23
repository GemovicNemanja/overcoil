# 0062 — Check eligibility at dispatch

**Status:** Proposed
**Date:** 2026-12-22
**Supersedes:** 0024 and 0027 in part, mandatory approval for every schedule and button, and for a secret, a profile or a protected location in low-risk work, and the three risk labels. 0025 in part, that a run without approval always starts disclaimed. 0036 in part, mandatory approval for every timing edit.
**Superseded by:** —

## Context

Approval was asked for by what a command touches: a saved secret, a profile, a protected folder, a schedule or a button. Useful commands touch one of these almost always, and every edit to such a command asked again. An agent refining four real routines produced dozens of Touch ID prompts, nearly all for work whose author marked it low risk. A person who answers that many prompts stops reading them, so the few that guard destructive work lose their value too.

The person decided on 22 December 2026, with the risk stated, that a low-risk command never asks, on creation or on any edit, whatever it uses and however it starts. They also decided that two risk labels are enough, `low` and `high`, that the rule is the default for everyone and shown in setup with why to turn it off, and that an update brings it to existing users quietly.

A person or an agent can write the same command into a registered folder. An edit, a copy and a pull can produce identical bytes. Treating them differently would make authority depend on information outside the command and the signed policy. An embedded signature authenticates the reviewed file but cannot detect an edit to a script the file invokes.

## Decision

Use the same [eligibility rules](../policy/eligibility.md) at every entry and dispatch boundary, with the effective risk as the first question. `low` needs no approval. `high` always does. A reviewer's `high` finding raises the risk, so a false `low` label over it still asks.

**Two labels.** The third, `confirm`, said that an action can't be taken back though it destroys nothing, and all it did was ask for Touch ID on each run. A file can ask for that itself with `run: touch_id`. So `high` covers everything a person should decide on, and `low` the rest.

Files with the earlier words keep working. `destructive` reads as `high`. `confirm` reads as `low` whose `run` defaults to `touch_id`, so it still asks on each run, and an explicit `run` wins. The canonical form keeps the three words it always had, and a file that writes `high` has `destructive` there ([digests.md](../format/digests.md#the-risk)). So no file that was valid changes its digest, no approval is lost, no file is rewritten, and replacing `destructive` with `high` asks for nothing. Two other ways were rejected: writing `high` as itself would give one meaning two digests and send a changed label back for approval, and mapping the earlier words to new ones in the canonical form would change the digest of every file that uses them. The cost is that the canonical form shows a word people no longer write. It is never shown to them.

The value grows both format versions in place. A runtime that predates it refuses `high` with a diagnostic, so none misreads it as something looser.

**One setting.** `approval.needed_when.access` asks before low-risk work uses a secret, a profile or a protected location. It joins the existing keys because none of them says that: `secret` covers a third of it and `always` far more. It is a safety key like them, so a stricter value applies on save and a looser one takes Touch ID, and it can be set for one folder or client. Setup records a choice to turn the rule off in the same transaction as the folder, ahead of it. Writing the settings file afterwards, as setup does with updates, would leave a moment in which a pulled schedule could run. Left on, nothing is recorded: a default needs no record, and an explicit one would tell setup's users apart from updated ones for no purpose.

**Trusted signers confer nothing here.** Trust in a person's signature existed to let one kind of run start, a scheduled or button run of a `confirm` command. With two labels no such run is left. The person chose that trust separately, so its grants stay and name who signed a version.

**A run gets what its file names.** The runtime injects the named secrets and the current revision of the named profiles itself, so a run using them still starts disclaimed. A file that fixes a protected location starts its run under Overcoil’s responsibility, as an approved run starts. Three other designs were considered:

- Disclaim every run and let macOS ask for the folder. This replaces one prompt with another and hangs a schedule.
- Start every low-risk run under Overcoil’s responsibility. This is simpler and gives Full Disk Access to every command, most of which need none, and it ends the separate privacy identity each command has.
- Grant access to the one folder. macOS has no such grant for Full Disk Access, and an app’s own check of a path confines nothing.

The start is decided by the file alone. An input that names a protected location is refused as before, so access is always readable in the file.

**A flow asks only where a step does.** A low-risk flow holds no authority and pins nothing. Each step is decided for its child. A destructive child runs under its own approval and run setting, as an ordinary request for it does. A step can therefore do nothing such a request couldn’t. Offers and hand-offs record the child’s content revision in place of a pinned generation.

**Script review never leaves work waiting for a click.** A hold exists only while the folder’s active reviewer can end it by itself. An earlier draft held every command calling an unreviewed script until a reviewer was granted, and counted any script on the way, so an ordinary command calling an installed program written as a shell script could wait forever. Without a reviewer the author’s label stands, as it does for the Run block. Scripts are the files in the registered folder. Installed programs are outside the review.

**Detection is evidence, not a pattern match.** A text scan for deletions would flag commands that remove their own temporary key file or a rebuildable cache, which are low risk, and would miss the same deletion written another way. The advisory stays visible and decides nothing.

Keep grants, withdrawals and completed script reviews on the authenticated policy chain. A grant binds the actual signing key across this Mac’s registered folders or one reviewer to one registration. The first is public verification material. The latter permits sending the minimum script source to an agent that may use a provider and quota. Only the app can confer either authority. An independently authorized command performs review. It runs no submitted code. The runtime checks identity, holds dependent work and accepts only a current reply. It performs no inference.

**State outside files.** Grants and withdrawals are authoritative trust decisions. A completed classification is authoritative evidence of a review of exact inputs, which a file writer must not be able to supply. Each is protected against change and rollback by the chain and head. Missing or invalid evidence never enables a run that needs approval. Replacing the chain drops those decisions. Review inputs in transit, pending work and retry timers are disposable in-memory data. Recompute from current files and grants after loss, without replaying a launch. Existing schedule bookkeeping retains each eligibility start and cursor. Losing either suppresses catch-up from before a fresh observed boundary. As for other scheduler state, tampering outside signed decisions is within the same-user limit of `ARCHITECTURE.md` §4.1. No cursor or review cache grants authority.

**Compatibility.** Extend the closed sets used only by the paired runtime, native backend and store together. Historical records and prepared invocations with no new evidence retain their exact canonical form. A reader missing a record kind or required basis must fail closed. The optional command report uses the bundled protocol’s version and the same additive output rule as other command metadata. A client cannot send it back as evidence. Preserve the existing settings until the new catalogue, upgrade and enforcement can switch together. The settings catalogue changes version for the new defaults. `approval.needed_when.risk_confirm` retires. A value of true in force still asks for approval of files that write `confirm`.

## Consequences

An ordinary command runs as soon as it is written, and stays running through every edit. Approval prompts are left for high-risk work. A `confirm` command that uses a secret, a profile or a protected location, or that says `run: automatic` on a schedule or button, no longer needs approval of its version.

The author’s label now carries the weight. A command wrongly marked `low` can use any saved secret and, by naming a protected folder, read or change anything the person’s Full Disk Access grant to Overcoil covers, with nobody asked. Any program that can write into a registered folder can write such a command with a schedule, and so can a pull from a shared repository. An agent the person allowed to run without approval can start one at once. Overcoil detects the false label only from a reviewer’s classification of a separate script. This gives up, for low-risk work, the earlier goal that access to the person’s files alone never reaches Overcoil’s secrets, Full Disk Access or unattended execution. What remains of it is the person’s own choice of folders, clients, saved secrets, macOS grants and stricter settings.

A client’s existing grant of `runs.without_approval` covers the wider rule. The words it was given under say such commands use nothing Overcoil adds, so those words change with enforcement.

A person who wants to be asked turns the one setting on, in setup or in the settings file, for everything or for one folder or client. It covers access and not every run: a low-risk command that uses no secret, profile or protected location still runs without asking, so whoever can write to the folder can still run such code as the person, on a schedule too. `approval.needed_when.always` asks for that as well.

People who already use Overcoil get a looser default without being asked, and learn of it from the release's notes.

With a reviewer, a changed script can delay affected runs while the reviewer is unreachable. Review can consume quota and expose source to a provider after an explicit grant.
