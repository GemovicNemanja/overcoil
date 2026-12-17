//! The reads `history.list` is built from, through a real store: which rows each selects for a
//! principal, a command and an instant range, and in what order. Verifications, schedules and
//! occurrences are written as rows here, because no transaction of this crate writes them.

use crate::support;

use overcoil_protocol::ops::{ClientKind, SubjectKind};
use overcoil_store::crypto::sha256_hex;
use overcoil_store::history::{HistoryFilter, HistoryKey, HistoryPage, entry_id};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::runs::{NewRun, PrincipalRow, Request, RequestDecision, RunsOf, never};
use rusqlite::params;
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const OWNER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const OTHER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7ka";
    pub const REPORT: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const SYNC: &str = "5c4b3d2e-1f0a-4b9c-8d7e-6f5a4b3c2d1e";

    pub fn principal(id: &str, name: &str) -> PrincipalRow {
        PrincipalRow {
            principal_id: id.to_owned(),
            name: name.to_owned(),
            kind: ClientKind::Cli,
            display_name: name.to_owned(),
            client_version: "test".to_owned(),
            claimed_info_json: "{}".to_owned(),
            key: [7; 32],
            created_at: NOW_MS,
        }
    }

    /// A run of `command` requested by `principal` at `at`, queued.
    pub fn run(store: &mut Store, run_id: &str, principal: &str, command: &str, at: i64) {
        store
            .request_run(
                &Request {
                    principal_id: principal.to_owned(),
                    request_id: run_id.to_owned(),
                    op: "run.request".to_owned(),
                    params_digest: "0".repeat(64),
                    submitted_at: at,
                },
                &NewRun {
                    run_id: run_id.to_owned(),
                    command_id: command.to_owned(),
                    root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                    path: "report.md".to_owned(),
                    name: "report".to_owned(),
                    title: None,
                    principal_id: principal.to_owned(),
                    request_id: run_id.to_owned(),
                    requested_at: at,
                    full_file_revision: "1".repeat(64),
                    executable_digest: "2".repeat(64),
                    schema_digest: "3".repeat(64),
                    inputs_json: "{}".to_owned(),
                    flow: false,
                },
                |_| RequestDecision::Queued,
                &mut never,
            )
            .unwrap();
    }

    /// A store holding two principals' runs, revisions and verifications, a scheduled run, and
    /// two schedules' occurrences and a skipped group.
    pub fn world() -> (TempSupport, Store) {
        let temp = TempSupport::new("history");
        let mut store =
            Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        store.ensure_principal(&principal(OWNER, "owner")).unwrap();
        store.ensure_principal(&principal(OTHER, "other")).unwrap();
        run(&mut store, "run_a", OWNER, REPORT, NOW_MS);
        run(&mut store, "run_b", OTHER, REPORT, NOW_MS + 10);
        run(&mut store, "run_c", OWNER, SYNC, NOW_MS + 20);
        run(&mut store, "run_d", OWNER, REPORT, NOW_MS + 20);
        let raw = temp.raw();
        for (command, revision, origin, writer, at) in [
            (REPORT, "r1", "managed", Some(OWNER), NOW_MS),
            (REPORT, "r2", "external", None, NOW_MS + 5),
            (REPORT, "r3", "managed", Some(OTHER), NOW_MS + 6),
            (SYNC, "s1", "adoption", Some(OWNER), NOW_MS + 7),
        ] {
            raw.execute(
                "INSERT INTO command_revisions (command_id, full_file_revision, origin, written_by,
                    first_observed_at, source_bytes, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, 1, x'0a')",
                params![command, revision, origin, writer, at],
            )
            .unwrap();
        }
        for (id, principal, state, at) in [
            ("ver_a", OWNER, "in_progress", NOW_MS + 3),
            ("ver_b", OTHER, "in_progress", NOW_MS + 4),
        ] {
            raw.execute(
                "INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                    state, started_at, full_file_revision, executable_digest, examples_revision)
                 VALUES (?1, ?2, ?3, ?1, ?4, ?5, 'r1', 'd1', 'e1')",
                params![id, REPORT, principal, state, at],
            )
            .unwrap();
        }
        for (schedule, command) in [("sch_report", REPORT), ("sch_sync", SYNC)] {
            raw.execute(
                "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                    active_from_at, cursor_due_at, created_at, updated_at)
                 VALUES (?1, ?2, 1, '{}', 'enabled', ?3, ?3, ?3, ?3)",
                params![schedule, command, NOW_MS],
            )
            .unwrap();
        }
        raw.execute(
            "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                schedule_id, state, requested_at, full_file_revision, executable_digest,
                schema_digest, inputs_json, last_output_seq)
             VALUES ('run_e', ?1, 'root_01j8x2z0a2b4c6d8e0f2g4h6j8', 'report.md', 'report',
                'schedule', 'sch_report', 'queued', ?2, 'r1', 'd1', 's1', '{}', 0)",
            params![REPORT, NOW_MS + 5],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES ('sch_report', 1, ?1, 'blocked', 'queue_full', NULL, ?1)",
            [NOW_MS + 30],
        )
        .unwrap();
        raw.execute(
            "INSERT INTO skipped_occurrences (schedule_id, revision, first_due_at, last_due_at,
                count, reason, cause, recorded_at)
             VALUES ('sch_sync', 1, ?1, ?2, 3, 'missed', NULL, ?2)",
            params![NOW_MS + 40, NOW_MS + 60],
        )
        .unwrap();
        (temp, store)
    }

    /// Every row a read selects.
    pub fn whole() -> HistoryPage {
        HistoryPage {
            after: None,
            limit: usize::MAX,
        }
    }

    pub fn filter(command: Option<&str>, since: Option<i64>, until: Option<i64>) -> HistoryFilter {
        HistoryFilter {
            command_id: command.map(str::to_owned),
            since,
            until,
            visible: None,
        }
    }
}

use helpers::*;

#[test]
fn runs_are_selected_by_principal_command_and_instant_newest_first() {
    let (_temp, store) = world();
    let ids = |of: RunsOf<'_>, filter: &HistoryFilter| -> Vec<String> {
        store
            .history_runs(of, filter, &whole())
            .unwrap()
            .into_iter()
            .map(|row| row.run_id)
            .collect()
    };
    let all = filter(None, None, None);
    assert!(
        entry_id(SubjectKind::Run, &["run_d"]) < entry_id(SubjectKind::Run, &["run_c"]),
        "run_d's entry ID sorts first of the two requested together"
    );
    assert_eq!(
        ids(RunsOf::All, &all),
        ["run_d", "run_c", "run_b", "run_e", "run_a"],
        "newest request first, then by entry ID"
    );
    assert_eq!(
        ids(RunsOf::Principal(OWNER), &all),
        ["run_d", "run_c", "run_a"]
    );
    assert_eq!(
        ids(RunsOf::PrincipalAndScheduled(OWNER), &all),
        ["run_d", "run_c", "run_e", "run_a"],
        "the scheduled run besides the principal's own, and not another principal's"
    );
    assert_eq!(
        ids(RunsOf::Principal(OWNER), &filter(Some(REPORT), None, None)),
        ["run_d", "run_a"]
    );
    assert_eq!(
        ids(
            RunsOf::All,
            &filter(None, Some(NOW_MS + 10), Some(NOW_MS + 20))
        ),
        ["run_b"],
        "since is included and until is not"
    );
    let last = |of: RunsOf<'_>| store.last_run(REPORT, of).unwrap().map(|row| row.run_id);
    assert_eq!(last(RunsOf::All).as_deref(), Some("run_d"));
    assert_eq!(last(RunsOf::Principal(OTHER)).as_deref(), Some("run_b"));
    assert_eq!(
        last(RunsOf::PrincipalAndScheduled(OTHER)).as_deref(),
        Some("run_b")
    );
    assert_eq!(
        last(RunsOf::PrincipalAndScheduled(
            "prn_01j8x3n1b3c5d7e9f1g3h5j7kb"
        ))
        .as_deref(),
        Some("run_e"),
        "a principal with no run of the command reads its latest scheduled one"
    );
    let row = &store.history_runs(RunsOf::All, &all, &whole()).unwrap()[0];
    assert_eq!(row.requested_by, "principal");
    assert_eq!(row.schedule_id, None);
    assert_eq!(row.verification_id, None);
}

#[test]
fn written_revisions_are_the_principals_managed_and_adopted_ones() {
    let (_temp, store) = world();
    let revisions = store
        .written_revisions(OWNER, &filter(None, None, None), &whole())
        .unwrap();
    let found: Vec<(&str, &str)> = revisions
        .iter()
        .map(|revision| {
            (
                revision.full_file_revision.as_str(),
                revision.origin.as_str(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [("s1", "adoption"), ("r1", "managed")],
        "no external revision and no other principal's"
    );
    assert!(
        store
            .written_revisions(
                OWNER,
                &filter(Some(REPORT), Some(NOW_MS + 1), None),
                &whole()
            )
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .written_revisions(OTHER, &filter(None, None, None), &whole())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn verifications_are_the_principals_own() {
    let (_temp, store) = world();
    let rows = store
        .history_verifications(OWNER, &filter(None, None, None), &whole())
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].verification_id, "ver_a");
    assert_eq!(rows[0].started_at, NOW_MS + 3);
    assert!(
        store
            .history_verifications(OWNER, &filter(Some(SYNC), None, None), &whole())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn occurrences_and_skipped_groups_read_as_one_list() {
    let (_temp, store) = world();
    let rows = store
        .history_occurrences(&filter(None, None, None), &whole())
        .unwrap();
    let found: Vec<(&str, &str, i64, Option<i64>, i64)> = rows
        .iter()
        .map(|row| {
            (
                row.schedule_id.as_str(),
                row.outcome.as_str(),
                row.due_at,
                row.through_at,
                row.count,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("sch_sync", "skipped", NOW_MS + 40, Some(NOW_MS + 60), 3),
            ("sch_report", "blocked", NOW_MS + 30, None, 1),
        ]
    );
    assert_eq!(rows[1].reason.as_deref(), Some("queue_full"));
    assert_eq!(rows[1].command_id, REPORT);
    let report = store
        .history_occurrences(&filter(Some(REPORT), None, None), &whole())
        .unwrap();
    assert_eq!(report.len(), 1);
    assert!(
        store
            .history_occurrences(
                &filter(None, Some(NOW_MS + 41), Some(NOW_MS + 100)),
                &whole()
            )
            .unwrap()
            .is_empty(),
        "a group is selected by its first due instant"
    );
}

/// An entry ID is `h_` and the first 32 hexadecimal digits of the SHA-256 of the kind and the
/// parts of the record's identity, each after a NUL, so the IDs clients already hold stay theirs.
#[test]
fn an_entry_id_digests_the_kind_and_the_identity() {
    assert_eq!(
        entry_id(SubjectKind::ScheduleOccurrence, &["sch_report", "1", "30"]),
        format!(
            "h_{}",
            &sha256_hex(b"schedule_occurrence\0sch_report\x001\x0030")[..32]
        )
    );
}

/// Each read pages after a place, newest first and then by entry ID: the rows after an entry
/// requested at the same instant are those whose entry ID sorts after it, the store computes the
/// entry ID as `entry_id` does, and a page reads no more rows than its limit.
#[test]
fn each_read_pages_after_the_entry_a_page_ended_with() {
    let (_temp, mut store) = world();
    // Three more runs requested together with run_c and run_d, so ties cross page boundaries.
    for id in ["run_f", "run_g", "run_h"] {
        run(&mut store, id, OWNER, SYNC, NOW_MS + 20);
    }
    let all = filter(None, None, None);
    let whole_list: Vec<String> = store
        .history_runs(RunsOf::All, &all, &whole())
        .unwrap()
        .into_iter()
        .map(|row| row.run_id)
        .collect();
    assert_eq!(whole_list.len(), 8);
    let key = |run_id: &str, at: i64| HistoryKey {
        at,
        entry_id: entry_id(SubjectKind::Run, &[run_id]),
    };
    let mut keys: Vec<HistoryKey> = store
        .history_runs(RunsOf::All, &all, &whole())
        .unwrap()
        .iter()
        .map(|row| key(&row.run_id, row.requested_at))
        .collect();
    let in_order = keys.clone();
    keys.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.entry_id.cmp(&b.entry_id)));
    assert_eq!(keys, in_order, "newest first, then by entry ID");

    for limit in 1..=3 {
        let mut paged = Vec::new();
        let mut after = None;
        loop {
            let rows = store
                .history_runs(
                    RunsOf::All,
                    &all,
                    &HistoryPage {
                        after: after.clone(),
                        limit,
                    },
                )
                .unwrap();
            assert!(rows.len() <= limit, "a page reads at most its limit");
            let Some(last) = rows.last() else {
                break;
            };
            after = Some(key(&last.run_id, last.requested_at));
            paged.extend(rows.into_iter().map(|row| row.run_id));
        }
        assert_eq!(paged, whole_list, "pages of {limit} list every run once");
    }

    // The place and the filter together: after the first run of the tie, within `since`.
    let first = &whole_list[0];
    let rest: Vec<String> = store
        .history_runs(
            RunsOf::Principal(OWNER),
            &filter(None, Some(NOW_MS + 20), None),
            &HistoryPage {
                after: Some(key(first, NOW_MS + 20)),
                limit: 10,
            },
        )
        .unwrap()
        .into_iter()
        .map(|row| row.run_id)
        .collect();
    assert_eq!(
        rest,
        whole_list[1..5],
        "the rest of the tie, and nothing before since"
    );

    // Revisions, verifications and occurrences resume the same way.
    let revisions = store
        .written_revisions(
            OWNER,
            &all,
            &HistoryPage {
                after: Some(HistoryKey {
                    at: NOW_MS + 7,
                    entry_id: entry_id(SubjectKind::Proposal, &[SYNC, "s1"]),
                }),
                limit: 1,
            },
        )
        .unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].full_file_revision, "r1");
    let verifications = store
        .history_verifications(
            OWNER,
            &all,
            &HistoryPage {
                after: Some(HistoryKey {
                    at: NOW_MS + 3,
                    entry_id: entry_id(SubjectKind::Verification, &["ver_a"]),
                }),
                limit: 1,
            },
        )
        .unwrap();
    assert!(verifications.is_empty());
    let occurrence_key = |schedule: &str, due_at: i64| HistoryKey {
        at: due_at,
        entry_id: entry_id(
            SubjectKind::ScheduleOccurrence,
            &[schedule, "1", &due_at.to_string()],
        ),
    };
    let first_page = store
        .history_occurrences(
            &all,
            &HistoryPage {
                after: None,
                limit: 1,
            },
        )
        .unwrap();
    assert_eq!(first_page.len(), 1);
    assert_eq!(first_page[0].outcome, "skipped");
    let second_page = store
        .history_occurrences(
            &all,
            &HistoryPage {
                after: Some(occurrence_key("sch_sync", NOW_MS + 40)),
                limit: 5,
            },
        )
        .unwrap();
    assert_eq!(second_page.len(), 1);
    assert_eq!(second_page[0].outcome, "blocked");
    assert!(
        store
            .history_occurrences(
                &all,
                &HistoryPage {
                    after: Some(occurrence_key("sch_report", NOW_MS + 30)),
                    limit: 5,
                },
            )
            .unwrap()
            .is_empty()
    );
}
