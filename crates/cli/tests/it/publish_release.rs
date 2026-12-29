//! The release script (`scripts/publish-release.sh`) against disposable repositories. Each test
//! makes a small repository of its own with the script, a version, a changelog and a release key,
//! pushed to a bare repository beside it that stands in for GitHub's, and a bare tap. `gitleaks` is
//! a stand-in on `PATH` that finds nothing, and `gh` is a stand-in that hands out a fake token and
//! records the release pages it is asked for, so nothing here reaches the network, GitHub or the
//! real repository, or needs either tool installed. A release package is a folder of the files
//! `make release` leaves, with a zip of a few bytes standing in for the notarized app.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod world {
    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    pub const SCRIPTS: &[&str] = &[
        "publish-release.sh",
        "check-private.sh",
        "gitleaks.toml",
        "homebrew/overcoil.rb",
    ];

    pub const CHANGELOG_HEAD: &str = "# Changelog\n\nThe notes of each published version.\n";

    /// The notes the script gives the page of the first version, as `changelog` writes them.
    pub const FIRST_NOTES: &str = "You can run the tool.\n\n- It starts.";

    /// A changelog with a section for each version given, in the order given.
    pub fn changelog(sections: &[(&str, &str)]) -> String {
        let mut text = CHANGELOG_HEAD.to_owned();
        for (version, notes) in sections {
            text.push_str(&format!("\n## {version} - 2026-01-02\n\n{notes}\n"));
        }
        text
    }

    /// Stands in for `gh`: `auth token` prints a fake token for the account the repository
    /// belongs to, the world's folder, and anything else is
    /// recorded in `gh.log` with the token it ran with and its notes file copied to `gh-notes`,
    /// unless a file `gh-fails` exists beside them.
    pub const FAKE_GH: &str = r#"#!/bin/sh
dir="$(cd "$(dirname "$0")/.." && pwd)"
if [ "$1 $2" = "auth token" ]; then
  [ "$*" = "auth token --hostname github.com --user $(basename "$dir")" ] || exit 1
  echo fake-token-not-a-secret
  exit 0
fi
[ ! -e "$dir/gh-fails" ] || { echo "gh: the stand-in was told to fail" >&2; exit 1; }
{ echo "GH_TOKEN=$GH_TOKEN"; for arg in "$@"; do echo "arg $arg"; done; } >>"$dir/gh.log"
while [ $# -gt 0 ]; do
  [ "$1" != --notes-file ] || cp "$2" "$dir/gh-notes"
  shift
done
"#;

    /// An allowed signers file naming `key` as the release key.
    pub fn signers(key: &str) -> String {
        format!("# The release key.\novercoil-release namespaces=\"git\" {key}\n")
    }

    pub fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    pub struct World {
        pub dir: PathBuf,
        pub repo: PathBuf,
        pub public: PathBuf,
        pub tap: PathBuf,
        pub bin: PathBuf,
    }

    impl World {
        /// A repository with one commit, pushed to the bare repository releases go to.
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-publish-release-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&dir);
            let repo = dir.join("checkout");
            let public = dir.join("public.git");
            let tap = dir.join("tap.git");
            let bin = dir.join("bin");
            let world = Self {
                dir,
                repo,
                public,
                tap,
                bin,
            };
            fs::create_dir_all(&world.bin).unwrap();
            fs::create_dir_all(world.repo.join("scripts/homebrew")).unwrap();
            overcoil_fixtures::executable::write(
                &world.bin.join("gitleaks"),
                "#!/bin/sh\nexit 0\n",
                0o755,
            )
            .unwrap();
            overcoil_fixtures::executable::write(&world.bin.join("gh"), FAKE_GH, 0o755).unwrap();
            for script in SCRIPTS {
                let text = fs::read_to_string(repo_root().join("scripts").join(script)).unwrap();
                let path = world.repo.join("scripts").join(script);
                if script.ends_with(".sh") {
                    overcoil_fixtures::executable::write(&path, &text, 0o755).unwrap();
                } else {
                    world.write(&format!("scripts/{script}"), &text);
                }
            }
            world.release_key("release-key");
            let key = world.public_key("release-key");
            world.write("scripts/release-signers", &signers(&key));
            world.write("Cargo.toml", "[workspace.package]\nversion = \"1.2.3\"\n");
            world.write("ARCHITECTURE.md", "# Architecture\n");
            world.write("AGENTS.md", "# Rules\n");
            world.write("CHANGELOG.md", &changelog(&[("1.2.3", FIRST_NOTES)]));
            world.git(&["init", "--quiet", "--initial-branch=main"]);
            world.git(&["config", "user.name", "Test"]);
            world.git(&["config", "user.email", "test@users.noreply.github.com"]);
            let public = world.public.to_str().unwrap().to_owned();
            let output = git_in(
                &world.dir,
                &[
                    "init",
                    "--quiet",
                    "--bare",
                    "--initial-branch=main",
                    &public,
                ],
            );
            assert!(output.status.success(), "{}", text(&output));
            assert!(
                world
                    .git(&["remote", "add", "origin", &public])
                    .status
                    .success()
            );
            world.commit("the first version");
            world.make_tap();
            world
        }

        /// Makes the tap an empty bare repository, as it is before its first release.
        pub fn make_tap(&self) {
            let tap = self.tap.to_str().unwrap().to_owned();
            let output = git_in(
                &self.dir,
                &["init", "--quiet", "--bare", "--initial-branch=main", &tap],
            );
            assert!(output.status.success(), "{}", text(&output));
        }

        /// The tap's main branch, newest first: each commit's author and message.
        pub fn tap_log(&self) -> String {
            text(&git_in(
                &self.tap,
                &["log", "--format=%an <%ae>%n%B%n--", "main"],
            ))
        }

        /// The cask the tap's main branch holds, or an empty string.
        pub fn tap_cask(&self) -> String {
            let output = git_in(&self.tap, &["show", "main:Casks/overcoil.rb"]);
            if output.status.success() {
                String::from_utf8(output.stdout).unwrap()
            } else {
                String::new()
            }
        }

        pub fn write(&self, path: &str, text: &str) {
            let path = self.repo.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        pub fn git(&self, args: &[&str]) -> Output {
            git_in(&self.repo, args)
        }

        /// Commits everything and pushes it to the repository's main branch.
        pub fn commit(&self, message: &str) {
            self.commit_here(message);
            let pushed = self.git(&["push", "--quiet", "origin", "HEAD:main"]);
            assert!(pushed.status.success(), "{}", text(&pushed));
        }

        /// Commits everything without pushing it.
        pub fn commit_here(&self, message: &str) {
            assert!(self.git(&["add", "--all"]).status.success());
            assert!(
                self.git(&["commit", "--quiet", "-m", message])
                    .status
                    .success()
            );
        }

        /// Runs the script with exactly `args`, signing with the world's release key.
        pub fn script(&self, args: &[&str]) -> Output {
            self.script_signing_with(args, "release-key")
        }

        /// Runs the script with exactly `args`, signing with the key file `key` names in the
        /// world's folder, or with `OC_RELEASE_KEY` left out for an empty name.
        pub fn script_signing_with(&self, args: &[&str], key: &str) -> Output {
            // A clean environment: a git hook running these tests hands its own GIT_DIR and
            // GIT_INDEX_FILE down, which would point the scripts' git at this repository's index.
            let mut command = Command::new(self.repo.join("scripts/publish-release.sh"));
            command
                .args(args)
                .env_clear()
                .env("HOME", &self.dir)
                .env(
                    "PATH",
                    format!("{}:{}", self.bin.display(), std::env::var("PATH").unwrap()),
                )
                .env("TMPDIR", &self.dir)
                .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                // A run that names no remote or tap reaches the world's own repositories, and git
                // over SSH fails outright, so no test can push to a real repository even when the
                // person running it holds keys for one.
                .env("OC_RELEASE_REMOTE", &self.public)
                .env("OC_TAP_REMOTE", &self.tap)
                .env("GIT_SSH_COMMAND", "false");
            if !key.is_empty() {
                command.env("OC_RELEASE_KEY", self.dir.join(key));
            }
            command.output().unwrap()
        }

        /// Publishes with `args`, adding a release package of HEAD unless `args` names one.
        pub fn publish(&self, args: &[&str]) -> Output {
            let remote = self.public.to_str().unwrap().to_owned();
            let package = self.package(&[]);
            let package = package.to_str().unwrap().to_owned();
            let tap = self.tap.to_str().unwrap().to_owned();
            let mut all = vec!["--remote", remote.as_str(), "--tap", tap.as_str()];
            if !args.contains(&"--package") {
                all.extend_from_slice(&["--package", package.as_str()]);
            }
            all.extend_from_slice(args);
            self.script(&all)
        }

        /// The version Cargo.toml names in the working tree.
        pub fn version(&self) -> String {
            let manifest = fs::read_to_string(self.repo.join("Cargo.toml")).unwrap();
            manifest
                .lines()
                .find_map(|line| line.strip_prefix("version = \""))
                .unwrap()
                .trim_end_matches('"')
                .to_owned()
        }

        /// A release package of the commit at HEAD, as `make release` leaves one: its BUILD
        /// record, the zip and the zip's checksum file. Each `(key, value)` in `changes` replaces
        /// that BUILD line's value, or drops the line when the value is `None`.
        pub fn package(&self, changes: &[(&str, Option<&str>)]) -> PathBuf {
            self.package_of(changes, &format!("the app of {}\n", self.version()))
        }

        /// The same with `app` as the bytes of the zip.
        pub fn package_of(&self, changes: &[(&str, Option<&str>)], app: &str) -> PathBuf {
            let dir = self
                .dir
                .join(format!("package-{}", NEXT.fetch_add(1, Ordering::SeqCst)));
            fs::create_dir_all(&dir).unwrap();
            let version = self.version();
            let zip = format!("Overcoil-{version}.zip");
            fs::write(dir.join(&zip), app).unwrap();
            let sum = Command::new("shasum")
                .args(["-a", "256", zip.as_str()])
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(sum.status.success(), "{}", text(&sum));
            let sum = String::from_utf8(sum.stdout).unwrap();
            fs::write(dir.join(format!("{zip}.sha256")), &sum).unwrap();
            let hash = sum.split_whitespace().next().unwrap().to_owned();
            let commit = text(&self.git(&["rev-parse", "HEAD"])).trim().to_owned();
            let mut lines = vec![
                ("version", version.clone()),
                ("build", "7".to_owned()),
                ("commit", commit),
                ("team", "TEAMTEAM01".to_owned()),
                ("notarized", "yes".to_owned()),
                ("zip", format!("{zip} {hash}")),
                ("built", "2026-01-02T03:04:05Z".to_owned()),
            ];
            for (key, value) in changes {
                let at = lines.iter().position(|(name, _)| name == key).unwrap();
                match value {
                    Some(value) => lines[at].1 = (*value).to_owned(),
                    None => {
                        lines.remove(at);
                    }
                }
            }
            let record: String = lines
                .iter()
                .map(|(key, value)| format!("{key} {value}\n"))
                .collect();
            fs::write(dir.join("BUILD"), record).unwrap();
            dir
        }

        /// The repository's main branch, newest first: each commit's author and message.
        pub fn public_log(&self) -> String {
            text(&git_in(
                &self.public,
                &["log", "--format=%an <%ae>%n%B%n--", "main"],
            ))
        }

        /// Makes a throwaway SSH key without a passphrase at `name` in the world's folder, as
        /// the owner's release key stands in for in these tests.
        pub fn release_key(&self, name: &str) {
            let output = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "test release", "-f"])
                .arg(self.dir.join(name))
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", text(&output));
        }

        pub fn public_key(&self, name: &str) -> String {
            fs::read_to_string(self.dir.join(format!("{name}.pub")))
                .unwrap()
                .trim()
                .to_owned()
        }

        /// Whether the public repository's tag verifies against `allowed`, an allowed signers
        /// file's text.
        pub fn tag_verifies(&self, tag: &str, allowed: &str) -> bool {
            let file = self.dir.join("allowed-check");
            fs::write(&file, allowed).unwrap();
            git_in(
                &self.public,
                &[
                    "-c",
                    &format!("gpg.ssh.allowedSignersFile={}", file.display()),
                    "verify-tag",
                    tag,
                ],
            )
            .status
            .success()
        }

        pub fn public_tags(&self) -> String {
            text(&git_in(&self.public, &["tag", "--list"]))
        }

        /// What the stand-in `gh` was asked to do, one `arg` line per argument, or nothing.
        pub fn gh_log(&self) -> String {
            fs::read_to_string(self.dir.join("gh.log")).unwrap_or_default()
        }

        /// The repository `gh` is pointed at: the one `--remote` names, owner and name.
        pub fn github_repo(&self) -> String {
            format!("{}/public", self.dir.file_name().unwrap().to_str().unwrap())
        }

        /// Raises the version to `version` with its own changelog section, and commits it.
        pub fn next_version(&self, version: &str) {
            self.write(
                "Cargo.toml",
                &format!("[workspace.package]\nversion = \"{version}\"\n"),
            );
            self.write(
                "CHANGELOG.md",
                &changelog(&[(version, "A fix."), ("1.2.3", FIRST_NOTES)]),
            );
            self.commit("the next version");
        }
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// Runs git with a fixed identity, none of the person's configuration and none of the
    /// environment a git hook running these tests sets.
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
            .env("GIT_AUTHOR_NAME", "Workshop")
            .env("GIT_AUTHOR_EMAIL", "workshop@example.com")
            .env("GIT_COMMITTER_NAME", "Workshop")
            .env("GIT_COMMITTER_EMAIL", "workshop@example.com")
            .output()
            .unwrap()
    }

    /// The SHA-256 a package's checksum file names for its zip.
    pub fn package_hash(package: &Path, version: &str) -> String {
        let sums =
            fs::read_to_string(package.join(format!("Overcoil-{version}.zip.sha256"))).unwrap();
        sums.split_whitespace().next().unwrap().to_owned()
    }

    pub fn text(output: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    }
}

use world::{World, signers, text};

#[test]
fn publish_tags_the_packages_commit_and_pushes_no_branch() {
    let world = World::new();
    let commit = text(&world.git(&["rev-parse", "HEAD"])).trim().to_owned();
    let package = world.package(&[]);
    // Work that landed after the package was built stays out of the release.
    world.write("docs/later.md", "Later.\n");
    world.commit("a later change");
    let before = world.public_log();

    let output = world.publish(&["--push", "--package", package.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(world.public_tags().trim(), "v1.2.3");
    let tagged = text(&world::git_in(
        &world.public,
        &["rev-parse", "v1.2.3^{commit}"],
    ));
    assert_eq!(tagged.trim(), commit);
    assert_eq!(world.public_log(), before, "main is as it was");
    let branches = text(&world::git_in(
        &world.public,
        &["branch", "--list", "--format=%(refname:short)"],
    ));
    assert_eq!(branches.trim(), "main");
    let tagger = text(&world::git_in(
        &world.public,
        &[
            "for-each-ref",
            "--format=%(taggername) %(taggeremail)",
            "refs/tags/v1.2.3",
        ],
    ));
    assert_eq!(tagger.trim(), "Test <test@users.noreply.github.com>");

    let again = world.publish(&["--push", "--package", package.to_str().unwrap()]);
    assert!(!again.status.success(), "{}", text(&again));
    assert!(
        text(&again).contains("already holds v1.2.3"),
        "{}",
        text(&again)
    );

    world.next_version("1.2.4");
    let next = world.publish(&["--push"]);
    assert!(next.status.success(), "{}", text(&next));
    assert_eq!(world.public_tags().trim(), "v1.2.3\nv1.2.4");
}

#[test]
fn publish_without_push_leaves_the_repository_alone() {
    let world = World::new();
    let output = world.publish(&[]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("nothing was pushed"),
        "{}",
        text(&output)
    );
    assert!(world.public_tags().trim().is_empty());
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());
}

#[test]
fn publish_refuses_a_commit_that_is_not_on_main() {
    let world = World::new();
    world.write("docs/draft.md", "A draft.\n");
    world.commit_here("never pushed");
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("holds no commit"),
        "{}",
        text(&output)
    );

    // Pushed, but to another branch.
    assert!(
        world
            .git(&["push", "--quiet", "origin", "HEAD:topic"])
            .status
            .success()
    );
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("isn't on the main branch"),
        "{}",
        text(&output)
    );
    assert!(world.public_tags().trim().is_empty());
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());
}

#[test]
fn publish_refuses_a_commit_another_release_names() {
    let world = World::new();
    assert!(world.git(&["tag", "v1.2.2"]).status.success());
    assert!(
        world
            .git(&["push", "--quiet", "origin", "v1.2.2"])
            .status
            .success()
    );
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("is already released as v1.2.2"),
        "{}",
        text(&output)
    );
    assert_eq!(world.public_tags().trim(), "v1.2.2");
}

#[test]
fn publish_refuses_a_commit_that_holds_something_private() {
    // Put together here, since this file is checked for the same thing.
    let address = format!("person@{}", "company.com");
    let world = World::new();
    world.write("docs/contact.md", &format!("Write to {address}.\n"));
    world.commit("a contact");
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("holds something this repository must not"),
        "{}",
        text(&output)
    );
    assert!(world.public_tags().trim().is_empty());
}

#[test]
fn the_tap_is_beside_the_repository_unless_named() {
    let world = World::new();
    let package = world.package(&[]);
    let beside = world.dir.join("homebrew-tap.git");
    fs::rename(&world.tap, &beside).unwrap();
    let output = Command::new(world.repo.join("scripts/publish-release.sh"))
        .args(["--push", "--package", package.to_str().unwrap()])
        .env_clear()
        .env("HOME", &world.dir)
        .env(
            "PATH",
            format!("{}:{}", world.bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("TMPDIR", &world.dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("OC_RELEASE_KEY", world.dir.join("release-key"))
        .env("GIT_SSH_COMMAND", "false")
        .output()
        .unwrap();
    // The checkout's own origin is the repository, too.
    assert!(output.status.success(), "{}", text(&output));
    assert_eq!(world.public_tags().trim(), "v1.2.3");
    let cask = world::git_in(&beside, &["show", "main:Casks/overcoil.rb"]);
    assert!(cask.status.success(), "{}", text(&cask));
}

#[test]
fn publish_refuses_a_version_the_changelog_has_no_section_for() {
    let sections: &[&[(&str, &str)]] = &[
        &[],
        &[("1.2.30", "A later version."), ("1.2.2", "An earlier one.")],
    ];
    for sections in sections {
        let world = World::new();
        world.write("CHANGELOG.md", &world::changelog(sections));
        world.commit("no section for this version");
        for args in [&["--push"][..], &[][..]] {
            let output = world.publish(args);
            assert!(!output.status.success(), "{}", text(&output));
            assert!(
                text(&output).contains("has no section for 1.2.3 (## 1.2.3 - <YYYY-MM-DD>)"),
                "{}",
                text(&output)
            );
        }
        assert!(world.public_tags().trim().is_empty());
        assert!(world.gh_log().is_empty(), "{}", world.gh_log());
    }
}

#[test]
fn publish_creates_the_release_page_from_the_changelog_at_the_commit() {
    let world = World::new();
    // The working tree's copy differs from the commit's: the page takes the commit's.
    world.write(
        "CHANGELOG.md",
        &world::changelog(&[("1.2.3", "Not committed.")]),
    );
    let output = world.publish(&["--push"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(
        !text(&output).contains("fake-token-not-a-secret"),
        "{}",
        text(&output)
    );
    assert_eq!(world.public_tags().trim(), "v1.2.3");

    let expected = format!(
        "GH_TOKEN=fake-token-not-a-secret\narg release\narg create\narg v1.2.3\narg -R\narg {}\n\
         arg --verify-tag\narg --title\narg Overcoil 1.2.3\narg --notes-file\n",
        world.github_repo()
    );
    let log = world.gh_log();
    assert!(log.starts_with(&expected), "{log}");
    // After the notes file come the two assets: the zip, then its checksum file.
    let assets: Vec<&str> = log.lines().skip(expected.lines().count() + 1).collect();
    assert_eq!(assets.len(), 2, "{log}");
    assert!(
        assets[0].starts_with("arg /") && assets[0].ends_with("/Overcoil-1.2.3.zip"),
        "{log}"
    );
    assert!(assets[1].ends_with("/Overcoil-1.2.3.zip.sha256"), "{log}");
    let notes = fs::read_to_string(world.dir.join("gh-notes")).unwrap();
    assert_eq!(notes, format!("{}\n", world::FIRST_NOTES));
}

#[test]
fn publish_says_how_to_create_a_release_page_that_failed_and_creates_it_alone() {
    let world = World::new();
    fs::write(world.dir.join("gh-fails"), "").unwrap();
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert_eq!(world.public_tags().trim(), "v1.2.3");
    let said = text(&output);
    assert!(
        said.contains("is pushed, but creating its release page"),
        "{said}"
    );
    assert!(
        said.contains(&format!(
            "--remote {} --tap {} --release-page-only",
            world.public.display(),
            world.tap.display()
        )),
        "{said}"
    );
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());

    // The tag is published, which a full publish refuses; the page alone goes ahead.
    fs::remove_file(world.dir.join("gh-fails")).unwrap();
    let page = world.publish(&["--release-page-only"]);
    assert!(page.status.success(), "{}", text(&page));
    assert!(
        world.gh_log().contains("arg v1.2.3\n"),
        "{}",
        world.gh_log()
    );
}

#[test]
fn release_page_only_refuses_a_version_the_repository_lacks() {
    let world = World::new();
    let output = world.publish(&["--release-page-only"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("holds no v1.2.3, so there is no published version to give a page"),
        "{}",
        text(&output)
    );
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());

    let both = world.publish(&["--push", "--release-page-only"]);
    assert!(!both.status.success(), "{}", text(&both));
    assert!(world.public_tags().trim().is_empty());
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());
}

#[test]
fn a_page_or_a_cask_is_made_only_from_the_published_package() {
    let world = World::new();
    let first = world.package(&[]);
    assert!(
        world
            .publish(&["--push", "--package", first.to_str().unwrap()])
            .status
            .success()
    );

    // The same version built again holds another zip, which the signed tag doesn't name.
    let rebuilt = world.package_of(&[], "the app of 1.2.3, built again\n");
    for step in ["--release-page-only", "--tap-only"] {
        let output = world.publish(&[step, "--package", rebuilt.to_str().unwrap()]);
        assert!(!output.status.success(), "{step}: {}", text(&output));
        assert!(
            text(&output).contains("v1.2.3 names the zip"),
            "{step}: {}",
            text(&output)
        );
    }

    // A later commit's package of the same version isn't the tagged one either.
    world.write("docs/later.md", "Later.\n");
    world.commit("a later change");
    let output = world.publish(&["--tap-only"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("but the package was built from"),
        "{}",
        text(&output)
    );
}

/// One change to a package's BUILD record: a key and its new value, or `None` to drop the line.
type BuildChange<'a> = (&'a str, Option<&'a str>);

#[test]
fn publish_refuses_a_package_that_is_not_the_commits_notarized_build() {
    let world = World::new();
    let bad_hash = "0".repeat(64);
    let cases: &[(&[BuildChange], &str)] = &[
        (
            &[("commit", Some("0123456789abcdef0123456789abcdef01234567"))],
            "holds no commit 0123",
        ),
        (&[("commit", None)], "built from no named commit"),
        (
            &[("commit", Some("0123456789ab-dirty"))],
            "which names no whole commit",
        ),
        (&[("version", None)], "BUILD names no version"),
        (
            &[
                ("version", Some("1.2.2")),
                ("zip", Some("Overcoil-1.2.2.zip")),
            ],
            "holds no Overcoil-1.2.2.zip",
        ),
        (
            &[("notarized", Some("no"))],
            "the package is not notarized (its BUILD says notarized no)",
        ),
        (&[("notarized", None)], "nothing about notarization"),
        (
            &[("zip", None)],
            "the BUILD record names the zip as 'nothing'",
        ),
        (
            &[("zip", Some(&format!("Overcoil-1.2.3.zip {bad_hash}")))],
            "the BUILD record names the zip as",
        ),
    ];
    for (changes, says) in cases {
        let package = world.package(changes);
        let output = world.publish(&["--push", "--package", package.to_str().unwrap()]);
        assert!(!output.status.success(), "{changes:?}: {}", text(&output));
        assert!(
            text(&output).contains(says),
            "{changes:?}: {}",
            text(&output)
        );
    }

    // A zip changed after its checksum was taken, and a package with no zip or no checksum file.
    let changed = world.package(&[]);
    fs::write(changed.join("Overcoil-1.2.3.zip"), "another app\n").unwrap();
    let no_zip = world.package(&[]);
    fs::remove_file(no_zip.join("Overcoil-1.2.3.zip")).unwrap();
    let no_sums = world.package(&[]);
    fs::remove_file(no_sums.join("Overcoil-1.2.3.zip.sha256")).unwrap();
    for (package, says) in [
        (&changed, "Overcoil-1.2.3.zip has the SHA-256"),
        (&no_zip, "holds no Overcoil-1.2.3.zip"),
        (&no_sums, "holds no Overcoil-1.2.3.zip.sha256"),
    ] {
        let output = world.publish(&["--push", "--package", package.to_str().unwrap()]);
        assert!(!output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(says), "{}", text(&output));
    }

    // A package whose files agree on another version than its commit's.
    let other = world.package(&[]);
    for (from, to) in [
        ("Overcoil-1.2.3.zip", "Overcoil-1.2.2.zip"),
        ("Overcoil-1.2.3.zip.sha256", "Overcoil-1.2.2.zip.sha256"),
    ] {
        fs::rename(other.join(from), other.join(to)).unwrap();
    }
    for file in ["BUILD", "Overcoil-1.2.2.zip.sha256"] {
        let changed = fs::read_to_string(other.join(file))
            .unwrap()
            .replace("1.2.3", "1.2.2");
        fs::write(other.join(file), changed).unwrap();
    }
    let output = world.publish(&["--push", "--package", other.to_str().unwrap()]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("the package is version 1.2.2, but Cargo.toml at"),
        "{}",
        text(&output)
    );

    // Without --package there is nothing to publish.
    let output = world.script(&["--push", "--remote", world.public.to_str().unwrap()]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("--package names the release package"),
        "{}",
        text(&output)
    );

    assert!(world.public_tags().trim().is_empty());
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());
}

#[test]
fn publish_signs_the_tag_with_the_release_key_the_commit_pins() {
    let world = World::new();
    let package = world.package(&[]);
    let output = world.publish(&["--push", "--package", package.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output));

    // The signed message names the version and the zip's hash, the one its checksum file holds.
    let sums = fs::read_to_string(package.join("Overcoil-1.2.3.zip.sha256")).unwrap();
    let hash = sums.split_whitespace().next().unwrap();
    let trailers = text(&world::git_in(
        &world.public,
        &[
            "for-each-ref",
            "--format=%(contents:trailers)",
            "refs/tags/v1.2.3",
        ],
    ));
    assert_eq!(
        trailers.trim_end(),
        format!("Overcoil-Release: 1.2.3\nOvercoil-Zip-SHA256: {hash}"),
        "{trailers}"
    );

    let key = world.public_key("release-key");
    assert!(world.tag_verifies("v1.2.3", &signers(&key)));
    world.release_key("other-key");
    let other = world.public_key("other-key");
    assert!(!world.tag_verifies("v1.2.3", &signers(&other)));
}

#[test]
fn publish_refuses_without_a_release_key_or_with_another_one() {
    let world = World::new();
    world.write("scripts/release-signers", "# No key yet.\n");
    world.commit("no release key");
    let output = world.publish(&["--push"]);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("holds no release key"),
        "{}",
        text(&output)
    );
    assert_eq!(world.public_tags(), "");

    world.release_key("other-key");
    let other = world.public_key("other-key");
    world.write("scripts/release-signers", &signers(&other));
    world.commit("another release key");
    let output = world.publish(&["--push"]);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("the release key; nothing was pushed"),
        "{}",
        text(&output)
    );
    assert_eq!(world.public_tags(), "");
}

#[test]
fn publish_refuses_a_checkout_that_would_sign_with_a_private_address() {
    let world = World::new();
    for (key, value, refusal) in [
        (
            "user.email",
            "test@example.com",
            "is no GitHub no-reply address",
        ),
        ("user.name", "", "has no user.name"),
    ] {
        world.git(&["config", key, value]);
        let output = world.publish(&["--push"]);
        assert!(!output.status.success());
        assert!(text(&output).contains(refusal), "{}", text(&output));
        assert!(
            !text(&output).contains("test@example.com"),
            "never repeated"
        );
    }
    assert_eq!(world.public_tags(), "");
}

#[test]
fn publish_reads_the_tag_and_the_notes_with_the_checkouts_private_words() {
    for (word, refusal) in [
        // Only the tag's message has this line.
        (
            r"^Overcoil 1\.2\.3$",
            "the tag's message holds something private",
        ),
        ("run the tool", "holds something this repository must not"),
    ] {
        let world = World::new();
        fs::create_dir_all(world.repo.join(".git/info")).unwrap();
        fs::write(world.repo.join(".git/info/private-words"), word).unwrap();
        let output = world.publish(&["--push"]);
        assert!(!output.status.success());
        assert!(text(&output).contains(refusal), "{}", text(&output));
        assert_eq!(world.public_tags(), "");
    }
}

#[test]
fn publish_asks_which_key_to_sign_with() {
    let world = World::new();
    // A key where people keep them is never taken unasked.
    fs::create_dir_all(world.dir.join(".ssh")).unwrap();
    for name in ["release-key", "release-key.pub"] {
        let kept = name.replace("release-key", ".ssh/some-key");
        fs::copy(world.dir.join(name), world.dir.join(kept)).unwrap();
    }
    let package = world.package(&[]);
    let args = ["--push", "--package", package.to_str().unwrap()];
    let output = world.script_signing_with(&args, "");
    assert!(!output.status.success());
    assert!(
        text(&output).contains(
            "publish: OC_RELEASE_KEY is not set; set it to the release key's private key file"
        ),
        "{}",
        text(&output)
    );
    assert_eq!(world.public_tags(), "");

    let output = world.script_signing_with(&args, "gone");
    assert!(!output.status.success());
    assert!(
        text(&output).contains("no release key at"),
        "{}",
        text(&output)
    );
    assert_eq!(world.public_tags(), "");
}

#[test]
fn publish_signs_with_any_key_the_signers_file_names() {
    let world = World::new();
    // A main key and an offline backup: the tag verifies when either of them signed it.
    world.release_key("backup-key");
    let main = world.public_key("release-key");
    let backup = world.public_key("backup-key");
    world.write(
        "scripts/release-signers",
        &format!(
            "{}overcoil-release-backup namespaces=\"git\" {backup}\n",
            signers(&main)
        ),
    );
    world.commit("a backup release key");
    let package = world.package(&[]);
    let remote = world.public.to_str().unwrap().to_owned();
    let output = world.script_signing_with(
        &[
            "--remote",
            &remote,
            "--push",
            "--package",
            package.to_str().unwrap(),
        ],
        "backup-key",
    );
    assert!(output.status.success(), "{}", text(&output));
    assert!(world.tap_cask().contains("  version \"1.2.3\"\n"));
    assert!(world.tag_verifies("v1.2.3", &signers(&backup)));
    assert!(!world.tag_verifies("v1.2.3", &signers(&main)));
}

#[test]
fn publish_updates_the_tap_with_the_releases_cask() {
    let world = World::new();
    let package = world.package(&[]);
    let output = world.publish(&["--push", "--package", package.to_str().unwrap()]);
    assert!(output.status.success(), "{}", text(&output));

    let cask = world.tap_cask();
    let hash = world::package_hash(&package, "1.2.3");
    assert!(cask.contains("  version \"1.2.3\"\n"), "{cask}");
    assert!(cask.contains(&format!("  sha256 \"{hash}\"\n")), "{cask}");
    assert!(!cask.contains('@'), "{cask}");
    // The rest of the cask is the template's, unchanged.
    let template =
        fs::read_to_string(world::repo_root().join("scripts/homebrew/overcoil.rb")).unwrap();
    let filled = template
        .replace("@VERSION@", "1.2.3")
        .replace("@SHA256@", &hash);
    assert_eq!(cask, filled);
    let log = world.tap_log();
    assert!(
        log.starts_with("Test <test@users.noreply.github.com>\novercoil 1.2.3\n"),
        "{log}"
    );

    world.next_version("1.2.4");
    let output = world.publish(&["--push"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(world.tap_cask().contains("  version \"1.2.4\"\n"));
    assert_eq!(world.tap_log().matches("\n--").count(), 2);
}

#[test]
fn publish_without_push_writes_the_cask_and_leaves_the_tap_alone() {
    let world = World::new();
    let output = world.publish(&[]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("its cask in"), "{}", text(&output));
    assert!(world.tap_cask().is_empty());
}

#[test]
fn publish_says_how_to_update_a_tap_that_failed_and_updates_it_alone() {
    let world = World::new();
    fs::remove_dir_all(&world.tap).unwrap();
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    let said = text(&output);
    assert!(said.contains("updating the tap"), "{said}");
    assert!(
        said.contains(&format!(
            "--remote {} --tap {} --tap-only",
            world.public.display(),
            world.tap.display()
        )),
        "{said}"
    );
    // The release itself went out: its tag and its page.
    assert_eq!(world.public_tags().trim(), "v1.2.3");
    assert!(
        world.gh_log().contains("arg v1.2.3\n"),
        "{}",
        world.gh_log()
    );

    world.make_tap();
    let tap = world.publish(&["--tap-only"]);
    assert!(tap.status.success(), "{}", text(&tap));
    assert!(world.tap_cask().contains("  version \"1.2.3\"\n"));

    // A tap that already holds the cask is left as it is.
    let again = world.publish(&["--tap-only"]);
    assert!(again.status.success(), "{}", text(&again));
    assert!(text(&again).contains("already holds"), "{}", text(&again));
    assert_eq!(world.tap_log().matches("\n--").count(), 1);
}

#[test]
fn tap_only_refuses_a_version_the_repository_lacks() {
    let world = World::new();
    let output = world.publish(&["--tap-only"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("holds no v1.2.3, so there is no published version to give the tap"),
        "{}",
        text(&output)
    );
    assert!(world.tap_cask().is_empty());
}

#[test]
fn publish_refuses_a_cask_template_without_its_placeholders_and_a_tap_that_is_the_repository() {
    let world = World::new();
    world.write(
        "scripts/homebrew/overcoil.rb",
        "cask \"overcoil\" do\n  version \"1.2.3\"\nend\n",
    );
    world.commit("a template that names a fixed version");
    let output = world.publish(&["--push"]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("has no @VERSION@ or no @SHA256@"),
        "{}",
        text(&output)
    );

    let public = world.public.to_str().unwrap().to_owned();
    let package = world.package(&[]);
    let output = world.script(&[
        "--remote",
        &public,
        "--tap",
        &public,
        "--package",
        package.to_str().unwrap(),
        "--push",
    ]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(
        text(&output).contains("the tap is the repository itself"),
        "{}",
        text(&output)
    );

    assert!(world.public_tags().trim().is_empty());
    assert!(world.tap_cask().is_empty());
    assert!(world.gh_log().is_empty(), "{}", world.gh_log());
}
