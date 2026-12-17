//! The Raycast export manifest (`spec/export/manifest.md`): the `raycast_exports` rows an
//! export records and `export.status` reads, and the `raycast_moves` rows of the one-time move
//! of the exports into the command files (`spec/policy/approval.md`, buttons).
//!
//! An export writes and removes its files first, then replaces the export folder's rows, with
//! the deduplication row and its result when `export.raycast` asked for it, in one commit
//! (`spec/storage/transactions.md`, export). Rows in other folders are never touched.

use std::path::Path;

use rusqlite::{Transaction, TransactionBehavior, params};

use crate::catalogue::{NewRevision, RevisionOrigin, insert_revision};
use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::Request;

/// The one export target.
pub const RAYCAST: &str = "raycast";

/// A `raycast_exports` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRow {
    /// The shim's absolute path.
    pub path: String,
    pub command_id: String,
    pub schema_digest: String,
    pub metadata_revision: String,
    pub generated_hash: String,
    pub generated_at: i64,
}

/// Every command the manifest has a row for, which makes each of them need approval
/// (`spec/policy/approval.md`, commands that need no approval).
pub(crate) fn exported_commands(
    conn: &rusqlite::Connection,
) -> Result<std::collections::BTreeSet<String>, StoreError> {
    let mut statement =
        conn.prepare("SELECT DISTINCT command_id FROM raycast_exports WHERE target = ?1")?;
    let ids = statement
        .query_map(params![RAYCAST], |row| row.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

fn in_folder(path: &str, folder: &str) -> bool {
    Path::new(path).parent() == Some(Path::new(folder))
}

impl Store {
    /// Every command the manifest has a row for.
    pub fn exported_commands(&self) -> Result<std::collections::BTreeSet<String>, StoreError> {
        exported_commands(&self.conn)
    }

    /// Every row, ordered by path.
    pub fn raycast_exports(&self) -> Result<Vec<ExportRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT path, command_id, schema_digest, metadata_revision, generated_hash,
                    generated_at
             FROM raycast_exports WHERE target = ?1 ORDER BY path",
        )?;
        let rows = statement
            .query_map(params![RAYCAST], |row| {
                Ok(ExportRow {
                    path: row.get(0)?,
                    command_id: row.get(1)?,
                    schema_digest: row.get(2)?,
                    metadata_revision: row.get(3)?,
                    generated_hash: row.get(4)?,
                    generated_at: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Step 4 of the `export` transaction that the runtime carries out on its own, following
    /// the files: `folder`'s rows become exactly `rows`. One commit. Every row must be in
    /// `folder`.
    pub fn record_followed_export(
        &mut self,
        folder: &str,
        rows: &[ExportRow],
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        replace_rows(&tx, folder, rows)?;
        tx.commit()?;
        Ok(())
    }

    /// Step 4 of the `export` transaction `export.raycast` asked for: `folder`'s rows become
    /// exactly `rows`, and the submission is recorded with its result. One commit. Every row
    /// must be in `folder`.
    pub fn record_export(
        &mut self,
        folder: &str,
        rows: &[ExportRow],
        request: &Request,
        result_json: &str,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        replace_rows(&tx, folder, rows)?;
        tx.execute(
            "INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, result_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                request.principal_id,
                request.request_id,
                request.op,
                request.params_digest,
                request.submitted_at,
                result_json,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// Replaces `folder`'s rows with `rows`, which must all be in it.
fn replace_rows(tx: &Transaction<'_>, folder: &str, rows: &[ExportRow]) -> Result<(), StoreError> {
    if rows.iter().any(|row| !in_folder(&row.path, folder)) {
        return Err(StoreError::Invalid {
            what: "every exported row is in the export folder".to_owned(),
        });
    }
    let existing: Vec<String> = {
        let mut statement = tx.prepare("SELECT path FROM raycast_exports WHERE target = ?1")?;
        statement
            .query_map(params![RAYCAST], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    for path in existing.iter().filter(|path| in_folder(path, folder)) {
        tx.execute("DELETE FROM raycast_exports WHERE path = ?1", params![path])?;
    }
    for row in rows {
        tx.execute(
            "INSERT INTO raycast_exports (path, command_id, target, schema_digest,
                metadata_revision, generated_hash, generated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.path,
                row.command_id,
                RAYCAST,
                row.schema_digest,
                row.metadata_revision,
                row.generated_hash,
                row.generated_at,
            ],
        )?;
    }
    Ok(())
}

/// How the move settled for one command, as `raycast_moves.state` and `reason` hold it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The move wrote `raycast` into the file's `buttons`.
    Written,
    /// The file already listed `raycast`, so nothing was written.
    Listed,
    /// The file couldn't be written, for this reason.
    NotWritten(MoveReason),
}

/// Why the move couldn't write a command's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveReason {
    /// No present file has the command's ID.
    Missing,
    /// Several present files claim the ID.
    IdentityConflict,
    /// The file's root can't be read now.
    Unavailable,
    /// The file can't take the member: it can't be parsed, or the member would make it invalid.
    Invalid,
    /// The managed write refused or stopped.
    Refused,
}

impl MoveReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::IdentityConflict => "identity_conflict",
            Self::Unavailable => "unavailable",
            Self::Invalid => "invalid",
            Self::Refused => "refused",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::Missing,
            Self::IdentityConflict,
            Self::Unavailable,
            Self::Invalid,
            Self::Refused,
        ]
        .into_iter()
        .find(|reason| reason.as_str() == text)
    }
}

/// A `raycast_moves` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRow {
    pub command_id: String,
    /// None while the move hasn't settled the row.
    pub outcome: Option<MoveOutcome>,
    /// The full-file revision the move is about to write or wrote; none before that.
    pub revision: Option<String>,
    pub settled_at: Option<i64>,
}

impl Store {
    /// Every `raycast_moves` row, ordered by command ID.
    pub fn raycast_moves(&self) -> Result<Vec<MoveRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, state, reason, settled_at, revision
             FROM raycast_moves ORDER BY command_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(command_id, state, reason, settled_at, revision)| {
                let outcome = match (state.as_str(), reason.as_deref()) {
                    ("pending", None) => None,
                    ("written", None) => Some(MoveOutcome::Written),
                    ("listed", None) => Some(MoveOutcome::Listed),
                    ("not_written", Some(reason)) => Some(MoveOutcome::NotWritten(
                        MoveReason::parse(reason).ok_or_else(|| StoreError::Invalid {
                            what: format!("a move\u{2019}s reason {reason}"),
                        })?,
                    )),
                    _ => {
                        return Err(StoreError::Invalid {
                            what: format!("a move\u{2019}s state {state}"),
                        });
                    }
                };
                Ok(MoveRow {
                    command_id,
                    outcome,
                    revision,
                    settled_at,
                })
            })
            .collect()
    }

    /// Records the full-file revision the move is about to write into a pending row's file.
    /// One commit, before the file changes. A row already settled is left as it is.
    pub fn begin_raycast_move(
        &mut self,
        command_id: &str,
        revision: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE raycast_moves SET revision = ?2 WHERE command_id = ?1 AND state = 'pending'",
            params![command_id, revision],
        )?;
        Ok(())
    }

    /// Settles a pending move row, with the revision the move wrote when it wrote one, recorded
    /// as a managed revision no principal wrote. One commit. A row already settled is left as
    /// it is, and so is a command with no row: the move happens once.
    pub fn settle_raycast_move(
        &mut self,
        command_id: &str,
        outcome: MoveOutcome,
        written: Option<&NewRevision>,
        at: i64,
    ) -> Result<(), StoreError> {
        if written.is_some_and(|revision| {
            revision.origin != RevisionOrigin::Managed
                || revision.written_by.is_some()
                || revision.command_id != command_id
        }) || written.is_some() != (outcome == MoveOutcome::Written)
        {
            return Err(StoreError::Invalid {
                what: "a moved file\u{2019}s revision is a managed one of its command with no principal, exactly when the move wrote it".to_owned(),
            });
        }
        let (state, reason) = match outcome {
            MoveOutcome::Written => ("written", None),
            MoveOutcome::Listed => ("listed", None),
            MoveOutcome::NotWritten(reason) => ("not_written", Some(reason.as_str())),
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let settled = tx.execute(
            "UPDATE raycast_moves SET state = ?2, reason = ?3, settled_at = ?4,
                revision = CASE WHEN ?2 = 'written' THEN ?5 ELSE revision END
             WHERE command_id = ?1 AND state = 'pending'",
            params![
                command_id,
                state,
                reason,
                at,
                written.map(|revision| revision.full_file_revision.as_str()),
            ],
        )?;
        if settled == 1
            && let Some(revision) = written
        {
            insert_revision(&tx, revision, true)?;
        }
        tx.commit()?;
        Ok(())
    }
}
