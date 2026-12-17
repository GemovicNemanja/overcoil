//! The keychain items Overcoil keeps, behind the interface the platform implements
//! (`spec/storage/layout.md`, the keychain): the chain key and head (`spec/policy/chain.md`), and
//! one item per secret slot holding the slot's value (`ARCHITECTURE.md` section 8.4).
//!
//! The store is the only code that reads or writes them, and only through [`KeyStore`]. The
//! macOS keychain is one implementation, which the runtime supplies; [`MemoryKeyStore`] is the
//! in-memory one every test uses, so no test reaches a real keychain.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Mutex, PoisonError};

/// The length of the chain key in bytes: 256 bits.
pub const KEY_BYTES: usize = 32;

/// The two keychain items the chain needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyItem {
    /// The chain key: 32 bytes.
    Key,
    /// The chain head: the canonical bytes of `record.schema.json`'s `head`.
    Head,
}

impl KeyItem {
    /// A name for the item, which an adapter may use as its account name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Head => "head",
        }
    }
}

/// A keychain operation that did not complete: the item is present and could not be read
/// without asking a person, the platform refused, or the keychain could not be reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyStoreError {
    pub item: KeyItem,
    /// What the platform reported, such as a status code. Never an item's content.
    pub detail: String,
}

impl fmt::Display for KeyStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the chain {} item: {}", self.item.as_str(), self.detail)
    }
}

impl std::error::Error for KeyStoreError {}

/// A secret slot's value. It never appears in `Debug` output, a log line or an error; only the
/// run it is resolved for, and the redaction of that run's output, read it.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The value, for the environment of the run it resolves for and for its redaction.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue(..)")
    }
}

/// Why a secret slot's item could not be read, written or deleted: `spec/protocol/errors.json`'s
/// `secret_unavailable` reasons other than `slot_missing`, which is an absent item or row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretFailure {
    /// The keychain would need a person, is locked, or refused the item.
    Locked,
    /// There is no keychain to reach.
    Missing,
}

impl SecretFailure {
    /// The registry's `details.reason` value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Locked => "keychain_locked",
            Self::Missing => "keychain_missing",
        }
    }
}

/// A secret slot's keychain operation that did not complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretStoreError {
    pub failure: SecretFailure,
    /// What the platform reported, such as a status code. Never the value.
    pub detail: String,
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.failure.as_str(), self.detail)
    }
}

impl std::error::Error for SecretStoreError {}

/// Where the chain key and head, and each secret slot's value, live. Every call is
/// non-interactive: an implementation never waits for a person, and a lookup that would need one
/// is an error (`spec/policy/gates.md`, keychain reads on a dispatch path).
pub trait KeyStore: Send + Sync {
    /// The item's bytes, or none when the item does not exist.
    fn read(&self, item: KeyItem) -> Result<Option<Vec<u8>>, KeyStoreError>;

    /// Creates the item, or replaces its bytes when it exists.
    fn write(&self, item: KeyItem, bytes: &[u8]) -> Result<(), KeyStoreError>;

    /// A secret slot's value, or none when its item does not exist.
    fn read_secret(&self, slot: &str) -> Result<Option<SecretValue>, SecretStoreError>;

    /// Creates a secret slot's item, or replaces its value when it exists.
    fn write_secret(&self, slot: &str, value: &SecretValue) -> Result<(), SecretStoreError>;

    /// Deletes a secret slot's item when it exists.
    fn delete_secret(&self, slot: &str) -> Result<(), SecretStoreError>;
}

/// A chain key. Its bytes never appear in `Debug` output, a log line or an error.
#[derive(Clone, PartialEq, Eq)]
pub struct ChainKey([u8; KEY_BYTES]);

impl ChainKey {
    pub const fn from_bytes(bytes: [u8; KEY_BYTES]) -> Self {
        Self(bytes)
    }

    /// The key's bytes, for the codes the store computes and the commitments the runtime
    /// computes under the same key (`spec/policy/dispatch.md`).
    pub const fn as_bytes(&self) -> &[u8; KEY_BYTES] {
        &self.0
    }
}

impl fmt::Debug for ChainKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChainKey(..)")
    }
}

/// A key store held in memory, for tests. A test can remove an item, make one unreadable or
/// make writes fail, which is how it reaches every lockdown cause without a keychain; the same
/// switches reach every way a secret slot can fail to resolve or to be set.
#[derive(Debug, Default)]
pub struct MemoryKeyStore {
    state: Mutex<MemoryState>,
}

#[derive(Debug, Default)]
struct MemoryState {
    items: BTreeMap<KeyItem, Vec<u8>>,
    unreadable: BTreeSet<KeyItem>,
    failing_writes: bool,
    writes: u64,
    secrets: BTreeMap<String, SecretValue>,
    secret_failure: Option<SecretFailure>,
    refused_secret_writes: BTreeSet<String>,
}

impl MemoryKeyStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, MemoryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The item's bytes as held, whether or not a read would succeed.
    pub fn get(&self, item: KeyItem) -> Option<Vec<u8>> {
        self.state().items.get(&item).cloned()
    }

    /// Replaces the item's bytes, as a program that edits the keychain would.
    pub fn set(&self, item: KeyItem, bytes: &[u8]) {
        self.state().items.insert(item, bytes.to_vec());
    }

    /// Deletes the item.
    pub fn remove(&self, item: KeyItem) {
        self.state().items.remove(&item);
    }

    /// Makes reads of a present item fail, as a lookup that would need a person does.
    pub fn set_unreadable(&self, item: KeyItem, unreadable: bool) {
        let mut state = self.state();
        if unreadable {
            state.unreadable.insert(item);
        } else {
            state.unreadable.remove(&item);
        }
    }

    /// Makes every write fail.
    pub fn set_failing_writes(&self, failing: bool) {
        self.state().failing_writes = failing;
    }

    /// How many writes succeeded.
    pub fn writes(&self) -> u64 {
        self.state().writes
    }

    /// A secret slot's value as held, whether or not a read would succeed.
    pub fn secret(&self, slot: &str) -> Option<SecretValue> {
        self.state().secrets.get(slot).cloned()
    }

    /// The slots that have an item, in name order.
    pub fn secret_slots(&self) -> Vec<String> {
        self.state().secrets.keys().cloned().collect()
    }

    /// Replaces a slot's item, as another program editing the keychain would.
    pub fn set_secret(&self, slot: &str, value: &str) {
        self.state()
            .secrets
            .insert(slot.to_owned(), SecretValue::new(value.to_owned()));
    }

    /// Deletes a slot's item.
    pub fn remove_secret(&self, slot: &str) {
        self.state().secrets.remove(slot);
    }

    /// Makes every secret read, write and deletion fail this way, or none.
    pub fn set_secret_failure(&self, failure: Option<SecretFailure>) {
        self.state().secret_failure = failure;
    }

    /// Makes writes of one slot's item fail as a locked keychain refuses them, or succeed again.
    pub fn set_refused_secret_write(&self, slot: &str, refused: bool) {
        let mut state = self.state();
        if refused {
            state.refused_secret_writes.insert(slot.to_owned());
        } else {
            state.refused_secret_writes.remove(slot);
        }
    }
}

impl KeyStore for MemoryKeyStore {
    fn read(&self, item: KeyItem) -> Result<Option<Vec<u8>>, KeyStoreError> {
        let state = self.state();
        match state.items.get(&item) {
            Some(_) if state.unreadable.contains(&item) => Err(KeyStoreError {
                item,
                detail: "the lookup would need a person".to_owned(),
            }),
            found => Ok(found.cloned()),
        }
    }

    fn write(&self, item: KeyItem, bytes: &[u8]) -> Result<(), KeyStoreError> {
        let mut state = self.state();
        if state.failing_writes {
            return Err(KeyStoreError {
                item,
                detail: "the write was refused".to_owned(),
            });
        }
        state.items.insert(item, bytes.to_vec());
        state.writes += 1;
        Ok(())
    }

    fn read_secret(&self, slot: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        let state = self.state();
        memory_failure(state.secret_failure)?;
        Ok(state.secrets.get(slot).cloned())
    }

    fn write_secret(&self, slot: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        let mut state = self.state();
        memory_failure(state.secret_failure)?;
        if state.refused_secret_writes.contains(slot) {
            memory_failure(Some(SecretFailure::Locked))?;
        }
        state.secrets.insert(slot.to_owned(), value.clone());
        Ok(())
    }

    fn delete_secret(&self, slot: &str) -> Result<(), SecretStoreError> {
        let mut state = self.state();
        memory_failure(state.secret_failure)?;
        state.secrets.remove(slot);
        Ok(())
    }
}

fn memory_failure(failure: Option<SecretFailure>) -> Result<(), SecretStoreError> {
    match failure {
        Some(failure) => Err(SecretStoreError {
            failure,
            detail: "the in-memory keychain was told to fail".to_owned(),
        }),
        None => Ok(()),
    }
}

fn no_keychain() -> SecretStoreError {
    SecretStoreError {
        failure: SecretFailure::Missing,
        detail: "this platform has no keychain".to_owned(),
    }
}

/// The key store of a platform with no keychain: every read and write fails, so a store opened
/// with it is in lockdown with `key_unreadable` and nothing dispatches.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnavailableKeyStore;

impl KeyStore for UnavailableKeyStore {
    fn read(&self, item: KeyItem) -> Result<Option<Vec<u8>>, KeyStoreError> {
        Err(KeyStoreError {
            item,
            detail: "this platform has no keychain".to_owned(),
        })
    }

    fn write(&self, item: KeyItem, _bytes: &[u8]) -> Result<(), KeyStoreError> {
        Err(KeyStoreError {
            item,
            detail: "this platform has no keychain".to_owned(),
        })
    }

    fn read_secret(&self, _slot: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        Err(no_keychain())
    }

    fn write_secret(&self, _slot: &str, _value: &SecretValue) -> Result<(), SecretStoreError> {
        Err(no_keychain())
    }

    fn delete_secret(&self, _slot: &str) -> Result<(), SecretStoreError> {
        Err(no_keychain())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_store_reaches_every_state_a_keychain_can_be_in() {
        let keys = MemoryKeyStore::new();
        assert_eq!(keys.read(KeyItem::Key).unwrap(), None);
        keys.write(KeyItem::Key, &[1; KEY_BYTES]).unwrap();
        assert_eq!(keys.read(KeyItem::Key).unwrap(), Some(vec![1; KEY_BYTES]));
        keys.set_unreadable(KeyItem::Key, true);
        assert!(keys.read(KeyItem::Key).is_err());
        assert_eq!(
            keys.read(KeyItem::Head).unwrap(),
            None,
            "only a present item is unreadable"
        );
        keys.set_failing_writes(true);
        assert!(keys.write(KeyItem::Head, b"{}").is_err());
        assert_eq!(keys.writes(), 1);
        keys.remove(KeyItem::Key);
        assert_eq!(keys.read(KeyItem::Key).unwrap(), None);
    }

    #[test]
    fn the_memory_store_holds_secret_slots_apart_from_the_chain_items() {
        let keys = MemoryKeyStore::new();
        let value = SecretValue::new("fake-value-1".to_owned());
        assert_eq!(keys.read_secret("fake_slot").unwrap(), None);
        keys.write_secret("fake_slot", &value).unwrap();
        assert_eq!(keys.read_secret("fake_slot").unwrap(), Some(value));
        assert_eq!(keys.read(KeyItem::Key).unwrap(), None);
        assert_eq!(keys.writes(), 0, "a slot is not a chain item");
        keys.set_secret_failure(Some(SecretFailure::Locked));
        assert_eq!(
            keys.read_secret("fake_slot").unwrap_err().failure,
            SecretFailure::Locked
        );
        keys.set_secret_failure(None);
        keys.delete_secret("fake_slot").unwrap();
        keys.delete_secret("fake_slot").unwrap();
        assert_eq!(keys.secret_slots(), Vec::<String>::new());
        assert_eq!(
            UnavailableKeyStore
                .read_secret("fake_slot")
                .unwrap_err()
                .failure,
            SecretFailure::Missing
        );
    }

    #[test]
    fn a_secret_value_never_prints() {
        let value = SecretValue::new("fake-value-2".to_owned());
        assert_eq!(format!("{value:?}"), "SecretValue(..)");
        assert_eq!(value.expose(), "fake-value-2");
    }

    #[test]
    fn a_key_never_prints_its_bytes() {
        assert_eq!(
            format!("{:?}", ChainKey::from_bytes([7; KEY_BYTES])),
            "ChainKey(..)"
        );
        assert!(UnavailableKeyStore.read(KeyItem::Key).is_err());
    }
}
