# 0024 — Run commands as an engine, with one tap per change

**Status:** Proposed
**Date:** 2026-11-24
**Supersedes:** 0010 in part: how a schedule's saved inputs come to run unprompted, and enabling a schedule in a decision apart from its command's approval; 0013 in part: which of a flow's steps run without a person; 0015 in part: the setting that shows the menu bar extra and opens the app at login
**Superseded by:** 0030 in part: that every client starts runs without approval; an agent host needs the person's grant; 0032 in part: that the settings file holds only preferences, and that nothing which widens reach is ever in it; 0033 in part: that a flow naming a child that needs no approval can only be approved once that child is; 0034 in part: that the canvas pages "Engine app" and "Engine app (dark)" are the design deliverable; 0036 in part: that there is no decision of the person's own to edit a schedule; 0052 in part: that `run: automatic` needs `risk: low`, so a destructive command always asks, 0062 in part: that a command using a secret, a profile, a schedule or a button always needs approval, and that `risk` has three labels

## Context

Overcoil was planned as a Mac app with a main window: a library of commands, a review screen per
proposal, a run sheet, schedules, flow screens and a Settings sheet with five tabs. Every new or
changed command waited for a review and a choice among three run policies (`confirm`,
`allow_scoped`, `confirm_target`); the default, `confirm`, asked for a click before every run. A
secret was a slot granted to each command by its own decision. Decision 0010 let the person grant
`allow_scoped` with an `exact` scope over a schedule's saved inputs and turn the schedule on in one
step. Decision 0013 let a flow run unattended only when every step without a person had an
`allow_scoped` step grant. Decision 0015 put the menu bar extra behind a setting in Settings,
General, off by default, which also registered the app as a login item.

Using it day to day, the owner asked on 2026-11-24:

- why a command they asked their agent to write needs a review screen, a policy choice and then a
  click on every run;
- why a person who works through their agent, Raycast or a Stream Deck needs a main window at all;
- why the same token has to be granted to every command that uses it;
- why preferences such as the running cap or "Keep this Mac awake" can't be set by their agent;
- why a schedule lives apart from the command it runs, with a decision of its own;
- whether a command that can do nothing their agent couldn't already do needs approval at all.

Four constraints stay fixed: a human decision reaches the runtime only on the approval channel; no
agent tool, CLI flag or shim approves anything; the signed policy chain fails closed; and Overcoil
never calls anything a sandbox.

## Decision

**What Overcoil is.** Overcoil is the engine that lets a person's agents create and run commands on
their Mac, and lets the person run them from Raycast, a Stream Deck or by asking their agent. The
runtime, scheduler, results, corrections and composed commands are unchanged. Commands stay one
Markdown file each, and the file holds every setting of the command, including how it runs.

**The run setting.** The frontmatter gains `run`: `automatic`, or `touch_id` for Touch ID on every
run.

- A missing `run` means `automatic` when `risk` is `low`, and `touch_id` when `risk` is `confirm`
  or `destructive`. `run: automatic` on a command whose `risk` isn't `low` is a check error
  (`value_not_allowed`), so a destructive command always asks.
- `run` is a behavior field. It enters the executable digest as the canonical member `run_setting`,
  written only when it differs from its default, which happens only for `run: touch_id` with `risk:
  low`. Every file that leaves `run` out, and every file that writes its default, keeps the
  canonical bytes and the digest it has today.
- Both format versions grow in place, under the rule `spec/README.md` gives for an optional member
  and decision 0022 first used: a file that leaves `run` out keeps its digest and, with the
  migration below, every approval it has; a runtime that predates the member refuses a file that
  writes it with `field_unknown` rather than misread it. A new format version would split every
  command file in two for one optional key and send every existing command back to review.

**One tap per change.** A new or changed command is approved with one Touch ID, which approves that
exact version, its run setting, its schedules and every saved secret it uses. It is never asked
about again until its executable digest changes; editing the file sends it back for one tap.

**A changed command runs nothing until its new version is approved.** Every run of it, a scheduled
one included, is refused with `not_approved` until the person approves the new version, and the
version approved before never runs in its place: running older approved bytes while the file says
otherwise would be the fallback to a cached definition that `ARCHITECTURE.md` §8.2 and `ENGINEERING.md` §4
forbid. The decision window's decline action is Decline, which rejects the new version with an
optional note for the agent.

**Schedules live in the command file.** The frontmatter gains `schedule`: one to 16 entries, each
with the members a schedule proposal has (`timing`, `inputs`, `missed`, `overlap`) in the grammar
`spec/scheduling/schedule.schema.json` already gives, so the format adds no grammar of its own.

- `schedule` is a behavior field. It enters the executable digest as the canonical member
  `schedule`, written only when the file has one, with each entry's defaults materialized, so a
  file without a schedule keeps its canonical bytes and its digest, and adding, changing or
  removing a schedule is a changed version. Both format versions grow in place, as for `run`; a
  runtime that predates the member refuses a file that writes it with `field_unknown`.
- The version's one tap turns its schedules on. There is no separate decision to turn a schedule
  on, reconnect it or edit it, and `schedule.propose` retires with its CLI command, its MCP tool
  and the `schedules.propose` capability: an agent adds a schedule by writing the file through the
  proposal operations it already has, so the CLI and MCP keep parity.
- A file with a schedule always needs approval. Approving a version that schedules a `touch_id`
  command is refused with `schedule_refused` and `policy_not_allow_scoped`, and so is one of a flow
  that waits for a person or can't run unattended.
- Pausing and resuming stay app decisions on the approval channel, reached from the menu bar, with
  no Touch ID: pausing narrows reach, and resuming restores only what the version's tap approved.
- The runtime gives each entry a schedule ID by its position, so occurrence identity stays the
  schedule ID, revision and due instant.
- The first start of the new engine writes each command's enabled and paused schedules into its
  file, a managed edit that changes no other byte, and the admission they ran under covers the
  file as written until it changes. A schedule only proposed or under review isn't moved; an
  attention item lists it. `decision.admit`
therefore always needs presence. Re-acknowledging the flows that pin a changed child is part of
the same tap.

**The run policies retire.** The person no longer chooses a policy; the file states the run setting
and the tap approves it. The policy record format stays version 1: a new admission records
`automatic` as `allow_scoped` with an `any_valid` scope and `touch_id` as `confirm`, and the gates
read every admission through this mapping:

| Recorded policy | Runs as |
|---|---|
| `allow_scoped` with `any_valid` | `automatic` |
| `allow_scoped` with `exact` or `mixed` | `automatic` inside its scope, `touch_id` outside it |
| `confirm` | `touch_id` |
| `confirm_target` | `touch_id`, with the target shown on the Touch ID page and nothing typed |

Every existing approval carries over with the run it maps to, until the file changes; the next
approval reads the file's own `run`. A per-run confirmation for `touch_id` carries a presence
assertion, so the click-to-confirm default and the typed target challenge end.

**Commands that need no approval.** A command runs without approval when the engine finds, from the
file and its own records and never from anything a client says, that:

1. its `env` references no secret;
2. it names no profile;
3. its file has no `schedule`;
4. it is on no button: not in the Raycast export manifest, on no Stream Deck key the runtime
   recorded, and the run isn't requested by a `raycast` or `stream_deck` principal;
5. for a flow, every child it names would need no approval by these rules;
6. the run's invocation names no protected location.

Such a run is started with its responsibility disclaimed: the helper spawns it as its own
responsible process, so macOS judges it as the program itself and never as `Overcoil.app`, and
Overcoil's Full Disk Access doesn't reach it. It can then do no more than the agent that wrote it
could already do in its own session. It still passes every other gate, its `run: touch_id` still
asks on every run, and it is never described as contained: it runs with the person's privileges,
it is not sandboxed, and the rule only keeps Overcoil from adding reach. Rule 6 keeps a run from
meeting a dialog nobody can answer, and points the person at approval, which is what grants
Overcoil's access. The moment any condition fails, from then on the command needs approval and is
refused with `not_approved` until it has one. The spawn mechanism and what macOS attributes to a
disclaimed run are settled by a spike before the engine relies on them.

**Saved secrets.** A secret is saved once under a name in the login keychain, as a slot is today,
and any command references it by name from `env`. The command's tap lists the saved secrets it
uses and lets it use them; there is no separate grant decision. The admission still binds the
command ID, the executable digest, each secret's name and the variable it fills, so changing what a
secret is used for is a new version and a new tap. A name nothing is saved under yet is asked for
once in the decision window and saved under that name. Saving, replacing and deleting a secret each
take Touch ID; deleting one revokes no approval, and the commands using it end
`secret_unavailable` until it is saved again. Password managers were offered and not chosen: the
keychain only.

**What takes Touch ID.** Approving a version, its schedules included; saving, replacing or deleting a
secret; connecting an agent host, Raycast or a Stream Deck; adding a command folder; recovering
from a tampered policy store; changing how long run history is kept; and each run of a `touch_id`
command. A flow's offers and waiting steps are answered in the same decision window, and the run
each one starts follows its child's run setting.

**The settings file.** `~/Overcoil/overcoil.yaml`, read by the runtime and edited by the person or
their agent, holds the notifications, keeping the Mac awake, the running cap, showing the menu bar
icon, opening at login and the appearance. A malformed file or member falls back to its default, and nothing that
widens reach is ever in it: folders, secrets, connections and retention stay Touch ID decisions.

**The app.** The menu bar icon (what's running, what needs the person, recent runs, Secrets and the
settings file), one decision window that pages through everything waiting, a result view that a
finished run's notification opens, the Secrets window, and first-run setup. The main window's
Library, Runs, Schedules and Flow screens, the Review screen and the Settings sheet are removed.
The canvas page "Engine app" is the design deliverable, and "Engine app (dark)" holds every app
surface's dark design: the app follows the Mac's light or dark appearance, or the Light or Dark
the person picks from the menu's Appearance switch, saved as the settings file's `appearance`, a
preference with no Touch ID. The Stream Deck keys and the file previews have no dark variant,
since other apps draw them.

**Fix with an agent.** A failed run's result view offers "Fix with" the person's agent, a split
button: its main part hands the run to the default target, and its arrow lists the other installed
targets, "Copy fix prompt" and "Ask me each time". The targets, each offered only when installed,
are Claude Code and Codex in a terminal and the Claude and Codex desktop apps. A terminal target
opens a new window of the person's default terminal, the application macOS opens a shell script
with, which the app asks Launch Services for each time Fix with is used and never caches, so a
default the person changes is picked up at once; setup names it ("Claude Code in iTerm"). The
settings file can name another terminal, and Terminal is the fallback when no handler is found or
the handler can't run a command. The window is already running the agent's program, found on the
`PATH` a login shell gives, in the command's folder with the fix prompt, through a `.command` file
Overcoil writes or `open -na` with arguments, never Apple Events; Warp, which can't be told to run a
command, gets the command copied and Warp opened. Detection only reads, behind a platform interface
that tests fake. A desktop target opens a new session in
the command's folder through the vendor's link (`claude://code/new`, `codex://new`) with the
request typed in and waiting for Send, since the vendors don't let a link send. The repair package,
already redacted, is written to an owner-only file in Overcoil's data folder and the prompt names
only its path, so no output reaches an argument list or a link. Overcoil passes no permission mode
and starts nothing it approves or runs: the session is the person's own, and what the agent
proposes comes back as an ordinary proposal needing its tap. The default agent and kind of target is
`fix_failed_runs.with` in the settings file, picked in setup, and picking another target from the
menu makes it the default. The rules are `spec/policy/fix-handoff.md`.
Linear and Jira hand issues to coding tools the same way: one button for the usual tool, a menu of
the others and a copy fallback; only cloud agents start work on their own.

**Stream Deck.** An Overcoil Stream Deck plugin shows commands as keys and each run's state on its
key, and connects as an enrolled client of a new kind, `stream_deck`, approved with one Touch ID as
Raycast's enrollment is (decisions 0012 and 0023). A command on a key is on a button. The plugin's
process and how it reaches the runtime are settled by a spike before its contract is written.

## Consequences

- **One tap is cheaper and stronger.** A person taps once per version instead of reviewing, picking
  a policy and clicking per run, and every approval now proves presence, where a plain `confirm`
  approval proved only that the window sent it.
- **Scopes end for new approvals.** `automatic` covers every input the file's declarations accept;
  an `exact` scope survives only on an approval carried over. A person who wants one set of inputs
  approved writes them as defaults or literals in the file.
- **The typed target challenge ends.** `touch_id` proves presence on every run but doesn't make the
  person type what the run touches. The Touch ID page names the target instead.
- **Schedules collapse into the version's tap.** Adding a schedule is one edit and one Touch ID,
  and decision 0010's combined grant is no longer offered. A `touch_id` command can't be scheduled,
  since nobody is there to answer it, and the refusal says so.
- **A schedule change is a version change.** Changing only a schedule sends the command back for
  its tap and stops its manual runs until then, gives it a new admission generation, so flows that
  pin it are re-acknowledged in the same tap, and asks for its saved examples' verification again,
  which follows the executable digest. The schedule ID by position means removing the first of two
  entries makes the second a new revision of the first schedule.
- **A changed command waits.** Nothing keeps running while a new version waits for its tap, so a
  scheduled command whose file an agent edits misses its occurrences until the person approves it;
  the blocked occurrences are recorded and shown.
- **Flows read their children's run settings.** A step runs without a person when its child runs
  `automatic`; a `touch_id` child asks when it is reached in a flow started by hand, and makes a
  flow ineligible to run unattended. The person no longer picks step grants or widens a child from
  a flow's decision: the runtime derives each grant from the child, and widening a child means
  changing its file. Re-acknowledging flows with a changed child is unchanged.
- **No-approval runs lose protected locations.** A command that needs no approval can't read
  Documents, Desktop or iCloud Drive through Overcoil; it needs approval to. Until the spike
  confirms the disclaimed spawn, the engine can't ship the rule, and every command needs approval.
- **Fix with starts another program.** It runs the person's agent with a prompt Overcoil wrote, so
  the prompt carries only a file path, the package is the redacted one, and no permission mode is
  passed. Two mechanisms are untested: the Codex link's length limit, and iTerm and kitty opening a
  `.command` file without a prompt on the current macOS; both are tested on a Mac before the result view offers them.
- **Agents can change preferences.** The running cap, notifications, keeping the Mac awake and
  opening at login leave the human-decision list (`ENGINEERING.md` §4); none of them widens what a
  command can reach, and a malformed value falls back to its default.
- **Capabilities lose their screen.** Removing the main window removes the only surface for
  disabling, revoking, archiving and restoring a command, profiles, saved examples and
  verification, artifacts and routine state, the Raycast export choice and granting
  `runs.observe_scheduled`. Their contracts stay; the removal of the old screens waits until the
  owner places each one.
- **The installed app keeps working until the new app replaces it in one update.** The agent
  guidance, the shipped example's prose and the registries that name operations (`policies.json`,
  `decisions.schema.json`, `capabilities.json`, `operations.schema.json`) change with the engine
  and the plugin, so the shipped runtime never tells an agent to write a key it refuses.
- **Required changes:** `ARCHITECTURE.md` §1–§2, §3.3, §3.8, §4, §5.6, §6, §7.3, §8.4–§8.6, §9 and §11.8;
  `spec/policy/approval.md` and the policy documents that point at it; `spec/policy/fix-handoff.md`; the format's `run` and `schedule`;
  `spec/scheduling/schedules.md`; `schedule.propose` in `spec/protocol/`;
  `spec/storage/settings-file.md`; `spec/export/stream-deck.md`; the design area; and `ENGINEERING.md`
  §4.
