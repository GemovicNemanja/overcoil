//! The repository's convention checks (`scripts/check-conventions.sh`, behind `make conventions`,
//! the git hooks and CI's `conventions` and `metadata` jobs) against disposable git repositories.
//! Each test builds a tree in a temporary directory, stages it and runs the script from there.
//! Of this repository the tests read only the script and the commit type table in `AGENTS.md` §9,
//! nothing of its index or history, and change nothing; nothing reaches the network. A tree
//! starts as one that passes every check, each test breaks one rule, and the refusal is compared
//! line for line, so a check taken out of the script fails the tests that pin it. Where git or the
//! shell refuses in its own words, the test compares what the script adds and the shape of the
//! rest. Plan identifiers and emoji in the inputs are put together at run time, because this file
//! is checked by the same script.

use crate::support::Temp;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(test)]
mod tree {
    use super::*;

    pub fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    /// Two pieces of text joined, so that a plan identifier or an emoji never appears whole in
    /// this file's source.
    pub fn id(head: &str, tail: &str) -> String {
        format!("{head}{tail}")
    }

    /// The commit types, read from the table in `AGENTS.md` §9 that states them.
    pub fn types() -> Vec<String> {
        let rules = fs::read_to_string(repo_root().join("AGENTS.md")).unwrap();
        let start = rules.find("### Conventional Commits").unwrap();
        let end = start + rules[start..].find("### Commit hygiene").unwrap();
        let types: Vec<String> = rules[start..end]
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix("| `")?;
                let (name, _) = rest.split_once("` |")?;
                name.bytes()
                    .all(|b| b.is_ascii_lowercase())
                    .then(|| name.to_owned())
            })
            .collect();
        assert!(types.len() > 5, "the type table was found: {types:?}");
        types
    }

    /// What one run of the script wrote and how it ended.
    #[derive(Debug)]
    pub struct Outcome {
        pub code: Option<i32>,
        pub stdout: String,
        pub stderr: String,
    }

    impl Outcome {
        pub fn assert_passes(&self) {
            assert_eq!(
                (self.code, self.stderr.as_str()),
                (Some(0), ""),
                "passes silently: {self:?}"
            );
            assert_eq!(self.stdout, "");
        }

        /// Refused with exit 1 and exactly these complaints, in this order, on standard error.
        pub fn assert_refused(&self, complaints: &[String]) {
            let expected: Vec<String> = complaints
                .iter()
                .map(|complaint| format!("conventions: {complaint}"))
                .collect();
            let written: Vec<&str> = self.stderr.lines().collect();
            assert_eq!(written, expected, "{self:?}");
            assert_eq!(self.code, Some(1), "{self:?}");
            assert_eq!(self.stdout, "");
        }
    }

    /// A git repository in a temporary directory, with a home folder of its own so that no git
    /// configuration of the person's applies, removed when dropped.
    pub struct Tree {
        temp: Temp,
        pub repo: PathBuf,
    }

    impl Tree {
        /// A repository with nothing in it.
        pub fn empty() -> Self {
            let temp = Temp::new();
            let repo = temp.path("repo");
            fs::create_dir_all(&repo).unwrap();
            fs::create_dir_all(temp.path("home")).unwrap();
            let tree = Self { temp, repo };
            tree.git(&["-c", "init.defaultBranch=main", "init", "-q"]);
            tree
        }

        /// A repository whose staged tree passes every check: the rule files, a crate with its
        /// one test executable, and the `cli` crate with the executable kept apart beside it.
        pub fn passing() -> Self {
            let tree = Self::empty();
            tree.write("AGENTS.md", "# Rules\n");
            tree.link("CLAUDE.md", "AGENTS.md");
            tree.write(".cursor/rules/000-core.mdc", "The rules.\n");
            tree.write("crates/demo/CLAUDE.md", "# Agent rules\n");
            tree.write("crates/demo/Cargo.toml", &manifest("demo"));
            tree.write("crates/demo/src/lib.rs", "//! A crate.\n");
            tree.write("crates/demo/tests/it/main.rs", "mod basics;\n");
            tree.write(
                "crates/demo/tests/it/basics.rs",
                "#[test]\nfn passes() {}\n",
            );
            tree.write("crates/cli/CLAUDE.md", "# Agent rules\n");
            tree.write("crates/cli/Cargo.toml", &manifest("cli"));
            tree.write("crates/cli/tests/it/main.rs", "mod commands;\n");
            tree.write("crates/cli/tests/it/commands.rs", "#[test]\nfn runs() {}\n");
            tree.write("crates/cli/tests/signals/main.rs", "mod interrupt;\n");
            tree.write(
                "crates/cli/tests/signals/interrupt.rs",
                "#[test]\nfn stops() {}\n",
            );
            tree
        }

        fn command(&self, program: &Path) -> Command {
            let mut command = Command::new(program);
            command
                .current_dir(&self.repo)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.temp.path("home"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "1+test@users.noreply.github.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "1+test@users.noreply.github.com");
            command
        }

        /// Runs git in the repository and returns what it printed, trimmed.
        pub fn git(&self, args: &[&str]) -> String {
            let output = self.command(&git_program()).args(args).output().unwrap();
            assert!(
                output.status.success(),
                "git {args:?} ended with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        /// Writes a file without staging it.
        pub fn write_untracked(&self, path: &str, bytes: &[u8]) {
            let path = self.repo.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }

        /// Writes a file and stages it.
        pub fn write_bytes(&self, path: &str, bytes: &[u8]) {
            self.write_untracked(path, bytes);
            self.git(&["add", "--", path]);
        }

        pub fn write(&self, path: &str, text: &str) {
            self.write_bytes(path, text.as_bytes());
        }

        /// Creates a symbolic link and stages it.
        pub fn link(&self, path: &str, target: &str) {
            symlink(target, self.repo.join(path)).unwrap();
            self.git(&["add", "--", path]);
        }

        /// Removes a file from the index and the tree.
        pub fn remove(&self, path: &str) {
            self.git(&["rm", "-q", "-f", "--", path]);
        }

        /// An empty commit with this subject; returns its hash.
        pub fn commit(&self, subject: &str) -> String {
            self.git(&["commit", "-q", "--allow-empty", "-m", subject]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// Runs the repository's script from this repository's root with these arguments and
        /// variables.
        pub fn conventions(&self, args: &[&str], vars: &[(&str, &str)]) -> Outcome {
            self.conventions_in("", args, vars)
        }

        /// Runs the repository's script from this directory of the repository.
        pub fn conventions_in(&self, dir: &str, args: &[&str], vars: &[(&str, &str)]) -> Outcome {
            let mut command = self.command(&repo_root().join("scripts/check-conventions.sh"));
            command.current_dir(self.repo.join(dir)).args(args);
            for (name, value) in vars {
                command.env(name, value);
            }
            let output = command.output().unwrap();
            Outcome {
                code: output.status.code(),
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
                stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            }
        }

        /// The default check, the one `make conventions` runs.
        pub fn files(&self) -> Outcome {
            self.conventions(&[], &[])
        }
    }

    /// Git's path, the first `git` on this process's `PATH`. A command that sets `PATH` and names
    /// its program bare is started by the standard library with `fork`, searching the path in
    /// the child; one that names a path is started with `posix_spawn`. On macOS the child of a
    /// fork of this many-threaded process can die before it runs anything, when another thread
    /// held a lock a fork handler takes, and git then seems to fail with nothing on stderr.
    pub fn git_program() -> PathBuf {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| panic!("no git on PATH {path:?}"))
    }

    /// A crate manifest naming `tests/it/main.rs` after the crate, with a table after it.
    pub fn manifest(krate: &str) -> String {
        format!(
            "[package]\nname = \"overcoil-{krate}\"\n\n[[test]]\nname = \"{krate}\"\n\
             path = \"tests/it/main.rs\"\n\n[lints]\nworkspace = true\n"
        )
    }

    pub fn subject(text: &str) -> Outcome {
        Tree::empty().conventions(&["subject", text], &[])
    }

    pub fn branch(name: &str) -> Outcome {
        Tree::empty().conventions(&["branch", name], &[])
    }

    pub fn not_a_subject(text: &str) -> String {
        format!(
            "'{text}': write <type>(<optional-scope>): <summary>, with a type from {}",
            types().join(", ")
        )
    }

    pub fn not_a_branch(name: &str) -> String {
        format!("'{name}': name topic branches <type>/<short-title>, lowercase and hyphenated")
    }

    pub fn undeclared(file: &str, module: &str) -> String {
        format!(
            "{file}: declare it with `mod {module};` in its parent module, or it never compiles"
        )
    }

    pub fn unnamed(krate: &str) -> String {
        format!(
            "crates/{krate}/Cargo.toml: name tests/it/main.rs after the crate, with a [[test]] \
             whose name is \"{krate}\" and path is \"tests/it/main.rs\""
        )
    }

    pub fn second_executable(file: &str, krate: &str) -> String {
        format!(
            "{file}: make its tests modules of crates/{krate}/tests/it/main.rs, not a second test \
             executable"
        )
    }

    pub const BODY: &str = "## Summary\n\nThe end state.\n\n## Why\n\nIssue: none\n\n\
                            The reason.\n\n## Test plan\n\nThe commands run.\n";

    /// A pull request as CI's environment describes it.
    pub struct PullRequest {
        pub title: String,
        pub body: Option<String>,
        pub head_ref: String,
        pub base_sha: String,
        pub head_sha: String,
    }

    impl PullRequest {
        /// A conforming pull request from a topic branch into `main`, for the commits after
        /// `base_sha` up to `head_sha`.
        pub fn between(base_sha: String, head_sha: String) -> Self {
            Self {
                title: "feat(engine): run argv commands".to_owned(),
                body: Some(BODY.to_owned()),
                head_ref: "feat/argv-runner".to_owned(),
                base_sha,
                head_sha,
            }
        }

        /// A conforming pull request over a base commit and two conforming commits on it.
        pub fn conforming(tree: &Tree) -> Self {
            let base_sha = tree.commit("docs: describe the start");
            tree.commit("feat(engine): run argv commands");
            let head_sha = tree.commit("test(engine): cover argv commands");
            Self::between(base_sha, head_sha)
        }

        pub fn vars(&self) -> Vec<(&'static str, &str)> {
            let mut vars = vec![
                ("PR_TITLE", self.title.as_str()),
                ("HEAD_REF", self.head_ref.as_str()),
                ("BASE_SHA", self.base_sha.as_str()),
                ("HEAD_SHA", self.head_sha.as_str()),
            ];
            if let Some(body) = &self.body {
                vars.push(("PR_BODY", body.as_str()));
            }
            vars
        }

        pub fn check(&self, tree: &Tree) -> Outcome {
            tree.conventions(&["pr"], &self.vars())
        }
    }
}

use tree::*;

#[test]
fn a_tree_that_follows_every_rule_passes() {
    Tree::passing().files().assert_passes();
}

#[test]
fn the_files_are_checked_from_the_root_wherever_it_runs() {
    let tree = Tree::passing();
    tree.conventions_in("crates/demo", &[], &[]).assert_passes();
    tree.remove(".cursor/rules/000-core.mdc");
    tree.conventions_in("crates/demo/tests", &[], &[])
        .assert_refused(&["missing the Cursor mirror .cursor/rules/000-core.mdc".to_owned()]);
}

#[test]
fn claude_md_must_be_a_symlink_to_agents_md() {
    let complaint = "CLAUDE.md must be a symlink to AGENTS.md".to_owned();

    let copied = Tree::passing();
    copied.remove("CLAUDE.md");
    copied.write("CLAUDE.md", "# Rules\n");
    copied
        .files()
        .assert_refused(std::slice::from_ref(&complaint));

    let elsewhere = Tree::passing();
    elsewhere.remove("CLAUDE.md");
    elsewhere.write("docs/AGENTS.md", "# Rules\n");
    elsewhere.link("CLAUDE.md", "docs/AGENTS.md");
    elsewhere
        .files()
        .assert_refused(std::slice::from_ref(&complaint));

    let missing = Tree::passing();
    missing.remove("CLAUDE.md");
    missing.files().assert_refused(&[complaint]);
}

#[test]
fn the_cursor_mirror_must_exist() {
    let tree = Tree::passing();
    tree.remove(".cursor/rules/000-core.mdc");
    tree.files()
        .assert_refused(&["missing the Cursor mirror .cursor/rules/000-core.mdc".to_owned()]);
}

#[test]
fn every_crate_needs_its_own_claude_md() {
    let tree = Tree::passing();
    tree.remove("crates/demo/CLAUDE.md");
    tree.files()
        .assert_refused(&["missing crates/demo/CLAUDE.md".to_owned()]);
}

#[test]
fn a_test_file_directly_under_tests_is_refused() {
    let tree = Tree::passing();
    tree.write("crates/demo/tests/extra.rs", "#[test]\nfn alone() {}\n");
    tree.files().assert_refused(&[
        "crates/demo/tests/extra.rs: make it a module of tests/it/main.rs, not a test executable \
         of its own"
            .to_owned(),
    ]);
}

#[test]
fn a_second_test_executable_is_refused() {
    let tree = Tree::passing();
    tree.write("crates/demo/tests/other/main.rs", "mod case;\n");
    tree.write("crates/demo/tests/other/case.rs", "#[test]\nfn runs() {}\n");
    tree.files()
        .assert_refused(&[second_executable("crates/demo/tests/other/main.rs", "demo")]);
}

#[test]
fn only_the_listed_executable_is_kept_apart() {
    // The same layout as the `cli` crate's executable apart, in another crate, is a second
    // executable: the list names a file, not a directory name.
    let elsewhere = Tree::passing();
    elsewhere.write("crates/demo/tests/signals/main.rs", "mod interrupt;\n");
    elsewhere.write(
        "crates/demo/tests/signals/interrupt.rs",
        "#[test]\nfn stops() {}\n",
    );
    elsewhere.files().assert_refused(&[second_executable(
        "crates/demo/tests/signals/main.rs",
        "demo",
    )]);

    // The executable kept apart still declares each of its modules.
    let stray = Tree::passing();
    stray.write(
        "crates/cli/tests/signals/stray.rs",
        "#[test]\nfn lost() {}\n",
    );
    stray
        .files()
        .assert_refused(&[undeclared("crates/cli/tests/signals/stray.rs", "stray")]);
}

#[test]
fn the_test_executable_must_be_named_after_its_crate() {
    let cases: &[(&str, &str)] = &[
        ("no test target", "[package]\nname = \"overcoil-demo\"\n"),
        (
            "named after its directory",
            "[[test]]\nname = \"it\"\npath = \"tests/it/main.rs\"\n",
        ),
        (
            "another path",
            "[[test]]\nname = \"demo\"\npath = \"tests/main.rs\"\n",
        ),
        (
            "the name and the path in two targets",
            "[[test]]\nname = \"demo\"\npath = \"tests/other.rs\"\n\n\
             [[test]]\nname = \"other\"\npath = \"tests/it/main.rs\"\n",
        ),
        (
            "the path in the table after the target",
            "[[test]]\nname = \"demo\"\n\n[lints]\npath = \"tests/it/main.rs\"\n",
        ),
        (
            "a name the crate's name starts",
            "[[test]]\nname = \"demo2\"\npath = \"tests/it/main.rs\"\n",
        ),
        (
            "the name commented out",
            "[[test]]\n# name = \"demo\"\npath = \"tests/it/main.rs\"\n",
        ),
        (
            "a path the executable's path starts",
            "[[test]]\nname = \"demo\"\npath = \"tests/it/main.rs.old\"\n",
        ),
        (
            "the path commented out",
            "[[test]]\nname = \"demo\"\n# path = \"tests/it/main.rs\"\n",
        ),
    ];
    for (case, manifest) in cases {
        let tree = Tree::passing();
        tree.write("crates/demo/Cargo.toml", manifest);
        let outcome = tree.files();
        assert_eq!(outcome.code, Some(1), "{case}: {outcome:?}");
        outcome.assert_refused(&[unnamed("demo")]);
    }
}

#[test]
fn a_test_target_may_order_its_keys_and_sit_among_others() {
    let tree = Tree::passing();
    tree.write(
        "crates/demo/Cargo.toml",
        "[package]\nname = \"overcoil-demo\"\n\n[[bin]]\nname = \"demo\"\npath = \"src/main.rs\"\n\n\
         # The integration tests.\n[[test]]\n# Named after the crate.\npath = \"tests/it/main.rs\"\n\
         name = \"demo\"\n\n[lints]\nworkspace = true\n",
    );
    tree.files().assert_passes();
}

#[test]
fn a_test_module_must_be_declared_by_its_parent() {
    let orphan = Tree::passing();
    orphan.write("crates/demo/tests/it/orphan.rs", "#[test]\nfn lost() {}\n");
    orphan
        .files()
        .assert_refused(&[undeclared("crates/demo/tests/it/orphan.rs", "orphan")]);

    // A declaration commented out declares nothing.
    let commented = Tree::passing();
    commented.write(
        "crates/demo/tests/it/main.rs",
        "mod basics;\n// mod orphan;\n",
    );
    commented.write("crates/demo/tests/it/orphan.rs", "#[test]\nfn lost() {}\n");
    commented
        .files()
        .assert_refused(&[undeclared("crates/demo/tests/it/orphan.rs", "orphan")]);

    // A nested module is declared by its own directory's module, not by main.rs.
    let nested = Tree::passing();
    nested.write(
        "crates/demo/tests/it/main.rs",
        "mod basics;\nmod helper;\nmod support;\n",
    );
    nested.write("crates/demo/tests/it/support/mod.rs", "pub fn help() {}\n");
    nested.write(
        "crates/demo/tests/it/support/helper.rs",
        "pub fn aid() {}\n",
    );
    nested.files().assert_refused(&[undeclared(
        "crates/demo/tests/it/support/helper.rs",
        "helper",
    )]);

    // A directory module no file declares is refused under its directory's name.
    let directory = Tree::passing();
    directory.write("crates/demo/tests/it/support/mod.rs", "pub fn help() {}\n");
    directory
        .files()
        .assert_refused(&[undeclared("crates/demo/tests/it/support/mod.rs", "support")]);
}

#[test]
fn every_way_of_declaring_a_module_is_accepted() {
    let tree = Tree::passing();
    tree.write(
        "crates/demo/tests/it/main.rs",
        "mod basics;\npub mod listed;\n    pub(crate) mod scoped ;\n#[cfg(test)]\nmod support;\nmod nested;\n",
    );
    tree.write("crates/demo/tests/it/listed.rs", "\n");
    tree.write("crates/demo/tests/it/scoped.rs", "\n");
    tree.write("crates/demo/tests/it/support/mod.rs", "pub mod helper;\n");
    tree.write("crates/demo/tests/it/support/helper.rs", "\n");
    tree.write("crates/demo/tests/it/nested.rs", "mod inner;\n");
    tree.write("crates/demo/tests/it/nested/inner.rs", "\n");
    tree.files().assert_passes();
}

#[test]
fn an_emoji_in_a_tracked_file_is_refused() {
    // One character from each range the check names.
    let emoji = [
        '\u{1F000}',
        '\u{1F600}',
        '\u{1FAFF}',
        '\u{2600}',
        '\u{2705}',
        '\u{27BF}',
        '\u{2B50}',
        '\u{2B55}',
        '\u{FE0F}',
    ];
    let tree = Tree::passing();
    let text: String = emoji
        .iter()
        .map(|character| format!("a line with {character} in it\n"))
        .collect();
    tree.write("docs/notes.md", &format!("A plain first line.\n{text}"));
    let complaints: Vec<String> = (2..=emoji.len() + 1)
        .map(|line| format!("docs/notes.md:{line}: remove the emoji"))
        .collect();
    tree.files().assert_refused(&complaints);
}

#[test]
fn characters_beside_the_emoji_ranges_are_accepted() {
    let tree = Tree::passing();
    tree.write(
        "docs/notes.md",
        "Section \u{a7}9, caf\u{e9}, x \u{2192} y, \u{25FF}, \u{27C0}, \u{2B4F}, \u{2B56}, \u{FE0E}, \
         \u{1EFFF}, \u{1FB00}.\n",
    );
    tree.files().assert_passes();
}

#[test]
fn a_bare_state_beside_the_core_is_refused() {
    let tree = Tree::passing();
    tree.write(
        "apps/macos/Shell/Sheet.swift",
        "import OvercoilCore\nimport SwiftUI\n\nstruct Sheet: View {\n    @State var open = false\n    \
         @SwiftUI.State private var shown = false\n    let state: OvercoilCore.State\n}\n",
    );
    tree.files().assert_refused(&[
        "apps/macos/Shell/Sheet.swift:5: write @SwiftUI.State; the core declares a State"
            .to_string(),
    ]);
}

#[test]
fn a_bare_state_without_the_core_is_accepted() {
    let tree = Tree::passing();
    tree.write(
        "apps/macos/Shell/Plain.swift",
        "import SwiftUI\n\nstruct Plain: View {\n    @State var open = false\n    @StateObject var model = Model()\n}\n",
    );
    tree.write(
        "apps/macos/Shell/Qualified.swift",
        "import OvercoilCore\nimport SwiftUI\n\nstruct Qualified: View {\n    @SwiftUI.State var open = false\n    \
         @StateObject var model = Model()\n}\n",
    );
    tree.files().assert_passes();
}

#[test]
fn only_tracked_text_files_are_read() {
    let smile = '\u{1F600}';
    let tree = Tree::passing();
    tree.write_untracked("docs/draft.md", format!("{smile}\n").as_bytes());
    tree.link("docs/link.md", "draft.md");
    // A file in an image format, which perl reads as binary.
    let mut binary = b"\x89PNG\r\n\x1a\n\0\0\0 ".to_vec();
    binary.extend_from_slice(format!("{smile} {}\n", id("P0-", "12")).as_bytes());
    tree.write_bytes("docs/image.bin", &binary);
    tree.files().assert_passes();
}

#[test]
fn plan_identifiers_in_a_tracked_file_are_refused() {
    let mut found = vec![
        id("P0-", "12"),
        id("A", "1"),
        id("B", "9"),
        id("D", "1"),
        id("M2.", "10"),
        id("Phase ", "3"),
        id("phase ", "0"),
        id("Track ", "A"),
        id("Track ", "B"),
        id("UI-", "foundation"),
        id("UI-", "settings-access"),
    ];
    for letter in ["F", "J", "K", "L", "N", "P", "Q", "Y"] {
        found.push(id(letter, "4"));
    }
    let tree = Tree::passing();
    let text: String = found
        .iter()
        .map(|identifier| format!("Work on {identifier}, then rest.\n"))
        .collect();
    tree.write("docs/notes.md", &text);
    let complaints: Vec<String> = found
        .iter()
        .enumerate()
        .map(|(index, identifier)| {
            format!(
                "docs/notes.md:{}: remove the plan identifier \"{identifier}\"",
                index + 1
            )
        })
        .collect();
    tree.files().assert_refused(&complaints);
}

#[test]
fn near_misses_of_plan_identifiers_are_accepted() {
    let tree = Tree::passing();
    let near = [
        "u8 and v2",
        "C1, E2, G3, H4 and Z9",
        "A10 and B0",
        "XA1 and D12",
        "lowercase a1, d1 and p2",
        "M1.0 and M10.2",
        "P0- and P012",
        "Phase X, phases 3 and Phase3",
        "Track C and Tracks A",
        "UI-Review, GUI-library, UI- and ui-review",
    ];
    tree.write("docs/notes.md", &format!("{}\n", near.join("\n")));
    tree.files().assert_passes();
}

#[test]
fn fixture_directories_may_name_plan_identifiers() {
    let named = format!("{} and {}.\n", id("Phase ", "1"), id("P0-", "3"));
    let tree = Tree::passing();
    tree.write("spec/format/fixtures/case.json", &named);
    tree.write("fixtures/top.json", &named);
    tree.files().assert_passes();

    // Only a directory named fixtures, and no document at the root.
    let elsewhere = Tree::passing();
    elsewhere.write("ARCHITECTURE.md", &named);
    elsewhere.write("spec/format/myfixtures/case.json", &named);
    let first = id("Phase ", "1");
    elsewhere.files().assert_refused(&[
        format!("ARCHITECTURE.md:1: remove the plan identifier \"{first}\""),
        format!("spec/format/myfixtures/case.json:1: remove the plan identifier \"{first}\""),
    ]);

    // Neither may hold an emoji.
    let emoji = Tree::passing();
    emoji.write("ARCHITECTURE.md", "\u{1F600}\n");
    emoji.write("spec/format/fixtures/case.json", "\u{1F600}\n");
    emoji.files().assert_refused(&[
        "ARCHITECTURE.md:1: remove the emoji".to_owned(),
        "spec/format/fixtures/case.json:1: remove the emoji".to_owned(),
    ]);
}

#[test]
fn every_broken_rule_is_reported_in_one_run() {
    let tree = Tree::passing();
    tree.remove("CLAUDE.md");
    tree.remove(".cursor/rules/000-core.mdc");
    tree.remove("crates/demo/CLAUDE.md");
    tree.write("crates/demo/tests/extra.rs", "\n");
    tree.write("crates/demo/tests/it/orphan.rs", "\n");
    tree.write(
        "docs/notes.md",
        &format!("\u{1F600} and {}\n", id("Phase ", "2")),
    );
    tree.files().assert_refused(&[
        "CLAUDE.md must be a symlink to AGENTS.md".to_owned(),
        "missing the Cursor mirror .cursor/rules/000-core.mdc".to_owned(),
        "missing crates/demo/CLAUDE.md".to_owned(),
        "crates/demo/tests/extra.rs: make it a module of tests/it/main.rs, not a test executable \
         of its own"
            .to_owned(),
        undeclared("crates/demo/tests/it/orphan.rs", "orphan"),
        "docs/notes.md:1: remove the emoji".to_owned(),
        format!(
            "docs/notes.md:1: remove the plan identifier \"{}\"",
            id("Phase ", "2")
        ),
    ]);
}

#[test]
fn every_type_the_rules_name_is_accepted() {
    for name in types() {
        subject(&format!("{name}: change a thing")).assert_passes();
        subject(&format!("{name}(engine-2)!: change a thing")).assert_passes();
        branch(&format!("{name}/change-a-thing")).assert_passes();
    }
    subject("revert: feat(engine): run argv commands").assert_passes();
    subject("fix(format): reject YAML anchors in Cargo.toml").assert_passes();
}

#[test]
fn a_subject_needs_a_type_and_a_summary() {
    for text in [
        "add a thing",
        "feature: add a thing",
        "Feat: add a thing",
        "feat(Engine): add a thing",
        "feat(-engine): add a thing",
        "feat(): add a thing",
        "feat engine: add a thing",
        "feat:add a thing",
        "feat:  add a thing",
        "feat: ",
        "feat!(engine): add a thing",
    ] {
        subject(text).assert_refused(&[not_a_subject(text)]);
    }
}

#[test]
fn a_summary_starts_lowercase_and_ends_without_a_period() {
    subject("feat: Add a thing").assert_refused(&[
        "'feat: Add a thing': start the summary with a lowercase letter".to_owned(),
    ]);
    subject("feat: add a thing.")
        .assert_refused(&["'feat: add a thing.': drop the trailing period".to_owned()]);
    subject("feat(engine): Add a thing.").assert_refused(&[
        "'feat(engine): Add a thing.': start the summary with a lowercase letter".to_owned(),
        "'feat(engine): Add a thing.': drop the trailing period".to_owned(),
    ]);
}

#[test]
fn a_subject_stays_under_seventy_characters() {
    let at = |length: usize, last: char| {
        let mut text = "feat: ".to_owned();
        while text.chars().count() < length - 1 {
            text.push('a');
        }
        text.push(last);
        text
    };
    subject(&at(69, 'a')).assert_passes();
    // Characters are counted, not bytes.
    subject(&at(69, '\u{e9}')).assert_passes();
    let long = at(70, 'a');
    subject(&long).assert_refused(&[format!("'{long}': keep it under 70 characters")]);
}

#[test]
fn a_subject_carries_no_emoji_or_plan_identifiers() {
    let smiling = "feat: add a thing \u{1F600}";
    subject(smiling).assert_refused(&[format!("'{smiling}': remove the emoji")]);
    let planned = format!("feat: finish {}", id("Phase ", "2"));
    subject(&planned).assert_refused(&[format!("'{planned}': remove plan identifiers")]);
    // Matched as written: a ticket in lowercase is a word like any other.
    subject(&format!("feat: add {} support", id("b", "2"))).assert_passes();
    let redesign = format!("feat(app): start {}", id("UI-", "library"));
    subject(&redesign).assert_refused(&[format!("'{redesign}': remove plan identifiers")]);
    subject("feat(app): start ui-library").assert_passes();
}

#[test]
fn a_branch_is_a_type_and_a_lowercase_hyphenated_title() {
    branch("test/conventions-script").assert_passes();
    branch("fix/utf8-in-2-places").assert_passes();
    for name in [
        "conventions-script",
        "feature/conventions",
        "Test/conventions",
        "test/Conventions",
        "test/conventions_script",
        "test/conventions-",
        "test/-conventions",
        "test/conventions--script",
        "test/",
        "test/nested/title",
        "test(scope)/conventions",
        "main",
    ] {
        branch(name).assert_refused(&[not_a_branch(name)]);
    }
}

#[test]
fn a_branch_carries_no_plan_identifiers_in_either_case() {
    for name in [
        id("feat/a", "1-runner"),
        id("feat/runner-for-p0-", "12"),
        id("feat/runner-", "j3"),
    ] {
        branch(&name).assert_refused(&[format!("'{name}': remove plan identifiers")]);
    }
    let upper = id("feat/A", "1-runner");
    branch(&upper).assert_refused(&[
        not_a_branch(&upper),
        format!("'{upper}': remove plan identifiers"),
    ]);
}

#[test]
fn a_branch_may_say_ui_in_lowercase() {
    // The UI series is matched in capitals only, and a branch is lowercase.
    branch("build/ui-snapshots").assert_passes();
}

#[test]
fn an_unknown_check_is_a_usage_error() {
    let outcome = Tree::empty().conventions(&["everything"], &[]);
    assert_eq!(outcome.code, Some(2), "{outcome:?}");
    assert_eq!(outcome.stderr, "conventions: unknown check 'everything'\n");
    for check in ["subject", "branch"] {
        let outcome = Tree::empty().conventions(&[check], &[]);
        assert_ne!(outcome.code, Some(0), "{check}: {outcome:?}");
        assert!(
            outcome
                .stderr
                .contains(&format!("usage: check-conventions.sh {check} <")),
            "{check}: {outcome:?}"
        );
    }
}

#[test]
fn a_conforming_pull_request_passes() {
    let tree = Tree::empty();
    PullRequest::conforming(&tree).check(&tree).assert_passes();
}

#[test]
fn the_pull_request_title_is_checked_as_a_subject() {
    let tree = Tree::empty();
    let mut request = PullRequest::conforming(&tree);
    request.title = "Run argv commands.".to_owned();
    request
        .check(&tree)
        .assert_refused(&[not_a_subject("Run argv commands.")]);
    request.title = format!("feat: finish {}", id("Track ", "B"));
    request.check(&tree).assert_refused(&[format!(
        "'feat: finish {}': remove plan identifiers",
        id("Track ", "B")
    )]);
}

#[test]
fn a_pull_request_comes_from_a_topic_branch() {
    let tree = Tree::empty();
    let mut request = PullRequest::conforming(&tree);
    request.head_ref = "Argv_Runner".to_owned();
    request
        .check(&tree)
        .assert_refused(&[not_a_branch("Argv_Runner")]);
    request.head_ref = id("feat/argv-", "f2");
    request.check(&tree).assert_refused(&[format!(
        "'{}': remove plan identifiers",
        id("feat/argv-", "f2")
    )]);
}

/// The refusal of an address, for the commit or role `place` names.
#[cfg(test)]
fn not_no_reply(place: &str) -> String {
    format!(
        "{place}: use your GitHub no-reply address, <id>+<login>@users.noreply.github.com; set it \
         with git config user.email"
    )
}

#[test]
fn the_next_commit_carries_no_reply_addresses() {
    let tree = Tree::empty();
    tree.conventions(&["address"], &[]).assert_passes();
    // GitHub's own address, which it commits a merge with.
    tree.conventions(
        &["address"],
        &[("GIT_COMMITTER_EMAIL", "noreply@github.com")],
    )
    .assert_passes();
    for address in [
        "person@example.com",
        "users.noreply.github.com",
        "person@users.noreply.github.com.example.com",
        "",
    ] {
        tree.conventions(&["address"], &[("GIT_AUTHOR_EMAIL", address)])
            .assert_refused(&[not_no_reply("the commit's author")]);
        tree.conventions(&["address"], &[("GIT_COMMITTER_EMAIL", address)])
            .assert_refused(&[not_no_reply("the commit's committer")]);
    }
}

#[test]
fn every_commit_address_between_base_and_head_is_checked() {
    let tree = Tree::empty();
    tree.git(&["config", "user.name", "Test"]);
    let commit = |author: &str, subject: &str| {
        tree.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "--author",
            &format!("Test <{author}>"),
            "-m",
            subject,
        ]);
        tree.git(&["rev-parse", "--short", "HEAD"])
    };
    commit("before@example.com", "docs: write before the base");
    let base_sha = tree.commit("docs: describe the start");
    let own = commit("person@example.com", "feat(engine): run argv commands");
    tree.git(&["checkout", "-q", "-b", "side", &base_sha]);
    tree.commit("fix: mend a side thing");
    tree.git(&["checkout", "-q", "main"]);
    tree.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge branch 'side'",
        "side",
    ]);
    tree.git(&[
        "commit",
        "-q",
        "--amend",
        "--author",
        "Test <merger@example.com>",
        "--no-edit",
    ]);
    let merge = tree.git(&["rev-parse", "--short", "HEAD"]);
    let outcome = PullRequest::between(base_sha, tree.git(&["rev-parse", "HEAD"])).check(&tree);
    outcome.assert_refused(&[
        not_no_reply(&format!("commit {merge}'s author")),
        not_no_reply(&format!("commit {own}'s author")),
    ]);
    // The refusal is often pasted into a report, so it leaves the address out.
    assert!(!outcome.stderr.contains("example.com"), "{outcome:?}");
}

#[test]
fn the_body_needs_each_template_section() {
    let tree = Tree::empty();
    let mut request = PullRequest::conforming(&tree);
    let missing = |section: &str| format!("the pull request body needs a '{section}' section");
    for section in ["## Summary", "## Why", "## Test plan"] {
        request.body = Some(BODY.replace(section, "Some heading"));
        request.check(&tree).assert_refused(&[missing(section)]);
    }
    let all = [
        missing("## Summary"),
        missing("## Why"),
        missing("## Test plan"),
    ];
    request.body = Some(String::new());
    request.check(&tree).assert_refused(&all);
    request.body = None;
    request.check(&tree).assert_refused(&all);
}

#[test]
fn a_section_is_its_own_heading_line() {
    let tree = Tree::empty();
    let mut request = PullRequest::conforming(&tree);
    for heading in [
        "### Why",
        "## Why not",
        "## why",
        "##Why",
        " ## Why",
        "## Why ",
        "The ## Why",
    ] {
        request.body = Some(BODY.replace("## Why", heading));
        request
            .check(&tree)
            .assert_refused(&["the pull request body needs a '## Why' section".to_owned()]);
    }
    // GitHub sends a body written in its editor with carriage returns.
    request.body = Some(BODY.replace('\n', "\r\n"));
    request.check(&tree).assert_passes();
}

#[test]
fn a_heading_on_the_first_or_last_line_of_the_body_counts() {
    let tree = Tree::empty();
    let mut request = PullRequest::conforming(&tree);
    for body in [
        "## Summary\n## Why\n## Test plan",
        "## Summary\n## Why\n## Test plan\n",
        "## Summary\n## Why\n## Test plan\n\n\n",
        "## Summary\r\n## Why\r\n## Test plan\r\n",
    ] {
        request.body = Some(body.to_owned());
        request.check(&tree).assert_passes();
    }
}

#[test]
fn every_commit_subject_between_base_and_head_is_checked() {
    let tree = Tree::empty();
    tree.commit("Started before the base");
    let base_sha = tree.commit("docs: describe the start");
    tree.commit("Add argv commands");
    tree.commit("feat(engine): run argv commands");
    tree.git(&["checkout", "-q", "-b", "side"]);
    tree.commit("fix: Mend a side thing.");
    tree.git(&["checkout", "-q", "main"]);
    tree.commit("test(engine): cover argv commands");
    tree.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge branch 'side'",
        "side",
    ]);
    let request = PullRequest::between(base_sha, tree.git(&["rev-parse", "HEAD"]));
    // Newest first, as git lists them; the merge commit and the commits up to the base are left
    // out.
    request.check(&tree).assert_refused(&[
        "'fix: Mend a side thing.': start the summary with a lowercase letter".to_owned(),
        "'fix: Mend a side thing.': drop the trailing period".to_owned(),
        not_a_subject("Add argv commands"),
    ]);
}

#[test]
fn a_commit_with_no_subject_is_refused() {
    let tree = Tree::empty();
    let base_sha = tree.commit("docs: describe the start");
    tree.git(&[
        "commit",
        "-q",
        "--allow-empty",
        "--allow-empty-message",
        "-m",
        "",
    ]);
    let head_sha = tree.commit("feat(engine): run argv commands");
    PullRequest::between(base_sha, head_sha)
        .check(&tree)
        .assert_refused(&[not_a_subject("")]);
}

#[test]
fn commits_git_cannot_list_are_refused() {
    // A base the clone doesn't hold, as a shallow checkout would leave it.
    let tree = Tree::empty();
    let mut request = PullRequest::conforming(&tree);
    request.base_sha = "0".repeat(40);
    let mut outcome = request.check(&tree);
    // Git says why in its own words first; the script's refusal is the rest, and is all of it.
    let (git, script): (Vec<&str>, Vec<&str>) = outcome
        .stderr
        .lines()
        .partition(|line| line.starts_with("fatal: "));
    assert_eq!(git.len(), 1, "{outcome:?}");
    outcome.stderr = script.iter().map(|line| format!("{line}\n")).collect();
    outcome.assert_refused(&[format!(
        "git can't list the commits in {}..{}",
        request.base_sha, request.head_sha
    )]);
}

#[test]
fn a_pull_request_with_no_commit_to_check_passes() {
    // The base is the head.
    let tree = Tree::empty();
    let head_sha = tree.commit("docs: describe the start");
    PullRequest::between(head_sha.clone(), head_sha)
        .check(&tree)
        .assert_passes();

    // Only a merge commit after the base, whose parents the base already holds.
    let tree = Tree::empty();
    tree.commit("docs: describe the start");
    tree.git(&["checkout", "-q", "-b", "side"]);
    let side = tree.commit("fix: mend a side thing");
    tree.git(&["checkout", "-q", "main"]);
    let main = tree.commit("feat(engine): run argv commands");
    tree.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge branch 'side'",
        "side",
    ]);
    let base_sha = tree.git(&["rev-parse", "HEAD"]);
    let head_sha = tree.git(&[
        "commit-tree",
        "HEAD^{tree}",
        "-p",
        &main,
        "-p",
        &side,
        "-m",
        "Merge branch 'side' again",
    ]);
    PullRequest::between(base_sha, head_sha)
        .check(&tree)
        .assert_passes();
}

#[test]
fn a_pull_request_described_without_a_variable_is_refused() {
    let tree = Tree::empty();
    let request = PullRequest::conforming(&tree);
    for name in ["PR_TITLE", "HEAD_REF", "BASE_SHA", "HEAD_SHA"] {
        let vars: Vec<(&str, &str)> = request
            .vars()
            .into_iter()
            .filter(|(var, _)| *var != name)
            .collect();
        let outcome = tree.conventions(&["pr"], &vars);
        assert_ne!(outcome.code, Some(0), "{name}: {outcome:?}");
        // The shell refuses in its own words, on one line whose start names the script and line
        // differently from one shell version to another.
        let written: Vec<&str> = outcome.stderr.lines().collect();
        assert_eq!(written.len(), 1, "{name}: {outcome:?}");
        assert!(
            written[0].ends_with(&format!(" {name}: parameter null or not set")),
            "{name}: {outcome:?}"
        );
    }
}
