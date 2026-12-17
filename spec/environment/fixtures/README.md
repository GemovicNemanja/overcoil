# Environment fixtures

Conformance cases for the run environment, profiles and agent CLI recipes. The manifests and input forms follow [spec/README.md](../../README.md#fixtures), and every case has a `name`, a `covers` naming the rule it proves, and an `input`.

The fixtures are harmless. No case runs a program, reaches the network or names a real home folder, account, socket or secret: paths sit under `/Users/testuser` and `/opt`, and every secret reference names the fake slot `fake_report_token`.

## Manifests

**`profiles.json`:** profile objects against [profile.schema.json](../profile.schema.json). `accepted` says whether the object is a valid profile. A rejected case adds `field`, the JSON Pointer to the offending value, chosen the way the `format` area chooses one: the missing member for a `required` failure, the unknown member's key for an `additionalProperties` failure, and the offending name for a `propertyNames` failure.

**`rejected-names.json`:** one variable name offered somewhere, as `offered_in` (`profile_set`, `profile_pass` or `command_env`) and `name`. `protected` is the verdict and `entry` is the `name` of the entry in [protected-names.json](../protected-names.json) that matched, or null. The cases cover the matching rules and their boundaries — exact against prefix, prefix boundaries, case sensitivity, and each place a name can be offered — not one case per entry. A test walks the registry itself for the entries.

**`composition.json`:** the manifest's `bash_directory`, `baseline` and `session` are the fixed inputs every case composes from; `baseline` holds one `OC_` variable, because the run's own `OC_` values belong to the `results` area and only their presence and their protection matter here. Each case's `input` gives the granted `profiles`, in the order the command lists them, each with its `name` and `profile`, and the command's `env`, whose values are literals or `{"secret": "<slot>"}`. `environment` is the composed result, ordered by name, each entry carrying `name` and `source`, plus `value` except for a secret, plus `profile` when the source is a profile and `slot` when it is a secret.

**`definition-digest.json`:** a profile object as `input`, and as `expected` its `canonical` bytes as a string and its `definition_digest`, the SHA-256 of those bytes that [profiles.md](../profiles.md#revisions-and-grants) defines. A test compares both exactly.

**`stops.json`:** a service's run, by whether it had reported ready, what began `first` (`scope_end`, `readiness_timeout`, `timeout`, `deadline`, `cancellation`, or `exit` when the process exited before any stop) and the `exit_code` of such an exit. `expected.state` is the run state [baseline.md](../baseline.md#stopping-a-run) gives it.

**`warnings.json`:** command file bytes against [recipes.json](../recipes.json), [protected-names.json](../protected-names.json) and the `wrappers` of [advisories.json](../../format/advisories.json). `findings` lists the diagnostics [checks.md](../checks.md) defines, in order, with `message` left out because a test never compares it. Spans are byte offsets into the built input, placed as [checks.md](../checks.md#spans) says. A case's `findings` is the whole list, so an empty list asserts that nothing is reported.

## Stored files

| File | Is |
|---|---|
| `files/claude-code.md` | A complete Claude Code command, and the base every Claude Code case edits |
| `files/claude-code-argv.md` | The same call as an `argv` block, where the runtime captures the output |
| `files/claude-code-repo.md` | A complete Claude Code command under the repository recipe, and the base every repository case edits |
| `files/codex.md` | A complete Codex command, and the base every Codex case edits |

`.gitattributes` marks every file `-text`. Never let an editor or tool rewrite their line endings, trailing whitespace or final newlines: the spans in `warnings.json` are byte offsets into exactly these bytes.
