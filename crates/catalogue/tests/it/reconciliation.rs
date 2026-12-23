//! Scanning, reconciliation, conflicts and resolution over disposable directory trees: what a
//! file's arrival, edit, move, removal and return look like, what an offline root does to its
//! entries, and how a reference resolves when identities or names collide.

use crate::support;

use std::fs;
use std::os::unix::fs::symlink;

use overcoil_catalogue::{
    Availability, Change, MAX_DEPTH, Resolution, ResolveError, Retired, ScanOptions,
    UnavailableReason, availability, directories, is_scanned, is_walked, reconcile, scan,
};
use overcoil_format::{
    DiagnosticCode, MAX_FILE_SIZE, TextCursor, full_file_revision, parse_document,
};
use overcoil_protocol::ops::CatalogueState;
use support::{Temp, base_command, fresh, known_from, options, variant, variant_id, version_2};

/// Helpers that panic, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use overcoil_catalogue::{Change, Reconciled};

    pub fn change_of<'a>(reconciled: &'a Reconciled, root_id: &str, path: &str) -> &'a Change {
        &reconciled
            .changes
            .iter()
            .find(|change| change.root_id == root_id && change.path == path)
            .unwrap_or_else(|| panic!("no change for {root_id}/{path}"))
            .change
    }
}

use helpers::change_of;

#[test]
fn is_scanned_agrees_with_the_walk() {
    let temp = Temp::new();
    let root = temp.root("r");
    let mut deep = String::new();
    for level in 0..=MAX_DEPTH {
        deep.push_str(&format!("d{level}/"));
    }
    let mut at_bound = String::new();
    for level in 0..MAX_DEPTH {
        at_bound.push_str(&format!("b{level}/"));
    }
    temp.write(&root.path.join("log.md"), &variant("0010", "log"));
    let paths = [
        "one.md".to_owned(),
        "nested/two.md".to_owned(),
        "node_modules/dep.md".to_owned(),
        "a/target/built.md".to_owned(),
        "log.examples/case/inside.md".to_owned(),
        "other.examples/kept.md".to_owned(),
        format!("{deep}too-deep.md"),
        format!("{at_bound}at-bound.md"),
    ];
    for (index, path) in paths.iter().enumerate() {
        let name = format!("c{index}");
        temp.write(
            &root.path.join(path),
            &variant(&format!("{:04}", 20 + index), &name),
        );
    }
    let found = scan(std::slice::from_ref(&root), &options());
    // log.md, one, two, the folder with no sibling file, and the file at the depth bound.
    assert_eq!(found.entries.len(), 5);
    for path in &paths {
        let walked = found.entries.iter().any(|entry| &entry.path == path);
        assert_eq!(
            is_scanned(&root.path, path, &options()),
            walked,
            "{path}: is_scanned and the walk disagree"
        );
    }
    assert!(!is_scanned(&root.path, "notes.txt", &options()));
    assert!(!is_scanned(&root.path, "dir/.md", &options()));
    assert!(is_scanned(&root.path, "not-yet/written.md", &options()));
}

#[test]
fn directories_are_the_ones_the_walk_reads() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("log.md"), &variant("0030", "log"));
    for dir in [
        "nested/deeper",
        "empty",
        "node_modules/pkg",
        "log.examples/case",
        "other.examples",
    ] {
        fs::create_dir_all(root.path.join(dir)).unwrap();
    }
    let outside = temp.base.join("outside-dirs");
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, root.path.join("linked")).unwrap();
    let mut at_bound = root.path.clone();
    for level in 0..=MAX_DEPTH {
        at_bound = at_bound.join(format!("b{level}"));
    }
    fs::create_dir_all(&at_bound).unwrap();
    let found = directories(&root.path, &options());
    let relative: Vec<String> = found
        .iter()
        .map(|dir| {
            dir.strip_prefix(&root.path)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let mut expected: Vec<String> = ["", "b0"].iter().map(|dir| (*dir).to_owned()).collect();
    let mut chain = "b0".to_owned();
    for level in 1..MAX_DEPTH {
        chain.push_str(&format!("/b{level}"));
        expected.push(chain.clone());
    }
    expected.extend(
        ["empty", "nested", "nested/deeper", "other.examples"]
            .iter()
            .map(|dir| (*dir).to_owned()),
    );
    assert_eq!(relative, expected);
    // A file in any of them is one the walk reads; the deepest directory is at the bound.
    for dir in &relative {
        let path = if dir.is_empty() {
            "probe.md".to_owned()
        } else {
            format!("{dir}/probe.md")
        };
        assert!(is_scanned(&root.path, &path, &options()), "{path}");
        assert!(is_walked(&root.path, dir, &options()), "{dir}");
    }
    // A change in a directory the walk leaves out, or below one, can't change what it finds.
    let mut beyond = chain.clone();
    beyond.push_str(&format!("/b{MAX_DEPTH}"));
    for dir in [
        "node_modules",
        "node_modules/pkg",
        "log.examples",
        "log.examples/case",
        beyond.as_str(),
    ] {
        assert!(!is_walked(&root.path, dir, &options()), "{dir}");
    }
    assert!(is_walked(&root.path, "not-yet-made", &options()));
}

#[test]
fn the_walk_skips_symlinks_build_directories_and_the_depth_bound() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    temp.write(
        &root.path.join("nested").join("two.md"),
        &variant("0002", "two"),
    );
    temp.write(
        &root.path.join("node_modules").join("dep.md"),
        &variant("0003", "dep"),
    );
    temp.write(&root.path.join("notes.txt"), b"not a command");
    let outside = temp.base.join("outside");
    temp.write(&outside.join("linked.md"), &variant("0004", "linked"));
    symlink(&outside, root.path.join("link-dir")).unwrap();
    symlink(outside.join("linked.md"), root.path.join("linked-file.md")).unwrap();
    let mut deep = root.path.clone();
    for level in 0..=MAX_DEPTH {
        deep = deep.join(format!("d{level}"));
    }
    temp.write(&deep.join("too-deep.md"), &variant("0005", "too-deep"));
    let mut at_bound = root.path.clone();
    for level in 0..MAX_DEPTH {
        at_bound = at_bound.join(format!("b{level}"));
    }
    temp.write(&at_bound.join("at-bound.md"), &variant("0006", "at-bound"));

    let found = scan(std::slice::from_ref(&root), &options());
    let names: Vec<&str> = found
        .entries
        .iter()
        .map(|entry| entry.name.as_deref().unwrap())
        .collect();
    assert_eq!(names, ["one", "at-bound", "two"]);
    assert!(!found.roots[0].truncated);

    // The skipped list is configurable.
    let mut everything = options();
    everything.skipped_directories.clear();
    let found = scan(&[root], &everything);
    assert!(
        found
            .entries
            .iter()
            .any(|entry| entry.path == "node_modules/dep.md")
    );
}

#[test]
fn the_file_bound_truncates_the_root_and_says_so() {
    let temp = Temp::new();
    let root = temp.root("r");
    for index in 0..5 {
        temp.write(
            &root.path.join(format!("c{index}.md")),
            &variant(&format!("000{index}"), &format!("c{index}")),
        );
    }
    let mut bounded = options();
    bounded.max_files = 3;
    let found = scan(&[root], &bounded);
    assert_eq!(found.entries.len(), 3);
    assert!(found.roots[0].truncated);
}

/// A file over the format's size limit is classified as parsing its bytes classifies it, with
/// the revision of the whole file, while the scan holds only the bytes before the limit; a file
/// exactly at the limit is held whole.
#[test]
fn a_file_over_the_size_limit_is_classified_without_being_held() {
    let temp = Temp::new();
    let root = temp.root("r");
    let mut long = base_command();
    long.resize(4 * MAX_FILE_SIZE + 3, b'x');
    long.extend_from_slice("\nafter the limit \u{e9}\n\u{e9}t\u{e9}".as_bytes());
    temp.write(&root.path.join("long.md"), &long);
    let mut at_limit = base_command();
    at_limit.resize(MAX_FILE_SIZE, b'x');
    temp.write(&root.path.join("limit.md"), &at_limit);

    let found = scan(&[root], &options());
    let [limit, long_entry] = found.entries.as_slice() else {
        panic!("{} entries", found.entries.len());
    };
    assert_eq!(long_entry.path, "long.md");
    assert_eq!(long_entry.state, CatalogueState::Invalid);
    assert_eq!(long_entry.diagnostics, parse_document(&long).diagnostics);
    assert_eq!(
        long_entry.full_file_revision.as_deref(),
        Some(full_file_revision(&long).as_str())
    );
    assert_eq!(long_entry.bytes, long[..MAX_FILE_SIZE]);
    let mut whole = TextCursor::new();
    whole.update(&long);
    assert_eq!(
        long_entry.end.as_ref(),
        Some(&whole),
        "where the whole file ends"
    );
    let end = long_entry.end.as_ref().unwrap();
    assert_eq!((end.offset(), end.column()), (long.len() as u64, 4));
    assert_eq!(
        long_entry.identity.map(|identity| identity.size),
        Some(long.len() as u64)
    );
    assert!(long_entry.id.is_none() && long_entry.executable_digest.is_none());

    assert_eq!(limit.path, "limit.md");
    assert_eq!(limit.bytes, at_limit);
    assert_eq!(limit.end, None, "a file held whole needs no end");
    assert_eq!(limit.diagnostics, parse_document(&at_limit).diagnostics);
    assert!(
        limit
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != DiagnosticCode::FileTooLarge)
    );
}

#[test]
fn availability_names_why_a_root_cannot_be_read() {
    let temp = Temp::new();
    let root = temp.root("r");
    assert_eq!(availability(&root), Availability::Available);
    let mut gone = root.clone();
    gone.path = temp.base.join("nowhere");
    assert_eq!(
        availability(&gone),
        Availability::Unavailable(UnavailableReason::Missing)
    );
    let mut file = root.clone();
    file.path = root.path.join("plain.md");
    temp.write(&file.path, &base_command());
    assert_eq!(
        availability(&file),
        Availability::Unavailable(UnavailableReason::Missing)
    );
    // A path below a file fails with an error other than "not found".
    let mut below = root.clone();
    below.path = file.path.join("sub");
    assert_eq!(
        availability(&below),
        Availability::Unavailable(UnavailableReason::Offline)
    );
}

#[test]
fn a_first_scan_adds_everything_and_records_each_revision_once() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    temp.write(&root.path.join("broken.md"), b"not a command\n");
    let reconciled = reconcile(scan(std::slice::from_ref(&root), &options()), &[]);
    assert_eq!(reconciled.changes.len(), 2);
    assert!(
        reconciled
            .changes
            .iter()
            .all(|change| change.change == Change::Added)
    );
    assert!(reconciled.retired.is_empty());
    // Only a file with an ID has a revision the store keeps.
    assert_eq!(reconciled.revisions.len(), 1);
    assert_eq!(reconciled.revisions[0].command_id, variant_id("0001"));
    assert_eq!(reconciled.revisions[0].bytes, variant("0001", "one"));
    let states: Vec<(String, CatalogueState)> = reconciled
        .catalogue
        .entries
        .iter()
        .map(|entry| (entry.path.clone(), entry.state))
        .collect();
    assert_eq!(
        states,
        [
            ("one.md".to_owned(), CatalogueState::Valid),
            ("broken.md".to_owned(), CatalogueState::Invalid),
        ]
    );

    // The same scan against what the store now knows changes nothing.
    let known = known_from(&reconciled.catalogue);
    let again = reconcile(scan(&[root], &options()), &known);
    assert!(
        again
            .changes
            .iter()
            .all(|change| change.change == Change::Unchanged),
        "{:?}",
        again.changes
    );
    assert!(again.revisions.is_empty());
    assert_eq!(again.catalogue, reconciled.catalogue);
}

#[test]
fn edits_moves_removals_and_returns_are_named() {
    let temp = Temp::new();
    let root = temp.root("r");
    let root_id = root.root_id.clone();
    temp.write(&root.path.join("edited.md"), &variant("0001", "edited"));
    temp.write(&root.path.join("moved.md"), &variant("0002", "moved"));
    temp.write(&root.path.join("removed.md"), &variant("0003", "removed"));
    let first = fresh(std::slice::from_ref(&root));
    let known = known_from(&first);
    let previous_revision = first.entries[0].full_file_revision.clone();
    assert_eq!(first.entries[0].name.as_deref(), Some("edited"));

    let edited = String::from_utf8(variant("0001", "edited"))
        .unwrap()
        .replace("Prints one word.", "Prints one word, edited.");
    temp.write(&root.path.join("edited.md"), edited.as_bytes());
    fs::rename(
        root.path.join("moved.md"),
        root.path.join("nested-moved.md"),
    )
    .unwrap();
    fs::remove_file(root.path.join("removed.md")).unwrap();

    let second = reconcile(scan(std::slice::from_ref(&root), &options()), &known);
    assert_eq!(
        change_of(&second, &root_id, "edited.md"),
        &Change::Changed { previous_revision }
    );
    assert_eq!(
        change_of(&second, &root_id, "nested-moved.md"),
        &Change::Moved {
            from_root_id: root_id.clone(),
            from_path: "moved.md".to_owned()
        }
    );
    assert_eq!(change_of(&second, &root_id, "removed.md"), &Change::Removed);
    assert_eq!(
        second.retired,
        [Retired {
            root_id: root_id.clone(),
            path: "moved.md".to_owned()
        }]
    );
    // The edit is a new revision; the move is not.
    assert_eq!(second.revisions.len(), 1);
    assert_eq!(second.revisions[0].command_id, variant_id("0001"));
    let removed = second
        .catalogue
        .entries
        .iter()
        .find(|entry| entry.path == "removed.md")
        .unwrap();
    assert_eq!(removed.state, CatalogueState::Missing);
    assert_eq!(removed.id.as_deref(), Some(variant_id("0003").as_str()));
    assert_eq!(removed.title.as_deref(), Some("Base command"));
    assert!(removed.command.is_none() && removed.bytes.is_empty());
    assert!(
        second
            .catalogue
            .entries
            .iter()
            .all(|entry| entry.path != "moved.md")
    );
    // A missing command still resolves, so a client learns why it cannot run.
    assert!(matches!(
        second.catalogue.resolve("removed"),
        Ok(Resolution::One(entry)) if entry.state == CatalogueState::Missing
    ));

    // The removed file comes back: restored, and its missing state stays nowhere.
    let known = known_from(&second.catalogue);
    let third = reconcile(scan(std::slice::from_ref(&root), &options()), &known);
    assert_eq!(
        change_of(&third, &root_id, "removed.md"),
        &Change::Unchanged
    );
    temp.write(&root.path.join("removed.md"), &variant("0003", "removed"));
    let fourth = reconcile(scan(&[root], &options()), &known);
    assert_eq!(
        change_of(&fourth, &root_id, "removed.md"),
        &Change::Restored
    );
    assert!(fourth.revisions.is_empty(), "the same bytes are known");
    assert!(
        fourth
            .catalogue
            .entries
            .iter()
            .all(|entry| entry.state == CatalogueState::Valid)
    );
}

#[test]
fn an_offline_root_makes_its_entries_unavailable_and_keeps_them() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    let first = fresh(std::slice::from_ref(&root));
    let known = known_from(&first);
    fs::remove_dir_all(&root.path).unwrap();

    let offline = reconcile(scan(std::slice::from_ref(&root), &options()), &known);
    assert_eq!(
        offline.catalogue.roots[0].availability,
        Availability::Unavailable(UnavailableReason::Missing)
    );
    assert_eq!(
        change_of(&offline, &root.root_id, "one.md"),
        &Change::StateChanged {
            previous: CatalogueState::Valid
        }
    );
    let entry = &offline.catalogue.entries[0];
    assert_eq!(entry.state, CatalogueState::Unavailable);
    assert_eq!(entry.name.as_deref(), Some("one"));
    assert_eq!(
        entry.full_file_revision,
        first.entries[0].full_file_revision
    );
    assert!(offline.retired.is_empty() && offline.revisions.is_empty());

    // Back online with the same file: restored.
    let known = known_from(&offline.catalogue);
    fs::create_dir_all(&root.path).unwrap();
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    let back = reconcile(scan(std::slice::from_ref(&root), &options()), &known);
    assert_eq!(change_of(&back, &root.root_id, "one.md"), &Change::Restored);
    assert_eq!(back.catalogue.entries[0].state, CatalogueState::Valid);
}

/// A valid version 2 file is a command like any other: it is listed `valid` with its identity,
/// resolves by ID, name and path, has its revision recorded, and conflicts with a version 1 file
/// that claims its ID.
#[test]
fn version_2_files_are_commands_with_their_identity() {
    let temp = Temp::new();
    let root = temp.root("r");
    let flow = version_2("base-flow");
    temp.write(&root.path.join("flow.md"), &flow);
    temp.write(&root.path.join("typed.md"), &version_2("base-typed"));
    let reconciled = reconcile(scan(std::slice::from_ref(&root), &options()), &[]);
    let catalogue = &reconciled.catalogue;
    let flow_id = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3";
    for reference in [flow_id, "base-flow", "r/base-flow", "r/flow.md"] {
        let Ok(Resolution::One(entry)) = catalogue.resolve(reference) else {
            panic!("{reference} names no one command");
        };
        assert_eq!(entry.state, CatalogueState::Valid);
        assert_eq!(entry.id.as_deref(), Some(flow_id));
        assert!(entry.flow().is_some() && entry.command.is_none());
    }
    let typed = catalogue.resolve("base-typed").unwrap();
    let Resolution::One(typed) = typed else {
        panic!("base-typed names one command");
    };
    assert!(typed.version_2.is_some() && typed.flow().is_none());
    let recorded: Vec<&str> = reconciled
        .revisions
        .iter()
        .map(|revision| revision.command_id.as_str())
        .collect();
    assert_eq!(recorded.len(), 2);
    assert!(recorded.contains(&flow_id));

    // A version 1 file claiming the flow's ID conflicts with it.
    let claimant = String::from_utf8(base_command())
        .unwrap()
        .replace("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", flow_id);
    temp.write(&root.path.join("claimant.md"), claimant.as_bytes());
    let conflicted = fresh(std::slice::from_ref(&root));
    assert!(matches!(
        conflicted.resolve(flow_id),
        Ok(Resolution::Conflict(entries)) if entries.len() == 2
    ));
    assert_eq!(
        conflicted
            .entries
            .iter()
            .filter(|entry| entry.state == CatalogueState::IdentityConflict)
            .count(),
        2
    );
}

#[test]
fn identity_conflicts_appear_and_clear_and_the_reference_reports_them() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    let first = fresh(std::slice::from_ref(&root));
    let known = known_from(&first);

    fs::copy(root.path.join("one.md"), root.path.join("copy.md")).unwrap();
    let conflicted = reconcile(scan(std::slice::from_ref(&root), &options()), &known);
    assert_eq!(
        change_of(&conflicted, &root.root_id, "one.md"),
        &Change::StateChanged {
            previous: CatalogueState::Valid
        }
    );
    assert_eq!(
        change_of(&conflicted, &root.root_id, "copy.md"),
        &Change::Added
    );
    assert!(
        conflicted
            .catalogue
            .entries
            .iter()
            .all(|entry| entry.state == CatalogueState::IdentityConflict)
    );
    assert!(matches!(
        conflicted.catalogue.resolve(&variant_id("0001")),
        Ok(Resolution::Conflict(entries)) if entries.len() == 2
    ));
    assert!(matches!(
        conflicted.catalogue.resolve("one"),
        Ok(Resolution::Conflict(entries)) if entries.len() == 2
    ));
    // A copy is not a move: neither row is retired.
    assert!(conflicted.retired.is_empty());

    let known = known_from(&conflicted.catalogue);
    fs::remove_file(root.path.join("copy.md")).unwrap();
    let cleared = reconcile(scan(std::slice::from_ref(&root), &options()), &known);
    assert_eq!(
        change_of(&cleared, &root.root_id, "one.md"),
        &Change::StateChanged {
            previous: CatalogueState::IdentityConflict
        }
    );
    // The copy's row is retired, since its identity lives on at the other path.
    assert_eq!(
        cleared.retired,
        [Retired {
            root_id: root.root_id.clone(),
            path: "copy.md".to_owned()
        }]
    );
    let one = cleared
        .catalogue
        .entries
        .iter()
        .find(|entry| entry.path == "one.md")
        .unwrap();
    assert_eq!(one.state, CatalogueState::Valid);
}

#[test]
fn names_resolve_per_root_and_a_bare_name_in_two_roots_is_ambiguous() {
    let temp = Temp::new();
    let a = temp.root("a");
    let b = temp.root("b");
    temp.write(&a.path.join("x.md"), &variant("0001", "same"));
    temp.write(&b.path.join("y.md"), &variant("0002", "same"));
    temp.write(&b.path.join("z.md"), &variant("0003", "only-b"));
    let catalogue = fresh(&[a.clone(), b.clone()]);
    assert!(
        catalogue
            .entries
            .iter()
            .all(|entry| entry.state == CatalogueState::Valid)
    );
    assert!(matches!(
        catalogue.resolve("same"),
        Err(ResolveError::Ambiguous(entries)) if entries.len() == 2
    ));
    assert!(matches!(
        catalogue.resolve("b/same"),
        Ok(Resolution::One(entry)) if entry.path == "y.md"
    ));
    assert!(matches!(
        catalogue.resolve("only-b"),
        Ok(Resolution::One(entry)) if entry.root.name == "b"
    ));
    assert_eq!(catalogue.resolve("a/only-b"), Err(ResolveError::NotFound));
    assert_eq!(catalogue.resolve("nothing"), Err(ResolveError::NotFound));
    assert!(matches!(
        catalogue.resolve(&variant_id("0003")),
        Ok(Resolution::One(entry)) if entry.name.as_deref() == Some("only-b")
    ));
    // Ordered by root name, then command name.
    let order: Vec<String> = catalogue
        .entries
        .iter()
        .map(|entry| entry.source_name())
        .collect();
    assert_eq!(order, ["a/x.md", "b/z.md", "b/y.md"]);
    assert!(catalogue.root("a").is_some() && catalogue.root("c").is_none());
}

#[test]
fn a_path_names_one_file_whatever_it_declares() {
    let temp = Temp::new();
    let a = temp.root("a");
    let b = temp.root("b");
    temp.write(&a.path.join("x.md"), &variant("0001", "same"));
    temp.write(&b.path.join("y.md"), &variant("0002", "same"));
    temp.write(&b.path.join("nested/deep.md"), &variant("0003", "deep"));
    temp.write(&b.path.join("broken.md"), b"not a command\n");
    let catalogue = fresh(&[a.clone(), b.clone()]);

    // An invalid file has no ID and no name; only its path names it.
    assert!(matches!(
        catalogue.resolve("b/broken.md"),
        Ok(Resolution::One(entry))
            if entry.id.is_none() && entry.state == CatalogueState::Invalid
    ));
    // A path picks one file where the bare name is ambiguous, and a nested path is one path.
    assert!(matches!(
        catalogue.resolve("a/x.md"),
        Ok(Resolution::One(entry)) if entry.root.name == "a"
    ));
    assert!(matches!(
        catalogue.resolve("b/nested/deep.md"),
        Ok(Resolution::One(entry)) if entry.name.as_deref() == Some("deep")
    ));
    // Only the exact path in its own root matches, and a name's form is never a path.
    for missing in [
        "a/y.md",
        "b/deep.md",
        "b/Broken.md",
        "b/broken",
        "b/same.md",
    ] {
        assert_eq!(
            catalogue.resolve(missing),
            Err(ResolveError::NotFound),
            "{missing}"
        );
    }
    assert!(matches!(
        catalogue.resolve("b/same"),
        Ok(Resolution::One(entry)) if entry.path == "y.md"
    ));
}

#[test]
fn a_path_to_a_conflicted_file_resolves_to_every_claimant() {
    let temp = Temp::new();
    let a = temp.root("a");
    let b = temp.root("b");
    temp.write(&a.path.join("one.md"), &variant("0001", "one"));
    temp.write(&b.path.join("copy.md"), &variant("0001", "other"));
    let catalogue = fresh(&[a.clone(), b.clone()]);
    for reference in ["a/one.md", "b/copy.md"] {
        assert!(
            matches!(
                catalogue.resolve(reference),
                Ok(Resolution::Conflict(entries)) if entries.len() == 2
            ),
            "{reference}"
        );
    }
}

#[test]
fn a_move_between_roots_retires_the_old_row_in_its_own_root() {
    let temp = Temp::new();
    let a = temp.root("a");
    let b = temp.root("b");
    temp.write(&a.path.join("x.md"), &variant("0001", "x"));
    let first = fresh(&[a.clone(), b.clone()]);
    let known = known_from(&first);
    fs::rename(a.path.join("x.md"), b.path.join("x.md")).unwrap();
    let moved = reconcile(scan(&[a.clone(), b.clone()], &options()), &known);
    assert_eq!(
        change_of(&moved, &b.root_id, "x.md"),
        &Change::Moved {
            from_root_id: a.root_id.clone(),
            from_path: "x.md".to_owned()
        }
    );
    assert_eq!(
        moved.retired,
        [Retired {
            root_id: a.root_id.clone(),
            path: "x.md".to_owned()
        }]
    );
    assert_eq!(moved.catalogue.entries.len(), 1);
    assert_eq!(moved.catalogue.entries[0].root.name, "b");
}

#[test]
fn rows_of_roots_the_scan_did_not_cover_are_left_alone() {
    let temp = Temp::new();
    let a = temp.root("a");
    let b = temp.root("b");
    temp.write(&a.path.join("x.md"), &variant("0001", "x"));
    temp.write(&b.path.join("y.md"), &variant("0002", "y"));
    let known = known_from(&fresh(&[a.clone(), b.clone()]));
    let only_a = reconcile(scan(std::slice::from_ref(&a), &ScanOptions::new()), &known);
    assert_eq!(only_a.catalogue.entries.len(), 1);
    assert_eq!(only_a.changes.len(), 1);
    assert!(only_a.retired.is_empty());
}

/// A root the options name in `reading_skipped` has its dependency, build and version-control
/// folders walked, and agrees with `is_scanned`, `is_walked` and `directories`; every other root
/// still skips them.
#[test]
fn a_root_reading_skipped_folders_walks_them_and_no_other_root_does() {
    let temp = Temp::new();
    let reading = temp.root("reading");
    let skipping = temp.root("skipping");
    for (index, root) in [&reading, &skipping].into_iter().enumerate() {
        temp.write(
            &root.path.join("one.md"),
            &variant(&format!("{:04}", 40 + index * 2), &format!("one{index}")),
        );
        temp.write(
            &root.path.join("node_modules/pkg/dep.md"),
            &variant(&format!("{:04}", 41 + index * 2), &format!("dep{index}")),
        );
    }
    let mut options = options();
    options.reading_skipped.insert(reading.path.clone());
    assert!(!options.skips_under(&reading.path));
    assert!(options.skips_under(&skipping.path));
    let found = scan(&[reading.clone(), skipping.clone()], &options);
    let listed = |root: &overcoil_catalogue::Root| -> Vec<String> {
        found
            .entries
            .iter()
            .filter(|entry| entry.root.root_id == root.root_id)
            .map(|entry| entry.path.clone())
            .collect()
    };
    assert_eq!(listed(&reading), ["one.md", "node_modules/pkg/dep.md"]);
    assert_eq!(listed(&skipping), ["one.md"]);
    assert!(is_scanned(
        &reading.path,
        "node_modules/pkg/dep.md",
        &options
    ));
    assert!(!is_scanned(
        &skipping.path,
        "node_modules/pkg/dep.md",
        &options
    ));
    assert!(is_walked(&reading.path, "node_modules/pkg", &options));
    assert!(!is_walked(&skipping.path, "node_modules/pkg", &options));
    assert!(directories(&reading.path, &options).contains(&reading.path.join("node_modules/pkg")));
    assert!(!directories(&skipping.path, &options).contains(&skipping.path.join("node_modules")));
}

/// A trash folder, `.trash` or `.Trash` at any depth, is never walked, even in a root that reads
/// its skipped directories, while a folder named `trash` without the dot is.
#[test]
fn trash_folders_are_never_walked_and_a_folder_named_trash_is() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0060", "one"));
    temp.write(&root.path.join(".trash/x.md"), &variant("0061", "x"));
    temp.write(&root.path.join("sub/.Trash/y.md"), &variant("0062", "y"));
    temp.write(&root.path.join("sub/trash/z.md"), &variant("0063", "z"));
    let mut reading = options();
    reading.reading_skipped.insert(root.path.clone());
    for options in [options(), reading] {
        let found = scan(std::slice::from_ref(&root), &options);
        let paths: Vec<&str> = found
            .entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect();
        assert_eq!(paths, ["one.md", "sub/trash/z.md"]);
        assert!(!is_scanned(&root.path, ".trash/x.md", &options));
        assert!(!is_scanned(&root.path, "sub/.Trash/y.md", &options));
        assert!(is_scanned(&root.path, "sub/trash/z.md", &options));
        assert!(!is_walked(&root.path, ".trash", &options));
        assert!(!is_walked(&root.path, "sub/.Trash/nested", &options));
        assert!(is_walked(&root.path, "sub/trash", &options));
        let walked = directories(&root.path, &options);
        assert!(!walked.contains(&root.path.join(".trash")));
        assert!(!walked.contains(&root.path.join("sub/.Trash")));
        assert!(walked.contains(&root.path.join("sub/trash")));
    }
}
