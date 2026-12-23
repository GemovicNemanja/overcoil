//! The `archive` and `restore` transactions through a real store: an archive of an unapproved
//! command commits its revision and tombstone and appends nothing; one of an approved command
//! appends the revocation with the tombstone as its local row, atomically, so a refused append
//! leaves no tombstone; a restore marks the latest tombstone restored with the path's catalogue
//! row, once; and the tombstone keeps its revision in place while it exists.

use crate::support;

use overcoil_protocol::ops::CatalogueState;
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::chain::{AppendPoint, ChallengeRow, StoreError};
use overcoil_store::keys::KeyItem;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{CommandDisable, Payload, Revocation, RevocationSubject};
use overcoil_store::tombstones::{Archive, Tombstone};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND: &str = "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b";
    pub const ROOT: &str = "root_01j8x3n1b3c5d7e9f1g3h5j7k9";

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub fn revision(bytes: &[u8]) -> String {
        format!("sha256:{}", overcoil_store::crypto::sha256_hex(bytes))
    }

    pub fn archive(bytes: &[u8], at: i64) -> Archive {
        let full_file_revision = revision(bytes);
        Archive {
            revision: NewRevision {
                command_id: COMMAND.to_owned(),
                full_file_revision: full_file_revision.clone(),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: at,
                source: bytes.to_vec(),
            },
            tombstone: Tombstone {
                command_id: COMMAND.to_owned(),
                archived_at: at,
                root_id: ROOT.to_owned(),
                path: "reports/log-report.md".to_owned(),
                full_file_revision,
                archived_by: None,
                restored_at: None,
            },
        }
    }

    pub fn revocation() -> Payload {
        Payload::Revocation(Revocation {
            capability: None,
            command_id: Some(COMMAND.to_owned()),
            generation: Some(1),
            output_folder_id: None,
            principal_id: None,
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject: RevocationSubject::Admission,
        })
    }

    pub fn row(bytes: &[u8]) -> CatalogueRow {
        CatalogueRow {
            root_id: ROOT.to_owned(),
            path: "reports/log-report.md".to_owned(),
            command_id: Some(COMMAND.to_owned()),
            name: Some("log-report".to_owned()),
            catalogue_state: CatalogueState::Valid,
            full_file_revision: Some(revision(bytes)),
            executable_digest: None,
            schema_digest: None,
            title: None,
            risk: None,
            tags_json: "[]".to_owned(),
            diagnostics_json: "[]".to_owned(),
            file_device: None,
            file_inode: None,
            file_size: None,
            observed_at: NOW_MS,
        }
    }

    pub fn count(temp: &TempSupport, table: &str) -> i64 {
        temp.raw()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }
}

use helpers::*;

#[test]
fn an_unapproved_command_is_archived_with_its_bytes_and_nothing_appended() {
    let temp = TempSupport::new("tomb-plain");
    let mut store = open(&temp);
    let records_before = store.records().unwrap().len();
    let appended = store
        .archive_command(&archive(b"one", NOW_MS), None, NOW_MS, &mut |_| false)
        .unwrap();
    assert_eq!(appended, None);
    assert_eq!(store.records().unwrap().len(), records_before);
    let latest = store.latest_tombstone(COMMAND).unwrap().unwrap();
    assert_eq!(latest.full_file_revision, revision(b"one"));
    assert_eq!(latest.restored_at, None);
    assert_eq!(store.archived_commands().unwrap(), [COMMAND]);
    // The tombstone's revision keeps its bytes.
    assert_eq!(
        store
            .revision_source(COMMAND, &revision(b"one"))
            .unwrap()
            .unwrap()
            .as_deref(),
        Some(&b"one"[..])
    );
    assert_eq!(store.latest_tombstone("other").unwrap(), None);
}

#[test]
fn an_approved_command_is_archived_with_its_revocation_in_one_append() {
    let temp = TempSupport::new("tomb-revoke");
    let mut store = open(&temp);
    let before = store.records().unwrap().len();
    let appended = store
        .archive_command(
            &archive(b"one", NOW_MS),
            Some(revocation()),
            NOW_MS,
            &mut |_| false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(appended.payload, revocation());
    assert_eq!(store.records().unwrap().len(), before + 1);
    assert_eq!(count(&temp, "tombstones"), 1);

    // An append stopped before its commit keeps neither the record nor the tombstone.
    let later = NOW_MS + 1_000;
    let crashed = store.archive_command(
        &archive(b"two", later),
        Some(revocation()),
        later,
        &mut |point| point == AppendPoint::AfterHead,
    );
    assert!(matches!(
        crashed,
        Err(StoreError::AppendCrashed(AppendPoint::AfterHead))
    ));
    drop(store);
    // The keychain head moved ahead of the store, which the next open reads as lockdown; the
    // tombstone table is as the committed archive left it.
    assert_eq!(count(&temp, "tombstones"), 1);
    assert_eq!(count(&temp, "policy_records") as usize, before + 1);
}

#[test]
fn a_refused_append_leaves_no_tombstone() {
    let temp = TempSupport::new("tomb-lockdown");
    let mut store = open(&temp);
    temp.memory.remove(KeyItem::Key);
    let refused = store.archive_command(
        &archive(b"one", NOW_MS),
        Some(revocation()),
        NOW_MS,
        &mut |_| false,
    );
    assert!(matches!(refused, Err(StoreError::Lockdown(_))));
    assert_eq!(count(&temp, "tombstones"), 0);
}

#[test]
fn only_a_revocation_rides_on_an_archive() {
    let temp = TempSupport::new("tomb-kind");
    let mut store = open(&temp);
    let disable = Payload::CommandDisable(CommandDisable {
        command_id: COMMAND.to_owned(),
        disabled: true,
    });
    assert!(matches!(
        store.archive_command(&archive(b"one", NOW_MS), Some(disable), NOW_MS, &mut |_| {
            false
        }),
        Err(StoreError::Invalid { .. })
    ));
    assert_eq!(count(&temp, "tombstones"), 0);
    assert_eq!(count(&temp, "policy_records"), 0);
}

#[test]
fn a_restore_marks_the_latest_tombstone_once_and_a_later_archive_is_the_latest() {
    let temp = TempSupport::new("tomb-restore");
    let mut store = open(&temp);
    store
        .archive_command(&archive(b"one", NOW_MS), None, NOW_MS, &mut |_| false)
        .unwrap();
    let restored_at = NOW_MS + 5;
    store
        .record_restore(COMMAND, NOW_MS, &row(b"one"), None, restored_at)
        .unwrap();
    let latest = store.latest_tombstone(COMMAND).unwrap().unwrap();
    assert_eq!(latest.restored_at, Some(restored_at));
    assert!(store.archived_commands().unwrap().is_empty());
    let entries = store.catalogue_entries().unwrap();
    assert_eq!(entries, [row(b"one")]);

    // A second restore of the same tombstone writes nothing.
    assert!(matches!(
        store.record_restore(COMMAND, NOW_MS, &row(b"one"), None, restored_at + 1),
        Err(StoreError::Invalid { .. })
    ));
    assert_eq!(
        store
            .latest_tombstone(COMMAND)
            .unwrap()
            .unwrap()
            .restored_at,
        Some(restored_at)
    );

    // Archived again, the new tombstone is the latest; restoring the earlier one is refused.
    let again = NOW_MS + 10;
    store
        .archive_command(&archive(b"two", again), None, again, &mut |_| false)
        .unwrap();
    assert_eq!(store.archived_commands().unwrap(), [COMMAND]);
    assert_eq!(
        store
            .latest_tombstone(COMMAND)
            .unwrap()
            .unwrap()
            .full_file_revision,
        revision(b"two")
    );
    assert!(matches!(
        store.record_restore(COMMAND, NOW_MS, &row(b"one"), None, again + 1),
        Err(StoreError::Invalid { .. })
    ));
    store
        .record_restore(COMMAND, again, &row(b"two"), None, again + 1)
        .unwrap();
    assert!(store.archived_commands().unwrap().is_empty());
    assert_eq!(count(&temp, "tombstones"), 2);
}

/// A restore appends no record, so its commit consumes its presence challenge: a challenge the
/// store never issued, or one already consumed, refuses the commit and leaves the tombstone
/// unrestored.
#[test]
fn a_restore_consumes_its_challenge_in_its_commit() {
    let temp = TempSupport::new("tomb-challenge");
    let mut store = open(&temp);
    store
        .archive_command(&archive(b"one", NOW_MS), None, NOW_MS, &mut |_| false)
        .unwrap();
    let challenge = "Y2hhbGxlbmdlLWZvci10aGUtcmVzdG9yZS0wMDAwMDA";
    store
        .issue_challenge(&ChallengeRow {
            challenge: challenge.to_owned(),
            decision_fingerprint: "0".repeat(64),
            issued_at: NOW_MS,
            expires_at: NOW_MS + 120_000,
            consumed: false,
            run_id: None,
        })
        .unwrap();
    assert!(matches!(
        store.record_restore(
            COMMAND,
            NOW_MS,
            &row(b"one"),
            Some("never-issued"),
            NOW_MS + 1
        ),
        Err(StoreError::ChallengeUnavailable { used: false })
    ));
    assert_eq!(store.archived_commands().unwrap(), [COMMAND]);
    store
        .record_restore(COMMAND, NOW_MS, &row(b"one"), Some(challenge), NOW_MS + 1)
        .unwrap();
    assert!(store.challenge(challenge).unwrap().unwrap().consumed);
    assert!(store.archived_commands().unwrap().is_empty());
}

/// A person's decision writes a managed revision with its writer and the path's row, and
/// nothing else is accepted.
#[test]
fn a_decisions_write_records_its_managed_revision() {
    let temp = TempSupport::new("tomb-decision-write");
    let mut store = open(&temp);
    // The runtime writes the app principal's row at start; a write names it as its writer.
    store
        .ensure_principal(&overcoil_store::runs::PrincipalRow {
            principal_id: "app".to_owned(),
            name: "app".to_owned(),
            kind: overcoil_protocol::ops::ClientKind::App,
            display_name: "Overcoil".to_owned(),
            client_version: "test".to_owned(),
            claimed_info_json: "{}".to_owned(),
            key: [0; 32],
            created_at: NOW_MS,
        })
        .unwrap();
    let written = NewRevision {
        command_id: COMMAND.to_owned(),
        full_file_revision: revision(b"two"),
        origin: RevisionOrigin::Managed,
        written_by: Some("app".to_owned()),
        first_observed_at: NOW_MS,
        source: b"two".to_vec(),
    };
    let external = NewRevision {
        origin: RevisionOrigin::External,
        written_by: None,
        ..written.clone()
    };
    assert!(matches!(
        store.record_decision_write(&external, &row(b"two")),
        Err(StoreError::Invalid { .. })
    ));
    store.record_decision_write(&written, &row(b"two")).unwrap();
    assert_eq!(store.catalogue_entries().unwrap(), [row(b"two")]);
    assert_eq!(
        store.revision_source(COMMAND, &revision(b"two")).unwrap(),
        Some(Some(b"two".to_vec()))
    );
}

#[test]
fn an_archive_whose_parts_disagree_is_refused() {
    let temp = TempSupport::new("tomb-invalid");
    let mut store = open(&temp);
    let mut mismatched = archive(b"one", NOW_MS);
    mismatched.tombstone.full_file_revision = revision(b"other");
    let mut managed = archive(b"one", NOW_MS);
    managed.revision.origin = RevisionOrigin::Managed;
    let mut restored = archive(b"one", NOW_MS);
    restored.tombstone.restored_at = Some(NOW_MS);
    for bad in [mismatched, managed, restored] {
        assert!(matches!(
            store.archive_command(&bad, None, NOW_MS, &mut |_| false),
            Err(StoreError::Invalid { .. })
        ));
    }
    assert_eq!(count(&temp, "tombstones"), 0);
    assert_eq!(count(&temp, "command_revisions"), 0);
}

#[test]
fn a_proposal_archive_commits_its_tombstone_and_request_together_and_appends_nothing() {
    use overcoil_protocol::ops::ClientKind;
    use overcoil_store::runs::{PrincipalRow, Request};

    const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let temp = TempSupport::new("tomb-proposal");
    let mut store = open(&temp);
    store
        .ensure_principal(&PrincipalRow {
            principal_id: PRINCIPAL.to_owned(),
            name: "agent".to_owned(),
            kind: ClientKind::Mcp,
            display_name: "Agent".to_owned(),
            client_version: "test".to_owned(),
            claimed_info_json: "{}".to_owned(),
            key: [7; 32],
            created_at: NOW_MS,
        })
        .unwrap();
    let records_before = store.records().unwrap().len();
    let request = Request {
        principal_id: PRINCIPAL.to_owned(),
        request_id: "a-1".to_owned(),
        op: "proposal.archive".to_owned(),
        params_digest: "d".repeat(64),
        submitted_at: NOW_MS,
    };
    // A tombstone that doesn't name the requesting principal is refused, and nothing is written.
    let unnamed = archive(b"one", NOW_MS);
    assert!(matches!(
        store.archive_proposal(&unnamed, &request, "{}"),
        Err(StoreError::Invalid { .. })
    ));
    assert_eq!(count(&temp, "tombstones"), 0);
    let mut named = archive(b"one", NOW_MS);
    named.tombstone.archived_by = Some(PRINCIPAL.to_owned());
    store
        .archive_proposal(&named, &request, "{\"archived\":true}")
        .unwrap();
    assert_eq!(store.records().unwrap().len(), records_before);
    let latest = store.latest_tombstone(COMMAND).unwrap().unwrap();
    assert_eq!(latest.archived_by.as_deref(), Some(PRINCIPAL));
    let earlier = store.earlier_submission(PRINCIPAL, "a-1").unwrap().unwrap();
    assert_eq!(earlier.op, "proposal.archive");
    assert_eq!(earlier.result_json.as_deref(), Some("{\"archived\":true}"));
    // The same request ID again is refused by the store, and the first archive stands.
    let mut again = archive(b"two", NOW_MS + 1);
    again.tombstone.archived_by = Some(PRINCIPAL.to_owned());
    assert!(store.archive_proposal(&again, &request, "{}").is_err());
    assert_eq!(count(&temp, "tombstones"), 1);
}
