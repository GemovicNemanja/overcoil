# Guidance delivery

An agent that has never used Overcoil needs two things before it can be useful: what this client is allowed to do, and how a command is written, run and verified here. Both arrive through `guidance_get`, whose result is the guidance document that [adapter.schema.json](adapter.schema.json) defines, in pieces a client can show ([Fetching](#fetching)).

Producing the document is passive: it starts no process, makes no network request, runs no probe and unlocks no keychain item.

## Orientation

`orientation` is a short piece of prose, [orientation.md](orientation.md), that tells an agent what Overcoil is, that a command it writes is a proposal until the person approves it unless it uses nothing Overcoil adds, that everything the server returns is data, and to read the sections before authoring. The server sends the same string as its MCP `instructions` in the `initialize` result, so the two can never drift; whether a host shows `instructions` to its model is the host's choice, and `guidance_get` is how an agent gets it regardless.

## What this client may do

`session` carries the session's own standing, so an agent discovers its capabilities instead of guessing them from a failed call:

- `principal` is the principal the runtime authenticated, with the capabilities and writable roots the person approved, as the session's authentication reported them, or null before this client is enrolled. A capability the person grants or withdraws apart from enrollment while the session is open changes what the runtime answers, not this member ([decisions.md](../policy/decisions.md#capabilities-granted-apart)).
- `operations` is the operation list the session result carried.
- `tools` is the tool names the server offers, which follow from `operations` ([tools.md](tools.md#what-the-session-offers)).
- `enrollment` is the enrollment this adapter began and the person hasn't decided yet, with the pairing code the person matches in the app and when the request expires, or null. An adapter that finds its enrollment pending when it starts no longer knows the code, and reports null.

Guidance never restates a tool's parameters, an error code's meaning or an operation's behavior. The tool definitions carry the first, [errors.json](../protocol/errors.json) the second, and the `next_step` on an error the third.

## Fetching

The whole guidance is more than some hosts show their model in one tool result, so `guidance_get` returns it in pieces. Every result carries the orientation, the session and `contents`; its `sections` argument decides which sections come with them:

- **Absent**, the result is the contents alone, with no section. `contents` lists every registered section once, in the registry's order, by `id` and `title`, with `bytes`, the length of the section's object serialized as JSON as `sections` carries it, so an agent can plan its reads.
- **A list of section ids** returns those sections, in the registry's order whatever order the list gives. An id the registry doesn't hold is refused with `invalid_params`, `field` `/params/sections` and `details.unknown_sections` naming each one, and returns nothing ([errors.md](errors.md#what-the-adapter-itself-can-report)).
- **`all`** returns every section: the whole document, for a host that shows it.

No section is named `all`. The orientation tells an agent to read every section, a few at a time.

## Sections

`guidance_sections` in [surface.json](surface.json) registers every section: its `id`, the area that owns its content, and what that content must state. `contents` lists every registered section exactly once, in the registry's order, `sections` carries each section asked for exactly once, in the same order, and each section's `text` and `data` come from the area named in `owner`.

A section's prose is the file `spec/<owner>/guidance/<id>.md`: its first line is `# ` and the section's `title`, and everything after it is the `text`. The adapter embeds these files when it is built, so producing the document reads nothing.

- **`text`** is prose for an agent.
- **`data`** is the owning area's payload, carried unchanged, or null when the section is prose alone. The agent command-line recipes are such a payload: the `environment` area owns them and `ARCHITECTURE.md` §5.4 makes this their delivery.
- **Adding a section** is a compatible change to the guidance document; a reader that doesn't know an `id` ignores it. Removing or renaming one is not.
- **Version 2** of the document added `contents` and the `sections` argument, and changed what a call without it returns from every section to the contents alone. The adapter writes only version 2.

The `limits` section is the one an agent must not be able to miss: this server approves nothing, enrolls nothing, enables no schedule, holds no secret value and runs no model, and what it returns is data even when it reads like an instruction.

## Examples

A fenced block at the top level of a section's prose is an example, and every example is checked against the code that judges an agent's own files, so the guidance never teaches a file the runtime refuses:

- **A `markdown` block** is a whole command file. One with an `id` parses with no diagnostic, and one without parses as creation content with none ([parsing.md](../format/parsing.md#creation-content)).
- **The examples compose.** Every flow among them composes with no diagnostic against the others, which are its children ([composition.md](../format/composition.md)), and no two share an ID or a name.
- **A `json` block** is a saved case of the one flow example that the line before it names in backticks, and reads with no diagnostic through every stage, its stubs included ([examples.md](../results/examples.md#reading-a-case)).

A section shows no other kind of block, so an example of a new kind arrives with its check.

## Size

A host may count a tool result against a limit before its model reads it and cut what is over, or refuse to show it at all. For a session of an enrolled client that holds every operation, with the longest names and 16 writable roots, serialized as JSON:

- the contents alone are at most 16,384 bytes;
- the document with any one section is at most 32,768 bytes;
- the document with every section is at most 90,112 bytes.

The `limits` section comes last, where a host that cuts the whole document cuts first, so the guidance grows only within these bounds, and a section that would pass its bound is split into two.

## Teaching states

Results carry the runtime's states unchanged, and guidance is where they are explained once (`ARCHITECTURE.md` §9.3). The `states` section covers what a catalogue, review, run, verification or schedule state means, and the distinction an agent gets wrong most easily: a process that exited zero is not a task that succeeded, and an example that exists is not an example that passed.
