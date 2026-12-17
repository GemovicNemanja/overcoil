//! The verification rows of `spec/storage/transactions.md`: a `verify.request` recorded with its
//! runs in one request transaction, a verifier run requested for a repetition, the record
//! written once the last run has finished, and the reads `verify.status` and `example.list`
//! are served from.
//!
//! As with runs, the runtime decides and the store reads every fact the decision needs inside
//! the transaction. A verification's own runs never count against each other at a request, and
//! a queued one waits while a run of the same verification recorded before it has not ended
//! ([`Store::queued_runs`]), so they run one after another.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::chain::{StoreError, read_chain};
use crate::open::Store;
use crate::profiles::read_profiles;
use crate::runs::{
    RUN_COLUMNS, Request, RequestDecision, RequestFacts, RunChange, RunRow, counts, read_run,
};

/// The `verifications` row a request inserts in `in_progress`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewVerification {
    pub verification_id: String,
    pub command_id: String,
    pub principal_id: String,
    pub request_id: String,
    pub started_at: i64,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub examples_revision: String,
    /// A proposal verification, which the person requested in the app for content no admission
    /// covers (`spec/policy/decisions.md`, `decision.verify_proposal`).
    pub proposal: bool,
}

/// One run a verification requests: a repetition of a case, or the verifier run for one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRun {
    pub run_id: String,
    pub command_id: String,
    pub root_id: String,
    pub path: String,
    pub name: String,
    /// The title the command's file declares at `full_file_revision`, as the catalogue read it.
    pub title: Option<String>,
    pub case: String,
    pub repetition: u64,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub schema_digest: String,
    pub inputs_json: String,
    /// Whether the run is a flow's own run: the run of a flow case.
    pub flow: bool,
}

/// A `verifications` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationRecordRow {
    pub verification_id: String,
    pub command_id: String,
    pub principal_id: String,
    pub request_id: String,
    /// `in_progress`, `passed`, `failed`, `incomplete` or `rejected`.
    pub state: String,
    pub started_at: i64,
    pub completed_at: Option<i64>,
    pub full_file_revision: String,
    pub executable_digest: String,
    pub examples_revision: String,
    pub record_json: Option<String>,
    pub rejection_json: Option<String>,
    pub proposal: bool,
}

/// What a verification's request transaction did.
#[derive(Debug, Clone, PartialEq)]
pub enum VerificationOutcome {
    /// The verification and its runs were recorded; each run's state follows, in the order they
    /// were given. `rejection_json` is the verification's own rejection when every run was
    /// refused.
    Created {
        states: Vec<String>,
        rejection_json: Option<String>,
    },
    /// The request ID was already used with an equal payload: the earlier verification is
    /// replayed.
    Replayed(Box<VerificationRecordRow>),
    /// The request ID was already used with another payload.
    Conflict { op: String },
}

const VERIFICATION_COLUMNS: &str = "verification_id, command_id, principal_id, request_id, state,
    started_at, completed_at, full_file_revision, executable_digest, examples_revision,
    record_json, rejection_json, proposal";

fn read_verification(row: &rusqlite::Row<'_>) -> rusqlite::Result<VerificationRecordRow> {
    Ok(VerificationRecordRow {
        verification_id: row.get(0)?,
        command_id: row.get(1)?,
        principal_id: row.get(2)?,
        request_id: row.get(3)?,
        state: row.get(4)?,
        started_at: row.get(5)?,
        completed_at: row.get(6)?,
        full_file_revision: row.get(7)?,
        executable_digest: row.get(8)?,
        examples_revision: row.get(9)?,
        record_json: row.get(10)?,
        rejection_json: row.get(11)?,
        proposal: row.get::<_, i64>(12)? == 1,
    })
}

fn select_verification(
    conn: &rusqlite::Connection,
    verification_id: &str,
) -> Result<Option<VerificationRecordRow>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {VERIFICATION_COLUMNS} FROM verifications WHERE verification_id = ?1"),
            [verification_id],
            read_verification,
        )
        .optional()?)
}

/// The command's other active runs, leaving out the verification's own.
fn active_outside(
    conn: &rusqlite::Connection,
    command_id: &str,
    verification_id: &str,
) -> Result<Vec<String>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT run_id FROM runs
         WHERE command_id = ?1 AND (verification_id IS NULL OR verification_id <> ?2)
           AND state IN ('awaiting_confirmation', 'queued', 'starting', 'running')
         ORDER BY requested_at, run_id",
    )?;
    let rows = statement
        .query_map([command_id, verification_id], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(rows)
}

/// Inserts one verification run in `requested` and applies the decision to it, returning its
/// state and its rejection.
fn insert_and_decide(
    tx: &rusqlite::Transaction<'_>,
    verification_id: &str,
    run: &VerificationRun,
    requested_at: i64,
    facts: RequestFacts,
    decide: &mut dyn FnMut(&RequestFacts, &VerificationRun) -> RequestDecision,
) -> Result<(String, Option<String>), StoreError> {
    tx.execute(
        "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by,
            verification_id, verification_case, verification_repetition, state, requested_at,
            full_file_revision, executable_digest, schema_digest, inputs_json, last_output_seq,
            flow, title)
         VALUES (?1, ?2, ?3, ?4, ?5, 'verification', ?6, ?7, ?8, 'requested', ?9, ?10, ?11, ?12,
            ?13, 0, ?14, ?15)",
        params![
            run.run_id,
            run.command_id,
            run.root_id,
            run.path,
            run.name,
            verification_id,
            run.case,
            i64::try_from(run.repetition).unwrap_or(i64::MAX),
            requested_at,
            run.full_file_revision,
            run.executable_digest,
            run.schema_digest,
            run.inputs_json,
            i64::from(run.flow),
            run.title,
        ],
    )?;
    Ok(match decide(&facts, run) {
        RequestDecision::Rejected { error_json } => {
            tx.execute(
                "UPDATE runs SET state = 'rejected', rejection_json = ?2, ended_at = ?3
                 WHERE run_id = ?1",
                params![run.run_id, error_json, requested_at],
            )?;
            ("rejected".to_owned(), Some(error_json))
        }
        RequestDecision::AwaitingConfirmation(confirmation) => {
            tx.execute(
                "INSERT INTO confirmations (confirmation_id, run_id, fingerprint, policy,
                    target_json, created_at, expires_at, state)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending')",
                params![
                    confirmation.confirmation_id,
                    run.run_id,
                    confirmation.fingerprint,
                    confirmation.policy.as_str(),
                    confirmation.target_json,
                    confirmation.created_at,
                    confirmation.expires_at,
                ],
            )?;
            tx.execute(
                "UPDATE runs SET state = 'awaiting_confirmation' WHERE run_id = ?1",
                [&run.run_id],
            )?;
            ("awaiting_confirmation".to_owned(), None)
        }
        RequestDecision::Queued => {
            tx.execute(
                "UPDATE runs SET state = 'queued' WHERE run_id = ?1",
                [&run.run_id],
            )?;
            ("queued".to_owned(), None)
        }
    })
}

impl Store {
    /// The request transaction for a verification: the `verifications` row first, then one run
    /// per case and repetition in the order given, each decided from facts read inside the
    /// transaction. When every run is refused, the verification is `rejected` with the first
    /// run's rejection and has no record.
    pub fn request_verification(
        &mut self,
        request: &Request,
        verification: &NewVerification,
        runs: &[VerificationRun],
        mut decide: impl FnMut(&RequestFacts, &VerificationRun) -> RequestDecision,
    ) -> Result<VerificationOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let earlier: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT op, params_digest, verification_id FROM request_dedup
                 WHERE principal_id = ?1 AND request_id = ?2",
                [&request.principal_id, &request.request_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((op, digest, verification_id)) = earlier {
            if op != request.op || digest != request.params_digest {
                return Ok(VerificationOutcome::Conflict {
                    op: request.op.clone(),
                });
            }
            let verification_id = verification_id.ok_or_else(|| StoreError::Invalid {
                what: "a verification request\u{2019}s deduplication row names no verification"
                    .to_owned(),
            })?;
            let earlier =
                select_verification(&tx, &verification_id)?.ok_or_else(|| StoreError::Invalid {
                    what: format!("deduplication names the missing verification {verification_id}"),
                })?;
            return Ok(VerificationOutcome::Replayed(Box::new(earlier)));
        }
        tx.execute(
            "INSERT INTO verifications (verification_id, command_id, principal_id, request_id,
                state, started_at, full_file_revision, executable_digest, examples_revision,
                proposal)
             VALUES (?1, ?2, ?3, ?4, 'in_progress', ?5, ?6, ?7, ?8, ?9)",
            params![
                verification.verification_id,
                verification.command_id,
                verification.principal_id,
                verification.request_id,
                verification.started_at,
                verification.full_file_revision,
                verification.executable_digest,
                verification.examples_revision,
                i64::from(verification.proposal),
            ],
        )?;
        let chain = read_chain(&tx, &*self.keys, self.lockdown)?;
        if let Some(lockdown) = chain.integrity.lockdown() {
            self.lockdown.get_or_insert(lockdown);
        }
        let profiles = read_profiles(&tx)?;
        let mut states = Vec::with_capacity(runs.len());
        let mut rejections = Vec::with_capacity(runs.len());
        for run in runs {
            let (running, queued) = counts(&tx, "")?;
            let facts = RequestFacts {
                records: chain.records.clone(),
                integrity: chain.integrity,
                profiles: profiles.clone(),
                active_runs: active_outside(&tx, &run.command_id, &verification.verification_id)?,
                running,
                queued,
                exported: crate::exports::exported_commands(&tx)?,
                keyed: crate::key_records::keyed_commands(&tx)?,
                declined: crate::reviews::declined_revisions(&tx)?,
            };
            let (state, rejection) = insert_and_decide(
                &tx,
                &verification.verification_id,
                run,
                request.submitted_at,
                facts,
                &mut decide,
            )?;
            states.push(state);
            rejections.push(rejection);
        }
        let rejection_json = if !rejections.is_empty() && rejections.iter().all(Option::is_some) {
            rejections.first().cloned().flatten()
        } else {
            None
        };
        if let Some(rejection) = &rejection_json {
            tx.execute(
                "UPDATE verifications SET state = 'rejected', rejection_json = ?2,
                    completed_at = ?3
                 WHERE verification_id = ?1",
                params![
                    verification.verification_id,
                    rejection,
                    request.submitted_at
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, verification_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                request.principal_id,
                request.request_id,
                request.op,
                request.params_digest,
                request.submitted_at,
                verification.verification_id,
            ],
        )?;
        tx.commit()?;
        for ((run, state), rejection) in runs.iter().zip(&states).zip(rejections) {
            self.run_changes.push(RunChange::State {
                run_id: run.run_id.clone(),
                command_id: run.command_id.clone(),
                state: state.clone(),
                at: Some(request.submitted_at),
                rejection_json: rejection,
            });
        }
        Ok(VerificationOutcome::Created {
            states,
            rejection_json,
        })
    }

    /// The request transaction for a verifier run: the run of the verifier command for one
    /// repetition, while the verification is still in progress. Returns the run's state and its
    /// rejection, or none when the verification is no longer in progress and nothing was
    /// written.
    pub fn request_verifier_run(
        &mut self,
        verification_id: &str,
        run: &VerificationRun,
        requested_at: i64,
        mut decide: impl FnMut(&RequestFacts, &VerificationRun) -> RequestDecision,
    ) -> Result<Option<(String, Option<String>)>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let in_progress = select_verification(&tx, verification_id)?
            .is_some_and(|row| row.state == "in_progress");
        if !in_progress {
            return Ok(None);
        }
        let chain = read_chain(&tx, &*self.keys, self.lockdown)?;
        if let Some(lockdown) = chain.integrity.lockdown() {
            self.lockdown.get_or_insert(lockdown);
        }
        let (running, queued) = counts(&tx, "")?;
        let facts = RequestFacts {
            records: chain.records,
            integrity: chain.integrity,
            profiles: read_profiles(&tx)?,
            active_runs: active_outside(&tx, &run.command_id, verification_id)?,
            running,
            queued,
            exported: crate::exports::exported_commands(&tx)?,
            keyed: crate::key_records::keyed_commands(&tx)?,
            declined: crate::reviews::declined_revisions(&tx)?,
        };
        let (state, rejection) =
            insert_and_decide(&tx, verification_id, run, requested_at, facts, &mut decide)?;
        tx.commit()?;
        self.run_changes.push(RunChange::State {
            run_id: run.run_id.clone(),
            command_id: run.command_id.clone(),
            state: state.clone(),
            at: Some(requested_at),
            rejection_json: rejection.clone(),
        });
        Ok(Some((state, rejection)))
    }

    /// Writes a completed verification's record and sets its state from it, once: a
    /// verification no longer `in_progress` is not changed, and the answer is false.
    pub fn complete_verification(
        &mut self,
        verification_id: &str,
        state: &str,
        completed_at: i64,
        record_json: &str,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE verifications SET state = ?2, completed_at = ?3, record_json = ?4
             WHERE verification_id = ?1 AND state = 'in_progress'",
            params![verification_id, state, completed_at, record_json],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }

    /// One verification's row.
    pub fn verification(
        &self,
        verification_id: &str,
    ) -> Result<Option<VerificationRecordRow>, StoreError> {
        select_verification(&self.conn, verification_id)
    }

    /// A verification's runs in the order they were recorded: every repetition, then each
    /// verifier run as it was requested.
    pub fn verification_runs(&self, verification_id: &str) -> Result<Vec<RunRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM runs WHERE verification_id = ?1 ORDER BY rowid"
        ))?;
        let rows = statement
            .query_map([verification_id], read_run)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// A command's verifications, newest first, then by ID.
    pub fn verifications_of(
        &self,
        command_id: &str,
    ) -> Result<Vec<VerificationRecordRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {VERIFICATION_COLUMNS} FROM verifications WHERE command_id = ?1
             ORDER BY started_at DESC, verification_id"
        ))?;
        let rows = statement
            .query_map([command_id], read_verification)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Every verification still `in_progress`, oldest first.
    pub fn verifications_in_progress(&self) -> Result<Vec<VerificationRecordRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {VERIFICATION_COLUMNS} FROM verifications WHERE state = 'in_progress'
             ORDER BY started_at, verification_id"
        ))?;
        let rows = statement
            .query_map([], read_verification)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
