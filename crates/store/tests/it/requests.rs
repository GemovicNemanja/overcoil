//! The `client requests` transactions through a real store (`spec/storage/transactions.md`): a
//! request created once per decision, the bound of 8 pending per principal, expiry at the edge of
//! the 7 days, a decline with its note, a decision that answers a request in its own
//! transaction and none that answers it twice or late, and a revocation that declines a
//! principal's pending requests as it appends.

use crate::support;

use overcoil_protocol::ops::{ClientKind, ClientRequestKind, ClientRequestState};
use overcoil_store::chain::StoreError;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, Revocation, RevocationSubject, RootRegistration};
use overcoil_store::requests::{
    CreateOutcome, MAX_PENDING_REQUESTS, REQUEST_LIFETIME_MS, RequestRow,
};
use overcoil_store::runs::PrincipalRow;
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const OTHER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7ka";

    pub fn open(temp: &TempSupport) -> Store {
        let mut store =
            Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap();
        for principal_id in [PRINCIPAL, OTHER] {
            store
                .ensure_principal(&PrincipalRow {
                    principal_id: principal_id.to_owned(),
                    name: format!("agent-{}", &principal_id[principal_id.len() - 1..]),
                    kind: ClientKind::Mcp,
                    display_name: "Agent".to_owned(),
                    client_version: "0.1.0".to_owned(),
                    claimed_info_json: "{}".to_owned(),
                    key: [7u8; 32],
                    created_at: NOW_MS,
                })
                .unwrap();
        }
        store
    }

    pub fn request(n: usize, principal_id: &str, decision: &str, at: i64) -> RequestRow {
        let last = "0123456789abcdefghjkmnpqrstvwxyz".as_bytes()[n] as char;
        RequestRow {
            request_id: format!("req_01j8x3n1b3c5d7e9f1g3h5j7k{last}"),
            principal_id: principal_id.to_owned(),
            kind: ClientRequestKind::StateReset,
            decision_json: decision.to_owned(),
            state: ClientRequestState::Pending,
            created_at: at,
            expires_at: at + REQUEST_LIFETIME_MS,
            ended_at: None,
            note: None,
            failures_json: None,
        }
    }

    pub fn decision(n: usize) -> String {
        format!("{{\"command_id\":\"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c{n:02}\"}}")
    }

    pub fn state(store: &Store, request_id: &str) -> ClientRequestState {
        store.client_request(request_id).unwrap().unwrap().state
    }

    pub fn root() -> Payload {
        Payload::RootRegistration(RootRegistration {
            name: "work".to_owned(),
            path: "/tmp/work".to_owned(),
            root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        })
    }
}

use helpers::*;

#[test]
fn one_request_per_decision_and_at_most_eight_pending() {
    assert_eq!(MAX_PENDING_REQUESTS, 8);
    assert_eq!(REQUEST_LIFETIME_MS, 604_800_000);
    let temp = TempSupport::new("requests-bound");
    let mut store = open(&temp);
    let first = request(0, PRINCIPAL, &decision(0), NOW_MS);
    assert!(matches!(
        store.create_request(&first, NOW_MS).unwrap(),
        CreateOutcome::Created(row) if row.request_id == first.request_id
    ));
    // The same kind and decision answers with the pending request, writing nothing.
    let again = request(1, PRINCIPAL, &decision(0), NOW_MS + 1);
    assert!(matches!(
        store.create_request(&again, NOW_MS + 1).unwrap(),
        CreateOutcome::Existing(row) if row.request_id == first.request_id
    ));
    assert!(store.client_request(&again.request_id).unwrap().is_none());
    for n in 2..=8 {
        let row = request(n, PRINCIPAL, &decision(n), NOW_MS + 2);
        assert!(matches!(
            store.create_request(&row, NOW_MS + 2).unwrap(),
            CreateOutcome::Created(_)
        ));
    }
    let ninth = request(9, PRINCIPAL, &decision(9), NOW_MS + 3);
    assert_eq!(
        store.create_request(&ninth, NOW_MS + 3).unwrap(),
        CreateOutcome::TooMany
    );
    assert!(store.client_request(&ninth.request_id).unwrap().is_none());
    // The bound is per principal.
    let other = request(10, OTHER, &decision(0), NOW_MS + 3);
    assert!(matches!(
        store.create_request(&other, NOW_MS + 3).unwrap(),
        CreateOutcome::Created(_)
    ));
    // A request that ends frees its place.
    assert!(
        store
            .decline_request(&first.request_id, Some("no"), NOW_MS + 4)
            .unwrap()
    );
    assert!(matches!(
        store.create_request(&ninth, NOW_MS + 5).unwrap(),
        CreateOutcome::Created(_)
    ));
    let pending = store.pending_requests(NOW_MS + 5).unwrap();
    assert_eq!(pending.len(), 9);
    assert!(
        pending
            .windows(2)
            .all(|pair| (pair[0].created_at, &pair[0].request_id)
                <= (pair[1].created_at, &pair[1].request_id))
    );
}

#[test]
fn a_request_expires_after_seven_days_and_is_then_never_answered() {
    let temp = TempSupport::new("requests-expire");
    let mut store = open(&temp);
    let row = request(0, PRINCIPAL, &decision(0), NOW_MS);
    store.create_request(&row, NOW_MS).unwrap();
    let edge = NOW_MS + REQUEST_LIFETIME_MS;
    assert_eq!(store.pending_requests(edge).unwrap().len(), 1);
    assert!(store.pending_requests(edge + 1).unwrap().is_empty());
    assert_eq!(store.settle_expired_requests(edge).unwrap(), 0);
    assert_eq!(store.settle_expired_requests(edge + 1).unwrap(), 1);
    let expired = store.client_request(&row.request_id).unwrap().unwrap();
    assert_eq!(expired.state, ClientRequestState::Expired);
    assert_eq!(expired.ended_at, Some(edge));
    assert!(
        !store
            .decline_request(&row.request_id, None, edge + 2)
            .unwrap()
    );
    // A decision naming it appends nothing.
    let refused = store
        .append_answering(vec![root()], &[], Some(&row.request_id), None, edge + 2)
        .unwrap_err();
    assert!(matches!(refused, StoreError::RequestNotPending { .. }));
    assert!(store.records().unwrap().is_empty());
    // A request created past another's expiry settles it first, so it counts for nothing.
    let renewed = request(1, PRINCIPAL, &decision(0), edge + 3);
    assert!(matches!(
        store.create_request(&renewed, edge + 3).unwrap(),
        CreateOutcome::Created(_)
    ));
}

#[test]
fn a_decision_answers_a_request_once_in_its_own_transaction() {
    let temp = TempSupport::new("requests-answer");
    let mut store = open(&temp);
    let row = request(0, PRINCIPAL, &decision(0), NOW_MS);
    store.create_request(&row, NOW_MS).unwrap();
    let records = store
        .append_answering(vec![root()], &[], Some(&row.request_id), None, NOW_MS + 1)
        .unwrap();
    assert_eq!(records.len(), 1);
    let decided = store.client_request(&row.request_id).unwrap().unwrap();
    assert_eq!(decided.state, ClientRequestState::Decided);
    assert_eq!(decided.ended_at, Some(NOW_MS + 1));
    let twice = store
        .append_answering(vec![root()], &[], Some(&row.request_id), None, NOW_MS + 2)
        .unwrap_err();
    assert!(matches!(twice, StoreError::RequestNotPending { .. }));
    assert_eq!(
        store.records().unwrap().len(),
        1,
        "the refusal appended nothing"
    );

    // A declined request keeps the note, and is answered no more.
    let declined = request(1, PRINCIPAL, &decision(1), NOW_MS);
    store.create_request(&declined, NOW_MS).unwrap();
    assert!(
        store
            .decline_request(&declined.request_id, Some("Not this week."), NOW_MS + 3)
            .unwrap()
    );
    let read = store.client_request(&declined.request_id).unwrap().unwrap();
    assert_eq!(
        (read.state, read.note.as_deref(), read.ended_at),
        (
            ClientRequestState::Declined,
            Some("Not this week."),
            Some(NOW_MS + 3)
        )
    );
    assert!(
        !store
            .decline_request(&declined.request_id, None, NOW_MS + 4)
            .unwrap()
    );
}

#[test]
fn revoking_a_principal_declines_its_pending_requests() {
    let temp = TempSupport::new("requests-revoke");
    let mut store = open(&temp);
    let mine = request(0, PRINCIPAL, &decision(0), NOW_MS);
    let theirs = request(1, OTHER, &decision(0), NOW_MS);
    let answered = request(2, PRINCIPAL, &decision(2), NOW_MS);
    for row in [&mine, &theirs, &answered] {
        store.create_request(row, NOW_MS).unwrap();
    }
    store
        .append_answering(vec![root()], &[], Some(&answered.request_id), None, NOW_MS)
        .unwrap();
    store
        .append(
            Payload::Revocation(Revocation {
                capability: None,
                command_id: None,
                generation: None,
                output_folder_id: None,
                principal_id: Some(PRINCIPAL.to_owned()),
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: RevocationSubject::ClientEnrollment,
            }),
            NOW_MS + 1,
        )
        .unwrap();
    let read = store.client_request(&mine.request_id).unwrap().unwrap();
    assert_eq!(
        (read.state, read.note, read.ended_at),
        (ClientRequestState::Declined, None, Some(NOW_MS + 1))
    );
    assert_eq!(
        state(&store, &theirs.request_id),
        ClientRequestState::Pending
    );
    assert_eq!(
        state(&store, &answered.request_id),
        ClientRequestState::Decided
    );
}
