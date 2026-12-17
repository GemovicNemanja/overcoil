//! The `enrollment` transactions through a real store: a request begun with its principal's row,
//! the limit and the name rules, expiry at the edge of the lifetime, a rejection, an approval
//! appended with its request settled in the same transaction, and recovery settling a request
//! nobody answered.

use crate::support;

use overcoil_protocol::ops::{Capability, ClientKind, EnrollmentProgress};
use overcoil_store::chain::StoreError;
use overcoil_store::enrollments::{
    BeginRefusal, ENROLLMENT_LIFETIME_MS, EnrollmentRow, MAX_PENDING_ENROLLMENTS,
};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{ClientEnrollment, Payload};
use overcoil_store::runs::PrincipalRow;
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    /// A principal ID and enrollment ID that differ only in their last character.
    pub fn ids(n: usize) -> (String, String) {
        let last = "0123456789abcdefghjkmnpqrstvwxyz".as_bytes()[n] as char;
        (
            format!("prn_01j8x3n1b3c5d7e9f1g3h5j7k{last}"),
            format!("enr_01j8x3n1b3c5d7e9f1g3h5j7k{last}"),
        )
    }

    pub fn request(n: usize, name: &str, begun_at: i64) -> (PrincipalRow, EnrollmentRow) {
        let (principal_id, enrollment_id) = ids(n);
        (
            PrincipalRow {
                principal_id: principal_id.clone(),
                name: name.to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Claude Code".to_owned(),
                client_version: "0.1.0".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [7u8; 32],
                created_at: begun_at,
            },
            EnrollmentRow {
                enrollment_id,
                principal_id,
                pairing_code: "K7F3-QX9M".to_owned(),
                proposed_json: "{}".to_owned(),
                state: EnrollmentProgress::AwaitingPerson,
                begun_at,
                expires_at: begun_at + ENROLLMENT_LIFETIME_MS,
                decided_at: None,
                note: None,
            },
        )
    }

    pub fn begin(
        store: &mut Store,
        n: usize,
        name: &str,
        enrolled: &[String],
        now: i64,
    ) -> Result<(), BeginRefusal> {
        let (principal, enrollment) = request(n, name, now);
        store
            .begin_enrollment(&principal, &enrollment, enrolled, now)
            .unwrap()
    }

    pub fn approval(n: usize, name: &str) -> Payload {
        let (principal_id, enrollment_id) = ids(n);
        Payload::ClientEnrollment(ClientEnrollment {
            capabilities: vec![Capability::CatalogueRead],
            client_kind: ClientKind::Mcp,
            enrollment_id,
            name: name.to_owned(),
            principal_id,
            writable_roots: Vec::new(),
        })
    }

    pub fn state(store: &Store, n: usize) -> EnrollmentProgress {
        store.enrollment(&ids(n).1).unwrap().unwrap().state
    }
}

use helpers::*;

#[test]
fn a_request_is_begun_with_its_principal_and_listed_until_it_expires() {
    let temp = TempSupport::new("enroll-begin");
    let mut store = open(&temp);
    begin(&mut store, 0, "claude-code", &[], NOW_MS).unwrap();
    let principal = store.principal(&ids(0).0).unwrap().unwrap();
    assert_eq!(principal.name, "claude-code");
    assert_eq!(principal.key, [7u8; 32]);
    let row = store.enrollment(&ids(0).1).unwrap().unwrap();
    assert_eq!(row.state, EnrollmentProgress::AwaitingPerson);
    assert_eq!(row.expires_at, NOW_MS + 600_000);
    assert_eq!(
        store
            .enrollment_of(&ids(0).0)
            .unwrap()
            .unwrap()
            .enrollment_id,
        ids(0).1
    );

    // Live through its expiry instant, and gone one millisecond later.
    let at_expiry = store.pending_enrollments(NOW_MS + 600_000).unwrap();
    assert_eq!(at_expiry.len(), 1);
    assert_eq!(at_expiry[0].1.principal_id, ids(0).0);
    assert!(
        store
            .pending_enrollments(NOW_MS + 600_001)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.settle_expired_enrollments(NOW_MS + 600_000).unwrap(),
        0
    );
    assert_eq!(state(&store, 0), EnrollmentProgress::AwaitingPerson);
    assert_eq!(
        store.settle_expired_enrollments(NOW_MS + 600_001).unwrap(),
        1
    );
    let expired = store.enrollment(&ids(0).1).unwrap().unwrap();
    assert_eq!(expired.state, EnrollmentProgress::Expired);
    assert_eq!(expired.decided_at, Some(NOW_MS + 600_000));
    // An expired request never becomes approved or rejected.
    assert!(
        !store
            .reject_enrollment(&ids(0).1, None, NOW_MS + 600_002)
            .unwrap()
    );
    assert_eq!(state(&store, 0), EnrollmentProgress::Expired);
}

#[test]
fn the_limit_and_the_names_refuse_a_request_and_write_nothing() {
    let temp = TempSupport::new("enroll-limit");
    let mut store = open(&temp);
    let limit = usize::try_from(MAX_PENDING_ENROLLMENTS).unwrap();
    for n in 0..limit {
        begin(&mut store, n, &format!("agent-{n}"), &[], NOW_MS).unwrap();
    }
    assert_eq!(
        begin(&mut store, limit, "one-more", &[], NOW_MS),
        Err(BeginRefusal::TooMany)
    );
    assert!(store.principal(&ids(limit).0).unwrap().is_none());
    // A rejection frees a place.
    assert!(
        store
            .reject_enrollment(&ids(0).1, Some("Use the terminal client."), NOW_MS)
            .unwrap()
    );
    assert_eq!(state(&store, 0), EnrollmentProgress::Rejected);
    assert_eq!(
        store
            .enrollment(&ids(0).1)
            .unwrap()
            .unwrap()
            .note
            .as_deref(),
        Some("Use the terminal client.")
    );
    // A pending name, and an enrolled one, are taken; a rejected one is free again.
    assert_eq!(
        begin(&mut store, limit, "agent-1", &[], NOW_MS),
        Err(BeginRefusal::NameInUse)
    );
    assert_eq!(
        begin(&mut store, limit, "local", &["local".to_owned()], NOW_MS),
        Err(BeginRefusal::NameInUse)
    );
    begin(&mut store, limit, "agent-0", &[], NOW_MS).unwrap();
    assert_eq!(store.principals().unwrap().len(), limit + 1);
    // Expired requests are settled first, so they free their places and their names.
    for n in 1..limit {
        assert_eq!(state(&store, n), EnrollmentProgress::AwaitingPerson);
    }
    begin(
        &mut store,
        limit + 1,
        "agent-2",
        &[],
        NOW_MS + ENROLLMENT_LIFETIME_MS + 1,
    )
    .unwrap();
    assert_eq!(state(&store, 2), EnrollmentProgress::Expired);
}

#[test]
fn an_approval_settles_its_request_with_the_record_or_writes_nothing() {
    let temp = TempSupport::new("enroll-approve");
    let mut store = open(&temp);
    begin(&mut store, 0, "claude-code", &[], NOW_MS).unwrap();
    begin(&mut store, 1, "raycast", &[], NOW_MS).unwrap();
    begin(&mut store, 2, "late", &[], NOW_MS).unwrap();

    let records = store
        .append_decision(vec![approval(0, "claude-code")], &[], None, NOW_MS + 1_000)
        .unwrap();
    assert_eq!(records.len(), 1);
    let approved = store.enrollment(&ids(0).1).unwrap().unwrap();
    assert_eq!(approved.state, EnrollmentProgress::Approved);
    assert_eq!(approved.decided_at, Some(NOW_MS + 1_000));

    // A second approval, an approval of a rejected request and one past its expiry each append
    // nothing.
    let before = store.records().unwrap().len();
    assert!(matches!(
        store.append_decision(vec![approval(0, "claude-code")], &[], None, NOW_MS + 2_000),
        Err(StoreError::EnrollmentNotPending { .. })
    ));
    assert!(store.reject_enrollment(&ids(1).1, None, NOW_MS).unwrap());
    assert!(matches!(
        store.append_decision(vec![approval(1, "raycast")], &[], None, NOW_MS + 2_000),
        Err(StoreError::EnrollmentNotPending { .. })
    ));
    assert!(matches!(
        store.append_decision(
            vec![approval(2, "late")],
            &[],
            None,
            NOW_MS + ENROLLMENT_LIFETIME_MS + 1
        ),
        Err(StoreError::EnrollmentNotPending { .. })
    ));
    assert_eq!(store.records().unwrap().len(), before);
    assert_eq!(state(&store, 2), EnrollmentProgress::AwaitingPerson);

    // A record for a principal no client asked to become has no request to settle.
    store
        .append_decision(vec![approval(9, "local")], &[], None, NOW_MS)
        .unwrap();
    assert!(store.enrollment(&ids(9).1).unwrap().is_none());
}

#[test]
fn recovery_settles_a_request_nobody_answered() {
    let temp = TempSupport::new("enroll-recover");
    {
        let mut store = open(&temp);
        begin(&mut store, 0, "claude-code", &[], NOW_MS).unwrap();
        begin(
            &mut store,
            1,
            "raycast",
            &[],
            NOW_MS + ENROLLMENT_LIFETIME_MS,
        )
        .unwrap();
        store.recover(NOW_MS + ENROLLMENT_LIFETIME_MS + 1).unwrap();
        assert_eq!(state(&store, 0), EnrollmentProgress::Expired);
        assert_eq!(state(&store, 1), EnrollmentProgress::AwaitingPerson);
    }
    let store = open(&temp);
    assert_eq!(state(&store, 0), EnrollmentProgress::Expired);
}
