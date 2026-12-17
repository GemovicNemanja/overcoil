//! Repair packages through a real store: a package is recorded with its request's
//! deduplication row in one commit, shared with nobody; the same request replays it, and the
//! request ID used otherwise is a conflict that writes nothing.

use crate::support;

use overcoil_protocol::ops::ClientKind;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::repairs::{NewRepairPackage, RepairOutcome, ShareOutcome};
use overcoil_store::runs::{NewRun, PrincipalRow, Request, RequestDecision, never};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const OWNER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const COMMAND: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    pub fn world() -> (TempSupport, Store) {
        let temp = TempSupport::new("repairs");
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
        store
            .request_run(
                &request("run-1", "run.request"),
                &NewRun {
                    run_id: "run_a".to_owned(),
                    command_id: COMMAND.to_owned(),
                    root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                    path: "report.md".to_owned(),
                    name: "report".to_owned(),
                    title: None,
                    principal_id: OWNER.to_owned(),
                    request_id: "run-1".to_owned(),
                    requested_at: NOW_MS,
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
        (temp, store)
    }

    pub fn request(request_id: &str, op: &str) -> Request {
        Request {
            principal_id: OWNER.to_owned(),
            request_id: request_id.to_owned(),
            op: op.to_owned(),
            params_digest: "d".repeat(64),
            submitted_at: NOW_MS + 1,
        }
    }

    pub fn package(id: &str) -> NewRepairPackage {
        NewRepairPackage {
            repair_package_id: id.to_owned(),
            run_id: "run_a".to_owned(),
            command_id: COMMAND.to_owned(),
            full_file_revision: "1".repeat(64),
            created_at: NOW_MS + 1,
            package_json: "{\"overcoil_repair_package\":1}".to_owned(),
        }
    }
}

use helpers::*;

#[test]
fn a_package_is_recorded_with_its_request_and_replayed_by_it() {
    let (_temp, mut store) = world();
    assert_eq!(store.repair_package("rpk_a").unwrap(), None);
    let built = request("r-1", "repair.build");
    assert_eq!(
        store
            .record_repair_package(&built, &package("rpk_a"))
            .unwrap(),
        RepairOutcome::Created
    );
    let row = store.repair_package("rpk_a").unwrap().unwrap();
    assert_eq!(row.principal_id, OWNER);
    assert_eq!(row.run_id.as_deref(), Some("run_a"));
    assert!(row.shared_with.is_empty());
    assert_eq!(
        row.package_json.as_deref(),
        Some("{\"overcoil_repair_package\":1}")
    );

    // The same request replays the first package and records no second one.
    let RepairOutcome::Replayed(replayed) = store
        .record_repair_package(&built, &package("rpk_b"))
        .unwrap()
    else {
        panic!("a replay");
    };
    assert_eq!(*replayed, row);
    assert_eq!(store.repair_package("rpk_b").unwrap(), None);

    // Other parameters, or a request ID a run consumed, conflict and write nothing.
    let mut other = built.clone();
    other.params_digest = "e".repeat(64);
    assert_eq!(
        store
            .record_repair_package(&other, &package("rpk_c"))
            .unwrap(),
        RepairOutcome::Conflict {
            op: "repair.build".to_owned()
        }
    );
    assert_eq!(
        store
            .record_repair_package(&request("run-1", "repair.build"), &package("rpk_d"))
            .unwrap(),
        RepairOutcome::Conflict {
            op: "run.request".to_owned()
        }
    );
    assert_eq!(store.repair_package("rpk_c").unwrap(), None);
    assert_eq!(store.repair_package("rpk_d").unwrap(), None);
}

#[test]
fn sharing_adds_a_reader_once_and_refuses_a_package_that_is_gone() {
    let (temp, mut store) = world();
    store
        .record_repair_package(&request("r-1", "repair.build"), &package("rpk_a"))
        .unwrap();
    let (first, second) = ("prn_b", "prn_a");
    assert_eq!(
        store.share_repair_package("rpk_a", first).unwrap(),
        ShareOutcome::Shared(vec![first.to_owned()])
    );
    assert_eq!(
        store.share_repair_package("rpk_a", second).unwrap(),
        ShareOutcome::Shared(vec![second.to_owned(), first.to_owned()])
    );
    // Sharing again changes nothing.
    assert_eq!(
        store.share_repair_package("rpk_a", first).unwrap(),
        ShareOutcome::Shared(vec![second.to_owned(), first.to_owned()])
    );
    assert_eq!(
        store.repair_package("rpk_a").unwrap().unwrap().shared_with,
        [second, first]
    );
    assert_eq!(
        store.share_repair_package("rpk_none", first).unwrap(),
        ShareOutcome::NotFound
    );
    temp.raw()
        .execute(
            "UPDATE repair_packages SET package_json = NULL, package_expired_at = ?1
             WHERE repair_package_id = 'rpk_a'",
            [NOW_MS],
        )
        .unwrap();
    assert_eq!(
        store.share_repair_package("rpk_a", "prn_c").unwrap(),
        ShareOutcome::Expired
    );
    assert_eq!(
        store.repair_package("rpk_a").unwrap().unwrap().shared_with,
        [second, first]
    );
}
