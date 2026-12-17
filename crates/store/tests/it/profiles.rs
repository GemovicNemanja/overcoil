//! Profile revisions through a real store: the `profile_definition`
//! record and the `profiles` and `profile_revisions` rows written in one transaction, the
//! revision rule, a deletion and the revision after it, and the reads.

use crate::support;

use overcoil_store::chain::{ChallengeRow, ProfileWrite, StoreError};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, ProfileDefinition, ProfileDeletion};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub const EMPTY: &str = r#"{"overcoil_profile":1,"pass":[],"path_prepend":[],"set":{}}"#;
    pub const HOMEBREW: &str = r#"{"overcoil_profile":1,"pass":[],"path_prepend":["/opt/homebrew/bin","/opt/homebrew/sbin"],"set":{}}"#;

    pub fn definition(name: &str, revision: u64) -> Payload {
        Payload::ProfileDefinition(ProfileDefinition {
            definition_digest: "0".repeat(64),
            name: name.to_owned(),
            revision,
        })
    }

    pub fn write(name: &str, revision: u64, preset: Option<&str>, json: &str) -> ProfileWrite {
        ProfileWrite {
            name: name.to_owned(),
            revision,
            preset: preset.map(str::to_owned),
            definition_json: json.to_owned(),
        }
    }
}

use helpers::*;

#[test]
fn a_profile_revision_is_written_with_its_record_and_read_back() {
    let temp = TempSupport::new("profiles");
    let mut store = open(&temp);
    assert_eq!(store.profiles().unwrap(), []);
    let records = store
        .append_decision(
            vec![definition("homebrew", 1)],
            &[write("homebrew", 1, Some("homebrew"), HOMEBREW)],
            None,
            NOW_MS,
        )
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].payload, definition("homebrew", 1));
    let rows = store.profiles().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "homebrew");
    assert_eq!(rows[0].revision, 1);
    assert_eq!(rows[0].preset.as_deref(), Some("homebrew"));
    assert_eq!(rows[0].definition_json, HOMEBREW);
    assert_eq!(rows[0].recorded_at, NOW_MS);

    // A second revision keeps the first one's content and its preset origin when the write
    // carries it.
    store
        .append_decision(
            vec![definition("homebrew", 2)],
            &[write("homebrew", 2, Some("homebrew"), EMPTY)],
            None,
            NOW_MS + 1,
        )
        .unwrap();
    drop(store);
    let store = open(&temp);
    let rows = store.profiles().unwrap();
    assert_eq!(rows[0].revision, 2);
    assert_eq!(rows[0].definition_json, EMPTY);
    assert_eq!(
        store.profile_revision("homebrew", 1).unwrap().as_deref(),
        Some(HOMEBREW)
    );
    assert_eq!(store.profile_revision("homebrew", 3).unwrap(), None);
    assert_eq!(store.records().unwrap().len(), 2);
}

#[test]
fn a_revision_out_of_order_or_without_its_record_writes_nothing() {
    let temp = TempSupport::new("profile-order");
    let mut store = open(&temp);
    match store.append_decision(
        vec![definition("tools", 2)],
        &[write("tools", 2, None, EMPTY)],
        None,
        NOW_MS,
    ) {
        Err(StoreError::ProfileRevisionOutOfOrder {
            name,
            expected: 1,
            found: 2,
        }) => assert_eq!(name, "tools"),
        other => panic!("{other:?}"),
    }
    match store.append_decision(
        vec![definition("tools", 1)],
        &[write("other", 1, None, EMPTY)],
        None,
        NOW_MS,
    ) {
        Err(StoreError::Invalid { .. }) => {}
        other => panic!("{other:?}"),
    }
    match store.append_decision(Vec::new(), &[], None, NOW_MS) {
        Err(StoreError::Invalid { .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(store.profiles().unwrap(), []);
    assert_eq!(store.records().unwrap(), []);
}

#[test]
fn a_decision_of_several_records_consumes_its_challenge_with_the_last() {
    let temp = TempSupport::new("profile-challenge");
    let mut store = open(&temp);
    store
        .issue_challenge(&ChallengeRow {
            challenge: "fake-challenge".to_owned(),
            decision_fingerprint: "f".repeat(64),
            issued_at: NOW_MS,
            expires_at: NOW_MS + 120_000,
            consumed: false,
            run_id: None,
        })
        .unwrap();
    let records = store
        .append_decision(
            vec![definition("ssh", 1), definition("local-bin", 1)],
            &[
                write("ssh", 1, Some("ssh"), EMPTY),
                write("local-bin", 1, None, EMPTY),
            ],
            Some("fake-challenge"),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(records.iter().map(|r| r.seq).collect::<Vec<_>>(), [1, 2]);
    let consumed_by: i64 = temp
        .raw()
        .query_row(
            "SELECT consumed_by_seq FROM presence_challenges WHERE challenge = 'fake-challenge'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(consumed_by, 2);
    let names: Vec<String> = store
        .profiles()
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert_eq!(names, ["local-bin", "ssh"]);
}

#[test]
fn a_deletion_hides_the_profile_and_its_revisions_continue_afterwards() {
    let temp = TempSupport::new("profile-deletion");
    let mut store = open(&temp);
    let deletion = |revision| {
        Payload::ProfileDeletion(ProfileDeletion {
            name: "tools".to_owned(),
            revision,
        })
    };
    // Nothing stored: nothing to delete, and nothing is appended.
    match store.append_decision(vec![deletion(1)], &[], None, NOW_MS) {
        Err(StoreError::ProfileNotCurrent { name, revision: 1 }) => assert_eq!(name, "tools"),
        other => panic!("{other:?}"),
    }
    for revision in [1, 2] {
        store
            .append_decision(
                vec![definition("tools", revision)],
                &[write("tools", revision, None, EMPTY)],
                None,
                NOW_MS,
            )
            .unwrap();
    }
    // A stale revision, or a deletion beside a write of the same profile, writes nothing.
    match store.append_decision(vec![deletion(1)], &[], None, NOW_MS) {
        Err(StoreError::ProfileNotCurrent { revision: 1, .. }) => {}
        other => panic!("{other:?}"),
    }
    match store.append_decision(
        vec![definition("tools", 3), deletion(2)],
        &[write("tools", 3, None, EMPTY)],
        None,
        NOW_MS,
    ) {
        Err(StoreError::ProfileNotCurrent { revision: 2, .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(store.records().unwrap().len(), 2);

    let records = store
        .append_decision(vec![deletion(2)], &[], None, NOW_MS + 5)
        .unwrap();
    assert_eq!(records[0].payload, deletion(2));
    assert_eq!(store.profiles().unwrap(), []);
    // The content of every revision stays, so a run can still name what it received.
    assert_eq!(
        store.profile_revision("tools", 2).unwrap().as_deref(),
        Some(EMPTY)
    );
    let deleted_at: Option<i64> = temp
        .raw()
        .query_row(
            "SELECT deleted_at FROM profiles WHERE name = 'tools'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(deleted_at, Some(NOW_MS + 5));
    // A second deletion finds nothing current.
    match store.append_decision(vec![deletion(2)], &[], None, NOW_MS) {
        Err(StoreError::ProfileNotCurrent { .. }) => {}
        other => panic!("{other:?}"),
    }

    // Stored again under the name, the profile takes the revision after the deleted one.
    match store.append_decision(
        vec![definition("tools", 1)],
        &[write("tools", 1, None, EMPTY)],
        None,
        NOW_MS,
    ) {
        Err(StoreError::ProfileRevisionOutOfOrder {
            expected: 3,
            found: 1,
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
    store
        .append_decision(
            vec![definition("tools", 3)],
            &[write("tools", 3, None, EMPTY)],
            None,
            NOW_MS,
        )
        .unwrap();
    let rows = store.profiles().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].revision, 3);
}
