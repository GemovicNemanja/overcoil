//! The one-time move of the schedules into the command files, as the store keeps it
//! (`spec/scheduling/schedules.md`, moving existing schedules into the files;
//! `spec/storage/transactions.md`, schedule move): how a deciding read carries an admission over
//! through a signed `file_move` record and nothing else, and how a move's row settles once.
//!
//! Every keychain here is the in-memory `MemoryKeyStore`; no test reaches a real keychain.

use crate::support;

use overcoil_fixtures::Manifest;
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::{ChainRecord, Integrity, StoreError};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FileMove, FlowAdmission, Moved, Payload, UnattendedVerdict,
};
use overcoil_store::schedule_moves::{
    ScheduleMoveOutcome, ScheduleMoveReason, ScheduleMoveSettlement, carry_moves,
};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const ADMITTED: &str = "2222222222222222222222222222222222222222222222222222222222222222";
    pub const WRITTEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    /// The chain fixture's first admission: command `3f2a1c44-…`, generation 1, executable
    /// digest [`ADMITTED`].
    pub fn admission() -> Admission {
        let manifest = Manifest::load("policy", "chain").unwrap();
        manifest.document["chains"]["signed"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .find_map(|record| {
                serde_json::from_value::<Payload>(record["payload"].clone())
                    .ok()
                    .and_then(|payload| match payload {
                        Payload::Admission(admission) => Some(admission),
                        _ => None,
                    })
            })
            .unwrap()
    }

    pub fn moved(command_id: &str, generation: u64, kind: Moved) -> FileMove {
        let schedule = kind == Moved::Schedule;
        FileMove {
            command_id: command_id.to_owned(),
            executable_digest: ADMITTED.to_owned(),
            full_file_revision: "b".repeat(64),
            generation,
            moved: kind,
            schedule_ids: schedule.then(|| vec!["sch_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned()]),
            written_executable_digest: schedule.then(|| WRITTEN.to_owned()),
        }
    }

    pub fn record(seq: u64, payload: Payload) -> ChainRecord {
        ChainRecord {
            chain_id: 1,
            seq,
            recorded_at: "2026-03-02T09:00:00Z".to_owned(),
            payload,
        }
    }

    pub fn digest_of(records: &[ChainRecord], seq: u64) -> String {
        match &records[usize::try_from(seq - 1).unwrap()].payload {
            Payload::Admission(admission) => admission.executable_digest.clone(),
            _ => panic!("record {seq} isn't an admission"),
        }
    }

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    /// A schedule stored apart from its file, with no position.
    pub fn stored_apart(temp: &TempSupport, schedule_id: &str, command_id: &str, state: &str) {
        temp.raw()
            .execute(
                "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                    pause_reason, proposed_by, active_from_at, cursor_due_at, created_at,
                    updated_at)
                 VALUES (?1, ?2, 1, ?3, ?4, NULL, NULL, 0, 0, 0, 0)",
                rusqlite::params![
                    schedule_id,
                    command_id,
                    r#"{"overcoil_schedule":1,"timing":{"kind":"daily","times":["09:00"],"time_zone":"Europe/Belgrade"},"inputs":{}}"#,
                    state
                ],
            )
            .unwrap();
    }

    pub fn pending(temp: &TempSupport, command_id: &str) {
        temp.raw()
            .execute(
                "INSERT INTO schedule_moves (command_id, state) VALUES (?1, 'pending')",
                [command_id],
            )
            .unwrap();
    }
}

use helpers::*;

/// A schedule move carries over exactly the admission it names, by command, generation and
/// executable digest, and a flow's pin of that child at that generation and digest. Another
/// generation, another command, a Raycast move and records with no move are read as they are.
#[test]
fn a_schedule_move_carries_over_only_the_admission_it_names() {
    let base = admission();
    let command = base.command_id.clone();
    let mut later = base.clone();
    later.generation = 2;
    let mut other = base.clone();
    other.command_id = "7c8d9e10-1a2b-4c3d-9e4f-5a6b7c8d9e0f".to_owned();
    let mut flow = base.clone();
    flow.command_id = "0d0e0a0d-0000-4000-8000-000000000000".to_owned();
    flow.profiles = Vec::new();
    flow.secret_grants = Vec::new();
    flow.flow = Some(Box::new(FlowAdmission {
        children: vec![
            ChildPin {
                command_id: command.clone(),
                executable_digest: ADMITTED.to_owned(),
                generation: 1,
            },
            ChildPin {
                command_id: command.clone(),
                executable_digest: ADMITTED.to_owned(),
                generation: 2,
            },
        ],
        effective_risk: overcoil_format::Risk::Low,
        step_grants: Vec::new(),
        unattended: UnattendedVerdict {
            eligible: true,
            reasons: Vec::new(),
        },
    }));
    let unmoved = vec![
        record(1, Payload::Admission(base.clone())),
        record(2, Payload::Admission(later.clone())),
        record(3, Payload::Admission(other.clone())),
        record(4, Payload::Admission(flow.clone())),
        record(5, Payload::FileMove(moved(&command, 1, Moved::Raycast))),
    ];
    let mut read = unmoved.clone();
    carry_moves(&mut read);
    assert_eq!(read, unmoved, "a Raycast move changes no digest");

    let mut read = unmoved.clone();
    read.push(record(
        6,
        Payload::FileMove(moved(&command, 1, Moved::Schedule)),
    ));
    carry_moves(&mut read);
    assert_eq!(digest_of(&read, 1), WRITTEN);
    assert_eq!(digest_of(&read, 2), ADMITTED, "another generation");
    assert_eq!(digest_of(&read, 3), ADMITTED, "another command");
    let Payload::Admission(read_flow) = &read[3].payload else {
        panic!("record 4 is the flow's admission");
    };
    let pins: Vec<&str> = read_flow
        .flow
        .as_ref()
        .unwrap()
        .children
        .iter()
        .map(|pin| pin.executable_digest.as_str())
        .collect();
    assert_eq!(pins, [WRITTEN, ADMITTED]);
    assert_eq!(
        read_flow.executable_digest, ADMITTED,
        "the flow's own digest"
    );
}

/// The store's deciding reads, the chain verified in a transaction and the records the runtime
/// reads, carry the admission over through the signed record; the records as stored, which a
/// person reads, keep the admission's own bytes, and the chain still verifies on reopening.
/// Without the record, nothing is carried over.
#[test]
fn the_deciding_reads_carry_a_move_over_and_the_stored_records_do_not() {
    let temp = TempSupport::new("moves-reads");
    let base = admission();
    let command = base.command_id.clone();
    let mut store = open(&temp);
    store.append(Payload::Admission(base), NOW_MS).unwrap();
    let digest = |records: Vec<ChainRecord>| digest_of(&records, 1);
    assert_eq!(digest(store.records().unwrap()), ADMITTED);
    store
        .append(
            Payload::FileMove(moved(&command, 1, Moved::Schedule)),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(digest(store.records().unwrap()), WRITTEN);
    assert_eq!(digest(store.records_as_stored().unwrap()), ADMITTED);
    let current = store.current_admission(&command).unwrap().unwrap();
    assert_eq!(digest(vec![current]), WRITTEN);
    // A record of a later generation's move isn't this admission's.
    drop(store);
    let mut store = open(&temp);
    assert_eq!(store.verify().unwrap(), Integrity::Verified);
    assert_eq!(digest(store.records().unwrap()), WRITTEN);
}

/// A `file_move` parses only in the shape its kind takes: a schedule move names its schedules
/// and written digest, and a Raycast move neither, as the record schema says.
#[test]
fn a_file_move_takes_the_members_of_its_kind() {
    let command = admission().command_id;
    for (moved, parses) in [
        (moved(&command, 1, Moved::Schedule), true),
        (moved(&command, 1, Moved::Raycast), true),
        (
            FileMove {
                written_executable_digest: None,
                ..moved(&command, 1, Moved::Schedule)
            },
            false,
        ),
        (
            FileMove {
                schedule_ids: Some(Vec::new()),
                ..moved(&command, 1, Moved::Schedule)
            },
            false,
        ),
        (
            FileMove {
                written_executable_digest: Some(WRITTEN.to_owned()),
                ..moved(&command, 1, Moved::Raycast)
            },
            false,
        ),
    ] {
        let value = serde_json::to_value(Payload::FileMove(moved.clone())).unwrap();
        assert_eq!(
            serde_json::from_value::<Payload>(value).is_ok(),
            parses,
            "{moved:?}"
        );
    }
}

/// Settling a move gives each written schedule its entry's position, keeps the written revision
/// as a managed one with no principal, removes every schedule left and names it, and happens
/// once. A settlement that doesn't hold together, or names a schedule that isn't stored apart,
/// writes nothing.
#[test]
fn a_move_settles_once_placing_what_it_wrote_and_removing_the_rest() {
    let temp = TempSupport::new("moves-settle");
    let command = admission().command_id;
    let other = "7c8d9e10-1a2b-4c3d-9e4f-5a6b7c8d9e0f";
    let mut store = open(&temp);
    for (id, state) in [
        ("sch_a", "enabled"),
        ("sch_b", "paused"),
        ("sch_c", "proposed"),
    ] {
        stored_apart(&temp, id, &command, state);
    }
    stored_apart(&temp, "sch_d", other, "enabled");
    pending(&temp, &command);
    pending(&temp, other);
    let revision = NewRevision {
        command_id: command.clone(),
        full_file_revision: "c".repeat(64),
        origin: RevisionOrigin::Managed,
        written_by: None,
        first_observed_at: NOW_MS,
        source: b"---\n".to_vec(),
    };
    let written = ScheduleMoveSettlement {
        outcome: ScheduleMoveOutcome::Written,
        moved: vec!["sch_b".to_owned(), "sch_a".to_owned()],
        left: vec!["sch_c".to_owned()],
        written: Some(revision.clone()),
    };
    // Settlements that don't hold together are refused before anything is written.
    for refused in [
        ScheduleMoveSettlement {
            written: None,
            ..written.clone()
        },
        ScheduleMoveSettlement {
            moved: Vec::new(),
            ..written.clone()
        },
        ScheduleMoveSettlement {
            written: Some(NewRevision {
                written_by: Some("prn_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned()),
                ..revision.clone()
            }),
            ..written.clone()
        },
        ScheduleMoveSettlement {
            outcome: ScheduleMoveOutcome::NotWritten(ScheduleMoveReason::Missing),
            ..written.clone()
        },
    ] {
        assert!(matches!(
            store.settle_schedule_move(&command, &refused, NOW_MS),
            Err(StoreError::Invalid { .. })
        ));
    }
    // A schedule of another command can't be moved or left by this one.
    let foreign = ScheduleMoveSettlement {
        left: vec!["sch_d".to_owned()],
        ..written.clone()
    };
    assert!(matches!(
        store.settle_schedule_move(&command, &foreign, NOW_MS),
        Err(StoreError::ScheduleChanged { .. })
    ));
    assert!(
        store
            .schedule_moves()
            .unwrap()
            .iter()
            .all(|row| row.outcome.is_none())
    );

    store
        .settle_schedule_move(&command, &written, NOW_MS + 1)
        .unwrap();
    let rows = store.schedules().unwrap();
    let row = |id: &str| rows.iter().find(|row| row.schedule_id == id).unwrap();
    assert_eq!(
        (row("sch_b").position, row("sch_b").state.as_str()),
        (Some(0), "paused")
    );
    assert_eq!(
        (row("sch_a").position, row("sch_a").state.as_str()),
        (Some(1), "enabled")
    );
    assert_eq!(
        (row("sch_c").position, row("sch_c").state.as_str()),
        (None, "removed")
    );
    assert_eq!(row("sch_a").revision, 1);
    let kept = store.revisions(&command).unwrap();
    assert!(
        kept.iter().any(
            |kept| kept.full_file_revision == revision.full_file_revision
                && kept.origin == RevisionOrigin::Managed
                && kept.written_by.is_none()
        ),
        "{kept:?}"
    );
    let left: Vec<String> = store
        .schedules_left_by_move()
        .unwrap()
        .into_iter()
        .map(|row| row.schedule_id)
        .collect();
    assert_eq!(left, ["sch_c"]);

    // Settling again changes nothing: the move happens once.
    let again = ScheduleMoveSettlement {
        outcome: ScheduleMoveOutcome::NotWritten(ScheduleMoveReason::Missing),
        moved: Vec::new(),
        left: vec!["sch_a".to_owned()],
        written: None,
    };
    store
        .settle_schedule_move(&command, &again, NOW_MS + 2)
        .unwrap();
    let settled = store.schedule_moves().unwrap();
    let mine = settled
        .iter()
        .find(|row| row.command_id == command)
        .unwrap();
    assert_eq!(mine.outcome, Some(ScheduleMoveOutcome::Written));
    assert_eq!(mine.settled_at, Some(NOW_MS + 1));
    assert_eq!(store.schedule("sch_a").unwrap().unwrap().state, "enabled");

    // A command whose file couldn't be written loses every schedule stored apart.
    let not_written = ScheduleMoveSettlement {
        outcome: ScheduleMoveOutcome::NotWritten(ScheduleMoveReason::Refused),
        moved: Vec::new(),
        left: vec!["sch_d".to_owned()],
        written: None,
    };
    store
        .settle_schedule_move(other, &not_written, NOW_MS + 3)
        .unwrap();
    assert_eq!(store.schedule("sch_d").unwrap().unwrap().state, "removed");
    let settled = store.schedule_moves().unwrap();
    let theirs = settled.iter().find(|row| row.command_id == other).unwrap();
    assert_eq!(
        theirs.outcome,
        Some(ScheduleMoveOutcome::NotWritten(ScheduleMoveReason::Refused))
    );
}
