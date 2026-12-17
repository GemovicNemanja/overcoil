//! The store's steps of the `write` transaction through a real store: the prior revision kept
//! with its bytes before the file changes, and the written revision, the catalogue row and the
//! deduplication row committed together after it.

use crate::support;

use overcoil_protocol::ops::{CatalogueState, ClientKind};
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::runs::{PrincipalRow, Request};
use overcoil_store::writes::WriteRecord;
use support::{NOW_MS, OPTIONS, TempSupport};

const ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn open(temp: &TempSupport) -> Store {
        let mut store =
            Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PRINCIPAL.to_owned(),
                name: "local".to_owned(),
                kind: ClientKind::Cli,
                display_name: "Local".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [7; 32],
                created_at: NOW_MS,
            })
            .unwrap();
        store
    }

    pub fn revision(revision: &str, origin: RevisionOrigin, bytes: &[u8]) -> NewRevision {
        NewRevision {
            command_id: ID.to_owned(),
            full_file_revision: revision.to_owned(),
            origin,
            written_by: (origin == RevisionOrigin::Managed).then(|| PRINCIPAL.to_owned()),
            first_observed_at: NOW_MS,
            source: bytes.to_vec(),
        }
    }

    pub fn record(revision_text: &str, request_id: &str) -> WriteRecord {
        WriteRecord {
            revision: revision(revision_text, RevisionOrigin::Managed, b"new bytes"),
            row: CatalogueRow {
                root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                path: "one.md".to_owned(),
                command_id: Some(ID.to_owned()),
                name: Some("one".to_owned()),
                catalogue_state: CatalogueState::Valid,
                full_file_revision: Some(revision_text.to_owned()),
                executable_digest: Some("b".repeat(64)),
                schema_digest: Some("c".repeat(64)),
                title: Some("One".to_owned()),
                risk: None,
                tags_json: "[]".to_owned(),
                diagnostics_json: "[]".to_owned(),
                file_device: Some(1),
                file_inode: Some(2),
                file_size: Some(9),
                observed_at: NOW_MS,
            },
            request: Request {
                principal_id: PRINCIPAL.to_owned(),
                request_id: request_id.to_owned(),
                op: "proposal.update".to_owned(),
                params_digest: "d".repeat(64),
                submitted_at: NOW_MS,
            },
            result_json: "{\"written\":true}".to_owned(),
        }
    }
}

use helpers::*;

#[test]
fn the_prior_revision_is_kept_with_its_bytes_even_after_retention() {
    let temp = TempSupport::new("keep");
    let mut store = open(&temp);
    let prior = revision(&"a".repeat(64), RevisionOrigin::External, b"old bytes");
    store.keep_prior_revision(&prior).unwrap();
    assert_eq!(
        store.revision_source(ID, &"a".repeat(64)).unwrap(),
        Some(Some(b"old bytes".to_vec()))
    );
    // Retention removed the bytes; the write that replaces this revision holds them again.
    temp.raw()
        .execute(
            "UPDATE command_revisions SET source = NULL, source_expired_at = ?1",
            [NOW_MS],
        )
        .unwrap();
    assert_eq!(
        store.revision_source(ID, &"a".repeat(64)).unwrap(),
        Some(None)
    );
    store.keep_prior_revision(&prior).unwrap();
    assert_eq!(
        store.revision_source(ID, &"a".repeat(64)).unwrap(),
        Some(Some(b"old bytes".to_vec()))
    );
    let rows = store.revisions(ID).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].origin, RevisionOrigin::External);
    assert!(rows[0].source_retained);

    // A prior revision is never recorded as a managed one.
    let managed = revision(&"e".repeat(64), RevisionOrigin::Managed, b"x");
    assert!(store.keep_prior_revision(&managed).is_err());
    assert_eq!(store.revisions(ID).unwrap().len(), 1);
}

#[test]
fn a_write_records_its_revision_row_and_submission_in_one_commit() {
    let temp = TempSupport::new("record");
    let mut store = open(&temp);
    assert_eq!(store.earlier_submission(PRINCIPAL, "w-1").unwrap(), None);
    store.record_write(&record(&"f".repeat(64), "w-1")).unwrap();

    let rows = store.revisions(ID).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].origin, RevisionOrigin::Managed);
    assert_eq!(rows[0].written_by.as_deref(), Some(PRINCIPAL));
    assert_eq!(
        store.revision_source(ID, &"f".repeat(64)).unwrap(),
        Some(Some(b"new bytes".to_vec()))
    );
    let entries = store.catalogue_entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].full_file_revision, Some("f".repeat(64)));
    let earlier = store.earlier_submission(PRINCIPAL, "w-1").unwrap().unwrap();
    assert_eq!(earlier.op, "proposal.update");
    assert_eq!(earlier.params_digest, "d".repeat(64));
    assert_eq!(earlier.result_json.as_deref(), Some("{\"written\":true}"));

    // A request ID already recorded fails the whole commit: no second revision, no row change.
    let again = record(&"9".repeat(64), "w-1");
    assert!(store.record_write(&again).is_err());
    assert_eq!(store.revisions(ID).unwrap().len(), 1);
    assert_eq!(
        store.catalogue_entries().unwrap()[0].full_file_revision,
        Some("f".repeat(64))
    );

    // A written revision is a managed one by the principal that submitted the write.
    let mut external = record(&"8".repeat(64), "w-2");
    external.revision.origin = RevisionOrigin::External;
    external.revision.written_by = None;
    assert!(store.record_write(&external).is_err());
    let mut someone_else = record(&"8".repeat(64), "w-2");
    someone_else.revision.written_by = Some("prn_00000000000000000000000000".to_owned());
    assert!(store.record_write(&someone_else).is_err());
    assert_eq!(store.earlier_submission(PRINCIPAL, "w-2").unwrap(), None);

    // An adopted revision is recorded as one, by the principal that asked for it.
    let mut adopted = record(&"7".repeat(64), "w-3");
    adopted.revision.origin = RevisionOrigin::Adoption;
    store.record_write(&adopted).unwrap();
    let row = store
        .revisions(ID)
        .unwrap()
        .into_iter()
        .find(|row| row.full_file_revision == "7".repeat(64))
        .unwrap();
    assert_eq!(row.origin, RevisionOrigin::Adoption);
    assert_eq!(row.written_by.as_deref(), Some(PRINCIPAL));

    // What was committed survives a reopen.
    drop(store);
    let store = open(&temp);
    assert_eq!(store.revisions(ID).unwrap().len(), 2);
    assert!(
        store
            .earlier_submission(PRINCIPAL, "w-1")
            .unwrap()
            .is_some()
    );
}
