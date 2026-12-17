//! The check that finds what file-system events missed (`drifted`), over disposable directory
//! trees: an unchanged root names nothing, so nothing is read; an addition, an edit, a removal,
//! a returning file, a new directory and a removed one each name the directory they happened in,
//! below which a rescan finds what a scan of everything finds; a file with no stamp is named
//! until a settled read stamps it; a root the catalogue doesn't serve is named whole, and one
//! that can't be read is left to the availability check; a file that couldn't be opened stays
//! quiet until it changes; and a root of thousands of files names one directory for one change
//! and itself past the directory bound.

use crate::support;

use std::fs;
use std::path::PathBuf;

use overcoil_catalogue::{
    Catalogue, DRIFTED_DIRECTORIES, ScanOptions, UnavailableReason, drifted, reconcile, rescan,
    scan,
};
use overcoil_protocol::ops::CatalogueState;
use support::{Temp, append, known_from, options, same_as_a_scan, served, settled, variant};

/// What the runtime serves after rescanning below what the check named: the rescan reconciled
/// with what the catalogue it follows recorded. Returns the catalogue and how many files the
/// rescan read.
#[cfg(test)]
fn follow(
    roots: &[overcoil_catalogue::Root],
    previous: &Catalogue,
    named: &[PathBuf],
) -> (Catalogue, usize) {
    let found = rescan(roots, &settled(), previous, named);
    same_as_a_scan(&found, roots, &settled());
    let read = found.read;
    (reconcile(found, &known_from(previous)).catalogue, read)
}

#[cfg(test)]
fn state_of(catalogue: &Catalogue, path: &str) -> Option<CatalogueState> {
    catalogue
        .entries
        .iter()
        .find(|entry| entry.path == path)
        .map(|entry| entry.state)
}

#[test]
fn each_change_names_its_directory_and_an_unchanged_root_names_nothing() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("a/one.md"), &variant("0001", "one"));
    temp.write(&root.path.join("a/two.md"), &variant("0002", "two"));
    temp.write(&root.path.join("b/three.md"), &variant("0003", "three"));
    let roots = std::slice::from_ref(&root);
    let mut catalogue = served(scan(roots, &settled()));
    assert_eq!(
        drifted(roots, &options(), &catalogue),
        Vec::<PathBuf>::new()
    );

    // An addition no event reported.
    temp.write(&root.path.join("a/new.md"), &variant("0004", "new"));
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, [root.path.join("a")]);
    let read;
    (catalogue, read) = follow(roots, &catalogue, &named);
    assert_eq!(read, 1, "only the new file is read");
    assert_eq!(
        state_of(&catalogue, "a/new.md"),
        Some(CatalogueState::Valid)
    );
    assert!(drifted(roots, &options(), &catalogue).is_empty());

    // An edit.
    append(
        &root.path.join("b/three.md"),
        "\nEdited where no event says.\n",
    );
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, [root.path.join("b")]);
    let read;
    (catalogue, read) = follow(roots, &catalogue, &named);
    assert_eq!(read, 1);
    assert!(drifted(roots, &options(), &catalogue).is_empty());

    // A removal leaves the entry missing, and a missing entry stays quiet until its file returns.
    let one = fs::read(root.path.join("a/one.md")).unwrap();
    fs::remove_file(root.path.join("a/one.md")).unwrap();
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, [root.path.join("a")]);
    let read;
    (catalogue, read) = follow(roots, &catalogue, &named);
    assert_eq!(read, 0, "a removal reads nothing");
    assert_eq!(
        state_of(&catalogue, "a/one.md"),
        Some(CatalogueState::Missing)
    );
    assert!(drifted(roots, &options(), &catalogue).is_empty());
    fs::write(root.path.join("a/one.md"), &one).unwrap();
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, [root.path.join("a")]);
    (catalogue, _) = follow(roots, &catalogue, &named);
    assert_eq!(
        state_of(&catalogue, "a/one.md"),
        Some(CatalogueState::Valid)
    );

    // A new nested directory names the directory the file is in, and a removed directory the
    // one its files were in.
    temp.write(&root.path.join("c/d/deep.md"), &variant("0005", "deep"));
    fs::remove_dir_all(root.path.join("b")).unwrap();
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, [root.path.join("b"), root.path.join("c/d")]);
    (catalogue, _) = follow(roots, &catalogue, &named);
    assert_eq!(
        state_of(&catalogue, "c/d/deep.md"),
        Some(CatalogueState::Valid)
    );
    assert_eq!(
        state_of(&catalogue, "b/three.md"),
        Some(CatalogueState::Missing)
    );
    assert!(drifted(roots, &options(), &catalogue).is_empty());

    // A file in a directory the walk skips is no change.
    temp.write(
        &root.path.join("node_modules/dep.md"),
        &variant("0006", "dep"),
    );
    assert!(drifted(roots, &options(), &catalogue).is_empty());
}

/// Without a clock, or read too soon after its last change, a file has no stamp to compare, so
/// it is named; the rescan that reads it late enough stamps it, and the check then names nothing.
#[test]
fn a_file_without_a_stamp_is_named_until_a_settled_read_stamps_it() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    let roots = std::slice::from_ref(&root);
    let unstamped = served(scan(roots, &options()));
    assert!(unstamped.entries.iter().all(|entry| entry.stamp.is_none()));
    let named = drifted(roots, &options(), &unstamped);
    assert_eq!(named, std::slice::from_ref(&root.path));
    let (stamped, read) = follow(roots, &unstamped, &named);
    assert_eq!(read, 1);
    assert!(drifted(roots, &options(), &stamped).is_empty());
}

/// A root the catalogue doesn't serve is named whole; one the options withhold, one whose folder
/// is gone and one the catalogue serves as unavailable are left to the check of availability.
#[test]
fn a_root_not_served_is_named_and_one_that_cant_be_read_is_left_alone() {
    let temp = Temp::new();
    let root = temp.root("r");
    temp.write(&root.path.join("one.md"), &variant("0001", "one"));
    let roots = std::slice::from_ref(&root);
    assert_eq!(
        drifted(roots, &options(), &Catalogue::default()),
        std::slice::from_ref(&root.path)
    );

    let catalogue = served(scan(roots, &settled()));
    temp.write(&root.path.join("two.md"), &variant("0002", "two"));
    let withheld = ScanOptions {
        withheld: [(root.root_id.clone(), UnavailableReason::FullDiskAccess)].into(),
        ..options()
    };
    assert!(drifted(roots, &withheld, &catalogue).is_empty());
    let served_withheld = served(scan(roots, &withheld));
    assert!(drifted(roots, &options(), &served_withheld).is_empty());
    fs::remove_dir_all(&root.path).unwrap();
    assert!(drifted(roots, &options(), &catalogue).is_empty());
}

/// A root whose walk stops at the file bound is named whole when whether it stops changes.
#[test]
fn a_root_reaching_the_file_bound_is_named_whole() {
    let temp = Temp::new();
    let root = temp.root("r");
    for index in 0..3 {
        temp.write(
            &root.path.join(format!("d/c{index}.md")),
            &variant(&format!("{index:04}"), &format!("c{index}")),
        );
    }
    let roots = std::slice::from_ref(&root);
    let bounded = ScanOptions {
        max_files: 3,
        ..settled()
    };
    let catalogue = served(scan(roots, &bounded));
    assert!(!catalogue.roots[0].truncated);
    let check = ScanOptions {
        max_files: 3,
        ..options()
    };
    assert!(drifted(roots, &check, &catalogue).is_empty());
    temp.write(&root.path.join("d/c3.md"), &variant("0003", "c3"));
    assert_eq!(
        drifted(roots, &check, &catalogue),
        std::slice::from_ref(&root.path)
    );
}

/// A file the scan couldn't open carries the stamp it had before the open, so it stays quiet
/// while unchanged and is named once a change, such as its permissions, makes it readable.
#[cfg(unix)]
#[test]
fn a_file_that_could_not_be_opened_is_named_once_it_changes() {
    use std::os::unix::fs::PermissionsExt;

    let temp = Temp::new();
    let root = temp.root("r");
    let path = root.path.join("locked.md");
    temp.write(&path, &variant("0001", "locked"));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    // A process that may read every file opens it anyway, and its entry is then valid: the
    // rest of the case still holds.
    let refused = fs::File::open(&path).is_err();
    let roots = std::slice::from_ref(&root);
    let catalogue = served(scan(roots, &settled()));
    let entry = &catalogue.entries[0];
    assert!(entry.stamp.is_some(), "a settled read stamps it either way");
    if refused {
        assert_eq!(entry.state, CatalogueState::Unavailable);
    }
    assert!(drifted(roots, &options(), &catalogue).is_empty());

    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, std::slice::from_ref(&root.path));
    let (catalogue, _) = follow(roots, &catalogue, &named);
    assert_eq!(catalogue.entries[0].state, CatalogueState::Valid);
}

/// A root of 3,000 files in 75 directories: unchanged, it names nothing; one edit names its
/// directory alone, and the rescan below it reads that file alone; changes in more directories
/// than the bound name the root, whose rescan still reads only the files that changed.
#[test]
fn a_large_root_names_only_what_changed() {
    let temp = Temp::new();
    let root = temp.root("r");
    for directory in 0..75 {
        for file in 0..40 {
            let index = directory * 40 + file;
            temp.write(
                &root.path.join(format!("d{directory:02}/c{file:02}.md")),
                &variant(&format!("{index:04}"), &format!("c{index:04}")),
            );
        }
    }
    let roots = std::slice::from_ref(&root);
    let catalogue = served(scan(roots, &settled()));
    assert_eq!(catalogue.entries.len(), 3_000);
    assert!(drifted(roots, &options(), &catalogue).is_empty());

    append(&root.path.join("d17/c03.md"), "\nEdited.\n");
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(named, [root.path.join("d17")]);
    let (catalogue, read) = follow(roots, &catalogue, &named);
    assert_eq!(read, 1);

    let directories = DRIFTED_DIRECTORIES + 1;
    assert!(directories <= 75);
    for directory in 0..directories {
        append(
            &root.path.join(format!("d{directory:02}/c00.md")),
            "\nEdited.\n",
        );
    }
    let named = drifted(roots, &options(), &catalogue);
    assert_eq!(
        named,
        std::slice::from_ref(&root.path),
        "past the bound, the root"
    );
    let (catalogue, read) = follow(roots, &catalogue, &named);
    assert_eq!(read, directories);
    assert!(drifted(roots, &options(), &catalogue).is_empty());
}
