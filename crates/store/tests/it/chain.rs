//! The signed policy chain of `spec/policy/chain.md`: every case of
//! `spec/policy/fixtures/chain.json` through the verifier, records appended through a real store
//! and verified again when it reopens, the key created on first run and never over records, the
//! `ARCHITECTURE.md` section 10.2 invariants about policy records (a record edited, inserted, deleted,
//! reordered or rolled back in the store's own bytes, or a keychain key deleted, is lockdown, and
//! nothing appends in lockdown), and the crash points of the `append` transaction.
//!
//! Every keychain here is the in-memory `MemoryKeyStore`; no test reaches a real keychain.

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use overcoil_fixtures::{Manifest, check_cases, set_pointer, spec_json};
use overcoil_format::Button;
use overcoil_store::base64;
use overcoil_store::chain::{
    AppendPoint, GENESIS_HASH, HeadState, Integrity, KeyState, Lockdown, StoreError, record_code,
    record_hash, signing_message, verify_chain,
};
use overcoil_store::crypto::sha256_hex;
use overcoil_store::keys::{ChainKey, KeyItem, MemoryKeyStore};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ExamplesBasis, ExamplesStatus, Head, LockdownCause, Payload,
};
use serde_json::Value;
use support::{NOW_MS, OPTIONS, TempSupport};

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use super::*;

    /// The payloads of the chain fixture's signed chain, so the tests append what the contract's
    /// own examples hold.
    pub fn fixture_payloads() -> Vec<Payload> {
        let manifest = Manifest::load("policy", "chain").unwrap();
        manifest.document["chains"]["signed"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| serde_json::from_value(record["payload"].clone()).unwrap())
            .collect()
    }

    pub fn fixture_admission() -> Admission {
        fixture_payloads()
            .into_iter()
            .find_map(|payload| match payload {
                Payload::Admission(admission) => Some(admission),
                _ => None,
            })
            .unwrap()
    }

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    /// A store holding the fixture's four payloads as a signed chain.
    pub fn filled(name: &str) -> TempSupport {
        let temp = TempSupport::new(name);
        let mut store = open(&temp);
        for payload in fixture_payloads() {
            store.append(payload, NOW_MS).unwrap();
        }
        temp
    }

    pub fn lockdown(temp: &TempSupport) -> Option<Lockdown> {
        open(temp).integrity().lockdown()
    }

    pub fn head(keys: &MemoryKeyStore) -> Head {
        serde_json::from_slice(&keys.get(KeyItem::Head).unwrap()).unwrap()
    }

    /// The fixture's key, or the case's override, as a verification would read it.
    pub fn key_state(document: &Value, input: &Value) -> KeyState {
        let key = input.get("key").unwrap_or(&document["key"]);
        match key["state"].as_str().unwrap() {
            "present" => {
                let bytes = base64::decode_url(key["value"].as_str().unwrap()).unwrap();
                KeyState::Present(ChainKey::from_bytes(bytes.try_into().unwrap()))
            }
            "missing" => KeyState::Missing,
            "unreadable" => KeyState::Unreadable,
            other => panic!("key state {other}"),
        }
    }

    /// Applies a case's edits to a copy of a base chain's records.
    pub fn edited(records: &[Value], edits: &[Value]) -> Vec<Value> {
        let mut chain = Value::Array(records.to_vec());
        for edit in edits {
            if let Some(pointer) = edit.get("set").and_then(Value::as_str) {
                set_pointer(&mut chain, pointer, edit["value"].clone()).unwrap();
            } else if let Some(pointer) = edit.get("remove").and_then(Value::as_str) {
                let index: usize = pointer.trim_start_matches('/').parse().unwrap();
                chain.as_array_mut().unwrap().remove(index);
            } else if let Some(pair) = edit.get("swap").and_then(Value::as_array) {
                let (a, b) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
                let first = chain.pointer(a).unwrap().clone();
                let second = chain.pointer(b).unwrap().clone();
                set_pointer(&mut chain, a, second).unwrap();
                set_pointer(&mut chain, b, first).unwrap();
            } else if let Some(index) = edit.get("insert").and_then(Value::as_u64) {
                chain
                    .as_array_mut()
                    .unwrap()
                    .insert(index as usize, edit["record"].clone());
            } else {
                panic!("unknown edit {edit}");
            }
        }
        chain.as_array().unwrap().clone()
    }

    pub fn raw_update(temp: &TempSupport, sql: &str) {
        temp.raw().execute_batch(sql).unwrap();
    }

    pub fn row_json(temp: &TempSupport, seq: i64) -> Value {
        let json: String = temp
            .raw()
            .query_row(
                "SELECT record_json FROM policy_records WHERE seq = ?1",
                [seq],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&json).unwrap()
    }

    /// Rewrites one row's record with the value at a pointer replaced, as a program editing the
    /// database file would.
    pub fn edit_row(temp: &TempSupport, seq: i64, pointer: &str, value: Value) {
        let mut record = row_json(temp, seq);
        set_pointer(&mut record, pointer, value).unwrap();
        temp.raw()
            .execute(
                "UPDATE policy_records SET record_json = ?2 WHERE seq = ?1",
                (seq, record.to_string()),
            )
            .unwrap();
    }

    pub fn record_count(temp: &TempSupport) -> i64 {
        temp.raw()
            .query_row("SELECT count(*) FROM policy_records", [], |row| row.get(0))
            .unwrap()
    }
}

use helpers::*;

#[test]
fn every_chain_fixture_case_gives_its_verdict_and_every_vector_reproduces() {
    let manifest = Manifest::load("policy", "chain").unwrap();
    let document = &manifest.document;
    for (name, chain) in document["chains"].as_object().unwrap() {
        let records = chain["records"].as_array().unwrap();
        for (record, vector) in records.iter().zip(chain["vectors"].as_array().unwrap()) {
            let mut expected = b"overcoil-policy-record-1\0".to_vec();
            let hex = vector["signing_input_hex"].as_str().unwrap();
            expected.extend(
                (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
            );
            assert_eq!(signing_message(record), expected, "{name} signing input");
            assert_eq!(
                record_hash(record),
                vector["record_hash"].as_str().unwrap(),
                "{name} record hash"
            );
        }
    }
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let base = &document["chains"][input["chain"]["base"].as_str().ok_or("no base")?];
        let records = edited(
            base["records"].as_array().ok_or("no records")?,
            input["chain"]["edits"].as_array().ok_or("no edits")?,
        );
        let head: Head = serde_json::from_value(input.get("head").unwrap_or(&base["head"]).clone())
            .map_err(|e| e.to_string())?;
        let verdict = verify_chain(
            &records,
            &key_state(document, input),
            &HeadState::Present(head),
        );
        let expected = case.expected().ok_or("no expected")?;
        match (expected["verdict"].as_str(), verdict) {
            (Some("verified"), Ok(Some(_))) => Ok(()),
            (Some("lockdown"), Err(lockdown)) => {
                let cause = expected["cause"].as_str().ok_or("no cause")?;
                if lockdown.cause.as_str() != cause || lockdown.seq != expected["seq"].as_u64() {
                    return Err(format!("{lockdown:?}, not {cause} at {}", expected["seq"]));
                }
                Ok(())
            }
            (wanted, got) => Err(format!("{got:?}, not {wanted:?}")),
        }
    })
    .unwrap();
}

#[test]
fn the_head_disagreements_the_fixture_does_not_hold_are_head_behind() {
    let manifest = Manifest::load("policy", "chain").unwrap();
    let signed = &manifest.document["chains"]["signed"];
    let records = signed["records"].as_array().unwrap();
    let key = key_state(&manifest.document, &Value::Null);
    let head: Head = serde_json::from_value(signed["head"].clone()).unwrap();
    // No record and no head is an empty chain, which verifies.
    assert_eq!(verify_chain(&[], &key, &HeadState::Absent), Ok(None));
    // Records with no head, and a head with no records, disagree.
    assert_eq!(
        verify_chain(records, &key, &HeadState::Absent),
        Err(Lockdown::at(LockdownCause::HeadBehind, Some(4)))
    );
    assert_eq!(
        verify_chain(&[], &key, &HeadState::Present(head.clone())),
        Err(Lockdown::at(LockdownCause::HeadBehind, Some(4)))
    );
    // A chain ahead of its head is caught the same way.
    let behind = Head {
        seq: 3,
        hash: signed["vectors"][2]["record_hash"]
            .as_str()
            .unwrap()
            .to_owned(),
        ..head
    };
    assert_eq!(
        verify_chain(records, &key, &HeadState::Present(behind)),
        Err(Lockdown::at(LockdownCause::HeadBehind, Some(3)))
    );
    // A head that can't be read is the key's failure, whatever the records say.
    assert_eq!(
        verify_chain(records, &key, &HeadState::Unreadable),
        Err(Lockdown::at(LockdownCause::KeyUnreadable, None))
    );
    // A record that isn't the schema's is an altered record, at the number it claims.
    let mut garbled = records.to_vec();
    garbled[1]["payload"]["unknown"] = Value::from(1);
    assert_eq!(
        verify_chain(&garbled, &key, &HeadState::Absent),
        Err(Lockdown::at(LockdownCause::RecordAltered, Some(2)))
    );
}

#[test]
fn a_fresh_store_creates_its_key_once_and_a_reopen_keeps_it() {
    let temp = TempSupport::new("first-run");
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    let key = temp.memory.get(KeyItem::Key).unwrap();
    assert_eq!(key.len(), 32);
    assert_eq!(temp.memory.get(KeyItem::Head), None, "no record, no head");
    assert_eq!(
        store.commitment_key().map(|key| key.as_bytes().to_vec()),
        Some(key.clone())
    );
    drop(store);
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(temp.memory.get(KeyItem::Key), Some(key));
}

#[test]
fn records_are_signed_linked_and_pinned_by_the_head() {
    let temp = filled("rows");
    let key = ChainKey::from_bytes(temp.memory.get(KeyItem::Key).unwrap().try_into().unwrap());
    let raw = temp.raw();
    let mut statement = raw
        .prepare(
            "SELECT chain_id, seq, record_hash, record_json, kind FROM policy_records ORDER BY seq",
        )
        .unwrap();
    let rows: Vec<(i64, i64, String, String, String)> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 4);
    let mut previous = GENESIS_HASH.to_owned();
    for (index, (chain_id, seq, hash, json, kind)) in rows.iter().enumerate() {
        let value: Value = serde_json::from_str(json).unwrap();
        assert_eq!(*chain_id, 1);
        assert_eq!(*seq, index as i64 + 1);
        assert_eq!(value["seq"], *seq);
        assert_eq!(value["policy_record"], 1);
        assert_eq!(value["previous_hash"], previous.as_str());
        assert_eq!(value["mac"], record_code(&key, &value).as_str());
        assert_eq!(value["payload"]["kind"], kind.as_str());
        // The row holds the canonical bytes, so its hash is recomputable from the row alone.
        assert_eq!(*hash, sha256_hex(json.as_bytes()));
        assert_eq!(*hash, record_hash(&value));
        previous = hash.clone();
    }
    assert_eq!(
        head(&temp.memory),
        Head {
            hash: previous,
            policy_record: 1,
            seq: 4,
        }
    );
    let chain: (i64, i64, Option<i64>) = raw
        .query_row(
            "SELECT chain_id, started_at, replaced_at FROM policy_chains",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(chain, (1, NOW_MS, None));
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(store.records().unwrap().len(), 4);
}

#[test]
fn an_admission_carries_its_examples_only_when_it_has_them() {
    let temp = TempSupport::new("examples");
    let mut store = open(&temp);
    let admission = fixture_admission();
    // Absent examples leave the member out, so a record written before it existed keeps the
    // canonical bytes it was signed over.
    let plain = serde_json::to_value(Payload::Admission(admission.clone())).unwrap();
    assert!(plain.get("examples").is_none(), "{plain}");
    let with_examples = Admission {
        examples: Some(Box::new(ExamplesBasis {
            examples_revision: "a".repeat(64),
            status: ExamplesStatus::Failed,
            verification_id: Some("ver_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned()),
            overridden: true,
        })),
        ..admission.clone()
    };
    let value = serde_json::to_value(Payload::Admission(with_examples.clone())).unwrap();
    assert_eq!(value["examples"]["override"], true);
    assert_eq!(value["examples"]["status"], "failed");
    let first = store
        .append(Payload::Admission(admission.clone()), NOW_MS)
        .unwrap();
    let second = store
        .append(
            Payload::Admission(Admission {
                generation: 2,
                ..with_examples
            }),
            NOW_MS + 1,
        )
        .unwrap();
    drop(store);
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(store.records().unwrap(), vec![first, second]);
}

/// `spec/policy/record.schema.json`, the admission's `buttons`: absent when the file listed none,
/// so a record from before the member keeps its bytes; one or two distinct values otherwise,
/// which the parse that verifies the chain enforces.
#[test]
fn an_admission_records_its_buttons_only_when_it_has_them() {
    let temp = TempSupport::new("buttons");
    let mut store = open(&temp);
    let admission = fixture_admission();
    let plain = serde_json::to_value(Payload::Admission(admission.clone())).unwrap();
    assert!(plain.get("buttons").is_none(), "{plain}");
    assert!(admission.recorded_buttons().is_empty());
    assert_eq!(Admission::buttons_of(Vec::new()), None);
    let pressed = Admission {
        generation: 2,
        buttons: Admission::buttons_of(vec![Button::Raycast, Button::StreamDeck]),
        ..admission.clone()
    };
    let value = serde_json::to_value(Payload::Admission(pressed.clone())).unwrap();
    assert_eq!(
        value["buttons"],
        serde_json::json!(["raycast", "stream_deck"])
    );
    for refused in [
        serde_json::json!([]),
        serde_json::json!(["raycast", "raycast"]),
        serde_json::json!(["hotkey"]),
    ] {
        let mut value = value.clone();
        value["buttons"] = refused.clone();
        assert!(
            serde_json::from_value::<Payload>(value).is_err(),
            "{refused} is refused"
        );
    }
    let first = store
        .append(Payload::Admission(admission.clone()), NOW_MS)
        .unwrap();
    let second = store
        .append(Payload::Admission(pressed), NOW_MS + 1)
        .unwrap();
    drop(store);
    let store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    assert_eq!(store.records().unwrap(), vec![first, second]);
}

#[test]
fn admissions_round_trip_and_survive_a_reopen() {
    let temp = TempSupport::new("round-trip");
    let mut store = open(&temp);
    let admission = fixture_admission();
    let command_id = admission.command_id.clone();
    assert_eq!(store.current_admission(&command_id).unwrap(), None);

    let first = store
        .append(Payload::Admission(admission.clone()), NOW_MS)
        .unwrap();
    assert_eq!(first.seq, 1);
    assert_eq!(first.recorded_at, "2026-03-02T09:04:00Z");
    assert_eq!(first.payload, Payload::Admission(admission.clone()));
    assert_eq!(
        store.current_admission(&command_id).unwrap(),
        Some(first.clone())
    );
    drop(store);

    let mut store = open(&temp);
    assert_eq!(
        store.current_admission(&command_id).unwrap(),
        Some(first.clone())
    );
    let second = store
        .append(
            Payload::Admission(Admission {
                generation: 2,
                ..admission.clone()
            }),
            NOW_MS + 1500,
        )
        .unwrap();
    assert_eq!(second.seq, 2);
    assert_eq!(second.chain_id, first.chain_id);
    assert_eq!(second.recorded_at, "2026-03-02T09:04:01.500Z");
    assert_eq!(
        store.current_admission(&command_id).unwrap(),
        Some(second.clone())
    );
    assert_eq!(store.records().unwrap(), vec![first, second]);
    assert_eq!(store.current_admission("another-command").unwrap(), None);
}

#[test]
fn an_admission_generation_follows_the_command_current_one() {
    let temp = TempSupport::new("generations");
    let mut store = open(&temp);
    let admission = fixture_admission();
    let out_of_order = |error: StoreError, expected: u64, found: u64| match error {
        StoreError::GenerationOutOfOrder {
            command_id,
            expected: e,
            found: f,
        } => {
            assert_eq!(command_id, admission.command_id);
            assert_eq!((e, f), (expected, found));
        }
        other => panic!("{other}"),
    };
    let generation = |generation: u64| {
        Payload::Admission(Admission {
            generation,
            ..admission.clone()
        })
    };
    out_of_order(store.append(generation(2), NOW_MS).unwrap_err(), 1, 2);
    assert!(store.records().unwrap().is_empty());
    store.append(generation(1), NOW_MS).unwrap();
    out_of_order(store.append(generation(1), NOW_MS).unwrap_err(), 2, 1);
    out_of_order(store.append(generation(3), NOW_MS).unwrap_err(), 2, 3);
    store.append(generation(2), NOW_MS).unwrap();
    let other = Payload::Admission(Admission {
        command_id: "another-command".to_owned(),
        generation: 1,
        ..admission.clone()
    });
    store.append(other, NOW_MS).unwrap();
    assert_eq!(store.records().unwrap().len(), 3);
    drop(store);
    assert_eq!(
        lockdown(&temp),
        None,
        "a refused append leaves the chain whole"
    );
}

#[test]
fn an_edited_record_is_record_altered_at_its_number() {
    let temp = filled("edited");
    edit_row(&temp, 3, "/payload/policy", Value::from("allow_scoped"));
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::RecordAltered, Some(3)))
    );
}

#[test]
fn a_record_rewritten_to_other_bytes_of_the_same_value_still_verifies() {
    // The code covers the record's canonical bytes, not the row's spelling of them.
    let temp = filled("respelled");
    let value = row_json(&temp, 2);
    temp.raw()
        .execute(
            "UPDATE policy_records SET record_json = ?1 WHERE seq = 2",
            [serde_json::to_string_pretty(&value).unwrap()],
        )
        .unwrap();
    assert_eq!(lockdown(&temp), None);
}

#[test]
fn a_deleted_record_is_chain_broken_where_the_gap_is() {
    let temp = filled("deleted");
    raw_update(&temp, "DELETE FROM policy_records WHERE seq = 2");
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::ChainBroken, Some(3)))
    );
}

#[test]
fn reordered_records_are_caught() {
    // Swapping two rows' sequence numbers puts their records out of order.
    let temp = filled("reordered");
    raw_update(
        &temp,
        "UPDATE policy_records SET seq = 99 WHERE seq = 2;
         UPDATE policy_records SET seq = 2 WHERE seq = 3;
         UPDATE policy_records SET seq = 3 WHERE seq = 99;",
    );
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::ChainBroken, Some(3)))
    );
    // Swapping two records' payloads keeps the order and breaks the codes.
    let temp = filled("swapped");
    let (second, third) = (
        row_json(&temp, 2)["payload"].clone(),
        row_json(&temp, 3)["payload"].clone(),
    );
    edit_row(&temp, 2, "/payload", third);
    edit_row(&temp, 3, "/payload", second);
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::RecordAltered, Some(2)))
    );
}

#[test]
fn an_inserted_record_without_the_key_is_record_altered() {
    let temp = filled("inserted");
    let last = row_json(&temp, 4);
    let mut forged = last.clone();
    forged["seq"] = Value::from(5);
    forged["previous_hash"] = Value::from(record_hash(&last));
    forged["mac"] = Value::from("A".repeat(43));
    temp.raw()
        .execute(
            "INSERT INTO policy_records (chain_id, seq, record_hash, record_json)
             VALUES (1, 5, ?1, ?2)",
            (record_hash(&forged), forged.to_string()),
        )
        .unwrap();
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::RecordAltered, Some(5)))
    );
}

#[test]
fn a_store_rolled_back_behind_the_head_is_head_behind() {
    let temp = TempSupport::new("rolled-back");
    let mut store = open(&temp);
    let payloads = fixture_payloads();
    for payload in &payloads[..3] {
        store.append(payload.clone(), NOW_MS).unwrap();
    }
    drop(store);
    // A copy of the store as it was after record 3, restored after record 4 was appended.
    let copy = temp.path.join("copy.db");
    temp.raw()
        .execute("VACUUM INTO ?1", [copy.to_str().unwrap()])
        .unwrap();
    let mut store = open(&temp);
    store.append(payloads[3].clone(), NOW_MS).unwrap();
    drop(store);
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", temp.db().display()));
    }
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(&copy, temp.db()).unwrap();
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::HeadBehind, Some(4)))
    );
}

#[test]
fn a_removed_store_is_head_behind_and_never_a_fresh_chain() {
    let temp = filled("removed");
    let key = temp.memory.get(KeyItem::Key);
    fs::remove_dir_all(temp.store_dir()).unwrap();
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::HeadBehind, Some(4)))
    );
    assert_eq!(
        temp.memory.get(KeyItem::Key),
        key,
        "no key replaced the old one"
    );
}

#[test]
fn a_deleted_key_is_lockdown_and_no_new_key_is_created_over_records() {
    let temp = filled("key-deleted");
    temp.memory.remove(KeyItem::Key);
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::KeyMissing, None))
    );
    assert_eq!(temp.memory.get(KeyItem::Key), None);
    // The head alone also proves a chain existed: a store with no record gets no key either.
    fs::remove_dir_all(temp.store_dir()).unwrap();
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::KeyMissing, None))
    );
    assert_eq!(temp.memory.get(KeyItem::Key), None);
}

#[test]
fn a_replaced_key_is_record_altered_at_the_first_record() {
    let temp = filled("key-replaced");
    temp.memory.set(KeyItem::Key, &[9; 32]);
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::RecordAltered, Some(1)))
    );
}

#[test]
fn an_item_that_would_need_a_person_is_key_unreadable() {
    let temp = filled("unreadable");
    let unreadable = Some(Lockdown::at(LockdownCause::KeyUnreadable, None));
    temp.memory.set_unreadable(KeyItem::Key, true);
    assert_eq!(lockdown(&temp), unreadable);
    temp.memory.set_unreadable(KeyItem::Key, false);
    temp.memory.set_unreadable(KeyItem::Head, true);
    assert_eq!(lockdown(&temp), unreadable);
    temp.memory.set_unreadable(KeyItem::Head, false);
    temp.memory.set(KeyItem::Head, b"not a head");
    assert_eq!(lockdown(&temp), unreadable);
    temp.memory.set(KeyItem::Key, &[1; 16]);
    assert_eq!(lockdown(&temp), unreadable);
}

#[test]
fn a_deleted_head_is_head_behind() {
    let temp = filled("head-deleted");
    temp.memory.remove(KeyItem::Head);
    assert_eq!(
        lockdown(&temp),
        Some(Lockdown::at(LockdownCause::HeadBehind, Some(4)))
    );
}

#[test]
fn nothing_appends_in_lockdown_and_the_lockdown_lasts_while_the_store_is_open() {
    let temp = filled("locked");
    let mut store = open(&temp);
    assert_eq!(store.integrity(), Integrity::Verified);
    let original = row_json(&temp, 1);
    // Tampering while the store is open is caught by the next transaction that verifies.
    edit_row(
        &temp,
        1,
        "/recorded_at",
        Value::from("2026-03-02T09:01:31Z"),
    );
    let expected = Lockdown::at(LockdownCause::RecordAltered, Some(1));
    let refused = store
        .append(
            Payload::Admission(Admission {
                generation: 2,
                ..fixture_admission()
            }),
            NOW_MS,
        )
        .unwrap_err();
    assert!(
        matches!(refused, StoreError::Lockdown(l) if l == expected),
        "{refused}"
    );
    assert_eq!(store.integrity(), Integrity::Lockdown(expected));
    assert!(
        store.records().unwrap().is_empty(),
        "a chain in lockdown names nothing"
    );
    assert_eq!(
        store
            .current_admission(&fixture_admission().command_id)
            .unwrap(),
        None
    );
    let writes = temp.memory.writes();
    // Putting the record back does not end the lockdown of this store, and nothing appends.
    temp.raw()
        .execute(
            "UPDATE policy_records SET record_json = ?1 WHERE seq = 1",
            [original.to_string()],
        )
        .unwrap();
    assert_eq!(store.verify().unwrap(), Integrity::Lockdown(expected));
    assert!(matches!(
        store
            .append(fixture_payloads()[0].clone(), NOW_MS)
            .unwrap_err(),
        StoreError::Lockdown(_)
    ));
    assert_eq!(temp.memory.writes(), writes, "no head was written");
    assert_eq!(record_count(&temp), 4);
}

#[test]
fn a_head_that_cannot_be_written_appends_nothing() {
    let temp = filled("head-refused");
    let mut store = open(&temp);
    temp.memory.set_failing_writes(true);
    let refused = store
        .append(
            Payload::Admission(Admission {
                generation: 2,
                ..fixture_admission()
            }),
            NOW_MS,
        )
        .unwrap_err();
    assert!(matches!(refused, StoreError::KeyStore(_)), "{refused}");
    assert_eq!(store.records().unwrap().len(), 4);
    assert_eq!(record_count(&temp), 4);
    temp.memory.set_failing_writes(false);
    drop(store);
    assert_eq!(lockdown(&temp), None);
}

#[test]
fn the_append_points_are_the_registrys() {
    let registry = spec_json("storage/crash-points.json").unwrap();
    let listed: Vec<&str> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["transaction"] == "append")
        .map(|point| point["point"].as_str().unwrap())
        .collect();
    let known: Vec<&str> = AppendPoint::ALL
        .iter()
        .map(|point| point.as_str())
        .collect();
    assert_eq!(listed, known, "the points are the registry's, in its order");
}

/// Every point of the `append` transaction: the append stops there, the store is opened again
/// as a restarted runtime opens it, and the test checks what the registry says it finds and
/// what holds.
#[test]
fn every_append_crash_point_leaves_what_the_registry_says() {
    for point in AppendPoint::ALL {
        let temp = filled(&point.as_str().replace('.', "-"));
        let mut store = open(&temp);
        let decision = Payload::Admission(Admission {
            generation: 2,
            ..fixture_admission()
        });
        let stopped = store
            .append_decision_at(vec![decision], &[], None, NOW_MS, &mut |at| at == point)
            .unwrap_err();
        assert!(
            matches!(stopped, StoreError::AppendCrashed(p) if p == point),
            "{stopped}"
        );
        drop(store);
        let reopened = open(&temp);
        let records = reopened.records().unwrap().len();
        match point {
            AppendPoint::AfterRecord => {
                // None of the decision's records: the chain verifies and the decision was not
                // made.
                assert_eq!(reopened.integrity(), Integrity::Verified, "{point:?}");
                assert_eq!(records, 4);
                assert_eq!(head(&temp.memory).seq, 4);
            }
            AppendPoint::AfterHead => {
                // The keychain head is ahead of the store: lockdown, which only a person settles.
                assert_eq!(
                    reopened.integrity(),
                    Integrity::Lockdown(Lockdown::at(LockdownCause::HeadBehind, Some(5)))
                );
                assert_eq!(records, 0, "a chain in lockdown names nothing");
                assert_eq!(record_count(&temp), 4);
            }
            AppendPoint::AfterCommit => {
                assert_eq!(reopened.integrity(), Integrity::Verified, "{point:?}");
                assert_eq!(records, 5);
                assert_eq!(head(&temp.memory).seq, 5);
            }
        }
    }
}

#[test]
fn a_presence_challenge_is_consumed_by_the_append_that_names_it() {
    use overcoil_store::chain::ChallengeRow;
    let temp = TempSupport::new("challenges");
    let mut store = open(&temp);
    let row = ChallengeRow {
        challenge: "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY".to_owned(),
        decision_fingerprint: "5".repeat(64),
        issued_at: NOW_MS,
        expires_at: NOW_MS + 120_000,
        consumed: false,
        run_id: None,
    };
    store.issue_challenge(&row).unwrap();
    assert_eq!(store.challenge(&row.challenge).unwrap(), Some(row.clone()));
    assert_eq!(store.challenge("never-issued").unwrap(), None);
    // The store refuses a value it already holds, since the runtime draws every value fresh.
    assert!(matches!(
        store.issue_challenge(&row).unwrap_err(),
        StoreError::Sqlite(_)
    ));

    let admission = Payload::Admission(fixture_admission());
    // A challenge the store never issued appends nothing.
    assert!(matches!(
        store
            .append_consuming(admission.clone(), Some("never-issued"), NOW_MS)
            .unwrap_err(),
        StoreError::ChallengeUnavailable { used: false }
    ));
    assert!(store.records().unwrap().is_empty());

    let record = store
        .append_consuming(admission.clone(), Some(&row.challenge), NOW_MS)
        .unwrap();
    assert_eq!(record.seq, 1);
    let consumed = store.challenge(&row.challenge).unwrap().unwrap();
    assert!(consumed.consumed);
    let raw = temp.raw();
    let (chain_id, seq): (i64, i64) = raw
        .query_row(
            "SELECT consumed_by_chain_id, consumed_by_seq FROM presence_challenges WHERE challenge = ?1",
            [&row.challenge],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((chain_id, seq), (record.chain_id, 1));

    // A consumed challenge never authorizes a second record, and the refused append writes
    // nothing: the next generation is still what it was.
    let mut next = fixture_admission();
    next.generation = 2;
    assert!(matches!(
        store
            .append_consuming(Payload::Admission(next), Some(&row.challenge), NOW_MS)
            .unwrap_err(),
        StoreError::ChallengeUnavailable { used: true }
    ));
    assert_eq!(store.records().unwrap().len(), 1);
}

#[test]
fn a_review_note_is_kept_per_revision_and_replaced_on_a_second_rejection() {
    use overcoil_store::reviews::ReviewNote;
    let temp = TempSupport::new("notes");
    let mut store = open(&temp);
    assert!(store.review_notes().unwrap().is_empty());
    let note = ReviewNote {
        command_id: "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b".to_owned(),
        full_file_revision: "a".repeat(64),
        note: "Print two words.".to_owned(),
        recorded_at: NOW_MS,
    };
    store.record_review_note(&note).unwrap();
    let later = ReviewNote {
        note: "Print three words.".to_owned(),
        recorded_at: NOW_MS + 1,
        ..note.clone()
    };
    store.record_review_note(&later).unwrap();
    let other_revision = ReviewNote {
        full_file_revision: "b".repeat(64),
        ..note.clone()
    };
    store.record_review_note(&other_revision).unwrap();
    let notes = store.review_notes().unwrap();
    assert_eq!(notes, vec![later, other_revision]);
    assert!(
        store.records().unwrap().is_empty(),
        "a rejection appends no record"
    );
}

#[test]
fn a_store_with_no_keychain_opens_in_lockdown() {
    use overcoil_store::keys::UnavailableKeyStore;
    let temp = TempSupport::new("no-keychain");
    let store = Store::open(
        &temp.path,
        &Migrations::builtin(),
        &OPTIONS,
        Arc::new(UnavailableKeyStore),
    )
    .unwrap();
    assert_eq!(
        store.integrity(),
        Integrity::Lockdown(Lockdown::at(LockdownCause::KeyUnreadable, None))
    );
    assert!(store.commitment_key().is_none());
}
