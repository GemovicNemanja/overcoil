//! The store's side of the `write` transaction of `spec/storage/transactions.md`: a managed
//! write keeps the revision it replaces before the file changes, and records the revision it
//! wrote, the catalogue row and the deduplication row together after the rename.
//!
//! The runtime orders these around the file system: [`Store::keep_prior_revision`] commits
//! before the temporary file is renamed over the target, and [`Store::record_write`] commits
//! after. A crash between the two leaves a file the store has not recorded, which the startup
//! scan records as an external revision. Nothing here reads or writes the chain, so no write
//! changes an admission.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::catalogue::{CatalogueRow, NewRevision, RevisionOrigin, insert_revision, upsert_entry};
use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::Request;

/// What step 4 of the `write` transaction commits: the new revision, the catalogue row of the
/// written path, and the submission with the write's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteRecord {
    /// The written revision, with origin `managed`, or `adoption` for a file given its
    /// generated ID, and the writing principal.
    pub revision: NewRevision,
    pub row: CatalogueRow,
    pub request: Request,
    /// The operation's result, replayed to a retry with the same request ID.
    pub result_json: String,
}

/// A submission the principal already made with a request ID, as `request_dedup` holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierSubmission {
    pub op: String,
    pub params_digest: String,
    /// The recorded result of a write, or none for a submission of another kind.
    pub result_json: Option<String>,
}

impl Store {
    /// The submission a principal made with a request ID, if any. Managed writes are serialized
    /// through the runtime, so a read here is not raced by another write's record.
    pub fn earlier_submission(
        &self,
        principal_id: &str,
        request_id: &str,
    ) -> Result<Option<EarlierSubmission>, StoreError> {
        self.conn
            .query_row(
                "SELECT op, params_digest, result_json FROM request_dedup
                 WHERE principal_id = ?1 AND request_id = ?2",
                params![principal_id, request_id],
                |row| {
                    Ok(EarlierSubmission {
                        op: row.get(0)?,
                        params_digest: row.get(1)?,
                        result_json: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(StoreError::from)
    }

    /// Step 2 of the `write` transaction: the revision the write replaces is kept with its
    /// bytes, with origin `external` when the store had no row for it. One commit, before the
    /// file changes.
    pub fn keep_prior_revision(&mut self, revision: &NewRevision) -> Result<(), StoreError> {
        if revision.origin != RevisionOrigin::External || revision.written_by.is_some() {
            return Err(StoreError::Invalid {
                what: "a prior revision is kept as an external one with no principal".to_owned(),
            });
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_revision(&tx, revision, true)?;
        tx.commit()?;
        Ok(())
    }

    /// Step 4 of the `write` transaction: the written revision with origin `managed` or
    /// `adoption` and its principal, the catalogue row of the written path, and the
    /// deduplication row carrying the result. One commit, after the rename.
    pub fn record_write(&mut self, record: &WriteRecord) -> Result<(), StoreError> {
        if record.revision.origin == RevisionOrigin::External
            || record.revision.written_by.as_deref() != Some(record.request.principal_id.as_str())
        {
            return Err(StoreError::Invalid {
                what: "a written revision is a managed or adopted one by the submitting principal"
                    .to_owned(),
            });
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_revision(&tx, &record.revision, true)?;
        upsert_entry(&tx, &record.row.root_id, &record.row)?;
        tx.execute(
            "INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, result_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                record.request.principal_id,
                record.request.request_id,
                record.request.op,
                record.request.params_digest,
                record.request.submitted_at,
                record.result_json,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Step 4 of a managed write a person's decision makes, which no request ID deduplicates,
    /// such as the Commands window's switches: the written revision, with origin `managed` and
    /// the app principal as its writer, and the path's catalogue row, in one commit.
    pub fn record_decision_write(
        &mut self,
        revision: &NewRevision,
        row: &CatalogueRow,
    ) -> Result<(), StoreError> {
        if revision.origin != RevisionOrigin::Managed || revision.written_by.is_none() {
            return Err(StoreError::Invalid {
                what: "a decision's write is a managed revision with its writer".to_owned(),
            });
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_revision(&tx, revision, true)?;
        upsert_entry(&tx, &row.root_id, row)?;
        tx.commit()?;
        Ok(())
    }

    /// The deduplication row of a deduplicated operation that wrote no command file, such as a
    /// saved example case, carrying the result a retry replays. One commit.
    pub fn record_submission(
        &mut self,
        request: &Request,
        result_json: &str,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
