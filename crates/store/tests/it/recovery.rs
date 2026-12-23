//! Recovery from integrity lockdown through a real store (`spec/policy/chain.md`, recovery): a
//! tampered chain locks the store down, and a person's `retrust` or `reset` closes it as
//! evidence and starts a new chain whose record 1 is the `integrity_recovery` payload, consuming
//! the presence challenge. Re-trusting keeps the key and signs the replaced chain's records into
//! the new one; resetting draws a new key and carries nothing. Refusals write nothing and leave
//! the lockdown in place.
//!
//! Every keychain here is the in-memory `MemoryKeyStore`; no test reaches a real keychain.

use crate::support;

use overcoil_fixtures::{Manifest, set_pointer};
use overcoil_protocol::ops::Capability;
use overcoil_store::chain::{
    ChallengeRow, GENESIS_HASH, Integrity, ProfileWrite, StoreError, verifies_alone,
};
use overcoil_store::keys::{KeyItem, MemoryKeyStore};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    CapabilityGrant, Head, IntegrityRecovery, LockdownCause, Payload, PayloadKind,
    ProfileDefinition, ProfileDeletion, RecoveryResolution, Revocation, RevocationSubject,
};
use overcoil_store::recovery::{Recovered, RecoveryPoint};
use serde_json::Value;
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const LATER: i64 = NOW_MS + 60_000;

    /// The enrollment the fixture chain's second record holds.
    pub fn enrolled_principal() -> overcoil_store::policy::ClientEnrollment {
        match fixture_payloads().remove(1) {
            Payload::ClientEnrollment(enrollment) => enrollment,
            other => panic!("{other:?}"),
        }
    }

    pub fn fixture_payloads() -> Vec<Payload> {
        let manifest = Manifest::load("policy", "chain").unwrap();
        manifest.document["chains"]["signed"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| serde_json::from_value(record["payload"].clone()).unwrap())
            .collect()
    }

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub const PROFILE: &str =
        r#"{"overcoil_profile":1,"pass":[],"path_prepend":["/opt/tools/bin"],"set":{}}"#;

    /// A store holding the fixture's four payloads and a profile at revision 1, as a signed
    /// chain of five records.
    pub fn filled(name: &str) -> TempSupport {
        let temp = TempSupport::new(name);
        let mut store = open(&temp);
        for payload in fixture_payloads() {
            store.append(payload, NOW_MS).unwrap();
        }
        store
            .append_decision(
                vec![Payload::ProfileDefinition(ProfileDefinition {
                    definition_digest: "0".repeat(64),
                    name: "tools".to_owned(),
                    revision: 1,
                })],
                &[ProfileWrite {
                    name: "tools".to_owned(),
                    revision: 1,
                    preset: None,
                    definition_json: PROFILE.to_owned(),
                }],
                None,
                NOW_MS,
            )
            .unwrap();
        temp
    }

    pub fn row_json(temp: &TempSupport, chain_id: i64, seq: i64) -> String {
        temp.raw()
            .query_row(
                "SELECT record_json FROM policy_records WHERE chain_id = ?1 AND seq = ?2",
                (chain_id, seq),
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Rewrites a record of the first chain with the value at a pointer replaced, as a program
    /// editing the database file would.
    pub fn edit_row(temp: &TempSupport, seq: i64, pointer: &str, value: Value) {
        let mut record: Value = serde_json::from_str(&row_json(temp, 1, seq)).unwrap();
        set_pointer(&mut record, pointer, value).unwrap();
        temp.raw()
            .execute(
                "UPDATE policy_records SET record_json = ?2 WHERE chain_id = 1 AND seq = ?1",
                (seq, record.to_string()),
            )
            .unwrap();
    }

    /// Every row of `policy_chains`: its ID, whether it was replaced, and the cause.
    pub fn chains(temp: &TempSupport) -> Vec<(i64, Option<i64>, Option<String>)> {
        let conn = temp.raw();
        let mut statement = conn
            .prepare(
                "SELECT chain_id, replaced_at, replaced_cause FROM policy_chains ORDER BY chain_id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    pub fn record_count(temp: &TempSupport) -> i64 {
        temp.raw()
            .query_row("SELECT count(*) FROM policy_records", [], |row| row.get(0))
            .unwrap()
    }

    /// Issues a challenge for the recovery payload the store would append now, as the runtime
    /// does before the person authenticates.
    pub fn challenge_for(store: &mut Store, value: &str, resolution: RecoveryResolution) {
        let payload = Payload::IntegrityRecovery(store.recovery_payload(resolution).unwrap());
        let fingerprint = overcoil_store::crypto::sha256_hex(&overcoil_format::canonical_json(
            &serde_json::to_value(&payload).unwrap(),
        ));
        store
            .issue_challenge(&ChallengeRow {
                challenge: value.to_owned(),
                decision_fingerprint: fingerprint,
                issued_at: LATER,
                expires_at: LATER + 120_000,
                consumed: false,
                run_id: None,
            })
            .unwrap();
    }

    pub fn recover(store: &mut Store, resolution: RecoveryResolution) -> Recovered {
        challenge_for(store, "recovery-challenge", resolution);
        store
            .recover_chain(resolution, "recovery-challenge", LATER)
            .unwrap()
    }

    pub fn head(keys: &MemoryKeyStore) -> Head {
        serde_json::from_slice(&keys.get(KeyItem::Head).unwrap()).unwrap()
    }

    pub fn kinds(records: &[overcoil_store::chain::ChainRecord]) -> Vec<PayloadKind> {
        records.iter().map(|record| record.payload.kind()).collect()
    }
}

use helpers::*;

#[test]
fn a_verified_store_has_nothing_to_recover_from_and_writes_nothing() {
    let temp = filled("recover-verified");
    let mut store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert!(matches!(
        store.recovery_payload(RecoveryResolution::Reset),
        Err(StoreError::NotInLockdown)
    ));
    let writes = temp.memory.writes();
    assert!(matches!(
        store.recover_chain(RecoveryResolution::Reset, "anything", LATER),
        Err(StoreError::NotInLockdown)
    ));
    assert_eq!(temp.memory.writes(), writes, "no keychain write");
    assert_eq!(chains(&temp).len(), 1);
    assert_eq!(record_count(&temp), 5);
}

#[test]
fn retrust_after_an_edited_record_keeps_all_but_the_approvals_under_the_same_key() {
    let temp = filled("recover-retrust");
    let key = temp.memory.get(KeyItem::Key).unwrap();
    let last = row_json(&temp, 1, 5);
    // The client's enrollment is renamed behind the store's back.
    edit_row(&temp, 2, "/payload/name", Value::from("renamed"));
    let mut store = open(&temp);
    let lockdown = store.integrity().lockdown().unwrap();
    assert_eq!(
        (lockdown.cause, lockdown.seq),
        (LockdownCause::RecordAltered, Some(2))
    );
    assert!(
        store.records().unwrap().is_empty(),
        "lockdown names nothing"
    );

    let payload = store.recovery_payload(RecoveryResolution::Retrust).unwrap();
    assert_eq!(
        payload,
        IntegrityRecovery {
            cause: LockdownCause::RecordAltered,
            replaced_head: overcoil_store::crypto::sha256_hex(last.as_bytes()),
            replaced_seq: 5,
            resolution: RecoveryResolution::Retrust,
        },
        "the replaced head is the stored last record's hash"
    );

    let recovered = recover(&mut store, RecoveryResolution::Retrust);
    // The root, the enrollment and the profile are carried; the two admissions, which are
    // approvals, are not, so both commands are reviewed again.
    assert_eq!(recovered.carried, 3);
    assert_eq!(
        kinds(&recovered.records),
        [
            PayloadKind::IntegrityRecovery,
            PayloadKind::RootRegistration,
            PayloadKind::ClientEnrollment,
            PayloadKind::ProfileDefinition,
        ]
    );
    assert_eq!(
        recovered.records[0].payload,
        Payload::IntegrityRecovery(payload)
    );
    // A carried record keeps its payload, the edited one included, and when it was recorded.
    let edited = match &recovered.records[2].payload {
        Payload::ClientEnrollment(enrollment) => enrollment.name.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(edited, "renamed");
    assert_eq!(recovered.records[1].recorded_at, "2026-03-02T09:04:00Z");
    assert_eq!(recovered.records[0].recorded_at, "2026-03-02T09:05:00Z");
    // The principal reads by the name the carried enrollment gives it, in the new chain.
    let enrolled = enrolled_principal();
    assert_eq!(
        store
            .enrollment_as_stored(&enrolled.principal_id)
            .unwrap()
            .map(|enrollment| enrollment.name),
        Some("renamed".to_owned())
    );

    // The lockdown is over in this store: it names the new chain's records and appends again.
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(store.records().unwrap().len(), 4);
    for command in [
        "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b",
        "7c8d9e10-1a2b-4c3d-9e4f-5a6b7c8d9e0f",
    ] {
        assert!(
            store.current_admission(command).unwrap().is_none(),
            "{command}"
        );
    }
    assert!(store.commitment_key().is_some());
    assert_eq!(
        temp.memory.get(KeyItem::Key).unwrap(),
        key,
        "the key is kept"
    );
    assert_eq!(head(&temp.memory).seq, 4);

    // The old chain is evidence, closed with the cause; the challenge is consumed by record 1.
    assert_eq!(
        chains(&temp),
        [
            (1, Some(LATER), Some("record_altered".to_owned())),
            (2, None, None)
        ]
    );
    assert!(
        store
            .challenge("recovery-challenge")
            .unwrap()
            .unwrap()
            .consumed
    );
    let consumed: (i64, i64) = temp
        .raw()
        .query_row(
            "SELECT consumed_by_chain_id, consumed_by_seq FROM presence_challenges",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(consumed, (2, 1));
    // The person approves a command again: its generation starts over in the new chain.
    let admission = fixture_payloads()[2].clone();
    let appended = store.append(admission, LATER).unwrap();
    assert_eq!((appended.chain_id, appended.seq), (2, 5));
    drop(store);

    // A new start verifies the new chain from scratch.
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(store.records().unwrap().len(), 5);
    assert!(
        store
            .current_admission("3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b")
            .unwrap()
            .is_some()
    );
}

#[test]
fn reset_draws_a_new_key_and_carries_nothing_but_the_profile_deletions() {
    let temp = filled("recover-reset");
    let key = temp.memory.get(KeyItem::Key).unwrap();
    // The head names a record the store never held, as a store restored from a copy leaves it.
    let ahead = serde_json::json!({"hash": "ab".repeat(32), "policy_record": 1, "seq": 9});
    temp.memory.set(KeyItem::Head, ahead.to_string().as_bytes());
    // What the runtime last read of a safety line, which a reset forgets.
    temp.raw()
        .execute(
            "INSERT INTO setting_lines (key, scope_kind, scope_name, line_json)
             VALUES ('confirmations.lifetime_seconds', 'global', '', '600')",
            [],
        )
        .unwrap();
    let mut store = open(&temp);
    assert_eq!(
        store.integrity().lockdown().map(|l| l.cause),
        Some(LockdownCause::HeadBehind)
    );

    let recovered = recover(&mut store, RecoveryResolution::Reset);
    assert_eq!(recovered.carried, 0);
    assert!(
        store.setting_lines().unwrap().is_empty(),
        "every line is read as new after a reset"
    );
    // The new chain enrolls nobody, so a principal reads by the name the replaced chain gave it,
    // and the records a run's dispatch rested on stay readable there.
    let enrolled = enrolled_principal();
    assert_eq!(
        store.enrollment_as_stored(&enrolled.principal_id).unwrap(),
        Some(enrolled)
    );
    assert_eq!(
        store.enrollment_as_stored("prn_nobody").unwrap(),
        None,
        "a principal no record names has no name"
    );
    let admission = store.record_as_stored(1, 3).unwrap().unwrap();
    assert_eq!(admission.payload, fixture_payloads()[2]);
    assert_eq!((admission.chain_id, admission.seq), (1, 3));
    assert_eq!(store.record_as_stored(1, 99).unwrap(), None);
    assert_eq!(store.record_as_stored(7, 1).unwrap(), None);
    let later: Vec<_> = store
        .records_after_as_stored(1, 3)
        .unwrap()
        .iter()
        .map(|record| (record.chain_id, record.seq))
        .collect();
    assert_eq!(later, [(1, 4), (1, 5)]);
    assert!(store.records_after_as_stored(1, 5).unwrap().is_empty());
    assert!(store.records_after_as_stored(7, 0).unwrap().is_empty());
    assert_eq!(
        kinds(&recovered.records),
        [PayloadKind::IntegrityRecovery, PayloadKind::ProfileDeletion]
    );
    assert_eq!(
        recovered.records[1].payload,
        Payload::ProfileDeletion(ProfileDeletion {
            name: "tools".to_owned(),
            revision: 1,
        })
    );
    assert_ne!(temp.memory.get(KeyItem::Key).unwrap(), key, "a new key");
    assert_eq!(head(&temp.memory).seq, 2);

    // Nothing is approved, enrolled or registered, and the profile is gone with its content kept.
    assert!(
        store
            .current_admission("3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b")
            .unwrap()
            .is_none()
    );
    assert_eq!(store.profiles().unwrap(), []);
    assert_eq!(
        store.profile_revision("tools", 1).unwrap().as_deref(),
        Some(PROFILE)
    );
    // The name's next revision follows the deleted one, as in any chain.
    store
        .append_decision(
            vec![Payload::ProfileDefinition(ProfileDefinition {
                definition_digest: "0".repeat(64),
                name: "tools".to_owned(),
                revision: 2,
            })],
            &[ProfileWrite {
                name: "tools".to_owned(),
                revision: 2,
                preset: None,
                definition_json: PROFILE.to_owned(),
            }],
            None,
            LATER,
        )
        .unwrap();
    drop(store);
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(
        kinds(&store.records().unwrap()),
        [
            PayloadKind::IntegrityRecovery,
            PayloadKind::ProfileDeletion,
            PayloadKind::ProfileDefinition
        ]
    );
}

#[test]
fn a_missing_key_is_retrusted_under_a_new_key_and_an_empty_chain_names_the_genesis_head() {
    let temp = filled("recover-missing");
    temp.memory.remove(KeyItem::Key);
    let mut store = open(&temp);
    assert_eq!(
        store.integrity().lockdown().map(|l| l.cause),
        Some(LockdownCause::KeyMissing)
    );
    let recovered = recover(&mut store, RecoveryResolution::Retrust);
    assert_eq!(recovered.carried, 3);
    assert!(temp.memory.get(KeyItem::Key).is_some(), "a key was drawn");
    drop(store);
    assert_eq!(open(&temp).integrity(), Integrity::Verified);

    // A head with no record at all: the replaced chain's head is the genesis hash at 0.
    let temp = TempSupport::new("recover-empty");
    drop(open(&temp));
    temp.memory.set(
        KeyItem::Head,
        br#"{"hash":"0000000000000000000000000000000000000000000000000000000000000001","policy_record":1,"seq":1}"#,
    );
    let store = open(&temp);
    let payload = store.recovery_payload(RecoveryResolution::Reset).unwrap();
    assert_eq!(
        (payload.replaced_seq, payload.replaced_head.as_str()),
        (0, GENESIS_HASH)
    );
}

#[test]
fn the_replaced_chain_is_read_record_by_record_under_the_key_in_force() {
    // A verified store never recovered: there is no replaced chain to read.
    let temp = filled("replaced-none");
    let store = open(&temp);
    assert_eq!(store.replaced_chain().unwrap(), None);
    drop(store);

    // An admission edited behind the store's back: in lockdown nothing is read.
    edit_row(&temp, 3, "/payload/policy", Value::from("allow_scoped"));
    let mut store = open(&temp);
    assert!(store.integrity().lockdown().is_some());
    assert_eq!(store.replaced_chain().unwrap(), None);

    // Re-trusted under the same key: every stored record is listed in order, the edited one
    // with no verified record and every other one verifying on its own, though the chain as a
    // whole no longer does.
    recover(&mut store, RecoveryResolution::Retrust);
    let replaced = store.replaced_chain().unwrap().unwrap();
    assert_eq!(replaced.resolution, RecoveryResolution::Retrust);
    let verified: Vec<Option<u64>> = replaced
        .records
        .iter()
        .map(|record| record.verified.as_ref().map(|record| record.seq))
        .collect();
    assert_eq!(verified, [Some(1), Some(2), None, Some(4), Some(5)]);
    assert_eq!(replaced.records[2].json, row_json(&temp, 1, 3));
    assert!(
        replaced
            .records
            .iter()
            .flat_map(|record| &record.verified)
            .all(|record| record.chain_id == 1)
    );
    // Reopened, the store reads the same: the check needs no state the recovery left behind.
    drop(store);
    assert_eq!(open(&temp).replaced_chain().unwrap(), Some(replaced));

    // A record that verifies under the old key verifies under no other: re-trusted under a new
    // key, nothing of the replaced chain verifies.
    let temp = filled("replaced-new-key");
    temp.memory.remove(KeyItem::Key);
    let mut store = open(&temp);
    recover(&mut store, RecoveryResolution::Retrust);
    let replaced = store.replaced_chain().unwrap().unwrap();
    assert_eq!(replaced.records.len(), 5);
    assert!(
        replaced
            .records
            .iter()
            .all(|record| record.verified.is_none())
    );

    // A reset names its resolution and draws a new key, so nothing verifies either.
    let temp = filled("replaced-reset");
    edit_row(&temp, 2, "/payload/name", Value::from("renamed"));
    let mut store = open(&temp);
    recover(&mut store, RecoveryResolution::Reset);
    let replaced = store.replaced_chain().unwrap().unwrap();
    assert_eq!(replaced.resolution, RecoveryResolution::Reset);
    assert!(
        replaced
            .records
            .iter()
            .all(|record| record.verified.is_none())
    );
}

#[test]
fn a_record_verifies_alone_only_with_its_own_code_under_its_key() {
    let temp = filled("verifies-alone");
    let key = overcoil_store::keys::ChainKey::from_bytes(
        temp.memory.get(KeyItem::Key).unwrap().try_into().unwrap(),
    );
    let stored: Value = serde_json::from_str(&row_json(&temp, 1, 3)).unwrap();
    let verified = verifies_alone(&stored, &key).unwrap();
    assert_eq!(verified.seq, 3);
    // Its place in a chain is not what is checked: a record lifted out of its chain, with its
    // link and number as signed, still verifies, while any change to its value does not.
    let mut altered = stored.clone();
    altered["payload"]["policy"] = Value::from("allow_scoped");
    assert!(verifies_alone(&altered, &key).is_none());
    let mut relinked = stored.clone();
    relinked["previous_hash"] = Value::from(GENESIS_HASH);
    assert!(verifies_alone(&relinked, &key).is_none());
    let other = overcoil_store::keys::ChainKey::from_bytes([7; 32]);
    assert!(verifies_alone(&stored, &other).is_none());
    let mut unversioned = stored;
    unversioned["policy_record"] = Value::from(2);
    assert!(verifies_alone(&unversioned, &key).is_none());
    assert!(verifies_alone(&Value::from("not a record"), &key).is_none());
}

#[test]
fn retrust_leaves_out_capabilities_granted_apart_and_keeps_their_withdrawals() {
    let temp = filled("recover-grants");
    let principal_id = enrolled_principal().principal_id;
    let grant = || {
        Payload::CapabilityGrant(CapabilityGrant {
            capability: Capability::RunsObserveScheduled,
            principal_id: principal_id.clone(),
        })
    };
    let mut store = open(&temp);
    store.append(grant(), LATER).unwrap();
    store
        .append(
            Payload::Revocation(Revocation {
                capability: Some(Capability::RunsObserveScheduled),
                command_id: None,
                generation: None,
                output_folder_id: None,
                principal_id: Some(principal_id.clone()),
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: RevocationSubject::CapabilityGrant,
            }),
            LATER,
        )
        .unwrap();
    store.append(grant(), LATER).unwrap();
    drop(store);
    temp.memory.remove(KeyItem::Key);
    let mut store = open(&temp);
    let recovered = recover(&mut store, RecoveryResolution::Retrust);
    // The grant in force and the one withdrawn are both left out; the withdrawal is carried
    // like every revocation, and withdraws nothing in the new chain.
    assert_eq!(recovered.carried, 4);
    assert_eq!(
        kinds(&recovered.records),
        [
            PayloadKind::IntegrityRecovery,
            PayloadKind::RootRegistration,
            PayloadKind::ClientEnrollment,
            PayloadKind::ProfileDefinition,
            PayloadKind::Revocation,
        ]
    );
}

/// Neither resolution copies an output folder's registration or its removal, and the set of the
/// new chain is established as empty, so each folder is registered again.
#[test]
fn no_recovery_carries_an_output_folder() {
    for resolution in [RecoveryResolution::Retrust, RecoveryResolution::Reset] {
        let temp = filled("recover-outputs");
        let mut store = open(&temp);
        let kept = support::output_folder("Kept", "/fixture/Kept", 'a', '1');
        let gone = support::output_folder("Gone", "/fixture/Gone", 'b', '2');
        support::register_output(&mut store, "kept", kept.clone());
        support::register_output(&mut store, "gone", gone.clone());
        store
            .append(
                Payload::Revocation(Revocation {
                    capability: None,
                    command_id: None,
                    generation: None,
                    output_folder_id: Some(gone.review.output_folder_id),
                    principal_id: None,
                    root_id: None,
                    running_flows: None,
                    schedule_id: None,
                    subject: RevocationSubject::OutputFolderRegistration,
                }),
                LATER,
            )
            .unwrap();
        assert_eq!(
            store
                .registered_output_folders()
                .unwrap()
                .in_force()
                .count(),
            1
        );
        drop(store);
        temp.memory.remove(KeyItem::Key);

        let mut store = open(&temp);
        assert!(
            matches!(
                store.registered_output_folders(),
                Err(StoreError::Lockdown(_))
            ),
            "a chain that fails verification is never an empty set"
        );
        let recovered = recover(&mut store, resolution);
        assert!(recovered.records.iter().all(|record| !matches!(
            record.payload.kind(),
            PayloadKind::OutputFolderRegistration | PayloadKind::Revocation
        )));
        assert!(
            store
                .registered_output_folders()
                .unwrap()
                .history()
                .is_empty()
        );
        support::register_output(&mut store, "again", kept);
        assert_eq!(store.verify().unwrap(), Integrity::Verified);
    }
}

#[test]
fn retrust_leaves_out_a_record_that_fails_the_schema() {
    let temp = filled("recover-schema");
    edit_row(&temp, 2, "/payload/kind", Value::from("unheard_of"));
    let mut store = open(&temp);
    assert_eq!(
        store.integrity().lockdown().map(|l| (l.cause, l.seq)),
        Some((LockdownCause::RecordAltered, Some(2)))
    );
    let recovered = recover(&mut store, RecoveryResolution::Retrust);
    assert_eq!(recovered.carried, 2);
    assert_eq!(
        kinds(&recovered.records),
        [
            PayloadKind::IntegrityRecovery,
            PayloadKind::RootRegistration,
            PayloadKind::ProfileDefinition,
        ]
    );
}

#[test]
fn refused_recoveries_write_nothing_and_leave_the_lockdown() {
    let temp = filled("recover-refused");
    temp.memory.remove(KeyItem::Key);
    let mut store = open(&temp);
    let writes = temp.memory.writes();
    // A challenge the store never issued.
    assert!(matches!(
        store.recover_chain(RecoveryResolution::Reset, "never-issued", LATER),
        Err(StoreError::ChallengeUnavailable { used: false })
    ));
    // A keychain that refuses the writes rolls everything back.
    challenge_for(&mut store, "first", RecoveryResolution::Reset);
    temp.memory.set_failing_writes(true);
    assert!(matches!(
        store.recover_chain(RecoveryResolution::Reset, "first", LATER),
        Err(StoreError::KeyStore(_))
    ));
    temp.memory.set_failing_writes(false);
    assert_eq!(temp.memory.writes(), writes);
    assert_eq!(chains(&temp).len(), 1);
    assert_eq!(record_count(&temp), 5);
    assert!(!store.challenge("first").unwrap().unwrap().consumed);
    assert!(store.integrity().lockdown().is_some());

    // The same challenge then recovers once; a second recovery has nothing to recover from.
    store
        .recover_chain(RecoveryResolution::Reset, "first", LATER)
        .unwrap();
    assert!(matches!(
        store.recover_chain(RecoveryResolution::Reset, "first", LATER),
        Err(StoreError::NotInLockdown)
    ));
    assert_eq!(chains(&temp).len(), 2);
}

#[test]
fn the_recovery_points_are_the_registrys() {
    let registry = overcoil_fixtures::spec_json("storage/crash-points.json").unwrap();
    let listed: Vec<&str> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["transaction"] == "recovery")
        .map(|point| point["point"].as_str().unwrap())
        .collect();
    let known: Vec<&str> = RecoveryPoint::ALL
        .iter()
        .map(|point| point.as_str())
        .collect();
    assert_eq!(listed, known, "the points are the registry's, in its order");
}

/// Every point of the recovery transaction, for both resolutions: the recovery stops there, the
/// store is opened again as a restarted runtime opens it, and a stop before the commit leaves
/// the lockdown and the old chain current, while a stop after it leaves the new chain verifying.
#[test]
fn every_recovery_crash_point_leaves_the_lockdown_until_the_commit() {
    for resolution in RecoveryResolution::ALL {
        for point in RecoveryPoint::ALL {
            let name = format!(
                "{}-{}",
                resolution.as_str(),
                point.as_str().replace('.', "-")
            );
            let temp = filled(&name);
            // The head is ahead of the store, so the key is kept by a re-trust.
            let ahead = serde_json::json!({"hash": "ab".repeat(32), "policy_record": 1, "seq": 9});
            temp.memory.set(KeyItem::Head, ahead.to_string().as_bytes());
            let mut store = open(&temp);
            challenge_for(&mut store, "crash", *resolution);
            let stopped = store
                .recover_chain_at(*resolution, "crash", LATER, &mut |at| at == point)
                .unwrap_err();
            assert!(
                matches!(stopped, StoreError::RecoveryCrashed(p) if p == point),
                "{stopped}"
            );
            drop(store);
            let reopened = open(&temp);
            match point {
                RecoveryPoint::AfterKey | RecoveryPoint::AfterHead => {
                    let lockdown = reopened.integrity().lockdown();
                    assert!(lockdown.is_some(), "{name}: {lockdown:?}");
                    assert_eq!(chains(&temp).len(), 1, "{name}: no new chain");
                    assert_eq!(record_count(&temp), 5, "{name}");
                    assert!(
                        !reopened.challenge("crash").unwrap().unwrap().consumed,
                        "{name}: the challenge is not consumed"
                    );
                }
                RecoveryPoint::AfterCommit => {
                    assert_eq!(reopened.integrity(), Integrity::Verified, "{name}");
                    assert_eq!(chains(&temp).len(), 2, "{name}");
                }
            }
        }
    }
}
