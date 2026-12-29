//! The check for what must never be committed to a public repository (`scripts/check-private.sh`,
//! behind `make private-check`, the `commit-msg` hook and CI) against disposable git repositories.
//! Each starts from a tree that passes, each test adds one thing the check refuses, and the
//! refusal is compared line for line. What it refuses is put together at run time, because this
//! file is checked by the same script.

use crate::support::Temp;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[cfg(test)]
mod tree {
    use super::*;

    pub const CHANGELOG_HEAD: &str = "# Changelog\n\nThe notes of each published version.\n";

    /// A repository in a temporary directory whose tracked files pass the check.
    pub struct Tree {
        temp: Temp,
        pub repo: PathBuf,
    }

    impl Tree {
        pub fn passing() -> Self {
            let temp = Temp::new();
            let repo = temp.path("repo");
            fs::create_dir_all(&repo).unwrap();
            let tree = Self { temp, repo };
            tree.git(&["init", "--quiet", "--initial-branch=main"]);
            tree.write(
                "ARCHITECTURE.md",
                "# Architecture\n\n## 1. Product\n\n### 1.1 What it is\n\nSee §1.1.\n\n\
                 ## 2. Rules\n\n1. A numbered rule.\n",
            );
            tree.write(
                "AGENTS.md",
                "# Rules\n\n## 4. Principles\n\nAs `ARCHITECTURE.md` §1.1 says.\n",
            );
            tree.write("CHANGELOG.md", CHANGELOG_HEAD);
            tree.write(
                "docs/notes.md",
                "Cites `ARCHITECTURE.md` §1.1 and §2, `AGENTS.md` §4.1, and [the rules](../AGENTS.md#rules).\n\n\
                 Write to person@example.com, clone git@github.com:owner/tool.git, open\n\
                 /Users/someone/Overcoil or `~/Overcoil`.\n",
            );
            tree
        }

        fn command(&self, program: &str) -> Command {
            let mut command = Command::new(program);
            command
                .current_dir(&self.repo)
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", self.temp.path("home"))
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                // Git may guess who commits from the account it runs in, which a CI runner's
                // account doesn't let it do. Refusing the guess makes every machine the same.
                .envs([
                    ("GIT_CONFIG_COUNT", "1"),
                    ("GIT_CONFIG_KEY_0", "user.useConfigOnly"),
                    ("GIT_CONFIG_VALUE_0", "true"),
                ]);
            command
        }

        pub fn git(&self, args: &[&str]) {
            // A merge needs a committer even when it stops before committing.
            let output = self
                .command("git")
                .args(args)
                .envs([
                    ("GIT_COMMITTER_NAME", "Test"),
                    ("GIT_COMMITTER_EMAIL", "test@example.com"),
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
        }

        /// Commits what is staged under a no-reply address, or as `person`.
        pub fn commit(&self, message: &str, person: &str) -> String {
            let (name, email) = person.trim_end_matches('>').split_once(" <").unwrap();
            let output = self
                .command("git")
                .args(["commit", "--quiet", "--allow-empty", "-m", message])
                .envs([
                    ("GIT_AUTHOR_NAME", name),
                    ("GIT_AUTHOR_EMAIL", email),
                    ("GIT_COMMITTER_NAME", "Test"),
                    ("GIT_COMMITTER_EMAIL", "test@example.com"),
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let head = self
                .command("git")
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap();
            String::from_utf8(head.stdout).unwrap()[..10].to_owned()
        }

        /// Writes a file and stages it.
        pub fn write(&self, path: &str, text: &str) {
            let file = self.repo.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
            self.git(&["add", "--", path]);
        }

        /// Writes a file of any bytes and stages it.
        pub fn write_bytes(&self, path: &str, bytes: &[u8]) {
            fs::write(self.repo.join(path), bytes).unwrap();
            self.git(&["add", "--", path]);
        }

        /// The check with `text` on standard input.
        pub fn check_input(&self, args: &[&str], text: &str) -> Output {
            let script = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../scripts/check-private.sh")
                .canonicalize()
                .unwrap();
            let mut child = self
                .command(script.to_str().unwrap())
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = child.stdin.take().unwrap();
            input.write_all(text.as_bytes()).unwrap();
            drop(input);
            child.wait_with_output().unwrap()
        }

        /// The clone's own list of private words.
        pub fn words(&self, text: &str) {
            fs::create_dir_all(self.repo.join(".git/info")).unwrap();
            fs::write(self.repo.join(".git/info/private-words"), text).unwrap();
        }

        pub fn check(&self, args: &[&str]) -> Output {
            let script = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../scripts/check-private.sh")
                .canonicalize()
                .unwrap();
            self.command(script.to_str().unwrap())
                .args(args)
                .output()
                .unwrap()
        }

        /// The check's complaints about the tracked files, without their `private: ` prefix.
        pub fn complaints(&self) -> Vec<String> {
            said(&self.check(&[]))
        }
    }

    /// What a refusal said, line by line; a check that passed says nothing.
    pub fn said(output: &Output) -> Vec<String> {
        let lines: Vec<String> = String::from_utf8_lossy(&output.stderr)
            .lines()
            .map(|line| line.strip_prefix("private: ").unwrap_or(line).to_owned())
            .collect();
        assert_eq!(output.status.success(), lines.is_empty(), "{output:?}");
        lines
    }

    pub fn joined(pieces: &[&str]) -> String {
        pieces.concat()
    }

    /// A PNG of these chunks alone, each a type and its data.
    pub fn png(chunks: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in chunks {
            bytes.extend(u32::try_from(data.len()).unwrap().to_be_bytes());
            bytes.extend(kind.as_bytes());
            bytes.extend(data);
            // The checksum, which nothing here reads.
            bytes.extend([0; 4]);
        }
        bytes
    }

    /// `data` as a zlib stream of one stored block whose bytes stay readable, with each byte of it
    /// shifted by the caller first when they shouldn't.
    pub fn zlib(data: &[u8]) -> Vec<u8> {
        let length = u16::try_from(data.len()).unwrap();
        let mut bytes = vec![0x78, 0x01, 0x01];
        bytes.extend(length.to_le_bytes());
        bytes.extend((!length).to_le_bytes());
        bytes.extend(data);
        let (mut a, mut b) = (1u32, 0u32);
        for byte in data {
            a = (a + u32::from(*byte)) % 65521;
            b = (b + a) % 65521;
        }
        bytes.extend(((b << 16) | a).to_be_bytes());
        bytes
    }
}

use tree::*;

#[test]
fn a_tree_with_made_up_names_passes() {
    assert_eq!(Tree::passing().complaints(), Vec::<String>::new());
}

#[test]
fn what_names_a_person_a_machine_or_a_key_is_refused() {
    let address = joined(&["jo.do@", "company.com"]);
    let home = joined(&["/Users/", "jodo"]);
    let linux = joined(&["/home/", "jodo"]);
    let key = joined(&["-----BEGIN OPENSSH ", "PRIVATE KEY-----"]);
    let alias = joined(&["git@", "github.com-work:owner/tool.git"]);
    let cases = [
        (
            address.clone(),
            format!("the email address \"{address}\"; use a reserved domain such as example.com"),
        ),
        (
            format!("cd {home}/Code"),
            "the home folder path of \"jodo\"; write ~ or /Users/someone".to_owned(),
        ),
        (
            format!("in {linux}."),
            "the home folder path of \"jodo\"; write ~ or /Users/someone".to_owned(),
        ),
        (key, "a private key".to_owned()),
        (
            alias,
            "a git address through a host alias; write https://github.com/ or git@github.com:"
                .to_owned(),
        ),
    ];
    for (text, refusal) in cases {
        let tree = Tree::passing();
        tree.write("src/lib.rs", &format!("//! A crate.\n// {text}\n"));
        let complaints = tree.complaints();
        assert_eq!(
            complaints.first(),
            Some(&format!("src/lib.rs:2: {refusal}")),
            "{text}: {complaints:?}"
        );
    }
}

#[test]
fn only_tracked_files_are_read_and_a_fixture_may_show_a_key() {
    let tree = Tree::passing();
    let address = joined(&["jo.do@", "company.com"]);
    fs::write(tree.repo.join("draft.md"), &address).unwrap();
    tree.write(
        "spec/format/fixtures/key.json",
        &joined(&["{\"text\": \"-----BEGIN ", "PRIVATE KEY-----\"}\n"]),
    );
    assert_eq!(tree.complaints(), Vec::<String>::new());

    // A fixture's addresses are checked like any other text's.
    tree.write("spec/format/fixtures/person.json", &format!("{address}\n"));
    assert_eq!(tree.complaints().len(), 1);
}

#[test]
fn a_word_on_the_clones_own_list_is_refused_without_repeating_it() {
    let tree = Tree::passing();
    tree.words("# Names only I know.\n\nacme[- ]rocket\nblue\\s+moon\n");
    assert_eq!(tree.complaints(), Vec::<String>::new());
    tree.write("docs/plan.md", "First.\nThe ACME rocket flies.\n");
    tree.write("acme-rocket.md", "Nothing.\n");
    let complaints = tree.complaints();
    assert_eq!(
        complaints,
        [
            "acme-rocket.md: a word on line 3 of your list of private words",
            "docs/plan.md:2: a word on line 3 of your list of private words",
        ]
    );

    // A line that is no pattern is said, rather than leaving the word unchecked.
    let broken = Tree::passing();
    broken.words("acme(\n");
    assert_eq!(
        broken.complaints(),
        ["your list of private words: line 1 is no pattern"]
    );
}

#[test]
fn a_commit_message_is_checked_up_to_what_git_drops() {
    let tree = Tree::passing();
    tree.words("acme\n");
    let message = |text: &str| {
        let file = tree.repo.join("message");
        fs::write(&file, text).unwrap();
        said(&tree.check(&["message", file.to_str().unwrap()]))
    };
    let address = joined(&["jo.do@", "company.com"]);
    assert_eq!(
        message(
            "feat: add a thing\n\nCo-Authored-By: Claude <noreply@anthropic.com>\n\
             # On branch acme\n# ------------------------ >8 ------------------------\n+acme\n"
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        message(&format!(
            "feat: add a thing for acme\n\nAsked by {address}.\n"
        )),
        [
            "commit message:1: a word on line 1 of your list of private words".to_owned(),
            format!(
                "commit message:3: the email address \"{address}\"; use a reserved domain such as \
                 example.com"
            ),
        ]
    );
}

#[test]
fn a_link_or_a_citation_to_nothing_is_refused() {
    let tree = Tree::passing();
    // The document's name apart from the section, or this file would cite it.
    let doc = "ARCHITECTURE.md";
    tree.write(
        "docs/notes.md",
        &format!(
            "[Gone](gone.md), [out](../../out.md), [kept](https://example.com/x), `[code](gone.md)`.\n\
             `{doc}` \u{a7}1.7, `{doc}` section 9 and `AGENTS.md` \u{a7}5.\n\n\
             ```\n[Fenced](gone.md)\n```\n\n<img src=\"images/gone.png\">\n"
        ),
    );
    let link = |line: u32, target: &str| {
        format!("docs/notes.md:{line}: links to {target}, which the repository does not hold")
    };
    let citation = |doc: &str, section: &str| {
        format!("docs/notes.md:2: cites {doc} \u{a7}{section}, which {doc} has no heading for")
    };
    let mut complaints = tree.complaints();
    // The two documents' citations on one line come in no order.
    complaints.sort();
    assert_eq!(
        complaints,
        [
            link(1, "../../out.md"),
            link(1, "gone.md"),
            citation("AGENTS.md", "5"),
            citation(doc, "1.7"),
            citation(doc, "9"),
            link(8, "images/gone.png"),
        ]
    );

    // A document's own bare section signs are its citations too.
    let own = Tree::passing();
    own.write(
        "ARCHITECTURE.md",
        "# Architecture\n\n## 1. Product\n\n### 1.1 What it is\n\nSee §1.4 and `AGENTS.md`.\n",
    );
    own.write("docs/notes.md", "Nothing.\n");
    own.write("AGENTS.md", "# Rules\n\n## 4. Principles\n");
    // The line names the other document, so its sections are read as that one's.
    assert_eq!(
        own.complaints(),
        ["ARCHITECTURE.md:7: cites AGENTS.md §1.4, which AGENTS.md has no heading for"]
    );
}

#[test]
fn a_large_file_is_refused() {
    let tree = Tree::passing();
    tree.write("at-the-limit.txt", &"a\n".repeat(5 * 1024 * 1024 / 2));
    assert_eq!(tree.complaints(), Vec::<String>::new());
    tree.write("video.txt", &"a\n".repeat(5 * 1024 * 1024 / 2 + 1));
    assert_eq!(tree.complaints(), ["video.txt: larger than 5 MB"]);
}

#[test]
fn a_changelog_goes_newest_first_with_dated_headings() {
    let sections = |sections: &[(&str, &str)]| {
        let mut text = CHANGELOG_HEAD.to_owned();
        for (heading, notes) in sections {
            text.push_str(&format!("\n## {heading}\n\n{notes}\n"));
        }
        text
    };
    let good = Tree::passing();
    good.write(
        "CHANGELOG.md",
        &sections(&[
            (
                "0.10.0 - 2026-01-02",
                "A new surface.\n\n```text\n## not a heading\n```",
            ),
            ("0.9.10 - 2026-01-02", "A fix."),
            ("0.9.2 - 2026-01-01", "Another, and [a link](#install)."),
        ]),
    );
    assert_eq!(good.complaints(), Vec::<String>::new());

    let shape = "a section heading that is not \"## <major>.<minor>.<patch> - <YYYY-MM-DD>\"";
    let cases = [
        (sections(&[("0.9.0", "No date.")]), format!("5: {shape}")),
        (
            sections(&[("v0.9.0 - 2026-01-02", "A v.")]),
            format!("5: {shape}"),
        ),
        (
            sections(&[
                ("0.9.9 - 2026-01-02", "A fix."),
                ("0.10.0 - 2026-01-02", "Compared as numbers."),
            ]),
            "9: version 0.10.0 is not below the version above it, 0.9.9; sections go newest \
             first, each version once"
                .to_owned(),
        ),
        (
            sections(&[
                ("0.9.1 - 2026-01-02", "Once."),
                ("0.9.1 - 2026-01-02", "Twice."),
            ]),
            "9: version 0.9.1 is not below the version above it, 0.9.1; sections go newest \
             first, each version once"
                .to_owned(),
        ),
        (
            sections(&[("0.9.2 - 2026-01-01", "A."), ("0.9.1 - 2026-02-01", "B.")]),
            "9: dated 2026-02-01, after the version above it (2026-01-01)".to_owned(),
        ),
        (
            sections(&[("0.9.1 - 2026-01-02", "Fixed in #123.")]),
            "7: the bare \"#123\"; say what changed instead".to_owned(),
        ),
    ];
    for (body, refusal) in cases {
        let tree = Tree::passing();
        tree.write("CHANGELOG.md", &body);
        assert_eq!(
            tree.complaints(),
            [format!("CHANGELOG.md:{refusal}")],
            "{body}"
        );
    }

    let none = Tree::passing();
    none.git(&["rm", "--quiet", "-f", "CHANGELOG.md"]);
    assert_eq!(
        none.complaints(),
        ["CHANGELOG.md: missing; it holds each published version's notes"]
    );
}

const TEST: &str = "Test <test@example.com>";

#[test]
fn what_one_commit_adds_and_the_next_removes_is_refused() {
    let tree = Tree::passing();
    tree.words("acme\n");
    // What the base already holds was published before, so it isn't the range's to answer for.
    tree.write("old.md", "Acme was here.\n");
    let base = tree.commit("chore: start", TEST);
    tree.git(&["rm", "--quiet", "old.md"]);
    tree.commit("chore: drop a file", TEST);
    let home = joined(&["/Users/", "jodo"]);
    tree.write("docs/plan.md", &format!("One.\nIn {home}.\nFor Acme.\n"));
    // A line that looks like a diff's header is a line like any other.
    tree.write("notes.txt", "++ b/acme.md\n");
    // An attribute that calls a file binary doesn't hide it.
    tree.write(".gitattributes", "*.dat -diff\n");
    tree.write("list.dat", "acme\n");
    tree.write("acme.txt", "");
    let added = tree.commit("docs: plan", TEST);
    tree.git(&[
        "rm",
        "--quiet",
        "docs/plan.md",
        "notes.txt",
        "list.dat",
        "acme.txt",
    ]);
    tree.commit("docs: drop the plan", TEST);

    assert_eq!(tree.complaints(), Vec::<String>::new(), "the tree is clean");
    let word = "a word on line 1 of your list of private words";
    let mut said_of_history = said(&tree.check(&["--history", &base]));
    said_of_history.sort();
    assert_eq!(
        said_of_history,
        [
            format!("commit {added}: acme.txt: {word}"),
            format!(
                "commit {added}: docs/plan.md:2: the home folder path of \"jodo\"; write ~ or \
                 /Users/someone"
            ),
            format!("commit {added}: docs/plan.md:3: {word}"),
            format!("commit {added}: list.dat:1: {word}"),
            format!("commit {added}: notes.txt:1: {word}"),
        ]
    );
    // Up to the commit before it, and over no commit at all, there is nothing to refuse.
    assert_eq!(
        said(&tree.check(&["--history", &base, &format!("{added}~1")])),
        Vec::<String>::new()
    );
    assert_eq!(
        said(&tree.check(&["--history", "HEAD"])),
        Vec::<String>::new()
    );
}

#[test]
fn a_commits_people_message_and_merges_are_read_too() {
    let tree = Tree::passing();
    tree.words("acme\n");
    let base = tree.commit("chore: start", TEST);
    let address = joined(&["jo.do@", "company.com"]);
    let commit = tree.commit("docs: a\n\nFor Acme.", &format!("Jo Do <{address}>"));
    assert_eq!(
        said(&tree.check(&["--history", &base])),
        [
            format!(
                "commit {commit}: author: the email address \"{address}\"; use a reserved domain \
                 such as example.com"
            ),
            format!("commit {commit}: message:3: a word on line 1 of your list of private words"),
        ]
    );

    // A line only the merge itself holds.
    let merged = Tree::passing();
    merged.words("acme\n");
    let base = merged.commit("chore: start", TEST);
    merged.git(&["checkout", "--quiet", "-b", "side"]);
    merged.commit("docs: side", TEST);
    merged.git(&["checkout", "--quiet", "main"]);
    merged.commit("docs: main", TEST);
    merged.git(&["merge", "--quiet", "--no-ff", "--no-commit", "side"]);
    merged.write("merged.md", "Acme.\n");
    let merge = merged.commit("chore: merge", TEST);
    assert_eq!(
        said(&merged.check(&["--history", &base])),
        [format!(
            "commit {merge}: merged.md:1: a word on line 1 of your list of private words"
        )]
    );
}

#[test]
fn a_word_broken_over_two_lines_is_refused_in_a_commit() {
    let tree = Tree::passing();
    tree.words("acme[- ]rocket\nbluemoon\n");
    tree.write("kept.md", "The acme\n\nend\n");
    let base = tree.commit("chore: start", TEST);
    // Two added lines, an added line after one that was there, and a comment's marker between.
    tree.write("kept.md", "The acme\nrocket.\n\nend\n");
    tree.write(
        "lib.rs",
        "/// Flies the acme\n/// rocket to the blue\n/// moon.\n",
    );
    let commit = tree.commit("docs: a\n\nAbout the acme\nrocket.", TEST);
    let word =
        |n: u32| format!("with the next line, a word on line {n} of your list of private words");
    assert_eq!(
        said(&tree.check(&["--history", &base])),
        [
            format!("commit {commit}: message:3: {}", word(1)),
            format!("commit {commit}: kept.md:1: {}", word(1)),
            format!("commit {commit}: lib.rs:1: {}", word(1)),
            format!("commit {commit}: lib.rs:2: {}", word(2)),
        ]
    );
}

#[test]
fn the_text_inside_a_file_that_is_no_text_is_read() {
    let address = joined(&["jo.do@", "company.com"]);
    let word = "a word on line 1 of your list of private words";
    let wide: Vec<u8> = "For Acme only".bytes().flat_map(|b| [b, 0]).collect();
    let compressed = {
        let mut data = b"Comment\0\0".to_vec();
        data.extend(zlib(b"acme"));
        data
    };
    let cases: Vec<(Vec<u8>, String)> = vec![
        (
            format!("\0\u{1}\u{2}{address}\0").into_bytes(),
            format!("the email address \"{address}\"; use a reserved domain such as example.com"),
        ),
        ([vec![0xff, 0xfe], wide].concat(), word.to_owned()),
        // A chunk's text is read however short, and the image's own data is not text.
        (
            png(&[("IHDR", vec![0; 13]), ("tEXt", b"Author\0Acme".to_vec())]),
            word.to_owned(),
        ),
        (png(&[("zTXt", compressed)]), word.to_owned()),
        (
            png(&[(
                "iTXt",
                [b"T\0\x01\0en\0\0".to_vec(), zlib(b"acme")].concat(),
            )]),
            word.to_owned(),
        ),
    ];
    for (n, (bytes, refusal)) in cases.into_iter().enumerate() {
        let tree = Tree::passing();
        tree.words("acme\n");
        let base = tree.commit("chore: start", TEST);
        tree.write_bytes("image.png", &bytes);
        assert_eq!(
            tree.complaints(),
            [format!("image.png: its text: {refusal}")],
            "case {n}"
        );
        let added = tree.commit("docs: an image", TEST);
        tree.git(&["rm", "--quiet", "image.png"]);
        tree.commit("docs: no image", TEST);
        assert_eq!(
            said(&tree.check(&["--history", &base])),
            [format!("commit {added}: image.png: its text: {refusal}")],
            "case {n}"
        );
    }

    let clean = Tree::passing();
    clean.words("acme\n");
    clean.write_bytes(
        "image.png",
        &png(&[
            ("tEXt", b"Software\0A drawing program".to_vec()),
            ("zTXt", b"Broken\0\0no stream".to_vec()),
        ]),
    );
    assert_eq!(clean.complaints(), Vec::<String>::new());
}

#[test]
fn any_text_is_checked_from_a_file_or_standard_input() {
    let tree = Tree::passing();
    tree.words("acme\n");
    let address = joined(&["jo.do@", "company.com"]);
    // A heading is no comment here, unlike in a commit message.
    let text = format!("feat: a thing\n\n# For Acme\n\nAsked by {address}.\nac\nme\n");
    let refusals = [
        "text:3: a word on line 1 of your list of private words".to_owned(),
        format!(
            "text:5: the email address \"{address}\"; use a reserved domain such as example.com"
        ),
        "text:6: with the next line, a word on line 1 of your list of private words".to_owned(),
    ];
    assert_eq!(said(&tree.check_input(&["--text", "-"], &text)), refusals);
    let file = tree.repo.join("../body.md");
    fs::write(&file, &text).unwrap();
    assert_eq!(
        said(&tree.check(&["--text", file.to_str().unwrap()])),
        refusals
    );
    assert_eq!(said(&tree.check(&["--text", "../body.md"])), refusals);
    assert_eq!(
        said(&tree.check_input(&["--text", "-"], "A fix.\n")),
        Vec::<String>::new()
    );
    assert!(!tree.check(&["--text", "gone.md"]).status.success());
}

#[test]
fn a_history_from_no_commit_is_an_error() {
    let tree = Tree::passing();
    tree.commit("chore: start", TEST);
    assert_eq!(
        said(&tree.check(&["--history", "nowhere"])),
        ["no commit nowhere to read the history from"]
    );
    assert_eq!(
        said(&tree.check(&["--history", "HEAD", "nowhere"])),
        ["no commit nowhere to read the history to"]
    );
}

#[test]
fn an_unknown_argument_is_a_usage_error() {
    let output = Tree::passing().check(&["--everything"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}
