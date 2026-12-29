# Contributing to Overcoil

Thank you for wanting to help. Overcoil is built by one person, in this repository.

## Issues and discussions are welcome

- **Found a bug?** [Open an issue](https://github.com/GemovicNemanja/overcoil/issues/new/choose) with the bug report form. The Overcoil and macOS versions, what you did and what happened are what make it fixable.
- **An idea, a question or a workflow to share?** Start a [discussion](https://github.com/GemovicNemanja/overcoil/discussions).
- **Before you post anything,** take out what is private: secrets, names, email addresses, paths in your home folder, and output that shows other people's data. Issues and discussions are public.
- **A security problem?** Report it privately, as [`SECURITY.md`](SECURITY.md) describes, and never in a public issue.

## Pull requests are not accepted

Code contributions aren't accepted, and a pull request from outside is closed without a review. The pull requests here are the maintainer's own, so you can follow the work as it happens. If code helps explain a bug or an idea, fork the repository and link your branch from the issue or discussion. It is read on GitHub, never checked out, built or run, so say in words what it shows.

## Building from source

Most people install the released app, as [INSTALL.md](INSTALL.md) describes. Build it yourself to read the code at work, check a bug against a change, or run your own copy.

### What you need

- **A Mac with Apple silicon and macOS 15 or later.**
- **Xcode**, the full app, not only the Command Line Tools: the build runs `xcodebuild`, and the app's Icon Composer icon needs Xcode 26 or later.
- **`rustup`**, from [rustup.rs](https://rustup.rs). `rust-toolchain.toml` pins the toolchain, which `cargo` installs by itself the first time it runs in the repository.
- **Node.js 24**, for the Stream Deck plugin's tests and installer, and `make`.
- **A clone of the repository**, not a ZIP download: the build number counts the commits, and the release folder is named after the commit.
- **A signing certificate of your own** for a build you install: an Apple Development certificate, which a free Apple Account can make in Xcode (Settings, Accounts, Manage Certificates, the + button), or a Developer ID Application certificate.
- **A network connection** for the first build, which downloads the Rust crates and the GNU Bash sources.

```sh
make check   # formatting, lints and every test the Linux CI runs
make build   # the Rust workspace
make app     # an unsigned bundle, to check the build; it doesn't run as Overcoil
make help    # every target
```

### Build and install your own copy

1. **Find your signing identity and its team ID.** `security find-identity -v -p codesigning` lists your identities; each line ends with a name in quotes, such as `"Apple Development: <you> (<id>)"`. The ID in parentheses is the certificate's, not the team's. The team ID, ten capital letters and digits, is the value after `OU=` in:

   ```sh
   security find-certificate -c "Apple Development: <you> (<id>)" -p | openssl x509 -noout -subject
   ```

2. **Put your team ID in `scripts/signing-team`**, in place of the one line that isn't a comment. Every executable is signed for that one team, and the signing scripts refuse a certificate of any other ([decision 0003](spec/decisions/0003-pin-the-designated-requirement-to-the-team.md)). The checkout now differs from its commit, so the release folder's name ends in `-dirty`; commit the change on a local branch for the plain name.

3. **Build the pinned GNU Bash once** with `make bash`. It downloads Bash and its official patches from ftp.gnu.org, checks every file against `scripts/bash-sources.sha256` before extracting anything, and builds it into `target/bash/dist/` with its license and source ([decision 0006](spec/decisions/0006-bundle-a-pinned-bash-built-from-source.md)).

4. **Build, sign and package the release.** With an Apple Development certificate, build it without notarizing:

   ```sh
   OC_SIGN_IDENTITY="Apple Development: <you> (<id>)" make release NOTARIZE=no
   ```

   With a Developer ID Application certificate, `make release` also notarizes and staples it; set `OC_NOTARY_PROFILE` to the keychain profile `xcrun notarytool store-credentials` saved. Either way, it checks the certificate's team against `scripts/signing-team` before building anything, signs the bundled Bash, the command-line tool, the runtime helper and the app, verifies them, and packages the result in `dist/Overcoil-<commit>/` with `install.sh`, `update.sh` and `uninstall.sh` beside it. Its last line, `packaged <folder>`, names the folder.

5. **Install it** with `dist/Overcoil-<commit>/install.sh`, which checks the bundle, copies it to `/Applications`, or to `~/Applications` when you can't write to `/Applications` (`--to` picks either), and links the command-line tool at `~/.local/bin/overcoil` (`--bin <folder>`, or `--no-link` for none). It refuses while either folder already holds Overcoil. Then open `Overcoil.app` from that folder and follow setup.

To update your copy, build a newer commit, quit Overcoil, and run the new folder's `update.sh`. It needs a newer version than the installed one. To remove it, quit Overcoil and run `uninstall.sh`, with `--remove-data` to delete its data as well.

### Your build is a separate app

To macOS, a build signed by your team is a different app from the released one, whose team is Overcoil's:

- It shares no Full Disk Access grant, saved secret or keychain item with a released copy.
- `install.sh` never replaces an installed Overcoil, and `update.sh` refuses a bundle whose team isn't the installed copy's. To switch between your build and a released copy, uninstall one before installing the other. A copy of another team can't read the keychain items the first one left, so keeping the data means Overcoil starts in lockdown until you recover it in the app, and you give approvals, secrets and Full Disk Access again. Uninstalling with `--remove-data`, or `brew uninstall --zap --cask overcoil`, starts clean instead.
- Its updater carries the same release keys as a released copy, so it finds and checks each newer release, and then refuses to install it with "Not signed and notarized as this copy", since the released app isn't signed by your team. Set `auto_update: false` in its settings file.

### Build troubleshooting

Script messages start with the script's name, such as `build-release:`, `build-bash:`, `embed-executables:`, `version:`, `sign:` or `install:`.

| You see | Cause | Fix |
|---|---|---|
| `xcode-select: error: tool 'xcodebuild' requires Xcode, but active developer directory '/Library/Developer/CommandLineTools' is a command line tools instance` | Only the Command Line Tools are selected. | Install Xcode, open it once, then `sudo xcode-select -s /Applications/Xcode.app/Contents/Developer`. |
| `embed-executables: <bundle>/Contents/Resources/AppIcon.icns is missing; the app's AppIcon.icon compiles it before this phase` | This Xcode doesn't compile Icon Composer's `.icon` format. | Install Xcode 26 or later and select it. |
| `cargo: command not found` or `node: command not found` | `rustup` or Node.js isn't installed, or isn't on your `PATH`. | Install it and open a new terminal. |
| `version: the build number is the commit count, which needs a git checkout at <folder>` | The source came without its `.git` folder. | Build from a `git clone`. |
| `build-bash: could not download <url>` | No network, or ftp.gnu.org didn't answer. | Run `make bash` again; files already downloaded are kept. |
| `build-bash: a source file does not match <repository>/scripts/bash-sources.sha256` | A download was cut short or altered. Nothing was extracted. | Delete `target/bash/sources/` and run `make bash` again. |
| `build-bash: configure failed; see <log>` or `build-bash: make failed; see <log>` | The compiler or SDK failed. | Fix what the log names, usually Xcode's selection. |
| `build-release: <repository>/target/bash/dist holds no built Bash; run make bash first` | Every release carries the pinned Bash. | Run `make bash`. |
| `OC_SIGN_IDENTITY: set OC_SIGN_IDENTITY to the Developer ID Application or Apple Development identity name` | `make release` ran without an identity. There is no unsigned or ad-hoc default. | Set `OC_SIGN_IDENTITY` on the same line, as in step 4. |
| `sign: no team identifier in the certificate for <identity>` | No certificate matches the name, or it is mistyped. | Copy the name from `security find-identity -v -p codesigning` exactly. |
| `sign: the certificate for <identity> is team <yours>, not the frozen team <other> in scripts/signing-team` | `scripts/signing-team` still holds another team. | Put your team ID in it, as in step 2. |
| `build-release: notarization takes a Developer ID Application identity, and <identity> is an Apple Development one; use --no-notarize to build without notarizing` | Only Developer ID builds can be notarized. | Add `NOTARIZE=no`, as in step 4. |
| `sign: codesign failed or did not finish for <path> (status <n>)` | `codesign` failed, or waited more than 60 seconds for your keychain password. | Run the build again and answer the keychain prompt, or unlock the keychain with `security unlock-keychain ~/Library/Keychains/login.keychain-db`. |
| `install: <folder>/Overcoil.app already exists; update it with update.sh, or run uninstall.sh first` | `install.sh` never replaces an installation. | Use `update.sh` for a newer build of your team, or uninstall first, as above. |

[`ARCHITECTURE.md`](ARCHITECTURE.md) explains how Overcoil works, [`AGENTS.md`](AGENTS.md) the rules the work and the code are held to, and [`spec/`](spec/README.md) the contracts the code implements.

## Code of conduct

Be kind and assume good faith. Harassment, insults and personal attacks get a comment removed and its author blocked from the repository.
