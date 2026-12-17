# Run environment, profiles and agent CLI recipes

This area specifies the environment a command runs in and the human-owned settings that extend it. It formalizes `ARCHITECTURE.md` §5.3 (baseline, profiles, working directory, executables, input), the process group a run is supervised through and how it is stopped (§5.6), and §5.4 (agent CLI recipes), with the Bash startup controls from §3.6 and the parts of §5.2 that decide what `check` and `doctor` may look at.

The rule the whole area exists to keep: **a run's environment is built, never inherited.** A command receives the baseline plus what its granted profiles and its own `env` add, and nothing else. The runtime's own environment reaches a run only through a profile's `pass`, one named variable at a time.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Environment profile | 1 | The `overcoil_profile` member of the profile object ([profile.schema.json](profile.schema.json)) |

No earlier versions exist. The baseline, the protected-name registry, the recipe registry and the finding codes govern behavior rather than stored data, so they carry no version of their own ([spec/README.md](../README.md#versioning)); changing any of them is an ordinary contract change.

## Contract

| Document | States |
|---|---|
| [baseline.md](baseline.md) | The baseline variables and their values, the login-session snapshot, working directory and executable resolution, the protected locations preparation reads only with Full Disk Access, standard input, the session and process group a run starts in, and how a run is stopped, a service and a flow's step included |
| [profiles.md](profiles.md) | The rules between a profile's members, composition order, protected names, presets, revisions, the definition digest and grants |
| [bash.md](bash.md) | Where the runtime finds the bundled Bash, how it is invoked, which startup files it reads or skips, and why each suppressed control is protected |
| [recipes.md](recipes.md) | What a recipe is, how it is delivered, what it does and does not promise, how Claude Code behaves running in a repository, and what has been demonstrated for each pinned version |
| [checks.md](checks.md) | The findings `check` reports about the environment, how an agent CLI invocation is detected and which recipe it follows when two share a program, and the `doctor` checks and probes this area owns |

The schemas and registries are the single source for every shape and every mapping. The documents link to them and never restate them.

| File | Defines |
|---|---|
| [profile.schema.json](profile.schema.json) | The profile object: its members, names, paths, values and bounds. It is the object `profile.show` carries |
| [protected-names.json](protected-names.json) | Every protected variable name or prefix, who owns it, and what it would otherwise control |
| [protected-locations.json](protected-locations.json) | Every location macOS lets the runtime reach only with Full Disk Access: its name, what its folder is relative to, the folder, and what it holds |
| [presets.json](presets.json) | The profiles Overcoil ships, each as a name and a profile object |
| [recipes.json](recipes.json) | Every supported agent CLI, and each variant that calls one another way: its executable, the pinned tested versions, the required, prompting, unrestricted and external-file flags, whether a slash command reads a file, the variable naming the agent's shell, its profile, its sign-in, its output, and the probe that checks it |
| [checks.json](checks.json) | Every finding code this area emits with its severity, and every `doctor` check and probe it names |
| [guidance/runners.md](guidance/runners.md), [guidance/agent_cli_recipes.md](guidance/agent_cli_recipes.md) | The MCP guidance sections on the runners and the run environment, and on reading the recipe registry, which that section carries as its data ([spec/mcp/guidance.md](../mcp/guidance.md)) |

The schemas use JSON Schema draft 2020-12.

## Boundaries with other areas

| Question | Area |
|---|---|
| Which members a command file may write, including `env`, `profiles` and `cwd`, and the `OC_` binding for each parameter | `format` |
| The values of `OC_RUN_ID`, `OC_RESULT`, `OC_ARTIFACT_DIR`, `OC_STATE_DIR` and the version 2 bindings, a service's readiness, and how a check reads a recipe's output | `results` |
| Approving a command, granting its profiles, admitting an invocation, and acknowledging a changed profile | `policy` |
| How a client asks for a profile, how a prepared invocation is carried, and which error a refusal returns | `protocol` |
| How profiles, their revisions and the login-session snapshot are persisted | `storage` |
| Delivering recipes as authoring guidance | `mcp` |

A profile name in this area is `$defs/profile_name` in [profile.schema.json](profile.schema.json), the same lowercase, hyphenated form a command file writes in `profiles`. The `protocol` area's `profile_name` is a transport bound that this form always satisfies.

## Fixtures

Each manifest in `fixtures/` holds cases in the form [spec/README.md](../README.md#fixtures) defines: `name`, `covers`, `input` and the expected outcome. Profile inputs record their version the way stored profiles do, in `overcoil_profile`.

| Manifest | Covers | A test compares |
|---|---|---|
| `profiles.json` | Profile objects against the schema and the rules between members: paths, passed names, literals, and a limit at and one step past its bound | The verdict, and the offending value's pointer when it is a rejection |
| `rejected-names.json` | Names offered by a profile or a command's `env`, chosen for the matching rule each one proves rather than one case per protected name | Whether the name is protected, and the registry entry that protects it |
| `composition.json` | A fixed baseline and login-session snapshot, granted profiles and a command's `env`, composed into one environment | The composed variables in order, each with its value, source and originating profile or slot |
| `definition-digest.json` | A profile object whose strings need escaping | Its canonical bytes and its definition digest, exactly |
| `warnings.json` | Command file bytes against the recipe registry, the protected-name registry and the wrappers of the format area's advisories registry | The findings, in order, with their code, severity, `field` and spans |
| `stops.json` | A service's run against what began first, a stop or its exit | The run state |

Every protected name in `protected-names.json`, and every recipe in `recipes.json`, is walked by a test rather than repeated as a case: the registry carries the mapping, and the fixtures cover the rules and their boundaries.

[fixtures/README.md](fixtures/README.md) describes each manifest's members.
