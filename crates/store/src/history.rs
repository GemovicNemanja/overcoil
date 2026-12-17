//! The reads `history.list` is built from (`spec/protocol/operations.md`): runs, the revisions a
//! principal wrote, verifications and schedule occurrences, each filtered by command and by the
//! instant the history entry carries, and each read one page at a time. The runtime decides what
//! a principal may see and how each record reads; these reads only select rows.
//!
//! Every read lists its rows in the order `history.list` lists entries, newest first and then by
//! entry ID, so a page of every kind is the first rows of each read after the same place. The
//! store computes an entry ID with the SQL function `history_entry_id`, which [`register`] adds
//! to the connection, so a read sorts and resumes by it without reading the rows before it.

use overcoil_protocol::ops::SubjectKind;
use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, params};

use crate::chain::StoreError;
use crate::crypto::sha256_hex;
use crate::open::Store;
use crate::runs::{RUN_COLUMNS, RunRow, RunsOf, read_run};

/// The entry ID of a record: `h_` and 32 hexadecimal digits of the SHA-256 of its kind and the
/// parts of its identity, each apart from the next by a NUL. The same record has the same ID in
/// every listing and after a restart.
pub fn entry_id(kind: SubjectKind, identity: &[&str]) -> String {
    entry_id_of(kind.as_str(), identity)
}

fn entry_id_of(kind: &str, identity: &[&str]) -> String {
    let mut bytes = kind.as_bytes().to_vec();
    for part in identity {
        bytes.push(0);
        bytes.extend_from_slice(part.as_bytes());
    }
    let digest = sha256_hex(&bytes);
    format!("h_{}", &digest[..32])
}

/// Adds `history_entry_id(kind, part, ...)` to `conn`: [`entry_id`] of the kind and the parts,
/// an integer part read as its decimal digits.
pub(crate) fn register(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        "history_entry_id",
        -1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let mut parts = Vec::with_capacity(ctx.len());
            for index in 0..ctx.len() {
                parts.push(match ctx.get_raw(index) {
                    ValueRef::Integer(value) => value.to_string(),
                    ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
                    _ => {
                        return Err(rusqlite::Error::UserFunctionError(
                            "history_entry_id takes text and integers".into(),
                        ));
                    }
                });
            }
            let Some((kind, identity)) = parts.split_first() else {
                return Err(rusqlite::Error::UserFunctionError(
                    "history_entry_id takes a kind".into(),
                ));
            };
            let identity: Vec<&str> = identity.iter().map(String::as_str).collect();
            Ok(entry_id_of(kind, &identity))
        },
    )
}

/// Where a history entry sorts: its instant and its entry ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryKey {
    pub at: i64,
    pub entry_id: String,
}

/// Which rows of a read a page takes: those after `after`, newest first and then by entry ID,
/// or from the newest when it is none, and at most `limit` of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    pub after: Option<HistoryKey>,
    pub limit: usize,
}

impl HistoryPage {
    /// The page's parameters as each read binds them: the instant and entry ID it resumes after,
    /// both none from the newest, and the limit.
    fn params(&self) -> (Option<i64>, Option<&str>, i64) {
        (
            self.after.as_ref().map(|key| key.at),
            self.after.as_ref().map(|key| key.entry_id.as_str()),
            i64::try_from(self.limit).unwrap_or(i64::MAX),
        )
    }
}

/// Which records a history read selects: at most one command, and an instant range, `since`
/// included and `until` excluded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryFilter {
    pub command_id: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    /// Only the entries of these commands, for a principal that sees only some of them; none
    /// for one that sees every command.
    pub visible: Option<Vec<String>>,
}

impl HistoryFilter {
    /// [`HistoryFilter::visible`] as a JSON array a query reads with `json_each`, or null.
    fn visible_json(&self) -> Option<String> {
        self.visible
            .as_ref()
            .map(|ids| serde_json::Value::from(ids.clone()).to_string())
    }
}

/// A command revision a principal wrote through a managed write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenRevision {
    pub command_id: String,
    pub full_file_revision: String,
    /// `managed` or `adoption`.
    pub origin: String,
    pub written_by: String,
    pub first_observed_at: i64,
}

/// A `verifications` row, without its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRow {
    pub verification_id: String,
    pub command_id: String,
    pub principal_id: String,
    pub state: String,
    pub started_at: i64,
    pub rejection_json: Option<String>,
}

/// One occurrence record: a settled occurrence, or a group of skipped ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OccurrenceRow {
    pub schedule_id: String,
    pub command_id: String,
    pub revision: i64,
    /// The due instant, or the first of a group.
    pub due_at: i64,
    /// The last due instant of a group; none for a single occurrence.
    pub through_at: Option<i64>,
    pub count: i64,
    /// `queued`, `dispatched`, `blocked` or `skipped`.
    pub outcome: String,
    pub reason: Option<String>,
    /// The cause the reason carries, when it lists causes.
    pub cause: Option<String>,
    pub run_id: Option<String>,
}

impl Store {
    /// Runs requested at or after `since` and before `until`, of one command when the filter
    /// names one, among the runs `of` selects by their origin; the page's rows, newest request
    /// first, then by entry ID. A run's origin is the run itself when it is no step run, and
    /// otherwise the origin of the flow run its parentage names (`spec/protocol/operations.md`,
    /// whose run it is). A step run that isn't detached is left out: its flow's run stands for
    /// it.
    pub fn history_runs(
        &self,
        of: RunsOf<'_>,
        filter: &HistoryFilter,
        page: &HistoryPage,
    ) -> Result<Vec<RunRow>, StoreError> {
        let (principal_id, scheduled) = of.params();
        let (after_at, after_id, limit) = page.params();
        // The origin is read only for a run a read limited to a principal could leave out, and
        // only for the rows the page reaches.
        let mut statement = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM runs
             WHERE runs.run_id NOT IN (SELECT run_id FROM flow_step_runs WHERE detached = 0)
               AND (?2 IS NULL OR runs.command_id = ?2)
               AND (?10 IS NULL OR runs.command_id IN (SELECT value FROM json_each(?10)))
               AND (?3 IS NULL OR runs.requested_at >= ?3)
               AND (?4 IS NULL OR runs.requested_at < ?4)
               AND (?6 IS NULL OR runs.requested_at < ?6
                    OR (runs.requested_at = ?6 AND history_entry_id(?9, runs.run_id) > ?7))
               AND (?1 IS NULL OR EXISTS (
                   WITH RECURSIVE up (run_id) AS (
                     SELECT runs.run_id
                     UNION ALL
                     SELECT s.flow_run_id FROM flow_step_runs s JOIN up ON s.run_id = up.run_id
                   )
                   SELECT 1 FROM up JOIN runs o ON o.run_id = up.run_id
                   WHERE up.run_id NOT IN (SELECT run_id FROM flow_step_runs)
                     AND (o.principal_id = ?1 OR (?5 AND o.requested_by = 'schedule'))))
             ORDER BY runs.requested_at DESC, history_entry_id(?9, runs.run_id)
             LIMIT ?8"
        ))?;
        let rows = statement
            .query_map(
                params![
                    principal_id,
                    filter.command_id,
                    filter.since,
                    filter.until,
                    scheduled,
                    after_at,
                    after_id,
                    limit,
                    SubjectKind::Run.as_str(),
                    filter.visible_json(),
                ],
                read_run,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The revisions `principal_id` wrote through a managed write, first observed at or after
    /// `since` and before `until`; the page's rows, newest first, then by entry ID.
    pub fn written_revisions(
        &self,
        principal_id: &str,
        filter: &HistoryFilter,
        page: &HistoryPage,
    ) -> Result<Vec<WrittenRevision>, StoreError> {
        let (after_at, after_id, limit) = page.params();
        let mut statement = self.conn.prepare(
            "SELECT command_id, full_file_revision, origin, written_by, first_observed_at
             FROM command_revisions
             WHERE written_by = ?1 AND origin IN ('managed', 'adoption')
               AND (?2 IS NULL OR command_id = ?2)
               AND (?9 IS NULL OR command_id IN (SELECT value FROM json_each(?9)))
               AND (?3 IS NULL OR first_observed_at >= ?3)
               AND (?4 IS NULL OR first_observed_at < ?4)
               AND (?5 IS NULL OR first_observed_at < ?5
                    OR (first_observed_at = ?5
                        AND history_entry_id(?8, command_id, full_file_revision) > ?6))
             ORDER BY first_observed_at DESC, history_entry_id(?8, command_id, full_file_revision)
             LIMIT ?7",
        )?;
        let rows = statement
            .query_map(
                params![
                    principal_id,
                    filter.command_id,
                    filter.since,
                    filter.until,
                    after_at,
                    after_id,
                    limit,
                    SubjectKind::Proposal.as_str(),
                    filter.visible_json(),
                ],
                |row| {
                    Ok(WrittenRevision {
                        command_id: row.get(0)?,
                        full_file_revision: row.get(1)?,
                        origin: row.get(2)?,
                        written_by: row.get(3)?,
                        first_observed_at: row.get(4)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The verifications `principal_id` requested, started at or after `since` and before
    /// `until`; the page's rows, newest first, then by entry ID.
    pub fn history_verifications(
        &self,
        principal_id: &str,
        filter: &HistoryFilter,
        page: &HistoryPage,
    ) -> Result<Vec<VerificationRow>, StoreError> {
        let (after_at, after_id, limit) = page.params();
        let mut statement = self.conn.prepare(
            "SELECT verification_id, command_id, principal_id, state, started_at, rejection_json
             FROM verifications
             WHERE principal_id = ?1
               AND (?2 IS NULL OR command_id = ?2)
               AND (?9 IS NULL OR command_id IN (SELECT value FROM json_each(?9)))
               AND (?3 IS NULL OR started_at >= ?3)
               AND (?4 IS NULL OR started_at < ?4)
               AND (?5 IS NULL OR started_at < ?5
                    OR (started_at = ?5 AND history_entry_id(?8, verification_id) > ?6))
             ORDER BY started_at DESC, history_entry_id(?8, verification_id)
             LIMIT ?7",
        )?;
        let rows = statement
            .query_map(
                params![
                    principal_id,
                    filter.command_id,
                    filter.since,
                    filter.until,
                    after_at,
                    after_id,
                    limit,
                    SubjectKind::Verification.as_str(),
                    filter.visible_json(),
                ],
                |row| {
                    Ok(VerificationRow {
                        verification_id: row.get(0)?,
                        command_id: row.get(1)?,
                        principal_id: row.get(2)?,
                        state: row.get(3)?,
                        started_at: row.get(4)?,
                        rejection_json: row.get(5)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every occurrence record, settled or skipped, whose due instant (the first of a group) is
    /// at or after `since` and before `until`, of the schedules of one command when the filter
    /// names one; the page's rows, newest first, then by entry ID.
    pub fn history_occurrences(
        &self,
        filter: &HistoryFilter,
        page: &HistoryPage,
    ) -> Result<Vec<OccurrenceRow>, StoreError> {
        let (after_at, after_id, limit) = page.params();
        let mut statement = self.conn.prepare(
            "SELECT schedule_id, command_id, revision, due_at, through_at, count, outcome, reason,
                    run_id, cause
             FROM (
               SELECT o.schedule_id, s.command_id, o.revision, o.due_at, NULL AS through_at,
                      1 AS count, o.outcome, o.reason, o.run_id, o.cause
               FROM occurrences o JOIN schedules s ON s.schedule_id = o.schedule_id
               WHERE (?1 IS NULL OR s.command_id = ?1)
                 AND (?8 IS NULL OR s.command_id IN (SELECT value FROM json_each(?8)))
                 AND (?2 IS NULL OR o.due_at >= ?2)
                 AND (?3 IS NULL OR o.due_at < ?3)
                 AND (?4 IS NULL OR o.due_at <= ?4)
               UNION ALL
               SELECT k.schedule_id, s.command_id, k.revision, k.first_due_at, k.last_due_at,
                      k.count, 'skipped', k.reason, NULL, k.cause
               FROM skipped_occurrences k JOIN schedules s ON s.schedule_id = k.schedule_id
               WHERE (?1 IS NULL OR s.command_id = ?1)
                 AND (?8 IS NULL OR s.command_id IN (SELECT value FROM json_each(?8)))
                 AND (?2 IS NULL OR k.first_due_at >= ?2)
                 AND (?3 IS NULL OR k.first_due_at < ?3)
                 AND (?4 IS NULL OR k.first_due_at <= ?4)
             )
             WHERE ?4 IS NULL OR due_at < ?4
                OR history_entry_id(?7, schedule_id, revision, due_at) > ?5
             ORDER BY due_at DESC, history_entry_id(?7, schedule_id, revision, due_at)
             LIMIT ?6",
        )?;
        let rows = statement
            .query_map(
                params![
                    filter.command_id,
                    filter.since,
                    filter.until,
                    after_at,
                    after_id,
                    limit,
                    SubjectKind::ScheduleOccurrence.as_str(),
                    filter.visible_json(),
                ],
                |row| {
                    Ok(OccurrenceRow {
                        schedule_id: row.get(0)?,
                        command_id: row.get(1)?,
                        revision: row.get(2)?,
                        due_at: row.get(3)?,
                        through_at: row.get(4)?,
                        count: row.get(5)?,
                        outcome: row.get(6)?,
                        reason: row.get(7)?,
                        run_id: row.get(8)?,
                        cause: row.get(9)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
