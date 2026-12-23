//! The output folders the signed chain registers (`spec/storage/output-folders.md`, registration
//! and identity): what replaying the chain gives, what an append refuses before it signs
//! anything, and that no refusal leaves a record, a consumed challenge or a moved request.
//!
//! No test touches a folder: the store compares the canonical paths and identities it is given.

use crate::support;

use overcoil_store::chain::{AppendPoint, Integrity, StoreError};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::output_folders::{OutputFolderError, OutputFolders};
use overcoil_store::policy::{
    OutputFolderRegistration, Payload, Revocation, RevocationSubject, RootRegistration,
};
use support::{NOW_MS, OPTIONS, TempSupport, issue, output_folder, register_output};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const REQUEST: &str = "req_01j8x7r0a2b4c6d8e0f2g4h6j8";

    pub fn opened(name: &str) -> (TempSupport, Store) {
        let temp = TempSupport::new(name);
        let store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        (temp, store)
    }

    pub fn add(registration: OutputFolderRegistration) -> Payload {
        Payload::OutputFolderRegistration(registration)
    }

    pub fn removal(id: &str) -> Payload {
        Payload::Revocation(Revocation {
            capability: None,
            command_id: None,
            generation: None,
            output_folder_id: Some(id.to_owned()),
            principal_id: None,
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject: RevocationSubject::OutputFolderRegistration,
        })
    }

    pub fn root(path: &str) -> Payload {
        Payload::RootRegistration(RootRegistration {
            name: "Commands".to_owned(),
            path: path.to_owned(),
            root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6j8".to_owned(),
        })
    }

    /// The refusal of a decision, which must leave the records and the challenge as they were.
    pub fn refused(store: &mut Store, name: &str, payloads: Vec<Payload>) -> OutputFolderError {
        let before = store.records().unwrap();
        issue(store, name);
        let refusal = match store.append_decision(payloads, &[], Some(name), NOW_MS) {
            Err(StoreError::OutputFolder(refusal)) => refusal,
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(store.records().unwrap(), before, "{name}");
        assert!(!store.challenge(name).unwrap().unwrap().consumed, "{name}");
        assert!(!refusal.to_string().is_empty());
        refusal
    }

    pub fn in_force(store: &mut Store) -> Vec<String> {
        store
            .registered_output_folders()
            .unwrap()
            .in_force()
            .map(|folder| folder.registration.review.decision.path.clone())
            .collect()
    }

    /// A client's pending request for an output folder.
    pub fn pending_request(temp: &TempSupport) {
        let conn = temp.raw();
        conn.execute(
            "INSERT INTO principals (principal_id, name, kind, display_name, client_version,
                claimed_info_json, key, created_at)
             VALUES ('prn_1', 'local', 'cli', 'Local', 'test', '{}', zeroblob(32), 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO client_requests
             VALUES (?1, 'prn_1', 'register_output_folder', '{}', 'pending', 1, ?2, NULL, NULL,
                NULL)",
            rusqlite::params![REQUEST, NOW_MS + 1],
        )
        .unwrap();
    }

    pub fn request_state(temp: &TempSupport) -> String {
        temp.raw()
            .query_row("SELECT state FROM client_requests", [], |row| row.get(0))
            .unwrap()
    }
}

use helpers::*;

#[test]
fn a_registration_holds_until_its_removal_and_the_history_keeps_both() {
    let (temp, mut store) = opened("outputs-replay");
    let first = output_folder("Reports", "/work/Reports", 'a', '1');
    register_output(&mut store, "first", first.clone());
    register_output(
        &mut store,
        "second",
        output_folder("Reports2", "/work/Reports2", 'b', '2'),
    );
    // A shared name prefix is no overlap, and removing asks no presence of the store.
    assert_eq!(in_force(&mut store), ["/work/Reports", "/work/Reports2"]);
    let id = first.review.output_folder_id.clone();
    store.append(removal(&id), NOW_MS + 1_000).unwrap();
    assert_eq!(in_force(&mut store), ["/work/Reports2"]);

    // The same name and path again is a registration of its own.
    let again = output_folder("Reports", "/work/Reports", 'c', '3');
    register_output(&mut store, "again", again.clone());
    drop(store);
    let mut store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.integrity(), Integrity::Verified);
    let folders = store.registered_output_folders().unwrap();
    assert!(folders.get(&id).is_none());
    assert_eq!(
        folders
            .get(&again.review.output_folder_id)
            .map(|folder| &folder.registration),
        Some(&again)
    );
    let removed = &folders.history()[0];
    assert_eq!((removed.seq, &removed.registration), (1, &first));
    assert_eq!(removed.recorded_at, "2026-03-02T09:04:00Z");
    let end = removed.removed.as_ref().unwrap();
    assert_eq!(
        (end.seq, end.recorded_at.as_str()),
        (3, "2026-03-02T09:04:01Z")
    );
    assert_eq!(folders.history().len(), 3);
}

#[test]
fn an_addition_that_cannot_stand_appends_nothing() {
    let (_temp, mut store) = opened("outputs-refused");
    let held = output_folder("Reports", "/work/Reports", 'a', '1');
    let id = held.review.output_folder_id.clone();
    register_output(&mut store, "held", held.clone());

    let refusal = refused(
        &mut store,
        "same-id",
        vec![add(output_folder("Other", "/other", 'a', '2'))],
    );
    assert!(matches!(refusal, OutputFolderError::IdReused { .. }));
    let refusal = refused(
        &mut store,
        "same-name",
        vec![add(output_folder("Reports", "/other", 'b', '2'))],
    );
    assert!(matches!(refusal, OutputFolderError::NameTaken { .. }));
    for (name, path, identity) in [
        ("same-path", "/work/Reports", '2'),
        ("inside", "/work/Reports/Weekly", '2'),
        ("around", "/work", '2'),
        ("alias", "/link", '1'),
    ] {
        let refusal = refused(
            &mut store,
            name,
            vec![add(output_folder("Other", path, 'b', identity))],
        );
        assert!(
            matches!(refusal, OutputFolderError::Overlaps { .. }),
            "{name}: {refusal}"
        );
    }
    for path in ["/", "/a/", "/a//b", "/a/./b", "/a/../b", "/a\0", "relative"] {
        let refusal = refused(
            &mut store,
            &format!("path {path:?}"),
            vec![add(output_folder("Other", path, 'b', '2'))],
        );
        assert!(
            matches!(refusal, OutputFolderError::Malformed { .. }),
            "{path:?}"
        );
    }
    // The witnessed identity is the reviewed one for a folder that existed, and never the
    // parent's for one the decision created.
    let mut replaced = output_folder("Other", "/other", 'b', '2');
    replaced.identity = "3".repeat(64);
    let mut parent = output_folder("Other", "/other", 'b', '2');
    parent.review.missing = 1;
    parent.review.decision.create = true;
    for (name, broken) in [("replaced", replaced), ("parent", parent)] {
        let refusal = refused(&mut store, name, vec![add(broken)]);
        assert!(
            matches!(refusal, OutputFolderError::Malformed { .. }),
            "{name}"
        );
    }

    // A removed ID is spent, and is removed once.
    store.append(removal(&id), NOW_MS).unwrap();
    let refusal = refused(&mut store, "spent", vec![add(held)]);
    assert!(matches!(refusal, OutputFolderError::IdReused { .. }));
    let refusal = refused(&mut store, "twice", vec![removal(&id)]);
    assert!(matches!(refusal, OutputFolderError::NotInForce { .. }));
    assert!(in_force(&mut store).is_empty());
}

/// One decision stands or falls whole: a later record that can't stand takes the earlier ones
/// with it, and a folder removed earlier in the decision leaves its name and path free.
#[test]
fn a_decision_is_checked_record_by_record_and_kept_whole() {
    let (_temp, mut store) = opened("outputs-group");
    let first = output_folder("Reports", "/work/Reports", 'a', '1');
    let refusal = refused(
        &mut store,
        "pair",
        vec![
            add(first.clone()),
            add(output_folder("Reports", "/other", 'b', '2')),
        ],
    );
    assert!(matches!(refusal, OutputFolderError::NameTaken { .. }));
    register_output(&mut store, "first", first.clone());
    issue(&mut store, "replace");
    store
        .append_decision(
            vec![
                removal(&first.review.output_folder_id),
                add(output_folder("Reports", "/work/Reports", 'b', '2')),
            ],
            &[],
            Some("replace"),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(in_force(&mut store), ["/work/Reports"]);
}

#[test]
fn an_addition_without_a_challenge_is_refused() {
    let (_temp, mut store) = opened("outputs-presence");
    let refusal = store.append(
        add(output_folder("Reports", "/work/Reports", 'a', '1')),
        NOW_MS,
    );
    assert!(matches!(
        refusal,
        Err(StoreError::OutputFolder(
            OutputFolderError::PresenceMissing { .. }
        ))
    ));
    assert!(store.records().unwrap().is_empty());
}

/// Setup's one decision may review two missing folders, the command folder it registers and the
/// output in it; nothing else may.
#[test]
fn two_missing_folders_need_the_command_folder_in_the_same_decision() {
    let (_temp, mut store) = opened("outputs-setup");
    let mut output = output_folder("Output", "/home/Overcoil/Output", 'a', '1');
    output.review.missing = 2;
    output.review.decision.create = true;
    output.review.anchor = "9".repeat(64);
    for (name, payloads) in [
        ("alone", vec![add(output.clone())]),
        ("elsewhere", vec![root("/work"), add(output.clone())]),
        ("after", vec![add(output.clone()), root("/home/Overcoil")]),
    ] {
        let refusal = refused(&mut store, name, payloads);
        assert!(
            matches!(refusal, OutputFolderError::ParentNotRegistered { .. }),
            "{name}"
        );
    }
    issue(&mut store, "setup");
    store
        .append_decision(
            vec![root("/home/Overcoil"), add(output)],
            &[],
            Some("setup"),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(in_force(&mut store), ["/home/Overcoil/Output"]);
}

/// The review names the request the decision answers, and the request moves only with the
/// record: a mismatch and a stop before the commit leave it pending.
#[test]
fn a_request_and_its_registration_commit_together_or_not_at_all() {
    let (temp, mut store) = opened("outputs-request");
    pending_request(&temp);
    let direct = output_folder("Reports", "/work/Reports", 'a', '1');
    let mut requested = direct.clone();
    requested.review.request_id = Some(REQUEST.to_owned());
    issue(&mut store, "challenge");
    for (payload, answered) in [
        (add(direct.clone()), Some(REQUEST)),
        (add(requested.clone()), None),
        (removal(&direct.review.output_folder_id), Some(REQUEST)),
    ] {
        let refusal =
            store.append_answering(vec![payload], &[], answered, Some("challenge"), NOW_MS);
        assert!(matches!(
            refusal,
            Err(StoreError::OutputFolder(
                OutputFolderError::RequestMismatch { .. }
            ))
        ));
        assert_eq!(request_state(&temp), "pending");
    }
    // The keychain refusing the head fails the decision after every row was written.
    temp.memory.set_failing_writes(true);
    let failed = store.append_answering(
        vec![add(requested.clone())],
        &[],
        Some(REQUEST),
        Some("challenge"),
        NOW_MS,
    );
    assert!(matches!(failed, Err(StoreError::KeyStore(_))));
    temp.memory.set_failing_writes(false);
    assert_eq!(request_state(&temp), "pending");
    assert!(in_force(&mut store).is_empty());

    store
        .append_answering(
            vec![add(requested)],
            &[],
            Some(REQUEST),
            Some("challenge"),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(request_state(&temp), "decided");
    assert_eq!(in_force(&mut store), ["/work/Reports"]);
}

#[test]
fn a_stop_before_the_head_registers_nothing_after_a_restart() {
    let (temp, mut store) = opened("outputs-crash");
    issue(&mut store, "challenge");
    let new = add(output_folder("Reports", "/work/Reports", 'a', '1'));
    let stopped =
        store.append_decision_at(vec![new], &[], Some("challenge"), NOW_MS, &mut |point| {
            point == AppendPoint::AfterRecord
        });
    assert!(matches!(stopped, Err(StoreError::AppendCrashed(_))));
    drop(store);
    let mut store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
    assert_eq!(store.integrity(), Integrity::Verified);
    assert!(in_force(&mut store).is_empty());
}

/// A record edited behind the store's back, and a verified history that contradicts itself, are
/// each an error, never a set.
#[test]
fn a_set_that_cannot_be_established_is_an_error_and_never_empty() {
    let (temp, mut store) = opened("outputs-lost");
    register_output(
        &mut store,
        "first",
        output_folder("Reports", "/work/Reports", 'a', '1'),
    );
    let records = store.records().unwrap();
    let twice = [records[0].clone(), records[0].clone()];
    assert!(matches!(
        OutputFolders::replay(&twice),
        Err(OutputFolderError::IdReused { .. })
    ));
    temp.raw()
        .execute(
            "UPDATE policy_records SET record_json = replace(record_json, 'Reports', 'Elsewhere')",
            [],
        )
        .unwrap();
    for _ in 0..2 {
        assert!(matches!(
            store.registered_output_folders(),
            Err(StoreError::Lockdown(_))
        ));
    }
    assert!(store.integrity().lockdown().is_some(), "the lockdown holds");
}
