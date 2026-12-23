# Security policy

Overcoil runs commands on your Mac and holds the keys and secrets they use, so reports about its trust boundaries are welcome and taken seriously.

## Reporting a vulnerability

Report it privately through GitHub: on the repository's **Security** tab, choose **Report a vulnerability**. Please don't open a public issue, discussion or pull request for it.

A useful report names the Overcoil version (`overcoil --version`), the macOS version, what you did, what happened and what you expected, and whether it needs a command you approved, another user on the same Mac, or nothing at all.

You'll get an acknowledgement within a week. A fix ships in the next release, and the advisory credits you unless you'd rather it didn't.

## What is in scope

Any way around what [`ARCHITECTURE.md`](ARCHITECTURE.md) §4 promises: a high-risk command, or one your settings ask about, that runs without the approval it needs, a decision that reaches the runtime without the app and Touch ID, a secret that reaches output, logs or another command, a client that acts beyond its grants, or a policy record that can be forged or rolled back.

## What is not

Overcoil is not a sandbox. Every command runs with your own user's permissions, approved or not. A command whose file says `risk: low` runs without approval by default, with the saved secrets and profiles its file names, and with Overcoil's Full Disk Access when its file names a protected folder ([`ARCHITECTURE.md`](ARCHITECTURE.md) §4.3). The label is its author's word, and Overcoil doesn't check it, so anyone who can write to a registered folder can add such a command. The settings `approval.needed_when.access` and `approval.needed_when.always` ask for approval first. What a command itself does, approved or marked low risk, is not a vulnerability in Overcoil.

## How releases are signed

Each release, `v<version>`, is published two ways that hold the same app: `Overcoil-<version>.zip` with its `Overcoil-<version>.zip.sha256` on the GitHub release, and the Homebrew cask `gemovicnemanja/tap/overcoil`, which downloads that zip.

- **The app** is signed with Overcoil's Developer ID Application certificate, notarized by Apple and stapled, so Gatekeeper checks it when it is first opened. Every executable inside it carries an explicit designated requirement naming Overcoil's team, the team in `scripts/signing-team`.
- **The tag** `v<version>` is an annotated tag signed with a release key, an SSH key. `scripts/release-signers` lists the trusted keys in git's allowed signers format: the main key and a backup kept offline. The tag's message ends with the trailers `Overcoil-Release: <version>` and `Overcoil-Zip-SHA256: <hash>`, the zip's SHA-256, so the signature covers the download too.

## How releases are verified

Overcoil keeps itself up to date while the settings file's `auto_update` is on, as it is unless you turn it off ([decision 0046](spec/decisions/0046-keep-overcoil-up-to-date-with-a-built-in-updater.md)). Each night, and when Overcoil opens, it asks this repository for a newer `v<version>` tag and takes it only when:

- the tag is signed by one of the two release keys, SSH keys only the maintainer holds, one of them a backup kept offline, whose public halves the app carries in its bundle (`scripts/release-signers`, copied to `Contents/Resources/update/release-signers`), and the tag names itself;
- the signed tag's own message names the release's zip by its SHA-256, and the downloaded `Overcoil-<version>.zip` matches both that hash and the `.sha256` file published beside it, and the bundle in it names that version;
- the bundle is signed by Overcoil's own team with this copy's designated requirement, and macOS assesses it as notarized. The installed copy judges this with its own sealed `Contents/Resources/update/bundle-checks.sh`, never a script the download brought, once after the download and again just before the swap.

Then it installs it once nothing is running.

What that proves: the holder of a release key published the tag and the zip it names, and the holder of Overcoil's signing identity signed the app, which Apple notarized, so a push to this repository or a release asset from anyone without both installs nothing. What it doesn't prove: that the code is correct or safe, or what the maintainer meant to publish; notarization is Apple's malware scan, not a review. Whoever holds a release key and the signing identity can make every updating Mac install anything. Turning `auto_update` on lets each new release install itself; turn it off to install each release yourself. A way around these checks, such as a release that installs without the key's signature or the team's, is in scope.

### Verifying a release yourself

You can make the same checks by hand. Check the tag's signature against the release keys the app you have carries, and read the hash it names:

```sh
git clone https://github.com/GemovicNemanja/overcoil.git && cd overcoil
git -c gpg.ssh.allowedSignersFile=/Applications/Overcoil.app/Contents/Resources/update/release-signers verify-tag v<version>
git tag -l --format='%(contents:body)' v<version>
```

`verify-tag` prints `Good "git" signature for overcoil-release` (or `overcoil-release-backup`) and exits 0 only when one of those keys signed the tag. Before you have the app, point `gpg.ssh.allowedSignersFile` at the clone's `scripts/release-signers` instead, and compare its keys with a copy you already trust. The last command prints the tag's trailers, among them `Overcoil-Zip-SHA256`.

Check the download against that hash:

```sh
shasum -a 256 Overcoil-<version>.zip
```

The first word it prints must equal the `Overcoil-Zip-SHA256` value.

Check the app's signature and notarization once it is in place:

```sh
spctl -a -vv /Applications/Overcoil.app
codesign -dv --verbose=4 /Applications/Overcoil.app
```

`spctl` must answer `accepted` with `source=Notarized Developer ID`, and `codesign` must show a `Developer ID Application` authority and a `TeamIdentifier` equal to the team in `scripts/signing-team`. Use `~/Applications/Overcoil.app` when that is where the app is.

## Supported versions

Only the latest release receives fixes.
