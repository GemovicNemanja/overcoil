//! The problem log (`spec/protocol/operations.md`, problems; `spec/storage/transactions.md`,
//! problems; decision 0037): one `problems` row per refused human decision, refused or failed run
//! and blocked occurrence that isn't quiet, for the agents that help the person fix it.
//!
//! A run's or an occurrence's row points at what it is about and copies nothing: it is inserted
//! by the transaction that settles the run or the occurrence, through [`run_ended`] and
//! [`occurrence_settled`], so no reader finds one without the other. A refused decision, which
//! writes nothing else, keeps its error object in a commit of its own
//! ([`Store::record_refused_decision`]). Resolution is written by the commit that resolves:
//! a run that ends `succeeded`, an appended admission, an archive, and a decision of the same
//! operation ([`Deciding`]). The retention job deletes a row its lifetime after it was recorded.
//!
//! [`run_kind`] and [`occurrence_recorded`] are the rules alone, so
//! `spec/protocol/fixtures/problems.json` drives them without a store.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::chain::StoreError;
use crate::open::Store;

/// The prefix of a problem ID.
pub const PROBLEM_PREFIX: &str = "prb_";
/// `problems.keep_days` when the settings file gives no valid value.
pub const KEEP_DAYS_DEFAULT: u64 = 30;
/// One day, in milliseconds.
pub const DAY_MS: i64 = 86_400_000;
/// The most step parents a run's origin is followed through, as the runtime's reads follow it.
const ORIGIN_DEPTH: usize = 8;

/// A problem's kind, as the `kind` column and the protocol write it.
pub mod kind {
    pub const DECISION_REFUSED: &str = "decision_refused";
    pub const RUN_REJECTED: &str = "run_rejected";
    pub const RUN_FAILED: &str = "run_failed";
    pub const OCCURRENCE_BLOCKED: &str = "occurrence_blocked";
}

/// What resolved a problem, the first of these to happen; when one event meets two, the earlier
/// in this order names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// A run of the command, requested after the problem was recorded, ended `succeeded`.
    LaterSuccess,
    /// An admission of the command was appended.
    Approved,
    /// The command was archived.
    Archived,
    /// The same decision operation committed a decision about the same command, or any of its
    /// decisions for a refusal that names no command.
    Decided,
}

impl Resolution {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LaterSuccess => "later_success",
            Self::Approved => "approved",
            Self::Archived => "archived",
            Self::Decided => "decided",
        }
    }
}

/// Which problems a read selects by their resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemState {
    Open,
    Resolved,
    All,
}

/// The kind of problem a run that ended in `state` records, or none. `requested_by` is the run's
/// own requester kind, `origin` its origin's (the run itself unless a flow requested it), and
/// `rejection_code` the code of its rejection. A verification's runs record none, since the
/// verification's record holds their outcome; a run a schedule requested that is refused records
/// none, since its occurrence's problem stands for it; and a run the person declined is their own
/// answer. A rejection whose code can't be read is recorded.
pub fn run_kind(
    state: &str,
    requested_by: &str,
    origin: &str,
    rejection_code: Option<&str>,
) -> Option<&'static str> {
    if origin == "verification" {
        return None;
    }
    match state {
        "rejected" if requested_by == "schedule" => None,
        "rejected" if rejection_code == Some("confirmation_declined") => None,
        "rejected" => Some(kind::RUN_REJECTED),
        "failed" | "timed_out" | "interrupted_unknown" => Some(kind::RUN_FAILED),
        _ => None,
    }
}

/// Whether an occurrence blocked with this reason and cause records a problem: every blocked
/// occurrence but a quiet one, blocked for `overlap`, `revised`, `removed` or `cancelled`, or
/// `paused` by the person.
pub fn occurrence_recorded(reason: Option<&str>, cause: Option<&str>) -> bool {
    !matches!(
        (reason, cause),
        (Some("overlap" | "revised" | "removed" | "cancelled"), _)
            | (Some("paused"), Some("person"))
    )
}

/// The ID of a problem the store records itself: its instant and the first ten bytes of the
/// SHA-256 of what it points at, so one run or occurrence never names two problems.
fn derived_id(at: i64, about: &[&str]) -> String {
    let mut digest = Sha256::new();
    for part in about {
        digest.update(part.as_bytes());
        digest.update([0]);
    }
    let digest = digest.finalize();
    let mut bytes = [0u8; 10];
    bytes.copy_from_slice(&digest[..10]);
    crate::ids::encode(PROBLEM_PREFIX, at, &bytes)
}

/// Whether the store holds the log. A store a test built with an earlier release's steps, to
/// stand for that release's store, holds none until the runtime migrates it, and its writes
/// record and resolve nothing.
fn logged(tx: &Connection) -> Result<bool, StoreError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'problems')",
        [],
        |row| row.get(0),
    )?)
}

/// The requester kind of a run's origin: the run's own unless a flow requested it, and otherwise
/// the origin of the flow run its step parent names.
fn origin_of(tx: &Connection, run_id: &str, requested_by: &str) -> Result<String, StoreError> {
    let mut by = requested_by.to_owned();
    let mut id = run_id.to_owned();
    for _ in 0..ORIGIN_DEPTH {
        if by != "flow" {
            break;
        }
        let parent: Option<String> = tx
            .query_row(
                "SELECT flow_run_id FROM flow_step_runs WHERE run_id = ?1",
                [&id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(parent) = parent else { break };
        let parent_by: Option<String> = tx
            .query_row(
                "SELECT requested_by FROM runs WHERE run_id = ?1",
                [&parent],
                |row| row.get(0),
            )
            .optional()?;
        let Some(parent_by) = parent_by else { break };
        by = parent_by;
        id = parent;
    }
    Ok(by)
}

/// Records what a run that just ended says, inside the transaction that ended it: a
/// `run_rejected` or `run_failed` problem as [`run_kind`] decides, and for a run that ended
/// `succeeded` the resolution of its command's problems recorded before it was requested. A
/// run that hasn't ended, or that already has its problem, changes nothing.
pub(crate) fn run_ended(tx: &Connection, run_id: &str, at: i64) -> Result<(), StoreError> {
    if !logged(tx)? {
        return Ok(());
    }
    type Ended = (String, String, String, Option<String>, i64);
    let found: Option<Ended> = tx
        .query_row(
            "SELECT state, requested_by, command_id, json_extract(rejection_json, '$.code'),
                requested_at
             FROM runs WHERE run_id = ?1",
            [run_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((state, requested_by, command_id, code, requested_at)) = found else {
        return Ok(());
    };
    let origin = origin_of(tx, run_id, &requested_by)?;
    if state == "succeeded" {
        // A verification's run tries a revision that may not be the approved one, so it says
        // nothing about whether the command's problems were dealt with.
        if origin != "verification" {
            tx.execute(
                "UPDATE problems SET resolved_at = max(?2, recorded_at), resolved_by = ?3
                 WHERE command_id = ?1 AND resolved_at IS NULL AND kind <> ?4
                   AND recorded_at < ?5",
                params![
                    command_id,
                    at,
                    Resolution::LaterSuccess.as_str(),
                    kind::DECISION_REFUSED,
                    requested_at
                ],
            )?;
        }
        return Ok(());
    }
    let Some(kind) = run_kind(&state, &requested_by, &origin, code.as_deref()) else {
        return Ok(());
    };
    tx.execute(
        "INSERT INTO problems (problem_id, kind, recorded_at, command_id, run_id)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT DO NOTHING",
        params![
            derived_id(at, &["run", run_id]),
            kind,
            at,
            command_id,
            run_id
        ],
    )?;
    Ok(())
}

/// [`run_ended`] for every run that ended at `at` with no problem yet, for a transaction that
/// ends runs in bulk, such as recovery.
pub(crate) fn runs_ended_at(tx: &Connection, at: i64) -> Result<(), StoreError> {
    if !logged(tx)? {
        return Ok(());
    }
    let run_ids: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT run_id FROM runs
             WHERE ended_at = ?1
               AND state IN ('rejected', 'failed', 'timed_out', 'interrupted_unknown')
               AND run_id NOT IN (SELECT run_id FROM problems WHERE run_id IS NOT NULL)
             ORDER BY run_id",
        )?;
        statement
            .query_map([at], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    for run_id in run_ids {
        run_ended(tx, &run_id, at)?;
    }
    Ok(())
}

/// Records an occurrence that was just settled, inside the transaction that settled it: an
/// `occurrence_blocked` problem when it is blocked for a reason that isn't quiet, carrying the
/// command of the run its claim created, or its schedule's. The row names the occurrence alone;
/// the run is read from the occurrence when the problem is served.
pub(crate) fn occurrence_settled(
    tx: &Connection,
    schedule_id: &str,
    revision: i64,
    due_at: i64,
    at: i64,
) -> Result<(), StoreError> {
    if !logged(tx)? {
        return Ok(());
    }
    type Settled = (String, Option<String>, Option<String>, String);
    let found: Option<Settled> = tx
        .query_row(
            "SELECT o.outcome, o.reason, o.cause,
                COALESCE((SELECT r.command_id FROM runs r WHERE r.run_id = o.run_id),
                    s.command_id)
             FROM occurrences o JOIN schedules s ON s.schedule_id = o.schedule_id
             WHERE o.schedule_id = ?1 AND o.revision = ?2 AND o.due_at = ?3",
            params![schedule_id, revision, due_at],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((outcome, reason, cause, command_id)) = found else {
        return Ok(());
    };
    if outcome != "blocked" || !occurrence_recorded(reason.as_deref(), cause.as_deref()) {
        return Ok(());
    }
    let (revision_text, due_text) = (revision.to_string(), due_at.to_string());
    tx.execute(
        "INSERT INTO problems (problem_id, kind, recorded_at, command_id, schedule_id, revision,
            due_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT DO NOTHING",
        params![
            derived_id(at, &["occurrence", schedule_id, &revision_text, &due_text]),
            kind::OCCURRENCE_BLOCKED,
            at,
            command_id,
            schedule_id,
            revision,
            due_at
        ],
    )?;
    Ok(())
}

/// [`occurrence_settled`] for the occurrence whose claim created `run_id`, when it has one.
pub(crate) fn occurrence_of_run_settled(
    tx: &Connection,
    run_id: &str,
    at: i64,
) -> Result<(), StoreError> {
    let key: Option<(String, i64, i64)> = tx
        .query_row(
            "SELECT schedule_id, revision, due_at FROM occurrences WHERE run_id = ?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match key {
        Some((schedule_id, revision, due_at)) => {
            occurrence_settled(tx, &schedule_id, revision, due_at, at)
        }
        None => Ok(()),
    }
}

/// Resolves every open problem of the command, of every kind, as an admission or an archive
/// does, inside the commit that appends it.
pub(crate) fn command_resolved(
    tx: &Connection,
    command_id: &str,
    by: Resolution,
    at: i64,
) -> Result<(), StoreError> {
    if !logged(tx)? {
        return Ok(());
    }
    tx.execute(
        "UPDATE problems SET resolved_at = max(?2, recorded_at), resolved_by = ?3
         WHERE command_id = ?1 AND resolved_at IS NULL",
        params![command_id, at, by.as_str()],
    )?;
    Ok(())
}

/// The human decision the runtime is serving while it holds the store, which the decision's own
/// commit resolves the refused decisions of: its operation, and every command its parameters
/// name by `command_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deciding {
    pub operation: String,
    pub commands: Vec<String>,
}

/// Resolves, as `decided`, the open refused decisions of the decision's operation about a
/// command it names, and those of its operation that name no command, inside the commit that
/// makes the decision.
pub(crate) fn decided(
    tx: &Connection,
    deciding: Option<&Deciding>,
    at: i64,
) -> Result<u64, StoreError> {
    let Some(deciding) = deciding else {
        return Ok(0);
    };
    if !logged(tx)? {
        return Ok(0);
    }
    let commands = serde_json::to_string(&deciding.commands)?;
    let resolved = tx.execute(
        "UPDATE problems SET resolved_at = max(?2, recorded_at), resolved_by = ?3
         WHERE kind = ?4 AND decision = ?1 AND resolved_at IS NULL
           AND (command_id IS NULL
                OR command_id IN (SELECT value FROM json_each(?5)))",
        params![
            deciding.operation,
            at,
            Resolution::Decided.as_str(),
            kind::DECISION_REFUSED,
            commands
        ],
    )?;
    Ok(resolved as u64)
}

/// A refused human decision's problem, as the approval endpoint records it before it answers:
/// the error object it answered, the decision's own operation, whether its challenge or the
/// decision itself was refused, and the command it names. Nothing of the decision's parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedDecision {
    pub problem_id: String,
    pub recorded_at: i64,
    pub operation: String,
    /// `challenge` or `decision`.
    pub stage: String,
    pub command_id: Option<String>,
    pub error_json: String,
}

/// A problem's row, as the runtime reads it to serve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemRow {
    pub problem_id: String,
    pub kind: String,
    pub recorded_at: i64,
    pub command_id: Option<String>,
    pub run_id: Option<String>,
    /// The occurrence an `occurrence_blocked` problem names: its schedule, revision and due
    /// instant.
    pub occurrence: Option<(String, i64, i64)>,
    pub decision: Option<String>,
    pub stage: Option<String>,
    pub error_json: Option<String>,
    pub resolved_at: Option<i64>,
    pub resolved_by: Option<String>,
}

const PROBLEM_COLUMNS: &str = "problem_id, kind, recorded_at, command_id, run_id, schedule_id,
    revision, due_at, decision, stage, error_json, resolved_at, resolved_by";

fn read_problem(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProblemRow> {
    let schedule_id: Option<String> = row.get(5)?;
    let revision: Option<i64> = row.get(6)?;
    let due_at: Option<i64> = row.get(7)?;
    Ok(ProblemRow {
        problem_id: row.get(0)?,
        kind: row.get(1)?,
        recorded_at: row.get(2)?,
        command_id: row.get(3)?,
        run_id: row.get(4)?,
        occurrence: match (schedule_id, revision, due_at) {
            (Some(schedule_id), Some(revision), Some(due_at)) => {
                Some((schedule_id, revision, due_at))
            }
            _ => None,
        },
        decision: row.get(8)?,
        stage: row.get(9)?,
        error_json: row.get(10)?,
        resolved_at: row.get(11)?,
        resolved_by: row.get(12)?,
    })
}

/// Which problems [`Store::problems`] reads: of the kinds listed, of one command when one is
/// named, in the state asked for, after a place, at most `limit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemQuery {
    pub kinds: Vec<String>,
    pub command_id: Option<String>,
    pub state: ProblemState,
    /// The instant and the problem ID of the row a page ended with.
    pub after: Option<(i64, String)>,
    pub limit: usize,
}

/// The occurrence an `occurrence_blocked` problem names, as it reads now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProblemOccurrence {
    pub outcome: String,
    pub reason: Option<String>,
    pub cause: Option<String>,
    pub run_id: Option<String>,
    /// The schedule's command.
    pub command_id: String,
}

impl Store {
    /// Records a refused human decision's problem in a commit of its own, which appends nothing
    /// and changes no row a decision, a gate, the review state or an approval reads.
    pub fn record_refused_decision(&mut self, refused: &RefusedDecision) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO problems (problem_id, kind, recorded_at, command_id, decision, stage,
                error_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                refused.problem_id,
                kind::DECISION_REFUSED,
                refused.recorded_at,
                refused.command_id,
                refused.operation,
                refused.stage,
                refused.error_json
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Sets the human decision the runtime serves while it holds the store, or none: every
    /// decision commit made meanwhile resolves the refused decisions it decides again.
    pub fn set_deciding(&mut self, deciding: Option<Deciding>) {
        self.deciding = deciding;
    }

    /// Resolves, in a commit of its own, the refused decisions a decision that already committed
    /// decides again: for a decision whose commit didn't, so none stays open. Answers how many.
    pub fn resolve_decided(&mut self, deciding: &Deciding, at: i64) -> Result<u64, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let resolved = decided(&tx, Some(deciding), at)?;
        if resolved > 0 {
            tx.commit()?;
        }
        Ok(resolved)
    }

    /// Sets how many days the retention job keeps a problem after it was recorded: the settings
    /// file's `problems.keep_days`, as its latest read gives it.
    pub fn set_problem_keep_days(&mut self, days: u64) {
        let days = i64::try_from(days).unwrap_or(i64::MAX);
        self.problem_lifetime_ms = days.saturating_mul(DAY_MS);
    }

    /// The problems the query selects, newest first by `recorded_at`, then by problem ID.
    pub fn problems(&self, query: &ProblemQuery) -> Result<Vec<ProblemRow>, StoreError> {
        let kinds = serde_json::to_string(&query.kinds)?;
        let state = match query.state {
            ProblemState::Open => 0,
            ProblemState::Resolved => 1,
            ProblemState::All => 2,
        };
        let (after_at, after_id) = match &query.after {
            Some((at, id)) => (Some(*at), Some(id.as_str())),
            None => (None, None),
        };
        let limit = i64::try_from(query.limit).unwrap_or(i64::MAX);
        let mut statement = self.conn.prepare(&format!(
            "SELECT {PROBLEM_COLUMNS} FROM problems
             WHERE kind IN (SELECT value FROM json_each(?1))
               AND (?2 IS NULL OR command_id = ?2)
               AND (?3 = 2 OR (?3 = 0) = (resolved_at IS NULL))
               AND (?4 IS NULL OR recorded_at < ?4 OR (recorded_at = ?4 AND problem_id > ?5))
             ORDER BY recorded_at DESC, problem_id
             LIMIT ?6"
        ))?;
        let rows = statement
            .query_map(
                params![kinds, query.command_id, state, after_at, after_id, limit],
                read_problem,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The position of the problem recorded last, 0 when there is none: where
    /// [`Store::problems_after`] starts for a reader that wants only the problems recorded from
    /// now on.
    pub fn last_problem_position(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT coalesce(max(rowid), 0) FROM problems", [], |row| {
                row.get(0)
            })?)
    }

    /// At most `limit` problems recorded after `position`, in the order they were recorded,
    /// each with its own position. A position is the row's place in the table, which grows with
    /// every problem recorded, so it orders problems whatever their recorded instants say.
    pub fn problems_after(
        &self,
        position: i64,
        limit: usize,
    ) -> Result<Vec<(i64, ProblemRow)>, StoreError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut statement = self.conn.prepare(&format!(
            "SELECT {PROBLEM_COLUMNS}, rowid FROM problems WHERE rowid > ?1 ORDER BY rowid LIMIT ?2"
        ))?;
        let rows = statement
            .query_map(params![position, limit], |row| {
                Ok((row.get(13)?, read_problem(row)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// One problem, resolved or not.
    pub fn problem(&self, problem_id: &str) -> Result<Option<ProblemRow>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {PROBLEM_COLUMNS} FROM problems WHERE problem_id = ?1"),
                [problem_id],
                read_problem,
            )
            .optional()?)
    }

    /// The problem of a run, when it has one: its own, or the problem of the occurrence its
    /// claim created it for.
    pub fn problem_of_run(&self, run_id: &str) -> Result<Option<ProblemRow>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {PROBLEM_COLUMNS} FROM problems
                     WHERE run_id = ?1
                        OR (schedule_id, revision, due_at) IN (
                            SELECT schedule_id, revision, due_at FROM occurrences
                            WHERE run_id = ?1)"
                ),
                [run_id],
                read_problem,
            )
            .optional()?)
    }

    /// The occurrence a problem names, as it reads now.
    pub fn problem_occurrence(
        &self,
        schedule_id: &str,
        revision: i64,
        due_at: i64,
    ) -> Result<Option<ProblemOccurrence>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT o.outcome, o.reason, o.cause, o.run_id, s.command_id
                 FROM occurrences o JOIN schedules s ON s.schedule_id = o.schedule_id
                 WHERE o.schedule_id = ?1 AND o.revision = ?2 AND o.due_at = ?3",
                params![schedule_id, revision, due_at],
                |row| {
                    Ok(ProblemOccurrence {
                        outcome: row.get(0)?,
                        reason: row.get(1)?,
                        cause: row.get(2)?,
                        run_id: row.get(3)?,
                        command_id: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }
}

/// Deletes every problem recorded more than `lifetime_ms` before `now_ms`, resolved or not, in
/// the retention job's batch. Answers how many.
pub(crate) fn delete_expired(
    tx: &Connection,
    now_ms: i64,
    lifetime_ms: i64,
) -> Result<u64, StoreError> {
    let removed = tx.execute(
        "DELETE FROM problems WHERE recorded_at < ?1",
        [now_ms.saturating_sub(lifetime_ms)],
    )?;
    Ok(removed as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_ids_are_problem_ids_and_differ_by_what_they_point_at() {
        let run = derived_id(1_772_442_240_000, &["run", "run_a"]);
        assert!(crate::ids::is_id(&run, PROBLEM_PREFIX));
        assert_eq!(run, derived_id(1_772_442_240_000, &["run", "run_a"]));
        assert_ne!(run, derived_id(1_772_442_240_000, &["run", "run_b"]));
        assert_ne!(
            derived_id(0, &["occurrence", "a", "1", "2"]),
            derived_id(0, &["occurrence", "a", "12", ""])
        );
    }

    #[test]
    fn quiet_occurrences_and_the_persons_answers_record_nothing() {
        for reason in ["overlap", "revised", "removed", "cancelled"] {
            assert!(!occurrence_recorded(Some(reason), None), "{reason}");
        }
        assert!(!occurrence_recorded(Some("paused"), Some("person")));
        assert!(occurrence_recorded(Some("paused"), Some("interrupted_run")));
        assert!(occurrence_recorded(Some("paused"), Some("lockdown")));
        assert!(occurrence_recorded(
            Some("needs_review"),
            Some("file_changed")
        ));
        assert!(occurrence_recorded(Some("not_approved"), None));
    }

    #[test]
    fn a_rejection_whose_code_cant_be_read_is_recorded() {
        assert_eq!(
            run_kind("rejected", "principal", "principal", None),
            Some(kind::RUN_REJECTED)
        );
        assert_eq!(run_kind("succeeded", "principal", "principal", None), None);
        assert_eq!(run_kind("cancelled", "flow", "schedule", None), None);
        assert_eq!(
            run_kind("rejected", "flow", "schedule", Some("not_approved")),
            Some(kind::RUN_REJECTED)
        );
        assert_eq!(run_kind("failed", "flow", "verification", None), None);
    }
}
