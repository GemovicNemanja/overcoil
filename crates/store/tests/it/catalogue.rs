//! The catalogue's tables through a real store: the observe transaction writes rows, drops
//! retired paths and keeps each revision once, and the reads come back as written.

use crate::support;

use overcoil_format::Risk;
use overcoil_protocol::ops::CatalogueState;
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use support::{NOW_MS, OPTIONS, TempSupport};

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub fn row(path: &str, id: Option<&str>, state: CatalogueState) -> CatalogueRow {
        CatalogueRow {
            root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            path: path.to_owned(),
            command_id: id.map(str::to_owned),
            name: id.map(|_| "cmd".to_owned()),
            catalogue_state: state,
            full_file_revision: Some("a".repeat(64)),
            executable_digest: id.map(|_| "b".repeat(64)),
            schema_digest: id.map(|_| "c".repeat(64)),
            title: id.map(|_| "Command".to_owned()),
            risk: id.map(|_| Risk::Low),
            tags_json: "[\"one\"]".to_owned(),
            diagnostics_json: "[]".to_owned(),
            file_device: Some(1),
            file_inode: Some(2),
            file_size: Some(3),
            observed_at: NOW_MS,
        }
    }
}

use helpers::*;

const ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

#[test]
fn observing_a_root_writes_rows_retires_paths_and_keeps_each_revision_once() {
    let temp = TempSupport::new("catalogue");
    let mut store = open(&temp);
    assert!(store.catalogue_entries().unwrap().is_empty());
    let root_id = row("x", None, CatalogueState::Invalid).root_id;

    let valid = row("one.md", Some(ID), CatalogueState::Valid);
    let broken = row("broken.md", None, CatalogueState::Invalid);
    let revision = NewRevision {
        command_id: ID.to_owned(),
        full_file_revision: "a".repeat(64),
        origin: RevisionOrigin::External,
        written_by: None,
        first_observed_at: NOW_MS,
        source: b"---\novercoil: 1\n".to_vec(),
    };
    store
        .observe_root(
            &root_id,
            &[valid.clone(), broken.clone()],
            &[],
            std::slice::from_ref(&revision),
        )
        .unwrap();
    assert_eq!(
        store.catalogue_entries().unwrap(),
        vec![broken.clone(), valid.clone()]
    );

    // The same revision again is ignored, and a later observation replaces the row.
    let mut moved = valid.clone();
    moved.path = "nested/one.md".to_owned();
    moved.observed_at = NOW_MS + 1;
    let later = NewRevision {
        first_observed_at: NOW_MS + 1,
        source: b"other bytes".to_vec(),
        ..revision.clone()
    };
    let mut missing = broken.clone();
    missing.catalogue_state = CatalogueState::Missing;
    store
        .observe_root(
            &root_id,
            &[moved.clone(), missing.clone()],
            &["one.md".to_owned()],
            &[later],
        )
        .unwrap();
    assert_eq!(
        store.catalogue_entries().unwrap(),
        vec![missing.clone(), moved.clone()]
    );
    let revisions = store.revisions(ID).unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].first_observed_at, NOW_MS);
    assert_eq!(revisions[0].origin, RevisionOrigin::External);
    assert_eq!(revisions[0].source_bytes, 16);
    assert!(revisions[0].source_retained);
    assert_eq!(
        store.revision_source(ID, &"a".repeat(64)).unwrap(),
        Some(Some(b"---\novercoil: 1\n".to_vec()))
    );
    assert_eq!(store.revision_source(ID, &"f".repeat(64)).unwrap(), None);

    // Revisions list newest first, then by revision.
    store
        .observe_root(
            &root_id,
            &[],
            &[],
            &[
                NewRevision {
                    full_file_revision: "d".repeat(64),
                    first_observed_at: NOW_MS + 5,
                    origin: RevisionOrigin::Managed,
                    written_by: None,
                    ..revision.clone()
                },
                NewRevision {
                    full_file_revision: "b".repeat(64),
                    first_observed_at: NOW_MS + 5,
                    ..revision.clone()
                },
            ],
        )
        .unwrap();
    let order: Vec<String> = store
        .revisions(ID)
        .unwrap()
        .into_iter()
        .map(|row| row.full_file_revision)
        .collect();
    assert_eq!(order, ["b".repeat(64), "d".repeat(64), "a".repeat(64)]);
    assert_eq!(
        store.revisions(ID).unwrap()[1].origin,
        RevisionOrigin::Managed
    );

    // Everything survives a reopen.
    drop(store);
    let store = open(&temp);
    assert_eq!(store.catalogue_entries().unwrap().len(), 2);
    assert_eq!(store.revisions(ID).unwrap().len(), 3);
}

#[test]
fn expired_bytes_are_reported_as_a_row_without_a_source() {
    let temp = TempSupport::new("catalogue-expired");
    let mut store = open(&temp);
    let root_id = row("x", None, CatalogueState::Invalid).root_id;
    store
        .observe_root(
            &root_id,
            &[],
            &[],
            &[NewRevision {
                command_id: ID.to_owned(),
                full_file_revision: "a".repeat(64),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: NOW_MS,
                source: b"bytes".to_vec(),
            }],
        )
        .unwrap();
    drop(store);
    // Retention's outcome, written the way the column constraints require.
    temp.raw()
        .execute(
            "UPDATE command_revisions SET source = NULL, source_expired_at = ?1",
            [NOW_MS + 10],
        )
        .unwrap();
    let store = open(&temp);
    let revisions = store.revisions(ID).unwrap();
    assert_eq!(revisions[0].source_bytes, 5);
    assert!(!revisions[0].source_retained);
    assert_eq!(
        store.revision_source(ID, &"a".repeat(64)).unwrap(),
        Some(None)
    );
}
