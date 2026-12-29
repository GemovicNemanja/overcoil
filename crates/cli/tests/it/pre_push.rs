//! The `pre-push` hook (`.githooks/pre-push`) through real pushes to a bare repository beside the
//! checkout: what the remote lacks is read, and only that.

use crate::support::Temp;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(test)]
mod world {
    use super::*;

    /// A checkout with the hook installed, whose `origin` is a bare repository that already holds
    /// a commit with a word the list calls private, which was public before the list knew it.
    pub struct World {
        temp: Temp,
        pub repo: PathBuf,
        pub bare: PathBuf,
    }

    impl World {
        pub fn new() -> Self {
            let temp = Temp::new();
            let repo = temp.path("repo");
            let bare = temp.path("remote.git");
            fs::create_dir_all(repo.join("scripts")).unwrap();
            let world = Self { temp, repo, bare };
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            fs::copy(
                root.join("scripts/check-private.sh"),
                world.repo.join("scripts/check-private.sh"),
            )
            .unwrap();
            let bare = world.bare.to_str().unwrap().to_owned();
            world.git(&["init", "--quiet", "--bare", "--initial-branch=main", &bare]);
            world.git(&["init", "--quiet", "--initial-branch=main"]);
            world.git(&["remote", "add", "origin", &bare]);
            world.commit("old.md", "Acme was here.\n");
            world.git(&["push", "--quiet", "origin", "main"]);
            fs::create_dir_all(world.repo.join(".git/hooks")).unwrap();
            fs::copy(
                root.join(".githooks/pre-push"),
                world.repo.join(".git/hooks/pre-push"),
            )
            .unwrap();
            fs::create_dir_all(world.repo.join(".git/info")).unwrap();
            fs::write(world.repo.join(".git/info/private-words"), "acme\n").unwrap();
            world
        }

        pub fn run(&self, args: &[&str]) -> Output {
            Command::new("git")
                .args(args)
                .current_dir(&self.repo)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.temp.path("home"))
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .envs([
                    ("GIT_AUTHOR_NAME", "Test"),
                    ("GIT_AUTHOR_EMAIL", "test@example.com"),
                    ("GIT_COMMITTER_NAME", "Test"),
                    ("GIT_COMMITTER_EMAIL", "test@example.com"),
                ])
                .output()
                .unwrap()
        }

        pub fn git(&self, args: &[&str]) -> String {
            let output = self.run(args);
            assert!(output.status.success(), "git {args:?}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        }

        pub fn commit(&self, path: &str, text: &str) {
            fs::write(self.repo.join(path), text).unwrap();
            self.git(&["add", "--all"]);
            self.git(&["commit", "--quiet", "-m", "docs: change a file"]);
        }

        /// The refs the bare repository holds.
        pub fn refs(&self) -> Vec<String> {
            let bare = self.bare.to_str().unwrap();
            self.git(&["-C", bare, "for-each-ref", "--format=%(refname)"])
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// A push that must be refused, with what it said.
        pub fn refused(&self, args: &[&str]) -> String {
            let before = self.refs();
            let output = self.run(&[&["push", "--quiet"], args].concat());
            let said = String::from_utf8_lossy(&output.stderr).into_owned();
            assert!(!output.status.success(), "{args:?}: {said}");
            assert_eq!(self.refs(), before);
            assert!(!said.to_lowercase().contains("acme"), "never repeated");
            said
        }

        pub fn pushed(&self, args: &[&str]) {
            self.git(&[&["push", "--quiet"], args].concat());
        }
    }
}

use world::World;

const WORD: &str = "a word on line 1 of your list of private words";

#[test]
fn a_push_is_read_for_what_the_remote_lacks() {
    let world = World::new();
    world.commit("new.md", "A clean line.\n");
    // The remote's own old commit isn't this push's to answer for, on a known branch or a new one.
    world.pushed(&["origin", "main"]);
    world.git(&["checkout", "--quiet", "-b", "docs/one"]);
    world.commit("one.md", "One.\n");
    world.pushed(&["origin", "docs/one"]);
    // Nor when the remote is named by its address alone.
    world.git(&["checkout", "--quiet", "-b", "docs/two"]);
    world.commit("two.md", "Two.\n");
    world.pushed(&[world.bare.to_str().unwrap(), "docs/two"]);

    world.commit("two.md", "For Acme.\n");
    world.commit("two.md", "Two again.\n");
    let said = world.refused(&["origin", "docs/two"]);
    assert!(said.contains(&format!("two.md:1: {WORD}")), "{said}");
    assert!(said.contains("refs/heads/docs/two brings something"));
    // Under a clean ref beside it, nothing is pushed either.
    world.refused(&["origin", "main:refs/heads/docs/three", "docs/two"]);
}

#[test]
fn names_and_tag_messages_are_read_and_a_deletion_is_not() {
    let world = World::new();
    world.commit("new.md", "A clean line.\n");
    let said = world.refused(&["origin", "main:refs/heads/docs/acme"]);
    assert!(
        said.contains(WORD) && said.contains("the name of a branch or a tag is refused"),
        "{said}"
    );

    world.git(&["tag", "-a", "v1", "-m", "One.\n\nFor Acme."]);
    let said = world.refused(&["origin", "v1"]);
    assert!(
        said.contains("the message of refs/tags/v1 is refused"),
        "{said}"
    );
    // A tag of that tag carries it along.
    world.git(&["tag", "-a", "v2", "-m", "Two.", "v1"]);
    let said = world.refused(&["origin", "v2"]);
    assert!(
        said.contains("the message of refs/tags/v2 is refused"),
        "{said}"
    );
    world.git(&["tag", "acme-3"]);
    world.refused(&["origin", "acme-3"]);

    world.git(&["tag", "-a", "v4", "-m", "Four."]);
    world.git(&["tag", "v5"]);
    world.pushed(&["origin", "v4", "v5"]);
    assert_eq!(
        world.refs(),
        ["refs/heads/main", "refs/tags/v4", "refs/tags/v5"]
    );
    world.git(&["tag", "tree", "HEAD^{tree}"]);
    let said = world.refused(&["origin", "refs/tags/tree"]);
    assert!(said.contains("names no commit"), "{said}");

    // A name that must go can be deleted.
    let bare = world.bare.to_str().unwrap();
    world.git(&["-C", bare, "branch", "acme", "main"]);
    world.pushed(&["origin", ":refs/heads/acme", ":refs/tags/v4"]);
    assert_eq!(world.refs(), ["refs/heads/main", "refs/tags/v5"]);
}

#[test]
fn a_remote_nobody_configured_gets_the_whole_history_read() {
    let world = World::new();
    let other = world.repo.join("../other.git");
    let other = other.to_str().unwrap();
    world.git(&["init", "--quiet", "--bare", other]);
    let output = world.run(&["push", "--quiet", other, "main"]);
    assert!(!output.status.success());
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(said.contains(&format!("old.md:1: {WORD}")), "{said}");
}
