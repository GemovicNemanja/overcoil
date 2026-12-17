# 0002 — Sign every Overcoil executable with one personal-team identity

**Status:** Accepted
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** 0047 in part: that a personal-team Apple Development certificate signs what a
person installs, and that no download exists

## Context

`ARCHITECTURE.md` §2.3 assumes one identity signs the app, the runtime helper, the command-line tool and the
bundled Bash, so that a Full Disk Access grant, a keychain item's access control and the background
item all stay attached to Overcoil across rebuilds. The identity it names is a free Apple ID
personal-team "Apple Development" certificate. If that assumption is wrong, the person re-grants
permissions after every update, and `ARCHITECTURE.md` §2.3 lists three fallbacks.

**What was built.** A prototype in `spikes/signing/`: an app
bundle holding four signed executables — the app's main executable, a helper app nested at
`Contents/Library/LoginItems`, a command-line tool at `Contents/Helpers`, and a copy of Bash at
`Contents/Resources/bash` standing in for the bundled one. The same Rust executable is installed as
three of them, with a build stamp baked in so a rebuild of unchanged source genuinely changes its
bytes. It probes the system from inside itself rather than through `security(1)`, because macOS
judges the process that asks.

**The machine.** macOS 27.0 (26A428) on arm64, Rust 1.98.0, Xcode installed. `security find-identity
-v -p codesigning` reported **zero valid identities**: there is no certificate on this machine, and
creating one requires signing into Xcode with an Apple ID, which only the owner can do. So the spike
ran everything that works without a certificate, using ad-hoc signing, and left the rest as a
runbook with stated expected results.

**What was observed.**

- One `codesign` pass, innermost first, signs all four. Each takes its own identifier, and
  `codesign --verify --deep --strict` is clean on each, including the outer bundle, whose seal covers
  the nested helper app. The copied Bash, a universal binary built elsewhere, re-signs under a new
  identifier and still runs.
- **An ad-hoc designated requirement is nothing but a hash**: `cdhash H"..."`. Two builds of the same
  source produced different code directory hashes and therefore different requirements, while the
  one file whose bytes did not change kept its own. `spctl --assess` rejects the bundle.
- **Certificate-signed requirements contain no hash.** Read off certificate-signed applications
  already installed on this Mac, they take the form `identifier "<bundle identifier>" and anchor
  apple generic and ... certificate leaf[subject.OU] = <team>`. A requirement in that form is
  satisfied by every later build signed the same way.
- **A keychain item is gated twice, and both gates store a requirement.** The system log names them
  during a refused lookup. The partition list identifies an ad-hoc caller as `cdhash:<hash>` and is
  checked even for an item whose access control list allows every application. The access control
  list's trusted-application entry holds the executable's path *and* its requirement, printed as
  `requirement: cdhash H"..."` for an ad-hoc caller.
- **An unrecognised caller is not refused; the person is asked.** The lookup blocks on a prompt. A
  scheduled run has nobody to answer it, so this is a hang, not an error.
- **The detection probe works.** Reading the system privacy database returns `errno` 1 without the
  grant. Its file mode is world-readable, so the refusal can only have come from the privacy system,
  which distinguishes a missing grant from a missing file.

The two mechanisms turn out to be the same mechanism: a grant stores a **code requirement**, and
whether it survives a rebuild depends entirely on whether that requirement names a certificate or a
hash. That is why ad-hoc signing cannot carry the design, and why the certificate is expected to.

## Decision

**Go, conditionally.** Overcoil signs the app, the runtime helper, the command-line tool and the
bundled Bash with one Apple Development certificate from a free Apple ID personal team, each with its
own bundle identifier under `dev.overcoil.`, signing nested code before its container. Continuous
integration signs ad-hoc and never holds the certificate.

The condition is one check the owner runs once the certificate exists, written out in
`spikes/signing/README.md`: sign the prototype with it, and confirm
that every designated requirement names the team identifier and contains no `cdhash`. That single
observation decides the ticket, because every grant that must survive a rebuild stores exactly that
expression. The same runbook then covers the keychain item and the Full Disk Access grant across a
rebuild, an identity change, an identifier change and a move.

**Fallbacks stay as `ARCHITECTURE.md` §2.3 orders them.** The evidence that would select one:

- A designated requirement that still contains a `cdhash` after certificate signing, or a team
  identifier that differs between the four executables, rules the personal-team certificate out. Take
  the self-signed code-signing certificate trusted in the login keychain, which produces the same
  certificate-shaped requirement without an Apple account.
- Background registration refusing a personal team selects the classic launchd agent with the same
  certificate, and is not this spike's to decide.
- A paid Developer ID remains required before a normal download, because notarization accepts
  Developer ID signatures and `spctl` rejects everything else.

**Not confirmed by this spike, and not claimed:** that a personal-team certificate produces a
team-bearing requirement, that a grant survives a rebuild in practice, that the certificate's expiry
is workable, that a personal team can sign without a provisioning profile, and anything about a
second user account or a virtual machine. Each is a runbook step with an expected result, recorded as
`outstanding` in the prototype's case tables.

**The spike code is kept** until the runbook is run, because the runbook is the spike. Once every
case in `spikes/signing/fixtures/` is `observed`, `spikes/signing/` is deleted in the pull request
that records the result.

## Consequences

- **The bundle identifier and the team identifier become load-bearing.** Changing either after
  release makes Overcoil a different application to the privacy database and the keychain, and the
  person re-grants everything. They are frozen with the first signed build, and a change to either is
  a migration, not a rename.
- **Secrets must survive the partition list, not just the access control list.** The second gate was
  not in `ARCHITECTURE.md` §8.4's account of keychain slots. Creating a slot has to put the team in the
  item's partition list, or every run after an update stops on a prompt nobody sees. Whether that
  needs the login keychain password at slot-creation time is the runbook's open question, and it
  changes what the app must ask for. The secrets specification takes this up.
- **A missing grant hangs rather than fails, unless the runtime checks first.** `ARCHITECTURE.md` §4.2 says
  dispatch fails closed. The keychain gate does not fail closed on its own: it waits on a person. The
  runtime therefore needs a bounded wait or an explicit non-interactive lookup, so a scheduled run
  ends in a repairable failure instead of a stuck job.
- **The detection probe has a concrete form.** Reading the system privacy database separates a
  missing grant from a missing file, needs no personal data, and works from any process.
- **Continuous integration's ad-hoc builds can never be used to test a grant.** Every ad-hoc build is
  a new application. Grant-related tests belong to the local signed build and to the macOS checklist.
- **No download path exists yet**, and nothing in Overcoil may describe an install script as safer
  than a download because it avoids Gatekeeper. It avoids the check; it does not replace it.
- **Cost:** the owner has to create a certificate and run the runbook before the tickets that depend
  on this one can rely on the answer. The spike deliberately did not guess at that answer.
