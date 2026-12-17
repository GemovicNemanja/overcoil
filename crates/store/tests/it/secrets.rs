//! Secret slots through a real store and the in-memory keychain (`spec/policy/decisions.md`,
//! secret slots; `spec/storage/transactions.md`, secret slots): a set writes the item and then
//! the row, a refused keychain write commits nothing, a removal deletes the row and then the
//! item, a slot resolves only when both are there, and no value reaches the database file.

use crate::support;

use overcoil_store::keys::{SecretFailure, SecretValue};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::secrets::{SecretError, SecretSlotRow, Unresolved};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE: &str = "fake-secret-value-3b9e0d";
    pub const ROTATED: &str = "fake-rotated-value-71c4aa";

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub fn value(text: &str) -> SecretValue {
        SecretValue::new(text.to_owned())
    }

    /// Whether any file under the support directory holds `needle`.
    pub fn stored_anywhere(temp: &TempSupport, needle: &str) -> bool {
        fn walk(dir: &std::path::Path, needle: &[u8]) -> bool {
            std::fs::read_dir(dir).unwrap().any(|entry| {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, needle)
                } else {
                    std::fs::read(&path)
                        .unwrap()
                        .windows(needle.len())
                        .any(|window| window == needle)
                }
            })
        }
        walk(&temp.path, needle.as_bytes())
    }
}

use helpers::*;

#[test]
fn a_slot_is_created_rotated_resolved_and_removed() {
    let temp = TempSupport::new("secrets");
    let mut store = open(&temp);
    assert_eq!(store.secret_slots().unwrap(), []);
    assert_eq!(
        store.resolve_secret("fake_token").unwrap_err(),
        Unresolved::SlotMissing
    );

    let set = store
        .set_secret("fake_token", &value(FAKE), None, NOW_MS)
        .unwrap();
    assert!(!set.replaced);
    assert_eq!(
        set.row,
        SecretSlotRow {
            slot: "fake_token".to_owned(),
            created_at: NOW_MS,
            rotated_at: NOW_MS
        }
    );
    assert_eq!(store.resolve_secret("fake_token").unwrap(), value(FAKE));

    let rotated = store
        .set_secret("fake_token", &value(ROTATED), None, NOW_MS + 5)
        .unwrap();
    assert!(rotated.replaced);
    assert_eq!(
        (rotated.row.created_at, rotated.row.rotated_at),
        (NOW_MS, NOW_MS + 5)
    );
    assert_eq!(store.resolve_secret("fake_token").unwrap(), value(ROTATED));
    assert_eq!(store.secret_slots().unwrap(), [rotated.row]);

    let removed = store
        .remove_secret("fake_token", None, NOW_MS)
        .unwrap()
        .unwrap();
    assert!(removed.item.is_ok());
    assert_eq!(temp.memory.secret("fake_token"), None);
    assert_eq!(store.secret_slots().unwrap(), []);
    assert!(
        store
            .remove_secret("fake_token", None, NOW_MS)
            .unwrap()
            .is_none()
    );
}

/// Every value the store was handed lives only in the keychain: the database file, its journal
/// and the store directory hold neither the current nor the replaced one.
#[test]
fn no_value_reaches_the_store_files() {
    let temp = TempSupport::new("secrets-bytes");
    let mut store = open(&temp);
    store
        .set_secret("fake_token", &value(FAKE), None, NOW_MS)
        .unwrap();
    store
        .set_secret("fake_token", &value(ROTATED), None, NOW_MS + 1)
        .unwrap();
    store
        .set_secret("fake_other", &value(FAKE), None, NOW_MS + 2)
        .unwrap();
    store
        .remove_secret("fake_other", None, NOW_MS)
        .unwrap()
        .unwrap();
    drop(store);
    assert!(
        stored_anywhere(&temp, "fake_token"),
        "the slot name is stored"
    );
    assert!(!stored_anywhere(&temp, FAKE));
    assert!(!stored_anywhere(&temp, ROTATED));
}

/// A keychain that refuses the write leaves no row, and a slot that already had one keeps it
/// and its value unchanged.
#[test]
fn a_refused_keychain_write_commits_nothing() {
    let temp = TempSupport::new("secrets-refused");
    let mut store = open(&temp);
    temp.memory.set_secret_failure(Some(SecretFailure::Locked));
    let refused = store
        .set_secret("fake_token", &value(FAKE), None, NOW_MS)
        .unwrap_err();
    assert!(
        matches!(&refused, SecretError::Keychain(error) if error.failure == SecretFailure::Locked),
        "{refused:?}"
    );
    assert!(!format!("{refused:?}").contains(FAKE));
    assert_eq!(store.secret_slots().unwrap(), []);

    temp.memory.set_secret_failure(None);
    let set = store
        .set_secret("fake_token", &value(FAKE), None, NOW_MS)
        .unwrap();
    temp.memory.set_secret_failure(Some(SecretFailure::Missing));
    assert!(
        store
            .set_secret("fake_token", &value(ROTATED), None, NOW_MS + 1)
            .is_err()
    );
    temp.memory.set_secret_failure(None);
    assert_eq!(store.secret_slots().unwrap(), [set.row]);
    assert_eq!(store.resolve_secret("fake_token").unwrap(), value(FAKE));
}

/// The row is the authority: an item no row names doesn't resolve, a row whose item is gone is
/// `slot_missing`, and a keychain that can't be read reports why.
#[test]
fn a_slot_resolves_only_with_its_row_and_its_item() {
    let temp = TempSupport::new("secrets-resolve");
    let mut store = open(&temp);
    temp.memory.set_secret("fake_orphan", FAKE);
    assert_eq!(
        store.resolve_secret("fake_orphan").unwrap_err(),
        Unresolved::SlotMissing
    );

    store
        .set_secret("fake_token", &value(FAKE), None, NOW_MS)
        .unwrap();
    temp.memory.set_secret_failure(Some(SecretFailure::Locked));
    let locked = store.resolve_secret("fake_token").unwrap_err();
    assert_eq!(locked.reason(), "keychain_locked");
    temp.memory.set_secret_failure(Some(SecretFailure::Missing));
    assert_eq!(
        store.resolve_secret("fake_token").unwrap_err().reason(),
        "keychain_missing"
    );
    temp.memory.set_secret_failure(None);
    temp.memory.remove_secret("fake_token");
    assert_eq!(
        store.resolve_secret("fake_token").unwrap_err().reason(),
        "slot_missing"
    );

    // A removal whose item deletion is refused still removes the row, so the slot no longer
    // resolves; the next set replaces the item it left.
    store
        .set_secret("fake_token", &value(FAKE), None, NOW_MS + 1)
        .unwrap();
    temp.memory.set_secret_failure(Some(SecretFailure::Locked));
    let removed = store
        .remove_secret("fake_token", None, NOW_MS)
        .unwrap()
        .unwrap();
    assert!(removed.item.is_err());
    temp.memory.set_secret_failure(None);
    assert_eq!(temp.memory.secret("fake_token"), Some(value(FAKE)));
    assert_eq!(
        store.resolve_secret("fake_token").unwrap_err(),
        Unresolved::SlotMissing
    );
    let again = store
        .set_secret("fake_token", &value(ROTATED), None, NOW_MS + 2)
        .unwrap();
    assert!(!again.replaced, "no row named the slot");
    assert_eq!(store.resolve_secret("fake_token").unwrap(), value(ROTATED));
}

/// A secret decision appends no record, so the transaction that commits its row consumes its
/// presence challenge with `consumed_at` (`spec/storage/schema.md`, presence challenges): the
/// challenge reads as consumed afterwards, and a second decision with it changes nothing, the
/// keychain item of a set aside, which the runtime checks the challenge before writing.
#[test]
fn a_secret_decision_consumes_its_challenge_with_its_row() {
    use overcoil_store::chain::{ChallengeRow, StoreError};
    let temp = TempSupport::new("secrets-challenge");
    let mut store = open(&temp);
    for challenge in ["fake-set-challenge", "fake-remove-challenge"] {
        store
            .issue_challenge(&ChallengeRow {
                challenge: challenge.to_owned(),
                decision_fingerprint: "0".repeat(64),
                issued_at: NOW_MS,
                expires_at: NOW_MS + 120_000,
                consumed: false,
                run_id: None,
            })
            .unwrap();
    }
    let set = store
        .set_secret(
            "fake_token",
            &value(FAKE),
            Some("fake-set-challenge"),
            NOW_MS + 1,
        )
        .unwrap();
    assert!(
        store
            .challenge("fake-set-challenge")
            .unwrap()
            .unwrap()
            .consumed
    );
    let consumed_at: Option<i64> = temp
        .raw()
        .query_row(
            "SELECT consumed_at FROM presence_challenges WHERE challenge = 'fake-set-challenge'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(consumed_at, Some(NOW_MS + 1));
    let again = store.set_secret(
        "fake_token",
        &value(ROTATED),
        Some("fake-set-challenge"),
        NOW_MS + 2,
    );
    assert!(matches!(
        again,
        Err(SecretError::Store(StoreError::ChallengeUnavailable {
            used: true
        }))
    ));
    assert_eq!(store.secret_slot("fake_token").unwrap(), Some(set.row));
    let unknown = store.remove_secret("fake_token", Some("fake-never-issued"), NOW_MS + 3);
    assert!(matches!(
        unknown,
        Err(StoreError::ChallengeUnavailable { used: false })
    ));
    assert!(store.secret_slot("fake_token").unwrap().is_some(), "kept");
    store
        .remove_secret("fake_token", Some("fake-remove-challenge"), NOW_MS + 4)
        .unwrap()
        .unwrap();
    assert!(
        store
            .challenge("fake-remove-challenge")
            .unwrap()
            .unwrap()
            .consumed
    );
    assert!(store.secret_slot("fake_token").unwrap().is_none());
    assert!(!stored_anywhere(&temp, FAKE) && !stored_anywhere(&temp, ROTATED));
}
