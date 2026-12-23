# CLI

`overcoil` is a thin client of the protocol endpoint, plus two offline commands, a foreground runtime and the MCP adapter (`ARCHITECTURE.md` §2.1, §9.2). [cli-output.schema.json](cli-output.schema.json) defines every JSON document it writes, version 1 of the CLI JSON output format. This document states its command line, how it turns strings into typed requests, what it writes where, and its exit codes.

## Grammar

```text
overcoil [options] <command> [<subcommand>] [arguments] [options] [-- arguments]
```

- **Options** are long options only, written `--name value` or `--name=value`, plus `-h` for `--help`. Options may appear before or after positional arguments, and `--` ends option parsing.
- **Usage errors.** An unknown option, a missing option value, a repeated single-value option, an option the command doesn't take, or a missing or extra positional argument is `usage_error`, and nothing is sent to the runtime.
- **Subcommand names win.** After `run`, the words `status`, `output`, `cancel` and `steps` are subcommands; after `verify`, `status`; after `examples`, `put` and `remove`; after `repair` and `problems`, `show`. A command or case with one of those names is named by its ID, `root/path.md` or `root/name` form.

## Global options

| Option | Contract |
|---|---|
| `--json` | JSON mode ([below](#json-mode)). It applies whenever it appears before `--`, including to usage errors. |
| `--schema <n>` | The CLI JSON output version the caller expects. When the CLI doesn't write version `n`, it exits with `unsupported_schema` before doing anything else. |
| `--client <name>` | The principal whose credential to use ([principals.md](principals.md#credential-file)). |
| `--request-id <id>` | The request ID for a command that sends a deduplicated operation; on any other command it is a usage error. Without it, the CLI generates a lowercase random UUID. |
| `--help`, `-h` | Writes help text to stdout and exits 0, in either mode. |
| `--version` | Writes the CLI version, the protocol versions it speaks and the JSON output versions it writes, as command `version` in JSON mode, and exits 0. It doesn't connect. |

**Environment.** As a client, the CLI reads exactly two environment variables: `OVERCOIL_CLIENT` (principal selection) and `OC_RUN_ID` (sent unchanged as the run context, [principals.md](principals.md#nested-runs)). It never takes a path, endpoint, capability or decision from the environment. `overcoil serve` runs the runtime, whose use of its login-session environment belongs to the `environment` area.

## Commands

Every command that sends an operation needs an authenticated session. [operations.md](operations.md) states each operation's behavior. Commands marked **dedup** send a deduplicated operation.

| Command line | Sends | Notes |
|---|---|---|
| `check <path>... [--examples <dir>]` | nothing | Offline ([below](#offline-commands)); `-` reads one file from stdin; `--examples` takes one path and the folder of its saved example cases |
| `format <path>` | nothing | Offline; writes canonical output to stdout and never writes a file |
| `list [--root <name>] [--state <state>]... [--tag <tag>]... [--query <text>] [--archived] [--limit <n>] [--cursor <c>]` | `command.list` | Each `--state` value joins `catalogue_states` or `review_states`, whichever lists it; any other value is `usage_error`. `--archived` lists archived commands too |
| `show <command> [--source] [--revisions] [--graph] [--used-by]` | `command.show`, then `command.source` with `--source`, `command.revisions` with `--revisions`, `command.graph` with `--graph` and `command.dependents` with `--used-by` | Writes one `show_result` ([below](#show)) |
| `new --root <name> --path <path> --file <file>` | `proposal.create` | dedup; `--file -` reads stdin |
| `edit <command> (--file <file> \| --edits <file>) --expect-revision <rev>` | `proposal.update` | dedup; `--file` holds the whole content, `--edits` the `edits` as a JSON array; `-` reads stdin |
| `adopt <root>/<path> --expect-revision <rev>` | `proposal.adopt` | dedup |
| `archive <command> --expect-revision <rev>` | `proposal.archive` | dedup |
| `preview <command> [inputs]` | `command.show`, `run.preview` | |
| `run <command> [inputs] [--wait \| --follow] [--open \| --show] [--expect-schema-digest <d>]` | `command.show`, `run.request`; `app.open` with view `run` when `--open` is given and the run awaits confirmation, or when `--show` is given, once the run is requested, whatever its state; `run.watch` when waiting | dedup |
| `run status <run>` | `run.status` | |
| `run output <run> [--follow] [--after-seq <n>] [--raw]` | `run.output`, or `run.watch` with `--follow` | |
| `run cancel <run> [--step <step> [--item <n>]...]` | `run.cancel` | With `--step`, the step's runs in flight; each `--item` adds one index, outermost first, to name one instance of it, and `--item` without `--step` is a usage error. Cancelling a flow leaves its clean-up steps to run: only `decision.skip_cleanup` skips them, which the person makes in the app ([core-screens.md](../design/core-screens.md#skip-clean-up)) |
| `run steps <run> [--limit <n>] [--cursor <c>]` | `run.steps` | Human mode writes one line per row: the step and its item indexes, its lane, and for a settled row its settlement and reason, its run's state and its task status |
| `schedule list [--command <command>]` / `schedule show <schedule>` | `schedule.list` / `schedule.show` | |
| `offers [--run <run>] [--limit <n>] [--cursor <c>]` | `offer.list` | Taking an offer or answering a waiting step happens in the app |
| `results <run>` | `result.get` | |
| `artifacts <run> [--limit <n>] [--cursor <c>]` / `artifacts <run> <name> --output <file>` | `artifact.list` / `artifact.read`, range after range until `eof` | `--output -` writes the bytes to stdout and is a usage error with `--json`; the CLI never overwrites an existing file: one that exists is `usage_error` naming it, and a file the CLI created is removed again when the artifact couldn't be read whole |
| `state <command> [--limit <n>] [--cursor <c>]` / `state <command> <path> --output <file>` | `state.list` / `state.read`, range after range until `eof` | As `artifacts` reads a run's files, for a command's routine state; emptying it is the person's, on a request |
| `examples <command>` | `example.list` | |
| `examples put <command> <case> --dir <directory> --expect-revision <rev>` / `examples remove <command> <case> --expect-revision <rev>` | `example.put` / `example.remove` | dedup; `--dir` sends every regular file below the directory, UTF-8 text as is and other bytes in base64, following no link; `--expect-revision none` expects no saved examples yet |
| `verify <command> [--case <case>]... [--wait]` / `verify status <verification>` | `verify.request`, then `verify.status` when waiting / `verify.status` | dedup |
| `history [--command <command>] [--kind <kind>]... [--limit <n>] [--cursor <c>]` | `history.list` | human mode writes one line per entry, its time, kind, state and summary; a run's state is its two outcomes apart, in the row words of the design's [run outcomes](../design/core-screens.md#run-outcomes) as the app's rows say them ("Finished · no report"), never one word for both. It lists what the client may read ([principals.md](principals.md#capabilities)): the runs it started, and scheduled runs and their occurrences once the person grants it `runs.observe_scheduled`, which `request create grant_capability` asks for |
| `problems [--command <command>] [--kind <kind>]... [--all] [--limit <n>] [--cursor <c>]` / `problems show <problem>` | `problem.list` / `problem.show` | Each `--kind` joins `kinds`, and a value `problem.list` doesn't take is `usage_error`. Without `--all` it sends `state` `open`, the problems not yet resolved; with it, `all`. Human mode writes one line per problem, its time, kind, command, code or reason, `open` or `resolved` with its `resolved_by` after a middle dot (`resolved · approved`), and message, and below an open one the next step's text and command when it has one; `show` writes every member. It lists what the client may read ([operations.md](operations.md#who-reads-a-problem)): what went wrong in the runs it started, refused decisions about the commands it sees, and more once the person grants it more. What a problem asks of the person, they decide in the app |
| `repair <run> [--note-file <file>]` / `repair show <package>` | `repair.build` / `repair.get` | dedup |
| `review <command>` | `app.open` | |
| `root list` / `root add <path>` | `root.list` / `app.open` | `add` opens root registration in the app, prefilled |
| `profile list` / `profile show <name>` | `profile.list` / `profile.show` | |
| `profile save <name> --file <file> --expect-revision <rev>` / `profile delete <name> --expect-revision <rev>` | `profile.save` / `profile.delete` | dedup; `--file` holds the whole profile object as JSON, `-` reads stdin; `--expect-revision none` creates a profile the store doesn't hold. A profile an approval in force names is refused with `profile_in_use`, and changed on a request |
| `request create <kind> --decision-json <file>` / `request status <request>` | `request.create` / `request.status` | `create` dedup; `--decision-json` holds the decision the request asks for, `-` reads stdin |
| `secret list` / `secret add <slot>` | `secret.list` / `secret.add` | The CLI never prints a secret value. `secret add` reads the value from standard input only, never an argument or the environment, with one trailing line ending removed; a terminal, which would show it, and input that isn't UTF-8 are usage errors before anything is sent. It carries no `--request-id`, since nothing derived from the value is kept |
| `secret import --from <file> (--key <key> \| --whole-file) --slot <slot>...` | `secret.import` | dedup; each `--key` or `--whole-file` pairs with the `--slot` after it, in the order written, and one left without its slot, or a `--slot` with none before it, is a usage error. The CLI reads nothing from the file, and the runtime reads it only once the person approves |
| `retention show [--command <command>]` | `retention.show` | Reducing retention is the person's decision, in the app |
| `client list` / `client enroll [--name <name>] [--kind <kind>] [--wait]` / `client manage` | `client.list` / `client.enroll.begin`, `client.enroll.status` / `app.open` | |
| `client request-access` | `request.create` | dedup; asks for `grant_capability` of `runs.observe_all` for the principal the session authenticated as: access to every run, its output and files, and every repair package ([principals.md](principals.md#capabilities)). It decides nothing; the person allows it in the app with Touch ID, and it exits 7 while the request is pending, as `request create` does |
| `export status` / `export raycast` | `export.status` / `export.raycast` | `export raycast` dedup; it names no command, since each file's `buttons` says which commands the export holds ([manifest.md](../export/manifest.md#following-the-files)), and naming one is a usage error |
| `key record <command-id>` | `key.record` | What the Stream Deck plugin runs for each key it sees ([stream-deck.md](../export/stream-deck.md#key-records)); `<command-id>` is a command ID, sent as given and never resolved as a reference, and anything else is a usage error |
| `doctor [--probe <check>]...` | `doctor.report`, then one `doctor.probe` naming every `--probe` in the order given | [Below](#doctor); a check named twice is a usage error |
| `log [--lines <n>] [--level <level>] [--event <event>]... [--since <time>]` | `log.read` | [Below](#log) |
| `serve` | nothing | The foreground runtime ([below](#serve-and-mcp)) |
| `mcp` | the operations the `mcp` area maps | The stdio MCP adapter ([below](#serve-and-mcp)) |

`<command>` accepts a command ID, `root/path.md`, `root/name`, or a name that is unambiguous across roots (`ARCHITECTURE.md` §3.1), resolved as [operations.md](operations.md#rules-for-every-operation) states. `list` labels an entry that declares no name with its `root/path.md`, which `show` accepts.

## Enrolling

`client enroll` is the one command that doesn't authenticate: it greets the runtime and sends `client.enroll.begin` ([principals.md](principals.md#enrollment)).

- **What it asks for.** The name is `--name`, else the principal the global selection names ([principals.md](principals.md#credential-file)); the kind is `--kind`, else `cli`. The display name is the name, the claimed information is empty, and the key is 32 bytes the CLI draws from a cryptographically secure source.
- **The credential file** is written as soon as the result arrives, as [principals.md](principals.md#credential-file) says, replacing a file of that name. The key appears nowhere else: not on stdout, stderr or in the result document.
- **Without `--wait`** the CLI shows the pairing code, on stderr in human mode and in the result in JSON mode, and exits 7 with state `awaiting_person`.
- **With `--wait`** it shows the code the same way, then calls `client.enroll.status` until the state changes. `approved` exits 0 with the status result, whose principal carries the name the person approved; the credential file keeps the name the client asked for, and `--client` selects it by that name. `rejected` and `expired` delete the credential file and end with `enrollment_rejected`, whose message carries the person's note when they left one, or `enrollment_expired`.
- **Afterwards,** any command that authenticates with a credential whose enrollment was rejected or expired deletes that file before it reports the error.

## Inputs

A command's inputs come from `--param <name>=<value>`, repeatable and split at the first `=`, and from `--inputs-json <file>`, a JSON object read from a file or, with `-`, from stdin. Positional arguments never become inputs. A name given twice, in either option or across both, and `--inputs-json` content that isn't a JSON object, are usage errors.

**Conversion.** The CLI reads the command's declarations with `command.show`, converts each `--param` string by the declared type, and sends the typed inputs with that result's schema digest as the expected schema digest, so a declaration that changes in between fails with `stale_schema` instead of converting against the wrong type. `--inputs-json` values pass through unchanged, with no conversion (`ARCHITECTURE.md` §3.7).

| Declared type | The string becomes | Refused with `invalid_input`, constraint `type` |
|---|---|---|
| `text`, `enum`, `path` | The same characters: no trimming, unescaping, Unicode normalization, case folding, `~` expansion or path resolution. The runtime resolves a relative path against the command's working directory, not the shell's. | Never, except bytes that aren't valid UTF-8 (constraint `encoding`) |
| `integer` | A JSON integer | A string not matching `^(0\|-?[1-9][0-9]*)$`, or beyond ±(2^53-1) |
| `boolean` | `true` or `false` | Any other string |
| `json` | The JSON value the string holds as one JSON text (RFC 8259), with no other conversion | A string that isn't one JSON text, that is `null`, or that holds a number that isn't an integer from -(2^53-1) to 2^53-1 |

**Local refusals.** Before sending anything, the CLI refuses a `--param` name the command doesn't declare with `unknown_input`, and a sensitive parameter given with `--param` with `sensitive_input_in_argv`, because the argument list is visible to the user's other processes. Sensitive values go through `--inputs-json` or the app's run form.

**Checks stay in the runtime.** Bounds, patterns, enum membership, path existence and missing inputs are checked by the runtime, with the codes every surface gets. [fixtures/arguments.json](fixtures/arguments.json) holds conversion cases.

## JSON mode

- **One document.** With `--json`, stdout receives exactly one result document followed by a newline, whatever happens, unless `--follow` is given.
- **`ok` and `exit_code`.** `ok` is true when the operation completed, even when `exit_code` reports an outcome such as a failed run, and false when the command reports an error. `exit_code` always equals the process's exit code.
- **`result`** is the last operation's result, unchanged. For `run --wait` and `run --follow` it is the run's final `run.status` result, for `run output --follow` the `run.watch` result, for `verify --wait` the final `verify.status` result, for `show` the `show_result` its operations make up, and for `check`, `format`, `--version` and `doctor` the CLI's own result.
- **`next_step`** is the error's next step, or `wait_for_person` for an outcome that waits for the person.
- **`state`** is the state of what the command acted on, such as a run, enrollment, request or verification. After `run output --follow` it is the run's state when the watch ended.
- **Streaming.** With `--follow`, stdout is JSON Lines: every line is one complete document. Every line but the last is an event document carrying a `run.state` or `run.output` event's data, or for a flow's run a `run.step` event's; the last line is the result document. `run.watch` sends only the state changes after the one its response reports, so `run --follow` first writes a `run.state` event for the state `run.request` answered with, `awaiting_confirmation` or `queued`, carrying the run, its command's ID, that state, the request's `requested_at` as `at` and a null `rejection`; the subscription's events follow it. A run whose state moved on before the watch began skips the states between.

## Stdout and stderr

- **Stdout** carries only what the command produces: the JSON document in JSON mode, the requested information in human mode. Command output reaches stdout only inside JSON strings, or rendered in human mode as below (`ARCHITECTURE.md` §5.1).
- **Stderr** carries progress, warnings, logs and human-readable errors, in both modes. Its content isn't part of this contract, and programs never parse it.
- **Rendering output in human mode.** `run output` and `run --follow` escape control characters other than line feed and tab, `DEL`, C1 controls and escape sequences as `\xHH`, and bytes that aren't valid UTF-8 the same way. `--raw` writes the captured bytes exactly and reports gaps on stderr; it is a usage error with `--json`.
- **No colour.** The CLI writes no colour or other terminal control sequence of its own, in either mode.

## No prompts

[Command eligibility](operations.md#approval-and-provenance) is visible in command reads and previews. The CLI can save an ordinary schedule or button edit. It never asks for approval of an independently eligible change, issues trust, accepts reviewer answers or retries a request held for `script_review`. Show the runtime’s reason. Keep the existing denial exit.

- **The CLI never prompts**, in any mode, and reads stdin only when an option or argument names `-`.
- **Decisions happen in the app.** A run that needs confirmation returns state `awaiting_confirmation` with exit 7, and a human decision gets `approval_channel_required`. `--open` asks the app to show the pending confirmation (`ARCHITECTURE.md` §9.2, §9.4).
- **Missing inputs** return `missing_input`.

## Waiting and interruption

- **`run --wait`** waits for a terminal state and writes one final document; **`run --follow`** also streams state and output.
- **Ctrl-C.** When the person interrupts `run --wait` or `run --follow`, the CLI sends `run.cancel` for the run it requested, reports the cancellation's progress, and exits 130 with `interrupted`, reporting that it requested cancellation (`ARCHITECTURE.md` §5.6). Once the runtime has answered, it keeps waiting until the run ends, which for a started run takes up to the grace period of [baseline.md](../environment/baseline.md#stopping-a-run), and the document's `state` is the run's state when it stopped waiting. A second interrupt exits at once; the runtime still carries out the cancellation. Interrupting any other waiting command stops waiting and exits 130 without cancelling anything.
- **Other ways to stop.** Closing the terminal, or any signal other than an interrupt, cancels nothing: disconnecting never cancels a run (`ARCHITECTURE.md` §5.1).

## Exit codes

[errors.json](errors.json) holds the frozen exit code table and each error code's exit code. Outcomes that aren't errors map as follows; [fixtures/exit-codes.json](fixtures/exit-codes.json) holds cases.

| Outcome | Exit |
|---|---|
| The operation completed and nothing below applies, including a created or updated proposal and an opened app view | 0 |
| `check` or `format`: a file has an error diagnostic (warnings and notes alone exit 0); `format` then writes nothing to stdout in human mode | 9 |
| `run` without waiting: the run awaits confirmation | 7 |
| `run` without waiting: the run is queued, starting or running | 0 |
| A waited run ends `succeeded`, and its task outcome is complete or wasn't reported | 0 |
| A waited run ends `succeeded`, and its task outcome is incomplete or failed, or its result file is invalid, or it is a flow's run that went on past a failed step | 11 |
| A waited run ends `failed`, `timed_out`, `cancelled` or `interrupted_unknown` | 10 |
| A waited run ends `rejected` | The exit code of its rejection's error code |
| `verify` without waiting: some run awaits confirmation / otherwise | 7 / 0 |
| `verify --wait`: every repetition of every case passed / some repetition failed or was never evaluated | 0 / 11 |
| `client enroll` without `--wait`: the enrollment is pending | 7 |
| `request create`, `request status`, `secret import` or `secret add`: the request is pending / otherwise | 7 / 0 |
| `doctor`: some finding has severity `error` | 12 |

## What shims rely on

A Raycast shim runs `overcoil --json --schema 1 --client raycast run <command-id> --expect-schema-digest <digest> --open --param <name>=<value>...`, with `--show` in place of `--open` for a flow with a waiting step ([raycast.md](../export/raycast.md#the-shim)), and tells its outcomes apart by exit code and error code (`ARCHITECTURE.md` §9.4):

| Outcome | Exit | Code or state |
|---|---|---|
| Runtime unavailable | 8 | `runtime_unavailable` |
| Missing command | 4 | `command_not_found` |
| Stale export | 5 | `stale_schema` |
| Missing input | 3 | `missing_input` |
| Pending confirmation | 7 | state `awaiting_confirmation` |
| Disabled, unapproved, invalid or conflicted command | 6, 6, 9, 5 | `command_disabled`, `not_approved`, `command_invalid`, `identity_conflict` |

## Offline commands

`check` and `format` read file bytes of format version 1 or 2 and use the `format` module. After a file's format diagnostics come what the catalogue reports for the same file: a version 2 flow's composition diagnostics ([composition.md](../format/composition.md)), and for a valid file that runs a process the `environment` area's findings, which come from the same bytes and Overcoil's bundled registries. A file with a composition error isn't valid, since the error blocks the flow. They never connect to the runtime, read the catalogue or local configuration, or execute anything, so they work without a runtime and inside runs (`ARCHITECTURE.md` §5.2). `check` reports every path it was given.

**Composing offline.** A flow's children resolve among the valid files one `check` is given, each file once however its path is written, as they resolve among the files the catalogue holds, so a flow checked with its children is judged as the catalogue judges it once they are there. A file checked alone resolves no child but itself, so a flow checked alone reports `child_unresolved` for every other command it names. `format`, and MCP `command_validate` ([tools.md](../mcp/tools.md)), check one file alone.

**Canonical text.** In human mode, `format` writes the canonical text to stdout byte for byte, and any diagnostics to stderr. Overcoil writes no canonical file text for version 2, so a valid version 2 file's canonical text is its bytes as given.

**Saved examples.** `check <path> --examples <dir>` also reads the cases of `<dir>`, a saved examples folder as the `results` area lays it out ([examples.md](../results/examples.md#the-case-folder)), with one command path, which the cases belong to. Each immediate subdirectory is a case, taken in byte order of its name, and each is read through every stage of [Reading a case](../results/examples.md#reading-a-case) but Stubs and Verifier, which need the catalogue: with the command file's declarations when the `format` module reads it without an error, whatever its composition, and with the stages that need only the file when it doesn't. A case follows the command file in `files` as `<dir>/<case>/example.json`, `valid` when no stage reported an error, its diagnostics the reader's ([diagnostic.schema.json](../results/diagnostic.schema.json), [diagnostic-2.schema.json](../results/diagnostic-2.schema.json)) with their `field` and no span, and one error among them ends the command with exit 9 like a file's would. Nothing is written or sent: `example.put` runs the same stages and the Stubs and Verifier stages when the case lands. `<dir>` must be a directory, every subdirectory a case name, and every case a folder with a regular `example.json`, or the command is a usage error and reports nothing, since the runtime lists no case from any of those. A valid service with `--examples` is a usage error too, since `example.put` refuses a service's cases ([operations.md](operations.md#rules-for-every-operation)). In human mode a case diagnostic's line puts the member it names, such as `/params/log_file`, where a file diagnostic's `line:column` goes, and leaves the position out when the diagnostic names no member.

## Show

`show` reads the command with `command.show`, then its file's bytes with `command.source` when `--source` is given, the first page of its revisions with `command.revisions` when `--revisions` is given, a flow's graph with `command.graph` when `--graph` is given, and the first page of the flows that use it with `command.dependents` when `--used-by` is given, naming the command by the ID `command.show` returned when it has one, so all of them describe one command. [cli-output.schema.json](cli-output.schema.json) defines the result as `show_result`: `command` holds the `command.show` result, and `source`, `revisions`, `graph` and `dependents` hold the other results, or null when their option wasn't given. The first operation the runtime refuses ends the command with its error. Human mode writes each of the command's advisories as a line `note <kind> <detail>: <subject> (line <n>)`, without `: <subject>` when the subject is null and with `…` after a subject the review's bound cut ([operations.md](operations.md#commandshow)), then, for each list the bound cut, `<n> more diagnostics aren't listed` or `<n> more advisories aren't listed`, `<n>` its counts added up, or `1 more diagnostic isn't listed` or `1 more advisory isn't listed` for one; with `--graph` it writes the flow as a numbered outline, one line per step, service and scope in `steps` order, indented under its scope, with its child's name and the steps it follows, and with `--used-by` one line per flow, with its review state and the steps that name the command.

## Doctor

`doctor` reports what it finds rather than stopping at the first problem, so its result is a report even when the runtime can't help. [cli-output.schema.json](cli-output.schema.json) defines it as `doctor_result`: the `doctor.report` result, with `probes` added when `--probe` named any.

- **Findings, in order.** The two checks the client evaluates itself, `runtime.connection` and `client.credential` ([operations.md](operations.md#diagnostics-and-events)), then the report's findings, then the probes' findings.
- **When the report can't be had.** When the runtime can't be reached, `runtime.connection` is an `error` with the `runtime_unavailable` reason in `details.reason`, and `client.credential` reports what the credential file alone shows. When the credential is missing, untrusted or refused, `client.credential` is an `error` with the reason. In integrity lockdown, the CLI reads `runtime.status`, which a greeted session may call then, and reports the lockdown as a `runtime.integrity` `error` with its cause. In each case `probes_available` is empty, `generated_at` is the CLI's own clock, and no probe runs.
- **Probes run only when named.** Without `--probe` nothing starts a process. A probe the runtime doesn't accept ends the command with the runtime's `invalid_params`, and nothing is reported.
- **Human mode** writes one line per finding with its severity, check and summary, and its next step; then each probe's disclosure. When no probe was named, a line on stderr lists the probes available.

## Log

`log` reads the runtime log ([runtime-log.md](../storage/runtime-log.md)) and writes the `log.read` result unchanged.

- **Options.** `--lines` is `lines`, `--level` is `min_level`, each `--event` joins `events`, sent once however often it is given, and `--since` is `since`, a protocol time. Options not given are left out, so the runtime's defaults apply. A level or event `log.read` doesn't take, or a `--since` that isn't a protocol time, is `usage_error`.
- **When no runtime answers.** When the connection fails with `runtime_unavailable`, `log` reads the kept files itself, from the folder the runtime serving the CLI's support directory writes, as `log.read` reads them and with the same defaults, writes that result, and says on stderr that it read the file because no runtime answered. A runtime that answers with an error, such as `capability_denied`, ends the command with that error.
- **Human mode** writes one line per entry: its time, level, event, code or `-`, the message, then each ID as `<name>=<id>`, with control characters escaped, and a line on stderr when `truncated` is true.

## `serve` and `mcp`

- **`overcoil serve`** runs the runtime in the foreground, with the same code launchd starts (`ARCHITECTURE.md` §2.1). It follows [singleton startup](transport.md#singleton-startup), logs to stderr, writes the runtime log of its support directory ([runtime-log.md](../storage/runtime-log.md)), exits 0 after a clean shutdown on an interrupt or termination signal, and exits with `runtime_already_running` or `runtime_start_failed` when it can't start. `--json` is a usage error.
- **`overcoil mcp`** speaks MCP over stdin and stdout, one JSON-RPC message per line, connected as the principal `--client` or `OVERCOIL_CLIENT` selects, else `mcp`, so an MCP client never takes the terminal CLI's credential by default. Stdout carries only MCP messages, and logs, such as a pairing code, go to stderr. It exits 0 when stdin ends. The tools, their errors and first-connection enrollment belong to the `mcp` area. `--json` is a usage error.
