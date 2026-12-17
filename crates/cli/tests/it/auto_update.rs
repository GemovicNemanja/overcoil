//! The updater's check (`scripts/auto-update.sh`, `spec/scheduling/auto-update.md`'s outcomes)
//! against a disposable public repository, release folder and installed bundle. Git, `ssh-keygen`,
//! `shasum`, `zip` and `unzip` are the real ones, so a tag's signature is verified as on a Mac,
//! against a throwaway key; `curl` is a fake that serves the release folder for the address the
//! check asks for, and `ditto`, `plutil` and `df` are fakes in the world's own folder first on
//! `PATH`, so nothing reaches the network or installs anything, and the tests run on Linux as on
//! macOS.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod world {
    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// Where the fake `curl` serves the release folder from.
    pub const RELEASES: &str = "https://releases.example/download";

    pub fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    /// The fakes: `curl` serves `$FAKE_RELEASES` for addresses under `RELEASES` and logs each,
    /// `ditto -x -k` unzips, `plutil` reads a property list's version, and `df` reports the free
    /// space `$FAKE_LOG.free` holds, plenty without it.
    const FAKES: &[(&str, &str)] = &[
        (
            "curl",
            r#"out=""; url=""
while [ $# -gt 0 ]; do
  case "$1" in
    --output) out="$2"; shift 2 ;;
    --proto|--max-time) shift 2 ;;
    -*) shift ;;
    *) url="$1"; shift ;;
  esac
done
echo "curl $url" >> "$FAKE_LOG"
case "$url" in https://releases.example/download/*) ;; *) exit 6 ;; esac
file="$FAKE_RELEASES/${url#https://releases.example/download/}"
[ -f "$file" ] || exit 22
cp "$file" "$out"
"#,
        ),
        (
            "ditto",
            "[ \"$1\" = -x ] && [ \"$2\" = -k ] || exit 64\nunzip -q \"$3\" -d \"$4\"\n",
        ),
        (
            "plutil",
            r#"value="$(perl -0777 -ne 'print $1 if /<key>\Q'"$2"'\E<\/key>\s*<string>([^<]*)<\/string>/' "$6" 2>/dev/null)"
[ -n "$value" ] || exit 1
echo "$value"
"#,
        ),
        (
            "df",
            "echo 'Filesystem 1024-blocks Used Available Capacity Mounted'\n\
             echo \"/dev/disk 100 1 $(cat \"$FAKE_LOG.free\" 2>/dev/null || echo 999999999) 1% /\"\n",
        ),
    ];

    pub fn git_in(dir: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Publisher")
            .env("GIT_AUTHOR_EMAIL", "publisher@example.com")
            .env("GIT_COMMITTER_NAME", "Publisher")
            .env("GIT_COMMITTER_EMAIL", "publisher@example.com")
            .output()
            .unwrap()
    }

    pub fn ok(output: Output) -> String {
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn plist(version: &str) -> String {
        format!(
            "<plist><dict><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>\n"
        )
    }

    pub struct World {
        pub dir: PathBuf,
        pub home: PathBuf,
        pub public: PathBuf,
        pub releases: PathBuf,
        pub app: PathBuf,
        pub staged: PathBuf,
        pub tags: PathBuf,
        pub signers: PathBuf,
        pub outcome: PathBuf,
        pub log: PathBuf,
        bin: PathBuf,
    }

    impl World {
        /// A public repository with release 1.2.3, tagged and signed with the release key, and
        /// an installed bundle of 1.2.3 whose release key is that key.
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-auto-update-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&dir);
            let home = dir.join("home");
            let bin = dir.join("bin");
            fs::create_dir_all(&bin).unwrap();
            for (name, body) in FAKES {
                overcoil_fixtures::executable::write(
                    &bin.join(name),
                    &format!("#!/bin/bash\n{body}"),
                    0o755,
                )
                .unwrap();
            }
            let world = Self {
                public: dir.join("public"),
                releases: dir.join("releases"),
                app: dir.join("Applications/Overcoil.app"),
                staged: home.join("Library/Caches/Overcoil/staged"),
                tags: home.join("Library/Caches/Overcoil/tags.git"),
                signers: dir.join("release-signers"),
                outcome: dir.join("outcome.json"),
                log: dir.join("log"),
                home,
                bin,
                dir,
            };
            fs::create_dir_all(&world.home).unwrap();
            fs::write(&world.log, "").unwrap();
            world.key("release-key");
            world.key("other-key");
            world.key("backup-key");
            fs::write(
                &world.signers,
                format!(
                    "# The release keys.\novercoil-release namespaces=\"git\" {}\n\
                     overcoil-release-backup namespaces=\"git\" {}\n",
                    world.public_key("release-key"),
                    world.public_key("backup-key")
                ),
            )
            .unwrap();
            fs::create_dir_all(world.app.join("Contents")).unwrap();
            world.installed("1.2.3");
            fs::create_dir_all(&world.public).unwrap();
            ok(git_in(
                &world.public,
                &["init", "--quiet", "--initial-branch=main"],
            ));
            world.release("1.2.3", Some("release-key"));
            world
        }

        fn key(&self, name: &str) {
            let output = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "a test key", "-f"])
                .arg(self.dir.join(name))
                .output()
                .unwrap();
            ok(output);
        }

        fn public_key(&self, name: &str) -> String {
            fs::read_to_string(self.dir.join(format!("{name}.pub")))
                .unwrap()
                .trim()
                .to_owned()
        }

        pub fn installed(&self, version: &str) {
            fs::write(self.app.join("Contents/Info.plist"), plist(version)).unwrap();
        }

        /// Commits release `version`, tags it `v<version>`, signed with `key` or unsigned, and
        /// puts its zip, holding a bundle of `version`, and the zip's checksum in the release
        /// folder.
        pub fn release(&self, version: &str, key: Option<&str>) {
            self.commit(&format!("Overcoil {version}\n"));
            self.asset(version, version);
            self.tag(version, key);
        }

        pub fn commit(&self, message: &str) {
            ok(git_in(
                &self.public,
                &["commit", "--quiet", "--allow-empty", "-m", message],
            ));
        }

        /// Tags `v<version>` with the message the publishing script writes: its title, the
        /// release trailer and, when the release folder holds the zip, the zip's hash.
        pub fn tag(&self, version: &str, key: Option<&str>) {
            let mut message = format!("Overcoil {version}\n\nOvercoil-Release: {version}\n");
            if let Some(hash) = self.zip_hash(version) {
                message.push_str(&format!("Overcoil-Zip-SHA256: {hash}\n"));
            }
            self.tag_with(version, key, &message);
        }

        /// The SHA-256 of the release folder's zip for `version`, when there is one.
        pub fn zip_hash(&self, version: &str) -> Option<String> {
            let zip = self
                .releases
                .join(format!("v{version}/Overcoil-{version}.zip"));
            zip.is_file().then(|| {
                let sum = ok(Command::new("shasum")
                    .args(["-a", "256"])
                    .arg(&zip)
                    .output()
                    .unwrap());
                sum.split_whitespace().next().unwrap().to_owned()
            })
        }

        pub fn tag_with(&self, version: &str, key: Option<&str>, message: &str) {
            let tag = format!("v{version}");
            match key {
                Some(key) => {
                    let signing = format!("user.signingkey={}", self.dir.join(key).display());
                    ok(git_in(
                        &self.public,
                        &[
                            "-c",
                            "gpg.format=ssh",
                            "-c",
                            &signing,
                            "tag",
                            "--sign",
                            &tag,
                            "-m",
                            message,
                        ],
                    ));
                }
                None => {
                    ok(git_in(
                        &self.public,
                        &["tag", "--annotate", &tag, "-m", message],
                    ));
                }
            }
        }

        /// The release folder's zip for tag `version`, holding a bundle that names `bundled`,
        /// with its checksum beside it.
        pub fn asset(&self, version: &str, bundled: &str) {
            let build = self.dir.join(format!("build-{version}-{bundled}"));
            let contents = build.join("Overcoil.app/Contents");
            fs::create_dir_all(&contents).unwrap();
            fs::write(contents.join("Info.plist"), plist(bundled)).unwrap();
            let folder = self.releases.join(format!("v{version}"));
            fs::create_dir_all(&folder).unwrap();
            let zip = folder.join(format!("Overcoil-{version}.zip"));
            let _ = fs::remove_file(&zip);
            ok(Command::new("zip")
                .current_dir(&build)
                .args(["-q", "-r"])
                .arg(&zip)
                .arg("Overcoil.app")
                .output()
                .unwrap());
            let sum = ok(Command::new("shasum")
                .args(["-a", "256"])
                .arg(&zip)
                .output()
                .unwrap());
            let hash = sum.split_whitespace().next().unwrap().to_owned();
            fs::write(
                folder.join(format!("Overcoil-{version}.zip.sha256")),
                format!("{hash}  Overcoil-{version}.zip\n"),
            )
            .unwrap();
        }

        /// Runs the check as the runtime does, with the world's home and the plain `PATH` after
        /// the fakes, against the world's own repository and release folder.
        pub fn check(&self, extra: &[&str]) -> Output {
            let mut overrides = vec![
                "--repository".to_owned(),
                self.public.to_string_lossy().into_owned(),
                "--releases".to_owned(),
                RELEASES.to_owned(),
            ];
            overrides.extend(extra.iter().map(|arg| (*arg).to_owned()));
            self.check_with(&overrides)
        }

        /// Runs the check with exactly `args` after the world's folders. Git refuses every
        /// transport but the local file system, and the fake `curl` comes first on `PATH`, so a
        /// run that misses an override fails instead of reaching the public repository.
        pub fn check_with(&self, args: &[String]) -> Output {
            assert!(self.bin.join("curl").is_file(), "the fake curl is in place");
            let output = Command::new("/bin/bash")
                .arg(repo_root().join("scripts/auto-update.sh"))
                .arg("--app")
                .arg(&self.app)
                .arg("--staged")
                .arg(&self.staged)
                .arg("--tags")
                .arg(&self.tags)
                .arg("--signers")
                .arg(&self.signers)
                .arg("--outcome")
                .arg(&self.outcome)
                .args(args)
                .env_clear()
                .env("HOME", &self.home)
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", self.bin.display()),
                )
                .env("TMPDIR", &self.dir)
                .env("FAKE_LOG", &self.log)
                .env("FAKE_RELEASES", &self.releases)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_ALLOW_PROTOCOL", "file")
                .env("GIT_SSH_COMMAND", "false")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            output
        }

        /// The outcome the last check wrote.
        pub fn outcome(&self) -> serde_json::Value {
            serde_json::from_slice(&fs::read(&self.outcome).unwrap()).unwrap()
        }

        /// The addresses the fake `curl` was asked for.
        pub fn downloads(&self) -> Vec<String> {
            fs::read_to_string(&self.log)
                .unwrap()
                .lines()
                .filter_map(|line| line.strip_prefix("curl "))
                .map(str::to_owned)
                .collect()
        }

        pub fn mark(&self, name: &str, text: &str) {
            fs::write(format!("{}.{name}", self.log.display()), text).unwrap();
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub fn ended(outcome: &str, version: Option<&str>) -> serde_json::Value {
        serde_json::json!({"outcome": outcome, "version": version})
    }
}

use world::{RELEASES, World, ended, git_in, ok};

#[test]
fn a_newer_signed_release_is_downloaded_checked_and_staged() {
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("staged", Some("1.2.4")));
    assert!(
        world
            .staged
            .join("1.2.4/Overcoil.app/Contents/Info.plist")
            .is_file()
    );
    assert_eq!(
        world.downloads(),
        [
            format!("{RELEASES}/v1.2.4/Overcoil-1.2.4.zip"),
            format!("{RELEASES}/v1.2.4/Overcoil-1.2.4.zip.sha256"),
        ]
    );
    // Only the tag's object and its commit were fetched, into a bare repository.
    assert!(world.tags.join("HEAD").is_file());
    assert!(!world.dir.join("release").exists(), "the download goes");

    // A release staged and not installed yet is reported, not downloaded again.
    world.check(&[]);
    assert_eq!(world.outcome(), ended("staged", Some("1.2.4")));
    assert_eq!(world.downloads().len(), 2);

    // A newer one replaces it.
    world.release("1.2.5", Some("release-key"));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("staged", Some("1.2.5")));
    assert!(!world.staged.join("1.2.4").exists());
}

#[test]
fn nothing_newer_or_a_skipped_version_downloads_nothing() {
    let world = World::new();
    world.check(&[]);
    assert_eq!(world.outcome(), ended("up_to_date", None));

    world.release("1.2.4", Some("release-key"));
    world.check(&["--skip", "1.2.4"]);
    assert_eq!(world.outcome(), ended("up_to_date", None));

    // An older tag, and a tag of another form, are not newer.
    world.installed("1.3.0");
    world.tag("1.2.10", Some("release-key"));
    ok(git_in(
        &world.public,
        &["tag", "--annotate", "vnext", "-m", "next"],
    ));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("up_to_date", None));
    assert!(world.downloads().is_empty());
    assert!(!world.staged.exists());
}

#[test]
fn a_tag_the_release_key_did_not_sign_is_never_downloaded() {
    for key in [Some("other-key"), None] {
        let world = World::new();
        world.release("1.2.4", key);
        world.check(&[]);
        assert_eq!(
            world.outcome(),
            ended("tag_not_signed", Some("1.2.4")),
            "{key:?}"
        );
        assert!(world.downloads().is_empty(), "{key:?}");
    }
    // A bundle that carries no key trusts no tag.
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    fs::write(&world.signers, "# No key.\n").unwrap();
    world.check(&[]);
    assert_eq!(world.outcome(), ended("release_key_missing", None));
}

#[test]
fn a_signed_tag_of_another_version_or_a_bundle_of_another_version_is_never_staged() {
    // The release key's tag for 1.2.4, put up again as 1.2.6.
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    let object = ok(git_in(&world.public, &["rev-parse", "refs/tags/v1.2.4"]));
    ok(git_in(
        &world.public,
        &["update-ref", "refs/tags/v1.2.6", &object],
    ));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("tag_inconsistent", Some("1.2.6")));
    assert!(world.downloads().is_empty());

    // A zip whose bundle names another version.
    let world = World::new();
    world.commit("Overcoil 1.2.4\n");
    world.asset("1.2.4", "1.2.5");
    world.tag("1.2.4", Some("release-key"));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("tag_inconsistent", Some("1.2.4")));
    assert!(!world.staged.join("1.2.4").exists());
}

#[test]
fn a_download_that_fails_or_doesnt_match_its_checksum_stages_nothing() {
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    fs::write(
        world.releases.join("v1.2.4/Overcoil-1.2.4.zip.sha256"),
        format!("{}  Overcoil-1.2.4.zip\n", "0".repeat(64)),
    )
    .unwrap();
    world.check(&[]);
    assert_eq!(world.outcome(), ended("hash_mismatch", Some("1.2.4")));
    assert!(!world.staged.join("1.2.4").exists());

    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    fs::remove_file(world.releases.join("v1.2.4/Overcoil-1.2.4.zip")).unwrap();
    world.check(&[]);
    assert_eq!(world.outcome(), ended("download_failed", Some("1.2.4")));

    // A zip that isn't one, with a checksum and a signed tag that match it.
    let world = World::new();
    world.commit("Overcoil 1.2.4\n");
    world.asset("1.2.4", "1.2.4");
    let zip = world.releases.join("v1.2.4/Overcoil-1.2.4.zip");
    fs::write(&zip, "not a zip").unwrap();
    let sum = ok(Command::new("shasum")
        .args(["-a", "256"])
        .arg(&zip)
        .output()
        .unwrap());
    fs::write(
        world.releases.join("v1.2.4/Overcoil-1.2.4.zip.sha256"),
        format!("{sum}\n"),
    )
    .unwrap();
    world.tag("1.2.4", Some("release-key"));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("stage_failed", Some("1.2.4")));
    assert!(!world.staged.join("1.2.4").exists());
}

#[test]
fn a_full_disk_or_an_unreachable_repository_is_named_before_anything_is_fetched() {
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    world.mark("free", "1");
    world.check(&[]);
    assert_eq!(world.outcome(), ended("disk_full", None));
    assert!(!world.tags.exists());

    let world = World::new();
    world.check(&["--repository", "/nonexistent/overcoil.git"]);
    assert_eq!(world.outcome(), ended("network_unreachable", None));
}

/// A run without the world's overrides would ask the public repository; git refuses the
/// transport, so it ends `network_unreachable` with nothing fetched or downloaded.
#[test]
fn a_check_without_the_worlds_overrides_reaches_no_network() {
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    world.check_with(&[]);
    assert_eq!(world.outcome(), ended("network_unreachable", None));
    assert!(!world.tags.exists());
    assert!(world.downloads().is_empty());
}

#[test]
fn a_tag_that_names_no_hash_or_another_hash_is_never_installed() {
    // A signed tag whose message names no hash for the zip.
    let world = World::new();
    world.commit("Overcoil 1.2.4\n");
    world.asset("1.2.4", "1.2.4");
    world.tag_with(
        "1.2.4",
        Some("release-key"),
        "Overcoil 1.2.4\n\nOvercoil-Release: 1.2.4\n",
    );
    world.check(&[]);
    assert_eq!(world.outcome(), ended("tag_missing_hash", Some("1.2.4")));
    assert!(world.downloads().is_empty());

    // A malformed hash, in capitals or twice, is no hash.
    for extra in [
        format!("Overcoil-Zip-SHA256: {}\n", "A".repeat(64)),
        format!(
            "Overcoil-Zip-SHA256: {}\nOvercoil-Zip-SHA256: {}\n",
            "a".repeat(64),
            "b".repeat(64)
        ),
    ] {
        let world = World::new();
        world.commit("Overcoil 1.2.4\n");
        world.asset("1.2.4", "1.2.4");
        world.tag_with(
            "1.2.4",
            Some("release-key"),
            &format!("Overcoil 1.2.4\n\nOvercoil-Release: 1.2.4\n{extra}"),
        );
        world.check(&[]);
        assert_eq!(
            world.outcome(),
            ended("tag_missing_hash", Some("1.2.4")),
            "{extra}"
        );
    }

    // A tag whose release trailer names another version.
    let world = World::new();
    world.commit("Overcoil 1.2.4\n");
    world.asset("1.2.4", "1.2.4");
    let hash = world.zip_hash("1.2.4").unwrap();
    world.tag_with(
        "1.2.4",
        Some("release-key"),
        &format!("Overcoil 1.2.4\n\nOvercoil-Release: 1.2.3\nOvercoil-Zip-SHA256: {hash}\n"),
    );
    world.check(&[]);
    assert_eq!(world.outcome(), ended("tag_inconsistent", Some("1.2.4")));

    // A zip and checksum put up after the tag, which named another zip's hash.
    let world = World::new();
    world.release("1.2.4", Some("release-key"));
    world.asset("1.2.4", "1.2.4-other");
    world.check(&[]);
    assert_eq!(world.outcome(), ended("hash_mismatch", Some("1.2.4")));
    assert!(!world.staged.join("1.2.4").exists());
}

#[test]
fn a_tag_the_backup_key_signed_is_trusted_too() {
    let world = World::new();
    world.release("1.2.4", Some("backup-key"));
    world.check(&[]);
    assert_eq!(world.outcome(), ended("staged", Some("1.2.4")));
}
