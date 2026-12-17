//! Artifact admission against `spec/results/fixtures/artifacts.json`, and the walk and the
//! cleanup on real directories this test creates: byte order, both bounds, links that are
//! removed as links, and the `ARCHITECTURE.md` §10.2 invariant that cleanup stays inside the directory
//! it was given.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use overcoil_engine::artifacts::{
    self, BUDGET_BYTES, Bounds, Entry, EntryKind, MAX_DEPTH, MAX_ENTRIES,
};
use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_fixtures::{Manifest, check_cases};
use serde_json::{Value, json};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A directory under the system temporary directory, removed when dropped.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("overcoil-artifacts-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("artifacts")).unwrap();
            fs::create_dir_all(dir.join("outside")).unwrap();
            Self(dir)
        }

        pub fn artifacts(&self) -> PathBuf {
            self.0.join("artifacts")
        }

        pub fn outside(&self) -> PathBuf {
            self.0.join("outside")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn write(root: &Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    pub fn without_messages(diagnostics: &[ResultsDiagnostic]) -> Value {
        Value::Array(
            diagnostics
                .iter()
                .map(|diagnostic| {
                    assert!(
                        diagnostic.message.as_deref().is_some_and(|m| !m.is_empty()),
                        "every diagnostic has a message"
                    );
                    json!({
                        "code": diagnostic.code.as_str(),
                        "severity": diagnostic.severity.as_str(),
                        "field": diagnostic.field,
                    })
                })
                .collect(),
        )
    }

    /// Every path under `root` that is not a directory, relative and sorted.
    pub fn tree(root: &Path) -> Vec<String> {
        fn visit(dir: &Path, prefix: &str, out: &mut Vec<String>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                let path = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                if entry.file_type().unwrap().is_dir() {
                    visit(&entry.path(), &path, out);
                } else {
                    out.push(path);
                }
            }
        }
        let mut out = Vec::new();
        visit(root, "", &mut out);
        out.sort();
        out
    }

    pub fn paths(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.path.as_str()).collect()
    }
}

use helpers::*;

#[test]
fn admission_decides_as_the_fixtures_say() {
    let manifest = Manifest::load("results", "artifacts").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let entries: Vec<Entry> = input["entries"]
            .as_array()
            .ok_or("no entries")?
            .iter()
            .map(|entry| Entry {
                path: entry["path"].as_str().unwrap_or_default().to_owned(),
                kind: match entry["kind"].as_str() {
                    Some("file") => EntryKind::File,
                    Some("symlink") => EntryKind::Symlink,
                    Some("directory") => EntryKind::Directory,
                    _ => EntryKind::Other,
                },
                size: entry["size"].as_u64().unwrap_or_default(),
            })
            .collect();
        let budget = input["budget_remaining"].as_u64().ok_or("no budget")?;
        let bounds = Bounds {
            max_entries: input["max_entries"].as_u64().ok_or("no bound")? as usize,
            max_depth: input["max_depth"].as_u64().ok_or("no bound")? as usize,
        };
        let decision = artifacts::decide(entries, budget, budget, bounds);
        let kept = json!(paths(&decision.kept));
        if kept != expected["kept"] {
            return Err(format!("kept {kept}"));
        }
        if json!(decision.removed) != expected["removed"] {
            return Err(format!("removed {:?}", decision.removed));
        }
        let diagnostics = without_messages(&decision.diagnostics);
        if diagnostics != expected["diagnostics"] {
            return Err(format!("diagnostics {diagnostics}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_runtime_walks_with_the_contracts_bounds() {
    assert_eq!(MAX_ENTRIES, 10_000);
    assert_eq!(MAX_DEPTH, 32);
    assert_eq!(BUDGET_BYTES, 1_073_741_824);
    assert_eq!(
        Bounds::RUNTIME,
        Bounds {
            max_entries: 10_000,
            max_depth: 32
        }
    );
}

/// The walk meets paths in byte order even where directory order and path order differ: `a.txt`
/// sorts before `a/x`, because `.` comes before `/`.
#[test]
fn the_walk_meets_paths_in_byte_order() {
    let scratch = Scratch::new("order");
    let dir = scratch.artifacts();
    write(&dir, "a/x", b"x");
    write(&dir, "a.txt", b"t");
    write(&dir, "B.md", b"b");
    write(&dir, "a-b", b"-");
    let entries = artifacts::scan(&dir, Bounds::RUNTIME).unwrap();
    assert_eq!(paths(&entries), ["B.md", "a-b", "a.txt", "a", "a/x"]);
    let decision = artifacts::decide(entries, 2, BUDGET_BYTES, Bounds::RUNTIME);
    assert_eq!(paths(&decision.kept), ["B.md", "a-b"]);
    assert_eq!(decision.removed, ["a.txt", "a/x"]);
}

#[test]
fn a_walk_past_either_bound_stops_and_says_so() {
    let scratch = Scratch::new("bounds");
    let dir = scratch.artifacts();
    for name in ["a", "b", "c", "d"] {
        write(&dir, name, b"1");
    }
    write(&dir, "deep/er/still/file", b"1");
    let bounds = Bounds {
        max_entries: 3,
        max_depth: 2,
    };
    let entries = artifacts::scan(&dir, bounds).unwrap();
    assert_eq!(entries.len(), 4, "one entry past the bound, and no more");
    let decision = artifacts::decide(entries, 100, 100, bounds);
    assert_eq!(paths(&decision.kept), ["a", "b", "c"]);
    assert_eq!(
        without_messages(&decision.diagnostics),
        json!([{"code": "artifact_count_exceeded", "severity": "warning", "field": null}])
    );

    // Depth: a file three levels down is past a bound of two, and the walk goes no deeper.
    let bounds = Bounds {
        max_entries: 100,
        max_depth: 2,
    };
    let entries = artifacts::scan(&dir, bounds).unwrap();
    assert!(
        !paths(&entries).contains(&"deep/er/still/file"),
        "{entries:?}"
    );
    let decision = artifacts::decide(entries, 100, 100, bounds);
    assert_eq!(paths(&decision.kept), ["a", "b", "c", "d"]);
    assert_eq!(
        without_messages(&decision.diagnostics),
        json!([{"code": "artifact_count_exceeded", "severity": "warning", "field": null}])
    );
}

/// `ARCHITECTURE.md` §10.2: artifact cleanup stays inside Overcoil-owned directories. Links to a file
/// and to a directory outside are skipped and removed as links; what they pointed at is intact.
#[test]
fn cleanup_removes_links_as_links_and_touches_nothing_outside() {
    let scratch = Scratch::new("links");
    let dir = scratch.artifacts();
    let outside = scratch.outside();
    write(&outside, "keep.txt", b"mine");
    write(&outside, "folder/inner.txt", b"mine too");
    write(&dir, "report.md", b"report");
    write(&dir, "sub/data.csv", b"1,2");
    write(&dir, "sub/drop.bin", b"too big");
    std::os::unix::fs::symlink(outside.join("keep.txt"), dir.join("file-link")).unwrap();
    std::os::unix::fs::symlink(outside.join("folder"), dir.join("dir-link")).unwrap();
    std::os::unix::fs::symlink(outside.join("folder"), dir.join("sub").join("nested-link"))
        .unwrap();
    let socket = std::os::unix::net::UnixListener::bind(dir.join("sock")).unwrap();

    let entries = artifacts::scan(&dir, Bounds::RUNTIME).unwrap();
    let decision = artifacts::decide(entries, 9, BUDGET_BYTES, Bounds::RUNTIME);
    assert_eq!(paths(&decision.kept), ["report.md", "sub/data.csv"]);
    assert_eq!(
        decision.removed,
        [
            "dir-link",
            "file-link",
            "sock",
            "sub/drop.bin",
            "sub/nested-link"
        ]
    );
    assert_eq!(
        without_messages(&decision.diagnostics),
        json!([
            {"code": "artifact_entry_skipped", "severity": "warning", "field": null},
            {"code": "artifact_budget_exhausted", "severity": "error", "field": null},
        ])
    );
    assert!(
        decision.diagnostics[0]
            .message
            .as_deref()
            .unwrap()
            .starts_with("4 entries"),
        "the warning names how many"
    );
    assert!(
        decision.diagnostics[1]
            .message
            .as_deref()
            .unwrap()
            .contains(&BUDGET_BYTES.to_string()),
        "the error names the budget"
    );

    let kept: BTreeSet<String> = decision.kept.iter().map(|e| e.path.clone()).collect();
    artifacts::remove_unkept(&dir, &kept).unwrap();
    drop(socket);
    assert_eq!(tree(&dir), ["report.md", "sub/data.csv"]);
    assert_eq!(tree(&outside), ["folder/inner.txt", "keep.txt"]);
    assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"mine");

    // Nothing kept: every directory goes, and the artifact directory itself stays.
    artifacts::remove_unkept(&dir, &BTreeSet::new()).unwrap();
    assert!(fs::read_dir(&dir).unwrap().next().is_none());
    assert_eq!(tree(&outside), ["folder/inner.txt", "keep.txt"]);
}

/// A command that replaced its artifact directory with a link gets nothing admitted, and the
/// link is removed without touching what it pointed at.
#[test]
fn an_artifact_directory_that_is_a_link_is_never_followed() {
    let scratch = Scratch::new("dir-link");
    let dir = scratch.artifacts();
    let outside = scratch.outside();
    write(&outside, "keep.txt", b"mine");
    fs::remove_dir(&dir).unwrap();
    std::os::unix::fs::symlink(&outside, &dir).unwrap();
    assert!(artifacts::scan(&dir, Bounds::RUNTIME).unwrap().is_empty());
    artifacts::remove_unkept(&dir, &BTreeSet::from(["keep.txt".to_owned()])).unwrap();
    assert!(fs::symlink_metadata(&dir).is_err(), "the link is gone");
    assert_eq!(tree(&outside), ["keep.txt"]);
    // A missing directory is nothing to walk and nothing to remove.
    assert!(artifacts::scan(&dir, Bounds::RUNTIME).unwrap().is_empty());
    artifacts::remove_unkept(&dir, &BTreeSet::new()).unwrap();
}

#[test]
fn the_type_is_a_hint_from_the_final_extension() {
    for (name, expected) in [
        ("report.md", Some("text/markdown")),
        ("out/run.log", Some("text/plain")),
        ("notes.TXT", Some("text/plain")),
        ("data.tar.zip", Some("application/zip")),
        ("photo.jpeg", Some("image/jpeg")),
        ("archive.tar.gz", None),
        ("README", None),
        (".md", None),
        ("dir.md/file", None),
    ] {
        assert_eq!(artifacts::media_type(name), expected, "{name}");
    }
}
