//! The commands Stream Deck keys have named (`spec/export/stream-deck.md`, key records): one
//! `key_records` row per command ID, with the principal that first recorded it and when.
//!
//! A record is inserted once and never changed or removed, and the ID is never looked up, so
//! condition 4 of the no-approval rule (`spec/policy/approval.md`) reads every ID a key has ever
//! named.

use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::chain::StoreError;
use crate::open::Store;

/// A `key_records` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRecord {
    pub command_id: String,
    pub principal_id: String,
    pub recorded_at: i64,
}

/// Every command a key record names, which makes each of them need approval.
pub(crate) fn keyed_commands(conn: &rusqlite::Connection) -> Result<BTreeSet<String>, StoreError> {
    let mut statement = conn.prepare("SELECT command_id FROM key_records")?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

impl Store {
    /// Every command a key record names.
    pub fn keyed_commands(&self) -> Result<BTreeSet<String>, StoreError> {
        keyed_commands(&self.conn)
    }

    /// Records that a key names `command_id`, for `principal_id` at `at`, in one commit; an ID
    /// already recorded keeps its row, and nothing is written. Returns whether a row was
    /// inserted.
    pub fn record_key(
        &mut self,
        command_id: &str,
        principal_id: &str,
        at: i64,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO key_records (command_id, principal_id, recorded_at) VALUES (?1, ?2, ?3)
             ON CONFLICT (command_id) DO NOTHING",
            params![command_id, principal_id, at],
        )? == 1;
        tx.commit()?;
        Ok(inserted)
    }

    /// The record of one command ID, or none when no key has named it.
    pub fn key_record(&self, command_id: &str) -> Result<Option<KeyRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT command_id, principal_id, recorded_at FROM key_records
                 WHERE command_id = ?1",
                params![command_id],
                |row| {
                    Ok(KeyRecord {
                        command_id: row.get(0)?,
                        principal_id: row.get(1)?,
                        recorded_at: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }
}
