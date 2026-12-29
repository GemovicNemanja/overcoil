//! Schedules, their cursors and their occurrences: the `claim`, `skip` and `schedule change`
//! transactions of `spec/storage/transactions.md`, the proposal a principal stores, and the reads
//! `schedule.list` and `schedule.show` are served from.
//!
//! The runtime decides; the store re-reads the schedule inside each transaction and writes only
//! when the row still says what the decision read, so a timer that fires twice, a restart or a
//! clock set back never settles an occurrence identity a second time. The cursor moves in the
//! transaction that settles what it covers, and in no other.
//!
//! A `schedules` row holds the operational state the scheduling area derives the schedule's
//! state from: `proposed`, `enabled`, `paused` (with the pause's cause in `pause_reason`) or
//! `removed`. Whether an enablement is current, and which generation it names, is the chain's
//! (`spec/storage/schema.md`).

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use overcoil_protocol::scheduling::Proposal;

use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::{Request, RunChange};

/// The crash points of the `claim` and `skip` transactions, in `spec/storage/crash-points.json`'s
/// words and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulePoint {
    /// The occurrence row was inserted.
    ClaimAfterInsertOccurrence,
    /// The run row was inserted.
    ClaimAfterInsertRun,
    /// The blocked occurrence row was inserted.
    ClaimAfterInsertBlocked,
    /// The skipped group of the one due instant was inserted.
    ClaimAfterInsertSkipped,
    /// The schedule's latest overlap group was extended to the due instant.
    ClaimAfterExtendSkipped,
    /// The cursor was advanced.
    ClaimBeforeCommit,
    /// The claim's commit returned.
    ClaimAfterCommit,
    /// The skipped group was inserted.
    SkipAfterInsert,
    /// The cursor was advanced.
    SkipBeforeCommit,
    /// The skip's commit returned.
    SkipAfterCommit,
}

impl SchedulePoint {
    pub const ALL: [Self; 10] = [
        Self::ClaimAfterInsertOccurrence,
        Self::ClaimAfterInsertRun,
        Self::ClaimAfterInsertBlocked,
        Self::ClaimAfterInsertSkipped,
        Self::ClaimAfterExtendSkipped,
        Self::ClaimBeforeCommit,
        Self::ClaimAfterCommit,
        Self::SkipAfterInsert,
        Self::SkipBeforeCommit,
        Self::SkipAfterCommit,
    ];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClaimAfterInsertOccurrence => "claim.after_insert_occurrence",
            Self::ClaimAfterInsertRun => "claim.after_insert_run",
            Self::ClaimAfterInsertBlocked => "claim.after_insert_blocked",
            Self::ClaimAfterInsertSkipped => "claim.after_insert_skipped",
            Self::ClaimAfterExtendSkipped => "claim.after_extend_skipped",
            Self::ClaimBeforeCommit => "claim.before_commit",
            Self::ClaimAfterCommit => "claim.after_commit",
            Self::SkipAfterInsert => "skip.after_insert",
            Self::SkipBeforeCommit => "skip.before_commit",
            Self::SkipAfterCommit => "skip.after_commit",
        }
    }
}

/// The `crash` argument that never stops a transaction, which is what the runtime passes.
pub fn never(_: SchedulePoint) -> bool {
    false
}

fn stop_at(
    crash: &mut dyn FnMut(SchedulePoint) -> bool,
    point: SchedulePoint,
) -> Result<(), StoreError> {
    if crash(point) {
        Err(StoreError::ScheduleCrashed(point))
    } else {
        Ok(())
    }
}

/// The operational states a `schedules` row holds.
pub mod row_state {
    pub const PROPOSED: &str = "proposed";
    pub const ENABLED: &str = "enabled";
    pub const PAUSED: &str = "paused";
    pub const REMOVED: &str = "removed";
}

/// One `schedules` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleRow {
    pub schedule_id: String,
    pub command_id: String,
    pub revision: u64,
    /// The timing, inputs and missed-run policy, with the policy in force spelled out.
    pub definition: Proposal,
    /// One of [`row_state`].
    pub state: String,
    /// The pause's cause while `paused`: `person`, `interrupted_run` or `lockdown`.
    pub pause_reason: Option<String>,
    pub proposed_by: Option<String>,
    /// Where the schedule's entry sits in its command file's `schedule`, from 0; none for a
    /// schedule `schedule.propose` stored apart from the file.
    pub position: Option<u64>,
    /// When the current revision, enablement or resumption took effect.
    pub active_from_at: i64,
    /// Every due instant of the current revision at or before it is settled or was never
    /// eligible.
    pub cursor_due_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    /// The executable digest of the file version the schedule last qualified to run without
    /// approval; none for one that rests on an approval or is on hold. It grants nothing: it is
    /// what lets an unchanged schedule that kept qualifying keep its cursor
    /// (`spec/scheduling/schedules.md`, turning on and resuming).
    pub eligible_digest: Option<String>,
}

const SCHEDULE_COLUMNS: &str = "schedule_id, command_id, revision, definition_json, state,
    pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at, position,
    eligible_digest";

/// A `schedules` row as SQLite hands it back, before its definition is read.
struct RawSchedule {
    schedule_id: String,
    command_id: String,
    revision: i64,
    definition_json: String,
    state: String,
    pause_reason: Option<String>,
    proposed_by: Option<String>,
    active_from_at: i64,
    cursor_due_at: i64,
    created_at: i64,
    updated_at: i64,
    position: Option<i64>,
    eligible_digest: Option<String>,
}

fn read_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSchedule> {
    Ok(RawSchedule {
        schedule_id: row.get(0)?,
        command_id: row.get(1)?,
        revision: row.get(2)?,
        definition_json: row.get(3)?,
        state: row.get(4)?,
        pause_reason: row.get(5)?,
        proposed_by: row.get(6)?,
        active_from_at: row.get(7)?,
        cursor_due_at: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        position: row.get(11)?,
        eligible_digest: row.get(12)?,
    })
}

fn finish_schedule(raw: RawSchedule) -> Result<ScheduleRow, StoreError> {
    let revision = u64::try_from(raw.revision)
        .ok()
        .filter(|revision| *revision >= 1)
        .ok_or_else(|| StoreError::Invalid {
            what: format!("schedule {} at revision {}", raw.schedule_id, raw.revision),
        })?;
    let position = raw
        .position
        .map(|position| {
            u64::try_from(position).map_err(|_| StoreError::Invalid {
                what: format!("schedule {} at position {position}", raw.schedule_id),
            })
        })
        .transpose()?;
    Ok(ScheduleRow {
        position,
        definition: serde_json::from_str(&raw.definition_json)?,
        schedule_id: raw.schedule_id,
        command_id: raw.command_id,
        revision,
        state: raw.state,
        pause_reason: raw.pause_reason,
        proposed_by: raw.proposed_by,
        active_from_at: raw.active_from_at,
        cursor_due_at: raw.cursor_due_at,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        eligible_digest: raw.eligible_digest,
    })
}

pub(crate) fn select_schedule(
    conn: &rusqlite::Connection,
    schedule_id: &str,
) -> Result<Option<ScheduleRow>, StoreError> {
    conn.query_row(
        &format!("SELECT {SCHEDULE_COLUMNS} FROM schedules WHERE schedule_id = ?1"),
        [schedule_id],
        read_schedule,
    )
    .optional()?
    .map(finish_schedule)
    .transpose()
}

fn revision_param(revision: u64) -> Result<i64, StoreError> {
    i64::try_from(revision).map_err(|_| StoreError::Invalid {
        what: format!("schedule revision {revision} does not fit the column"),
    })
}

/// A schedule a principal proposes.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSchedule {
    pub schedule_id: String,
    pub command_id: String,
    pub definition: Proposal,
    pub proposed_by: String,
    pub created_at: i64,
}

/// What storing a proposal did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProposeOutcome {
    /// The schedule is stored, and the request ID recorded with `result_json`.
    Created,
    /// The request ID was already used with an equal payload: its recorded result.
    Replayed { result_json: String },
    /// The request ID was already used with another payload.
    Conflict { op: String },
}

/// The run a claim records for an occurrence, in state `queued`, or `rejected` with
/// `queue_full` when the queue has no room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledRun {
    pub run_id: String,
    pub command_id: String,
    pub root_id: String,
    pub path: String,
    pub name: String,
    /// The title the command's file declares at `full_file_revision`, as the catalogue read it.
    pub title: Option<String>,
    pub requested_at: i64,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    /// The bound inputs, masked as `run.status` shows them.
    pub inputs_json: String,
    /// Whether the run is a flow's own run, which the coordinator takes through the flow's
    /// boundary (`spec/scheduling/schedules.md`, flows).
    pub flow: bool,
}

/// What the scheduler claims an occurrence as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The saved inputs bound: the occurrence and its queued run, or a blocked occurrence with
    /// the run `rejected` with `queue_full_json` when the queue has no room. With
    /// `skip_when_ahead`, which the scheduler sets for a schedule that skips overlaps quietly
    /// and a command that doesn't allow parallel runs, an active run of the command skips the
    /// occurrence instead, with reason `overlap` and no run
    /// (`spec/scheduling/occurrences.md`, overlap).
    Run {
        run: Box<ScheduledRun>,
        max_queued: u64,
        queue_full_json: String,
        skip_when_ahead: bool,
    },
    /// The occurrence is blocked and no run is created: the saved inputs did not bind, with the
    /// input code as the reason, or nothing it could run on held when it came due.
    Blocked {
        reason: String,
        cause: Option<String>,
    },
}

/// What the claim transaction did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// The schedule is no longer evaluated, its revision changed, or the cursor has passed the
    /// due instant: nothing was written.
    NotEligible,
    /// The occurrence and its run are queued.
    Queued,
    /// The occurrence is blocked with the reason, with its rejected run when it has one.
    Blocked { reason: String },
    /// The occurrence is skipped with the reason and has no run: added to the schedule's latest
    /// record when that is a group of the reason and revision ending at the cursor, otherwise a
    /// group of one.
    Skipped { reason: String },
}

/// A group of consecutive due instants of one revision, settled together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub first: i64,
    pub last: i64,
    pub count: u64,
}

/// How a schedule changes, with the group of due instants a pause leaves to record.
#[derive(Debug, Clone, PartialEq)]
pub enum ScheduleChange {
    /// A schedule for the entry at `position` of its command file, enabled from `at` at revision 1
    /// (`spec/scheduling/schedules.md`, schedules in the command file), by the version's approval,
    /// or with `eligible_digest` for a version that runs without one.
    /// The write's `expect_state` and `expect_revision` aren't read: the change needs only that
    /// no schedule of the command that isn't removed holds the position.
    Create {
        command_id: String,
        position: u64,
        definition: Proposal,
        eligible_digest: Option<String>,
    },
    /// Enabled against the current generation, by enabling, reconnecting or resuming a
    /// schedule a person paused; the enablement is the chain's record. `group` is what came due
    /// while it was paused, recorded as skipped with reason `paused`.
    Enable { group: Option<Group> },
    /// Paused with the cause: `person`, `interrupted_run` or `lockdown`.
    Pause { cause: String },
    /// A schedule the runtime paused resumes; its enablement still holds.
    Resume { group: Option<Group> },
    /// A new revision whose occurrences start after `at`, by the version's approval, or with
    /// `eligible_digest` for a version that runs without one.
    Edit {
        definition: Proposal,
        group: Option<Group>,
        eligible_digest: Option<String>,
    },
    /// The same entry in a version that runs without approval, which the schedule didn't run on
    /// until now: its occurrences start after `at`, and a run queued before it is cancelled with
    /// reason `revised`. A paused schedule keeps its pause and what came due during it.
    Restart { eligible_digest: String },
    /// The version the schedule ran on without approval no longer lets it: a run still queued is
    /// cancelled, its occurrence blocked for review. The schedule keeps its state, its cursor and
    /// its pause.
    Hold,
    /// Removed; the row stays as history.
    Remove { group: Option<Group> },
    /// Carried to a new admission generation by the enablement appended with it: the row keeps
    /// its state, cause, cursor and active window, since the schedule stays enabled throughout
    /// (`spec/policy/decisions.md`, allowing the saved inputs).
    Carry,
}

/// A change to one schedule, made only when the row still has the state and revision the
/// decision read.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleWrite {
    pub schedule_id: String,
    pub expect_state: String,
    pub expect_revision: u64,
    pub change: ScheduleChange,
    pub at: i64,
}

/// One occurrence record, settled or skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OccurrenceRecord {
    pub schedule_id: String,
    pub revision: u64,
    pub due_at: i64,
    /// The last due instant of a group of more than one.
    pub through_at: Option<i64>,
    pub count: u64,
    /// `queued`, `dispatched`, `blocked` or `skipped`.
    pub outcome: String,
    pub reason: Option<String>,
    pub cause: Option<String>,
    pub run_id: Option<String>,
}

/// The occurrence a scheduled run belongs to, with the schedule as it is now, which the dispatch
/// transaction hands the runtime beside the run.
#[derive(Debug, Clone, PartialEq)]
pub struct OccurrenceFacts {
    pub schedule: ScheduleRow,
    pub revision: u64,
    pub due_at: i64,
}

pub(crate) fn occurrence_facts(
    tx: &rusqlite::Connection,
    run_id: &str,
) -> Result<Option<OccurrenceFacts>, StoreError> {
    let found: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT schedule_id, revision, due_at FROM occurrences WHERE run_id = ?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((schedule_id, revision, due_at)) = found else {
        return Ok(None);
    };
    let schedule = select_schedule(tx, &schedule_id)?.ok_or_else(|| StoreError::Invalid {
        what: format!("an occurrence names the missing schedule {schedule_id}"),
    })?;
    Ok(Some(OccurrenceFacts {
        schedule,
        revision: u64::try_from(revision).unwrap_or(0),
        due_at,
    }))
}

/// The reason an occurrence a schedule skips quietly for an overlap is settled with.
const OVERLAP: &str = "overlap";

/// Settles the occurrence of a scheduled run the dispatch transaction or a cancellation decided,
/// when it is still `queued`.
pub(crate) fn settle_occurrence(
    tx: &rusqlite::Connection,
    run_id: &str,
    outcome: &str,
    reason: Option<&str>,
    cause: Option<&str>,
    at: i64,
) -> Result<(), StoreError> {
    let settled = tx.execute(
        "UPDATE occurrences SET outcome = ?2, reason = ?3, cause = ?4
         WHERE run_id = ?1 AND outcome = 'queued'",
        params![run_id, outcome, reason, cause],
    )?;
    if settled > 0 && outcome == "blocked" {
        crate::problems::occurrence_of_run_settled(tx, run_id, at)?;
    }
    Ok(())
}

/// Cancels every queued run of the schedule before dispatch and blocks its occurrence with the
/// reason and cause, answering the run changes to record once the transaction commits.
fn cancel_queued(
    tx: &Transaction<'_>,
    schedule_id: &str,
    reason: &str,
    cause: Option<&str>,
    at: i64,
) -> Result<Vec<RunChange>, StoreError> {
    let queued: Vec<(String, String)> = {
        let mut statement = tx.prepare(
            "SELECT r.run_id, r.command_id FROM runs r JOIN occurrences o ON o.run_id = r.run_id
             WHERE o.schedule_id = ?1 AND r.state = 'queued' AND o.outcome = 'queued'",
        )?;
        statement
            .query_map([schedule_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
    };
    let mut changes = Vec::with_capacity(queued.len());
    for (run_id, command_id) in queued {
        tx.execute(
            "UPDATE runs SET state = 'cancelled', cancel_requested_at = ?2,
                cancel_before_dispatch = 1, ended_at = ?2
             WHERE run_id = ?1",
            params![run_id, at],
        )?;
        settle_occurrence(tx, &run_id, "blocked", Some(reason), cause, at)?;
        changes.push(RunChange::State {
            run_id,
            command_id,
            state: "cancelled".to_owned(),
            at: Some(at),
            rejection_json: None,
        });
    }
    Ok(changes)
}

fn insert_group(
    tx: &Transaction<'_>,
    schedule: &ScheduleRow,
    group: &Group,
    reason: &str,
    cause: Option<&str>,
    at: i64,
) -> Result<(), StoreError> {
    let count = i64::try_from(group.count).map_err(|_| StoreError::Invalid {
        what: "a skipped group too large for the column".to_owned(),
    })?;
    tx.execute(
        "INSERT INTO skipped_occurrences (schedule_id, revision, first_due_at, last_due_at,
            count, reason, cause, recorded_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            schedule.schedule_id,
            revision_param(schedule.revision)?,
            group.first,
            group.last,
            count,
            reason,
            cause,
            at
        ],
    )?;
    Ok(())
}

/// Extends the schedule's latest record to the group's last due instant when it is a group of the
/// same reason, without a cause, and of the current revision that ends at the cursor, and answers
/// whether it did. Every record of a due instant moves the cursor to it or past it, so a group
/// that ends at the cursor is the latest record, and nothing was settled between its last instant
/// and the new group's first.
fn extend_group(
    tx: &Transaction<'_>,
    schedule: &ScheduleRow,
    group: &Group,
    reason: &str,
) -> Result<bool, StoreError> {
    let count = i64::try_from(group.count).map_err(|_| StoreError::Invalid {
        what: "a skipped group too large for the column".to_owned(),
    })?;
    let extended = tx.execute(
        "UPDATE skipped_occurrences SET last_due_at = ?4, count = count + ?6
         WHERE schedule_id = ?1 AND revision = ?2 AND last_due_at = ?3
           AND reason = ?5 AND cause IS NULL",
        params![
            schedule.schedule_id,
            revision_param(schedule.revision)?,
            schedule.cursor_due_at,
            group.last,
            reason,
            count,
        ],
    )?;
    Ok(extended > 0)
}

/// The paused group a change records: the due instants past the cursor, with reason `paused`
/// and the pause's cause, only for a schedule that is paused.
fn settle_paused(
    tx: &Transaction<'_>,
    schedule: &ScheduleRow,
    group: Option<&Group>,
    at: i64,
) -> Result<(), StoreError> {
    let Some(group) = group else {
        return Ok(());
    };
    if schedule.state != row_state::PAUSED || group.first <= schedule.cursor_due_at {
        return Err(StoreError::Invalid {
            what: format!(
                "a paused group for schedule {} that is not paused past its cursor",
                schedule.schedule_id
            ),
        });
    }
    insert_group(
        tx,
        schedule,
        group,
        "paused",
        schedule.pause_reason.as_deref(),
        at,
    )
}

/// Applies a schedule change inside the caller's transaction and answers the run changes it
/// made, which the caller records once its commit returns.
pub(crate) fn apply_change(
    tx: &Transaction<'_>,
    write: &ScheduleWrite,
) -> Result<Vec<RunChange>, StoreError> {
    if let ScheduleChange::Create {
        command_id,
        position,
        definition,
        eligible_digest,
    } = &write.change
    {
        let position = i64::try_from(*position).map_err(|_| StoreError::Invalid {
            what: format!("schedule position {position} does not fit the column"),
        })?;
        let held: Option<String> = tx
            .query_row(
                "SELECT schedule_id FROM schedules
                 WHERE command_id = ?1 AND position = ?2 AND state <> 'removed'",
                params![command_id, position],
                |row| row.get(0),
            )
            .optional()?;
        if held.is_some() {
            return Err(StoreError::ScheduleChanged {
                schedule_id: write.schedule_id.clone(),
            });
        }
        tx.execute(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at,
                position, eligible_digest)
             VALUES (?1, ?2, 1, ?3, 'enabled', NULL, NULL, ?4, ?4, ?4, ?4, ?5, ?6)",
            params![
                write.schedule_id,
                command_id,
                serde_json::to_string(definition)?,
                write.at,
                position,
                eligible_digest
            ],
        )?;
        return Ok(Vec::new());
    }
    let schedule =
        select_schedule(tx, &write.schedule_id)?.ok_or_else(|| StoreError::ScheduleChanged {
            schedule_id: write.schedule_id.clone(),
        })?;
    if schedule.state != write.expect_state || schedule.revision != write.expect_revision {
        return Err(StoreError::ScheduleChanged {
            schedule_id: write.schedule_id.clone(),
        });
    }
    let at = write.at;
    let cursor = schedule.cursor_due_at.max(at);
    let id = &write.schedule_id;
    let mut changes = Vec::new();
    match &write.change {
        ScheduleChange::Enable { group } | ScheduleChange::Resume { group } => {
            settle_paused(tx, &schedule, group.as_ref(), at)?;
            tx.execute(
                "UPDATE schedules SET state = 'enabled', pause_reason = NULL,
                    active_from_at = ?2, cursor_due_at = ?3, updated_at = ?2
                 WHERE schedule_id = ?1",
                params![id, at, cursor],
            )?;
        }
        ScheduleChange::Pause { cause } => {
            changes = cancel_queued(tx, id, "paused", Some(cause), at)?;
            tx.execute(
                "UPDATE schedules SET state = 'paused', pause_reason = ?2, updated_at = ?3
                 WHERE schedule_id = ?1",
                params![id, cause, at],
            )?;
        }
        ScheduleChange::Edit {
            definition,
            group,
            eligible_digest,
        } => {
            settle_paused(tx, &schedule, group.as_ref(), at)?;
            changes = cancel_queued(tx, id, "revised", None, at)?;
            // A paused schedule's pause starts again from the edit, so the next resumption
            // records only what came due after it.
            tx.execute(
                "UPDATE schedules SET revision = revision + 1, definition_json = ?2,
                    active_from_at = ?3, cursor_due_at = ?4, updated_at = ?3,
                    eligible_digest = ?5
                 WHERE schedule_id = ?1",
                params![
                    id,
                    serde_json::to_string(definition)?,
                    at,
                    cursor,
                    eligible_digest
                ],
            )?;
        }
        ScheduleChange::Restart { eligible_digest } => {
            if schedule.state == row_state::PAUSED {
                tx.execute(
                    "UPDATE schedules SET eligible_digest = ?2, updated_at = ?3
                     WHERE schedule_id = ?1",
                    params![id, eligible_digest, at],
                )?;
            } else {
                changes = cancel_queued(tx, id, "revised", None, at)?;
                tx.execute(
                    "UPDATE schedules SET eligible_digest = ?2, active_from_at = ?3,
                        cursor_due_at = ?4, updated_at = ?3
                     WHERE schedule_id = ?1",
                    params![id, eligible_digest, at, cursor],
                )?;
            }
        }
        ScheduleChange::Hold => {
            changes = cancel_queued(tx, id, "needs_review", Some("eligibility_changed"), at)?;
            tx.execute(
                "UPDATE schedules SET eligible_digest = NULL, updated_at = ?2
                 WHERE schedule_id = ?1",
                params![id, at],
            )?;
        }
        ScheduleChange::Remove { group } => {
            settle_paused(tx, &schedule, group.as_ref(), at)?;
            changes = cancel_queued(tx, id, "removed", None, at)?;
            tx.execute(
                "UPDATE schedules SET state = 'removed', pause_reason = NULL,
                    cursor_due_at = ?2, updated_at = ?3
                 WHERE schedule_id = ?1",
                params![id, cursor, at],
            )?;
        }
        ScheduleChange::Create { .. } => {}
        ScheduleChange::Carry => {
            tx.execute(
                "UPDATE schedules SET updated_at = ?2 WHERE schedule_id = ?1",
                params![id, at],
            )?;
        }
    }
    Ok(changes)
}

impl Store {
    /// Stores a proposal with its request ID in one transaction. The same request ID with the
    /// same parameters answers the recorded result; with others, a conflict. Nothing is enabled.
    pub fn propose_schedule(
        &mut self,
        request: &Request,
        schedule: &NewSchedule,
        result_json: &str,
    ) -> Result<ProposeOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let earlier: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT op, params_digest, result_json FROM request_dedup
                 WHERE principal_id = ?1 AND request_id = ?2",
                [&request.principal_id, &request.request_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((op, digest, result)) = earlier {
            return Ok(match result {
                Some(result_json) if op == request.op && digest == request.params_digest => {
                    ProposeOutcome::Replayed { result_json }
                }
                _ => ProposeOutcome::Conflict {
                    op: request.op.clone(),
                },
            });
        }
        tx.execute(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, 'proposed', NULL, ?4, ?5, ?5, ?5, ?5)",
            params![
                schedule.schedule_id,
                schedule.command_id,
                serde_json::to_string(&schedule.definition)?,
                schedule.proposed_by,
                schedule.created_at
            ],
        )?;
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
                result_json
            ],
        )?;
        tx.commit()?;
        Ok(ProposeOutcome::Created)
    }

    /// Every schedule, removed ones included, in the order they were proposed.
    pub fn schedules(&self) -> Result<Vec<ScheduleRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {SCHEDULE_COLUMNS} FROM schedules ORDER BY created_at, rowid"
        ))?;
        let rows = statement
            .query_map([], read_schedule)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(finish_schedule).collect()
    }

    /// One schedule, removed or not.
    pub fn schedule(&self, schedule_id: &str) -> Result<Option<ScheduleRow>, StoreError> {
        select_schedule(&self.conn, schedule_id)
    }

    /// The reason the occurrence a run belongs to was blocked with, or none when the run has no
    /// occurrence or its occurrence was not blocked.
    pub fn occurrence_reason_of(&self, run_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT reason FROM occurrences WHERE run_id = ?1",
                [run_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// The claim transaction: one due occurrence of a schedule the scheduler evaluates. Nothing is
    /// written unless the schedule is still `enabled` at `revision` with its cursor before
    /// `due_at`; then the occurrence and its run or the blocked occurrence are inserted, or
    /// `due_at` is skipped, and the cursor advanced to `due_at`, in one commit.
    pub fn claim_occurrence(
        &mut self,
        schedule_id: &str,
        revision: u64,
        due_at: i64,
        claim: &Claim,
        at: i64,
        crash: &mut dyn FnMut(SchedulePoint) -> bool,
    ) -> Result<ClaimOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(schedule) = select_schedule(&tx, schedule_id)? else {
            return Ok(ClaimOutcome::NotEligible);
        };
        if schedule.state != row_state::ENABLED
            || schedule.revision != revision
            || due_at <= schedule.cursor_due_at
        {
            return Ok(ClaimOutcome::NotEligible);
        }
        let revision = revision_param(revision)?;
        let mut changes = Vec::new();
        let outcome = match claim {
            Claim::Blocked { reason, cause } => {
                tx.execute(
                    "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason,
                        cause, run_id, claimed_at)
                     VALUES (?1, ?2, ?3, 'blocked', ?4, ?5, NULL, ?6)",
                    params![schedule_id, revision, due_at, reason, cause, at],
                )?;
                crate::problems::occurrence_settled(&tx, schedule_id, revision, due_at, at)?;
                stop_at(crash, SchedulePoint::ClaimAfterInsertBlocked)?;
                ClaimOutcome::Blocked {
                    reason: reason.clone(),
                }
            }
            Claim::Run {
                skip_when_ahead: true,
                run,
                ..
            } if !crate::runs::active_runs(&tx, &run.command_id, &run.run_id)?.is_empty() => {
                // Every active run of the command was recorded before this occurrence's would
                // be, so each is ahead of it.
                let group = Group {
                    first: due_at,
                    last: due_at,
                    count: 1,
                };
                if extend_group(&tx, &schedule, &group, OVERLAP)? {
                    stop_at(crash, SchedulePoint::ClaimAfterExtendSkipped)?;
                } else {
                    insert_group(&tx, &schedule, &group, OVERLAP, None, at)?;
                    stop_at(crash, SchedulePoint::ClaimAfterInsertSkipped)?;
                }
                ClaimOutcome::Skipped {
                    reason: OVERLAP.to_owned(),
                }
            }
            Claim::Run {
                run,
                max_queued,
                queue_full_json,
                ..
            } => {
                let queued: i64 = tx.query_row(
                    "SELECT count(*) FROM runs WHERE state = 'queued'",
                    [],
                    |row| row.get(0),
                )?;
                let full = u64::try_from(queued).unwrap_or(u64::MAX) >= *max_queued;
                // The occurrence goes in first, as the registry orders the points; the run it
                // names follows and is linked to it before the commit.
                tx.execute(
                    "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason,
                        run_id, claimed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6)",
                    params![
                        schedule_id,
                        revision,
                        due_at,
                        if full { "blocked" } else { "queued" },
                        full.then_some("queue_full"),
                        at
                    ],
                )?;
                stop_at(
                    crash,
                    if full {
                        SchedulePoint::ClaimAfterInsertBlocked
                    } else {
                        SchedulePoint::ClaimAfterInsertOccurrence
                    },
                )?;
                tx.execute(
                    "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
                        schedule_id, state, requested_at, ended_at, full_file_revision,
                        executable_digest, schema_digest, inputs_json, rejection_json,
                        last_output_seq, flow, title)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'schedule', ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                        ?14, 0, ?15, ?16)",
                    params![
                        run.run_id,
                        run.command_id,
                        run.root_id,
                        run.path,
                        run.name,
                        schedule_id,
                        if full { "rejected" } else { "queued" },
                        run.requested_at,
                        full.then_some(at),
                        run.full_file_revision,
                        run.executable_digest,
                        run.schema_digest,
                        run.inputs_json,
                        full.then_some(queue_full_json.as_str()),
                        run.flow,
                        run.title,
                    ],
                )?;
                tx.execute(
                    "UPDATE occurrences SET run_id = ?4
                     WHERE schedule_id = ?1 AND revision = ?2 AND due_at = ?3",
                    params![schedule_id, revision, due_at, run.run_id],
                )?;
                if full {
                    crate::problems::occurrence_settled(&tx, schedule_id, revision, due_at, at)?;
                }
                if !full {
                    stop_at(crash, SchedulePoint::ClaimAfterInsertRun)?;
                }
                changes.push(RunChange::State {
                    run_id: run.run_id.clone(),
                    command_id: run.command_id.clone(),
                    state: if full { "rejected" } else { "queued" }.to_owned(),
                    at: Some(run.requested_at),
                    rejection_json: full.then(|| queue_full_json.clone()),
                });
                if full {
                    ClaimOutcome::Blocked {
                        reason: "queue_full".to_owned(),
                    }
                } else {
                    ClaimOutcome::Queued
                }
            }
        };
        tx.execute(
            "UPDATE schedules SET cursor_due_at = ?2 WHERE schedule_id = ?1",
            params![schedule_id, due_at],
        )?;
        stop_at(crash, SchedulePoint::ClaimBeforeCommit)?;
        tx.commit()?;
        self.run_changes.extend(changes);
        stop_at(crash, SchedulePoint::ClaimAfterCommit)?;
        Ok(outcome)
    }

    /// The skip transaction: due instants the scheduler will not run, recorded as one group with
    /// the reason and cause, and the cursor advanced to the group's last due instant, after the
    /// same re-read as a claim. Answers whether it wrote the group.
    #[expect(
        clippy::too_many_arguments,
        reason = "the transaction's inputs are the group's columns"
    )]
    pub fn skip_occurrences(
        &mut self,
        schedule_id: &str,
        revision: u64,
        group: &Group,
        reason: &str,
        cause: Option<&str>,
        at: i64,
        crash: &mut dyn FnMut(SchedulePoint) -> bool,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(schedule) = select_schedule(&tx, schedule_id)? else {
            return Ok(false);
        };
        if schedule.state != row_state::ENABLED
            || schedule.revision != revision
            || group.first <= schedule.cursor_due_at
            || group.last < group.first
            || group.count == 0
        {
            return Ok(false);
        }
        if cause.is_some() || !extend_group(&tx, &schedule, group, reason)? {
            insert_group(&tx, &schedule, group, reason, cause, at)?;
        }
        stop_at(crash, SchedulePoint::SkipAfterInsert)?;
        tx.execute(
            "UPDATE schedules SET cursor_due_at = ?2 WHERE schedule_id = ?1",
            params![schedule_id, group.last],
        )?;
        stop_at(crash, SchedulePoint::SkipBeforeCommit)?;
        tx.commit()?;
        stop_at(crash, SchedulePoint::SkipAfterCommit)?;
        Ok(true)
    }

    /// The schedule change transaction for a change that appends no record: a runtime pause, a
    /// resumption of one, and what a version that runs without approval does to its schedules.
    /// Written only when the row still has the state and
    /// revision the decision read ([`StoreError::ScheduleChanged`] otherwise).
    pub fn change_schedule(&mut self, write: &ScheduleWrite) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changes = apply_change(&tx, write)?;
        tx.commit()?;
        self.run_changes.extend(changes);
        Ok(())
    }

    /// Pauses every enabled schedule with the cause, as the runtime does when the chain goes
    /// into lockdown, cancelling their queued runs. Answers how many it paused.
    pub fn pause_enabled_schedules(&mut self, cause: &str, at: i64) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut statement =
                tx.prepare("SELECT schedule_id FROM schedules WHERE state = 'enabled'")?;
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut changes = Vec::new();
        for id in &ids {
            changes.extend(cancel_queued(&tx, id, "paused", Some(cause), at)?);
            tx.execute(
                "UPDATE schedules SET state = 'paused', pause_reason = ?2, updated_at = ?3
                 WHERE schedule_id = ?1",
                params![id, cause, at],
            )?;
        }
        tx.commit()?;
        self.run_changes.extend(changes);
        Ok(ids.len() as u64)
    }

    /// The generation the schedule's latest `schedule_enablement` record named, in the current
    /// chain or one a recovery replaced: what a schedule whose enablement a recovery left behind
    /// still shows. None for a schedule never enabled.
    pub fn last_enablement_generation(&self, schedule_id: &str) -> Result<Option<u64>, StoreError> {
        let generation: Option<i64> = self
            .conn
            .query_row(
                "SELECT json_extract(record_json, '$.payload.generation') FROM policy_records
                 WHERE kind = 'schedule_enablement'
                   AND json_extract(record_json, '$.payload.schedule_id') = ?1
                 ORDER BY chain_id DESC, seq DESC LIMIT 1",
                [schedule_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(generation.and_then(|generation| u64::try_from(generation).ok()))
    }

    /// The generation of the command's latest `admission` record, in the current chain or one a
    /// recovery replaced: what a schedule of its file whose approval a recovery left behind
    /// still shows. None for a command never approved.
    pub fn last_admission_generation(&self, command_id: &str) -> Result<Option<u64>, StoreError> {
        let generation: Option<i64> = self
            .conn
            .query_row(
                "SELECT json_extract(record_json, '$.payload.generation') FROM policy_records
                 WHERE kind = 'admission'
                   AND json_extract(record_json, '$.payload.command_id') = ?1
                 ORDER BY chain_id DESC, seq DESC LIMIT 1",
                [command_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(generation.and_then(|generation| u64::try_from(generation).ok()))
    }

    /// The schedule's occurrence records, settled and skipped, newest due instant first, at most
    /// `limit`.
    pub fn schedule_occurrences(
        &self,
        schedule_id: &str,
        limit: usize,
    ) -> Result<Vec<OccurrenceRecord>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT schedule_id, revision, due_at, NULL, 1, outcome, reason, cause, run_id
             FROM occurrences WHERE schedule_id = ?1
             UNION ALL
             SELECT schedule_id, revision, first_due_at, last_due_at, count, 'skipped', reason,
                    cause, NULL
             FROM skipped_occurrences WHERE schedule_id = ?1
             ORDER BY 3 DESC, 2 DESC LIMIT ?2",
        )?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = statement
            .query_map(params![schedule_id, limit], |row| {
                let revision: i64 = row.get(1)?;
                let count: i64 = row.get(4)?;
                let last: Option<i64> = row.get(3)?;
                Ok(OccurrenceRecord {
                    schedule_id: row.get(0)?,
                    revision: u64::try_from(revision).unwrap_or(0),
                    due_at: row.get(2)?,
                    through_at: last.filter(|_| count > 1),
                    count: u64::try_from(count).unwrap_or(0),
                    outcome: row.get(5)?,
                    reason: row.get(6)?,
                    cause: row.get(7)?,
                    run_id: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
