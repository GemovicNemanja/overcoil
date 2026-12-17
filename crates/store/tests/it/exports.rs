//! The Raycast export manifest through a real store: an export replaces its folder's rows and
//! records its submission in one commit, an export the runtime follows on its own records none,
//! and both leave the rows of every other folder alone; and the one-time move's rows, settled
//! once each.

use crate::support;

use overcoil_protocol::ops::ClientKind;
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::exports::{ExportRow, MoveOutcome, MoveReason};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::Payload;
use overcoil_store::runs::{PrincipalRow, Request};
use serde_json::{Value, json};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const OWNER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const FOLDER: &str = "/support/exports/raycast";

    pub fn world() -> (TempSupport, Store) {
        let temp = TempSupport::new("exports");
        let mut store =
            Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        store
            .ensure_principal(&PrincipalRow {
                principal_id: OWNER.to_owned(),
                name: "owner".to_owned(),
                kind: ClientKind::Cli,
                display_name: "owner".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [7; 32],
                created_at: NOW_MS,
            })
            .unwrap();
        (temp, store)
    }

    pub fn request(request_id: &str) -> Request {
        Request {
            principal_id: OWNER.to_owned(),
            request_id: request_id.to_owned(),
            op: "export.raycast".to_owned(),
            params_digest: "d".repeat(64),
            submitted_at: NOW_MS,
        }
    }

    pub fn row(path: &str, hash: char) -> ExportRow {
        ExportRow {
            path: path.to_owned(),
            command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
            schema_digest: "a".repeat(64),
            metadata_revision: "b".repeat(64),
            generated_hash: hash.to_string().repeat(64),
            generated_at: NOW_MS,
        }
    }
}

use helpers::*;

#[test]
fn an_export_replaces_its_folders_rows_and_records_its_submission() {
    let (_temp, mut store) = world();
    let first = [
        row(&format!("{FOLDER}/overcoil-a-11111111.sh"), '1'),
        row(&format!("{FOLDER}/overcoil-b-22222222.sh"), '2'),
    ];
    store
        .record_export(FOLDER, &first, &request("e-1"), "{\"n\":1}")
        .unwrap();
    assert_eq!(store.raycast_exports().unwrap(), first);

    let second = [row(&format!("{FOLDER}/overcoil-b-22222222.sh"), '3')];
    store
        .record_export(FOLDER, &second, &request("e-2"), "{\"n\":2}")
        .unwrap();
    assert_eq!(store.raycast_exports().unwrap(), second);

    let earlier = store.earlier_submission(OWNER, "e-2").unwrap().unwrap();
    assert_eq!(earlier.op, "export.raycast");
    assert_eq!(earlier.result_json.as_deref(), Some("{\"n\":2}"));

    // The same request ID again is refused by the store, and nothing changes.
    assert!(
        store
            .record_export(FOLDER, &[], &request("e-2"), "{}")
            .is_err()
    );
    assert_eq!(store.raycast_exports().unwrap(), second);
}

#[test]
fn an_export_never_touches_another_folders_rows() {
    let (_temp, mut store) = world();
    let elsewhere = row("/elsewhere/overcoil-a-11111111.sh", '1');
    store
        .record_export(
            "/elsewhere",
            std::slice::from_ref(&elsewhere),
            &request("e-1"),
            "{}",
        )
        .unwrap();
    store
        .record_export(FOLDER, &[], &request("e-2"), "{}")
        .unwrap();
    assert_eq!(store.raycast_exports().unwrap(), vec![elsewhere]);
    // A row outside the folder is refused, and nothing is committed.
    assert!(
        store
            .record_export(FOLDER, &[row("/other/x.sh", '4')], &request("e-3"), "{}")
            .is_err()
    );
    assert!(store.earlier_submission(OWNER, "e-3").unwrap().is_none());
}

#[test]
fn an_export_the_runtime_follows_records_no_submission() {
    let (_temp, mut store) = world();
    store
        .record_export(
            FOLDER,
            &[row(&format!("{FOLDER}/a.sh"), 'a')],
            &request("r-1"),
            "{}",
        )
        .unwrap();
    let followed = [row(&format!("{FOLDER}/b.sh"), 'b')];
    store.record_followed_export(FOLDER, &followed).unwrap();
    assert_eq!(store.raycast_exports().unwrap(), followed);
    assert!(
        store
            .record_followed_export(FOLDER, &[row("/elsewhere/c.sh", 'c')])
            .is_err(),
        "every row is in the folder"
    );
    assert_eq!(store.raycast_exports().unwrap(), followed);
}

#[cfg(test)]
mod moving {
    use super::*;

    /// The store before the move's step, with shims of three commands, then opened at the
    /// current version.
    pub fn moved_world() -> (TempSupport, Store) {
        let temp = TempSupport::new("exports-move");
        let before = Migrations::new(
            Migrations::builtin()
                .steps()
                .iter()
                .filter(|step| step.version <= 20)
                .cloned()
                .collect(),
        )
        .unwrap();
        drop(Store::open(&temp.path, &before, &OPTIONS, temp.keys()).unwrap());
        let conn = temp.raw();
        for (path, command) in [("/s/a.sh", "a"), ("/s/b.sh", "b"), ("/s/c.sh", "c")] {
            conn.execute(
                "INSERT INTO raycast_exports (path, command_id, target, schema_digest,
                    metadata_revision, generated_hash, generated_at)
                 VALUES (?1, ?2, 'raycast', 's', 'm', ?3, 0)",
                rusqlite::params![path, command, "0".repeat(64)],
            )
            .unwrap();
        }
        drop(conn);
        let store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        (temp, store)
    }

    pub fn written(command_id: &str) -> NewRevision {
        NewRevision {
            command_id: command_id.to_owned(),
            full_file_revision: "e".repeat(64),
            origin: RevisionOrigin::Managed,
            written_by: None,
            first_observed_at: NOW_MS,
            source: b"moved".to_vec(),
        }
    }
}

use moving::*;

#[test]
fn each_move_settles_once_and_names_what_it_wrote() {
    let (_temp, mut store) = moved_world();
    let rows = store.raycast_moves().unwrap();
    assert_eq!(rows.len(), 3);
    assert!(
        rows.iter()
            .all(|row| row.outcome.is_none() && row.revision.is_none() && row.settled_at.is_none())
    );

    // A written row names its revision, kept as a managed one no principal wrote.
    store.begin_raycast_move("a", &"e".repeat(64)).unwrap();
    assert_eq!(
        store.raycast_moves().unwrap()[0].revision.as_deref(),
        Some("e".repeat(64).as_str())
    );
    store
        .settle_raycast_move("a", MoveOutcome::Written, Some(&written("a")), NOW_MS)
        .unwrap();
    store
        .settle_raycast_move("b", MoveOutcome::Listed, None, NOW_MS)
        .unwrap();
    store
        .settle_raycast_move(
            "c",
            MoveOutcome::NotWritten(MoveReason::Unavailable),
            None,
            NOW_MS,
        )
        .unwrap();
    let revisions = store.revisions("a").unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(
        (revisions[0].origin, revisions[0].written_by.as_deref()),
        (RevisionOrigin::Managed, None)
    );

    // A settled row stays as it was, and a revision belongs only to a written row.
    store
        .settle_raycast_move(
            "a",
            MoveOutcome::NotWritten(MoveReason::Missing),
            None,
            NOW_MS + 1,
        )
        .unwrap();
    for (command, outcome, revision) in [
        ("b", MoveOutcome::Listed, Some(written("b"))),
        ("b", MoveOutcome::Written, None),
        ("b", MoveOutcome::Written, Some(written("a"))),
    ] {
        assert!(
            store
                .settle_raycast_move(command, outcome, revision.as_ref(), NOW_MS)
                .is_err(),
            "{command} {outcome:?}"
        );
    }
    let rows = store.raycast_moves().unwrap();
    let outcomes: Vec<(String, Option<MoveOutcome>, Option<i64>)> = rows
        .iter()
        .map(|row| (row.command_id.clone(), row.outcome, row.settled_at))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("a".to_owned(), Some(MoveOutcome::Written), Some(NOW_MS)),
            ("b".to_owned(), Some(MoveOutcome::Listed), Some(NOW_MS)),
            (
                "c".to_owned(),
                Some(MoveOutcome::NotWritten(MoveReason::Unavailable)),
                Some(NOW_MS)
            ),
        ]
    );
}

/// The move's `file_move` record is appended like any record and verifies after a reopen; a
/// Raycast move names no schedule, and a schedule move names its schedules and written digest,
/// each between 1 and 16 distinct, which parsing enforces as the schema does.
#[test]
fn a_file_move_record_verifies_and_parses_only_in_its_shape() {
    let (temp, mut store) = world();
    let raycast = json!({
        "kind": "file_move",
        "command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
        "generation": 1,
        "executable_digest": "a".repeat(64),
        "full_file_revision": "b".repeat(64),
        "moved": "raycast",
    });
    let payload: Payload = serde_json::from_value(raycast.clone()).unwrap();
    assert_eq!(serde_json::to_value(&payload).unwrap(), raycast);
    store.append(payload.clone(), NOW_MS).unwrap();
    drop(store);
    let store = Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
    assert!(store.integrity().lockdown().is_none());
    assert_eq!(store.records().unwrap().last().unwrap().payload, payload);

    let schedule = |members: Value| {
        let mut value = raycast.clone();
        value["moved"] = json!("schedule");
        for (key, member) in members.as_object().unwrap() {
            value[key] = member.clone();
        }
        serde_json::from_value::<Payload>(value)
    };
    let digest = json!("c".repeat(64));
    let id = |n: u32| json!(format!("sch_01j8x3n1b3c5d7e9f1g3h5j7m{n}"));
    assert!(
        schedule(json!({"schedule_ids": [id(1)], "written_executable_digest": digest})).is_ok()
    );
    for members in [
        json!({}),
        json!({"schedule_ids": [id(1)]}),
        json!({"written_executable_digest": digest}),
        json!({"schedule_ids": [], "written_executable_digest": digest}),
        json!({"schedule_ids": [id(1), id(1)], "written_executable_digest": digest}),
    ] {
        assert!(schedule(members.clone()).is_err(), "{members}");
    }
    let mut named = raycast;
    named["schedule_ids"] = json!([id(1)]);
    assert!(serde_json::from_value::<Payload>(named).is_err());
}
