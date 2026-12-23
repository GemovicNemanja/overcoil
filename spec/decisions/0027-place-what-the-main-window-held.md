# 0027 — Place what the main window held: a Commands window, buttons in the file, and requests for the rest

**Status:** Proposed
**Date:** 2026-11-24
**Supersedes:** 0012 in part: that exporting doesn't limit which commands Raycast may ask to run; 0016 in part: that a grant of `runs.observe_scheduled` begins with the person alone, with no request from the client; 0026 in part: that a key's settings offer every command its principal may list
**Superseded by:** 0062 in part: that a file with `buttons` always needs approval

## Context

Decision 0024 removes the main window, and with it the only surface of seven capabilities whose
contracts stay: disabling, revoking, archiving and restoring a command; profiles; saved examples and
verification; artifacts and routine state; choosing which commands Raycast exports; and granting
`runs.observe_scheduled`. The old screens can't be removed until each has a home (`ARCHITECTURE.md` §9.1,
§11.8). The owner placed them on 2026-11-24, and the canvas page "Engine app" draws two new
surfaces: the **Commands Window**, opened from the menu's "Commands…" row, and **Decision Scheduled
Runs Access**. Approve New gains a "Buttons" row, and the Command File shows `buttons: [raycast]`.

The owner's placement:

1. A Commands window lists every command with its state. Disable and Archive narrow reach and take
   no Touch ID; Enable and Restore widen it again and take Touch ID.
2. Raycast and Stream Deck buttons are set both ways: by the agent, in a new frontmatter member
   `buttons`, approved by the version's one tap as a schedule is, and by the person, with a switch
   per button in the Commands window. Turning a switch on takes Touch ID and writes the `buttons`
   line; turning it off takes none. A file with `buttons` never needs no approval, and a Stream
   Deck key record is never removed.
3. Profiles, saved examples and verification, artifacts and routine state live with the agent,
   through Overcoil's MCP tools and the CLI, with no app screens. A profile that widens reach
   arrives as a decision in the decision window; artifacts show in the result view.
4. A connected client asking for `runs.observe_scheduled` is a request in the decision window,
   approved with Touch ID.

Three questions had live alternatives.

- **Whether `buttons` enters the executable digest.** (a) As a canonical member, the way `run` and
  `schedule` do: every change to it is a new version and needs a tap, so turning a switch off, or
  an agent taking a button away, would stop the command until it is approved again, unless the
  gates learned to compare a second digest with `buttons` left out. (b) Out of the digest, with the
  admission binding the buttons it approved: the gates pass a file whose digests are the admitted
  ones and whose buttons are among the admitted ones. Adding a button then needs a tap and taking
  one away needs none, and a button change asks for no new verification, which follows the
  executable digest. A button decides where a person can press a command, never what it executes,
  which is the line the digest already draws for `enabled`.
- **What a switch's Touch ID approves.** (a) The switch writes the line and the changed version
  waits for its tap, so every switch takes two Touch IDs. (b) The switch's Touch ID approves the
  file as the write leaves it. That is the version's tap only when nothing else in the file is
  unapproved: a switch turned on beside an agent's unreviewed edit would approve the edit unseen.
- **How a client asks for what only the person decides.** The protocol has no request a client can
  make for a human decision except its own enrollment. A profile change, a scheduled-runs grant,
  an artifact's deletion or protection and a routine state reset are each approval-endpoint
  decisions whose only surface was a removed screen.

## Decision

**The Commands window.** "Commands…" in the menu opens a window that lists every command in the
registered folders with its state, its two button switches and its actions, and its archived
commands apart, with Restore. It reads only what `command.list` reports.

- **Disable** (`decision.disable_command` with `disabled: true`) and **Archive**
  (`decision.archive_command`) narrow reach and carry no presence, as today.
- **Enable** (`decision.disable_command` with `disabled: false`) and **Restore**
  (`decision.restore_command`) carry a presence assertion and are refused with `presence_required`
  without one. Enabling lets an approval in force run again, and a restored file that uses nothing
  Overcoil adds runs at once without approval, so both widen reach.
- **All four are human decisions on the approval channel** (`ENGINEERING.md` §4, rule 1). The CLI, MCP
  and shims have no path to any of them, the narrowing ones included; an agent archives only its own
  unapproved proposal, with `proposal.archive`, as it can today.
- **No separate Revoke.** Withdrawing a command's approval while keeping its file in place,
  `decision.revoke_admission`, has no surface: Disable stops every run and keeps the approval, and
  Archive withdraws the approval and takes the file out. The operation keeps its contract.

**`buttons` in the file.** The frontmatter gains `buttons`: a list of one or two distinct values,
`raycast` and `stream_deck`, saying which buttons the command is on. Option (b) of the first
question:

- **It grows both format versions in place,** under the rule `spec/README.md` gives for an optional
  member and decisions 0022 and 0024 used: a file that leaves it out reads as it did, and a runtime
  that predates it refuses a file that writes it with `field_unknown`. A service, which no button
  can run, refuses it with `value_not_allowed`.
- **It stays out of the executable digest.** Like `enabled`, it changes only the full-file
  revision, so it never splits a version or asks for verification again.
- **The admission binds it.** An admission records the file's buttons when it is appended. The
  admission gate passes a file only when its buttons are among the ones its admission records, so
  adding a button, by an agent's edit or a switch, refuses every run with `not_approved` until the
  version's tap approves it, and taking one away leaves the approval in force. An admission
  recorded before the member records none.
- **A file with `buttons` needs approval.** Condition 4 of the no-approval rule reads the file's
  `buttons` beside the export manifest, the key records and the requester's kind, so a command
  whose file lists a button is on a button.

**The switches.** Each command row has a Raycast and a Stream Deck switch showing the file's
`buttons`, and setting one is a new approval-endpoint decision, `decision.set_buttons`, naming the
command, the buttons the file should list and the full-file revision the window showed. The runtime
rewrites the file's `buttons` as a managed write that changes no other member, then:

- **Turning one on, when the command's approval in force covers its current file,** takes Touch
  ID, and the same decision appends an admission of the written file: the approval in force with
  the new buttons, at the next generation, re-acknowledging the flows that pin the command as
  `decision.admit` does. The write is itself the approved version, so one Touch ID turns it on.
- **Turning one on otherwise** carries no presence: the write only adds a button, which makes the
  file need approval, and the changed version waits in the decision window for its one tap. So a
  switch never approves anything the person hasn't reviewed, and never widens reach without Touch
  ID.
- **Turning one off** carries no presence and appends nothing: the approval in force still covers
  the file.

**Raycast follows the files.** Which commands Raycast exports is the files' `buttons`: the runtime
keeps the export folder holding exactly the shims of the present, valid commands whose file lists
`raycast` and that can be exported, and removes the others' shims by the manifest's rules, after
each catalogue change and at start. `export.raycast` no longer takes a list of commands: it brings
the export in step with the files at once. The first start of a runtime that reads `buttons` writes
`raycast` into the `buttons` of every command that has a manifest row, as a managed edit that adds
the member, or the value to it, and changes no other byte. The gates read an admission recorded
before the member as recording the buttons that migration wrote. A file that can't be written is
listed in one attention item, and its shim goes when the export next follows the files.

**Stream Deck follows the files too, and its records stay.** A key's settings offer only the
commands whose file lists `stream_deck`; another command's `key_refusal` is `button`. Key records
are unchanged: the plugin records every command it sees on a key, the runtime never removes one, and a
command any key has named needs approval from every surface for good, whatever its `buttons` say.

**A button client reaches only its button's commands.** A principal of kind `raycast` sees and
may run only the commands whose current, valid file lists `raycast`, and one of kind `stream_deck`
only those whose file lists `stream_deck`. Every other command is, to it, a command that doesn't
exist, and the caller gate reads the file again at the dispatch boundary. This narrows what the
`raycast` and `stream_deck` sets allow, and a key or a shim left naming a command that lost its
button is refused.

**The Connections window.** "Connections…" in the menu opens a window listing each connected client
by the name it goes by, with "Connected", what it can do, Disconnect, and Withdraw beside each
capability granted apart. Disconnecting (`decision.revoke_client`) and withdrawing
(`decision.withdraw_capability`) narrow reach and take no Touch ID, as today; connecting and
granting still take it. The CLI's `client manage` opens it.

**Requests for the rest.** A client asks for a human decision it can't make with a new protocol
operation, `request.create`, which names the decision as its own approval-endpoint operation takes
it, without presence. The runtime checks it as that operation would, records it pending, and the
decision window pages through it; the person decides it with that operation, which names the
request, or declines it with `decision.decline_request` and an optional note. A request decides
nothing: it appends no policy record and changes nothing any principal may do. It expires 7 days
after it is made, and an expired request decides nothing either; the client may ask again. At most
8 wait per principal. Its kinds:

| Kind | Decided by | Presence |
|---|---|---|
| An edit or deletion of a profile an approved command names | `decision.profile_save`, `decision.profile_delete` | Always, since an approved command uses the profile |
| `runs.observe_scheduled` for the requester itself | `decision.grant_capability` | Always |
| An artifact's deletion or protection | `decision.artifact` | None |
| A command's routine state reset | `decision.state_reset` | None |

**What lives with the agent.**

- **Profiles:** `profile.list` and `profile.show` read them. A profile that no approval in force
  names widens nothing, so the agent saves, edits or deletes it itself, with `profile.save` and
  `profile.delete`, and no decision. A command that names a profile shows it, at the revision it
  resolves to, on its approval page, and its one tap binds exactly that revision: a revision
  changed before the tap is refused, never approved unseen. Once an approval in force names a
  profile, the agent can't change it; a change is a request, decided with Touch ID, and the
  commands that use it need the person's acknowledgment before they run again. So a profile never
  widens an approved command's reach without a new tap.
- **Saved examples and verification:** `example.list`, `example.put`, `example.remove`,
  `verify.request` and `verify.status` already give the agent every part, through the CLI and MCP.
  A review page's Examples row shows the saved examples' status for the version, "Passed",
  "Failed" or "Not verified", and over a failure Approve reads "Approve anyway" and records the
  override. Verifying a proposal before its tap, `decision.verify_proposal`, has no other surface.
- **Artifacts and routine state:** `artifact.list` and `artifact.read` read artifacts, and a run's
  result lists its deliverables; `state.list` and `state.read` read a command's routine state.
  Deleting or protecting an artifact, and resetting a command's state, stay the person's, as
  requests.
- **`runs.observe_scheduled`:** a client of a kind `capabilities.json` lists for it asks with a
  request; the page reads "Let <client> see scheduled runs?" with Decline and Allow, which takes
  Touch ID.

## Consequences

- **Every placed capability is reachable** from the Commands window, the Connections window, a
  decision-window page, the result view or the agent, and the old screens can go.
- **A button costs one Touch ID, both ways.** An agent's `buttons` line is approved with the version
  it changes; a switch on an approved command approves its own write. Taking a button away is free,
  and a Stream Deck key's record still keeps its command needing approval.
- **Two kinds of change no longer re-verify.** A button change makes a new admission generation,
  so flows that pin the command are re-acknowledged in the same tap, but it leaves the executable
  digest, and with it the verification status, as it was.
- **The app writes command files in one more way.** Beside archive and restore, the runtime
  rewrites a file's `buttons` on the person's switch. It is a managed write against the revision
  the window showed, so a concurrent edit conflicts instead of being overwritten.
- **Raycast exports change hands.** An agent no longer chooses what the export holds with
  `export.raycast`; it writes the file, and the person's tap approves it. The person's existing
  exports move into the files once, with their approvals.
- **Requests end.** A request waits at most 7 days, then expires and decides nothing; at most 8 wait
  per principal.
- **Raycast and Stream Deck reach less.** Their connections no longer reach every approved command,
  only the ones on their button, so taking a button away from a file also stops a leftover shim or
  key from running it.
- **The CLI follows.** `profile edit` no longer opens the app: profiles live with the agent, through
  `profile.save` and `profile.delete`. `client manage` opens the Connections window.
- **Spec changes:** `ARCHITECTURE.md` §3.3, §4.3, §4.5, §4.7, §5.3, §7.2, §9.1, §9.3, §9.4, §9.7, §9.8,
  §10.2 and §11.8; `ENGINEERING.md` §4; `spec/format/` (`buttons` in the frontmatter schemas and
  parsing.md, and its place outside the digest in digests.md); `spec/policy/approval.md`,
  `admission.md`, `decisions.md` and `presence.md`; `spec/export/`; `spec/protocol/principals.md`
  and `operations.md`, `cli.md` and `transport.md`; `spec/policy/gates.md`; and the design area. The registries follow with the engine, as
  [approval.md](../policy/approval.md#registries-that-follow-the-engine) lists them;
  `capabilities.json` doesn't change.
