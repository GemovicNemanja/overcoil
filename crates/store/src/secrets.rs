//! Secret slots (`ARCHITECTURE.md` section 8.4): the `secret_slots` row names a slot, and the keychain
//! item behind [`crate::keys::KeyStore`] holds its value. The store never holds a value, in any
//! form (`spec/storage/layout.md`, never persisted).
//!
//! The row is the authority (`spec/storage/transactions.md`, secret slots): a slot resolves only
//! when a row names it and the keychain holds its item. Setting writes the item before the row,
//! and removing deletes the row before the item, so a crash between the two leaves at most an
//! item no row names, which nothing reads and the next set replaces.

use rusqlite::{OptionalExtension, TransactionBehavior};

use crate::chain::StoreError;
use crate::keys::{SecretFailure, SecretStoreError, SecretValue};
use crate::open::Store;

/// A slot the store holds: its name, when it was created and when its value was last set, in
/// Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSlotRow {
    pub slot: String,
    pub created_at: i64,
    pub rotated_at: i64,
}

/// What setting a slot did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretSet {
    pub row: SecretSlotRow,
    /// Whether the store already held the slot, whose value this set replaced.
    pub replaced: bool,
}

/// Why setting or removing a slot did not complete.
#[derive(Debug)]
pub enum SecretError {
    /// The keychain refused the item; nothing was committed.
    Keychain(SecretStoreError),
    Store(StoreError),
}

impl From<StoreError> for SecretError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<rusqlite::Error> for SecretError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(StoreError::from(error))
    }
}

/// The client's request a save of several slots answers, and for a secret import, the entries
/// that gave no value, as JSON text, which the request keeps once decided.
#[derive(Debug, Clone, Copy)]
pub struct Answered<'a> {
    pub request_id: &'a str,
    pub failures_json: Option<&'a str>,
}

/// Why an import saved nothing: the cause, the slot whose keychain item the keychain refused when
/// it refused one, and the slots whose item could not be put back as it was after a refusal
/// partway, an item no decision committed, which the row, the authority, still dates as the
/// person last set it.
#[derive(Debug)]
pub struct ImportRefused {
    pub cause: SecretError,
    pub slot: Option<String>,
    pub not_put_back: Vec<String>,
}

impl From<SecretError> for ImportRefused {
    fn from(cause: SecretError) -> Self {
        Self {
            cause,
            slot: None,
            not_put_back: Vec::new(),
        }
    }
}

/// What removing a slot did. The row is gone; the item's deletion came after the commit, and a
/// refusal there leaves an item no row names.
#[derive(Debug)]
pub struct SecretRemoved {
    pub item: Result<(), SecretStoreError>,
}

/// Why a slot did not resolve for a run: `spec/protocol/errors.json`'s `secret_unavailable`
/// reasons. The value is never part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unresolved {
    /// No row names the slot, or the keychain holds no item for it.
    SlotMissing,
    /// The keychain could not be read without a person, refused the item, or isn't there.
    Keychain(SecretStoreError),
    Store(String),
}

impl Unresolved {
    /// The registry's `details.reason` value; a store failure is reported as the keychain being
    /// locked, since neither says the slot is gone.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::SlotMissing => "slot_missing",
            Self::Keychain(error) => error.failure.as_str(),
            Self::Store(_) => SecretFailure::Locked.as_str(),
        }
    }
}

fn row(slot: String, created_at: i64, rotated_at: i64) -> SecretSlotRow {
    SecretSlotRow {
        slot,
        created_at,
        rotated_at,
    }
}

impl Store {
    /// Every slot the store holds, in name order.
    pub fn secret_slots(&self) -> Result<Vec<SecretSlotRow>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT slot, created_at, rotated_at FROM secret_slots ORDER BY slot")?;
        let rows = statement
            .query_map([], |r| Ok(row(r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One slot, or none when the store doesn't hold it.
    pub fn secret_slot(&self, slot: &str) -> Result<Option<SecretSlotRow>, StoreError> {
        self.conn
            .query_row(
                "SELECT slot, created_at, rotated_at FROM secret_slots WHERE slot = ?1",
                [slot],
                |r| Ok(row(r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(StoreError::from)
    }

    /// Sets a slot's value: the keychain item first, then, in one transaction, the row, created
    /// with both times at `now` or keeping its creation time and taking `now` as its rotation
    /// time, and the consumption of the decision's presence challenge when it carried one
    /// (`spec/storage/transactions.md`, secret slots). The caller checks the challenge's lifetime
    /// and binding before the keychain is written.
    pub fn set_secret(
        &mut self,
        slot: &str,
        value: &SecretValue,
        challenge: Option<&str>,
        now: i64,
    ) -> Result<SecretSet, SecretError> {
        let replaced = self.secret_slot(slot)?.is_some();
        self.keys
            .write_secret(slot, value)
            .map_err(SecretError::Keychain)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(challenge) = challenge {
            Store::consume_without_record(&tx, challenge, now)?;
        }
        tx.execute(
            "INSERT INTO secret_slots (slot, created_at, rotated_at) VALUES (?1, ?2, ?2)
             ON CONFLICT (slot) DO UPDATE SET rotated_at = excluded.rotated_at",
            (slot, now),
        )?;
        tx.commit()?;
        let row = self.secret_slot(slot)?.ok_or_else(|| StoreError::Invalid {
            what: format!("the secret slot {slot} after it was set"),
        })?;
        Ok(SecretSet { row, replaced })
    }

    /// Saves several slots' values as one decision, which answers the client's request
    /// `answering` names (`spec/storage/transactions.md`, secret slots): every item the slots
    /// hold is read first, then each value is written in order, and a refused write puts back
    /// each item written before it, so nothing changes; then, in one transaction, every slot's
    /// row as [`Self::set_secret`] writes it, the request moved to `decided` with any failures it
    /// keeps, and the consumption of the presence challenge when the decision carried one. A
    /// refused commit puts the items back
    /// the same way. The caller checks the challenge's lifetime and binding, and the request,
    /// before the keychain is written.
    pub fn import_secrets(
        &mut self,
        values: &[(String, SecretValue)],
        answering: Answered<'_>,
        challenge: Option<&str>,
        now: i64,
    ) -> Result<Vec<SecretSet>, ImportRefused> {
        let mut before = Vec::with_capacity(values.len());
        for (slot, _) in values {
            let held = self.keys.read_secret(slot).map_err(|error| ImportRefused {
                cause: SecretError::Keychain(error),
                slot: Some(slot.clone()),
                not_put_back: Vec::new(),
            })?;
            let listed = self
                .secret_slot(slot)
                .map_err(|error| ImportRefused::from(SecretError::Store(error)))?
                .is_some();
            before.push((slot.clone(), held, listed));
        }
        for (written, (slot, value)) in values.iter().enumerate() {
            if let Err(error) = self.keys.write_secret(slot, value) {
                return Err(ImportRefused {
                    cause: SecretError::Keychain(error),
                    slot: Some(slot.clone()),
                    not_put_back: self.put_back(&before[..written]),
                });
            }
        }
        if let Err(cause) = self.commit_import(values, answering, challenge, now) {
            return Err(ImportRefused {
                cause,
                slot: None,
                not_put_back: self.put_back(&before),
            });
        }
        before
            .into_iter()
            .map(|(slot, _, replaced)| {
                let row = self
                    .secret_slot(&slot)
                    .map_err(|error| ImportRefused::from(SecretError::Store(error)))?
                    .ok_or_else(|| {
                        ImportRefused::from(SecretError::Store(StoreError::Invalid {
                            what: format!("the secret slot {slot} after it was imported"),
                        }))
                    })?;
                Ok(SecretSet { row, replaced })
            })
            .collect()
    }

    fn commit_import(
        &mut self,
        values: &[(String, SecretValue)],
        answering: Answered<'_>,
        challenge: Option<&str>,
        now: i64,
    ) -> Result<(), SecretError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(challenge) = challenge {
            Store::consume_without_record(&tx, challenge, now)?;
        }
        crate::requests::answer(&tx, answering.request_id, now)?;
        if let Some(failures_json) = answering.failures_json {
            crate::requests::record_failures(&tx, answering.request_id, failures_json)?;
        }
        for (slot, _) in values {
            tx.execute(
                "INSERT INTO secret_slots (slot, created_at, rotated_at) VALUES (?1, ?2, ?2)
                 ON CONFLICT (slot) DO UPDATE SET rotated_at = excluded.rotated_at",
                (slot, now),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts each slot's item back as it was read: its earlier value, or no item. Answers the
    /// slots whose item could not be put back.
    fn put_back(&self, before: &[(String, Option<SecretValue>, bool)]) -> Vec<String> {
        before
            .iter()
            .filter(|(slot, held, _)| {
                let restored = match held {
                    Some(value) => self.keys.write_secret(slot, value),
                    None => self.keys.delete_secret(slot),
                };
                restored.is_err()
            })
            .map(|(slot, _, _)| slot.clone())
            .collect()
    }

    /// Removes a slot: the row and the consumption of the decision's presence challenge, when it
    /// carried one, in one commit, then the keychain item. None when the store doesn't hold the
    /// slot, and then nothing is touched.
    pub fn remove_secret(
        &mut self,
        slot: &str,
        challenge: Option<&str>,
        now: i64,
    ) -> Result<Option<SecretRemoved>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = tx.execute("DELETE FROM secret_slots WHERE slot = ?1", [slot])?;
        if deleted == 0 {
            return Ok(None);
        }
        if let Some(challenge) = challenge {
            Store::consume_without_record(&tx, challenge, now)?;
        }
        tx.commit()?;
        Ok(Some(SecretRemoved {
            item: self.keys.delete_secret(slot),
        }))
    }

    /// A slot's value for one run, through a non-interactive keychain lookup, when a row names
    /// the slot and the keychain holds its item.
    pub fn resolve_secret(&self, slot: &str) -> Result<SecretValue, Unresolved> {
        match self.secret_slot(slot) {
            Ok(Some(_)) => {}
            Ok(None) => return Err(Unresolved::SlotMissing),
            Err(error) => return Err(Unresolved::Store(error.to_string())),
        }
        match self.keys.read_secret(slot) {
            Ok(Some(value)) => Ok(value),
            Ok(None) => Err(Unresolved::SlotMissing),
            Err(error) => Err(Unresolved::Keychain(error)),
        }
    }
}
