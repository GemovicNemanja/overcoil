# 0047 — Sign releases with Developer ID, notarize them, and trust the team

**Status:** Proposed
**Date:** 2026-12-16
**Supersedes:** 0002 in part: that a personal-team Apple Development certificate signs what a
person installs, and that no download exists; 0003 in part: the designated requirement's form
**Superseded by:** —

## Context

[Decision 0002](0002-sign-everything-with-one-identity.md) signs the app, the runtime helper, the
command-line tool and the bundled Bash with one Apple Development certificate of a free personal
team, and says a paid Developer ID is needed before a normal download, because only a Developer
ID signature can be notarized and Gatekeeper refuses everything else that carries the download
quarantine attribute. Until then Overcoil was installed with `install.sh` from a release folder
the owner built, and the scripts refused a quarantined bundle outright.
[Decision 0003](0003-pin-the-designated-requirement-to-the-team.md) gives every signed executable
an explicit designated requirement naming the team instead of the certificate:

```text
identifier "<id>" and anchor apple generic and certificate leaf[subject.OU] = "<team>"
  and certificate 1[field.1.2.840.113635.100.6.2.1] /* exists */
```

The last clause names Apple's Worldwide Developer Relations intermediate, which issues Apple
Development certificates. A Developer ID Application certificate hangs from the Developer ID
intermediate, field `1.2.840.113635.100.6.2.6`, and carries the leaf field
`1.2.840.113635.100.6.1.13`, so code it signs can never satisfy that requirement.

On 2026-12-16 the owner decided:

- The owner enrolls in the Apple Developer Program as an individual, with the same Apple ID.
  Apple converts the personal team, so the team identifier `8XXACAU7T2` in `scripts/signing-team`
  is expected to stay; it is checked once the enrollment is approved.
- Every release ships one build for everyone: signed with Developer ID, notarized and stapled. No
  person needs a certificate. A contributor still builds from source with a team of their own,
  which macOS treats as a separate app.
- Installing takes one command, a Homebrew cask from the owner's tap, or a download of the
  release's archive from its GitHub release page. The cask puts the app in `/Applications`; a
  person who downloads it may put it in either Applications folder.
- 0.9.0 stays a private release; the public launch is 0.10.0.

The owner's own builds (`make app-signed`) keep the Apple Development certificate and must still
reach the installed release's runtime, whose approval endpoint admits only the app's identifier
under the runtime's own team and requirement (`spec/protocol/transport.md`, approval channel).

Neither a cask nor a download runs `install.sh`. Whatever the script does beyond copying the
bundle has to happen without it, or Overcoil installed one way would differ from Overcoil
installed another.

## Decision

1. **Two certificates, one team.** A release is signed with the team's Developer ID Application
   certificate; the owner's local builds with its Apple Development certificate.
   `scripts/sign-lib.sh` accepts those two kinds only, reads the team from the certificate and
   refuses any team but the one `scripts/signing-team` freezes, as before.
2. **One requirement accepts both.** Every signed executable, release or local, carries the same
   explicit designated requirement, and the runtime's peer check asks for it:

   ```text
   identifier "<id>" and anchor apple generic and certificate leaf[subject.OU] = "<team>"
     and (certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */
          and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */
          or certificate 1[field.1.2.840.113635.100.6.2.1] /* exists */)
   ```

   on one line. `and` binds tighter than `or`, so the alternatives are the Developer ID
   intermediate with a Developer ID Application leaf, or the development intermediate, each under
   Apple's anchor and the team. `scripts/bundle-checks.sh`'s `requirement_for`, which
   `scripts/sign-lib.sh` signs with, and `overcoil_platform_macos::peer::requirement_text` write
   the same text, and a test runs the script's function and compares the two.
3. **A release is notarized.** `scripts/build-release.sh` signs with a secure timestamp, which
   notarization requires and a local build skips; submits the signed bundle with `xcrun notarytool
   submit --wait --keychain-profile "$OC_NOTARY_PROFILE"`, a profile the owner stores once, so no
   script handles a credential; staples the ticket with `xcrun stapler staple`; and checks it with
   `xcrun stapler validate` and `spctl --assess --type execute`, which must answer accepted, before
   packaging. `--no-notarize` builds for the owner's own installation before the certificate
   exists and says so in the `BUILD` record.
4. **What a release publishes.** `make release` writes `Overcoil-<version>.zip` into the release
   package beside its `BUILD` record, made with `ditto -c -k --keepParent` from the stapled
   `Overcoil.app` and holding only it, and `Overcoil-<version>.zip.sha256` in `shasum -a 256`'s
   form, and links both into `dist/`. The `BUILD` record keeps its
   lines and gains, after `team`, `notarized yes` or `notarized no` and `zip
   Overcoil-<version>.zip <sha256>`. The archive is published at
   `https://github.com/GemovicNemanja/overcoil/releases/download/v<version>/Overcoil-<version>.zip`,
   and the publishing step refuses `notarized no` and an archive whose hash differs.
5. **The scripts trust what is installed.** `scripts/bundle-checks.sh`'s `verify_release_bundle
   <bundle> [<installed app>] [assess]` is the one check `install.sh`, `update.sh` and the built-in
   updater make of a new bundle. The team comes from the installed app when there is one, and from
   the release's `signing-team` only for a first installation. The new bundle must verify strictly,
   carry the requirement of point 2 for that team on every executable, satisfy the installed app's
   own designated requirement, which is what the privacy database and the keychain will hold it to,
   and report one version throughout. A bundle that carries the download quarantine attribute, or
   any bundle when `assess` is given, is accepted only when `spctl --assess --type execute` accepts
   it; one Gatekeeper rejects is refused, as every quarantined bundle was before. The runtime and
   the app reach it through `overcoil_platform_macos::release::verify_release(checks, staged,
   installed)`, which runs it with `assess` under macOS's `/bin/bash`, `checks` being the installed
   bundle's own sealed copy of `bundle-checks.sh`, so what judges a download is never something
   the download brought.
6. **The first launch does the rest of the installation.** From an installed copy
   (`~/Applications/Overcoil.app` or `/Applications/Overcoil.app`, decision 0035), every launch
   makes sure of what `install.sh` adds beside the bundle, quietly and idempotently: the link
   `~/.local/bin/overcoil` to this copy's command-line tool, which the Raycast shims and the
   Stream Deck plugin start (`spec/export/raycast.md`, `spec/export/stream-deck.md`), made when
   nothing is there and remade only when it is a link into the other installed location that no
   longer holds the tool, never over anything else; and the registration of the bundle and its
   runtime helper with Launch Services. The background item was already the app's to register at
   its first launch (decision 0004). `spec/storage/layout.md`, installing, lists all of it.
7. **The keychain replaces what it can't read.** Writing or deleting an item this process can't
   read, such as one an earlier build under another requirement created, deletes it by reference
   without reading it, and a write then creates the new one, so recovery's new chain key takes the
   place of the one nothing can read (`spec/policy/chain.md`, recovery). A keychain that refuses
   the deletion, as a locked one does, leaves the item and answers the refusal.

**Why the team carries trust, not a person.** The requirement names the team in the leaf's
organizational unit and Apple's intermediates, never a certificate's name. A certificate expires,
is renewed, is revoked and reissued, and comes in two kinds for the same team; each of those
would otherwise strand every Full Disk Access grant, keychain entry and approval-channel check.
`anchor apple generic` with an intermediate's field means only a certificate Apple issued to the
team satisfies it, so a certificate a person makes with that organizational unit does not. In the
Individual program the team has one member, so in practice the team is the owner; the cost is
that any certificate Apple issues to the team, of either kind, is trusted as Overcoil, which is
what the program's membership already decides.

## Consequences

- **What a team change costs an installation.** The team is in every requirement macOS stores for
  Overcoil. A build of another team satisfies none of them: the Full Disk Access grant is made
  again; the chain key and head stop reading, so the runtime is in lockdown with `key_unreadable`
  until the person recovers with a new key (point 7), and every approval is given again; every
  secret slot is saved again; the grants of the commands' own bundles, which keep the Bash's
  signature, are given again; launchd's background item, whose job holds a requirement naming the
  team (decision 0004), is expected to need registering again; and `update.sh` and the updater
  refuse the build, since the team comes from the installed app, so the person uninstalls, keeping
  the data, and installs. `scripts/signing-team` changes in the same release. If the enrollment
  gives a new team, the owner's installation pays this once, before anyone else installs.
- **The first Developer ID release costs the owner's installation the same, without the team
  changing**, except the background item: the requirement of the builds before it names only the
  development intermediate, which Developer ID code doesn't satisfy, so `update.sh` refuses it
  and the owner uninstalls, keeping the data, installs it, and recovers. 0.9.0 is private, so
  nobody else pays it; every public release carries the requirement of point 2 from the start.
- **Gatekeeper now checks what a person downloads**, and the scripts defer to it instead of
  refusing every quarantined bundle. A build with `--no-notarize` still installs only without the
  attribute. Notarization is Apple's malware scan, not a review: nothing here calls a notarized
  build safe.
- **A release build needs the network**: the timestamp, the submission and the staple, and the
  owner's stored profile.
- **The owner's local builds keep working beside the release**, since both satisfy the one
  requirement, and so does a grant made to either.
- **A contributor's build is another app.** Signed with their own team, its requirement names
  that team; its runtime admits only their app, and it shares no grant or keychain item with a
  release.
- **A cask's install and uninstall run none of the scripts.** The first launch covers installing
  (point 6). What `uninstall.sh` does, draining the runtime and unregistering the background item
  before the bundle goes, and with `--remove-data` removing the keychain items with the support
  directory, has to come from the cask's own uninstall and zap steps; `spec/storage/layout.md`
  lists what `--remove-data` removes.
- **What changed with it.** `ARCHITECTURE.md` §2.3 and §13.1; `spec/protocol/transport.md`, approval
  channel; `spec/storage/layout.md`, the keychain and installing; `spec/policy/chain.md`, key and
  head; `spec/testing/matrix.md`, `owner-account.md` and `virtual-machines.md`;
  `scripts/sign-lib.sh`, `sign-app.sh`, `build-release.sh`, `bundle-checks.sh`, `install.sh`
  and `update.sh`; `crates/platform-macos/src/peer.rs`, `keychain.rs` and `release.rs`; and the
  app's installation step, `crates/app/src/installation.rs`.
- **Unverified until the certificate exists:** that the enrollment keeps the team, that
  notarization accepts the bundle as signed (the bundled Bash, its source tarball and the Stream
  Deck installer included), that Gatekeeper accepts the stapled archive offline, and that a
  Developer ID release and an Apple Development build reach each other's endpoint on the owner's
  Mac. The scripts' tests use stand-ins for `xcrun`, `spctl` and `codesign`.
