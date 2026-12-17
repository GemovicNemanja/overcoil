//! The `artifacts` rows: what admission reads before it decides (the limits in force and the
//! bytes already kept, `spec/results/run-directories.md`), the listing and the single row
//! `artifact.list` and `artifact.read` serve, the retention transaction that marks expired
//! artifacts removed before their files are deleted (`spec/storage/transactions.md`,
//! retention), and the rows the runtime brings a run directory in line with at startup
//! (`spec/storage/layout.md`, the run directory over a run's life): the store is the authority,
//! so a file with no row is deleted and a row whose file is gone is marked removed with reason
//! `missing`, in one commit.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::chain::StoreError;
use crate::open::Store;

pub use crate::limits::{ARTIFACT_BUDGET_BYTES, ARTIFACT_MAX_AGE_MS};

/// The crash points of the retention transaction, in `spec/storage/crash-points.json`'s words
/// and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionPoint {
    /// The payload rows were marked and the commit returned; no file is deleted yet.
    AfterMark,
    /// The files the commit marked were deleted.
    AfterDelete,
}

impl RetentionPoint {
    pub const ALL: [Self; 2] = [Self::AfterMark, Self::AfterDelete];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterMark => "retention.after_mark",
            Self::AfterDelete => "retention.after_delete",
        }
    }
}

/// The retention limits admission applies to one command's run, as the chain holds them in force
/// (`spec/storage/retention.md`, Limits; [`crate::limits::Retention::artifact_limits`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArtifactLimits {
    pub budget_bytes: u64,
    pub max_age_ms: i64,
    /// The command keeps metadata only.
    pub metadata_only: bool,
}

/// One `artifacts` row, as a listing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRecord {
    /// The path relative to the run's `artifacts` directory, `/`-separated.
    pub path: String,
    pub size_bytes: u64,
    pub media_type: Option<String>,
    pub admitted_at: i64,
    pub expires_at: Option<i64>,
    pub removed_at: Option<i64>,
    /// `expired`, `person`, `missing`, `metadata_only` or `flow_ended`, exactly when
    /// `removed_at` is set.
    pub removal_reason: Option<String>,
}

/// An artifact the retention transaction marked removed, whose file is deleted next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkedArtifact {
    pub run_id: String,
    pub path: String,
}

const RECORD_COLUMNS: &str =
    "path, size_bytes, media_type, admitted_at, expires_at, removed_at, removal_reason";

fn read_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactRecord> {
    let size: i64 = row.get(1)?;
    Ok(ArtifactRecord {
        path: row.get(0)?,
        // The column's CHECK keeps it non-negative.
        size_bytes: u64::try_from(size).unwrap_or_default(),
        media_type: row.get(2)?,
        admitted_at: row.get(3)?,
        expires_at: row.get(4)?,
        removed_at: row.get(5)?,
        removal_reason: row.get(6)?,
    })
}

/// One `artifacts` row, as reconciliation reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactRow {
    /// The artifact's path relative to the run's `artifacts` directory, `/`-separated.
    pub path: String,
    /// Whether the row records the artifact as removed.
    pub removed: bool,
}

impl Store {
    /// The limits admission applies to a run of `command_id`, refused in lockdown.
    pub fn artifact_limits(&self, command_id: &str) -> Result<ArtifactLimits, StoreError> {
        Ok(self.limits()?.artifact_limits(command_id))
    }

    /// The total size of every artifact kept now, across every run: the rows not removed.
    pub fn kept_artifact_bytes(&self) -> Result<u64, StoreError> {
        let total: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM artifacts WHERE removed_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(total).unwrap_or_default())
    }

    /// Every artifact row of a run, removed ones included, in byte order of their paths.
    pub fn artifacts(&self, run_id: &str) -> Result<Vec<ArtifactRecord>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {RECORD_COLUMNS} FROM artifacts WHERE run_id = ?1 ORDER BY path"
        ))?;
        let rows = statement
            .query_map([run_id], read_record)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One artifact row of a run, or none when the run admitted nothing at that path.
    pub fn artifact(&self, run_id: &str, path: &str) -> Result<Option<ArtifactRecord>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {RECORD_COLUMNS} FROM artifacts WHERE run_id = ?1 AND path = ?2"),
                params![run_id, path],
                read_record,
            )
            .optional()?)
    }

    /// The artifact part of the retention transaction: every artifact whose `expires_at` has
    /// passed, and that is neither protected nor already removed, is marked removed with reason
    /// `expired` at `now_ms`, in one commit. Answers the marked artifacts, whose files the caller
    /// deletes only after this returns; in lockdown it marks none. `crash` is asked at
    /// `retention.after_mark`.
    pub fn expire_artifacts(
        &mut self,
        now_ms: i64,
        crash: &mut dyn FnMut(RetentionPoint) -> bool,
    ) -> Result<Vec<MarkedArtifact>, StoreError> {
        // Only a verified chain says what the person decided to keep, so lockdown removes none.
        if self.lockdown.is_some() {
            return Ok(Vec::new());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let marked = {
            let mut statement = tx.prepare(
                "UPDATE artifacts SET removed_at = ?1, removal_reason = 'expired'
                 WHERE removed_at IS NULL AND expires_at IS NOT NULL AND expires_at < ?1
                 RETURNING run_id, path",
            )?;
            let mut marked = statement
                .query_map([now_ms], |row| {
                    Ok(MarkedArtifact {
                        run_id: row.get(0)?,
                        path: row.get(1)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            marked.sort_by(|a, b| (&a.run_id, &a.path).cmp(&(&b.run_id, &b.path)));
            marked
        };
        tx.commit()?;
        if crash(RetentionPoint::AfterMark) {
            return Err(StoreError::RetentionCrashed(RetentionPoint::AfterMark));
        }
        Ok(marked)
    }

    /// Every artifact row of a run, by path.
    pub fn artifact_rows(&self, run_id: &str) -> Result<Vec<ArtifactRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT path, removed_at IS NOT NULL FROM artifacts WHERE run_id = ?1 ORDER BY path",
        )?;
        let rows = statement
            .query_map([run_id], |row| {
                Ok(ArtifactRow {
                    path: row.get(0)?,
                    removed: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Marks the named artifacts of a run removed with reason `missing`, in one commit. A row
    /// already removed is not changed. Returns how many rows changed.
    pub fn mark_artifacts_missing(
        &mut self,
        run_id: &str,
        paths: &[String],
        now_ms: i64,
    ) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = 0u64;
        for path in paths {
            changed += tx.execute(
                "UPDATE artifacts SET removed_at = ?3, removal_reason = 'missing'
                 WHERE run_id = ?1 AND path = ?2 AND removed_at IS NULL",
                params![run_id, path, now_ms],
            )? as u64;
        }
        tx.commit()?;
        Ok(changed)
    }
}

/// What a person's decision about an artifact found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonOutcome {
    /// The row as it stands after the decision.
    Done(ArtifactRecord),
    /// The run admitted no artifact at that path.
    NotFound,
    /// The artifact's content is already gone, for any reason.
    Removed(ArtifactRecord),
}

fn write_routine_state(
    tx: &rusqlite::Transaction<'_>,
    command_id: &str,
    state: &RoutineStateRow,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT OR REPLACE INTO routine_state (command_id, size_bytes, files, over_limit,
            measured_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            command_id,
            i64::try_from(state.size_bytes).unwrap_or(i64::MAX),
            i64::try_from(state.files).unwrap_or(i64::MAX),
            i64::from(state.over_limit),
            state.measured_at,
        ],
    )?;
    Ok(())
}

/// A command's routine state directory as the runtime last measured it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoutineStateRow {
    pub size_bytes: u64,
    pub files: u64,
    pub over_limit: bool,
    pub measured_at: i64,
}

impl Store {
    /// A person deletes an artifact (`spec/policy/decisions.md`, `decision.artifact`): the row is
    /// marked removed with reason `person` and committed; the caller deletes the file afterwards.
    /// `answering` names the client's request the decision answers, which moves to `decided` in
    /// the same commit.
    pub fn delete_artifact(
        &mut self,
        run_id: &str,
        path: &str,
        answering: Option<&str>,
        now_ms: i64,
    ) -> Result<PersonOutcome, StoreError> {
        self.person_change(run_id, path, answering, now_ms, &|tx| {
            tx.execute(
                "UPDATE artifacts SET removed_at = ?3, removal_reason = 'person'
                 WHERE run_id = ?1 AND path = ?2",
                params![run_id, path, now_ms],
            )
        })
    }

    /// A person protects an artifact: its expiry is cleared, so only a later deletion removes it.
    pub fn protect_artifact(
        &mut self,
        run_id: &str,
        path: &str,
        answering: Option<&str>,
        now_ms: i64,
    ) -> Result<PersonOutcome, StoreError> {
        self.person_change(run_id, path, answering, now_ms, &|tx| {
            tx.execute(
                "UPDATE artifacts SET expires_at = NULL WHERE run_id = ?1 AND path = ?2",
                params![run_id, path],
            )
        })
    }

    /// Reads the row, and applies `change` only to one whose content is kept, in one commit,
    /// with the request it answers decided in that commit.
    fn person_change(
        &mut self,
        run_id: &str,
        path: &str,
        answering: Option<&str>,
        now_ms: i64,
        change: &dyn Fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<usize>,
    ) -> Result<PersonOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = tx
            .query_row(
                &format!("SELECT {RECORD_COLUMNS} FROM artifacts WHERE run_id = ?1 AND path = ?2"),
                params![run_id, path],
                read_record,
            )
            .optional()?;
        let outcome = match before {
            None => PersonOutcome::NotFound,
            Some(record) if record.removed_at.is_some() => PersonOutcome::Removed(record),
            Some(_) => {
                if let Some(request_id) = answering {
                    crate::requests::settle_expired(&tx, now_ms)?;
                    crate::requests::answer(&tx, request_id, now_ms)?;
                }
                change(&tx)?;
                let after = tx.query_row(
                    &format!(
                        "SELECT {RECORD_COLUMNS} FROM artifacts WHERE run_id = ?1 AND path = ?2"
                    ),
                    params![run_id, path],
                    read_record,
                )?;
                PersonOutcome::Done(after)
            }
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// Records a measurement of a command's routine state directory, replacing the last one.
    pub fn record_routine_state(
        &mut self,
        command_id: &str,
        state: &RoutineStateRow,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_routine_state(&tx, command_id, state)?;
        tx.commit()?;
        Ok(())
    }

    /// [`Self::record_routine_state`] after a person emptied the directory, with the client's
    /// request the reset answers moved to `decided` in the same commit
    /// (`spec/storage/transactions.md`, client requests).
    pub fn record_state_reset(
        &mut self,
        command_id: &str,
        state: &RoutineStateRow,
        answering: Option<&str>,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(request_id) = answering {
            crate::requests::settle_expired(&tx, now_ms)?;
            crate::requests::answer(&tx, request_id, now_ms)?;
        }
        write_routine_state(&tx, command_id, state)?;
        tx.commit()?;
        Ok(())
    }

    /// Every command's last routine state measurement, by command ID.
    pub fn routine_states(
        &self,
    ) -> Result<std::collections::BTreeMap<String, RoutineStateRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, size_bytes, files, over_limit, measured_at FROM routine_state",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    RoutineStateRow {
                        size_bytes: u64::try_from(row.get::<_, i64>(1)?).unwrap_or_default(),
                        files: u64::try_from(row.get::<_, i64>(2)?).unwrap_or_default(),
                        over_limit: row.get::<_, i64>(3)? != 0,
                        measured_at: row.get(4)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

impl Store {
    /// The runs of a command past the dispatch boundary and not yet finished, in `starting` or
    /// `running`: they may be writing into its routine state.
    pub fn runs_past_boundary(&self, command_id: &str) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT run_id FROM runs WHERE command_id = ?1 AND state IN ('starting', 'running')
             ORDER BY requested_at, run_id",
        )?;
        let rows = statement
            .query_map([command_id], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(rows)
    }
}
