//! Rescans after file-system events over disposable directory trees: only the files below the
//! named directories whose stamp changed are read, every other entry is kept from the catalogue
//! the rescan follows, and what it finds is what a scan of every root finds, additions, removals,
//! new and removed directories and the file bound included. A file with no stamp, because the
//! scan had no clock or read it too soon after a change, is always read again.

use crate::support;

use std::fs;

use overcoil_catalogue::{SETTLE_MS, ScanOptions, reconcile, rescan, scan};
use support::{
    Temp, append, bytes_of, known_from, now_ms, options, same_as_a_scan, served, settled, variant,
};

/// A root of many files with one changed: the rescan reads that file alone, both when the event
/// names its directory and when it names the root, and finds what a scan of everything finds.
#[test]
fn a_rescan_reads_only_the_changed_files_below_the_named_directories() {
    let temp = Temp::new();
    let root = temp.root("r");
    for index in 0..40 {
        temp.write(
            &root.path.join(format!("a/c{index:02}.md")),
            &variant(&format!("{index:04}"), &format!("c{index:02}")),
        );
    }
    temp.write(&root.path.join("b/one.md"), &variant("1000", "one"));
    temp.write(&root.path.join("b/two.md"), &variant("1001", "two"));
    let roots = [root.clone()];
    let first = scan(&roots, &settled());
    assert_eq!(first.read, 42);
    assert!(first.entries.iter().all(|entry| entry.stamp.is_some()));
    let first = served(first);

    let before = fs::read(root.path.join("a/c00.md")).unwrap();
    append(&root.path.join("b/one.md"), "\nEdited.\n");
    append(
        &root.path.join("a/c00.md"),
        "\nEdited where no event says.\n",
    );
    let found = rescan(&roots, &settled(), &first, &[root.path.join("b")]);
    assert_eq!(
        found.read, 1,
        "only the changed file below the named directory"
    );
    assert_eq!(found.entries.len(), 42);
    assert_eq!(
        bytes_of(&found, "b/one.md"),
        fs::read(root.path.join("b/one.md")).unwrap()
    );
    assert_eq!(bytes_of(&found, "a/c00.md"), before, "a/ was not named");

    // The root named: every directory is walked, and only the file whose stamp changed is read.
    let second = reconcile(found, &known_from(&first)).catalogue;
    let found = rescan(
        &roots,
        &settled(),
        &second,
        std::slice::from_ref(&root.path),
    );
    assert_eq!(found.read, 1);
    same_as_a_scan(&found, &roots, &settled());
    assert_eq!(scan(&roots, &settled()).read, 42, "a scan reads everything");
}

/// Without a clock, or with a read too soon after a file's last change, no stamp vouches for a
/// file, so a rescan reads every file below what changed.
#[test]
fn a_file_without_a_stamp_is_always_read_again() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("1000", "one"));
    temp.write(&root.path.join("two.md"), &variant("1001", "two"));
    let roots = [root.clone()];
    let just_now = ScanOptions {
        now_ms: Some(now_ms() - SETTLE_MS),
        ..options()
    };
    for options in [options(), just_now] {
        let first = scan(&roots, &options);
        assert!(first.entries.iter().all(|entry| entry.stamp.is_none()));
        let found = rescan(
            &roots,
            &options,
            &served(first),
            std::slice::from_ref(&root.path),
        );
        assert_eq!(found.read, 2);
        same_as_a_scan(&found, &roots, &options);
    }
}

/// Files added and removed, a new directory with files in it, a removed directory, a skipped
/// directory and another root no event names: the rescan finds what a scan finds, reading
/// only what is new or changed.
#[test]
fn a_rescan_settles_additions_removals_and_directories() {
    let temp = Temp::new();
    let root = temp.root("r");
    let other = temp.root("o");
    temp.write(&root.path.join("a/one.md"), &variant("1000", "one"));
    temp.write(&root.path.join("b/two.md"), &variant("1001", "two"));
    temp.write(&root.path.join("c/three.md"), &variant("1002", "three"));
    temp.write(&root.path.join("c/d/four.md"), &variant("1003", "four"));
    temp.write(&other.path.join("five.md"), &variant("1004", "five"));
    let roots = [root.clone(), other.clone()];
    let first = served(scan(&roots, &settled()));

    temp.write(
        &root.path.join("a/new/deep/six.md"),
        &variant("1005", "six"),
    );
    temp.write(&root.path.join("a/seven.md"), &variant("1006", "seven"));
    fs::remove_file(root.path.join("b/two.md")).unwrap();
    fs::remove_dir_all(root.path.join("c")).unwrap();
    temp.write(
        &root.path.join("node_modules/dep.md"),
        &variant("1007", "dep"),
    );
    let changed = [
        root.path.join("a"),
        root.path.join("b"),
        root.path.join("c"),
        root.path.join("node_modules"),
    ];
    let found = rescan(&roots, &settled(), &first, &changed);
    assert_eq!(found.read, 2, "six and seven");
    same_as_a_scan(&found, &roots, &settled());

    // A change in a root no event names is left for the event that names it.
    temp.write(&other.path.join("eight.md"), &variant("1008", "eight"));
    let found = rescan(&roots, &settled(), &first, &[root.path.join("a")]);
    assert!(found.entries.iter().all(|entry| entry.path != "eight.md"));
    assert!(found.entries.iter().any(|entry| entry.path == "five.md"));
}

/// A rescan that would reach the file bound walks the root whole, so it is truncated as a scan
/// truncates it; and a root the earlier catalogue didn't list is walked whole.
#[test]
fn the_file_bound_and_a_new_root_walk_the_root_whole() {
    let temp = Temp::new();
    let root = temp.root("r");
    for index in 0..3 {
        temp.write(
            &root.path.join(format!("a/c{index}.md")),
            &variant(&format!("{index:04}"), &format!("c{index}")),
        );
    }
    let bounded = ScanOptions {
        max_files: 3,
        ..settled()
    };
    let roots = [root.clone()];
    let first = served(scan(&roots, &bounded));
    assert!(!first.roots[0].truncated);
    temp.write(&root.path.join("b/c3.md"), &variant("0003", "c3"));
    let found = rescan(&roots, &bounded, &first, &[root.path.join("b")]);
    assert!(found.roots[0].truncated);
    same_as_a_scan(&found, &roots, &bounded);

    let new = temp.root("n");
    temp.write(&new.path.join("x.md"), &variant("1000", "x"));
    let roots = [root.clone(), new];
    let found = rescan(&roots, &settled(), &first, &[root.path.join("b")]);
    same_as_a_scan(&found, &roots, &settled());
}
