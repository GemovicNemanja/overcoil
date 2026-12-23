# Raycast shims

A Raycast export is one shim per command: a Raycast script command that runs the command through the Overcoil command-line tool. A shim carries the command's ID, its argument mapping, the protocol version and the parameter-schema digest it was generated against, and nothing else about the command: no source, no input value, no credential (`ARCHITECTURE.md` §9.4).

## Where Raycast finds the shims

The runtime writes the shims in the export folder, `<support>/exports/raycast/` ([layout.md](../storage/layout.md)). Raycast runs script commands only from the folders the person adds in Raycast's own settings, with Add Script Directory under Extensions, and offers another app no way to add one: no URL, settings file or import does it. So the person adds the export folder there once, and from then on Raycast shows each shim the runtime writes, removes or changes in it.

- **The folder is there before the first shim.** The runtime creates the export folder at each start when it is absent, with the mode [layout.md](../storage/layout.md) gives it, so the person can add it to Raycast while no command has the button yet. A start that finds something other than a directory there leaves it alone, logs `raycast_export_failed` ([runtime-log.md](../storage/runtime-log.md)) and serves on, and an export with a shim to write there fails.
- **The app shows the step.** Once Raycast is connected, setup's connect step and Raycast's row in the Connections window show the folder, the step that adds it in Raycast and a control that copies its path ([core-screens.md](../design/core-screens.md#step-2-of-4-connect-your-tools)). Overcoil reads nothing of Raycast's, so it can't tell whether the step was taken, and shows it while Raycast is connected.

## Which commands can be exported

A command is exported when its file lists `raycast` in `buttons` ([manifest.md](manifest.md#following-the-files)), and those are the only commands the `raycast` principal sees or may run ([principals.md](../protocol/principals.md#capabilities)): a shim left behind for a command that lost the button is refused with `command_not_found`, and says Overcoil no longer has the command. It can be exported when its file is valid and has an ID, and every parameter a run needs can reach it. Whether it is approved, enabled or unconflicted is not a question for the export: those are the gates' questions each time the shim runs, and the shim reports their answer. A flow is exported like any command (`ARCHITECTURE.md` §9.4): its shim requests the flow's run, and the flow requests its steps. A service, a command that declares `lifetime: service`, can't be exported, since it runs only inside a flow's scope and a request of it is refused ([operations.md](../protocol/operations.md#runrequest)); the refusal's reason is `service`. Count the caller and manifest as [button exposure](../policy/approval.md#buttons). Qualifying versions run without approval. A script hold reports pending review without asking the person to approve.

## Mapping parameters to arguments

Raycast offers a script command at most three arguments, each typed in by the person, and passes an empty string for an optional argument left blank. The mapping is fixed by these rules:

1. **Sensitive parameters are never arguments.** The command-line tool refuses a sensitive value on its command line (`sensitive_input_in_argv`), so a shim never passes one.
2. **Order.** The other parameters that have no default come first, in declaration order, then those that have one, in declaration order. The first three become `argument1`, `argument2` and `argument3`, in that order.
3. **Unmapped parameters.** A parameter left over, and every sensitive one, is unmapped. When every unmapped parameter has a default, each run uses the default. When one has none, no run from Raycast could supply it, so the command can't be exported, and the refusal names those parameters, in declaration order. Its reason is `sensitive` when every one of them is sensitive, since no shim ever passes a sensitive value, and `inputs` when one is left over past the third argument.
4. **Types.** A `text`, `path`, `integer` or `json` parameter becomes a `text` argument; the runtime validates the value as it validates any input. For a `json` parameter the person types the value as JSON text, which the command-line tool reads as one JSON value ([cli.md](../protocol/cli.md#inputs)), and the runtime validates that value against the parameter's `schema` before it records anything, so a value that isn't one is refused as an invalid input. An `enum` parameter becomes a `dropdown` whose items are its `values` in order, each item's title and value the value itself. A `boolean` parameter becomes a `dropdown` with the items `true` and `false`, in that order.
5. **Optional.** An argument is optional exactly when its parameter has a default. The shim passes an argument only when it isn't empty, so a blank optional argument leaves the default to apply, and a blank required one leaves the input missing.

An argument's JSON is compact, with its members in this order: `type`, `placeholder` (the parameter's name), `optional`, and for a `dropdown`, `data`, whose items have `title` then `value`. Strings are escaped as JSON requires, with `\uXXXX` in lowercase hexadecimal for other control characters, and every other character kept as UTF-8.

## The shim

The shim's file name is `overcoil-<name>-<id8>.sh`, where `<name>` is the command's `name` and `<id8>` the first eight characters of its ID. Its bytes are UTF-8 with LF line endings, the last line ending with LF, and the file is written with mode `0755`.

Each line below appears as written, with the placeholders in angle brackets replaced. A line marked *(per argument)* appears once for each mapped argument `<n>` in argument order, and the description line appears only when the command has a description that is not empty once escaped.

```text
#!/bin/sh
# Generated by Overcoil from the command <name>. Overcoil reports an edited copy and never
# overwrites it; export the command again from Overcoil to update this file.
#
# @raycast.schemaVersion 1
# @raycast.title <title>
# @raycast.mode compact
# @raycast.packageName Overcoil
# @raycast.description <description>
# @raycast.argument<n> <argument JSON>                                    (per argument)
#
# overcoil.export 1
# overcoil.protocol 1
# overcoil.command_id <id>
# overcoil.schema_digest <digest>

cli=<cli>
a<n>=${<n>-}                                                              (per argument)
set -- --json --schema 1 --client raycast run <id> --expect-schema-digest <digest> <open>
[ -n "$a<n>" ] && set -- "$@" --param "<parameter>=$a<n>"                  (per argument)
out=$("$cli" "$@" 2>/dev/null)
code=$?
case $code in
  0) echo '<requested>' ;;
  3) echo 'An input is missing or invalid.' ;;
  4) echo 'Overcoil no longer has this command.' ;;
  5) echo 'Export out of date. Export it again.' ;;
  6) case $out in
       *'"reason":"script_review"'*) echo 'Waiting for script review.' ;;
       *'"code":"not_approved"'*) echo 'Needs your approval in Overcoil.' ;;
       *'"code":"command_disabled"'*) echo 'Turned off in Overcoil.' ;;
       *) echo 'Overcoil refused the run.' ;;
     esac ;;
  7) echo 'Confirm the run in Overcoil.' ;;
  8) echo 'Overcoil is not running. Open Overcoil.' ;;
  9) echo 'The command file is invalid.' ;;
  12) echo 'Blocked. Run overcoil doctor to see why.' ;;
  13) echo 'Overcoil is busy. Try again shortly.' ;;
  *) echo "Overcoil could not run it (exit $code)." ;;
esac
exit "$code"
```

The *(per argument)* markers and the spaces before them are not part of the shim. [fixtures/shims.json](fixtures/shims.json) holds whole shims byte for byte.

- **`<open>`** is `--open`, which brings the app forward when the run waits for its confirmation, and **`<requested>`** is `Requested in Overcoil.`; for a flow with a step of its own block that has `person: wait`, they are `--show`, which brings the app forward at the run once it is requested, and `Started. Answer its step in Overcoil.`, because such a flow always needs the person in the app while it runs ([cli.md](../protocol/cli.md#commands)). The shim reads only the flow's own file, so a waiting step in a sub-flow changes neither.
- **`<digest>`** is the command's parameter-schema digest ([digests.md](../format/digests.md)). A run whose command's schema has changed since is refused with `stale_schema`, and the shim says the export is out of date; it never passes its arguments to a changed schema.
- **`<cli>`** is the absolute path of the command-line tool's installed link, `~/.local/bin/overcoil` with `~` replaced by the login user's home directory when the shim is generated, in single quotes, each `'` in it written `'\''`. The shim never looks the tool up on `PATH` and never names a path inside a versioned app bundle.
- **`<title>`** is the command's `title`, and **`<description>`** the first line of its `description`, each escaped: every control character, `U+2028` and `U+2029` becomes a space, and a description is then trimmed of spaces at both ends. `<name>`, `<id>`, `<digest>` and `<parameter>` come from the file's validated `name`, `id`, digest and parameter names, whose characters need no escaping.
- **Outcomes.** The shim keeps the tool's one JSON document, discards its standard error, and tells the person the outcome by the exit code ([errors.json](../protocol/errors.json)), then exits with that code. A refusal, exit 6, names its reason by the document's error code, which the compact document writes exactly as `"code":"<code>"` and a JSON string can't hold unescaped ([cli.md](../protocol/cli.md#json-mode)): a version waiting for approval, a command turned off, or any other refusal. Raycast shows only the last line a script writes and cuts it short past about 40 characters, so each outcome is one line of at most 40 characters; the result in the app says the rest ([core-screens.md](../design/core-screens.md#run-result)). A run that waits for confirmation also brings the app forward (`--open`), and a flow with a waiting step brings it forward at the flow's run (`--show`). The shim decides nothing: confirmation, approval and every other human decision stay in the app.

## Revisions

Three values describe a generated shim, and the manifest records each ([manifest.md](manifest.md)):

| Value | What it is |
|---|---|
| Schema revision | The parameter-schema digest in the shim |
| Metadata revision | The SHA-256 of the shim's `# @raycast.` lines, each with its LF, in file order |
| Generated file hash | The SHA-256 of the shim's bytes |

Each is 64 lowercase hexadecimal digits. The metadata revision changes when the title, description or argument mapping a person sees in Raycast changes, even when the schema doesn't.
