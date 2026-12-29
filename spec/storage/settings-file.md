# The settings file

Every default and decision a person may change lives in one file the person or their agent edits: `~/Overcoil/overcoil.yaml` (`ARCHITECTURE.md` §8.6, [decision 0032](../decisions/0032-let-the-settings-file-ask-and-the-signed-chain-decide.md)). The file asks; the signed chain decides. A preference applies when the file is saved. A safety value in the file is a proposal: one that makes Overcoil stricter applies on save, and one that makes it looser, or stricter in a way that deletes kept data or cuts off access, waits under Needs you for one Touch ID, which appends a signed record. No gate reads a value from the file.

[settings.json](settings.json) is the catalogue: every key with its class, type, default, scopes, how values from several scopes combine, the comment block written above it and the source of its decision, and, under `fixed`, every value that can't safely change, with the reason. [settings-file.schema.json](settings-file.schema.json) is the file's shape, generated from the catalogue: each key's definition, under its dotted name, holds its type, what it does and the default the runtime uses today, and `runtime.status` and `settings.set` reference them ([operations.schema.json](../protocol/operations.schema.json), [decisions.schema.json](../policy/decisions.schema.json)). The runtime reads and checks every catalogue key. A `needs_code` mark distinguishes the contract from a working consumer. Keep it until the runtime implements the stated behavior and scopes. A `default_today`, when present, is the default in force. A `retire` reason identifies an inactive preference for [migration](#retiring-preferences). For a partial consumer, `limited_to` gives the working use to preserve ([decision 0059](../decisions/0059-keep-only-settings-with-working-consumers.md)).

## Eligibility upgrade

[Version 2](eligibility-settings.json) is a delta on the version 1 catalogue. Replace each version 1 entry of `keys` that it lists and add the ones version 1 lacks, stop offering the keys in `retired`, take out the rules `fixed_removed` names and add the ones in `fixed`. Keep every other safety value and its scope. Switch the catalogue, readers, generated guidance and [enforcement](../policy/eligibility.md) together. An earlier runtime continues to read its own complete catalogue. Never publish a looser default in a runtime that cannot enforce the whole rule.

- Fresh installations use the new defaults. Before evaluating an upgraded file, replay the signed settings under the old defaults. Keep explicit records at every scope, even one equal to the old default. An explicit stricter file value becomes a signed narrowing before evaluating any newly eligible work. This includes hand-written values that an earlier reader ignored as unknown. Pending proposals grant nothing.
- Replace only provably untouched generated defaults and comments: a line whose comment and value are, byte for byte, what a released version generated for that key. So a file nobody edited takes the new secret and button defaults, though its generated lines say `true`. An intact generated example in a comment is no request. A bare active value matching the old default without proof of origin stays explicit. Preserve all custom text. Missing or ambiguous upgrade evidence, a broken file or interrupted conversion cannot newly enable a run. Keep prior restrictions until reconciled. Never turn an unexplained loss of a record into a fresh install.
- Make the operation idempotent. Use ordinary signed setting changes and the existing managed file revision check. Persist stricter decisions before changing the file or making a new default effective. On conflict or restart read both again. No new store of effective settings. No backfill from before eligibility.
- The new defaults arrive with the update, with no page, notification or item under Needs you. The release's notes say so. A retired key's line that holds its default goes with its comment, and any other stays as text with its reason, as [retiring preferences](#retiring-preferences) treats a line. Its signed value stays in force for what `retired` says.
- Explain before a loosening that future arrivals, including files created or changed by agents, can start automatically, run from a button or use a saved secret. Apply it only with the usual bound Touch ID. Keep folder and client overrides strictest. The separate control for expanding buttons covered by an admission is unchanged.

## An example

A file with a preference, a safety key and an override for one command, each with its comment block:

```yaml
# Overcoil settings. You or your agent can edit this file.
# Preferences apply when you save. A looser safety setting waits for
# Touch ID in Overcoil, as does deleting kept data or cutting off access.
# Other changes that make Overcoil stricter apply when you save.

notifications:
  # Which finished runs post a notification: all, failures (a run that didn’t
  # end well) or none.
  # Example: all, to hear about every run, the successful ones too.
  # Default failures: successful runs are quiet, so a notification always means
  # something needs a look.
  when_a_run_finishes: failures

confirmations:
  # Seconds a run that asks for Touch ID waits for you before it is dropped. At
  # least presence.challenge_seconds.
  # Example: 120, so a run you didn’t answer soon after asking can’t be
  # confirmed later by mistake.
  # Default 300: long enough to walk back to the Mac, short enough that what you
  # confirm is what was just asked.
  # Safety: stricter applies when you save; looser waits for your Touch ID.
  lifetime_seconds: 300

commands:
  # Weekly metrics report (Overcoil/weekly-metrics.md)
  "3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35":
    notifications:
      # For this command; elsewhere notifications.when_a_run_finishes applies.
      # Which finished runs post a notification: all, failures (a run that
      # didn’t end well) or none.
      # Set to all: this report runs on Monday mornings, and its success is the
      # news.
      when_a_run_finishes: all
```

## Where it is and when it is read

- **The path** is `Overcoil/overcoil.yaml` in the account's home folder, which the runtime resolves from the account database and never from `HOME` or any other environment variable, as it resolves `<support>` ([layout.md](layout.md)). It sits in the default command folder, whether or not that folder is registered; a registered root reads only `.md` files as commands, so the file is never a command.
- **It is read, never trusted.** The file must be a regular file, not a symbolic link, owned by the account, and at most 256 KiB. Otherwise it is a problem ([below](#a-broken-file)).
- **The runtime reads it** when it starts, again whenever the file changes, after an editor's saves settle as the catalogue's do (`ARCHITECTURE.md` §8.1), and every 30 seconds whatever the watch reported, so a change whose event was lost is still read. Each read has a number, one more than the last since the runtime started, and the time it was made. A preference takes effect from the read that finds it: the running cap and keeping the Mac awake as [decisions.md](../policy/decisions.md#the-running-cap) states for each, notifications from the next post, the menu bar, its shortcut, the login item and the appearance when the app next reads `runtime.status`, how long problems are kept from the retention job's next batch, and the runtime log's size and files from its next write ([runtime-log.md](runtime-log.md#rotation)). A safety value is judged at that read as [below](#safety-values-the-file-asks-the-chain-decides).
- **A value that shapes one run** (its stop grace and how much output it keeps) is the one in force at the run's dispatch boundary, so a change mid-run changes nothing for it. A value that shapes the runtime (the running cap, the queue, keeping awake, notifications) applies from the read.
- **It carries no version.** Every key is optional, an unknown one is reported and ignored, and a value a reader doesn't know is not applied, so any reader reads any file safely, and a key's meaning never changes ([below](#keys-and-sections)).
- **`runtime.status` confirms the read.** It reports the number and time of the latest read, beside the values in force and the file's problems, so an agent that saved the file can tell that the runtime read its save.

## Keys and sections

- **A key is a dotted path** of `snake_case` names, `section.name` or `section.group.name`, as the catalogue lists it, and appears in the file as nested mappings: `confirmations.lifetime_seconds` is `lifetime_seconds` under `confirmations`. One key, `appearance`, is a section of its own. A name reads as a phrase where it can (`when_a_run_finishes`, `at_the_same_time`).
- **Sections** come in the catalogue's `sections` order, each holding its preferences and safety keys together, with the scope sections, `commands`, `folders`, `clients` and `schedules`, after them. The class is a property of the key, not of its section.
- **Values.** A number with a unit says it in its name (`_seconds`, `_minutes`, `_hours`, `_days`, `_ms`). A size is written as a whole number, a space and `B`, `KiB`, `MiB` or `GiB`, as `"256 KiB"`, between its key's `minimum` and `maximum`. A time range is `HH:MM-HH:MM` on a 24-hour clock, as `"22:00-07:00"`, and may cross midnight. A shortcut is the modifiers it holds, each once and in the order `control`, `option`, `shift`, `command`, each followed by `+`, then its key, a letter `a` to `z`, a digit, `f1` to `f12` or `space`, all lowercase, as `option+command+o`; it holds `control`, `option` or `command`, and has that one spelling. A key whose type allows `none` takes the word `none`. A list is a YAML sequence, block or flow. Each item of a list of paths is an absolute path, or one starting `~/` for the login user's home folder; a list with any other item is a value its type refuses.
- **Quotes.** The file is YAML in the format's subset, where a plain scalar that starts with a digit is ambiguous ([parsing.md](../format/parsing.md#plain-scalars)), so a size, a time range and an entry's name that starts with a digit, such as a command ID, are written in double quotes. A file with an unquoted one isn't YAML in the subset.
- **A key's meaning never changes.** A new meaning takes a new name, and a release never narrows the range of an existing key. A key a release removes is reported as no longer read.
- **What a key means** is its catalogue entry; [below](#what-a-key-means) adds what a comment can't hold.

## The comment block

The runtime writes every key it adds with a block of comment lines directly above it, at the key's own column, wrapped at 80 columns:

1. what it does, the catalogue's `comment.what`;
2. `Example: ` and an example change, `comment.example`;
3. `Default <value>: ` and why the default is what it is, `comment.why`;
4. for a safety key only, `Safety: stricter applies when you save; looser waits for your Touch ID.`, or, for a key marked `tighten_needs_presence`, `Safety: any change waits for your Touch ID, since a stricter value deletes or revokes.`

An override in a scope section has a shorter block: `For this <scope>; elsewhere <key> applies.`, what it does, and `Set to <value>: ` with the reason the person or their agent gives. Lines are wrapped greedily at word boundaries so that no line, its indentation included, is longer than 80 characters, unless one word is. The file starts with the header the example shows. An agent adding a line uses the catalogue’s block above it. Comments decide nothing: a file whose comments were deleted means what it meant.

## Scopes

A key whose catalogue `scopes` name more than `global` may also be set for one command, command folder, output folder, client or schedule, in that scope’s section:

| Scope | Section | Named by |
|---|---|---|
| `command` | `commands.<command ID>` | The command's ID, the canonical lowercase UUID its file declares, never its name, so a reused name inherits nothing (`ARCHITECTURE.md` §3.1). The runtime writes a comment with the command's title and file above an entry it adds |
| `folder` | `folders.<name>` | The folder's name in the Commands window |
| `output_folder` | `output_folders.<name>` | The [output name](#output-folder-proposals), distinct from a command folder |
| `client` | `clients.<name>` | The name the Connections window shows for the client |
| `schedule` | `schedules.<schedule ID>` | The schedule's ID, which `schedule.list` reports |

Resolve run preferences against the run’s command ID, the registered root for that command and the requesting client or schedule. Use the runtime’s records of those identities. Never take a scope from an input, the observing client, a new enrollment under an old name or a title. An occurrence belongs to its schedule even if a client created it. A step uses the child command and its folder, carrying the originating request’s client or schedule through the flow. Skip any scope with no matching identity. After a reload, use one consistent read for each decision, including the caps for all clients at a dispatch.

Inside a scope's entry a key keeps its section: `commands.<id>.notifications.when_a_run_finishes`. A key whose `scopes` hold no `global`, such as a folder's `path` or a client's `capabilities`, appears only in its scope's entries, directly. A key in a scope its `scopes` don't name, and an entry naming a command, folder, client or schedule the runtime doesn't know, are problems, and their lines are not applied. The one exception is a folder entry that gives a `path`: it asks to add that folder, and is read under the name it gives.

The `folders` and `clients` sections also state decisions the person made in the app, which the runtime writes back ([below](#writes)): each registered folder's `path` and `registered`, and each connected client's `connected` and `capabilities`.

## Output folder proposals

No release reads this section of the file ([output-folders.md](output-folders.md)).

The [output section](output-folder-settings.schema.json) reuses only the existing safety keys `path` and `registered`. Activate this section in the catalogue and regenerate the file schema together with its reader. It never supplies run preferences. A name has the same spelling rules as a command folder name, in its own namespace. Expand a leading `~/` from the account home. Show the resolved absolute path for review.

- A new name with a valid path and no explicit false asks for an addition. If the leaf is missing show that adding creates it. No path means no new registration. A registered name with a different path reports `needs_the_app`. Removal and addition are separate decisions. Do not redirect the ID.
- An explicit false for an active name proposes removal even while the directory is unavailable. If a path is present it must match. A removed line, absent section, malformed value or ambiguous mapping cannot add or remove anything. Supersede the affected pending proposal on a later change. Decline once per unchanged proposal.
- One page covers the proposals from one read. Coalesce the path and registration lines for a name into one decision. Validate the whole resulting set and current file again before applying. Either direction requires presence. [Output decisions](../policy/decisions.md#output-folders) append the signed registration or revocation directly. No generic preference, `setting_change` or direct client write can decide it.
- On app registration write the path and true. On removal preserve the path and write false for an existing entry. If none exists, keep it absent. Apply the [write-back rules](#writes), preserving unrelated bytes and comments. A write-back conflict or failed write leaves the signed result effective and reports the problem. Never overwrite a concurrent edit or re-propose an unchanged stale line on restart.

## Precedence

Each key's catalogue `combine` says how values from several scopes give the value in force for a run, a command or a client:

- **`most_specific`, for preferences:** the command's value, then the folder's, the client's that requested the run or the schedule's, then the global value, then the default. A member the command file itself declares beats every setting.
- **`smallest`, for caps:** the smallest value of every scope that applies, so a run fits each cap. A scope's value above the global one has no effect and is reported.
- **`strictest`, for safety keys:** the strictest value of every scope that applies, in the direction the key's `strict` names (`lower`, `higher`, `true`, `false`, `add`, `remove`, or `unchanged` for a key every change of which loosens). The one exception is a per-command loosening, which applies to that command alone.

Loosening applies only globally or per command. A per-command loosening is bound to the command's approved version: it is recorded with the admission in force, shown on the command's next approval page, carried by the tap that approves that version and dropped by one that doesn't. In a folder, client or schedule entry, a safety value may only tighten; a looser one there is a problem and is not applied.

## Preferences apply on save

A preference's value in force is the one the latest read found, combined as above. A preference never changes what a command can reach.

## Safety values: the file asks, the chain decides

A safety key's value in force is its latest `setting_change` record on the signed chain for that key and scope, or the catalogue's default when there is none (`ARCHITECTURE.md` §4.6). Gates, previews, forecasts and schedules read only the value in force.

- **A line that tightens** applies at the read: the runtime appends the `setting_change` record with no presence, as a pause is recorded. It applies at every dispatch boundary after its commit and ends the pending confirmations whose basis it changes.
- **A tightening that deletes or cuts off waits.** For a key the catalogue marks `tighten_needs_presence`, a stricter value removes what can't be brought back from the file: shorter retention or `metadata_only` remove kept output, results and files, `registered: false` removes a folder, `connected: false` disconnects a client, and a capability taken out of `capabilities` withdraws it. Such a line is a pending change like a loosening, decided with one Touch ID, as a retention reduction in the app always was, and the value in force holds until then.
- **A line that loosens** becomes a pending change under Needs you, showing the key, its scope, the value in force, the value asked for and a sentence about what changes; for a key that decides what needs approval or presence, the sentence says it reaches commands not yet written. The value in force holds everywhere until the person approves it with one Touch ID, which appends the record. A loosening applies only to preparations made after its commit. Every safety key may be loosened this way.
- **The challenge binds** the key, the scope, both values and the number of the read the change came from, so a page for a line that has since changed can't be approved. `settings.pending` lists the pages and `decision.settings` answers one ([decisions.md](../policy/decisions.md#safety-values-the-settings-file-asks-for)); the store's `setting_lines` keeps each line's last value and its proposal across a restart ([transactions.md](transactions.md#setting-lines)).
- **Folders and clients.** A folder's `path` and `registered` and a client's `connected` and `capabilities` are decided by the records that register a folder, enroll a client and grant a capability, so no `setting_change` is recorded for them. Their value in force is what the records in force give: each registered folder's canonical path and `true`, each connected client's `true` and its capabilities in force, and `false` for a folder without a current registration of its kind and name or a client not connected. A line that differs from it is a pending change, whichever way it goes, and approving its page appends the records the app's own decision appends, checked as that decision checks them ([decisions.md](../policy/decisions.md#decisionsettings)):
  - an [output addition or removal](#output-folder-proposals) follows its own registration rules under `output_folders`;
  - a `path` for a command folder no root registers asks to add it, unless its entry says `registered: false`: a `root_registration` under the entry's name, of the folder as written, `~/` read from the account's home folder, which must exist;
  - `registered: false` for a registered command folder: the `revocation` of its registration, as `decision.remove_root` appends;
  - `connected: false` for a connected client: the `revocation` of its enrollment, as `decision.revoke_client` appends, stopping the flows it started;
  - a `capabilities` list other than the client's, unless its entry also says `connected: false`: a `revocation` of each capability granted apart it leaves out, then a `capability_grant` of each it adds.

  A line asking for what only the app does is not applied, with the problem `needs_the_app`: another path for a registered folder, `connected: true` for a client not connected, which only Connect in Overcoil does, and a `capabilities` list that removes a capability the client's connection granted, adds one granted apart that a client may not ask for, such as `runs.without_approval` ([decisions.md](../policy/decisions.md#requests)), or names a client not connected. For a connected client's `capabilities`, the problem names as `other` the first capability the line adds that only the app grants, or else the first it removes that only the app withdraws.
- **One page per read.** There is at most one pending change per key and scope. The changes one read finds that wait for Touch ID are one page, each on its own line, approved or declined together. The Touch ID dialog never rises by itself for it.
- **A proposal fires only when its line changes.** The runtime keeps, per safety key and scope, the value it last read. A line that changes to a value other than the one in force proposes it; a line that changes back to the value in force withdraws the pending change, which is then `superseded`; a line that changes to a third value supersedes the pending change with a new one. A declined value isn't asked about again until the line changes.
- **A line that stays loose after a decline** is reported as declined, and the runtime never rewrites it.
- **Lockdown.** While the chain is in lockdown, pending changes wait and nothing is decided. After a re-trust the records stay. After a reset or with a new key, every safety key starts from its default, and each line of the file is read as new: a stricter one applies, a looser one waits.

## Validation

At each read every line is checked, and each failure is a problem `runtime.status` reports with its key, its line and its reason:

- **A key the catalogue doesn't name** is ignored, with the nearest catalogue key as a suggestion.
- **A value its type refuses** (wrong type, out of range, not among its values, over its bound) is not applied: a preference takes its default, a safety key proposes nothing. A cap of 9 for a range of 1 to 8 is not 8.
- **A key in a scope it doesn't take, or naming what the runtime doesn't know,** is not applied.
- **A safety line looser than the global value in a folder, client or schedule entry** is not applied.
- **A folder's or client's line asking for what only the app does** is not applied ([above](#safety-values-the-file-asks-the-chain-decides), folders and clients).
- **Rules between keys**, checked against the values in force once the line's own value is valid: `presence.dialog_seconds` at most `presence.challenge_seconds` less 10, and `presence.challenge_seconds` at most `confirmations.lifetime_seconds`, so a Touch ID answer is never too late for its dialog or its confirmation ([presence.md](../policy/presence.md#how-a-decision-carries-presence)); `runs.capture_per_stream` at most an eighth of `retention.output_budget`. A value that breaks one is not applied, and the key keeps the value it had.

Nothing stops or waits because of the file.

## A broken file

- **A safety key** whose line is absent, invalid or unreadable proposes nothing, and its value in force holds. Going back to the default is a line with the default value, which proposes like any other change. An agent that empties the file undoes nothing.
- **A preference** whose value is invalid takes its default. A whole file that can't be read, isn't YAML in the format's subset ([parsing.md](../format/parsing.md#yaml-subset)), isn't a mapping or is over 256 KiB keeps the values of the last good read, with the problem reported; the defaults apply only while no read since the runtime started was good. A file being written keeps the last good read until its save settles.
- **Bounds inside the file.** A list holds at most its key's `max_items`, a text value at most its `max_bytes`, and a scope section at most 256 entries, so one key can't use up the file.
- **An absent file** is no problem: every key is at its value in force, the defaults for preferences.
- While the runtime reports a problem, the menu's Needs you says how many lines aren't applied and opens a page listing each with why ([core-screens.md](../design/core-screens.md#the-settings-files-problems)).

## Writes

The runtime is the only writer besides the person and their agent. Every write is a managed edit that leaves every other byte: the runtime reads the file, makes its change, and replaces the file only when it still holds what was read, writing the whole file beside it and renaming it into place, keeping its permission bits; otherwise it reads again and makes the change again.

- **Setup** writes the file when none exists, as the person's `decision.setup` or `decision.register_root` with `settings_file` asks ([decisions.md](../policy/decisions.md#decisionsetup)): the [compact file](#the-file-an-earlier-release-wrote) with this three-line header instead, and no `agent.use` line until setup writes the agent the person picked or the first agent it connects. The startup update replaces either intact compact header with the full one and adds the blocks.

  ```yaml
  # Overcoil settings. You or your agent can edit this file.
  # Preferences apply on save. Changes that loosen safety, delete kept
  # data or cut off access require Touch ID in Overcoil.
  ```
- **An update**, which the runtime makes each time it starts, adds each top-level key the file lacks, with its block, after the last key of its section, or a new section at its place in the catalogue's order, and changes no value and no line the person wrote. A safety key is added at its value in force, so the read that follows records and asks for nothing, and a preference at its default; a key with no default, such as `agent.use`, one whose `default_today` the runtime still uses and one the catalogue marks `unread`, since nothing reads it, get no line. Nothing is added in lockdown, when the chain can't be read, or when no file is there. A changed default applies only to new files and missing keys. A line stating an earlier default keeps its value.
- **The app's own controls** change one preference line each with `settings.set` ([decisions.md](../policy/decisions.md#preferences-the-app-writes)).
- **Write-back.** A safety decision the person makes in the app is written into the line that states it: a folder registered or removed (`decision.register_root`, `decision.remove_root`, `decision.register_output_folder`, `decision.remove_output_folder`), a client connected or disconnected (`decision.enroll_client`, `decision.revoke_client`), setup's folder and connections (`decision.setup`), a capability granted or withdrawn (`decision.grant_capability`, `decision.withdraw_capability`), retention changed (`decision.retention`) and a settings page approved (`decision.settings`). The runtime writes each key and scope whose value in force the decision moved, as it is in force after it:
  - a folder registered: its entry's `path`, written with `~/` below the home folder, and `registered: true`;
  - a folder removed: `registered: false` in the entry the file has, which keeps its `path`, written with the path the folder had when the entry has none, so the entry still reads; a folder the file names nowhere stays out of it;
  - a client connected: its entry's `connected: true` and its `capabilities` as a flow sequence; a capability granted or withdrawn: its `capabilities`; a client disconnected: `connected: false` in the entry the file has, and its `capabilities` line goes, since a client not connected holds none;
  - a top-level safety value: its line, at the value in force; a line the file lacks stays absent while that value is the default;
  - a value in a command's, folder's, client's or schedule's entry: its line, or no line once the entry has no value of its own.

  A line that already states the value is left as written, a path that reads as the same folder and a list with the same items in another order included. A line the runtime adds goes after the last member of its mapping, or, for a section the file lacks, after the last section the catalogue puts before it, with its block: a top-level key's, a folder's or client's own key's the same without the `Default` line when the key has no default, as a folder's `path` and a client's `capabilities` have none, and an override in a scope's entry the override's block with `Set to <value>: you decided this in Overcoil.`, which a later write-back rewrites with the line's new value while it is still that block. A command's entry it adds has the comment naming the command's title and file. A line it removes takes the block the runtime writes for it along; every other comment stays. The line then states the value in force, so the read that follows judges it equal and proposes nothing, and a pending change for that key and scope is superseded. A recovery writes nothing back: after a reset every line is read as new. Nothing is written back in lockdown, for a runtime that reads no file, or when no file is there.
- **A write-back that fails** (the file unreadable, not YAML in the subset, a parent that isn't a block mapping, larger than 256 KiB with the line, or the write refused) keeps the decision, and nothing waits on the file. Each line the runtime couldn't write is the problem `not_written_back` in `runtime.status`, with no proposal, until the next write-back that succeeds, after another decision or at the runtime's check of the file every 30 seconds, writes it, while the line still holds what it held when the write failed; a line the person changed since is theirs, and is left. The lines are held in memory, so after a restart the file's line differs from the value in force with no proposal, as any line that didn't change does.
- **The file an earlier release wrote** ([below](#the-file-an-earlier-release-wrote)): the first update that reads one adds the blocks of the keys it holds and replaces its header, the comment lines that release wrote, byte for byte, with the current header.

## Retiring preferences

No release takes a preference the catalogue marks `retire` out of the file: each still has its line and changes nothing.

An inactive preference has no consumer beyond reading, reporting or generating its line. The catalogue gives the reason to explain for each one. A scope that never worked on an otherwise active key is retired only at that scope. Preserve these uses:

- `limited_to: global` keeps both Fix with selectors at the top level. Keep custom command and folder overrides as unapplied text. Never lift an override to the top level.
- `limited_to: validation` keeps the existing [timing comparison](#validation) for `presence.dialog_seconds`. Its value participates in validation only. The presence adapter retains its own bound.
- The signed command decision for parallel runs remains authoritative ([decisions.md](../policy/decisions.md#decisioncommand_settings)). No preference is converted to a grant or a signed decision.

On retirement remove the preference from the active keys, generated schema, new files and setup help. Keep its historic dotted name, reason and exact generated forms for recognizing earlier files. A retired name is never reused. A retained line has no effect. Report its path, line and retirement reason on the settings problems page and through `runtime.status`. Give it no nearest-key correction or approval request. Keep unknown keys distinct.

1. Use the same guarded startup edit as [other writes](#writes). Match only an unambiguous block mapping at its original path with the complete generated comment block, indentation, spelling and old default intact, including quotes. Remove that block and line together. A default alone proves nothing. A release that emitted no default provides no match.
2. Preserve any changed value, extra or edited comment, trailing comment, scoped entry, flow mapping, ambiguous parent or duplicate. Leave unrelated bytes and line endings intact. Never erase the parent mapping’s other entries. If the last removal would leave an invalid or ambiguous parent, preserve the block unless the entire generated section can be removed intact.
3. Refresh only a byte-matched generated header or comment. The header that advertised unavailable settings commands is replaced independently of all other comments, preserving LF or CRLF. Explain each working key’s real default, supported scopes, example, reason and safety effect. Do not rewrite personal explanations.
4. Reparse the candidate, verify all surviving decisions and settings and enforce the file bound before atomic replacement. Leave a broken, oversized, unreadable or untrusted file untouched. A concurrent edit requires a fresh read. An interruption leaves the old file or the complete new file. A second update of the same file changes nothing. No change to generated bytes can trigger a new approval, delete kept data or withdraw access.

## What agents get

Read the settings file and its comments directly. `runtime.status` reports the read and its problems. The catalogue’s `fixed` list explains which values are outside the file. Preserve personal comments. Change safety values only when asked, explain when a Touch ID page waits and never ask again for a declined value.

## What a key means

Each key's catalogue entry is its meaning. These add what a comment can't hold:

| Key | Means |
|---|---|
| `notifications.when_a_run_finishes` | `all` requests a [finish notification](../policy/decisions.md#notifications) for every eligible end. `failures`: a run posts only when it didn't end well: its process didn't succeed, or its routine reported its task incomplete or failed, or its required result file is missing or unreadable. `none`: no run posts on finishing; the menu bar still shows how it ended |
| `notifications.when_a_run_finishes` and `notifications.when_something_needs_you` together | At `none` and false at the file's top level, the person wants no notifications: the menu has no row about macOS not allowing them, and `runtime.status` doesn't count it ([core-screens.md](../design/core-screens.md#the-menu)). A line that turns finishes on for one command, folder, client or schedule doesn't change that |
| `notifications.when_a_run_reports_findings`, `notifications.sound` | Resolve separately from finishes. Apply the [posting rules](../policy/decisions.md#notifications) once per end |
| `runs.at_the_same_time`, `runs.queue_limit` | [Running and admission limits](../policy/decisions.md#the-running-cap) |
| `runs.keep_mac_awake` | [One assertion](../policy/decisions.md#keeping-the-mac-awake) shared by the processes asking for it |
| `runs.stop_grace_seconds` | [Stopping a run](../environment/baseline.md#stopping-a-run) outside services, recovery and shutdown |
| `runs.disable_cancels_running` | [Cancellation after disabling or archiving](../policy/decisions.md#decisiondisable_command) |
| `runs.request_dedup_hours` | [Deduplication window](../protocol/envelopes.md#request-ids-and-deduplication) |
| `runs.capture_per_stream` | [Output truncation](../protocol/envelopes.md#output-data) after redaction |
| `menu_bar.show` | Hidden, the decision window still opens when something needs the person, and opening Overcoil from the Finder shows the icon until the app quits |
| `menu_bar.shortcut` | Opens the menu from any app, as a click on the icon does, and closes it while it shows ([core-screens.md](../design/core-screens.md#the-menu), [decision 0043](../decisions/0043-open-the-menu-by-a-shortcut-and-by-link.md)). The app registers it with macOS, which asks for no permission, while the icon shows, so with `menu_bar.show` false it does nothing. A shortcut another app registered first stays that app's: Overcoil keeps working without it, shows nothing and writes one line to its log, and tries again when the value changes or the app starts again. `none` registers nothing |
| `menu_bar.open_at_login` | Whether the app registers its own login item and opens at login, windowless ([decision 0015](../decisions/0015-host-the-menu-bar-extra-in-the-app-as-a-login-item.md)). The app compares it with what macOS reports for its login item when it starts, and again whenever a `runtime.status` read brings a changed value. It registers or unregisters the item when the two differ. A registration macOS refuses isn't tried again until the value changes, and an item the person switched off in Login Items stays as they left it |
| `appearance` | `system`: the app's windows and menu follow the Mac's light or dark appearance, and change with it. `light` or `dark`: they always draw that one ([visual-system.md](../design/visual-system.md#appearance)). The menu's Appearance switch writes it |
| `agent.use`, `agent.open_in` | Only their global values name Fix with's default target ([fix-handoff.md](../policy/fix-handoff.md#targets)): `claude-code` and `terminal` is Claude Code in the terminal, `codex` and `app` is the ChatGPT app. Absent or invalid, `agent.use` makes a hand-off ask, and a target that isn't installed makes Fix with's button open its menu |
| `agent.terminal` | `default` is the person's default terminal, detected at each use ([fix-handoff.md](../policy/fix-handoff.md#the-terminal)); a named terminal that isn't installed opens Terminal |
| `app.decision_window_opens_itself` | True, the window opens itself, without the keyboard, at each page no read before listed, unless the person is in the middle of another page, and an open window adds it to its pager; a page already listed, seen or dismissed never opens it again. False, the default, only the person opens it: a Needs you row, a notification or a link. With `menu_bar.show` false the window always opens itself, whatever this says, so something waiting is always seen |
| `presence.*` | Which decisions each key takes Touch ID off or adds it to, and the assertion's checks, are [presence.md](../policy/presence.md#what-the-settings-file-changes)'s |
| `confirmations.lifetime_seconds`, `confirmations.drop_on_screen_lock` | How a confirmation ends by them is [decisions.md](../policy/decisions.md#when-a-confirmation-ends-without-an-answer)'s; a longer lifetime applies only to confirmations raised after it |
| `secrets.replacing_needs_approval` | True for a command whose approval grants a secret, replacing that secret's value revokes the approval in force first ([approval.md](../policy/approval.md#saved-secrets)) |
| `scheduling.pause_after_interrupted` | How many runs of a command in a row end `interrupted_unknown` before the schedule of the last one pauses ([schedules.md](../scheduling/schedules.md)) |
| `retention.*` | The limits of [retention.md](retention.md#limits), each with the person's retention decisions in the app as its records too: the latest record of a scope decides, and the job removes nothing until the record of a stricter value exists |
| `catalogue.skip_dependency_folders` | False in force for a folder, the catalogue's scan reads its dependency, build and version-control folders too, every name in its default list; a managed write still never creates a file in one ([operations.md](../protocol/operations.md#proposals-and-examples)) |
| `protected_locations.extra` | Each folder is held to the protected locations' rules as [baseline.md](../environment/baseline.md#protected-locations) states for a folder the person adds |

Notifications are posted by the helper and opened as `ARCHITECTURE.md` §9.5 states; a notification never carries a run's inputs or output. Integrity lockdown, missing Full Disk Access and a stopped runtime are shown whatever the file says.

## The file an earlier release wrote

Setup in an earlier release wrote this file, with `agent.use` added by its connect step; the first update that reads it replaces its first three lines with the current header and adds the blocks:

```yaml
# Overcoil settings. You or your agent can edit this file.
# Folders, secrets, connections and how long history is kept
# are not here: those take Touch ID in Overcoil.

notifications:
  when_a_run_finishes: failures    # all, failures or none
  when_something_needs_you: true

runs:
  at_the_same_time: 4
  keep_mac_awake: false

menu_bar:
  show: true
  open_at_login: true

appearance: system    # or light, dark

agent:
  use: claude-code        # or codex
  open_in: terminal       # or app (the Claude / Codex desktop app)
  terminal: default       # default | terminal | iterm | ghostty | kitty | warp

fix_failed_runs:
  ask_each_time: false
```

The trailing comments that release wrote stay, since the person may have edited them.

## What stays out of the file

- **Secret values,** and the list of what is saved: a value never leaves the keychain except into a run, and saving, replacing and deleting one take Touch ID in the Secrets window (`ARCHITECTURE.md` §8.4).
- **Values that can't safely change**, the catalogue's `fixed` list, each with its reason. A line naming one is an unknown key.
- **Defaults in the approved fingerprint** remain the format’s ([digests.md](../format/digests.md)). Changing settings writes no command definitions and changes no executable digest. An old authoring line cannot change a command, existing or new.
- **Schedules,** which are in each command's own file, approved with its version ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)).

## Schedule references

The [catalogue](settings.json) defines `git.morning_sync.enabled` and `git.morning_sync.time`, and no release reads either: Overcoil syncs no folder, whatever they say.

