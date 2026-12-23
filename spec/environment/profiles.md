# Profiles

A profile is a named, human-owned local setting that extends the baseline. Its shape is [profile.schema.json](profile.schema.json). This document states what the schema can't: the rules between its members, how profiles compose with the baseline and with a command's `env`, which names none of them may touch, and how presets, revisions and grants work.

A profile is machine-local. It is never part of a command file, never travels with one, and never holds a secret. Two Macs with the same command may resolve the same profile name to different directories, which is the point: the file says what it needs, the machine says where it is.

## Members

| Member | Adds | Rule |
|---|---|---|
| `path_prepend` | Directories on `PATH` | Each entry is used as written, except that a leading `~/` expands to the login user's home directory before composition. Overcoil does not check that the directory exists, create it, or reorder the list; `doctor` reports a directory that isn't there |
| `pass` | One variable per name, copied from the [login-session snapshot](baseline.md#the-login-session-snapshot) | A name the snapshot doesn't hold contributes nothing, and is not an error |
| `set` | One variable per member, with the literal value | The value is used byte for byte. Nothing in it is expanded: no `~`, no `$NAME`, no command substitution |

A profile with all three members empty is valid and adds nothing. It is how a preset that a person has emptied is stored, and it still counts as granted.

## Protected names

[protected-names.json](protected-names.json) is the whole list. A name matches an entry when `match` is `exact` and the name equals `name`, or when `match` is `prefix` and the name begins with `name`. Comparison is byte for byte and case-sensitive, so `Home` and `Bash_env` are ordinary names a profile may set, and `BASH_ENVIRONMENT` is not `BASH_ENV`.

An entry's `owner` says who may set it:

- `baseline` — the baseline sets it ([baseline.md](baseline.md#the-baseline-variables)), and nothing else may replace it.
- `none` — nothing sets it. It is absent from the baseline, from every composed environment, and from the process the runtime starts.

A protected name is refused wherever it is offered:

| Offered in | What happens |
|---|---|
| A profile's `pass` or `set` | The profile isn't saved. The app reports the name and the entry that protects it, and the stored profile keeps its previous revision |
| A command's `env` | `check` reports `env_name_protected` ([checks.md](checks.md)). Preparing a run refuses it with the `protocol` area's `command_invalid`, before any gate, so the command can't run while the name is there |

The composed environment is checked once more against the registry immediately before the process starts, and a match stops the run. That check can only fire on a defect, and it is there so a defect fails closed rather than starting a process with an injected startup control.

## Composition

Composition is a pure function of the baseline, the login-session snapshot, the granted profiles in order, and the command's `env`. It runs the same way for every surface, and it never consults the requesting client or the runtime's own environment beyond the snapshot.

1. Start from the baseline.
2. Apply each granted profile, in the order the command file lists it in `profiles`. Within one profile, `set` and `pass` both contribute variables; when both name the same variable, `set` wins, so the profile's stated literal beats whatever the session happened to hold.
3. Apply the command's `env`: literals as written, and secret references as the value the granted slot resolves to.
4. Add the parameter bindings and the run's own `OC_` variables. These are protected, so nothing above can have set them.

Later steps overwrite earlier ones for the same name. Two profiles that set the same variable resolve to the one listed later, and a command's `env` beats every profile, because the command's value is the one shown in review beside the script that uses it.

`PATH` is composed rather than overwritten. The final value is the bundled Bash directory, then each granted profile's `path_prepend` entries in profile order and then entry order, then `/usr/bin`, `/bin`, `/usr/sbin`, `/sbin`. A directory that appears more than once is kept at its first position and dropped afterwards, so the order a person reads in review is the order the search uses. A profile that prepends one of the baseline's own directories therefore moves it earlier rather than adding it twice. Nothing can move the bundled Bash directory off the front.

## Presets

[presets.json](presets.json) is the set of profiles Overcoil ships. A preset is a name and a profile object, nothing more.

A preset is a starting point, not a live definition. The first time a preset is granted, Overcoil stores it as a local profile with the preset's content, at revision 1, or at the revision after the deleted one when a profile of that name was deleted, and records which preset it came from; `profile.list` and `profile.show` report that origin. Before that grant the preset is not a stored profile: `profile.list` lists it and `profile.show` answers with the preset's content, each marked as shipped and not stored, at the revision its first grant stores. The first run without approval that names a shipped preset stores it the same way, as the agent's own save of a profile no approval names would, with no decision. From then on the local profile is the only thing composition reads, and editing it is an ordinary profile change. A later Overcoil release that changes a preset does not change a profile already stored from it.

A person may also create a profile that came from no preset, and may delete one. Deleting a profile that a granted command names is a change to that profile in the sense below. Creating, editing and deleting a profile are the human decisions [decisions.md](../policy/decisions.md) defines.

## Revisions and grants

A command names the profiles it needs in `profiles`. Review shows each one's full content, so a person who approves the command approves the exact directories, passed names and literals it will get. Approval grants them. A run without approval ([eligibility.md](../policy/eligibility.md#what-a-run-without-approval-gets)) takes the current revision of each profile its file names, with no grant, and its prepared invocation records them the same way. A profile changed after that preparation refuses the run at its boundary, and the next request takes the new revision.

Every profile carries a revision, an integer starting at 1 and incremented on each saved change. A name's revisions never restart: a profile stored again under a deleted name takes the revision after the deleted one. A prepared invocation records the name and revision of every profile it used, so a result says which definition ran.

The policy record that stores a revision carries its `definition_digest`: the SHA-256 of the profile object's canonical bytes, written as 64 lowercase hexadecimal digits. The canonical bytes are the object serialized as the `format` area's [digests.md](../format/digests.md#serialization) states, which for a profile object is the JSON Canonicalization Scheme (RFC 8785): members sorted by name, no whitespace, and every string escaped only where that rule requires. It is the construction the `policy` area's decision fingerprint uses. Before a run composes a stored revision, the runtime hashes the stored content again and refuses the run when the digest differs from the record's. [fixtures/definition-digest.json](fixtures/definition-digest.json) pins the bytes and the digest for a profile whose strings need escaping.

Changing or deleting a profile that approved commands name is a human decision made in the app with human presence, exactly like an approval. Afterwards, every approved command that names the profile is marked as needing acknowledgment, and stays so until a person acknowledges it; the `policy` area owns that state and what it blocks. The point is that widening a profile can widen every command that names it, so it is reviewed once per change rather than never.
