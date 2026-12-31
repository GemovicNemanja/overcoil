# Operations

This document states what each operation does. [operations.schema.json](operations.schema.json) defines every operation's parameters and result and every event's data, and [envelope.schema.json](envelope.schema.json) defines which operations carry a `request_id`. [fixtures/examples.json](fixtures/examples.json) holds a request and response for every operation, and [fixtures/flows.json](fixtures/flows.json) for the operations flows add.

## Rules for every operation

- **Endpoints.** Every operation here is served on the protocol endpoint and, to the app principal, on the approval endpoint. Human-decision operations exist only on the approval endpoint and belong to the `policy` area.
- **Capability.** Each operation names the capabilities that allow it ([principals.md](principals.md#capabilities)); any one of them suffices. "None" means every authenticated session may call it.
- **Common errors.** Besides the errors listed for it, any operation can return `invalid_envelope`, `invalid_params`, `unknown_operation`, `session_not_ready`, `session_busy`, `runtime_starting`, `shutting_down` and `internal_error`, `capability_denied` when it needs a capability, and `too_large` when its response is too large for a frame ([transport.md](transport.md#framing)). [errors.md](errors.md#choosing-the-code) gives the order of checks.
- **Side effects.** Operations that read have no side effects and can be repeated freely. Operations that write or request work say what they change. The deduplicated ones are idempotent per request ID ([envelopes.md](envelopes.md#request-ids-and-deduplication)).
- **Command references** accept a command ID, `root/path.md`, `root/name` or a bare name (`ARCHITECTURE.md` §3.1). No match is `command_not_found`.
  - A reference in the form of a command ID names that ID. Otherwise the text before its first `/` names a root, and the rest is a path inside the root when it ends in `.md`, or a command name when it doesn't. A reference without a `/` is a bare name. A root name holds no `/` (`root_name` in [operations.schema.json](operations.schema.json)), so root registration refuses a name with one and the text before the first `/` is always a whole root name. A name is a lowercase slug, so it never ends in `.md`, and the forms never overlap.
  - A path names the file at exactly that path, `/`-separated and compared as bytes: the entry `command.list` lists with that `source`, whatever its catalogue state. A root holds one entry per path, so a path is never ambiguous. When other files claim the same ID, the path resolves to all of them, as that ID would.
  - A bare name matching commands in several roots is `ambiguous_command`.
  - A path can name a file that declares no ID, such as an invalid one. `command.show` and `command.source` serve it, and `command.revisions` and `history.list` find nothing for it, since nothing is recorded under a file without an ID. Every other operation acts on a command's identity and answers `command_not_found` for it, as for no match.
  - A file of either format version is named the same way: a valid version 2 file, a flow, a work command or a service ([runners.md](../format/runners.md)), carries the ID and name it declares, and a name it shares with a file of the other version is as ambiguous as any.
  - A version 2 work command is requested as a version 1 command is: [`run.request`](#runrequest) binds its inputs against its declarations, and its run passes every gate a version 1 command's run passes. [`run.preview`](#runpreview) describes it, and `example.put` and `verify.request` take its cases, version 2 cases included ([examples.md](../results/examples.md)). `example.put` refuses a service as `verify.request` does, `invalid_params` with reason `service_only`, since no verification runs one. A flow's saved cases are flow cases ([examples.md](../results/examples.md#flow-cases)).
- **Command summaries.** A result that names a command by a `command_summary` gives its ID, its root's name, its name and its `title`, the title its file declares, which is the author's statement and never a resolved fact.
  - The summary of a run's command carries the title the run was requested under: the file's title at the revision the run names, its `full_file_revision`, recorded with the run when it was requested. The run keeps it after its file changes or leaves the catalogue, so a client names a run of a removed command by the title it ran under. These are the `command` of [`run.status`](#runstatus)'s run, of [`run.request`](#runrequest)'s result and of a run [`run.pending`](../policy/decisions.md#runpending) lists, and the `flow` of an offer or a waiting step [`offer.list`](#offerlist) lists, which is its flow's run's.
  - Every other summary carries the title the catalogue holds for the command when the operation is served. A flow [`command.dependents`](#commanddependents) lists whose file is gone while its approval is in force takes its title, as it takes its name, from the revision that approval admitted.
  - `title` is null where neither is known: for a run recorded before the store recorded titles, unless the catalogue still held that run's revision when the store was migrated ([migrations/0025.sql](../storage/migrations/0025.sql)); for a run of a file the catalogue remembered without a revision; and for a child composition doesn't resolve.
- **Visibility.** A resource the principal can't see is reported exactly like one that doesn't exist.
- **Lists** page as [envelopes.md](envelopes.md#pagination) describes, in the order each operation states.
- **Author statements and resolved facts.** Results keep what the author wrote apart from what the runtime resolved, and never present an author statement as verified (`ARCHITECTURE.md` §4.8).
- **Payloads another area owns** are carried unchanged ([README.md](README.md#payloads-owned-by-other-areas)).

## Integrity lockdown

While the policy chain is in lockdown ([chain.md](../policy/chain.md#lockdown)), the protocol endpoint serves `session.hello` and `runtime.status` and answers every other operation with `integrity_lockdown`, its `details.cause` naming the cause, whatever the session's state after its hello: `session.authenticate` included, so a client learns about the lockdown rather than `client_not_enrolled`. `runtime.status` needs no authentication then, since no enrollment verifies. The app principal on the approval endpoint keeps reading what the store holds, so the person can review it before recovering; the human decisions there follow [decisions.md](../policy/decisions.md#where-they-are-served). Once a person recovers, every operation is served again.

## Command families

| `ARCHITECTURE.md` §9.2 family | Operations |
|---|---|
| `check`, `format` | None: offline in the CLI ([cli.md](cli.md#offline-commands)) |
| `list`, `show` | `command.list`, `command.show`, `command.source`, `command.revisions`, `command.graph`, `command.dependents` |
| `new`, `edit`, `adopt` | `proposal.create`, `proposal.update`, `proposal.adopt`, `proposal.archive` |
| `preview` | `run.preview` |
| `run`, `run status`, `run output`, `run cancel` | `run.request`, `run.status`, `run.output`, `run.watch`, `run.cancel`, `run.steps` |
| `offers` | `offer.list` |
| `schedule list`, `schedule show` | `schedule.list`, `schedule.show` |
| `results`, `artifacts`, `state`, `examples`, `verify` | `result.get`, `artifact.list`, `artifact.read`, `state.list`, `state.read`, `example.list`, `example.put`, `example.remove`, `verify.request`, `verify.status` |
| `history`, `problems`, `repair` | `history.list`, `problem.list`, `problem.show`, `repair.build`, `repair.get` |
| `review`, `root`, `profile`, `secret`, `client`, `request` | `app.open`, `root.list`, `profile.list`, `profile.show`, `secret.list`, `secret.import`, `secret.add`, `client.list`, `client.enroll.begin`, `client.enroll.status`, `request.create`, `request.status`, `profile.save`, `profile.delete` |
| `export` | `export.status`, `export.raycast` |
| `key record`, which the Stream Deck plugin sends ([stream-deck.md](../export/stream-deck.md#reaching-the-runtime)) | `key.record` |
| `retention`, for the retention the app's settings reduce (`ARCHITECTURE.md` §8.5, §9.1) | `retention.show` |
| `doctor`, `log` | `doctor.report`, `doctor.probe`, `log.read` |
| `serve` | None: it runs the runtime |
| `mcp` | The `mcp` area maps its tools onto these operations |
| Every client | `session.hello`, `session.authenticate`, `runtime.status`, `events.watch`, `subscription.cancel` |

## Sessions and clients

### `session.hello`

Opens a session and negotiates the protocol version ([transport.md](transport.md#version-negotiation)). It is the first frame on every connection, and its request and response keep their version 1 shape in every version. On the protocol endpoint the result carries the challenge for `session.authenticate`; on the approval endpoint, after the code-signature check, it carries the app principal. The runtime refuses callers inside a run here ([principals.md](principals.md#nested-runs)).

- **Capability:** none; first frame only.
- **Errors:** `incompatible_runtime`, `nested_runs_unsupported`, `approval_channel_rejected`.

### `session.authenticate`

Proves that the session holds a principal's key ([principals.md](principals.md#session-authentication)). A session authenticates once; after the third failed attempt the runtime closes the connection.

- **Capability:** none; greeted sessions on the protocol endpoint only.
- **Errors:** `client_not_enrolled`, `enrollment_pending`, `enrollment_rejected`, `enrollment_expired`, `client_revoked`, `authentication_failed`, `integrity_lockdown`.

### `runtime.status`

Reports the runtime's version, state, integrity, latest Full Disk Access check and run counts, for `doctor` and for clients that explain problems. `state` is `shutting_down` from the moment the runtime stops or a person drains it for an uninstall or update ([decisions.md](../policy/decisions.md#draining)). In lockdown, `lockdown` names the cause and when the runtime observed it; it is null otherwise, and `runtime.changed` carries the same member. `full_disk_access` is what the runtime's latest check found, `granted` or `missing`, and `unknown` while none has run or when this runtime can't check, as a runtime outside the helper's bundle can't. Reading it checks again when the latest check, whatever made it, is 5 seconds old or more, or the runtime's clock reads earlier than it, and otherwise makes none, so a grant reaches the app even when the privacy daemon does not announce it while a burst of reads probes at most once in 5 seconds; a check that finds the grant changed raises or clears the `full-disk-access` attention item as any other check does, before `attention_items` is counted ([gates.md](../policy/gates.md#full-disk-access)). `notifications` is where the runtime helper's notification settings stand: `authorized`, `not_asked` while nobody has answered the one request and none was sent, `asking` while the request the helper sent waits for the person's answer, `refused` when the system answered the latest request with an error while its settings still read unanswered, as when it refuses one without showing its prompt, `off` when the person turned them off or allowed only a delivery that shows nothing, and `unavailable` when this runtime is not the helper; only `authorized` posts ([core-screens.md](../design/core-screens.md#notifications)). With the `notifications` parameter `read`, its default, the status reads the settings again without a dialog. With `last_read` it reads nothing and reports them as the runtime last read them: at its start, for a status that read them, before a post, or for `decision.request_notifications`. A client that reads the status on a timer passes `last_read` except while it shows the settings to the person, since every read leaves its lines in the system log and the settings change only when the person changes them; the helper reads them again before each post whatever a status read ([decision 0009](../decisions/0009-post-from-the-helper-and-open-items-by-url.md)). `attention_items` counts what needs the person: the runs waiting for confirmation, the helper's open notification items, and one more while `notifications` is `off`, `not_asked`, `asking` or `refused`, unless the settings file has both `notifications.when_a_run_finishes` at `none` and `notifications.when_something_needs_you` at false at its top level ([core-screens.md](../design/core-screens.md#notifications)). `runs` counts the runs past the dispatch boundary and the runs waiting for it, beside the limits in force: `running` the runs that take a place in the running limit ([transactions.md](../storage/transactions.md#dispatch), step 4), `serving` the services' runs past their boundary, which take none and are counted apart ([flows.md](../policy/flows.md#conflicts-and-exclusive)), and `queued` the runs in `queued`; `running_limit` is the global running cap in force, the settings file's `runs.at_the_same_time` ([decisions.md](../policy/decisions.md#the-running-cap)), or the default of `ARCHITECTURE.md` §5.6 while the file gives no valid one, and `queue_limit` is the global `runs.queue_limit`. A lower client cap can leave work queued while the global count is below its limit. `keep_awake` is "Keep this Mac awake while a step runs": `on` while the global `runs.keep_mac_awake` is true, and `holding` while the runtime holds the power assertion that keeps the Mac out of idle sleep ([decisions.md](../policy/decisions.md#keeping-the-mac-awake)). `settings` is the settings file as the runtime holds it ([settings-file.md](../storage/settings-file.md)): the value in force of every member reported nowhere else, which the app reads for the menu bar icon, its login item, its appearance and the agent Fix with hands a run to; `problems`, each of the file's problems with its member, its line and its reason, empty when there are none, an absent file included; `read`, the number and time of the latest read, so an agent that saved the file can tell that the runtime read its save; and `in_force`, the read whose preferences are in force, which is `read` unless that read found the whole file broken, and null while no read since the runtime started was good. A runtime that reads no settings file, one started with a support folder other than the account's own, reports every default and no problem.

- **Capability:** none; in lockdown, greeted sessions too ([above](#integrity-lockdown)).
- **Errors:** none beyond the common ones.

### `client.enroll.begin`

Starts enrolling the calling client ([principals.md](principals.md#enrollment)), or, sent by the app on the approval endpoint, Raycast ([principals.md](principals.md#connecting-raycast-in-the-app)), an agent host's MCP server ([principals.md](principals.md#connecting-an-agent-host-in-the-app)) or the Stream Deck plugin ([principals.md](principals.md#connecting-the-stream-deck-plugin-in-the-app)). It creates a pending principal with the capability set [capabilities.json](capabilities.json) proposes for the claimed kind, which the app reads with its pairing code from `client.pending`. Each call creates a new pending enrollment, so it isn't idempotent. The name `app` is reserved and refused with `invalid_params` at `/params/name`; claimed information over 4 KiB serialized is `too_large` at `/params/claimed_info`. On the approval endpoint the kind and the name are one of exactly four pairs: kind `raycast` with name `raycast`, kind `mcp` with name `claude-code` or `codex`, and kind `stream_deck` with name `stream-deck`. Any other kind is `invalid_params` at `/params/kind`, a name its kind doesn't pair with is `invalid_params` at `/params/name`, and in integrity lockdown the request is `integrity_lockdown` there too, since it writes.

- **Capability:** none; greeted, unauthenticated sessions on the protocol endpoint, and the app principal on the approval endpoint.
- **Errors:** `already_exists`, `too_many_enrollments`, `too_large`, `integrity_lockdown`.

### `client.enroll.status`

Reports a pending enrollment's state to the holder of its key. With `wait_ms`, the runtime holds the response while the state is `awaiting_person`, until it changes or the time passes. An enrollment past its expiry reports `expired`. `principal` is the enrolled principal once the state is `approved`, and null otherwise; `note` is the note the person left when rejecting it, or null.

- **Capability:** none; greeted or authenticated sessions.
- **Errors:** `not_found` (resource `enrollment`), `authentication_failed`, `integrity_lockdown`.

### `client.list`

Lists enrolled, pending and revoked principals, ordered by creation time, then principal ID. Keys and proofs never appear. The app principal, which has no enrollment, and principals whose enrollment was rejected or expired are not listed. A pending principal carries the proposed capabilities and no writable roots; an enrolled or revoked one, what its latest enrollment record granted, and, while it is enrolled, every capability granted apart that is in force ([principals.md](principals.md#capabilities)). `capability_grants` names each of those granted capabilities with `recorded_at`, when the chain recorded its grant, and is empty for a pending or revoked principal. `last_seen_at` is when the principal last authenticated a session or sent a request on one since the runtime started, or null when it hasn't; the runtime keeps it in memory only, so a restart clears it, and a pending principal's is null.

- **Capability:** `catalogue.read`.
- **Errors:** `invalid_cursor`.

### `request.create`

Asks the person for a decision the principal can't make, which waits in the decision window until the person answers or declines it ([decisions.md](../policy/decisions.md#requests), [decision 0027](../decisions/0027-place-what-the-main-window-held.md)). `kind` names the decision and `decision` holds it in the form its answering operation takes it, without presence. The runtime checks it as that operation checks its parameters and references, without presence and without deciding anything, records the request as `pending`, and answers with its ID and state. It appends no policy record and changes nothing any principal may do.

| `kind` | What the principal may ask for | Capability |
|---|---|---|
| `profile_save`, `profile_delete` | A change to a profile some approval in force names, which the principal can't make with [`profile.save`](#profilesave-profiledelete) | `proposals.write` |
| `grant_capability` | A capability [capabilities.json](capabilities.json)'s `granted_by_decision` lists for the principal's own kind, for itself, when its enrollment holds what the entry `requires`; another principal, kind or capability is `invalid_params` at `/params/decision`, and a grant already in force is `already_exists` | Any; the entry decides |
| `artifact` | Deleting or protecting an artifact of a run it can read with `artifact.list` | `runs.observe_own` or `runs.observe_all` |
| `state_reset` | Emptying the routine state of a command whose file is in a root it may write | `proposals.write` |
| `register_root` | Registering a folder as a command root, in `decision.register_root`'s `decision` form | `proposals.write` |
| `retention` | Reducing how long run history is kept, globally or for one command, in `decision.retention`'s `decision` form | `proposals.write` |
| `secret_import` | Saving values from a file as secret slots, in `decision.secret_import`'s `decision` form; [`secret.import`](#secretimport) makes the same request | `proposals.write` |
| `secret_add` | None here: a typed value's request carries its value, so only [`secret.add`](#secretadd) makes one, and a `secret_add` request here is `invalid_params` at `/params/kind` | `proposals.write` |

- **Its ID.** The result's `request_id` is the request's own ID, `client_request_id` in [operations.schema.json](operations.schema.json), which `request.status` takes and the person's decision names. It is not the envelope's `request_id`, which deduplicates this submission ([envelopes.md](envelopes.md#request-ids-and-deduplication)): a retry with the same envelope `request_id` answers the same request.
- **A profile request** names a profile some approval in force names; one that no approval names is `invalid_params` at `/params/decision/name`, since the principal changes it with `profile.save` or `profile.delete`.
- **What is checked.** References only, as the kind's own operation checks them: a run of an `artifact` request that the principal can't read is `run_not_found`, and a name it never admitted is `not_found`; content already gone is refused when the person answers. A `state_reset` request's command must be listed in a root the principal may write, or it is `command_not_found`. A `register_output_folder` request must pass the addition checks without creation or issuance of an ID. Repeat them on review and acceptance. A `register_root` request's root is checked as the registration checks it, its name, its path and the registered roots, without drawing a root ID; the root ID is drawn when the person answers. A `retention` request's limits are checked as `decision.retention` checks them, so it only ever reduces what is kept. A `secret_import` request's file and entries are checked as `decision.secret_import` checks their shape, and nothing is read from the file: the runtime reads it only once the person approves.
- **One request per decision.** A pending request of the same principal with the same kind and decision answers with that request, and at most 8 requests of one principal are pending at once; beyond that, `too_many_requests`.
- **It expires 7 days after it is made** ([decisions.md](../policy/decisions.md#requests)). An expired request decides nothing, and the principal may ask again with a new request.
- **In integrity lockdown** it is `integrity_lockdown`, since it writes.
- **Capability:** the one the kind's row names. **Deduplicated.**
- **Errors:** `invalid_params`, `already_exists`, `too_many_requests`, `command_not_found`, `ambiguous_command`, `run_not_found`, `not_found`, `integrity_lockdown`.

### `request.status`

Reports one of the principal's own requests: its kind, the decision it holds, its state, `pending`, `decided`, `declined` or `expired`, when it was made, when it expires or ended, the person's note when it was declined, and for a decided `secret_import`, each entry that gave no value, by index, slot and reason, never a value. A request of another principal is `not_found` like one that doesn't exist.

- **Capability:** none.
- **Errors:** `not_found` (resource `request`).

### `subscription.cancel`

Ends a subscription the session opened. The runtime sends its `subscription.ended` event, with reason `cancelled`, before the response.

- **Capability:** none.
- **Errors:** `not_found` (resource `subscription`).

## Catalogue

### `command.list`

Lists catalogue entries, including invalid and unavailable ones, so problems stay visible (`ARCHITECTURE.md` §8.1). The catalogue never reads a trash folder: a directory named `.trash`, where Obsidian keeps deleted notes, or `.Trash`, where macOS does, compared as bytes, at any depth below a root and whatever the settings file says about dependency folders, so a file in one is no entry and a change inside one reconciles nothing. A folder named `trash` without the dot is read like any other. An archived command, whose review state is `archived`, is not a problem to repair but one the person took out of use, so it is listed only when `archived` is true or `review_states` names `archived`. Filters combine: an entry must match every given filter, carry every given tag, and match `query` case-insensitively in its name, its title or one of its tags. Order: root name, then command name, then ID. `last_run` is the latest run the principal can observe. Its `findings` is true when that run's stored result flags findings ([result-file.md](../results/result-file.md#flagged-findings)). Its `task_outcome` and `rejection_code` are that run's, as [`run.status`](#runstatus) reports them, so a list tells a run whose routine reported its task incomplete from one whose routine reported it complete without reading each run.

- **Capability:** `catalogue.read`.
- **Errors:** `invalid_cursor`.

### `command.show`

Returns one command's catalogue state, author declarations, current diagnostics and static advisories. `diagnostics` are the `format` area's, then, for a valid file, the findings `check` adds ([checks.md](../environment/checks.md)), then the runtime's own warning `secret_slot_missing` for each variable whose slot its `env` names and the store holds no slot of that name for, which [`secret.list`](#rootlist-profilelist-profileshow-secretlist-exportstatus) would list, with `field` `/env/<variable>` and spanning that `env` member's key, each located in the command's source; they are warnings and notes, and grant and deny nothing. `advisories` are the notes [advisories.md](../format/advisories.md) finds in a valid file's text, in its order, each span located in the command's source; an invalid file has none, and a credential-looking literal's `subject` is null, so the response never repeats its value. They grant and deny nothing. **The review is bounded,** so a 1 MiB file's review fits a frame ([transport.md](transport.md#framing)): `diagnostics` holds at most the first 100 with each `code`, and `advisories` at most the first 100 of each `kind`, each in its order. `diagnostics_omitted` and `advisories_omitted` count the ones left out by `code` and by `kind`, and are absent when none was. An advisory's `subject` is at most 256 bytes: a longer one ends at the last character boundary within them, with `subject_truncated` true, which is absent from a subject carried whole. A client never presents a list or subject the bound cut as complete. `changed_since_review` compares the current file with the last reviewed revision (`ARCHITECTURE.md` §9.1). The CLI converts string arguments with the declarations and schema digest this returns ([cli.md](cli.md#inputs)). For a flow, `authored.runner` is `flow`, its `cwd` is null, its `profiles`, `env` and `success_exit_codes` are empty, and its `timeout_seconds` is the flow's deadline; its steps are [`command.graph`](#commandgraph)'s.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`.

### Review state

Every command a catalogue entry names carries a `review_state` from the chain, the rejection notes and the tombstones, and for a flow from whether the pins its approval records hold, as a person reviews it (`ARCHITECTURE.md` §9.1):

| State | When |
|---|---|
| `archived` | The entry's file is missing or unavailable and the command's latest tombstone is not restored ([decisions.md](../policy/decisions.md#decisionarchive_command)) |
| `approved` | The current admission generation is in force, names the file's executable and parameter-schema digests, records every button the file lists ([approval.md](../policy/approval.md#buttons)), and for a flow, every pin it records holds ([flows.md](../policy/flows.md#when-a-pin-holds)) |
| `rejected` | A rejection note is on the file's current revision, and no approval in force covers it |
| `needs_review` | The command has an admission generation, but it is revoked, doesn't name the file's digests, doesn't record a button the file lists, or for a flow, records a pin that no longer holds ([flows.md](../policy/flows.md#child-revisions)) |
| `proposed` | Any other command |

The first row that holds decides. The state says what a person decided, not whether a run passes: the gates decide that ([gates.md](../policy/gates.md)), so an `approved` command can still be disabled, and an entry whose file went missing without an archive keeps the state its command had.

### Prior approval

After a recovery that re-trusted the store, a command whose file is unchanged since an approval the replaced chain recorded carries `prior_approval` on its object in `command.list` and `command.show`. That is the offer [chain.md](../policy/chain.md#unchanged-commands-after-a-re-trust) defines: the generation and when the replaced chain recorded it, the policy, target and scope in force at the end of that chain, and the profiles and secret grants. It names no schedule to reconnect: re-approving the command turns on its file's schedules. The member is absent for every other command, and for every principal but the app, since only the person can act on it ([decisions.md](../policy/decisions.md#re-approving-unchanged-commands-together)). It is never a grant: the command's `review_state` and `effective_policy` come from the current chain alone, so a command with a prior approval and no approval since is unapproved, and its runs are refused with `not_approved`.
### Approval and provenance

Every entry `command.list` lists, and the command `command.show` returns, also carries what the person decided about it and where its current revision came from. These facts say what was decided and when; they grant nothing, and every run still passes every gate ([gates.md](../policy/gates.md)).

- **`approval`** is the command's approval in force: its current admission generation when no revocation covers it, the generation `schedule.show` reports as `admission_generation`, and null when there is none. It is reported whether or not it names the file's current digests; `review_state` says whether it does.
  - `recorded_at` is when the chain recorded the generation's `admission` record, and `full_file_revision` and `executable_digest` are what that record admitted, so `command.source` reads the approved revision while its bytes are retained.
  - Its run policy is the entry's `effective_policy`. `scope` and `target` are the ones in force with it: the latest `run_policy` record for the generation, or the admission's own when there is none ([admission.md](../policy/admission.md#run-policies)). An `exact` scope's inputs carry each saved value in the form its parameter declares, and a sensitive parameter's as a mask, never its commitment. A `label` target carries its kind and never its text, which the person re-enters to confirm a run.
  - `secret_grants` and `profiles` are the admission's: each slot with the variable it fills, and each profile at the revision it names. No value appears.
  - `examples` is what the admission recorded of the command's saved examples ([decisions.md](../policy/decisions.md#decisionadmit)), and null when it recorded none. It gates nothing.
  - `flow` is present only on a flow's approval. `step_grants` are the step grants the admission recorded, in its order ([flows.md](../policy/flows.md#step-grants)), each scope's `exact` members as an `exact` scope carries its inputs and each target as above, with `lies_within`: whether the grant lies within its child's policy in force now, so that the step runs under it rather than under the child's own ([flows.md](../policy/flows.md#a-grant-never-exceeds-its-child)). It is false when the child has no approval in force. A child whose pin no longer holds is judged by its policy in force all the same, though the admission gate refuses a new run of the flow until the flow is approved again or re-acknowledged ([flows.md](../policy/flows.md#at-the-flows-boundary)). `verdict` is the effective risk and unattended verdict the admission recorded when the person approved, which no gate reads ([flows.md](../policy/flows.md#what-a-flows-approval-binds)). What it pins of each child is [`command.graph`](#commandgraph)'s.
- **`disabled_at`** is when the chain recorded the `command_disable` record that disables the command, and null while the command is not disabled.
- **`archived_at`** is when the command's latest tombstone was made, while its `review_state` is `archived`, and null otherwise ([decisions.md](../policy/decisions.md#decisionarchive_command)).
- **`current_revision`** is how the entry's current full-file revision came to be, as [`command.revisions`](#commandrevisions) lists it: its origin, the writing principal for a managed write or an adoption, and when Overcoil observed it. It is null for a file that declares no ID, since nothing is recorded under one.
- **`needs_approval`** says whether the command needs approval ([approval.md](../policy/approval.md#commands-that-need-no-approval)). It is false exactly when the entry's current, valid file meets conditions 1 to 5 and 7 of that rule for its effective risk, as the runtime's records read them for a requester that is no button's and that condition 8 lets through, meets condition 6 as far as the file fixes it ([approval.md](../policy/approval.md#what-the-file-fixes)), the file's current revision carries no rejection note, and the runtime can start a run without approval of it at all; it is true otherwise. A `low` service meets the rule like any command, though it runs only in a flow's scope. A `low` flow is false whatever its children report, since each step is decided for its child ([flows.md](../policy/flows.md#a-flow-without-approval)), and as a sub-flow of a flow that needs approval it is approved with that flow ([flows.md](../policy/flows.md#children-approved-with-the-flow)). It is null for a file that isn't present and valid, so it never says a broken file needs nothing. What only a run settles of condition 6 this fact doesn't judge: a command it says needs no approval can still be refused at the admission gate when a run names a protected location its file doesn't fix, with the reason `protected_location`, and the gate decides each run. The decision window and the Commands window read it ([core-screens.md](../design/core-screens.md#the-commands-window)). A script review that is `pending` or `unavailable` takes precedence over a review prompt. Report `needs_approval` as null while it prevents a decision.
- **`eligibility`** reports [the current basis and script status](../policy/eligibility.md). Omit it for an invalid file or a reader that predates the report. `ordinary` allows runs without approval, `admitted` uses a local admission, `review` requires local approval, `held` awaits a script check that needs no person, and `blocked` marks an independent refusal. `script_review` is `off`, since no release has a reviewer, and `signer` is null, since none reads a signature.
  Preserve caller-specific refusals in previews and actual requests. Expose no reviewer identity, raw key, script, pending request or provider output. The report is advisory and cannot be written back. `access` is what a run would get as the file stands: whether it starts with Overcoil's Full Disk Access, the slots its `env` names and its profiles. A run's own `access` ([`run.status`](#runstatus)) is what its prepared invocation recorded. Neither is a claim about what the command does with it.

Five more facts serve the buttons, the export, the Stream Deck keys and retention settings, and an earlier release's notification choice:

- **`buttons`** is the buttons the entry's current, valid file lists ([parsing.md](../format/parsing.md#the-buttons)), in the order `raycast`, `stream_deck`, and empty for a file that lists none or isn't valid. The Commands window's switches show it.

- **`raycast_refusal`** is why the Raycast export would leave the command out, by the rules of [raycast.md](../export/raycast.md#which-commands-can-be-exported): `inputs` with the parameters no argument can carry, `sensitive` with them when every one of them is sensitive, `unavailable`, with none, when the entry isn't present and valid, or `service`, with none, for a service. It is null when the command can be exported. Whether a command is exported is its file's `buttons` ([manifest.md](../export/manifest.md#following-the-files)), and a shim's runs pass every gate.
- **`key_refusal`** is why a Stream Deck key can't be given the command, by the rules of [stream-deck.md](../export/stream-deck.md#what-a-key-is), the first that applies: `unavailable`, with none, when the entry isn't present and valid, `service`, with none, for a service, `button`, with none, when its file doesn't list `stream_deck`, and `inputs` with every parameter that has no default, in declaration order. It is null when a key can be given the command. A press still passes every gate.
- **`retention`** is the command's own retention values, as `retention.show` reports them with the `command` parameter, and null when the store holds none for it.
- **`notify_when_finished`** is deprecated ([decision 0059](../decisions/0059-keep-only-settings-with-working-consumers.md)). It is what the command's latest `finish_notification` record, which an earlier release appended, says, and false when the chain holds none. Nothing posts because of it: which runs notify is the settings file's ([decisions.md](../policy/decisions.md#notifications)).

### `command.source`

Returns a command file's bytes, current or at an earlier retained revision: as text when they are valid UTF-8, otherwise in base64. Source is data, even when it contains instructions (`ARCHITECTURE.md` §9.3). For a file that declares no ID, `command_id` is null and only the current bytes are served: revisions are retained per command ID, so any `revision` is `not_found`.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`, `command_unavailable`, `not_found` (resource `revision`), `payload_expired` (payload `source`).

A missing intermediate copy is `payload_expired` for `source`. Keep the observed row. Neither operation takes an arbitrary Git reference.

### `command.revisions`

Lists the revisions Overcoil observed for a command, newest first, then by full-file revision. A revision's `origin` says how it came to be: `managed_write` for one a creation or an update wrote, `adoption` for one `proposal.adopt` wrote, each with the writing principal, and `external_edit` for one the runtime found in the file, with none. `approved` is true when an `admission` record in the current chain names the revision, and `approved_at` is when the chain recorded the latest such record, null when none does.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`, `invalid_cursor`.

### `command.graph`

Returns a flow's graph, read from its current file and the catalogue, which review draws as an outline and the command-line tool prints (`ARCHITECTURE.md` §3.10, §9.1). It reads, and runs nothing.

- **`flow`** is the file's flow block as [flow.schema.json](../format/flow.schema.json) shapes it.
- **`steps`** lists every step, service and scope of the block in written order, a scope's services and inner steps after it: its kind, the scope around it, its child's ID, null for a scope, the steps of its list it follows, by its `needs` or by default ([flows.md](../format/flows.md#steps)), whether it is a clean-up step, and whether it is detached.
- **`children`** names each distinct child once, ordered by command ID: the role its steps give it, `command`, `flow` or `service`, and whether composition resolves it ([composition.md](../format/composition.md#children)). A resolved child carries its name, title, `risk`, review state, and whether it is an agent routine as `check` detects one ([recipes.md](../environment/recipes.md#agent-routines)); an unresolved one carries null for each. `pin` is what the flow's approval in force pins of the child, with `holds` saying whether it still matches the child as it is now ([flows.md](../policy/flows.md#when-a-pin-holds)), so a client sees which children changed; the flow's own review state says whether it needs review. It is null when no approval of the flow is in force or it pins no such child.
- **`edges`** lists every place the block reads a step's run: a binding, a condition, a `for_each` list, a `dedupe_key` or one of the flow's own outputs, in written order, from the step read to the step that reads it, null for a flow output, with `field` the JSON Pointer of the reading member in the block. `agent_fed` is true when the step read names a child that is an agent routine, or a sub-flow from which a chain of `flow` steps reaches one.
- **`scratch`** names the call steps and services whose runs receive the flow's scratch folder: every one that isn't detached ([run-directories.md](../results/run-directories.md#a-flows-scratch-folder)).

The badges and the agent routines are the engine's reading of what `check` found, and `check`'s detection is textual and best effort ([checks.md](../environment/checks.md#what-the-scan-does-not-claim)): a child it misses is no agent routine here. Neither says an edge is safe (`ARCHITECTURE.md` §4.8). A flow with composition errors is described as it is, unresolved children included; its diagnostics are `command.show`'s. A command that is no flow is `invalid_params` with reason `not_a_flow` at `/params/command`, and a flow whose file is invalid is `command_invalid`.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`, `command_unavailable`, `command_invalid`, `invalid_params`.

### `command.dependents`

Lists the flows that use a command, which a command's review shows as "Used by" (`ARCHITECTURE.md` §9.1): every flow whose current, valid file names the command as the child of a step or service, and every flow whose approval in force pins it ([flows.md](../policy/flows.md#what-a-flows-approval-binds)). Only a flow's own children count, so a flow that reaches the command only through a sub-flow is listed for the sub-flow. Order: root name, then flow name, then ID.

Each item names the flow with its review state; `steps`, the steps and services of its current file that name the command, in written order, and empty when only its approval pins it; `pin`, what its approval in force pins of the command and whether it still matches it, as [`command.graph`](#commandgraph) reports it, or null when it pins none; and `schedules`, the IDs of the flow's schedules `schedule.list` lists, in that order. A child's change sends every flow whose pin it breaks back to review ([flows.md](../policy/flows.md#child-revisions)), and this list is how a client names them.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`, `invalid_cursor`.

## Proposals and examples

The writes here are managed writes (`ARCHITECTURE.md` §8.2): each carries an expected revision, validates the result, checks root containment by file identity, keeps the prior revision and replaces files atomically, serialized through the runtime. A write lands only inside the principal's writable roots (`root_not_writable` otherwise); the app principal has none ([principals.md](principals.md#capabilities)). None approves anything: a new or behaviorally changed command starts unapproved (`ARCHITECTURE.md` §4.3).

- **Only paths the catalogue reads.** A managed write never creates a file the catalogue would not list. A path the schema admits but the catalogue's scan never reads is `invalid_params` at `/params/path`: one with an empty segment, a file name that is `.md` alone, a trash folder, a directory the scan skips by default (such as `node_modules`), even in a folder whose dependency folders the settings file has the catalogue read, a saved-examples folder, or more directories deep than the scan goes.
- **A root that can't be read.** When the root is gone or can't be read, a write is `command_unavailable` with the root's reason: `missing`, `offline`, or `full_disk_access` for a root in a protected location while the runtime lacks Full Disk Access ([baseline.md](../environment/baseline.md#protected-locations)).
- **Refusals record nothing.** A refused write writes no file and records nothing, whatever its code, so it never consumes its request ID ([envelopes.md](envelopes.md#request-ids-and-deduplication)): the same request ID can be sent again once the cause is fixed.
- **Names are unique in a root.** A write that would give a command a name another present command in the same root already uses is `already_exists` at `/params/content`, with that command's revision: a creation, and an update that renames a command.
- **Content is judged as the catalogue judges the file.** Content of format version 1 or 2 is parsed as the file the write leaves, and a flow's composition is checked against the catalogue with that file in it ([composition.md](../format/composition.md)). A composition error makes the content invalid, so a flow whose step names a child that no single valid file claims is refused with `child_unresolved` at that child's ID. A composition warning is among the warnings of a creation's or an update's result.
- **A creation's or an update's result reports what the review will.** Its `diagnostics` and `advisories` are the ones [`command.show`](#commandshow) reports for the written file, located in the content as sent, or in the file an update's `edits` leave, and bounded the same way: the format's and composition's warnings, then the `environment` area's findings, then `secret_slot_missing`, then the advisories ([advisories.md](../format/advisories.md)).

### `proposal.create`

Creates a command file; creation expects absence. The runtime generates the command ID and inserts it into the frontmatter without disturbing other bytes (`ARCHITECTURE.md` §3.1), so content that already has an `id` is `invalid_params` with reason `id_present`. Invalid content is `validation_failed`, and nothing is written. The result's diagnostics are warnings.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `not_found` (resource `root`), `root_not_writable`, `command_unavailable`, `path_outside_root`, `already_exists`, `validation_failed`, `too_large`.

### `proposal.update`

Replaces a command file's content, given whole as `content` or as `edits` to the file at the expected revision. A command whose ID several files claim is `identity_conflict` naming them, and nothing is written. A stale expected revision is `revision_conflict` with the current revision, and nothing is written. The command's ID can't change (`invalid_params`, reason `id_changed`). A rename onto a name another command in the root uses is `already_exists`, as for a creation. A behavior change leaves a command that needs approval waiting for it before it runs again (`ARCHITECTURE.md` §4.2). A `low` command needs none after any edit, including one made in the app. Recompute current [eligibility](../policy/eligibility.md) on each save.

- **Edits.** Each edit replaces its `old` text with its `new` text, in the order given, each in the text the edits before it left, starting from the file at `expected_revision`, so the revision check comes first. An `old` that doesn't occur in that text is `invalid_params` with reason `edit_not_found`, and one that occurs more than once is `invalid_params` with reason `edit_not_unique`, each at `/params/edits/<index>/old`, and nothing is written. Text is matched byte for byte, line endings included. The text the edits leave is then judged as `content` would be, `id` included, so an edit can keep the `id` line as it is without restating it.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `command_not_found`, `ambiguous_command`, `identity_conflict`, `root_not_writable`, `command_unavailable`, `path_outside_root`, `revision_conflict`, `invalid_params`, `validation_failed`, `already_exists`, `too_large`.

### `proposal.adopt`

Gives an otherwise valid command file that has no ID its generated ID. Adoption never executes anything, and the adopted command starts unapproved (`ARCHITECTURE.md` §3.1, §9.6). The revision it writes is recorded with origin `adoption` ([`command.revisions`](#commandrevisions)). A file that has an ID is `not_adoptable` with reason `has_id`; one with other problems is `not_adoptable` with reason `invalid`.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `command_not_found`, `root_not_writable`, `command_unavailable`, `path_outside_root`, `not_adoptable`, `revision_conflict`.

### `proposal.archive`

Archives the principal's own unapproved proposal through a tombstone that keeps its revision, so the person can restore it (`ARCHITECTURE.md` §4.5, §8.2). Approved commands are archived in the app, where the person archives and restores any command ([decisions.md](../policy/decisions.md#decisionarchive_command)). The runtime checks, in this order:

1. **The command.** A reference several files claim is `identity_conflict`. Exactly one present file must claim it: a command whose file is missing, archived included, or whose root can't be read is `command_unavailable` with the reason, `missing` or `offline`.
2. **The root** is one of the principal's writable roots (`root_not_writable`).
3. **The file** is reached as a managed write reaches its target: a path that leaves its root is `path_outside_root`, and a file that doesn't hold `expected_revision` is `revision_conflict` with its current revision.
4. **The principal's own, unapproved proposal.** The principal wrote that revision with `proposal.create`, `proposal.update` or `proposal.adopt`, or `not_archivable` with reason `not_owner`; a revision the person or another client wrote, or an editor saved, isn't the principal's. The command has no approval in force, a current admission generation no revocation covers, or `not_archivable` with reason `approved`. A rejected proposal can be archived, and so can one whose approval the person revoked.

What is committed is the `archive` transaction ([transactions.md](../storage/transactions.md#archive)) with the principal as the tombstone's `archived_by`, never a policy record: withdrawing an approval is the person's decision. The file is then removed while it still holds the revision. Afterwards the command is archived as it is after the person's archive: its entry is missing with the review state `archived`, it runs from no surface (`command_unavailable`), its revisions and history are kept, and the person restores it in the app ([decisions.md](../policy/decisions.md#decisionrestore_command)). The result names the archived revision as `tombstone_revision`.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `command_not_found`, `ambiguous_command`, `identity_conflict`, `command_unavailable`, `root_not_writable`, `path_outside_root`, `revision_conflict`, `not_archivable`.

### `example.list`

Lists a command's saved example cases by name, with their files when asked, and the verification status the runtime holds for each executable digest and examples revision (`ARCHITECTURE.md` §7.4).

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`, `too_large` (the content exceeds 1 MiB; list without it).

### `example.put`

Writes one case folder, replacing it whole with the complete file list, which must include `example.json`, at most 1 MiB decoded. Each path is relative to the case folder with no empty, `.` or `..` segment, no two are the same and none is a folder of another (`invalid_params` otherwise). The `results` area validates `example.json` with every stage, against the files the request carries, and its diagnostics come with `validation_failed`. `expected_examples_revision` is the examples revision the write is based on, null for none; any other is `revision_conflict` with the current one. The command's file must be present in a root the principal may write, as for a proposal. A service is `invalid_params` with reason `service_only` at `/params/command`, as [`verify.request`](#verifyrequest) refuses one, checked once its file is found in such a root and before the request's files are read. A refused write writes nothing and records nothing. Changing examples makes earlier verification results historical (`ARCHITECTURE.md` §7.4).

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `command_not_found`, `ambiguous_command`, `identity_conflict`, `command_unavailable`, `root_not_writable`, `path_outside_root`, `revision_conflict`, `invalid_params`, `validation_failed`, `too_large`.

### `example.remove`

Removes one case folder. The resulting examples revision is null when no cases remain.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `command_not_found`, `ambiguous_command`, `identity_conflict`, `command_unavailable`, `root_not_writable`, `path_outside_root`, `not_found` (resource `example`), `revision_conflict`.

## Runs

A principal with `runs.observe_own` sees the runs it requested, the step runs and detached runs of the flows it requested ([below](#whose-run-it-is)), and runs the person shared with it; `runs.observe_all` sees every run, including scheduled and verification runs. `runs.observe_scheduled` adds what scheduled runs reported: a scheduled run's record, result, state changes and history entry, and never its output or files ([principals.md](principals.md#reading-scheduled-runs)). An operation below that names it serves a scheduled run to a principal holding it; one that doesn't answers `capability_denied` with `capability` `runs.observe_all` for a scheduled run the principal reads only through that grant. A run request refused at a gate is recorded in state `rejected`, and its error carries `details.run_id`. The gates, confirmations and dispatch boundary belong to the `policy` area; result files, artifacts and verification records to the `results` area.

### `run.preview`

Binds inputs and describes the invocation from known state (`ARCHITECTURE.md` §5.2). A command whose file isn't present, archived included, or whose root can't be read is `command_unavailable` with the entry's reason before its schema digest or inputs are checked, as it is for `run.request`, and a service is `invalid_params` with reason `service_only`, as [`run.request`](#runrequest) refuses one. A command whose file, read now, holds a flow or uses a format version this runtime doesn't read, while the catalogue still lists the command it held, is `unsupported_format_version`, as its run is refused at the valid-definition gate. It starts no process, makes no network request, runs no probe, unlocks no keychain item and records nothing. `simulated` is always false. `unresolved` lists what it couldn't resolve without executing anything, including a `profile` fact for each name the command lists that is neither a stored profile nor a shipped preset; its `reason` names the profile, and the environment and `resolved.profiles` leave it out. `gates` forecasts each gate; dispatch checks every gate again. A gate forecast to fail carries the `code` and the `details` its refusal would carry, as [errors.json](errors.json) defines them for that code, so an admission gate refused with `needs_acknowledgment` names the profile; a gate that passes or is unknown carries null for both. `confirmation` says whether the run waits in `awaiting_confirmation` for the person's Touch ID before it starts, read from `gates`: with the admission gate forecast to pass, `none` when the invocation gate passes and `touch_id` when it is unknown, since a confirmation then decides it ([approval.md](../policy/approval.md#the-run-setting)); null when the admission gate isn't forecast to pass, since no run is known to start. For a flow it is the flow's own start; a step whose child asks waits when it is reached. Sensitive values are masked and secret values never appear.

**A work command's preview** binds its inputs as [`run.request`](#runrequest) binds them. A `json` input reaches the command as a file in the run's input directory ([run-directories.md](../results/run-directories.md#the-input-directory)), which exists only once a run does: each `argv` reference to one is a mask naming its parameter, `OC_INPUT_DIR` is named with no value, as `TMPDIR` is, an `input_file` fact in `unresolved` names the input in its `field`, and the value counts for nothing in the size `invocation_too_large` measures. A `path` input outside its `within` is a `path_input` fact, as one that breaks `must_exist` is. `authored` adds the command's `effects`, `local` when it declares none, and the value schema it declares as `outputs`, when it declares one: both are the author's statements, which nothing checks ([examples.md](../results/examples.md#dry-runs)).

`invocation_fingerprint` is the [invocation fingerprint](../policy/dispatch.md#invocation-fingerprint) of the invocation `run.request` would prepare from these inputs now, or null when that preparation fails, as it does whenever a gate before the invocation gate refuses. A run requested with the same inputs carries the same fingerprint while nothing the invocation binds changes, whoever requests it. It authorizes nothing: a run is confirmed only by an answer on the approval endpoint, which the runtime checks against the run's own preparation ([decisions.md](../policy/decisions.md#decisionconfirm_run)).

**A flow's preview** describes the flow's own invocation and each step, service and scope of its own block, never a sub-flow's steps (`ARCHITECTURE.md` §5.2). `resolved.runner` is `flow`, its `cwd` and `executable` are null, its `argv`, `environment` and `profiles` are empty, and its `timeout_seconds` is the flow's deadline; `gates` forecasts the flow's boundary for a run requested by hand, its pins included ([flows.md](../policy/flows.md#at-the-flows-boundary)). A flow whose own file is invalid, holds another command or is claimed by several files is refused as `run.request` refuses it. A composition error, or a child the valid-definition gate would refuse, is that gate forecast to fail and leaves the admission and enabled gates unknown when the flow's own record would pass them, since no pin is judged against a child that isn't read; the steps are still described. `flow.steps` follows [`command.graph`](#commandgraph)'s order and gives each entry its kind, the scope around it, its child by ID with the name the catalogue resolves, null when it resolves none, the steps it follows, whether a condition guards it, whether it is a clean-up step, its `person`, its fan-out bounds and the list it reads, whether it polls or retries, its hand-off caps, and how long an offer it makes stays open, in seconds: its `offer_seconds`, or the member's default when it leaves it out, and null for a step that makes none, one with neither `person: offer` nor `detach` ([flows.md](../format/flows.md#people-and-hand-offs)). Its `inputs` hold every parameter the child declares that the step binds or that has a default, each one:

- **bound `now`**, with its value: a literal, the default of a parameter the step leaves unbound, or one of the flow's own inputs as this preview binds them, a sensitive one masked;
- **or bound at `run_time`**, with what it reads and a value schema of that source's type, as composition types it ([composition.md](../format/composition.md#type-checks)): a step's output, a collection across a fan-out, a deliverable, a fan-out item, a readiness value or a lease.

A step whose child doesn't resolve has only the inputs it binds: a literal or one of the flow's own inputs bound `now`, a sensitive flow input masked, and any other at `run_time` with the schema `{}`. A fan-out shows its bounds and never its items. **The preview is bounded:** `flow` serialized is at most 262,144 bytes. Entries are added in written order while the next one fits, and `truncated` with `omitted`, the number of entries left out, marks where it was cut.

- **Capability:** `runs.request`.
- **Errors:** `command_not_found`, `ambiguous_command`, `stale_schema`, `missing_input`, `unknown_input`, `invalid_input`, `invocation_too_large`, `command_invalid`, `unsupported_format_version`, `identity_conflict`, `command_unavailable`, `invalid_params`.

### `run.request`

Requests a run (`ARCHITECTURE.md` §4.4, §5.5), in this order:

1. Resolve the command and check its availability, then check the expected schema digest and bind inputs. A failure here creates no record, except availability: a command whose file isn't present, archived included, or whose root can't be read has no declarations to bind inputs against, so its inputs and schema digest are never checked, and its request is recorded with no inputs and refused at the valid-definition gate with `command_unavailable` and the entry's reason, before any other gate.
2. Persist the run request with its run ID, before any effect.
3. Apply the gates. A refusal leaves the run `rejected` and returns the refusal.
4. When the invocation needs a confirmation, the run waits in `awaiting_confirmation` and the runtime raises it in the app, which reads it with `run.pending` and answers it with `decision.confirm_run` on the approval endpoint ([decisions.md](../policy/decisions.md)). Otherwise the run is `queued`.

The client never receives a confirmation token. Refusals after the response, such as `confirmation_declined`, `confirmation_expired` and refusals at the dispatch boundary, appear as the run's rejection in `run.status`.

- **A `json` input** is its JSON value itself, never its text ([parameters.md](../format/parameters.md#values)). A value that isn't valid against the parameter's `schema` is `invalid_input` with constraint `schema`, and one whose string form is longer than 1,048,576 bytes with constraint `type`, before anything is recorded.
- **A flow** is requested like any command. Its run's steps are never requested through this operation: the flow-run caller requests them ([below](#flows)).
- **A service**, a command that declares `lifetime: service`, runs only as a service of a flow's scope, which the flow-run caller requests ([runners.md](../format/runners.md#what-the-members-mean)). A request of one is `invalid_params` with reason `service_only` at `/params/command`, checked after its availability and before its schema digest, and nothing is recorded.

- **Capability:** `runs.request`. **Deduplicated.**
- **Errors:** `command_not_found`, `ambiguous_command`, `stale_schema`, `missing_input`, `unknown_input`, `invalid_input`, `invocation_too_large`, `command_invalid`, `unsupported_format_version`, `identity_conflict`, `command_unavailable`, `invalid_params`, `not_approved`, `command_disabled`, `integrity_lockdown`, `already_running`, `queue_full`, `executable_not_found`, `full_disk_access_missing`, `volume_unavailable`, `secret_unavailable`.

### `run.status`

Returns the run record: its state, captured definition, masked inputs, the engine-observed process outcome, the routine-reported task outcome, rejection and cancellation. The request ID is shown only to the principal that sent it.

`environment` is the environment the dispatch record's prepared invocation recorded: every variable the run received, in name order, each with its source as `run.preview` names it, its profile when a profile set or passed it and its slot when a secret fills it. It carries no value: a run records the names of its variables and never their values ([layout.md](../storage/layout.md#never-persisted)), so no secret, sensitive input or login-session value can appear. It is null for a run that never passed the dispatch boundary.

`policy` and `working_directory` are the run policy and the working directory the dispatch record's prepared invocation recorded: the policy the dispatch used, which a confirmation or a scope answered, and the directory the process started in. Both are null for a run that never passed the dispatch boundary. `accepted_exit_codes` are the exit codes the command accepts as its process succeeding (`success_exit_codes`, `0` alone when it names none), recorded when the process started, in ascending order; the process outcome's state is judged against them. It is null for a run whose process never started.

`timeout_seconds`, `admission` and `scope_kind` come from the dispatch record too, and are null for a run that never passed the dispatch boundary. `timeout_seconds` is the timeout its prepared invocation recorded. `admission` is the admission generation the prepared invocation rested on, with `recorded_at`, the time the chain recorded that generation's `admission` record, read from the chain the dispatch record names, so it stays readable after a recovery replaced that chain; it is null for a case run of a proposal verification, which rests on no admission ([decisions.md](../policy/decisions.md#decisionverify_proposal)), and for a run without approval, which is how its record says it had none ([approval.md](../policy/approval.md#commands-that-need-no-approval)). `scope_kind` is the kind of the scope that let the run through without a confirmation, `exact` or `any_valid` ([admission.md](../policy/admission.md#scopes)), and null for a run a confirmation let through; for a run without approval whose file's run setting is `automatic`, it is `any_valid`, the scope [policies.json](../policy/policies.json)'s `run_settings` gives that setting. `access` says what the run was given ([what a run without approval gets](../policy/eligibility.md#what-a-run-without-approval-gets)), for an approved run too; it is null for a flow's own run and before the boundary, and absent for a run recorded before the member.

`requested_by` names who asked for the run: kind `principal`, `schedule` or `verification`, or `flow` for a step run, whose flow-run caller no principal holds ([below](#where-a-run-came-from)). For a principal, `principal_name` is the name its enrollment gave it, never a name the client claims about itself (`ARCHITECTURE.md` §4.5): the name in the latest `client_enrollment` record naming the principal, in the current chain or, when a recovery left none there, in the replaced chain that held it, and kept after the principal is revoked. `principal_kind` is the client kind that record names. The app principal has no enrollment: its name and its kind are `app`. Both are null for a run a schedule, a verification or a flow requested.

`confirmation` is the confirmation the run waited for ([dispatch.md](../policy/dispatch.md#confirmations)), null for a run that never needed one: its policy and state, when it was raised, when it expires or expired, and `answered_at`, when the person confirmed or declined it in the app, a failed target challenge included. `answered_at` is null while nobody has answered and for a confirmation that ended without an answer. The target to re-enter and the invocation fingerprint are not reported, and nothing here answers a confirmation: answers exist only on the approval endpoint ([decisions.md](../policy/decisions.md#decisionconfirm_run)).

`parent`, `offer`, `item_label` and `flow` are present only on runs a flow relates to, as [below](#where-a-run-came-from) states: a step run and a detached run carry `parent`, a run taken from an offer carries `offer`, either of the last two made for a fan-out's item carries `item_label`, and a flow's own run carries `flow`. Every other run has none of them. `scope_kind` is `mixed` for a step run its step grant's scope let through ([flows.md](../policy/flows.md#step-grants)).

`payloads` says what retention holds of the run's captured output and result document ([retention.md](../storage/retention.md)). `removed_at` is when retention removed them, null while they are kept; a run of a command that keeps metadata only has it from its finish. `kept_until` is the latest instant the run payload age limit lets them stay: the run's `ended_at` plus the smaller of the global and the command's age limits in force when the operation is served. The count and captured output limits can remove them sooner, and a later reduction moves the instant earlier, so it is a bound and never a promise. It is null for a run that has not ended and once the payloads are removed.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `run_not_found`.

### `run.output`

Returns captured output chunks after `after_seq`, in sequence order, stopping before the response would carry more than 1 MiB of decoded bytes. `complete` is true when the run is terminal and no chunk follows.

- **Capability:** `runs.observe_own` or `runs.observe_all`.
- **Errors:** `run_not_found`, `payload_expired` (payload `output`).

### `run.watch`

Subscribes to a run. The runtime first sends the stored chunks after `after_seq` as `run.output` events, then live ones, and a `run.state` event on every state change after the one the response reports, each once and in lifecycle order. It sends `run.ended` once, after the last chunk, then ends the subscription with reason `completed`. For a run that is already terminal it sends the stored chunks, `run.ended` and `subscription.ended`. No event precedes the response, and none is sent before the commit that holds its change returns ([transactions.md](../storage/transactions.md#output)); a `run.state` event's `at` is the instant that commit recorded for the change, or the runtime's clock when it recorded none. With `include_output` false, no `run.output` event is sent.

For a flow's run, which has no output, the runtime also sends `run.step` events after the response: after each commit that changes its [step rows](#step-rows), one for each row that then differs from what the subscriber last had of it, carrying the row as it stands, in the order `run.steps` lists the rows; the rows as they stand when the subscription opens are read with [`run.steps`](#runsteps). Commits that return before the runtime reads the rows again reach the subscriber as one, each row as the last of them left it. The last `run.step` precedes `run.ended`. A step run's own state changes and output reach a subscriber that watches that run.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `run_not_found`.

### `run.cancel`

Requests cancellation (`ARCHITECTURE.md` §4.4, §5.6). Before the dispatch boundary nothing starts and the confirmation is invalidated; after it, the cancellation is recorded and the runtime stops the run's process group gracefully, forcing termination after the grace period that [baseline.md](../environment/baseline.md#stopping-a-run) states. Repeating it reports `already_requested`, and cancelling a terminal run reports `not_needed`, so it needs no request ID. The result's `state` is the run's state once the cancellation is recorded: `cancelled` before the boundary, and still `starting` or `running` after it, because the stop is settled later; the state the run ends in, `cancelled` or the one its own exit gave, is read from `run.status` or `run.watch`. `before_dispatch` says on which side of the boundary the cancellation was recorded, null when none was.

- **A flow's run.** Cancelling it before its boundary cancels it as any run. After it, the cancellation stops the flow ([flows.md](../policy/flows.md#the-flow-run-caller)): no later step dispatches, each step run in flight is cancelled as this operation cancels a run, and the flow's clean-up steps still run once the others settle; no operation here skips them, and only `decision.skip_cleanup` does, which the person makes in the app on Skip clean-up ([decisions.md](../policy/decisions.md#decisionskip_cleanup)). The app sends this operation when the person presses Stop on a run ([core-screens.md](../design/core-screens.md#stopping-a-run)). `state` stays `running` until the flow's run ends.
- **One step.** With `step`, and with `items` for one instance of it, the request cancels the step's runs in flight instead of the flow's run: every run of the named instances from its request until it ends, each as this operation cancels a run, listed in `step_runs`. It settles nothing itself: each instance settles from how its run ended, so a cancelled run fails its step and `on_failure` applies ([flows.md](../format/flows.md#steps)), and an instance with no run in flight, one parked on the person or before a retry included, is left as it is. A poll's run between its attempts is in flight with no process, so it ends `cancelled` at once and fails its step. A detached instance settled `handed_off` when it requested its run, so that run is never among them, before its boundary or after it: it is cancelled by its own run ID. `cancel` is `requested` when it recorded a cancellation of any of them, `already_requested` when each had one already, and `not_needed` when none was in flight; `state` is the flow's run state and `before_dispatch` is null. A run that is no flow's is `invalid_params` with reason `not_a_flow` at `/params/run_id`; a step the flow doesn't declare is `invalid_params` at `/params/step`; `items` without `step`, or with another length than the step's fan-out depth, is `invalid_params` at `/params/items`.
- **Capability:** `runs.cancel_own` for runs whose origin the principal requested ([below](#whose-run-it-is)), `runs.cancel_all` for any run.
- **Errors:** `run_not_found`, `capability_denied`.

### `result.get`

Returns the run's process outcome, observed by the engine, and task outcome, reported by the routine, side by side (`ARCHITECTURE.md` §7.1). The result file's content appears only when the file is valid; otherwise its diagnostics say why.

- **Outputs.** For a run of a command that declares `outputs`, `task_outcome.outputs_accepted` says whether the engine accepted the outputs its result file reported ([result-file.md](../results/result-file.md#outputs)); when it is false, `task_outcome.status` is `failed` while `result.status` keeps the routine's own, and the diagnostic says why. The member is absent for a command that declares none.
- **A flow's run** has no process, file or output: `process_outcome` and `result` are null and `result_diagnostics` is empty. `flow_result` is its flow result ([flow-result.schema.json](../results/flow-result.schema.json)) once the run ends, and null until then. Its `task_outcome` is null until then too, and afterwards has `result_file` `composed` and `status` the flow result's `task_status`; for a flow that declares outputs, `outputs_accepted` says whether they are all available. The same `task_outcome` is the run's everywhere else it appears.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `run_not_found`, `payload_expired` (payload `result`).

### `artifact.list`

Lists every artifact the run admitted, ordered by name byte for byte, including those whose content is gone: `removed_at` and `removal_reason` say when and why, and are null while the content is kept ([retention.md](../storage/retention.md)). A step run's artifact that `keep` doesn't keep is removed when its flow's end commits, with reason `flow_ended` ([flows.md](../results/flows.md#artifacts-and-keep)). `size` is the size the file had when it was admitted.

- **Capability:** `runs.observe_own` or `runs.observe_all`.
- **Errors:** `run_not_found`, `invalid_cursor`.

### `artifact.read`

Reads a byte range of an artifact. It may return fewer bytes than asked, and `eof` says whether the range reached the end. The bytes come as `utf8` text when they are valid UTF-8, and in `base64`, in the standard alphabet with padding, otherwise. A range that would end inside a UTF-8 sequence after valid text ends before that sequence, so a text file reads as text range by range, and the next range starts with it. The runtime serves no byte past the size the artifact was admitted with, and reaches the file only as [run-directories.md](../results/run-directories.md#what-an-artifact-carries) states; a file it no longer recognizes is `not_found` like a name the run never admitted. An artifact whose content was removed, for any reason, is `payload_expired`.

- **Capability:** `runs.observe_own` or `runs.observe_all`.
- **Errors:** `run_not_found`, `not_found` (resource `artifact`), `payload_expired` (payload `artifact`).

### `state.list`, `state.read`

Read a command's routine state ([run-directories.md](../results/run-directories.md#routine-state)), the files its runs keep in `$OC_STATE_DIR` ([decision 0027](../decisions/0027-place-what-the-main-window-held.md)). `state.list` lists the directory's regular files, ordered by path byte for byte, each with its path relative to the directory and its size, and the measurement the command's object reports; `state.read` reads a byte range of one of them, as `artifact.read` reads an artifact, with `eof`. The runtime reaches the directory through real directories only and follows no link, and a path that isn't a regular file inside it is `not_found` with `resource` `state_file`. Routine state isn't redacted: it holds what the command wrote. Reading changes nothing; emptying it is the person's, on a request ([decisions.md](../policy/decisions.md#requests)).

- **Capability:** `proposals.write`, for a command whose file is in a root the principal may write, or `runs.observe_all`. Any other command is `command_not_found`.
- **Errors:** `command_not_found`, `ambiguous_command`, `not_found` (resource `state_file`), `invalid_cursor`.

### `verify.request`

Requests verification runs for all or selected saved example cases (`ARCHITECTURE.md` §7.4). Every repetition is a real run through every gate, and the number of repetitions follows the `results` area. `cases` empty means every case; `expected_revision` is the command's full-file revision the request is based on, or null to verify the current one. Before anything is recorded, a missing case is `not_found`, a case with an error is `invalid_params` with the `results` area's diagnostics, a command whose file isn't present is `command_unavailable`, a case naming a verifier no current admission covers is `not_approved` (a command that needs no approval has its own cases run without approval, [verification.md](../results/verification.md#a-verification-run-is-a-real-run)), and a service is `invalid_params` with reason `service_only` at `/params/command`, as [`run.request`](#runrequest) refuses one; none of these consumes the request ID. A refusal that applies to every run refuses the whole request: the verification is recorded as `rejected` and the error carries `details.verification_id`. A refusal specific to one run is recorded on that run. Its runs rest on the command's admission, so a command no current admission covers is refused `not_approved` whoever asks; only the person verifies such a revision, in the app ([decisions.md](../policy/decisions.md#decisionverify_proposal)).

- **Capability:** `runs.request`. **Deduplicated.**
- **Errors:** `command_not_found`, `ambiguous_command`, `command_unavailable`, `not_found` (resource `example`), `invalid_params`, `revision_conflict`, `command_invalid`, `unsupported_format_version`, `identity_conflict`, `not_approved`, `integrity_lockdown`, and every refusal a gate gives a run.

### `verify.status`

Reports a verification's state with each case's and repetition's outcome. The state is `incomplete` when some run ended without being evaluated. The `results` area's verification record appears once the verification completes, and the cases' and repetitions' `passed` are null until then. `rejection` is the refusal that rejected a whole verification, the error its request answered, and null for any other. A principal with `runs.observe_own` reads the verifications it requested; `runs.observe_all` reads every one; any other is `not_found`.

- **Capability:** `runs.observe_own` or `runs.observe_all`.
- **Errors:** `not_found` (resource `verification`).

### `history.list`

Lists the records the principal may read, newest first, then by entry ID: its own runs, its proposals with their review outcome and the person's rejection note, and its verifications; with `runs.observe_scheduled`, every scheduled run and schedule occurrence; with `runs.observe_all`, every run and schedule occurrence (`ARCHITECTURE.md` §4.3, §4.5). `kinds` selects the kinds listed, `command` the records of one command, and `since` and `until` the entries whose `at` is at or after `since` and before `until`.

Each entry reads one record:

| `kind` | One entry per | `at` | `state` |
|---|---|---|---|
| `run` | Run the principal observes: its own, with `runs.observe_scheduled` every scheduled run, or with `runs.observe_all` every run, scheduled and verification runs included. A step run that isn't detached has no entry of its own: its flow's run stands for it, and [`run.steps`](#runsteps) lists it | When it was requested | Its run state |
| `proposal` | Revision the principal wrote with `proposal.create`, `proposal.update` or `proposal.adopt` | When the runtime recorded the revision | For the command's current revision, the command's review state; for an earlier one, `approved` when an admission in the current chain names it, `rejected` when the person left a rejection note on it, and `superseded` otherwise |
| `verification` | Verification the principal requested | When it started | Its verification state |
| `schedule_occurrence` | Occurrence record, with `runs.observe_scheduled` or `runs.observe_all` only: a settled occurrence, or a group of skipped ones ([occurrences.md](../scheduling/occurrences.md#records)) | Its due instant, the first of a group | Its outcome: `queued`, `dispatched`, `blocked` or `skipped` |

- **`entry_id`** identifies the record: the same record has the same entry ID in every listing and after a restart. Clients treat it as opaque.
- **Subjects.** `command_id`, `run_id`, `verification_id` and `schedule_id` name what the record is about, where it has one. `principal_id` names the principal that requested the run or the verification or wrote the revision; it is null for a run a schedule or a verification requested, and for an occurrence. `principal_name` and `principal_kind` name that principal as [`run.status`](#runstatus) names a run's requester, and are null when `principal_id` is.
- **Outcomes.** For a `run` entry, `task_outcome` is the run's task outcome and `rejection_code` the code of its rejection, as `run.status` reports them, so a list tells a run whose process succeeded and whose routine reported its task incomplete, a run that left no report, and a run declined before it started apart without reading each run. The task outcome is the routine's report and never verified by Overcoil (`ARCHITECTURE.md` §7.1). Both are null for every other kind.
- **`summary`** is one English sentence for a person, built from the record alone: never an input value, output or secret. A run's names its command and its state and, for a run that ended any way but `succeeded`, why: the rejection's code, the exit code, the signal, or that no process started. For a failed flow it says that a step failed when the run recorded a [composed result](../results/flows.md#the-flows-state). Without that evidence it reports only the failure. A `succeeded` run's says its process "finished", never that it succeeded: whether the task did is the routine's report, in `task_outcome`. A proposal's names its command and its state, except that one whose version is the command's current file and needs no approval ([above](#approval-and-provenance)) says so, since it waits for no review. Two runs of one command that ended the same way have the same summary, so a client groups repeated failures by it (`ARCHITECTURE.md` §9.5). An occurrence's names its reason.
- **`note`** is the person's rejection note on a proposal's revision, and null otherwise.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `command_not_found`, `ambiguous_command`, `invalid_cursor`.

### `repair.build`

Builds a repair package for a run (`ARCHITECTURE.md` §7.3): command ID and full-file revision, relevant source, the result and failure, selected environment facts and the note. Secret values are omitted and known sensitive values masked. The package quotes the revision the run used ([corrections.md](../results/corrections.md)). The note is 1 to 16,384 bytes of UTF-8, or null: an empty one is `invalid_params`, a longer one `too_large` in `bytes`. Sharing a package with an agent is the person's decision in the app ([decisions.md](../policy/decisions.md#decisionshare_repair_package)).

- **Capability:** `repair.build`. **Deduplicated.**
- **Errors:** `run_not_found`, `too_large`, `payload_expired` (payload `source`, when retention removed the bytes of the run's revision).

### `repair.get`

Returns a repair package. With `repair.read_shared` the principal reads the packages the person shared with it; with `repair.read_own`, the packages of runs it reads with `runs.observe_own` or `runs.observe_all`, each followed to its origin ([below](#whose-run-it-is)), and never one it reads only through `runs.observe_scheduled`, which reads no output; with `repair.read_all`, every package, and only then do `created_by` and `shared_with` appear; for any other reader both are null. A package the principal may not read is `not_found`, as an unknown one is.

- **Capability:** `repair.read_shared`, `repair.read_own` or `repair.read_all`.
- **Errors:** `not_found` (resource `repair_package`), `payload_expired` (payload `repair_package`).

## Problems

The problem log keeps what went wrong for the agents that help the person fix it: each refused human decision, each refused or failed run and each blocked occurrence that isn't quiet, with why, the next step and whether it is resolved ([decision 0037](../decisions/0037-keep-a-problem-log-that-points-at-what-went-wrong.md)). The runtime alone writes and resolves it ([transactions.md](../storage/transactions.md#problems)). No client writes, resolves or deletes a problem, and a problem is never an approval, a request or a way to ask for one: what only the person decides, they decide in the app. A problem is deleted the settings file's `problems.keep_days` days after it was recorded, resolved or not ([retention.md](../storage/retention.md#limits)).

### What records a problem

A problem points at what it is about and is read from there when it is served, so it never disagrees with the record it names. Only a refused decision, which has no other record, keeps its error object in the log.

| `kind` | Recorded when | `code`, `message`, `field`, `details` and `next_step` | `reason` |
|---|---|---|---|
| `decision_refused` | The approval endpoint refuses a human decision, or a `decision.challenge` that names one, at its parameters or its own checks, steps 5 and 6 of [errors.md](errors.md#choosing-the-code) | The error object the endpoint answered | `details.reason` when the details carry one, otherwise null |
| `run_rejected` | A run that a principal or the flow-run caller requested, or one taken from an offer, ends `rejected`, with any code but `confirmation_declined` | The run's rejection, as [`run.status`](#runstatus) reports it | As for `decision_refused` |
| `run_failed` | A run ends `failed`, `timed_out` or `interrupted_unknown` | `code`, `field` and `details` null; `message` the run's [`history.list`](#historylist) summary; `next_step` the action `fix_file`, with the registry's text for it and no command | The run's state |
| `occurrence_blocked` | An occurrence is blocked, unless its reason is quiet: `overlap`, `revised`, `removed`, `cancelled`, or `paused` with cause `person` ([reasons.json](../scheduling/reasons.json)) | For an occurrence whose run was refused, that run's rejection; otherwise `code`, `field`, `details` and `next_step` null and `message` the occurrence's `history.list` summary | The occurrence's reason |

- **Not problems.** A run the person declined, and an occurrence a person paused, edited or removed the schedule of or whose run was cancelled, are the person's own answers. A skipped occurrence, and one blocked for `overlap`, are quiet ([occurrences.md](../scheduling/occurrences.md#overlap)). A run whose [origin](#whose-run-it-is) a verification requested records none, since its verification's record holds its outcome. A run a schedule requested that is refused records none of its own: its occurrence's problem stands for it and names it in `run_id`. Such a run that fails past its boundary records its `run_failed` problem like any other, and so does every step run of a scheduled flow, refused or failed, since it has no occurrence of its own.
- **Refused decisions that record nothing.** A Touch ID mishap the person retries on the spot, `presence_required` with reason `missing`, `expired`, `used` or `unknown_challenge` ([presence.md](../policy/presence.md#the-assertion)), records nothing; a `decision_mismatch`, which says something changed after the person looked, records one. A Touch ID dialog the person cancels sends no decision. Nor does a refusal before the decision is read: a frame, envelope or session failure, a peer the endpoint can't verify, or `integrity_lockdown`. `run.pending`, `client.pending`, `request.pending`, `admission.forecast` and `settings.set` decide nothing, so their refusals record nothing.
- **What a refused decision's problem holds.** The error object it answered, the decision's own operation in `decision.operation`, which for a refused challenge is the operation its one member names, `decision.stage`, `challenge` or `decision`, and the command it names: the command its parameters name by `command_id`, or, for a decision that names several, the one its error's `details.command_id` names, and null when it names none. It holds nothing from the decision's parameters, so no typed secret, slot value or file content reaches it, and no member of an error holds a secret value ([errors.md](errors.md#rejections-messages-and-secrets)). It is recorded before the refusal is answered, so the app's next `problem.list` lists it.
- **Members read from the record.** `command` is a [command summary](#rules-for-every-operation): for a run's problem, and for an occurrence's that has a run, the run's command; otherwise the catalogue's, and null for a refused decision that names no command. `run_id` names the run a run's problem is about, or the run an occurrence's claim created. `flow_step` names a step run's flow run and step, from its `parent`. `failure` is a failed run's exit code, signal and spawn error, as its `process_outcome` holds them, and null for every other problem and for a failed run that started no process.

### When a problem resolves

The runtime resolves an open problem once, setting `resolved_at` and `resolved_by`, at the first of these to happen. When one event meets two of them, the earlier in the list names it.

| `resolved_by` | When |
|---|---|
| `later_success` | A run of the problem's command, requested after the problem was recorded, ends `succeeded`. Never for a refused decision |
| `approved` | An admission of the problem's command is appended: a version of it is approved |
| `archived` | The problem's command is archived |
| `decided` | For a refused decision only: the same decision operation commits a decision about the same command, or, for a refusal that names no command, any decision of that operation |

Resolution is the runtime's reading of what happened later, never a claim that the cause was fixed: `later_success` says a later run's process finished, not that its task succeeded (`ARCHITECTURE.md` §7.1), and `approved` that a version was approved, whatever it changed. A resolved problem stays readable until it is deleted.

### Who reads a problem

- **A run's problem** is read by the principals that read the run with `run.status` ([whose run it is](#whose-run-it-is), [principals.md](principals.md#capabilities)).
- **An occurrence's problem** is read with `runs.observe_scheduled` or `runs.observe_all`, as `history.list` lists occurrences.
- **A refused decision about a command** is read by every principal that may call these operations and sees the command ([principals.md](principals.md#capabilities)): an agent learns what the person's decision about a command it works on was refused for. A button client sees only its button's commands.
- **A refused decision that names no command,** such as an enrollment, a grant, a secret or retention, is read with `runs.observe_all` alone.
- **The app principal** reads every problem.

A problem the principal may not read is reported as one that doesn't exist.

### `problem.list`

Lists the problems the principal may read, newest first by `recorded_at`, then by problem ID. `kinds` selects the kinds listed, `command` the problems of one command, and `state` which: `open`, the default, those not resolved, `resolved` those resolved, and `all` both.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `command_not_found`, `ambiguous_command`, `invalid_cursor`.

### `problem.show`

Returns one problem the principal may read.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `not_found` (resource `problem`).

## Flows

A flow's run requests its steps' runs itself, as the flow-run caller that no session can present ([flows.md](../policy/flows.md#the-flow-run-caller)), so every step run is an ordinary run: it follows the lifecycle, passes every gate at its own boundary, and is read with the operations above. This section states how those runs record where they came from, who reads and stops them, what a detached hand-off does, and the reads that show a flow's steps and what it left for the person. What a flow's approval binds and what each person step does are the `policy` area's ([flows.md](../policy/flows.md)); how a step settles and what a flow's run reports are the `results` area's ([flows.md](../results/flows.md)).

### Where a run came from

- **A flow's run** is a run of a flow, requested by a principal, a schedule or a verification, or by the flow-run caller for a sub-flow or a detached flow. Its record carries `flow`: the wall-clock instant of its deadline, set when it passes its boundary; whether it went on past a failed step ([flows.md](../results/flows.md#the-flows-state)), set when it ends; and `requester_withdrawn_at`, when the chain recorded the decision that stopped the flow by withdrawing its requester, as the caller gate reads it ([flows.md](../policy/flows.md#a-withdrawn-requester)): the first record later in the chain than the `chain_head` its dispatch record names, and recorded before its run ended, that withdrew the requester without letting the flow finish, read for a flow the flow-run caller requested from its parent's requester. When no record since that head withdrew the requester at all, such a flow reads the records since its parent's `chain_head` the same way, as its caller gate does, so a detached flow that passed its boundary after its parent's requester was withdrawn reports that withdrawal. It is null when no such record exists. `stop` is the flow's [first stop](#a-flows-first-stop). It runs no process: its `process_outcome`, `environment`, `working_directory`, `accepted_exit_codes`, `bash_version` and `state_started_empty` are null, `last_output_seq` is 0, and its `timeout_seconds` is its deadline.
- **A step run** is the run of one instance of a call step or service ([flows.md](../policy/flows.md#terms)). Its `requested_by.kind` is `flow`, with every other member null, and its record carries `parent`: the flow run, the step, the instance's `items`, the `attempt`, 1 for its first run and one more for each retry, the `claim`, 1 and then one more each time the instance is claimed again under a new run after its last one ended before its boundary without settling it: at a restart, or when a waiting step's confirmation ended and parked it on the person again ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)), whether it is `detached`, and `stopped_by`. A poll is one step run, whose attempts its step row lists.
- **A detached run** is a step run whose `parent.detached` is true. It keeps `parent` after its boundary, though nothing it does reaches the flow from then on.
- **A run taken from an offer** is requested by the app principal ([decisions.md](../policy/decisions.md#decisiontake_offer)). It is no step run: its record carries `offer`, the offer and the flow run, step and item that made it, and its `requested_by` names the app. `run.status` shows where it came from, as it shows a detached run's `parent`; a [`history.list`](#historylist) entry names neither.
- **`item_label`** names the item a run was made for: a run taken from an offer of a fan-out's item, its step's own or its scope's, has the offer's label, by the rule of [`offer.list`](#offerlist), and a detached run handed off for such an item has one by the same rule from its own inputs, which outlive the lists its flow read. It is absent for every other run, a step run that isn't detached included, whose [step row](#step-rows) labels it; where the inputs hold nothing that labels the item; and once [retention](../storage/retention.md) removed the bytes of the revision the flow's run names. It is stored nowhere: it is read from the offer or the run each time. No sensitive input gives one, and it reaches only who reads the run, whose `inputs` it comes from.

`stopped_by` says what stopped a step run, or kept it from its boundary:

| `stopped_by` | The step run |
|---|---|
| `cancellation` | A cancellation of it or of its flow began stopping it, or cancelled it before its boundary |
| `timeout` | Its own `timeout_seconds` began stopping it |
| `readiness_timeout` | A service's `ready_timeout_seconds` passed before it reported ready |
| `flow_deadline` | Its flow reached its deadline: it was stopped, ending `timed_out`, or cancelled before its boundary |
| `scope_end` | A service whose scope's inner steps all settled |
| `flow_stopped` | Any other stop of its flow ([flows.md](../policy/flows.md#the-flow-run-caller)) cancelled it before its boundary |
| `restart` | A restart cancelled it before its boundary, or settled it `interrupted_unknown` ([dispatch.md](../policy/dispatch.md#recovery-from-an-interrupted-dispatch)); or, for a poll's run, lost a sensitive flow input its next attempt binds ([flows.md](../format/flows.md#when-an-input-isnt-available)) |
| null | Nothing: it ended by itself, or a gate refused it |

### A flow's first stop

`flow.stop` names what stopped a flow's run first among the stops [flows.md](../policy/flows.md#the-flow-run-caller) lists, with `at`, when it happened, and `command_id` for a stop that a change of one command's approval made. It is null while nothing has stopped the run past its boundary, and stays null for a run that ended without a stop. Each cause has one instant, read from the run's rows or from the chain, and the first stop is the one with the earliest; at the same instant, the one higher in this table:

| `cause` | The stop | `at` | `command_id` |
|---|---|---|---|
| `cancellation` | A cancellation of the flow's run, from any surface or with `decision.skip_cleanup` | The cancellation's `requested_at` | Null |
| `requester_withdrawn` | A withdrawn requester the flow wasn't let finish | `requester_withdrawn_at` | Null |
| `deadline` | The flow's deadline | When its deadline stop committed, which the flow's clock decides ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)) | Null |
| `interrupted` | A step run of the flow settled `interrupted_unknown` at a restart | When the restart ended that run | Null |
| `new_generation` | A new admission generation of the flow, or of a child it pins | When the chain recorded it | The flow's or the child's |
| `revocation` | A revocation of the generation the flow's run rests on, or of the one it pins of a child | When the chain recorded it | The flow's or the child's |
| `disable` | A disable of the flow, or of a child it pins | When the chain recorded it | The flow's or the child's |
| `lockdown` | Lockdown, while the flow's run was running | When the runtime observed the lockdown, as `runtime.status` reports its `since`; recorded on the flow's run once the coordinator finds the run in lockdown, or by the recovery that ends the lockdown, so it outlives the lockdown and the chain it replaces ([transactions.md](../storage/transactions.md#flowlockdown)) | Null |

- **The chain's stops** are read from the records later in the chain than the `chain_head` the flow's dispatch record names, recorded before the run ended, a withdrawn requester as `requester_withdrawn_at` reads it, so a recovery that replaced that chain changes nothing the run reports. A record that changes nothing the flow relies on, such as a disable of another command, is no stop.
- **The deadline** is reported when its stop committed, not at `deadline_at`. `deadline_at` is the wall-clock instant the flow's boundary computed, and the flow's clock, which decides the stop, doesn't follow the wall clock when it is set ([transactions.md](../storage/transactions.md#flows)).
- **A sub-flow** reports its own first stop. Its parent's cancellation and deadline are written on the sub-flow's own run ([flow.cancel](../storage/transactions.md#flowcancel), [flow.deadline](../storage/transactions.md#flowdeadline)), and its withdrawn requester is its parent's, so each is the sub-flow's own stop too; a sub-flow a clean-up step names has no withdrawn requester, since its parent's leaves that step to run ([flows.md](../policy/flows.md#the-flow-run-caller)). Any other stop of its parent, such as a new generation of a child only the parent pins, stops the sub-flow through the flow-run caller ([flows.md](../policy/flows.md#the-flow-run-caller)) and shows in its parent's `stop`, which its `parent.run_id` names.

### Whose run it is

A run's **origin** is the run itself when its `requested_by.kind` isn't `flow`, and otherwise the origin of the run its `parent` names. Every step run and detached run, at any depth of sub-flows, so has as its origin the flow run a principal, a schedule or a verification requested. Reading and cancelling follow the origin ([principals.md](principals.md#capabilities)): a principal reads with `runs.observe_own`, and cancels with `runs.cancel_own`, the step runs and detached runs of the flows it requested as its own; `runs.observe_scheduled` reads those of a scheduled flow as it reads a scheduled run ([principals.md](principals.md#reading-scheduled-runs)); and a run taken from an offer is the app's, whoever requested the flow.

### Detached runs

A step with `detach` hands its child off ([flows.md](../format/flows.md#people-and-hand-offs)). Once an instance's inputs and `dedupe_key` bind, the runtime checks, in this order:

1. **Deduplication.** The hand-off's key is the string form of its `dedupe_key` value ([value-schemas.md](../format/value-schemas.md#string-form)), held for the flow's command ID and the step's name, whatever revision of the flow. A key is held for 7 days from the moment a hand-off of the step requests a run with it, whatever that run does afterwards, a refusal at its boundary included; while an offer a hand-off of the step made with it is open; and for 7 days from the moment the person takes such an offer. A hand-off whose key is held requests nothing: the instance settles `skipped` with reason `deduplicated`, and its row names the run or the offer that holds the key.
2. **The person.** A step that also has `person: offer` makes an offer with reason `person_offer` instead of a run, whatever its caps, which bound only the runs a step hands off.
3. **The live cap.** When the runs the step handed off, from any run of the flow's command, that aren't terminal number its `max_live`, the hand-off makes an offer with reason `live_cap` instead of a run.
4. **The daily cap.** When the step handed off `max_per_day` runs since the start of the current day, in the time zone the runtime's clock is set to when the hand-off is made, it makes an offer with reason `daily_cap` instead.
5. **The hand-off.** Otherwise the flow-run caller requests the child's run under the step's grant, and the instance settles `handed_off` in the same commit, naming the run, so the flow never waits for it.

An item over a cap becomes an offer and is never dropped (`ARCHITECTURE.md` §4.9), and since every offer a hand-off makes holds its key, the same item handed off again while the offer is open is deduplicated rather than offered twice. The 7 days are measured on the wall clock from the instant recorded with the hand-off or the taking, like the deduplication window of request IDs ([envelopes.md](envelopes.md#request-ids-and-deduplication)).

### Offers and waiting steps

[`offer.list`](#offerlist) lists what flows left for the person: each offer while it is open and its child's file and its flow's are there ([flows.md](../policy/flows.md#offers)), and each waiting step while it is parked on the person ([flows.md](../policy/flows.md#waiting-steps)). Taking or dismissing an offer and opening or skipping a waiting step are human decisions, made only in the app ([decisions.md](../policy/decisions.md#flows)); no operation here makes one, and `app.open` with view `attention` brings the person to them.

### Step rows

A flow's run has one row for each instance of each step, service and scope of its block: one for each item of the fan-out scope around it, or one when there is none, and for a step with `for_each`, its row as a whole, with `fans_out` true, followed by one row per item of its own. Rows follow [`command.graph`](#commandgraph)'s order of steps, and the instances of one step are in item order. The rows of a fan-out's items appear when its list is read.

The block is read from the revision the run names, or from the current file while it has the run's executable digest. Once neither is there, since [retention](../storage/retention.md) removed the revision's bytes and the file changed, the rows are the instances the run recorded, in the order they began, each with `kind` `call`, and a step that never began has none; `run.cancel` with `step` then names a step the run recorded.

| `lane` | The instance |
|---|---|
| `pending` | Hasn't begun, or has begun and waits for its next run to be requested |
| `parked` | Has begun, and nothing of it is in flight: a waiting step on the person, or a poll or a retry before its next attempt |
| `active` | Has a run in flight, from its request until it ends |
| `settled` | Has settled ([flows.md](../results/flows.md#how-a-step-settles)) |

`waiting` says what a pending, parked or active instance waits on, when that ends if it ends on its own, and the runs it waits behind; it is null when nothing holds it back.

| `waiting.on` | `lane` | The instance waits for | `until` | `run_ids` |
|---|---|---|---|---|
| `steps` | `pending` | The steps it follows to settle | Null | Empty |
| `readiness` | `pending` | Its scope's services to report ready | Null | The services' runs |
| `max_parallel` | `pending` | A place under its flow's or its fan-out's `max_parallel` | Null | Empty |
| `lease` | `pending` | A lease for its scope's item ([flows.md](../results/flows.md#leases)) | Null | Empty |
| `person` | `parked` | The person to open or skip it | When its wait ends | Empty |
| `next_attempt` | `parked` | Its poll's next attempt, or its retry's delay | When it is due | Empty |
| `confirmation` | `active` | The person's answer to its run's confirmation | When the confirmation expires | Its run |
| `run_ahead` | `active` | Runs its queued run waits for: a run of its command outside its flow, unless a flow that allows several runs lets them run side by side, or a run sharing an `exclusive` name ([flows.md](../policy/flows.md#conflicts-and-exclusive)) | Null | Those runs |
| `running_limit` | `active` | A place under the running cap, or under the requesting client's own | Null | Empty |

Every other member:

- **`item_label`** names the item the last index of `items` counts, a step's own item or the item of the fan-out scope around it, read from that item's value when the row is read: a string is its own label, a number or a boolean its JSON text, and an object the first of its members `label`, `name`, `title` and `id` that holds a string or a number, read as one. White space and control characters at either end go, and each run of them inside becomes one space; a label longer than 80 characters keeps its first 79 and ends with `…`. It is null when `items` is empty; when the value is null, an array, an object with none of those members, or a string with nothing left; and when the value can't be read again: once the flow's run ends, what its steps reported is gone, and with it every list read from it; and once [retention](../storage/retention.md) removed the bytes of the revision the run names, every list is.
- **`settled`, `reason` and `failed`** are how the instance settled, why, and whether it failed ([flows.md](../results/flows.md#how-a-step-settles)), each null until it settles.
- **`run_id`, `run_state` and `task_status`** are those of its latest attempt's run, null before its first.
- **`attempts`** lists each dispatch of the instance in order: its attempt and claim numbers as `parent` counts them, its run, that attempt's state, and when it started and ended. A poll's attempts share its one run, each with its own record, and `until_held` says whether the attempt's assertion held over its accepted outputs.
- **`offer_id`** names the offer an offering instance made, **`handed_off_run_id`** the run a detached instance handed off, and **`duplicate_of`** the run or offer that held a deduplicated instance's key; each is null otherwise.
- **`offer_state`** is what has become of that offer when the row is read: `open`, or how it closed ([flows.md](../policy/flows.md#offers)), `taken`, `dismissed`, `expired` when its lifetime passed, or `child_changed`. It is null when `offer_id` is, and an offer that closes after its flow's run ended changes the row that `run.steps` lists.
- **`began_at`** is when the instance began, first leaving `pending`, and **`settled_at`** when it settled; each is null before.

Instants are the runtime's wall clock at the commit that recorded them. A park's `until` is the wall-clock instant recorded with it, while the park itself ends on the flow's clock ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)), so once the wall clock is set the two can differ by as much as it moved.

### Step reasons

| `reason` | `settled` | The instance |
|---|---|---|
| `condition` | `skipped` | Its `when` didn't hold, which is checked before its inputs |
| `input_unavailable` | `skipped` | An input, `over` or `dedupe_key` it reads isn't available ([flows.md](../format/flows.md#when-an-input-isnt-available)) |
| `stopped_by_failure` | `skipped` | A failed step stopped its list, or a failed item its fan-out, under `on_failure: stop` |
| `flow_stopped` | `skipped` | Its flow was stopped by a cancellation, a withdrawn requester, a new generation, a revocation or a disable of the flow or a child, or lockdown, while it was pending or parked on the person, and it is no clean-up step that still runs ([flows.md](../policy/flows.md#clean-up-steps-after-a-stop)) |
| `flow_deadline` | `skipped` | Its flow reached its deadline while it was pending or parked on the person |
| `flow_interrupted` | `skipped` | A step run of its flow settled `interrupted_unknown` at a restart while it was pending or parked on the person |
| `wait_expired` | `skipped` | Its `wait_seconds` passed while it was parked on the person, or, in a flow case's run, its stub didn't open it ([verification.md](../results/verification.md#a-flow-case)) |
| `person_skipped` | `skipped` | The person skipped it in the app: a waiting step, or a clean-up step of a stopped flow |
| `unattended` | `skipped` | It has `person: skip`, in an unattended flow run ([flows.md](../policy/flows.md#person-steps)) |
| `deduplicated` | `skipped` | Its hand-off's key was held ([above](#detached-runs)) |
| `service_not_ready` | `skipped` | A service of its scope never became ready |
| `person_offer` | `offered` | It has `person: offer` |
| `live_cap` | `offered` | Its hand-off was over `max_live` |
| `daily_cap` | `offered` | Its hand-off was over `max_per_day` |
| `invalid_binding` | `refused` | A value it bound is invalid for its child's declaration |
| `too_many_items` | `refused` | Its `for_each` list is longer than `max_items` |

`ran` and `handed_off` carry no reason. An offer's own reason is its offering instance's.

### `run.steps`

Lists the step rows of a flow's run, as [above](#step-rows), paged. `state` is the flow's run state. A flow case's run plays its steps rather than requesting them ([verification.md](../results/verification.md#a-flow-case)), so its rows settle with no run and no attempt. A run that is no flow's is `invalid_params` with reason `not_a_flow` at `/params/run_id`.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `run_not_found`, `invalid_params`, `invalid_cursor`.

### `offer.list`

Lists the open offers that wait for the person and the waiting steps parked on the person of every flow run the principal observes, newest `made_at` first, then by flow run ID, then in step row order; with `run_id`, those of that flow's run alone, whether it is still running or has ended. An offer carries its ID, its reason and its inputs as it bound them, each sensitive one masked; a waiting step carries none of those, since its run's inputs are bound only when the person opens it. An offer made for a fan-out's item, its step's own or its scope's, carries that item's `item_label`, by the rule of the [step rows](#step-rows) but read from the offer's own inputs, since an offer outlives the lists its flow read: from the input that binds the whole item, and otherwise from the ones that bind its `label`, `name`, `title` or `id`. It is null when the inputs hold none of these, for an offer of no item, for a waiting step, and once [retention](../storage/retention.md) removed the bytes of the revision the flow's run names. A sensitive input never gives one: no item reaches a sensitive parameter ([composition.md](../format/composition.md#type-checks)), and an input held as a commitment is passed over. `made_at` is when the offer was made or the step parked, and `expires_at` the wall-clock instant recorded then for the end of its lifetime ([flows.md](../policy/flows.md#offers)) or its `wait_seconds`, which end on the flow's clock, as a park's `until` does ([above](#step-rows)). A `run_id` that names no flow's run is `invalid_params` with reason `not_a_flow` at `/params/run_id`.

- **Capability:** `runs.observe_own`, `runs.observe_scheduled` or `runs.observe_all`.
- **Errors:** `run_not_found`, `invalid_params`, `invalid_cursor`.

## Schedules, app and settings

None of these approves, grants, enables, registers or enrolls anything: those are human decisions in the app (`ARCHITECTURE.md` §4.5, §9.2).

### `schedule.list`

Lists schedules, ordered by command ID, then schedule ID. The `scheduling` area defines schedule states.

A schedule is an entry of its command file's `schedule`, which a client writes with [`proposal.create`](#proposalcreate) or [`proposal.update`](#proposalupdate), and current eligibility turns it on ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)). Every schedule it lists, and the one `schedule.show` returns, also carries where it came from and when its state was decided:

- **`proposed_at`** is when the runtime stored the schedule: when the version first qualified at that position. **`proposed_by`** is null for such a schedule. A schedule stored apart from its file before schedules moved into the files carries the principal that proposed it, by ID as `command.revisions` names a writer, and when it was proposed.
- **`enablement_recorded_at`** is when the chain recorded what turned the schedule on or paused it, the later of the admission in force, whose approval turned on every entry of its version, and the schedule's own latest `schedule_enablement` record in the current chain: one with `enabled` true when the person resumed it, `enabled` false when the person paused it. It is null while neither is in the current chain, as for a schedule whose command has no admission since a re-trust. A pause the runtime makes appends no record ([schedules.md](../scheduling/schedules.md#states)), so it leaves this time as it was, and the schedule's `cause` says why it is paused. Independent eligibility appends no record and fabricates no timestamp or generation.
- **`due_if_enabled_at`** is, for a schedule the scheduler does not evaluate, a `paused` one ([states.json](../scheduling/states.json)), the first instant its timing makes due after the operation is served, by the time rules of [occurrences.md](../scheduling/occurrences.md#time-rules): the instant its first occurrence would be due if it were resumed then ([schedules.md](../scheduling/schedules.md#turning-on-and-resuming)). It is null when no instant after then is due, as for a `once` timing already past, and for a schedule the scheduler evaluates, whose next due instant is `next_due_at`.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`, `invalid_cursor`.

### `schedule.show`

Returns one schedule with the `scheduling` area's object and its most recent occurrences, newest first, at most 20, and `admission_generation`, the command's approval in force: its current admission generation when no revocation covers it, null otherwise. A resume of the schedule names the applicable generation, or null without one ([decisions.md](../policy/decisions.md#decisionschedule)).

`enable_refusal` forecasts a resume that names `admission_generation`, by the requirements the approval of a version checks for each of its entries: the `schedule_refused` reason ([errors.json](../scheduling/errors.json)) of the first requirement other than the schedule's state that would refuse it, in the order [schedules.md](../scheduling/schedules.md#turning-on-and-resuming) lists them, checked against the state when the operation is served; null when none would. Use `generation_not_current` when neither a current approval nor independent eligibility holds. For a flow it also forecasts `flow_waits_for_person` and `flow_not_unattended`, the two requirements only a flow has. Like `run.preview`'s gates, it forecasts and decides nothing: the decision checks every requirement again.

The object carries the schedule's `overlap` choice, `block` when its entry names none ([occurrences.md](../scheduling/occurrences.md#overlap)). For a schedule of a flow, `step_forecasts` is what each of its call steps and services does when the schedule requests the flow, each the `scheduling` area's `step_forecast` ([schedules.md](../scheduling/schedules.md#flows)), computed when the operation is served; the member is absent for a schedule of any other command. It is the engine's reading of author statements and the person's grants, never a judgement that a step is safe (`ARCHITECTURE.md` §4.8).

- **Capability:** `catalogue.read`.
- **Errors:** `not_found` (resource `schedule`).

### `app.open`

Asks the app to show a view, launching the app when needed. It changes nothing; the person acts in the app. Repeating it brings the view forward again. The `review`, `root`, `profile`, `secret` and `client` CLI families use it.

- **Capability:** `app.open`.
- **Errors:** `app_unavailable`, `command_not_found`, `ambiguous_command`, `run_not_found`, `not_found`.


### `root.list`, `profile.list`, `profile.show`, `secret.list`, `export.status`


Report human-owned configuration so clients can explain state without changing it. Lists are ordered by root name, profile name, slot name and export path. `root.list` says whether the principal may write proposals in each root. `profile.list` lists every stored profile, with `stored` true, and every shipped preset no stored profile of its name holds, with `stored` false, `preset` naming it, `used_by` 0 and the `revision` its first grant stores, so an agent sees every name a command's `profiles` can list. `profile.show` carries the `environment` area's profile object; profiles never hold secrets. It answers for a stored profile, with `stored` true, and for a shipped preset no grant has stored, with `stored` false, `preset` naming it, the preset's content, and the `revision` its first grant stores: 1, or the one after the last revision of a deleted profile of that name ([profiles.md](../environment/profiles.md#presets)). `secret.list` shows slot names and grants: no value, nothing derived from one, and no keychain access (`ARCHITECTURE.md` §8.4). It lists the slots the store holds, and each slot's grants are the approvals in force that grant it, by command ID and then variable, with the executable digest each approval covers. A slot's `value_set_at` is when its value was last set: the slot's creation, or the latest `decision.secret_set` that replaced it ([decisions.md](../policy/decisions.md#decisionsecret_set)); it is a time and says nothing about the value. Its `referenced_by` lists the commands whose current, valid file names the slot in its `env`, by command ID and then variable, whether or not an approval grants it, so a client tells a slot an approval grants from one a proposal only asks for. A grant naming a slot the store doesn't hold appears under no slot; its runs end with `secret_unavailable`. `export.status` reports the Raycast export manifest (`ARCHITECTURE.md` §9.4): the export folder's absolute path, and each row with its path relative to that folder, its state, computed as [manifest.md](../export/manifest.md#state) says when the operation is served, and `generated_at`, when Overcoil last wrote that shim, the row's `generated_at` ([manifest.md](../export/manifest.md#a-row)).

- **Capability:** `catalogue.read`.
- **Errors:** `invalid_cursor` for the lists; `not_found` (resource `profile`) for `profile.show` on a name that is neither stored nor shipped.

### `secret.import`

Asks the person to save values from one file as secret slots, so no agent opens the file or handles a value (`ARCHITECTURE.md` §8.4). Its parameters are the decision a `secret_import` request holds, `decision.secret_import`'s `decision` form ([decisions.md](../policy/decisions.md#decisionsecret_import)): the file and its entries, each a slot with a key or the whole file. It is [`request.create`](#requestcreate) with kind `secret_import` and that decision, with the same checks, the same one request per decision, and the same result, except that a fault in the decision is at its member under `/params` rather than under `/params/decision`. It reads nothing from the file, and nothing it answers says whether the file exists. The person answers the request in the app, where the runtime reads the file once they approve and saves every entry that gives a value; `request.status` then reports it `decided` with each entry that gave none, and `secret.list` lists the slots.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `invalid_params`, `too_many_requests`, `integrity_lockdown`.

### `secret.add`

Asks the person to save a value typed into the command line under a slot, for a person who uses only the command line (`ARCHITECTURE.md` §8.4). Its parameters are the slot, checked as `decision.secret_set` checks it, and the value, 1 to 16,384 bytes of UTF-8 with no NUL, refused as `decision.secret_set` refuses one, at `/params/value` and never echoed ([decisions.md](../policy/decisions.md#decisionsecret_set)). It records a request of kind `secret_add` as [`request.create`](#requestcreate) records one, holding the slot alone, `{"slot": ...}`, and answers with its ID and state. The value is held only in the runtime's memory, under the request's ID: never in the request, a log line, a result, an error or the store, and dropped when the person saves it, declines the request or it expires, or the runtime stops ([decisions.md](../policy/decisions.md#requests)). A pending request of the same principal for the same slot answers in place of a new one, and holds the newer value. The person saves it in the app with presence ([decisions.md](../policy/decisions.md#decisionsecret_add)). It is not deduplicated, so no record derived from the value is kept, and the MCP adapter offers no tool for it ([surface.json](../mcp/surface.json)).

- **Capability:** `proposals.write`.
- **Errors:** `invalid_params`, `too_large`, `too_many_requests`, `integrity_lockdown`.

### `profile.save`, `profile.delete`

Save, edit or delete a profile that no approval in force names, with no decision ([decisions.md](../policy/decisions.md#profiles-the-agent-changes), [decision 0027](../decisions/0027-place-what-the-main-window-held.md)). `profile.save` takes the name, the revision it starts from and the whole profile object, and `profile.delete` the name and its current revision, as `decision.profile_save` and `decision.profile_delete` take them, without presence. The runtime checks and appends each as that decision does. A profile some command's current, unrevoked admission names is refused with `profile_in_use`, naming those commands; the principal asks for that change with [`request.create`](#requestcreate). In integrity lockdown it is `integrity_lockdown`.

- **Capability:** `proposals.write`. **Deduplicated.**
- **Errors:** `invalid_params`, `revision_conflict`, `not_found` (resource `profile`), `profile_in_use`, `integrity_lockdown`.

### `export.raycast`

Makes the export folder hold exactly the Raycast shims of the commands whose files list `raycast` in `buttons` (`ARCHITECTURE.md` §9.4, [raycast.md](../export/raycast.md), [manifest.md](../export/manifest.md#following-the-files)), at once, as the runtime does on its own after each catalogue change. It names no commands: which commands are exported is each file's `buttons` ([decision 0027](../decisions/0027-place-what-the-main-window-held.md)), which an agent changes by changing the file and the person with the Commands window's switches. The export folder is `<support>/exports/raycast/` ([layout.md](../storage/layout.md)), which the person adds to Raycast as a script directory and which the runtime creates before the first shim ([raycast.md](../export/raycast.md#where-raycast-finds-the-shims)); nothing else in Overcoil writes there.

The runtime builds each such command's shim from its entry as the served catalogue holds it, with the command-line tool at `~/.local/bin/overcoil` under the login user's home. A command whose file lists `raycast` but can't be exported is left out, and reported by its `raycast_refusal`, never written. It plans the export against the manifest and the folder, carries it out, and commits the `export` transaction ([transactions.md](../storage/transactions.md#export)). The result names the folder and, by path relative to it, what was written (added or changed), left unchanged, removed, and left alone as a conflict with its reason. It serializes with every managed write.

Exporting approves, grants, enables and enrolls nothing, and it is not a human decision: a shim's runs pass every gate when they happen, and it runs only as a principal the person enrolled.

- **Capability:** `exports.write`. **Deduplicated.**
- **Errors:** none of its own: a command that can't be exported is left out, never refused.

### `key.record`

Records that a Stream Deck key names a command ([stream-deck.md](../export/stream-deck.md#key-records)). The runtime keeps the command ID with the calling principal and the time, and doesn't look the ID up, so the answer is the same for an ID no file claims, one the principal can't see and one it can: a record reveals nothing about which commands exist. A second record of an ID already recorded, by any principal, changes nothing, so recording is idempotent without a request ID. A record is never removed, and condition 4 of the no-approval rule reads every one ([approval.md](../policy/approval.md#commands-that-need-no-approval)): where the button setting is stricter it makes a command need approval, and never the reverse. Recording approves, grants, enables and runs nothing.

- **Capability:** `keys.record`.
- **Errors:** `integrity_lockdown`.

### The settings file

No operation here changes a preference. The person's preferences are the members of the settings file ([settings-file.md](../storage/settings-file.md)), which `runtime.status` reports with the file's problems, and the file itself is how the command-line tool and the MCP adapter change one: the person or their agent edits it, and the runtime reads it on save. The app's own controls change a line of it with `settings.set`, which only the approval endpoint serves ([decisions.md](../policy/decisions.md#preferences-the-app-writes)).

### `retention.show`

Reports the retention limits ([retention.md](../storage/retention.md#limits)) so clients can explain what is kept without changing it; they change only in the app, with `decision.retention` ([decisions.md](../policy/decisions.md#decisionretention)), or with a line of the settings file the person approves there ([settings-file.md](../storage/settings-file.md#safety-values-the-file-asks-the-chain-decides)). Both members have the shape that decision names, `retention_choice`.

- `global` carries the global limits in force on the chain, or the defaults where no record sets one. Its limits are never null, `command_id` is null and `metadata_only` is false.
- `command` is null without the `command` parameter. With it, `command` carries that command's own values in force: each limit null where the command has none of its own, so the global value applies, and `metadata_only`, true when the command keeps metadata only, by its own value or the global one. Its `artifact_budget_bytes` is always null, since the budget is global. The limit a run of the command is held to is the smaller of the two values, unless the person approved the command's own looser value, which then holds alone.
- The command may be in any catalogue state, a missing or archived file's entry included, as `decision.retention` accepts it.
- **`usage`**, with the `usage` parameter true, is what the store keeps for the scope when the operation is served: the command's with the `command` parameter, and the whole store's without it. `runs` counts the scope's runs, whose rows retention never removes; `runs_with_payloads` the terminal runs whose output and result are still kept; `output_bytes` the bytes of the captured output stored for those runs; `artifacts` and `artifact_bytes` the artifacts whose content is kept, with the sizes they were admitted with; and `state_bytes` and `state_files` the sum of the latest measurements of the scope's routine state directories, each counted up to its bound as a command's `state` reports it ([run-directories.md](../results/run-directories.md#routine-state)). Without the parameter, `usage` is absent.
- **`preview`**, when the request names one, is what the retention job ([retention.md](../storage/retention.md#the-job)) would remove at once if the scope's limits were the preview's and every other limit stayed as it is: the number of runs whose output and result it would remove, with their stored output bytes, and the repair packages and the source revisions whose bytes it would remove, with those bytes. Reading it removes and records nothing. The preview names its scope and values as `decision.retention` does, and they are checked as that decision checks them ([decisions.md](../policy/decisions.md#decisionretention)): a value it would refuse is `invalid_params` at its member under `/params/preview`, and a `command_id` other than the `command` parameter's command, or other than null without one, is `invalid_params` at `/params/preview/command_id`. Artifact content is not in it: an artifact keeps the expiry set when it was admitted, so a lower limit removes none at once, and `metadata_only` removes nothing at once either, since it applies to runs that start after the decision. Without a preview in the request, `preview` is absent.

- **Capability:** `catalogue.read`.
- **Errors:** `command_not_found`, `ambiguous_command`.

## Diagnostics and events

A check is a named diagnosis. This area defines the runtime checks; the area that owns another condition names its checks, such as the `environment` area's agent CLI probes.

| Check | Reports |
|---|---|
| `runtime.connection` | Whether the client reaches the runtime and completes `session.hello`, with the `runtime_unavailable` reason when it doesn't. The CLI evaluates it locally. |
| `runtime.version` | The runtime and client versions, and whether they share a protocol version |
| `runtime.integrity` | Whether the policy chain verified or Overcoil is in lockdown, and the cause |
| `runtime.full_disk_access` | The latest Full Disk Access check (`ARCHITECTURE.md` §2.5), with `details.state` as `runtime.status` reports it: `ok` when `granted`; an `error` with the `grant_full_disk_access` next step when `missing`; a `warning` when `unknown` |
| `runtime.queue` | Running and queued runs against their limits |
| `runtime.keep_awake` | Whether the runtime keeps the Mac out of idle sleep while something runs ([decisions.md](../policy/decisions.md#keeping-the-mac-awake)), with `details` as `runtime.status` reports `keep_awake`: `ok`, unless a running process calls for the assertion by its scoped setting and it could not be taken, because macOS refused it or the platform has none, which is a `warning` |
| `runtime.auto_update` | The updater ([auto-update.md](../scheduling/auto-update.md#what-can-be-seen-of-it)), with `details` holding `auto_update`, the setting in force, `last_check` and `next_check_at` as `update.status` reports them, and `outcome`, the updater's failure's reason or null: `ok` while the setting is on and no failure stands, with a `warning` naming the reason when one does; `ok` and `details.auto_update` false while it is off; and a `warning` when the runtime runs from a copy outside the Applications folders, from which it never checks. It reports no path, tag or output |
| `runtime.bash` | Whether the Bash Overcoil ships is an executable file in the runtime's bundled Bash directory ([bash.md](../environment/bash.md)), with `details.path` naming it, or null when the runtime has no such directory: `ok` when it is; otherwise an `error`, since no `bash` block can run. Nothing starts it |
| `runtime.privacy_grants` | A probe: the privacy grants a run without approval would start with ([approval.md](../policy/approval.md#commands-that-need-no-approval)). For `<support>/bash/bash` and each command's bundle under `<support>/bash/commands/` ([layout.md](../storage/layout.md#under-the-application-support-directory)), it starts the program as a run without approval starts, with its responsibility disclaimed, from `/` with the baseline environment, and has it replace itself with a probe program in `Overcoil.app` that asks macOS's `TCCAccessPreflight`, which raises no dialog and writes no privacy record, about Full Disk Access, the Documents, Desktop and Downloads folders, removable and network volumes, Accessibility, Screen Recording and Input Monitoring ([decision 0028](../decisions/0028-give-each-command-its-own-privacy-identity.md)). Before it starts a command's bundle, it makes the bundle the one a run would start, under the name its `Info.plist` carries. When the runtime can't sign a command's bundle ([decision 0065](../decisions/0065-sign-each-commands-bundle-ad-hoc.md)), it asks only from `<support>/bash/bash` and starts no bundle. `ok` when no program holds any of them; a `warning` when one does, with `details.grants` listing each `path` (`<support>/bash/bash`, or the command's bundle), its `command_id` (null for the shared copy) and the `services` granted, named `full_disk_access`, `documents`, `desktop`, `downloads`, `removable_volumes`, `network_volumes`, `accessibility`, `screen_recording` and `input_monitoring`, since every run without approval that starts from that program has them and the person removes them in System Settings; a `warning` with `details.reason` `cannot_tell`, still listing the grants it found, when the runtime can't start a run without approval, the call can't be found, or the probe of a program can't start or doesn't answer for every service, as for a bundle whose `Info.plist` isn't one the runtime writes. The probe program is the runtime helper's own executable, so a runtime started outside the helper's bundle can't tell. It never reports a run as safe or limited |
| `client.credential` | Whether the client's credential file exists, is trusted and authenticates |

### `doctor.report`

Runs passive checks: no process, network request, probe or keychain unlock (`ARCHITECTURE.md` §5.2). Without `checks` it runs every passive check, and it lists the probes `doctor.probe` accepts. Findings follow the order of the table above, then the other areas' passive checks in their registries' order; the two checks the client evaluates are not among them.

- **Capability:** `diagnostics.read`.
- **Errors:** `invalid_params` (an unknown check, named in `details.unknown_checks`).

### `doctor.probe`

Runs explicit, disclosed probes, such as checking that an agent CLI is signed in. A probe may start a process, so probes run only when requested, and each reports what it ran (`ARCHITECTURE.md` §5.2, §5.4).

- **Capability:** `diagnostics.probe`.
- **Errors:** `invalid_params` (a check that isn't a probe, named in `details.unknown_checks`).

### `log.read`

Reads the runtime log ([runtime-log.md](../storage/runtime-log.md)): the runtime's start, stop and version, migrations, start failures, lockdown, panics, connections a client broke, missed schedules, and the ID and code of each problem it recorded. It reads the kept files, oldest first, and returns the newest `lines` entries whose `level` is `min_level` or above, whose `event` is among `events` when that is given, and whose `at` is `since` or later when that is given, oldest first. `truncated` is true when older entries that match were left out. A line that isn't an entry is skipped, and so is a file that can't be read; a log with no file reads as no entries. Every entry is served to every principal that may call it, since an entry names only a problem or a schedule, each by an ID whose own read decides who sees it. It decides nothing and changes nothing.

- **Capability:** `diagnostics.read`.
- **Errors:** `invalid_params`.

### `events.watch`

Subscribes to change events, so clients can refresh instead of polling. Each topic needs a capability and delivers one event: `runs` needs `runs.observe_own` or `runs.observe_all` and delivers `run.state` for the runs the principal can observe; `catalogue` needs `catalogue.read` and delivers `catalogue.changed`; `schedules` needs `catalogue.read` and delivers `schedule.changed`; `attention` needs `runs.observe_all` and delivers `attention.changed`; `runtime` needs none and delivers `runtime.changed`.

- **Topics served.** The runtime serves the `schedules` and `attention` topics, one per subscription. A request whose `topics` is anything but `["schedules"]` or `["attention"]` is `invalid_params` at `/params/topics` and subscribes to nothing.
- **`attention.changed`** carries `runtime.status`'s `attention_items` and is sent each time that count changes after the subscription opens; the count as it stands when the subscription opens is not sent.
- **`schedule.changed`** carries a listed schedule's state and next due instant. It is sent when the approval of a version creates a schedule, and when a schedule's state, revision or next due instant changes afterwards: by a person's decision about it or about its command's approval, and by an evaluation that settles an occurrence or pauses the schedule. The schedules as they stand when the subscription opens are not sent, and a removed schedule sends nothing, since `schedule.list` no longer lists it.
- **Capability:** none to subscribe; each topic as above.
- **Errors:** `invalid_params`, `capability_denied`.
