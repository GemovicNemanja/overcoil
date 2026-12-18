# 0052 — Let a command of any risk run automatically

**Status:** Proposed
**Date:** 2026-12-17
**Supersedes:** 0024 in part: that `run: automatic` needs `risk: low`, so a destructive command always asks
**Superseded by:** —

## Context

[Decision 0024](0024-run-commands-as-an-engine-with-one-tap-per-change.md) put the run setting in
the command file: `run: automatic` runs an approved command with no prompt, and `run: touch_id`
asks for Touch ID on every run. It tied the setting to the author's `risk`. A missing `run` meant
`automatic` for `risk: low` and `touch_id` for `confirm` and `destructive`, and `run: automatic`
with any `risk` but `low` was a check error (`value_not_allowed`), "so a destructive command always
asks". The rule reached further than the format:

- the runtime refused an approval whose policy fell below a floor each `risk` set in
  `policies.json`, so a destructive command could only be approved under `confirm`;
- a flow's own policy met the floor of its effective risk, so a flow whose steps ran a destructive
  child with nobody there could never run on its own or be scheduled;
- composition required `person` on every step whose child's `risk` was `confirm` or
  `destructive`, and `risk: low` of every service's child, since such a child always asked.

Nothing checks a `risk` label against the script it describes: `risk` is the author's statement,
and Overcoil never judges it (`ARCHITECTURE.md` §4.8). A person who wants a command that deletes old build
folders every Sunday night had one way to get it, which was to have the agent write `risk: low` on
a command that deletes files. The rule bought no safety, since the label is unchecked, and pushed
authors to mislabel, which took away the one place the person would read that a command deletes
things. The owner decided on 2026-12-17 to drop the tie.

## Decision

- **Every `risk` takes either run setting.** A command or flow of any `risk` may say
  `run: automatic` and keep its honest `risk`. `check` no longer refuses it. Once approved, it runs
  with no prompt and can be scheduled like any `automatic` command.
- **The default is unchanged.** A missing `run` is still `automatic` for `risk: low` and
  `touch_id` for `confirm` and `destructive`, so a command whose author says nothing asks on every
  run, and every file valid before keeps its run setting.
- **The digest keeps its rule.** `run_setting` enters the canonical form exactly when `run` is
  written and differs from its default: `touch_id` with `risk: low`, as before, and now
  `automatic` with `confirm` or `destructive`. Writing the default and leaving `run` out give the
  same digest. A file with `run: automatic` and another `risk` was refused before, so no canonical
  form a valid file had changes, and the canonical form version stays, as `spec/README.md` allows
  for such an addition.
- **No floor from `risk`.** An approval records the file's run setting through `policies.json`'s
  `run_settings`, whatever the command's `risk`, so a destructive `automatic` command is admitted
  `allow_scoped` with an `any_valid` scope. A flow's own policy records its own run setting,
  whatever its effective risk. The `risk` table of `policies.json` keeps only the policy a proposal
  verification proposes. Admissions recorded before the run setting met the floor of their time
  and run as recorded.
- **Flows follow the run setting.** A step whose child is `automatic` derives `allow_scoped`, as
  every automatic child's does, whatever the child's `risk`. Composition requires `person` on a
  step only when its child's `risk` is `confirm` or `destructive` and its run setting is
  `touch_id`, and accepts a service whose child is `risk: low` or `run: automatic`. A flow's
  effective risk is still computed, recorded with its admission, shown, and compared when a child
  changes; it refuses no approval and no schedule. Retrying a step still needs a `risk: low` child:
  running a failed destructive command again is a different question from asking before it runs.
- **The person is told before the tap.** The decision window's page of a version whose run setting
  is `automatic` while its file's `risk` is `confirm` or `destructive` shows a notice under the
  summary, "Its file marks it destructive, and it runs without asking you, on its schedule too.",
  and leads its Details with a Risk row, "Destructive, as its file says". Both say what the author
  wrote, never a verdict of the engine (`ENGINEERING.md` §4 principle 6). A low-risk command's page is
  unchanged.
- **What stays.** A destructive command always needs approval before it runs (`approval.md`,
  condition 7), and `approval.needed_when.risk_confirm` still decides the same for `confirm`. A
  `touch_id` command still can't be scheduled.

The alternative kept the tie and added an override, a setting or a decision the person takes to
let one destructive command run unasked. It was rejected: the file is the one place that says how
a command runs, a setting beside it would split that, and the person already decides with the one
Touch ID that approves the version, which now names the risk.

## Consequences

- An author describes a command honestly and still gets it to run on a schedule; the person reads
  "destructive" on the page they approve.
- A command whose file says `run: automatic` at `confirm` or `destructive` risk runs with nobody
  there once approved, its effects as unbounded as any run's. The approval is the person's
  decision, never a claim that the command is safe or contained.
- A runtime that predates this decision refuses such a file with `value_not_allowed`, which reads
  as "not valid yet" rather than as anything it would run differently.
- `ARCHITECTURE.md` §3, §4.3, §4.8, §4.9, §6 and §10.2, the `format`, `policy` and `scheduling` specs, the
  settings catalogue's fixed entries, the agent guidance and the `design` area's review page change
  with it.
