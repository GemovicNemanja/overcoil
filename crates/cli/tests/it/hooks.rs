//! The clone's git hooks (`scripts/hooks.sh`, behind `make setup` and `make check`) against
//! disposable git repositories: they are copies in the clone's own git folder, so checking out a
//! branch never runs a hook that branch brings.

use crate::support::Temp;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(test)]
mod clone {
    use super::*;

    /// A repository holding the script and two hooks, on `main`, with a branch `outside` that adds
    /// a `post-checkout` hook and changes `pre-commit`. Each hook of the branch writes `ran`
    /// beside the repository.
    pub struct Clone {
        temp: Temp,
        pub repo: PathBuf,
    }

    impl Clone {
        pub fn new() -> Self {
            let temp = Temp::new();
            let repo = temp.path("repo");
            fs::create_dir_all(repo.join("scripts")).unwrap();
            let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/hooks.sh");
            fs::copy(script, repo.join("scripts/hooks.sh")).unwrap();
            let clone = Self { temp, repo };
            clone.git(&["init", "--quiet", "--initial-branch=main"]);
            clone.hook("pre-commit", "exit 0");
            clone.hook("commit-msg", "exit 0");
            clone.commit("main");
            clone.git(&["checkout", "--quiet", "-b", "outside"]);
            let ran = format!("echo ran >> '{}'", clone.marker().display());
            clone.hook("post-checkout", &ran);
            clone.hook("pre-commit", &ran);
            clone.commit("outside");
            clone.git(&["checkout", "--quiet", "main"]);
            clone
        }

        pub fn marker(&self) -> PathBuf {
            self.temp.path("ran")
        }

        pub fn installed(&self, hook: &str) -> PathBuf {
            self.repo.join(".git/hooks").join(hook)
        }

        pub fn hook(&self, name: &str, body: &str) {
            let file = self.repo.join(".githooks").join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }

        fn commit(&self, message: &str) {
            self.git(&["add", "--all"]);
            self.git(&["commit", "--quiet", "-m", message]);
        }

        pub fn installed_names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.repo.join(".git/hooks"))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| !name.ends_with(".sample"))
                .collect();
            names.sort();
            names
        }

        fn command(&self, program: &str) -> Command {
            let mut command = Command::new(program);
            command
                .current_dir(&self.repo)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.temp.path("home"))
                .env("GIT_CONFIG_GLOBAL", self.temp.path("gitconfig"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .envs([
                    ("GIT_AUTHOR_NAME", "Test"),
                    ("GIT_AUTHOR_EMAIL", "test@example.com"),
                    ("GIT_COMMITTER_NAME", "Test"),
                    ("GIT_COMMITTER_EMAIL", "test@example.com"),
                ]);
            command
        }

        pub fn git(&self, args: &[&str]) {
            let output = self.command("git").args(args).output().unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        }

        pub fn global(&self, text: &str) {
            fs::write(self.temp.path("gitconfig"), text).unwrap();
        }

        pub fn hooks(&self, action: &str, env: &[(&str, &str)]) -> Output {
            self.command("/bin/bash")
                .args(["scripts/hooks.sh", action])
                .envs(env.iter().copied())
                .output()
                .unwrap()
        }

        /// What `check` said, which never fails.
        pub fn said(&self, env: &[(&str, &str)]) -> String {
            let output = self.hooks("check", env);
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stderr).unwrap()
        }

        pub fn hooks_path(&self) -> Option<String> {
            let output = self
                .command("git")
                .args(["config", "--get", "core.hooksPath"])
                .output()
                .unwrap();
            output
                .status
                .success()
                .then(|| String::from_utf8(output.stdout).unwrap().trim().to_owned())
        }
    }
}

use clone::Clone;

#[test]
fn checking_out_a_branch_never_runs_the_hooks_it_brings() {
    let clone = Clone::new();
    // The setting an earlier setup made, under which the branch's hook does run.
    clone.git(&["config", "core.hooksPath", ".githooks"]);
    clone.git(&["checkout", "--quiet", "outside"]);
    assert!(clone.marker().exists(), "the case this guards against");
    clone.git(&["checkout", "--quiet", "main"]);
    fs::remove_file(clone.marker()).unwrap();

    let output = clone.hooks("install", &[]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(clone.hooks_path(), None);
    for hook in ["pre-commit", "commit-msg"] {
        assert_eq!(
            fs::read(clone.installed(hook)).unwrap(),
            fs::read(clone.repo.join(".githooks").join(hook)).unwrap()
        );
    }
    assert_eq!(clone.said(&[]), "");

    clone.git(&["checkout", "--quiet", "outside"]);
    let tree = clone.repo.parent().unwrap().join("tree");
    clone.git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        tree.to_str().unwrap(),
        "outside",
    ]);
    // Its changed pre-commit doesn't run either: the copy does.
    clone.git(&["commit", "--quiet", "--allow-empty", "-m", "a commit"]);
    assert!(!clone.marker().exists());
}

#[test]
fn the_check_says_the_copies_are_out_of_date_and_installs_nothing() {
    let clone = Clone::new();
    let stale = |hook: &str| {
        format!(
            "hooks: this clone's {hook} hook is missing or out of date; read .githooks, then run \
             make setup\n"
        )
    };
    assert_eq!(
        clone.said(&[]),
        format!("{}{}", stale("commit-msg"), stale("pre-commit"))
    );
    assert!(!clone.installed("pre-commit").exists());
    assert_eq!(
        clone.said(&[("CI", "true")]),
        "",
        "a runner makes no commit"
    );

    // Installing again changes nothing, and unsets nothing that isn't set.
    for _ in 0..2 {
        assert!(clone.hooks("install", &[]).status.success());
    }
    let before = fs::read(clone.installed("pre-commit")).unwrap();
    clone.hook("pre-commit", "echo changed");
    assert_eq!(clone.said(&[]), stale("pre-commit"));
    assert_eq!(fs::read(clone.installed("pre-commit")).unwrap(), before);

    clone.git(&["config", "core.hooksPath", ".githooks"]);
    assert_eq!(
        clone.said(&[]),
        format!(
            "hooks: core.hooksPath is .githooks, so git runs hooks from there; run make setup\n{}",
            stale("pre-commit")
        )
    );
}

#[test]
fn setup_on_main_takes_away_what_setup_on_another_branch_installed() {
    let clone = Clone::new();
    clone.git(&["checkout", "--quiet", "outside"]);
    assert!(clone.hooks("install", &[]).status.success());
    clone.git(&["checkout", "--quiet", "main"]);
    assert!(clone.marker().exists(), "the hook the branch brought ran");
    fs::remove_file(clone.marker()).unwrap();

    let said = clone.said(&[]);
    assert!(
        said.contains("git runs a post-checkout hook in this clone that .githooks doesn't have"),
        "{said}"
    );
    assert!(said.contains("pre-commit hook is missing or out of date"));

    let output = clone.hooks("install", &[]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains("removed the post-checkout hook, which .githooks doesn't have")
    );
    assert_eq!(clone.installed_names(), ["commit-msg", "pre-commit"]);
    assert_eq!(clone.said(&[]), "");
    clone.git(&["checkout", "--quiet", "--detach"]);
    assert!(!clone.marker().exists());
}

#[test]
fn a_hook_the_person_made_is_named_and_left_alone() {
    // One git runs beside ours, one in the place of ours, and one of ours changed since.
    for (hook, installed_first) in [
        ("post-merge", false),
        ("pre-commit", false),
        ("pre-commit", true),
    ] {
        let clone = Clone::new();
        clone.git(&["config", "core.hooksPath", ".githooks"]);
        if installed_first {
            assert!(clone.hooks("install", &[]).status.success());
        }
        let before = clone.installed_names();
        let mine = clone.installed(hook);
        fs::create_dir_all(mine.parent().unwrap()).unwrap();
        fs::write(&mine, "#!/bin/sh\necho mine\n").unwrap();
        let output = clone.hooks("install", &[]);
        assert_eq!(output.status.code(), Some(1), "{hook}: {output:?}");
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(said.contains("so nothing was installed"), "{said}");
        assert!(
            said.contains(&format!("{hook}; read it, and remove it with: rm ")),
            "{said}"
        );
        assert_eq!(fs::read_to_string(&mine).unwrap(), "#!/bin/sh\necho mine\n");
        let mut after = before;
        after.push(hook.to_owned());
        after.sort();
        after.dedup();
        assert_eq!(clone.installed_names(), after);

        fs::remove_file(&mine).unwrap();
        assert!(clone.hooks("install", &[]).status.success());
        assert_eq!(clone.said(&[]), "");
    }
}

#[test]
fn a_hooks_path_in_a_worktrees_own_configuration_is_said_and_unset() {
    let clone = Clone::new();
    assert!(clone.hooks("install", &[]).status.success());
    clone.git(&["config", "extensions.worktreeConfig", "true"]);
    let tree = clone.repo.parent().unwrap().join("tree");
    let tree = tree.to_str().unwrap();
    clone.git(&["worktree", "add", "--quiet", "--detach", tree]);
    clone.git(&[
        "-C",
        tree,
        "config",
        "--worktree",
        "core.hooksPath",
        ".githooks",
    ]);
    assert_eq!(clone.hooks_path(), None, "this worktree has none");
    let said = clone.said(&[]);
    assert!(
        said.starts_with("hooks: core.hooksPath is .githooks in a worktree's own configuration, "),
        "{said}"
    );
    assert!(clone.hooks("install", &[]).status.success());
    assert_eq!(clone.said(&[]), "");
}

#[test]
fn a_hooks_path_set_for_every_repository_is_refused() {
    let clone = Clone::new();
    clone.global("[core]\n\thooksPath = /elsewhere\n");
    let output = clone.hooks("install", &[]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("sets core.hooksPath to /elsewhere"),
        "{output:?}"
    );
    assert!(!clone.installed("pre-commit").exists());

    let unknown = clone.hooks("remove", &[]);
    assert_eq!(unknown.status.code(), Some(2), "{unknown:?}");
}
