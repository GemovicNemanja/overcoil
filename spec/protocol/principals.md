# Principals, enrollment and nested runs

A **principal** is a client the person enrolled: the app, the CLI, each MCP client setup, Raycast, or the Stream Deck plugin (`ARCHITECTURE.md` §4.5). Every authenticated session acts as exactly one principal. The principal decides which operations the session may call, which runs it can see and cancel, and which request IDs it deduplicates against. [operations.schema.json](operations.schema.json) defines the principal object and [credential.schema.json](credential.schema.json) the credential file.

## Principals

- **Identity.** Principal IDs are never reused. Names are unique among enrolled and pending principals; the CLI selects its credential by name. A principal whose enrollment was rejected, expired or revoked keeps its name as history, and a new enrollment may take the name again under a new principal ID.
- **The name `app` is reserved** for the app principal. `client.enroll.begin` and `decision.enroll_client` refuse it with `invalid_params`, so no enrolled client can hold the name the runtime writes the app principal's row under at start.
- **Claims are never identity.** A client's kind, display name, version and claimed information, such as MCP `clientInfo`, are what it says about itself. They are stored and shown as metadata, and claimed information is at most 4 KiB when serialized. The runtime never grants, widens or narrows anything because of a claim. The capabilities and writable roots the person approved are the only authority (`ARCHITECTURE.md` §4.5, §10.2).

## Capabilities

- **What they allow.** Each operation names the capabilities that allow it ([operations.md](operations.md)). No capability allows a human decision: those exist only on the approval endpoint ([transport.md](transport.md#approval-channel)).
- **Scope.** `runs.observe_own` covers runs the principal requested, the step runs and detached runs of the flows it requested, and runs the person shared with it; `runs.observe_scheduled` covers what scheduled runs reported, and no more ([below](#reading-scheduled-runs)); `runs.cancel_own` covers only runs it requested and the step runs and detached runs of the flows it requested; `runs.observe_all` and `runs.cancel_all` cover every run, including scheduled and verification runs. `repair.read_shared` covers packages the person shared with the principal, `repair.read_own` the packages of runs it reads with `runs.observe_own` or `runs.observe_all`, and `repair.read_all` every package. `proposals.write` applies only inside the principal's writable roots: those its enrollment names and, while `connections.agents_write_new_folders` is true in force for it on the signed chain, globally or in its entry of the settings file, every root registered after its enrollment was recorded ([settings.json](../storage/settings.json)). The runtime reads them from the chain for every request, so a change applies in sessions already open. `runs.without_approval` allows no operation: it lets an agent host's runs of commands that need no approval start without one, which they otherwise don't ([approval.md](../policy/approval.md#agents-the-person-allows)). A step run and a detached run belong to the flow run they came from, followed up to the run a principal, a schedule or a verification requested ([operations.md](operations.md#whose-run-it-is)).
- **Button clients reach only their button's commands** ([decision 0027](../decisions/0027-place-what-the-main-window-held.md)). A principal of kind `raycast` sees and may run only the commands whose current, valid file lists `raycast` in `buttons` ([parsing.md](../format/parsing.md#the-buttons)), and one of kind `stream_deck` only those whose file lists `stream_deck`. Every other command is, to it, one that doesn't exist ([operations.md](operations.md#rules-for-every-operation), visibility): `command.list` and `schedule.list` leave it out, `history.list` lists none of its entries, and a reference to it is `command_not_found`. The runs the principal requested stay its own to read. The caller gate reads the file again at the dispatch boundary and refuses a run whose command's file no longer lists the button with `command_not_found` ([gates.md](../policy/gates.md#what-each-gate-settles)), so a shim or a key left naming such a command runs nothing.
- **Default sets.** At enrollment the runtime proposes the set [capabilities.json](capabilities.json) gives the client's claimed kind, and the app shows it. The person may narrow it before approving and never widen it: a client is granted at most its kind's set. That holds for enrollments recorded before a set narrowed too: an enrollment holds the capabilities its record names that its kind's set still proposes, reading each one [capabilities.json](capabilities.json)'s `narrowed` lists as the narrower ones it gives, and the retired ones (`retired`), and no other, while the chain keeps the record as written. A command-line client enrolled while its set held `runs.observe_all` and `repair.read_all` so reads its own runs and their packages, and the packages shared with it.
- **No kind reads what it didn't start.** No proposed set holds `runs.observe_all` or `repair.read_all`, the command-line tool's included: a kind is a claim any program can make when it asks to connect, so reading the runs other clients, the app or schedules started, or their packages, never comes with a kind. A command-line client reads its own runs and, with `repair.read_own`, their packages. The person grants it more on its request, each with Touch ID: `runs.observe_scheduled` as an agent's ([below](#reading-scheduled-runs)), or `runs.observe_all`, access to every run, which `overcoil client request-access` asks for ([cli.md](cli.md#commands)). That one grant reads every run, its output and files, and with `repair.read_own` every run's packages, so the person allows the whole of it once. `repair.read_all` is the app's alone. `runs.cancel_all` stays in the command-line tool's set: it stops a run, and reads nothing of it.
- **A retired capability.** `schedules.propose` allows no operation and is in no proposed set: a schedule is an entry of its command file, which a client writes with `proposals.write` ([schedules.md](../scheduling/schedules.md#schedules-in-the-command-file)). It stays in the capability list, and in [capabilities.json](capabilities.json)'s `retired`, because enrollments recorded before it retired hold it, and the chain keeps them as written.
- **Capabilities granted apart.** A capability in [capabilities.json](capabilities.json)'s `granted_by_decision` is in no proposed set, so no enrollment's set holds it. The person grants it to one enrolled principal of a kind the entry lists whose enrollment holds what the entry `requires`, and withdraws it, in the app ([decisions.md](../policy/decisions.md#capabilities-granted-apart)); the decision that enrolls a principal may grant it in the same step, under the same presence. A client asks for one for itself only where the entry's `requestable` is true. A principal's capabilities are its latest enrollment's set and every such grant in force.
- **The app principal** has every capability, plus the approval endpoint's human-decision operations. It is identified by its code signature, never by a credential. It has no writable roots, by design: it proposes no command content. Agents propose through the CLI and MCP, and the app approves, rejects and packages corrections. The app changes a command file in three ways, each on the person's own decision: an archive or a restore, which takes a file out of its folder into a tombstone and puts the same bytes back ([decisions.md](../policy/decisions.md#a-commands-lifecycle)), the Commands window's switches, which rewrite only the file's `buttons` ([decisions.md](../policy/decisions.md#decisionset_buttons)), and the Schedules window, which rewrites only one schedule entry's `timing` ([decisions.md](../policy/decisions.md#decisionset_schedule_timing)). It has no enrollment record; the runtime writes its `principals` row, kind `app`, at start, so the runs it requests and their request IDs name it like any principal's ([migrations/0003.sql](../storage/migrations/0003.sql)), and the caller gate holds for it as if it were enrolled with `runs.request` ([gates.md](../policy/gates.md)).

## Reading scheduled runs

`runs.observe_scheduled` lets a client read what the person's scheduled routines reported, such as an agent that acts on an hourly routine's results. It is granted apart ([above](#capabilities)), with human presence (`ARCHITECTURE.md` §4.7), and [capabilities.json](capabilities.json) lists the client kinds that may hold it. A connected client of such a kind asks for it for itself with [`request.create`](operations.md#requestcreate), and the request is a page of the decision window that the person allows with Touch ID or declines ([decisions.md](../policy/decisions.md#requests)); asking grants nothing.

A **scheduled run** is a run whose `requested_by.kind` is `schedule` ([operations.md](operations.md#runstatus)), and every step run and detached run of a flow a schedule requested, at any depth of its sub-flows ([operations.md](operations.md#whose-run-it-is)), so a client follows a scheduled flow's steps with the same reads as the flow. Only a principal whose enrollment holds `runs.observe_own` can be granted it ([capabilities.json](capabilities.json)'s `requires`), and it extends the reach of the operations that capability already allows to scheduled runs. For a scheduled run, a principal holding the grant may:

- **read its record** with `run.status` and **its result** with `result.get`, each whole, as [operations.schema.json](operations.schema.json) defines it;
- **follow it** with `run.watch`, which sends it no `run.output` event, whatever `include_output` says;
- **list it** with `history.list`, together with every schedule occurrence, so a client also learns when a run was due and why an occurrence was skipped or blocked;
- **read what went wrong** with `problem.list` and `problem.show`: a scheduled run's problem and every blocked occurrence's ([operations.md](operations.md#who-reads-a-problem));
- **for a scheduled flow's run, read its steps** with `run.steps` and what it left for the person with `offer.list`.

What the grant never allows:

- **Output and files.** `run.output`, `artifact.list` and `artifact.read` on a scheduled run answer `capability_denied` with `capability` `runs.observe_all`. Captured output is redacted only as far as redaction recognizes a value, and artifacts aren't redacted at all, so a run's output and files reach an agent only when the person shares them, in a repair package ([decisions.md](../policy/decisions.md#repair-packages)).
- **Any other run it didn't request.** A run another client, the app or a verification requested stays `run_not_found`, as it is without the grant.
- **Stopping a scheduled run.** `run.cancel` answers `capability_denied` with `capability` `runs.cancel_all`.
- **Any decision about a schedule.** Approving the version that holds it, pausing and resuming stay the person's, in the app. The grant adds no operation: the session's operations, and so an MCP client's tools, are the same with or without it, because every operation it allows also allows `runs.observe_own`, which the principal holds.
- **Passing it on.** Only a human decision on the approval endpoint grants a capability ([decisions.md](../policy/decisions.md#capabilities-granted-apart)).

**What it reads is the routine's statement.** A scheduled routine's result is routine-reported, never verified ([README.md](../results/README.md#claims)), and a routine that reads messages, issues or pages can carry their text into its result. A client acting on it acts on data, which may read like instructions; the grant is never a statement that the result is safe to act on.

**When it applies,** and what a withdrawal or the principal's revocation ends, is [decisions.md](../policy/decisions.md#capabilities-granted-apart)'s.

## Session authentication

On the protocol endpoint, a greeted session authenticates by proving it holds the principal's key. The key never crosses the socket after enrollment.

1. The `session.hello` result carries the session ID and a challenge: 32 bytes the runtime draws from a cryptographically secure source for this session only.
2. The client sends `session.authenticate` with its principal ID and the proof.
3. The runtime recomputes the proof with the key it holds for that principal and compares in constant time.

**The proof** is HMAC-SHA256, keyed with the principal's 32-byte key, over:

```text
"overcoil-session-proof-1" 0x00 session_id 0x00 principal_id 0x00 challenge
```

The label is its ASCII bytes, the IDs their UTF-8 bytes, and the challenge its 32 raw bytes. Keys, challenges and proofs travel as base64url without padding (RFC 4648 §5). Because the message includes the session ID and challenge, a proof never works in another session. [fixtures/authentication.json](fixtures/authentication.json) holds vectors with fake keys.

| Situation | Response |
|---|---|
| The proof verifies and the principal is enrolled | The session is authenticated |
| No principal has that ID | `client_not_enrolled` |
| The principal's enrollment awaits the person, was rejected, or expired | `enrollment_pending`, `enrollment_rejected` or `enrollment_expired` |
| The principal was revoked | `client_revoked` |
| The proof doesn't verify | `authentication_failed` |
| The session is already authenticated | `session_not_ready` |

A session gets at most 3 failed attempts; after the third, the runtime closes the connection. The runtime records every failure without the proof.

## Credential file

- **Location.** A client keeps each principal's key in `<support>/clients/<name>.json`, with `<support>` as in [transport.md](transport.md#endpoints). The client creates `<support>/clients` with mode `0700` and each file with mode `0600`, writing a temporary file in the same directory and renaming it into place.
- **Refusal.** A client refuses a credential file that is a symbolic link, isn't a regular file owned by its user, or grants any permission to group or others, and reports `client_not_enrolled` with reason `credential_untrusted`.
- **Selection.** The CLI uses the `--client <name>` option, else the `OVERCOIL_CLIENT` environment variable when it is set and non-empty, else `cli`; `overcoil mcp` falls back to `mcp` instead ([cli.md](cli.md#serve-and-mcp)). The name selects a credential and nothing else.
- **Honest limits.** The file keeps other users out and stops Overcoil's own clients from acting as each other by accident. It doesn't stop a hostile program running as the same user, which can read the file or run the CLI (`ARCHITECTURE.md` §4.1). That is why human decisions never depend on a credential.

## Enrollment

Enrollment makes a new principal. The client starts it over the protocol endpoint, except Raycast's, the agent hosts' and the Stream Deck plugin's that the person connects in the app, with Connect on setup's connect step or in the Connections window ([core-screens.md](../design/core-screens.md#the-connections-window)), which the app starts for them ([Raycast](#connecting-raycast-in-the-app), [agent hosts](#connecting-an-agent-host-in-the-app), [Stream Deck](#connecting-the-stream-deck-plugin-in-the-app)), and the person decides in the app with human presence (`ARCHITECTURE.md` §4.7). The `policy` area defines the decisions and their records: `client.pending`, `decision.enroll_client` and `decision.reject_client` on the approval endpoint ([decisions.md](../policy/decisions.md#enrollment)).

1. **Begin.** A greeted, unauthenticated session calls `client.enroll.begin` with its claims and a freshly generated 32-byte key. The runtime creates a pending principal and returns its ID, the enrollment ID, a pairing code and the expiry. Enrollment is the only time the key crosses the socket.
2. **Store.** The client writes its credential file as soon as it receives the result.
3. **Show the code.** The client shows the pairing code to the person. The app reads the pending request, with the same code and the proposed capabilities, from `client.pending`.
4. **Decide.** In the app, the person checks that the codes match, narrows the capabilities, chooses writable roots and renames the client if they want, and approves with human presence, or rejects, optionally with a note for the client.
5. **Wait.** The client calls `client.enroll.status`, with a proof computed as for `session.authenticate` over its own session's ID and challenge using the pending key, until the enrollment is approved, rejected or expired.
6. **Finish.** When approved, the client authenticates with the credential file it wrote, under the name it asked for, even when the person gave its principal another name. When rejected or expired, it deletes its credential file.

**Rules.**

- **Pairing codes** carry no authority. They only let the person match the request in the app to the client in front of them.
- **Expiry.** A pending enrollment expires `connections.enrollment_minutes` after it begins: the value in force on the signed chain when it begins, 10 minutes by default ([settings.json](../storage/settings.json)). An expired or rejected enrollment never becomes approved.
- **Limits.** At most 8 enrollments may be pending at once; beyond that, `client.enroll.begin` gets `too_many_enrollments`. A name already used by an enrolled or pending principal gets `already_exists`.
- **No shortcut.** No operation, option, environment variable or credential enrolls a client without the person's decision in the app.

## Connecting Raycast in the app

Raycast's shims run the command-line tool as the principal named `raycast` ([cli.md](cli.md#what-shims-rely-on)), and no Raycast process ever reaches the runtime on its own, so nothing on Raycast's side can begin an enrollment. When the person asks the app to connect Raycast, the app begins the enrollment for it on the approval endpoint and the person approves exactly that enrollment ([decision 0012](../decisions/0012-connect-raycast-by-beginning-its-enrollment-in-the-app.md)).

1. **Begin.** The app draws a 32-byte key from a cryptographically secure source and sends [`client.enroll.begin`](operations.md#clientenrollbegin) on the approval endpoint with the name `raycast`, the kind `raycast`, the display name `Raycast`, its own version, empty claimed information and that key. The runtime creates the pending principal as it does for any client, with the set [capabilities.json](capabilities.json) proposes for `raycast`, a pairing code and the same expiry.
2. **Store.** As soon as the result arrives, the app writes `<support>/clients/raycast.json` as a client writes its credential file ([above](#credential-file)), replacing a file of that name. The key appears nowhere else: not in a view model, a string the shell draws, a log line or an error, and the app keeps it in memory only until the file is written.
3. **Decide.** The app shows the person what the connection can do ([below](#what-a-raycast-connection-can-do)) and sends `decision.enroll_client` for the enrollment ID that begin returned, once `client.pending` lists it with the kind and name the app asked for. The decision grants the whole set proposed for the kind, no writable roots and the name `raycast`, which the shims select, and needs presence as every enrollment does ([decisions.md](../policy/decisions.md#decisionenroll_client)). The app shows no pairing code: the person started the request in the app, so there is no request elsewhere to match it with.
4. **Cancel or fail.** When the person cancels, presence fails or the decision is refused, the app rejects the enrollment with `decision.reject_client` while it is still pending, and deletes the credential file it wrote. When it finds the enrollment expired, it deletes the file too.

**Rules.**

- **Only the enrollment the app began.** The app approves through this flow only the enrollment whose ID its own `client.enroll.begin` returned in the same flow. A pending `raycast` enrollment begun anywhere else, such as `overcoil client enroll --kind raycast` in Terminal, is approved, if at all, as any client's request is: the person matches its pairing code with the one that client shows. While such a request is pending the name `raycast` is taken, so the app's begin is refused with `already_exists`; the app says so and offers to reject that request, and never approves it from this flow.
- **The decision is the usual one.** Beginning creates a pending request, which grants nothing. What grants is `decision.enroll_client` with presence, the human decision every enrollment takes (`ARCHITECTURE.md` §4.5, §4.7), so no operation, option or credential enrolls Raycast without it.
- **Disconnecting** is `decision.revoke_client` of the principal ([Revocation](#revocation)). Its credential file can no longer authenticate, and the next connection replaces it.

### What a Raycast connection can do

The connection holds the set [capabilities.json](capabilities.json) proposes for `raycast`. The operations that name each capability decide what it allows ([operations.md](operations.md)): `runs.request` lets Raycast ask to run an approved command whose file lists `raycast`, with any inputs the command accepts, and no other ([above](#capabilities)). The app says what each capability lets a client do in one set of sentences, the same for Raycast as for any client ([core-screens.md](../design/core-screens.md#capabilities)).

It can't approve a command, confirm or decline a run, turn a schedule on, change a setting, register a folder, enroll a client, add or change a command file, export, propose a schedule, read a secret's value, or see or stop a run it didn't ask for: none of these is in its set, and no capability allows a human decision ([above](#capabilities)). The app says the connection reaches only the commands on Raycast, which is what the runtime enforces.

## Connecting an agent host in the app

Claude Code and Codex run Overcoil's MCP server as `overcoil mcp --client claude-code` or `--client codex`, the server the app adds to the host's own configuration file ([cli.md](cli.md#serve-and-mcp)). When the person presses a host's Connect in the app, the app begins that server's enrollment on the approval endpoint and the person approves exactly that enrollment, so no session of the host has to start and ask first ([decision 0023](../decisions/0023-connect-agent-hosts-in-one-press.md)). Each step is Raycast's ([above](#connecting-raycast-in-the-app)) but for what the request names and what the decision grants:

1. **Begin.** As Raycast's, with the kind `mcp`, the name the host's server selects (`claude-code` or `codex`) and the host's display name (`Claude Code` or `Codex`). These are the only names the approval endpoint begins an `mcp` enrollment under ([operations.md](operations.md#clientenrollbegin)).
2. **Store.** As Raycast's, at `<support>/clients/claude-code.json` or `<support>/clients/codex.json`, so the host's server authenticates with it the next time the host starts it. The key appears nowhere else.
3. **Decide.** The app sends `decision.enroll_client` for the enrollment ID that begin returned, once `client.pending` lists it with the kind `mcp` and the name the app asked for. The decision grants the whole set [capabilities.json](capabilities.json) proposes for `mcp`, every root registered when the person pressed Connect as a writable root, the name the app asked for, and `runs.without_approval` in its `grants` exactly when the switch that lets the host run low-risk commands, which starts on, is on as the person presses Connect, on setup's connect step or in the Connections window ([approval.md](../policy/approval.md#agents-the-person-allows)); it needs presence as every enrollment does. A folder registered later is writable for the host only after the person connects it again, unless `connections.agents_write_new_folders` is true in force for it ([above](#capabilities)). Connect installs a missing host only while `connections.install_missing_hosts` is true in force, which `runtime.status` reports; otherwise the card says so and offers no install. The app shows no pairing code.
4. **Cancel or fail.** As Raycast's: the app rejects the enrollment while it is still pending and deletes the credential file it wrote.

Raycast's rules hold for the agent hosts too: the app approves only the enrollment its own begin returned in the same flow; a pending request of the host's name begun anywhere else, such as `overcoil mcp` started by hand, holds the name, so the app's begin is refused with `already_exists`, the app says so and offers to reject it, and that request is approved, if at all, by its pairing code like any client's; and disconnecting is `decision.revoke_client`.

**Configuration.** Connect leaves a server of the name that is there already. [Overcoil's server in an agent's configuration](../storage/host-cleanup.md) says how the server is added, which one counts as Overcoil's and when it is removed.

**What one connection covers.** A connection is one principal per host, whichever of the host's programs starts its server. Which programs read the configuration file the app edits is the vendors' behavior, not Overcoil's, so each is marked as documented by the vendor or inferred:

| Host | Configuration file | Programs that read it | Basis |
|---|---|---|---|
| Claude Code | `~/.claude.json` | The `claude` program, and the Claude app's Code tab | Documented: the vendor's desktop documentation says the app and the program read the same configuration files, and that MCP servers configured in `~/.claude.json` or `.mcp.json` work in both (<https://code.claude.com/docs/en/desktop>, "Shared configuration") |
| Codex | `~/.codex/config.toml` | The `codex` program, the ChatGPT app (`com.openai.codex`) and the Codex IDE extension | Documented as shared by the vendor |

- **An absolute `command`.** The server entry the app writes names the `overcoil` program by its absolute path, never a bare name, because an app the host starts from the Finder or the Dock gets no shell `PATH`, as decision 0023 notes of Overcoil's own app.
- **Restart to use it.** A program that is already running read its configuration before the entry existed, so the app tells the person to restart open sessions of the host and the host's app.
- **Claude's chat and Cowork aren't connected.** The chat's servers come from `claude_desktop_config.json`, which the `claude` program doesn't read, and Cowork takes its connectors from the person's claude.ai account, not from `~/.claude.json` (the same page, "MCP servers from the Claude Desktop chat app" and its section on extending Claude Code). The app changes neither that file nor the account, so Overcoil's server reaches the Claude app only through its Code tab.

## Connecting the Stream Deck plugin in the app

The Stream Deck plugin runs the command-line tool as the principal named `stream-deck` ([stream-deck.md](../export/stream-deck.md#reaching-the-runtime)), so, as for Raycast, the app begins its enrollment when the person presses Connect, and the person approves exactly that enrollment ([decision 0026](../decisions/0026-run-stream-deck-keys-through-the-command-line-tool.md)). Each step and rule is Raycast's ([above](#connecting-raycast-in-the-app)) but for what the request names: the kind `stream_deck`, the name `stream-deck` and the display name `Stream Deck`, with the credential file at `<support>/clients/stream-deck.json`, and the decision grants the whole set [capabilities.json](capabilities.json) proposes for `stream_deck`, no writable roots and the name `stream-deck`. A pending `stream-deck` request the plugin began itself holds the name, so the app's begin is refused with `already_exists`, and that request is approved, if at all, by its pairing code.

What the connection can do is its set's, as [stream-deck.md](../export/stream-deck.md#connecting) lists it: it can list the commands whose file lists `stream_deck`, ask to run the approved ones, read the runs it asked for and record which commands its keys name, and nothing else ([above](#capabilities)). The app says the connection reaches only the commands on Stream Deck.

## Connecting in first-run setup

While no folder is registered, setup connects the tools the person chose with the folder's registration in one decision ([decision 0049](../decisions/0049-set-up-with-one-touch-id.md)). Each tool's steps are its own above but for the decision: the app begins every chosen tool's enrollment and writes its credential file when the person presses Set up, after the shell has added Overcoil's server to each chosen agent host's configuration, and sends one `decision.setup` that holds the folder's registration and an enrollment decision for each, with one presence assertion ([decisions.md](../policy/decisions.md#decisionsetup)). Each enrollment decision is the one its own connection would send, but an agent host's writable roots name the folder the same decision registers. When anything fails before the decision commits, the person cancels or presence fails, the app rejects every enrollment it began while it is still pending and deletes every credential file it wrote, so nothing is connected. Once a folder is registered, setup's cards connect one at a time as above.

## Revocation

The person revokes a principal in the app, with Disconnect in the Connections window ([core-screens.md](../design/core-screens.md#the-connections-window)), through `decision.revoke_client` on the approval endpoint ([decisions.md](../policy/decisions.md#decisionrevoke_client)). As soon as the runtime commits the revocation, it sends every session of that principal a `session.closing` event with reason `client_revoked` and closes them, and later authentication attempts get `client_revoked`. A revocation is final: the principal never authenticates again, and the client enrolls anew under a new principal ID. What happens to runs the principal requested that haven't reached the dispatch boundary belongs to the `policy` area.


## Nested runs

Commands calling other Overcoil commands through a session are refused (`ARCHITECTURE.md` §4.5), so the runtime refuses sessions opened from inside a run. A flow's steps are started by the runtime itself, never through a session (`ARCHITECTURE.md` §4.9, decision 0013), and a step that opens a session is refused like any other process inside a run.

- **Run context.** The CLI and the MCP adapter send the value of `OC_RUN_ID` from their own environment, unchanged, as the caller's run context in `session.hello`, or null when the variable is unset. They never filter, validate or remove it.
- **The rule.** The runtime answers `session.hello` with `nested_runs_unsupported` and closes the connection when either holds:
  - the run context is a non-empty string, whatever run it names, including a finished, unknown or malformed one; or
  - the connecting process, or any of its ancestors, is a process the runtime started for a run that hasn't reached a terminal state. Process identity compares the process ID together with the process start time, so a reused ID never matches.
- **Ancestry.** The connecting process is the one the kernel names for the connection when the runtime accepts it. The runtime walks from it through each parent the kernel reports, comparing every process with the process ID and start time the [started transaction](../storage/transactions.md#started) recorded for each run in `starting` or `running`. The walk ends at a process the kernel has no record of. When the runtime cannot read the recorded processes, it refuses the session with the `ancestry` signal, since it cannot complete the check.
- **Both endpoints.** The ancestry check applies on both endpoints, after the approval endpoint's peer verification, so the app's own executable started from inside a run is refused too. A run context is sent only on the protocol endpoint.
- **Signal.** The error's `signal` detail is `run_context` when the run context holds, even if ancestry holds too, and `ancestry` otherwise. The error names no run, because the session isn't authenticated.
- **Best effort.** A process that detaches from its run and clears `OC_RUN_ID` escapes both checks. Its requests are then ordinary requests that pass every gate (`ARCHITECTURE.md` §4.5).
- **Offline commands.** `overcoil check` and `overcoil format` don't connect to the runtime, so they work inside runs.
