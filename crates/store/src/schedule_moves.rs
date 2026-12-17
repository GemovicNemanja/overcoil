//! The one-time move of the schedules stored apart from the command files into them
//! (`spec/scheduling/schedules.md`, moving existing schedules into the files): how a deciding
//! read carries an approval over through the chain's `file_move` records, and the
//! `schedule_moves` rows that mark the move done and the `schedule_moves_left` rows that name the
//! schedules it removed (`spec/storage/transactions.md`, schedule move).
//!
//! The tables decide nothing. Only a signed `file_move` record carries an approval over, so
//! losing or editing a row grants nothing.

use rusqlite::{TransactionBehavior, params};

use overcoil_format::string_enum;

use crate::catalogue::{NewRevision, RevisionOrigin, insert_revision};
use crate::chain::{ChainRecord, StoreError};
use crate::open::Store;
use crate::policy::{Moved, Payload};
use crate::schedules::{ScheduleChange, ScheduleRow, ScheduleWrite, apply_change, select_schedule};

/// Reads each admission of `records` as the gates read it after a schedule move: an admission
/// whose command, generation and executable digest a `file_move` of the same records with
/// `moved` `schedule` names is read as naming the digest of the file that move wrote, and so is
/// a flow's pin of that child at that generation and digest. Nothing else changes, and records
/// with no such move are left as they are. The reading rests on the signed records alone.
pub fn carry_moves(records: &mut [ChainRecord]) {
    let moves: Vec<(String, u64, String, String)> = records
        .iter()
        .filter_map(|record| match &record.payload {
            Payload::FileMove(moved) if moved.moved == Moved::Schedule => Some((
                moved.command_id.clone(),
                moved.generation,
                moved.executable_digest.clone(),
                moved.written_executable_digest.clone()?,
            )),
            _ => None,
        })
        .collect();
    if moves.is_empty() {
        return;
    }
    let written = |command_id: &str, generation: u64, digest: &str| {
        moves
            .iter()
            .find(|(id, moved_generation, admitted, _)| {
                id == command_id && *moved_generation == generation && admitted == digest
            })
            .map(|(_, _, _, written)| written.clone())
    };
    for record in records.iter_mut() {
        let Payload::Admission(admission) = &mut record.payload else {
            continue;
        };
        if let Some(digest) = written(
            &admission.command_id,
            admission.generation,
            &admission.executable_digest,
        ) {
            admission.executable_digest = digest;
        }
        if let Some(flow) = admission.flow.as_mut() {
            for pin in &mut flow.children {
                if let Some(digest) =
                    written(&pin.command_id, pin.generation, &pin.executable_digest)
                {
                    pin.executable_digest = digest;
                }
            }
        }
    }
}

string_enum! {
    /// Why the move wrote nothing into a command's file, as `schedule_moves.reason` holds it.
    pub enum ScheduleMoveReason {
        /// No schedule of the command was enabled against its admission in force.
        NoneInForce = "none_in_force",
        /// No present file has the command's ID.
        Missing = "missing",
        /// Several present files claim the ID.
        IdentityConflict = "identity_conflict",
        /// The file's root can't be read now.
        Unavailable = "unavailable",
        /// The file's executable digest isn't the admitted one.
        Changed = "changed",
        /// The file already holds a `schedule`.
        Scheduled = "scheduled",
        /// The file can't take the member: it doesn't parse, or the edit would change it.
        Invalid = "invalid",
        /// The managed write refused or stopped.
        Refused = "refused",
    }
}

/// How the move settled one command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduleMoveOutcome {
    /// The move wrote the command's schedules in force into its file.
    Written,
    /// The move wrote nothing, for this reason.
    NotWritten(ScheduleMoveReason),
}

/// A `schedule_moves` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleMoveRow {
    pub command_id: String,
    /// None while the move hasn't settled the row.
    pub outcome: Option<ScheduleMoveOutcome>,
    pub settled_at: Option<i64>,
}

/// What settling one command's row writes.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleMoveSettlement {
    pub outcome: ScheduleMoveOutcome,
    /// The schedules written into the file, entry `i` at position `i`; empty unless written.
    pub moved: Vec<String>,
    /// The schedules removed instead.
    pub left: Vec<String>,
    /// The revision written, recorded as a managed one no principal wrote; present exactly when
    /// the move wrote the file.
    pub written: Option<NewRevision>,
}

impl Store {
    /// Every `schedule_moves` row, ordered by command ID.
    pub fn schedule_moves(&self) -> Result<Vec<ScheduleMoveRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, state, reason, settled_at FROM schedule_moves
             ORDER BY command_id",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(command_id, state, reason, settled_at)| {
                let outcome = match (state.as_str(), reason.as_deref()) {
                    ("pending", None) => None,
                    ("written", None) => Some(ScheduleMoveOutcome::Written),
                    ("not_written", Some(reason)) => Some(ScheduleMoveOutcome::NotWritten(
                        ScheduleMoveReason::ALL
                            .iter()
                            .copied()
                            .find(|known| known.as_str() == reason)
                            .ok_or_else(|| StoreError::Invalid {
                                what: format!("a schedule move\u{2019}s reason {reason}"),
                            })?,
                    )),
                    _ => {
                        return Err(StoreError::Invalid {
                            what: format!("a schedule move\u{2019}s state {state}"),
                        });
                    }
                };
                Ok(ScheduleMoveRow {
                    command_id,
                    outcome,
                    settled_at,
                })
            })
            .collect()
    }

    /// The schedules the move removed instead of writing, ordered by command ID, then schedule
    /// ID: what the move's attention item lists.
    pub fn schedules_left_by_move(&self) -> Result<Vec<ScheduleRow>, StoreError> {
        let ids: Vec<String> = {
            let mut statement = self.conn.prepare(
                "SELECT schedule_id FROM schedule_moves_left ORDER BY command_id, schedule_id",
            )?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut rows = Vec::with_capacity(ids.len());
        for id in ids {
            rows.extend(select_schedule(&self.conn, &id)?);
        }
        Ok(rows)
    }

    /// Step 4 of the schedule move: settles a pending row in one commit. With `written`, each
    /// moved schedule takes its entry's position and the written revision is kept as a managed
    /// one no principal wrote; each schedule left is removed as a schedule change removes one,
    /// its queued runs cancelled, and named in `schedule_moves_left`. A row already settled is
    /// left as it is, and so is a command with no row: the move happens once. A moved or left
    /// schedule that isn't one with no position and not removed refuses the whole settlement
    /// with [`StoreError::ScheduleChanged`].
    pub fn settle_schedule_move(
        &mut self,
        command_id: &str,
        settlement: &ScheduleMoveSettlement,
        at: i64,
    ) -> Result<(), StoreError> {
        let written = settlement.outcome == ScheduleMoveOutcome::Written;
        let revision_fits = settlement.written.as_ref().is_none_or(|revision| {
            revision.origin == RevisionOrigin::Managed
                && revision.written_by.is_none()
                && revision.command_id == command_id
        });
        if !revision_fits
            || written != settlement.written.is_some()
            || written == settlement.moved.is_empty()
        {
            return Err(StoreError::Invalid {
                what: "a written schedule move names its schedules and a managed revision of its command with no principal, and any other names neither".to_owned(),
            });
        }
        let (state, reason) = match settlement.outcome {
            ScheduleMoveOutcome::Written => ("written", None),
            ScheduleMoveOutcome::NotWritten(reason) => ("not_written", Some(reason.as_str())),
        };
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let settled = tx.execute(
            "UPDATE schedule_moves SET state = ?2, reason = ?3, settled_at = ?4
             WHERE command_id = ?1 AND state = 'pending'",
            params![command_id, state, reason, at],
        )?;
        if settled == 0 {
            return Ok(());
        }
        let stored_apart = |schedule_id: &str| -> Result<ScheduleRow, StoreError> {
            select_schedule(&tx, schedule_id)?
                .filter(|row| {
                    row.command_id == command_id
                        && row.position.is_none()
                        && row.state != crate::schedules::row_state::REMOVED
                })
                .ok_or_else(|| StoreError::ScheduleChanged {
                    schedule_id: schedule_id.to_owned(),
                })
        };
        for (position, schedule_id) in settlement.moved.iter().enumerate() {
            stored_apart(schedule_id)?;
            let position = i64::try_from(position).map_err(|_| StoreError::Invalid {
                what: "a schedule position too large for the column".to_owned(),
            })?;
            tx.execute(
                "UPDATE schedules SET position = ?2, updated_at = ?3 WHERE schedule_id = ?1",
                params![schedule_id, position, at],
            )?;
        }
        let mut changes = Vec::new();
        for schedule_id in &settlement.left {
            let row = stored_apart(schedule_id)?;
            changes.extend(apply_change(
                &tx,
                &ScheduleWrite {
                    schedule_id: schedule_id.clone(),
                    expect_state: row.state.clone(),
                    expect_revision: row.revision,
                    change: ScheduleChange::Remove { group: None },
                    at,
                },
            )?);
            tx.execute(
                "INSERT INTO schedule_moves_left (schedule_id, command_id) VALUES (?1, ?2)",
                params![schedule_id, command_id],
            )?;
        }
        if let Some(revision) = &settlement.written {
            insert_revision(&tx, revision, true)?;
        }
        tx.commit()?;
        self.run_changes.extend(changes);
        Ok(())
    }
}
