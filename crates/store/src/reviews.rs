//! The person's note on a rejected proposal (`spec/policy/admission.md`): rejection appends no
//! chain record, so the `review_notes` table is the note's only home. One note per command
//! and full-file revision; a later rejection of the same revision replaces it.

use rusqlite::{TransactionBehavior, params};

use crate::chain::StoreError;
use crate::open::Store;

/// One rejection note as its row holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewNote {
    pub command_id: String,
    pub full_file_revision: String,
    pub note: String,
    pub recorded_at: i64,
}

/// Every command and full-file revision a rejection note is on, and the content revision of each
/// whose source the store holds: the versions the person declined, none of which runs without
/// approval (`spec/policy/approval.md`, commands that need no approval), whatever is done to its
/// signature lines alone.
pub(crate) fn declined_revisions(
    conn: &rusqlite::Connection,
) -> Result<std::collections::BTreeSet<(String, String)>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT n.command_id, n.full_file_revision, r.source FROM review_notes n
         LEFT JOIN command_revisions r
           ON r.command_id = n.command_id AND r.full_file_revision = n.full_file_revision",
    )?;
    let mut declined = std::collections::BTreeSet::new();
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<Vec<u8>>>(2)?,
        ))
    })?;
    for row in rows {
        let (command_id, revision, source) = row?;
        if let Some(source) = source {
            declined.insert((
                command_id.clone(),
                overcoil_format::content_revision(&source),
            ));
        }
        declined.insert((command_id, revision));
    }
    Ok(declined)
}

impl Store {
    /// Every command and version a rejection note is on, by its full-file revision and its
    /// content revision.
    pub fn declined_revisions(
        &self,
    ) -> Result<std::collections::BTreeSet<(String, String)>, StoreError> {
        declined_revisions(&self.conn)
    }

    /// Records the person's note on the revision they rejected, replacing an earlier note on
    /// the same revision.
    pub fn record_review_note(&mut self, note: &ReviewNote) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO review_notes (command_id, full_file_revision, note, recorded_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (command_id, full_file_revision)
             DO UPDATE SET note = excluded.note, recorded_at = excluded.recorded_at",
            params![
                note.command_id,
                note.full_file_revision,
                note.note,
                note.recorded_at
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every note, ordered by command ID and revision.
    pub fn review_notes(&self) -> Result<Vec<ReviewNote>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, full_file_revision, note, recorded_at FROM review_notes
             ORDER BY command_id, full_file_revision",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(ReviewNote {
                command_id: row.get(0)?,
                full_file_revision: row.get(1)?,
                note: row.get(2)?,
                recorded_at: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }
}
