//! The retention job's transaction (`spec/storage/retention.md`, `spec/storage/transactions.md`,
//! retention): which terminal runs lose their output and result under the age, count and
//! output-budget limits, global and per command; repair packages past the age limit; artifacts
//! whose expiry passed; deduplication records past their window; problems past their lifetime;
//! presence challenges nobody consumed that expired; and source revisions no longer protected.
//! The limits are the chain's ([`crate::limits`]). Each batch is one commit, and the artifact
//! files it marks are deleted by the caller only after the commit returns.
//!
//! [`losing_payloads`] is the pure walk `spec/storage/fixtures/retention.json` pins.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{TransactionBehavior, params};

pub use overcoil_protocol::ops::{RetentionPreview, RetentionUsage};

use crate::artifacts::{MarkedArtifact, RetentionPoint};
use crate::chain::StoreError;
use crate::limits::Limits;
use crate::open::Store;

pub use crate::limits::{RUN_MAX_AGE_MS, RUN_MAX_COUNT, RUN_MAX_OUTPUT_BYTES};
/// The deduplication window: 24 hours after `submitted_at`.
pub const DEDUP_WINDOW_MS: i64 = 86_400_000;
/// The most runs one batch removes the payloads of, so a batch's commit stays short.
pub const BATCH_RUNS: usize = 500;

/// The run payload limits: global ones, or a command's with each value set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunLimits {
    pub max_age_ms: i64,
    pub max_count: u64,
    pub max_output_bytes: u64,
}

impl RunLimits {
    /// The defaults `ARCHITECTURE.md` §8.5 fixes.
    pub const DEFAULT: Self = Self {
        max_age_ms: RUN_MAX_AGE_MS,
        max_count: RUN_MAX_COUNT,
        max_output_bytes: RUN_MAX_OUTPUT_BYTES,
    };
}

/// A command's own limits: each value that is set, and none where the global one applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CommandLimits {
    pub max_age_ms: Option<i64>,
    pub max_count: Option<u64>,
    pub max_output_bytes: Option<u64>,
    /// The own values the person approved as a loosening for this command alone.
    pub loosened: Loosened,
}

/// Which of a command's own limits are a loosening the person approved for it alone: each
/// applies to its runs in place of the global value, and the global count and budget, which every
/// other command shares, leave its runs out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Loosened {
    pub max_age_ms: bool,
    pub max_count: bool,
    pub max_output_bytes: bool,
}

impl CommandLimits {
    /// The limits a run of the command is held to: each own value where it is smaller than the
    /// global one or a loosening approved for it, the global value otherwise.
    pub fn within(&self, global: RunLimits) -> RunLimits {
        fn pick<T: Ord + Copy>(own: Option<T>, global: T, loosened: bool) -> T {
            match own {
                Some(own) if loosened => own,
                Some(own) => own.min(global),
                None => global,
            }
        }
        RunLimits {
            max_age_ms: pick(self.max_age_ms, global.max_age_ms, self.loosened.max_age_ms),
            max_count: pick(self.max_count, global.max_count, self.loosened.max_count),
            max_output_bytes: pick(
                self.max_output_bytes,
                global.max_output_bytes,
                self.loosened.max_output_bytes,
            ),
        }
    }
}

/// A terminal run whose payloads are still kept, as the walk reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub run_id: String,
    pub command_id: String,
    pub ended_at: i64,
    /// The captured bytes of both streams.
    pub output_bytes: u64,
}

/// What is already kept, for one scope: the global limits or one command's. Each limit a run
/// fails is spent: every later run that is held to it loses too.
#[derive(Debug, Default)]
struct Kept {
    count: u64,
    bytes: u64,
    spent: Loosened,
}

impl Kept {
    /// Which limits `run` fails, leaving out those `apart` names, which don't hold it here.
    fn fails(&self, run: &Candidate, limits: RunLimits, now_ms: i64, apart: Loosened) -> Loosened {
        Loosened {
            max_age_ms: !apart.max_age_ms
                && (self.spent.max_age_ms
                    || now_ms.saturating_sub(run.ended_at) > limits.max_age_ms),
            max_count: !apart.max_count && (self.spent.max_count || self.count >= limits.max_count),
            max_output_bytes: !apart.max_output_bytes
                && (self.spent.max_output_bytes
                    || self.bytes.saturating_add(run.output_bytes) > limits.max_output_bytes),
        }
    }

    fn keep(&mut self, run: &Candidate, apart: Loosened) {
        if !apart.max_count {
            self.count += 1;
        }
        if !apart.max_output_bytes {
            self.bytes = self.bytes.saturating_add(run.output_bytes);
        }
    }

    fn spend(&mut self, failed: Loosened) {
        self.spent.max_age_ms |= failed.max_age_ms;
        self.spent.max_count |= failed.max_count;
        self.spent.max_output_bytes |= failed.max_output_bytes;
    }
}

impl Loosened {
    fn any(self) -> bool {
        self.max_age_ms || self.max_count || self.max_output_bytes
    }
}

/// The walk of `spec/storage/retention.md`, The job: runs newest first by `ended_at`, then by
/// run ID. A run keeps its payloads while it is within the age limit, within the count, and the
/// captured bytes of it and every run kept before it fit the budget, under both the global limits
/// and its command's. The first run that fails a scope's limit spends that limit of the scope:
/// every later run held to it loses, so a run that fits its own command's tighter limits still
/// loses once a global limit is spent. A limit the person loosened for one command holds its runs
/// in place of the global one, whose count and budget leave them out. Answers the runs that lose,
/// in the order the walk decides them.
pub fn losing_payloads(
    candidates: &[Candidate],
    now_ms: i64,
    global: RunLimits,
    commands: &BTreeMap<String, CommandLimits>,
) -> Vec<String> {
    let mut order: Vec<&Candidate> = candidates.iter().collect();
    order.sort_by(|a, b| {
        b.ended_at
            .cmp(&a.ended_at)
            .then_with(|| a.run_id.cmp(&b.run_id))
    });
    let mut all = Kept::default();
    let mut by_command: BTreeMap<&str, Kept> = BTreeMap::new();
    let mut losing = Vec::new();
    for run in order {
        let limits = commands.get(&run.command_id).copied().unwrap_or_default();
        let own = limits.within(global);
        let apart = limits.loosened;
        let failed_global = all.fails(run, global, now_ms, apart);
        let command = by_command.entry(run.command_id.as_str()).or_default();
        let failed_command = command.fails(run, own, now_ms, Loosened::default());
        if !failed_global.any() && !failed_command.any() {
            all.keep(run, apart);
            command.keep(run, Loosened::default());
        } else {
            all.spend(failed_global);
            command.spend(failed_command);
            losing.push(run.run_id.clone());
        }
    }
    losing
}

/// What one batch removed, as the commit recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Swept {
    /// Runs whose output and result were removed, in the order the walk decided them.
    pub payloads_removed: Vec<String>,
    /// Repair packages whose document was cleared.
    pub packages_expired: Vec<String>,
    /// Artifacts marked removed with reason `expired`, whose files the caller deletes next.
    pub artifacts: Vec<MarkedArtifact>,
    /// Deduplication records deleted.
    pub dedup_removed: u64,
    /// Unconsumed presence challenges past their lifetime, deleted.
    pub challenges_removed: u64,
    /// Source revisions whose bytes were cleared.
    pub revisions_expired: u64,
    /// Problems past their lifetime, deleted.
    pub problems_removed: u64,
    /// More runs lose their payloads than one batch removes; the caller runs another batch.
    pub more: bool,
}

impl Swept {
    /// Whether the batch changed nothing.
    pub fn is_empty(&self) -> bool {
        self.payloads_removed.is_empty()
            && self.packages_expired.is_empty()
            && self.artifacts.is_empty()
            && self.dedup_removed == 0
            && self.challenges_removed == 0
            && self.revisions_expired == 0
            && self.problems_removed == 0
    }
}

fn count(value: i64) -> u64 {
    u64::try_from(value).unwrap_or_default()
}

impl Store {
    /// The global run payload limits in force ([`Store::limits`]).
    pub fn run_limits(&self) -> Result<RunLimits, StoreError> {
        Ok(self.limits()?.run_limits())
    }

    /// Every command's own run payload limits in force, by command ID.
    pub fn command_limits(&self) -> Result<BTreeMap<String, CommandLimits>, StoreError> {
        Ok(self.limits()?.command_limits())
    }

    /// The global scope as `retention.show` reports it: every limit in force.
    pub fn global_retention(&self) -> Result<crate::policy::RetentionSettings, StoreError> {
        Ok(self.limits()?.global_choice())
    }

    /// One command's scope as `retention.show` reports it: its own values in force, each none
    /// where the global one applies, and whether its runs keep metadata only.
    pub fn command_retention(
        &self,
        command_id: &str,
    ) -> Result<crate::policy::RetentionSettings, StoreError> {
        Ok(self.limits()?.command_choice(command_id))
    }

    /// One batch of the retention job, in one commit: the run payloads the walk removes (at most
    /// [`BATCH_RUNS`]), then repair packages past the age limit, artifacts whose expiry passed,
    /// deduplication records past the window, problems past the lifetime
    /// [`Store::set_problem_keep_days`] set, unconsumed presence challenges past their lifetime
    /// and source revisions no longer protected, under the limits the chain holds in force
    /// ([`Store::limits`]). In lockdown it removes only deduplication records, problems and
    /// challenges, so nothing the person may have decided to keep goes. `crash` is asked at
    /// `retention.after_mark`, after the commit; the caller deletes the marked artifact files and
    /// asks `retention.after_delete`.
    pub fn retention_batch(
        &mut self,
        now_ms: i64,
        crash: &mut dyn FnMut(RetentionPoint) -> bool,
    ) -> Result<Swept, StoreError> {
        // Only a verified chain says which limits the person decided and which revisions an
        // admission in force protects: in lockdown no payload of a run, a package, an artifact
        // or a revision is removed, and what the job keeps is kept until the chain verifies.
        let retention = match self.limits() {
            Ok(retention) => Some(retention),
            Err(StoreError::Lockdown(_)) => None,
            Err(other) => return Err(other),
        };
        let admitted = match retention {
            Some(_) => Some(self.admitted_revisions()?),
            None => None,
        };
        let global = retention
            .as_ref()
            .map_or(RunLimits::DEFAULT, Limits::run_limits);
        let commands = retention
            .as_ref()
            .map(Limits::command_limits)
            .unwrap_or_default();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut losing = match retention {
            Some(_) => losing_payloads(&candidates(&tx)?, now_ms, global, &commands),
            None => Vec::new(),
        };
        let more = losing.len() > BATCH_RUNS;
        losing.truncate(BATCH_RUNS);
        for run_id in &losing {
            tx.execute("DELETE FROM output_chunks WHERE run_id = ?1", [run_id])?;
            tx.execute(
                "UPDATE run_results SET result_json = NULL, result_expired_at = ?2
                 WHERE run_id = ?1 AND result_json IS NOT NULL",
                params![run_id, now_ms],
            )?;
            tx.execute(
                "UPDATE runs SET payloads_expired_at = ?2 WHERE run_id = ?1",
                params![run_id, now_ms],
            )?;
        }
        let packages_expired = match retention {
            Some(_) => expiring_packages(&tx, now_ms, global, &commands)?,
            None => Vec::new(),
        };
        for package_id in &packages_expired {
            tx.execute(
                "UPDATE repair_packages SET package_json = NULL, package_expired_at = ?2
                 WHERE repair_package_id = ?1",
                params![package_id, now_ms],
            )?;
        }
        let artifacts = if retention.is_none() {
            Vec::new()
        } else {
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
        let dedup_removed = tx.execute(
            "DELETE FROM request_dedup WHERE submitted_at < ?1 - ?2",
            params![now_ms, DEDUP_WINDOW_MS],
        )?;
        let problems_removed =
            crate::problems::delete_expired(&tx, now_ms, self.problem_lifetime_ms)?;
        let challenges_removed = tx.execute(
            "DELETE FROM presence_challenges
             WHERE consumed_by_chain_id IS NULL AND consumed_at IS NULL AND expires_at < ?1",
            [now_ms],
        )?;
        let mut revisions_expired = 0;
        if let Some(admitted) = &admitted {
            for revision in expiring_revisions(&tx, now_ms, global, &commands, admitted)? {
                revisions_expired += tx.execute(
                    "UPDATE command_revisions SET source = NULL, source_expired_at = ?3
                     WHERE command_id = ?1 AND full_file_revision = ?2",
                    params![revision.command_id, revision.full_file_revision, now_ms],
                )? as u64;
            }
        }
        tx.commit()?;
        if crash(RetentionPoint::AfterMark) {
            return Err(StoreError::RetentionCrashed(RetentionPoint::AfterMark));
        }
        Ok(Swept {
            payloads_removed: losing,
            packages_expired,
            artifacts,
            dedup_removed: dedup_removed as u64,
            challenges_removed: challenges_removed as u64,
            revisions_expired,
            problems_removed,
            more,
        })
    }

    /// The revision each command's latest admission in the current chain names.
    fn admitted_revisions(&self) -> Result<BTreeSet<(String, String)>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT json_extract(r.record_json, '$.payload.command_id'),
                    json_extract(r.record_json, '$.payload.full_file_revision')
             FROM policy_records r JOIN policy_chains c ON c.chain_id = r.chain_id
             WHERE c.replaced_at IS NULL AND r.kind = 'admission'
               AND r.seq = (SELECT max(o.seq) FROM policy_records o
                            WHERE o.chain_id = r.chain_id AND o.kind = 'admission'
                              AND json_extract(o.record_json, '$.payload.command_id')
                                = json_extract(r.record_json, '$.payload.command_id'))",
        )?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<BTreeSet<(String, String)>, _>>()?;
        Ok(rows)
    }
}

/// Every terminal run whose payloads are still kept, as the walk reads it.
fn candidates(conn: &rusqlite::Connection) -> Result<Vec<Candidate>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT run_id, command_id, ended_at,
            COALESCE(stdout_captured_bytes, 0) + COALESCE(stderr_captured_bytes, 0)
         FROM runs
         WHERE state IN ('succeeded', 'failed', 'cancelled', 'timed_out',
                         'interrupted_unknown', 'rejected')
           AND payloads_expired_at IS NULL AND ended_at IS NOT NULL",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok(Candidate {
                run_id: row.get(0)?,
                command_id: row.get(1)?,
                ended_at: row.get(2)?,
                output_bytes: count(row.get(3)?),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The repair packages whose document is past its command's age limit, by ID.
fn expiring_packages(
    conn: &rusqlite::Connection,
    now_ms: i64,
    global: RunLimits,
    commands: &BTreeMap<String, CommandLimits>,
) -> Result<Vec<String>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT repair_package_id, command_id, created_at FROM repair_packages
         WHERE package_json IS NOT NULL",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut expiring: Vec<String> = rows
        .into_iter()
        .filter(|(_, command_id, created_at)| {
            let age = commands
                .get(command_id)
                .copied()
                .unwrap_or_default()
                .within(global)
                .max_age_ms;
            now_ms.saturating_sub(*created_at) > age
        })
        .map(|(package_id, _, _)| package_id)
        .collect();
    expiring.sort();
    Ok(expiring)
}

/// A source revision whose bytes the job would clear, with how many there are.
struct ExpiringRevision {
    command_id: String,
    full_file_revision: String,
    source_bytes: u64,
}

/// Every revision past the run payload age limit, counted from `first_observed_at`, that nothing
/// protects: the current revision of its command in the catalogue, the revision its command's
/// admission in force names, one a tombstone names, and one a run whose payloads are kept names.
/// The job clears their bytes and keeps the row, with `source_bytes`.
fn expiring_revisions(
    conn: &rusqlite::Connection,
    now_ms: i64,
    global: RunLimits,
    commands: &BTreeMap<String, CommandLimits>,
    admitted: &BTreeSet<(String, String)>,
) -> Result<Vec<ExpiringRevision>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT v.command_id, v.full_file_revision, v.first_observed_at, v.source_bytes
         FROM command_revisions v
         WHERE v.source IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM catalogue_entries e
                           WHERE e.command_id = v.command_id
                             AND e.full_file_revision = v.full_file_revision)
           AND NOT EXISTS (SELECT 1 FROM tombstones t
                           WHERE t.command_id = v.command_id
                             AND t.full_file_revision = v.full_file_revision)
           AND NOT EXISTS (SELECT 1 FROM runs r
                           WHERE r.command_id = v.command_id
                             AND r.full_file_revision = v.full_file_revision
                             AND r.payloads_expired_at IS NULL)",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows
        .into_iter()
        .filter(|(command_id, revision, observed, _)| {
            let age = commands
                .get(command_id)
                .copied()
                .unwrap_or_default()
                .within(global)
                .max_age_ms;
            !admitted.contains(&(command_id.clone(), revision.clone()))
                && now_ms.saturating_sub(*observed) > age
        })
        .map(
            |(command_id, full_file_revision, _, bytes)| ExpiringRevision {
                command_id,
                full_file_revision,
                source_bytes: count(bytes),
            },
        )
        .collect())
}

/// Whose limits a retention preview replaces: the global ones, or one command's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewLimits {
    Global(RunLimits),
    Command {
        command_id: String,
        limits: CommandLimits,
    },
}

/// The run limits a retention choice sets: for the global scope each value or the default, for
/// a command each value it sets.
pub fn preview_limits(choice: &crate::policy::RetentionSettings) -> PreviewLimits {
    let signed = |value: Option<u64>| value.map(|value| i64::try_from(value).unwrap_or(i64::MAX));
    match &choice.command_id {
        None => PreviewLimits::Global(RunLimits {
            max_age_ms: signed(choice.run_max_age_ms)
                .unwrap_or(RUN_MAX_AGE_MS)
                .min(RUN_MAX_AGE_MS),
            max_count: choice
                .run_max_count
                .unwrap_or(RUN_MAX_COUNT)
                .min(RUN_MAX_COUNT),
            max_output_bytes: choice
                .run_max_output_bytes
                .unwrap_or(RUN_MAX_OUTPUT_BYTES)
                .min(RUN_MAX_OUTPUT_BYTES),
        }),
        Some(command_id) => PreviewLimits::Command {
            command_id: command_id.clone(),
            limits: CommandLimits {
                max_age_ms: signed(choice.run_max_age_ms),
                max_count: choice.run_max_count,
                max_output_bytes: choice.run_max_output_bytes,
                loosened: Loosened::default(),
            },
        },
    }
}

impl Store {
    /// What the retention job would remove at once if the preview's scope had its limits and
    /// every other limit stayed as it is (`spec/protocol/operations.md`, `retention.show`): the
    /// runs whose output and result it would remove and their stored output bytes, the repair
    /// packages, and the source revisions with their bytes. It reads, removes and records
    /// nothing, in one read transaction. Artifacts are left out: each keeps the expiry it was
    /// admitted with. In lockdown nothing counts, as the job removes nothing then.
    pub fn retention_preview(
        &mut self,
        now_ms: i64,
        preview: &PreviewLimits,
    ) -> Result<RetentionPreview, StoreError> {
        // In lockdown the job removes nothing, so nothing counts.
        let limits = match self.limits() {
            Ok(limits) => limits,
            Err(StoreError::Lockdown(_)) => return Ok(RetentionPreview::default()),
            Err(other) => return Err(other),
        };
        let mut global = limits.run_limits();
        let mut commands = limits.command_limits();
        match preview {
            PreviewLimits::Global(limits) => global = *limits,
            PreviewLimits::Command { command_id, limits } => {
                commands.insert(command_id.clone(), *limits);
            }
        }
        let admitted = self.admitted_revisions()?;
        let tx = self.conn.transaction()?;
        let candidates = candidates(&tx)?;
        let losing: BTreeSet<String> = losing_payloads(&candidates, now_ms, global, &commands)
            .into_iter()
            .collect();
        let output_bytes = candidates
            .iter()
            .filter(|run| losing.contains(&run.run_id))
            .map(|run| run.output_bytes)
            .fold(0u64, u64::saturating_add);
        let packages = expiring_packages(&tx, now_ms, global, &commands)?;
        let revisions = expiring_revisions(&tx, now_ms, global, &commands, &admitted)?;
        // Nothing was written; the read transaction ends without a change.
        tx.rollback()?;
        Ok(RetentionPreview {
            runs: losing.len() as u64,
            output_bytes,
            repair_packages: packages.len() as u64,
            source_revisions: revisions.len() as u64,
            source_bytes: revisions
                .iter()
                .map(|revision| revision.source_bytes)
                .fold(0u64, u64::saturating_add),
        })
    }

    /// What the store keeps for one command, or for the whole store without one
    /// (`spec/protocol/operations.md`, `retention.show`): its runs, the terminal ones whose
    /// payloads are kept with their captured output bytes, the artifacts whose content is kept
    /// with their admitted sizes, and the latest routine state measurements.
    pub fn retention_usage(&self, command_id: Option<&str>) -> Result<RetentionUsage, StoreError> {
        let one = |sql: &str| -> Result<(i64, i64), StoreError> {
            Ok(self.conn.query_row(sql, params![command_id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?)
        };
        let (runs, _) = one("SELECT count(*), 0 FROM runs WHERE ?1 IS NULL OR command_id = ?1")?;
        let (with_payloads, output) = one(
            "SELECT count(*), COALESCE(sum(COALESCE(stdout_captured_bytes, 0)
                                          + COALESCE(stderr_captured_bytes, 0)), 0)
             FROM runs
             WHERE state IN ('succeeded', 'failed', 'cancelled', 'timed_out',
                             'interrupted_unknown', 'rejected')
               AND payloads_expired_at IS NULL
               AND (?1 IS NULL OR command_id = ?1)",
        )?;
        let (artifacts, artifact_bytes) = one("SELECT count(*), COALESCE(sum(a.size_bytes), 0)
             FROM artifacts a JOIN runs r ON r.run_id = a.run_id
             WHERE a.removed_at IS NULL AND (?1 IS NULL OR r.command_id = ?1)")?;
        let (state_bytes, state_files) = one(
            "SELECT COALESCE(sum(size_bytes), 0), COALESCE(sum(files), 0) FROM routine_state
             WHERE ?1 IS NULL OR command_id = ?1",
        )?;
        Ok(RetentionUsage {
            runs: count(runs),
            runs_with_payloads: count(with_payloads),
            output_bytes: count(output),
            artifacts: count(artifacts),
            artifact_bytes: count(artifact_bytes),
            state_bytes: count(state_bytes),
            state_files: count(state_files),
        })
    }

    /// Every command's own retention values, as `retention.show` reports them for it, for the
    /// commands with an own value in force.
    pub fn command_retentions(
        &self,
    ) -> Result<BTreeMap<String, crate::policy::RetentionSettings>, StoreError> {
        let retention = self.limits()?;
        Ok(retention
            .commands()
            .map(|id| (id.to_owned(), retention.command_choice(id)))
            .collect())
    }
}
