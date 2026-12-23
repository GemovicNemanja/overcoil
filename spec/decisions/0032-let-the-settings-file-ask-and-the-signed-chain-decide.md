# 0032 — Let the settings file ask and the signed chain decide

**Status:** Proposed
**Date:** 2026-12-04
**Supersedes:** 0024 in part: that the settings file holds only preferences, and that nothing which widens reach is ever in it; 0017 in part: that a flow's `timeout_seconds` defaults to 60 s; 0023 in part: the folders where the app looks for an agent host before it offers to install one
**Superseded by:** 0059 in part, for unsupported preferences and scopes, agent guidance and settings operations, and queue priority

## Context

Decision 0024 moved the person's preferences into `~/Overcoil/overcoil.yaml`: the running cap,
keeping the Mac awake, notifications, the menu bar, opening at login, the appearance and the agent
a run is handed to. The file was safe because nothing in it was trusted. Any process running as
the person, their agents included, can write it, so 0024 kept everything that widens reach out of
it: folders, secrets, connections, retention, schedules and approvals stayed Touch ID decisions in
the app, and no gate read the file. A file over 64 KiB was ignored whole, and a malformed one fell
back to every default.

On 2026-12-04 the owner asked for Overcoil to be as configurable as possible: every default and
decision in the settings file, each with what it does, an example change and why the default is
what it is, written into the file itself; preferences taking effect on save; and safety settings
(what needs approval, protected folders, when Touch ID is asked, what runs without approval may
do) in the file too, a change to one waiting under Needs you until one Touch ID shows exactly what
changes.

An inventory of every default and decision found 240: 71 preferences, 60 safety values and 109
values that can't safely change, 11 of them in the file. Three independent reviews read it: one
for the right defaults, one for what it missed (99 items) and one for conflicts. They found that:

- a safety value read from a file any agent writes is a value any agent sets, so the owner's model
  holds only if the file asks and something the agent can't write decides;
- a value in force and a value in the file disagree in a loop unless something writes decisions
  back and a proposal fires only on a change;
- an empty or half-written file must never undo a tightening, nor make a preference flicker;
- a per-folder, per-client or per-schedule loosening would cover commands nobody has written yet;
- defaults materialized into the executable digest (the timeout, success codes, the run setting
  from `risk`, a schedule's `missed` and `overlap`) can't come from settings without sending every
  approved command back for review, and an agent could cause that by editing the file;
- a commented file of every key is about 40 to 60 KiB, near the 64 KiB at which it is ignored whole;
- four defaults are wrong for most people, and four documents disagree with each other or the code.

The owner decided the model and the defaults in four rounds on 2026-12-04.

## Decision

**One file, two classes.** Every configurable default and decision is a key in one catalogue,
`spec/storage/settings.json`, which gives each its type, default, class, scopes, comment and the
source of the decision. A **preference** changes how Overcoil shows, tells, paces or keeps
something and never what a command can reach; a **safety** key decides what needs approval, when
Touch ID is asked, where runs may reach, what an agent or client may do, or how long private data
is kept. A value that can't safely change is no key: it is listed with its reason in a reference
generated from the specs, and a key the file names that the catalogue doesn't is reported and
ignored.

**Every key carries its comment block.** The runtime writes each key it adds with three comment
parts above it: what it does, an example change, and its default with the reason. Setup writes
every key at its default this way. An update adds the keys a release brings, each with its block,
under its section, and never changes a value or a line the person wrote. A file an earlier release
wrote has its own comment lines, which the update recognizes byte for byte and replaces.

**Preferences apply on save.** The runtime reads the file when it changes, after saves settle, and
a preference takes effect from that read, as 0024 decided.

**A safety value in the file is a proposal; the signed chain decides.**

- The value in force is the latest signed `setting_change` record for that key and scope, or the
  built-in default when there is none. Gates, previews, forecasts and schedules read only the value
  in force, never the file.
- A line that makes a key stricter than the value in force applies on save: the runtime appends the
  record with no presence, as a pause is recorded today. The exception is a key whose stricter
  value deletes kept data or cuts off access: shorter retention, `metadata_only`, a folder removed,
  a client disconnected, a capability withdrawn, and every other key the catalogue marks
  `tighten_needs_presence`. Such a line waits for Touch ID like a loosening, as a retention
  reduction always has, so an agent's edit can't remove output or a person's tools.
- A line that makes a key looser waits under Needs you, showing the key, its scope, the value in
  force and the value asked for, with a sentence saying what changes. One Touch ID appends the
  record; the old value holds everywhere until then. Every safety key may be loosened this way:
  none is tighten-only. A loosening of a key that decides what needs approval or presence reaches
  commands not yet written, and its page says so.
- The challenge binds the key, the scope, both values and the read of the file the proposal came
  from, so a page for a line that has since changed can't be approved.
- There is at most one pending change per key and scope. A loosening asked for in several lines of
  one save is one page listing each, approved or declined together, so an agent can't spread a
  change across taps the person approves without reading. The Touch ID dialog never rises by itself
  for a settings change.
- **Proposals fire only when a line changes.** The runtime remembers each safety line's last value
  it read. A line that changes to a value other than the one in force proposes it; a line that
  returns to the value in force withdraws the pending change. A declined value isn't asked about
  again until the line changes.
- **The runtime writes the person's decisions back.** A safety value the person decides in the app
  (a folder added, a client connected or disconnected, a capability granted or withdrawn,
  retention changed, a loosening approved) is written into its line as a managed edit, so the file
  states the value in force and the two never loop. A file it can't write keeps the decision, and
  the mismatch is reported without a proposal.
- **A missing or broken file means "no proposal", never "go back to the defaults".** An absent line,
  an invalid value, an unreadable, half-written or oversize file proposes nothing, and every value
  in force holds. Going back to a built-in value is a line saying so, which proposes like any other
  change.
- **Lockdown and recovery.** In lockdown, pending changes wait and preferences still apply. After a
  re-trust the records stay; after a reset or with a new key, every safety key starts from its
  built-in value, and each line of the file is read as new: a stricter one applies, a looser one
  waits for Touch ID.
- **Runs in flight.** A value that shapes one run is captured at its dispatch boundary. A tightening
  applies at every boundary after its commit and ends pending confirmations whose basis it
  changes; a loosening applies only to preparations made after its commit.

**For preferences, the last good read is kept.** A member whose value fails its schema takes its
default, as today, but a whole file that can't be read, isn't YAML in the subset, isn't a mapping
or is over the size limit keeps the values of the last good read and reports the problem; the
defaults apply only when no read since start was good.

**Scopes.** A key may also be set for one command, folder, client or schedule, in that scope's
section of the file, where the catalogue's `scopes` allow it.

- Preferences take the most specific value: the command's, then the folder's, client's or
  schedule's, then the global value, then the default. A member the command file declares beats
  every setting.
- Caps take the smallest value across every scope that applies: a run must fit each.
- Safety keys take the strictest value across every scope that applies, except a per-command
  loosening, which applies to that command alone.
- Loosening applies only globally or per command. A per-command loosening is bound to the
  command's approved version: it is recorded with the admission in force, shown on the command's
  next approval page, carried by the tap that approves that version and dropped by one that doesn't.
  Per folder, client and schedule, a safety value only tightens; a looser one there is reported and
  ignored.
- Commands are named by ID, never by name, so a reused name inherits nothing (`ARCHITECTURE.md` §3.1).
  Folders and clients are named by the name the app shows; since a safety value there only
  tightens, a name reused for another folder or client can only make it stricter.

**Defaults in the approved fingerprint never come from settings.** The default timeout, success
codes, the run setting derived from `risk`, and a schedule entry's `missed` and `overlap` stay the
format's. The catalogue's `authoring` section holds the values the person prefers instead, which
the guidance tells agents to write into each new file explicitly, where the file's tap covers them.
No authoring value changes a file already written. For a new schedule the authoring default for
`missed` is `run_latest`, with 12 hours of lateness; approved commands keep theirs.

**Size.** The file may be 256 KiB. An oversize or half-written file is reported, and the last good
values stay in force. Lists, strings and scope sections have their own bounds, so one key can't use
up the file.

**What agents get.** A `settings` section of the MCP guidance generated from the catalogue: each
key's class, scopes, default and meaning, and the rules for agents (change a safety key only when
the person asks; say that a Touch ID page waits; never ask again for a declined value). Two
operations on the protocol endpoint, `settings.show`, each value in force with its source, class
and any pending change, and `settings.check`, a dry run over file text that reports problems with
their lines, the size, and for each change whether it applies on save, waits for Touch ID or is
refused. Pending safety changes are listed like requests, with `pending`, `approved`, `declined`
and `superseded`. `runtime.status` reports when the runtime last read the file and which read, so
an agent can confirm that its save was read.

**Defaults the owner changed.**

| Value | From | To | Why |
|---|---|---|---|
| Run payloads kept | 10,000 | 100,000 | One busy poll step can use the shared count and wipe every other command's output; the byte budget, not the count, protects the disk. A store migration raises the constraint |
| Captured output budget | 256 MiB | 1 GiB | Agent routines log heavily; 1 GiB matches the artifact budget and keeps output for Fix with |
| Touch ID dialog timeout | 300 s | 110 s | A tap after the 120 s challenge failed as too late. New invariant: dialog timeout ≤ challenge lifetime ≤ the confirmation's remaining lifetime |
| Argument and environment limit | 64 KiB | 256 KiB | A valid file with valid inputs could be refused `invocation_too_large`; macOS allows 1 MiB |
| Where an agent host is found | `~/.local/bin`, `~/.claude/local`, Homebrew, npm, nvm | Also Volta, mise, asdf, fnm, Bun and pnpm | Connect stops installing a second copy of a host the person has |
| Queue order | Oldest first | Claimed scheduled runs and confirmed runs ahead of manual requests | A low cap silently missed occurrences and expired confirmed runs; when the cap still causes a skip or an expiry, the record names the cap |
| Pausing a schedule | After 1 interrupted run | After 3 interrupted runs in a row | Restarts and updates paused daily routines; the menu says why it paused |
| Keeping the Mac awake | Off; held while a flow waits | Off; when on, held only while a step runs | A parked flow could keep a laptop awake for a day |
| "Stop the running flows too?" | Let them finish | Stop when disconnecting a client; Let them finish when pausing schedules | Disconnecting means the person no longer trusts the client; pausing is routine |
| Open at login | On | On, with a new reason | The menu bar is the only surface, so without it nothing opens the decision window |
| Protected locations | Desktop, Documents, Downloads, iCloud Drive, containers, `/Volumes` | Also `~/Library/CloudStorage`, once checked on a Mac | File Provider folders raise their own consent dialog, which stalls an unattended run |

**Documents that disagreed.**

- A flow's `timeout_seconds` is required (`spec/format/runners.md`). 0017's sentence that it
  defaults to 60 s no longer holds; a flow with a waiting step still needs a deadline at least as
  long as the wait it allows.
- When `running_flows` is absent, the protocol stops a withdrawn requester's flows, the narrowing
  choice. The app always sends the member, and its question's default button now depends on the
  action, as above.
- The CLI reads `OVERCOIL_CLIENT` and `OC_RUN_ID` and prints no colour, so it reads no `NO_COLOR`.
- `ENGINEERING.md` §4 rule 1 already says the app offers skipping clean-up only on its Skip clean-up
  page.

## Consequences

- **The owner's model holds without trusting the file.** No gate reads a value from it; an agent
  that writes a safety line gets a page in front of the person and nothing else. `ENGINEERING.md` §4
  rule 1 and `ARCHITECTURE.md` §8.6 say so in place of "the file never widens reach".
- **Loosening is now possible where it wasn't.** Retention above today's defaults, a longer
  confirmation, fewer approvals: each takes one Touch ID. A person who taps without reading can
  loosen what approval means for commands not yet written; the page says so, and nothing else
  stands in the way. The conflicts review recommended making such keys tighten-only, and the owner
  chose otherwise.
- **Tightening needs no person, unless it deletes or cuts off.** A stricter approval, presence or
  protected-folder value applies as soon as an agent saves it, and can block approved work until the
  person changes it back. Shorter retention, `metadata_only`, removing a folder, disconnecting a
  client and withdrawing a capability wait for Touch ID like a loosening, since what they remove
  can't be brought back from the file.
- **The runtime writes the file.** Write-back is the first runtime write beyond setup and the app's
  preference lines. It is a one-line managed edit that compares before replacing, so an edit made
  meanwhile is read again, never overwritten.
- **A new record kind and a new page.** `setting_change` joins the chain, a decision answers a
  pending change with presence, and the decision window gains a settings page, which needs a design.
- **Defaults stop being silent.** Every key's reason is written in the catalogue; a release that
  changes a default changes only new files and missing keys, so a person's file keeps the values it
  states, and `settings.show` names the difference.
- **More code.** 116 keys, each read, validated, layered and reported, most of
  which need code before they are honoured; the catalogue marks which.
- **Required changes:** `ARCHITECTURE.md` §4.5, §4.7, §4.9, §5.6, §5.7, §6, §8.5, §8.6, §9.1, §10.2, §11.8
  and §13.1; `ENGINEERING.md` §4 and its Cursor mirror; `spec/storage/settings-file.md`, the new
  `spec/storage/settings.json` and the storage README; `spec/storage/retention.md`;
  `spec/policy/approval.md`, `decisions.md` and `presence.md`; `spec/scheduling/schedules.md`;
  `spec/protocol/cli.md`; `spec/design/core-screens.md`; and the headers of 0017, 0023 and 0024.
  The protocol, policy and format registries, the guidance and the canvas change with the tickets
  that build each part.
