# 0006 — Bundle a pinned Bash built from source with its corresponding source

**Status:** Proposed
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** —

## Context

`ARCHITECTURE.md` §3.6 has every `bash` block run under a GNU Bash 5 that Overcoil ships, never
`/bin/bash`, with the exact version pinned per release and recorded on every run, signed like every
other Overcoil executable (§2.3, decisions [0002](0002-sign-everything-with-one-identity.md) and
[0003](0003-pin-the-designated-requirement-to-the-team.md)), and shipped "with its license and
corresponding source" because Bash is GPLv3. The `environment` area's
[bash.md](../environment/bash.md) names the startup controls that invocation must leave inert, and
its demonstration record ([recipes.md](../environment/recipes.md#demonstration-record)) says they
were checked on macOS's Bash 3.2.57 because no bundled Bash existed. Four questions were open:
whether one pinned release builds reproducibly on the reference Mac without depending on anything
outside Xcode, whether the result signs and runs under the explicit team requirement, what the
license text obliges the bundle to carry, and how the named controls behave on that build.

**What was built.** A prototype in `spikes/bundled-bash/`:
scripts that fetch GNU Bash 5.3 and its official patches 001 to 020 and check them against a
SHA-256 manifest, build from a clean extraction twice in different directories, compare the two,
lay `Contents/Resources/bash` out as the bundle carries it, sign the executable with the team
requirement, and start it as a run does under the specified baseline environment with one startup
variable or flag added at a time.

**The machine.** macOS 27.0 (26A428) on arm64, Xcode 27.0 (27A266a), Apple clang 21.0.0, SDK 27.0,
GNU Make 3.81, Apple patch 2.0-12u11, no `gpg`, no Rosetta. The Apple Development certificate 0003
records was present and its key already trusted `codesign`, so no dialog appeared during the run.
Every tool version is in
`evidence/toolchain.txt`.

**What was observed.**

- **The build reproduces.** Two builds from clean extractions in different directories, configured
  `--build=aarch64-apple-darwin --host=aarch64-apple-darwin --prefix=/usr --disable-nls` with
  `-O2`, the SDK and `-mmacosx-version-min=14.0` passed explicitly and no `-g`, produced identical
  bytes, `LC_UUID` included
  (`evidence/reproducibility.txt`). The
  executable links only `libSystem`, `libncurses` and `libiconv` from `/usr/lib`, records nothing
  from the build path, `/usr/local` or Homebrew except the compiled-in default `PATH` and loadable
  search path that a run never consults, and ran from a copied bundle path containing a space
  (`evidence/build-first.txt`). Each build
  took about 30 seconds.
- **The inputs are pinned twice over.** All 21 hashes in the manifest equal the ones Homebrew's
  formula publishes for the same files
  (`evidence/sources-crosscheck.txt`).
  The maintainer's GnuPG signatures were downloaded and kept, and not verified, because the Mac has
  no `gpg`.
- **It signs and runs under the explicit requirement.** With the identity 0003 records, the team
  read from the certificate, and the requirement `identifier "dev.overcoil.spike.bash" and anchor
  apple generic and certificate leaf[subject.OU] = "<team>" and certificate
  1[field.1.2.840.113635.100.6.2.1]`, `codesign --verify --strict` reports the executable valid and
  satisfying its designated requirement, `TeamIdentifier` is the team, and the signed executable
  prints `5.3.20(1)-release`
  (`evidence/signature.txt`). Under the
  hardened runtime the loader ignores `DYLD_PRINT_LIBRARIES`, which the unsigned build honoured.
- **The startup controls behave as
  [bash.md](../environment/bash.md#startup-files) states, with one qualification.** With
  `--noprofile --norc`, none of the login files or `~/.bashrc` is read, and the control runs without
  each flag read them, `/etc/profile` rewriting `PATH` through `path_helper` as the specification
  says it would. `BASH_ENV` is read with both flags present. `BASH_FUNC_*`, `SHELLOPTS`, `BASHOPTS`
  and `CDPATH` from the environment take effect before the script's first line. `ENV` is not read
  by a non-interactive shell, invoked as `sh` or as `bash`. The qualification is `GLOBIGNORE`: an
  inherited value is visible in the variable but does not filter expansion until the script assigns
  to `GLOBIGNORE`, after which the inherited entries take effect
  (`evidence/startup-controls.txt`).
- **The license.** Quoted in the spike's README from the tarball's `COPYING`: the Corresponding
  Source is "all the source code needed to generate, install, and (for an executable work) run the
  object code and to modify the work, including scripts to control those activities", minus System
  Libraries; every recipient gets "a copy of this License along with the Program"; and for object
  code conveyed from a designated place, section 6(d) requires "equivalent access to the
  Corresponding Source in the same way through the same place at no further charge".

## Decision

**Go.** Overcoil bundles GNU Bash built from a pinned source release with the recipe the spike
established, and the spike's scripts are kept until the app bundle's build carries them.

- **The pinned release is Bash 5.3 at patch level 20**, identified by the SHA-256 manifest
  `sources.sha256`. Moving the pin is a change to that
  manifest, and every input is checked against it before extraction. Fetching from
  `ftp.gnu.org` and comparing with a second publisher stands in for a signature check until a build
  machine has `gpg`.
- **The build is `scripts/build.sh`** for arm64, from
  a clean extraction, with the host triple, SDK and minimum macOS passed explicitly and no debug
  information. A release build is reproducible against the toolchain it records, and the record
  states that toolchain with the hash. An Intel or universal executable is out of this record's
  evidence: it needs a Mac that runs x86_64 code or configure's test results supplied by hand, and
  neither was done.
- **The minimum macOS the executable links for is the value the background-helper spike decides**;
  the spike defaults to 14.0 as a placeholder shared with the signing spike's bundle.
- **The executable is signed once, as its own code, with the hardened runtime and the explicit
  team requirement**, then sealed inside the bundle as 0002 and 0003 lay down. Its identifier is
  chosen with the bundle's other identifiers and frozen with the first signed build.
- **The bundle carries the Corresponding Source next to the executable**, at
  `Contents/Resources/bash/`: the executable, the tarball's `COPYING`, and `source/` holding the
  tarball, the patches, their signatures, the manifest and the build scripts, as
  `evidence/bundle-layout.txt` lists.
  Source and object code are thereby offered "in the same way through the same place", and Overcoil
  maintains no source server and makes no written offer.
- **The invocation is `<bundled bash> --noprofile --norc <script file>` under the composed
  environment with the protected names absent**, as specified. The observations above are the
  5.3.20 record for the controls the specification names; the `environment` area's demonstration
  note about Bash 3.2 is superseded by them.

## Consequences

- **`ARCHITECTURE.md` §3.6 and the `environment` area gain a concrete version to name.** "Bash 5.x" is
  5.3.20 until the manifest moves. The demonstration record in `recipes.md`, and the sentence in
  `bash.md` that says `GLOBIGNORE` changes expansion inside a reviewed script, need an edit: the
  first to point at this build's evidence, the second to say the inherited value takes effect once
  the script assigns the variable. Both edits are proposed alongside this record and made in the
  `environment` area, not here.
- **The bundle grows by about 11 MB** of source next to a 1.1 MB executable. The alternative,
  hosting the source elsewhere with directions next to the executable, trades that for a server
  Overcoil "remain[s] obligated to ensure ... is available for as long as needed".
- **A release build is tied to a toolchain.** A new Xcode, SDK or minimum version changes the
  bytes, so every release records the toolchain with the hash, and a rebuild that does not match
  is a finding, not noise.
- **Protecting `GLOBIGNORE` stays justified on narrower grounds** than the specification gives: a
  script that appends to it inherits the environment's entries.
- **Two facts are not demonstrated and not claimed:** that the recipe reproduces for x86_64 or as
  a universal executable, and that the signatures on the GNU server verify. Both are steps for a
  machine with Rosetta and `gpg`.
- **Cost:** about a minute per build, and a manifest to move by hand for every Bash patch release,
  with the executable digest and approval implications `ARCHITECTURE.md` §3.6 already sets for minor and
  patch updates.
