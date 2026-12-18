//! The release build, `scripts/build-release.sh`, against a disposable copy of the repository's
//! scripts in a git checkout of its own. Every tool it calls that builds, signs, notarizes or
//! asks Gatekeeper (`uname`, `cargo`, `xcodebuild`, `plutil`, `security`, `openssl`, `codesign`,
//! `xcrun`, `spctl`, `ditto`, `zipinfo`, `sw_vers`, `rustc`) is a fake earlier on `PATH` that
//! records its call, and the build's own helpers (`pack-stream-deck.sh`, `macos-bindings.sh`,
//! `forget-builds.sh`) are fakes in the copy, so nothing here compiles, signs, submits, staples
//! or registers anything, and the tests run on Linux as on macOS. `git` and `shasum` are the
//! real ones. A real notarized release is the owner's, with the Developer ID certificate and the
//! notary profile (decision 0047).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod build {
    use super::*;

    pub const TEAM: &str = "ABCDE12345";
    pub const VERSION: &str = "1.2.3";
    pub const PROFILE: &str = "overcoil-notary";
    pub const DEVELOPER_ID: &str = "Developer ID Application: Someone (ABCDE12345)";
    pub const DEVELOPMENT: &str = "Apple Development: someone@example.com (FGHIJ67890)";

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    fn executable(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        overcoil_fixtures::executable::write(path, text, 0o755).unwrap();
    }

    /// The fakes. Each appends its name and arguments to `$FAKE_LOG` and behaves as the
    /// variables the test sets say.
    const FAKES: &[(&str, &str)] = &[
        ("uname", "echo Darwin\n"),
        ("cargo", "echo \"cargo $*\" >> \"$FAKE_LOG\"\n"),
        ("sw_vers", "echo 27.0\n"),
        ("rustc", "echo 'rustc 1.98.0'\n"),
        // Builds the Release bundle where the build asks for it, carrying the version the
        // checkout names and every resource but the one `$FAKE_OMIT` names.
        (
            "xcodebuild",
            r#"[ "$1" = -version ] && { echo "Xcode 27.0"; echo "Build version 27A1"; exit 0; }
echo "xcodebuild $*" >> "$FAKE_LOG"
for argument in "$@"; do
  case "$argument" in CONFIGURATION_BUILD_DIR=*) dir="${argument#CONFIGURATION_BUILD_DIR=}" ;; esac
done
app="$dir/Overcoil.app/Contents"
plist="<plist><dict><key>CFBundleShortVersionString</key><string>$FAKE_VERSION</string></dict></plist>"
mkdir -p "$app/MacOS" "$app/Helpers" "$app/Resources/bash" \
  "$app/Library/LoginItems/OvercoilRuntime.app/Contents/MacOS"
echo "$plist" > "$app/Info.plist"
echo "$plist" > "$app/Library/LoginItems/OvercoilRuntime.app/Contents/Info.plist"
for file in MacOS/Overcoil Helpers/overcoil Resources/bash/bash \
  Library/LoginItems/OvercoilRuntime.app/Contents/MacOS/OvercoilRuntime; do
  printf '#!/bin/sh\nexit 0\n' > "$app/$file"
  chmod 755 "$app/$file"
done
echo plugin > "$app/Resources/Overcoil.streamDeckPlugin"
for file in THIRD_PARTY_NOTICES.md LICENSE.md NOTICE; do
  [ "$file" = "${FAKE_OMIT:-}" ] || echo "$file" > "$app/Resources/$file"
done
"#,
        ),
        (
            "plutil",
            r#"[ "$1" = -extract ] && [ "$3" = raw ] || exit 64
perl -0777 -ne 'print "$1\n" if /<key>\Q'"$2"'\E<\/key>\s*<string>([^<]*)<\/string>/' "$6"
"#,
        ),
        (
            "security",
            r#"echo "security $*" >> "$FAKE_LOG"
[ "$1" = find-certificate ] || exit 64
echo "-----BEGIN CERTIFICATE-----"
echo "-----END CERTIFICATE-----"
"#,
        ),
        // The certificate's subject, as macOS's LibreSSL prints it, with the common name the
        // identity names and the team `FAKE_CERT_TEAM` gives, the frozen one unless set.
        (
            "openssl",
            r#"cat > /dev/null
echo "subject= /UID=FAKEUID/CN=$OC_SIGN_IDENTITY/OU=${FAKE_CERT_TEAM:-$FAKE_TEAM}/O=Someone/C=US"
"#,
        ),
        // Signing records the call. Reading a signature gives the team and, for `-r-`, the
        // requirement the code was signed with, which the fake keeps beside the code.
        (
            "codesign",
            r#"echo "codesign $*" >> "$FAKE_LOG"
target="${!#}"
if [ "$1" = --force ]; then
  while [ $# -gt 0 ]; do
    case "$1" in --requirements) requirement="${2#=designated => }"; shift ;; esac
    shift
  done
  echo "$requirement" > "$target.requirement"
  exit 0
fi
case "$1" in
  --verify) exit 0 ;;
  -d)
    if [ "$2" = "-r-" ]; then
      echo "designated => $(cat "$target.requirement")" >&2
    else
      echo "TeamIdentifier=$FAKE_TEAM" >&2
    fi ;;
  *) exit 64 ;;
esac
"#,
        ),
        // notarytool answers as Apple would with `FAKE_NOTARY_STATUS`, Accepted unless set; the
        // stapler's two steps end as `FAKE_STAPLE_EXIT` and `FAKE_VALIDATE_EXIT` say.
        (
            "xcrun",
            r#"echo "xcrun $*" >> "$FAKE_LOG"
case "$1 $2" in
  "notarytool submit")
    printf '{"id":"fake-submission-1","message":"Processing complete","status":"%s"}\n' "${FAKE_NOTARY_STATUS:-Accepted}" ;;
  "stapler staple") exit "${FAKE_STAPLE_EXIT:-0}" ;;
  "stapler validate") exit "${FAKE_VALIDATE_EXIT:-0}" ;;
  *) exit 64 ;;
esac
"#,
        ),
        // Gatekeeper accepts, as a notarized Developer ID unless `FAKE_SPCTL_SOURCE` names
        // another source, or rejects with `FAKE_GATEKEEPER_REJECTS`.
        (
            "spctl",
            r#"echo "spctl $*" >> "$FAKE_LOG"
if [ -n "${FAKE_GATEKEEPER_REJECTS:-}" ]; then echo "${!#}: rejected" >&2; exit 3; fi
echo "${!#}: accepted" >&2
echo "source=${FAKE_SPCTL_SOURCE:-Notarized Developer ID}" >&2
"#,
        ),
        // A copy is a copy. An archive is the list of the paths it holds, which `zipinfo -1`
        // reads back, with an entry beside the bundle when `FAKE_ZIP_EXTRA` is set.
        (
            "ditto",
            r#"echo "ditto $*" >> "$FAKE_LOG"
if [ "$1" = -c ]; then
  [ "$2" = -k ] && [ "$3" = --keepParent ] || exit 64
  (cd "$(dirname "$4")" && find "$(basename "$4")") > "$5"
  [ -z "${FAKE_ZIP_EXTRA:-}" ] || echo "__MACOSX/._Overcoil.app" >> "$5"
  exit 0
fi
cp -R "$1" "$2"
"#,
        ),
        (
            "zipinfo",
            r#"echo "zipinfo $*" >> "$FAKE_LOG"
[ "$1" = -1 ] || exit 64
cat "$2"
"#,
        ),
    ];

    /// The repository's own helpers the build starts by path, each recording its call.
    const HELPERS: &[&str] = &[
        "pack-stream-deck.sh",
        "macos-bindings.sh",
        "forget-builds.sh",
    ];

    /// The real scripts the build runs or sources, and those it packages.
    const SCRIPTS: &[&str] = &[
        "build-release.sh",
        "sign-lib.sh",
        "sign-app.sh",
        "bundle-checks.sh",
        "version.sh",
        "install.sh",
        "update.sh",
        "uninstall.sh",
    ];

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// A checkout holding the build's scripts, the fakes beside it, removed when dropped.
    pub struct Checkout {
        pub dir: PathBuf,
        pub repo: PathBuf,
        pub fakes: PathBuf,
        pub log: PathBuf,
        pub env: Vec<(String, String)>,
    }

    impl Checkout {
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-release-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&dir);
            let repo = dir.join("repo");
            let fakes = dir.join("fakes");
            for (name, body) in FAKES {
                executable(&fakes.join(name), &format!("#!/usr/bin/env bash\n{body}"));
            }
            for script in SCRIPTS {
                let text = fs::read_to_string(repo_root().join("scripts").join(script)).unwrap();
                executable(&repo.join("scripts").join(script), &text);
            }
            for helper in HELPERS {
                executable(
                    &repo.join("scripts").join(helper),
                    &format!("#!/usr/bin/env bash\necho \"{helper} $*\" >> \"$FAKE_LOG\"\n"),
                );
            }
            fs::write(
                repo.join("scripts/signing-team"),
                format!("# the frozen team\n{TEAM}\n"),
            )
            .unwrap();
            fs::write(
                repo.join("Cargo.toml"),
                format!("[workspace.package]\nversion = \"{VERSION}\"\n"),
            )
            .unwrap();
            for file in ["THIRD_PARTY_NOTICES.md", "LICENSE.md", "NOTICE"] {
                fs::write(repo.join(file), format!("{file}\n")).unwrap();
            }
            fs::write(repo.join(".gitignore"), "/dist/\n/target/\n").unwrap();
            let bash = repo.join("target/bash/dist");
            executable(&bash.join("bash"), "#!/bin/sh\nexit 0\n");
            fs::write(bash.join("COPYING"), "license\n").unwrap();
            fs::create_dir_all(bash.join("source")).unwrap();
            for args in [
                &["init", "-q"][..],
                &["add", "."][..],
                &["commit", "-q", "-m", "a release"][..],
            ] {
                // Only these variables: a git hook's GIT_DIR or GIT_INDEX_FILE, inherited, would
                // point the commands at the repository whose commit runs the tests.
                let status = Command::new("git")
                    .env_clear()
                    .env("PATH", "/usr/bin:/bin")
                    .env("HOME", &dir)
                    .args([
                        "-c",
                        "user.name=Someone",
                        "-c",
                        "user.email=someone@example.com",
                    ])
                    .args([
                        "-c",
                        "commit.gpgsign=false",
                        "-c",
                        "core.hooksPath=/dev/null",
                    ])
                    .args(args)
                    .current_dir(&repo)
                    .status()
                    .unwrap();
                assert!(status.success(), "git {args:?}");
            }
            let log = dir.join("log");
            fs::write(&log, "").unwrap();
            Self {
                dir,
                repo,
                fakes,
                log,
                env: vec![
                    ("FAKE_TEAM".to_owned(), TEAM.to_owned()),
                    ("FAKE_VERSION".to_owned(), VERSION.to_owned()),
                    ("OC_SIGN_IDENTITY".to_owned(), DEVELOPER_ID.to_owned()),
                    ("OC_NOTARY_PROFILE".to_owned(), PROFILE.to_owned()),
                ],
            }
        }

        pub fn set(&mut self, name: &str, value: &str) {
            self.env.retain(|(set, _)| set != name);
            self.env.push((name.to_owned(), value.to_owned()));
        }

        pub fn unset(&mut self, name: &str) {
            self.env.retain(|(set, _)| set != name);
        }

        /// Runs the build with the fakes first on `PATH`.
        pub fn build(&self, args: &[&str]) -> Output {
            let mut command = Command::new(self.repo.join("scripts/build-release.sh"));
            command
                .args(args)
                .env_clear()
                .env("HOME", &self.dir)
                .env("PATH", format!("{}:/usr/bin:/bin", self.fakes.display()))
                .env("FAKE_LOG", &self.log);
            for (name, value) in &self.env {
                command.env(name, value);
            }
            command.output().unwrap()
        }

        pub fn calls(&self) -> Vec<String> {
            fs::read_to_string(&self.log)
                .unwrap()
                .lines()
                .map(|line| line.replace(&self.repo.display().to_string(), "<repo>"))
                .collect()
        }

        pub fn dist(&self) -> PathBuf {
            self.repo.join("dist")
        }

        pub fn zip(&self) -> PathBuf {
            self.dist().join(format!("Overcoil-{VERSION}.zip"))
        }

        /// The packaged release folder, `dist/Overcoil-<commit>`, when there is one.
        pub fn package(&self) -> Option<PathBuf> {
            fs::read_dir(self.dist())
                .ok()?
                .map(|entry| entry.unwrap().path())
                .find(|path| {
                    path.is_dir()
                        && path
                            .file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with("Overcoil-")
                })
        }

        /// The packaged `BUILD` record's lines.
        pub fn record(&self) -> Vec<String> {
            fs::read_to_string(self.package().unwrap().join("BUILD"))
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// The text `scripts/bundle-checks.sh`'s `requirement_for` gives the identifier.
        pub fn requirement(&self, identifier: &str) -> String {
            let output = Command::new("bash")
                .args(["-c", ". \"$1\"; requirement_for \"$2\" \"$3\"", "bash"])
                .arg(self.repo.join("scripts/bundle-checks.sh"))
                .args([identifier, TEAM])
                .output()
                .unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout).unwrap()
        }
    }

    impl Drop for Checkout {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub fn stderr(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    pub fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
}

use build::*;

/// The calls of one tool, in order.
fn calls_of(calls: &[String], tool: &str) -> Vec<String> {
    calls
        .iter()
        .filter(|call| call.starts_with(&format!("{tool} ")))
        .cloned()
        .collect()
}

#[test]
fn a_release_is_signed_with_a_timestamp_notarized_stapled_and_archived() {
    let checkout = Checkout::new();
    let output = checkout.build(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let calls = checkout.calls();

    // Each executable is signed once, innermost first, with a secure timestamp and the one
    // requirement bundle-checks.sh writes for its identifier.
    let signed = calls_of(&calls, "codesign")
        .into_iter()
        .filter(|call| call.starts_with("codesign --force "))
        .collect::<Vec<_>>();
    assert_eq!(signed.len(), 4, "{calls:?}");
    for (call, identifier) in signed.iter().zip([
        "dev.overcoil.bash",
        "dev.overcoil.cli",
        "dev.overcoil.runtime",
        "dev.overcoil.app",
    ]) {
        assert!(
            call.starts_with("codesign --force --options runtime --timestamp --sign "),
            "{call}"
        );
        assert!(
            call.contains(&format!(
                "--identifier {identifier} --requirements =designated => {} ",
                checkout.requirement(identifier)
            )),
            "{call}"
        );
    }

    // The signed bundle is submitted under the owner's profile and waited for, then stapled,
    // validated and assessed, before anything is packaged.
    let build_app = "<repo>/dist/build/Overcoil.app";
    let order = [
        format!("ditto -c -k --keepParent {build_app} <repo>/dist/notarization/Overcoil.zip"),
        format!(
            "xcrun notarytool submit <repo>/dist/notarization/Overcoil.zip --wait --timeout 1h --keychain-profile {PROFILE} --output-format json"
        ),
        format!("xcrun stapler staple {build_app}"),
        format!("xcrun stapler validate {build_app}"),
        format!("spctl --assess --type execute -vv {build_app}"),
    ];
    let mut at = 0;
    for expected in &order {
        let found = calls[at..]
            .iter()
            .position(|call| call == expected)
            .unwrap_or_else(|| panic!("{expected} not after {at}: {calls:?}"));
        at += found + 1;
    }
    let packaged = calls
        .iter()
        .position(|call| {
            call.starts_with("ditto <repo>/dist/build/Overcoil.app <repo>/dist/Overcoil-")
        })
        .unwrap();
    assert!(packaged > at - 1, "{calls:?}");
    assert!(
        !checkout.dist().join("notarization").exists(),
        "the submission's archive is removed"
    );

    // The archive holds only the bundle, and its SHA-256 is in the .sha256 file in shasum's
    // form and on the BUILD record's zip line, after the notarized line, after team. Both files
    // are in the package, which publishing reads, and the same files are in dist/.
    let package = checkout.package().unwrap();
    let name = format!("Overcoil-{VERSION}.zip");
    let zip = package.join(&name);
    let sha256 = overcoil_fixtures::sha256_hex(&fs::read(&zip).unwrap());
    assert_eq!(
        fs::read_to_string(package.join(format!("{name}.sha256"))).unwrap(),
        format!("{sha256}  {name}\n")
    );
    {
        use std::os::unix::fs::MetadataExt;
        for file in [name.clone(), format!("{name}.sha256")] {
            assert_eq!(
                fs::metadata(checkout.dist().join(&file)).unwrap().ino(),
                fs::metadata(package.join(&file)).unwrap().ino(),
                "{file} in dist/ is the package's"
            );
        }
    }
    assert_eq!(checkout.zip(), checkout.dist().join(&name));
    let package_name = package.file_name().unwrap().to_string_lossy().into_owned();
    assert!(
        calls.contains(&format!(
            "ditto -c -k --keepParent <repo>/dist/{package_name}/Overcoil.app <repo>/dist/{package_name}/{name}"
        )),
        "{calls:?}"
    );
    let record = checkout.record();
    let keys: Vec<&str> = record
        .iter()
        .map(|line| line.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "version",
            "build",
            "commit",
            "team",
            "notarized",
            "zip",
            "built",
            "macos",
            "xcode",
            "rust"
        ]
    );
    assert_eq!(record[0], format!("version {VERSION}"));
    assert_eq!(record[3], format!("team {TEAM}"));
    assert_eq!(record[4], "notarized yes");
    assert_eq!(record[5], format!("zip Overcoil-{VERSION}.zip {sha256}"));
    for packaged in [
        "Overcoil.app",
        "install.sh",
        "update.sh",
        "uninstall.sh",
        "bundle-checks.sh",
        "signing-team",
        "THIRD_PARTY_NOTICES.md",
        "LICENSE.md",
        "NOTICE",
    ] {
        assert!(package.join(packaged).exists(), "{packaged}");
    }
    assert!(
        stdout(&output).contains(&format!("SHA-256 {sha256}, notarized yes")),
        "{}",
        stdout(&output)
    );
}

#[test]
fn without_notarizing_an_apple_development_build_is_archived_and_says_so() {
    let mut checkout = Checkout::new();
    checkout.set("OC_SIGN_IDENTITY", DEVELOPMENT);
    checkout.unset("OC_NOTARY_PROFILE");
    let output = checkout.build(&["--no-notarize"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let calls = checkout.calls();
    assert!(calls_of(&calls, "xcrun").is_empty(), "{calls:?}");
    assert!(calls_of(&calls, "spctl").is_empty(), "{calls:?}");
    // A release is signed with a timestamp whichever certificate signs it.
    assert!(
        calls
            .iter()
            .filter(|call| call.starts_with("codesign --force "))
            .all(|call| call.contains(" --timestamp --sign ")),
        "{calls:?}"
    );
    let record = checkout.record();
    assert_eq!(record[4], "notarized no");
    let sha256 = overcoil_fixtures::sha256_hex(&fs::read(checkout.zip()).unwrap());
    assert_eq!(record[5], format!("zip Overcoil-{VERSION}.zip {sha256}"));
}

/// Variables a case sets, or unsets with `None`.
type Settings = &'static [(&'static str, Option<&'static str>)];

#[test]
fn a_wrong_identity_or_a_missing_profile_is_refused_before_anything_is_built() {
    let cases: &[(Settings, &[&str], &str)] = &[
        (
            &[("OC_SIGN_IDENTITY", Some(DEVELOPMENT))],
            &[],
            "notarization takes a Developer ID Application identity",
        ),
        (&[("OC_NOTARY_PROFILE", None)], &[], "set OC_NOTARY_PROFILE"),
        (
            &[("FAKE_CERT_TEAM", Some("ZZZZZ99999"))],
            &["--no-notarize"],
            "is team ZZZZZ99999, not the frozen team ABCDE12345",
        ),
        (
            &[(
                "OC_SIGN_IDENTITY",
                Some("Apple Distribution: Someone (ABCDE12345)"),
            )],
            &["--no-notarize"],
            "neither a Developer ID Application nor an Apple Development certificate",
        ),
        (&[("OC_SIGN_IDENTITY", None)], &[], "set OC_SIGN_IDENTITY"),
    ];
    for (settings, args, says) in cases {
        let mut checkout = Checkout::new();
        for (name, value) in *settings {
            match value {
                Some(value) => checkout.set(name, value),
                None => checkout.unset(name),
            }
        }
        let output = checkout.build(args);
        assert_eq!(output.status.code(), Some(1), "{says}");
        assert!(
            stderr(&output).contains(says),
            "{says}: {}",
            stderr(&output)
        );
        let calls = checkout.calls();
        assert!(calls_of(&calls, "cargo").is_empty(), "{says}: {calls:?}");
        assert!(!checkout.dist().exists(), "{says}");
    }
    for bad in [&["--notarize"][..], &["--no-notarize", "--unsigned"][..]] {
        assert_eq!(Checkout::new().build(bad).status.code(), Some(2), "{bad:?}");
    }
}

#[test]
fn a_submission_apple_refuses_or_a_ticket_that_does_not_hold_packages_nothing() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "FAKE_NOTARY_STATUS",
            "Invalid",
            "Apple did not accept the submission fake-submission-1",
        ),
        ("FAKE_STAPLE_EXIT", "1", "could not be stapled"),
        ("FAKE_VALIDATE_EXIT", "65", "does not validate"),
        (
            "FAKE_GATEKEEPER_REJECTS",
            "1",
            "Gatekeeper rejects the stapled",
        ),
        (
            "FAKE_SPCTL_SOURCE",
            "Unnotarized Developer ID",
            "not as a notarized Developer ID",
        ),
    ];
    for (name, value, says) in cases {
        let mut checkout = Checkout::new();
        checkout.set(name, value);
        let output = checkout.build(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            stderr(&output).contains(says),
            "{name}: {}",
            stderr(&output)
        );
        assert!(checkout.package().is_none(), "{name}: nothing is packaged");
        assert!(!checkout.zip().exists(), "{name}: nothing is archived");
    }
    // A refusal names the command that says why.
    let mut checkout = Checkout::new();
    checkout.set("FAKE_NOTARY_STATUS", "Invalid");
    let output = checkout.build(&[]);
    assert!(
        stderr(&output).contains("xcrun notarytool log fake-submission-1"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_archive_holding_more_than_the_bundle_is_refused() {
    let mut checkout = Checkout::new();
    checkout.set("FAKE_ZIP_EXTRA", "1");
    let output = checkout.build(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("holds more than Overcoil.app at its top"),
        "{}",
        stderr(&output)
    );
    assert!(!checkout.zip().exists());
}

/// A bundle without the third-party notices, the license or its notice packages nothing, since
/// every copy carries them.
#[test]
fn a_bundle_missing_a_notice_or_the_license_is_refused() {
    for (omitted, refusal) in [
        (
            "THIRD_PARTY_NOTICES.md",
            "the bundle carries no third-party notices",
        ),
        ("LICENSE.md", "the bundle carries no LICENSE.md"),
        ("NOTICE", "the bundle carries no NOTICE"),
    ] {
        let mut checkout = Checkout::new();
        checkout.set("FAKE_OMIT", omitted);
        let output = checkout.build(&[]);
        assert_eq!(output.status.code(), Some(1), "{omitted}");
        assert!(stderr(&output).contains(refusal), "{}", stderr(&output));
        assert!(checkout.package().is_none(), "{omitted}");
        assert!(!checkout.zip().exists(), "{omitted}");
    }
}
