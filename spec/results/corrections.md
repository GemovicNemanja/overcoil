# Repair packages

When a run goes wrong, Overcoil gathers what an agent needs to propose a fix into one object the person can read whole before anyone else sees it. [repair-package.schema.json](repair-package.schema.json) is its shape. The `protocol` area's `repair.build` and `repair.get` carry it.

## What goes in

The package holds the command as the run used it, what the run did, the facts about where it ran, and the person's note. Every member is engine-gathered: the package quotes the command file and the run's own records and adds nothing about them.

- **The command is quoted at the revision the run used**, with that revision's source, so the source and the evidence describe the same file. That full-file revision is what a proposed revision is written against; when the command has changed since the run, an agent that submits against it gets a conflict with the current revision, which the `protocol` area's write operations define.
- **The run** is optional, because a person may ask for a package from a command that never ran.
- **Output** is the captured stdout and stderr after redaction, cut to 65,536 bytes per stream by keeping the first and last halves, with `truncated` saying so. The result file and its diagnostics come from [result-file.md](result-file.md), already normalized.
- **Environment facts are names and versions**, never values: the Overcoil and macOS versions, the bundled Bash version, the resolved working directory and top-level executable, the granted profiles with their revisions, the names of the variables the run received, and the names of the granted secret slots.

## What stays out

- **Secret values never appear.** A granted slot contributes its name only, and no path exists by which a keychain value reaches a package (`ARCHITECTURE.md` §8.4).
- **Sensitive inputs are masked.** A bound input declared `sensitive` appears as the `protocol` area's masked value, which carries the parameter's name and no part of the value.
- **Redaction is best effort.** Known secret and sensitive values are removed from output and from the result before they reach the package, but a value the routine transformed can't be recognized, and command source can hold credential-looking literals the person wrote. The app offers the whole package to read before the person sends it, because reading it is what catches the rest (`ARCHITECTURE.md` §7.3).

## Who reads a package

A package is built for the person first. A client with `repair.read_all`, the app, reads every package; a client with `repair.read_own`, which a command-line client has, reads the packages of the runs it reads, its own and, once the person grants it access to every run, every run's ([principals.md](../protocol/principals.md#capabilities)); a client with `repair.read_shared`, which an agent client has, reads a package once the person has shared it with that client in the app, through the `policy` area's `decision.share_repair_package`. No client shares a package, and none can widen who reads one.

## What a package doesn't decide

A package is evidence, not permission. A revision proposed from one is a proposal like any other: it is reviewed and approved through the app, and approving a revision whose examples fail needs an explicit override that the `policy` area records in the admission ([decisions.md](../policy/decisions.md#decisionadmit)). Restoring an earlier revision is also a proposal, and it undoes nothing a past run already did.
