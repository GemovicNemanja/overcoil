//! Repair packages (`spec/results/corrections.md`): the `repair_packages` rows `repair.build`
//! records and `repair.get` reads.
//!
//! The person shares a package with a client through `decision.share_repair_package`, which
//! adds the client to the row's `shared_json` and appends no record.
//!
//! A package is recorded with the deduplication row of the request that built it, in one
//! commit, so a retry replays the package and a package never exists without the submission
//! that consumed its request ID. The package document is a payload: retention may clear it,
//! leaving the row with `package_expired_at` (`spec/storage/retention.md`).

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::Request;

/// A package to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRepairPackage {
    pub repair_package_id: String,
    pub run_id: String,
    pub command_id: String,
    pub full_file_revision: String,
    pub created_at: i64,
    /// The package document, `spec/results/repair-package.schema.json`.
    pub package_json: String,
}

/// A `repair_packages` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairPackageRow {
    pub repair_package_id: String,
    pub run_id: Option<String>,
    pub command_id: String,
    pub full_file_revision: String,
    /// The principal whose request built the package.
    pub principal_id: String,
    pub created_at: i64,
    /// The principals the person shared the package with.
    pub shared_with: Vec<String>,
    /// The package document, or none once retention removed it.
    pub package_json: Option<String>,
}

/// What recording a package did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepairOutcome {
    Created,
    /// The request ID already built this package.
    Replayed(Box<RepairPackageRow>),
    /// The request ID was used for another submission.
    Conflict {
        op: String,
    },
}

/// What sharing a package did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareOutcome {
    /// Every principal the package is now shared with, in ascending order.
    Shared(Vec<String>),
    NotFound,
    /// Retention cleared the package's document.
    Expired,
}

const COLUMNS: &str = "repair_package_id, run_id, command_id, full_file_revision, principal_id,
    created_at, shared_json, package_json";

fn select(
    conn: &rusqlite::Connection,
    repair_package_id: &str,
) -> Result<Option<RepairPackageRow>, StoreError> {
    let row = conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM repair_packages WHERE repair_package_id = ?1"),
            [repair_package_id],
            |row| {
                Ok((
                    RepairPackageRow {
                        repair_package_id: row.get(0)?,
                        run_id: row.get(1)?,
                        command_id: row.get(2)?,
                        full_file_revision: row.get(3)?,
                        principal_id: row.get(4)?,
                        created_at: row.get(5)?,
                        shared_with: Vec::new(),
                        package_json: row.get(7)?,
                    },
                    row.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?;
    row.map(|(mut row, shared_json)| {
        row.shared_with = serde_json::from_str(&shared_json).map_err(StoreError::Json)?;
        Ok(row)
    })
    .transpose()
}

impl Store {
    /// Records a package with the deduplication row of the request that built it, shared with
    /// nobody, in one commit. A request ID already used replays the package it built, or is a
    /// conflict when it was used for anything else; neither writes.
    pub fn record_repair_package(
        &mut self,
        request: &Request,
        package: &NewRepairPackage,
    ) -> Result<RepairOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let earlier: Option<(String, String, Option<String>)> = tx
            .query_row(
                "SELECT op, params_digest, repair_package_id FROM request_dedup
                 WHERE principal_id = ?1 AND request_id = ?2",
                [&request.principal_id, &request.request_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((op, digest, earlier_id)) = earlier {
            return match earlier_id {
                Some(id) if op == request.op && digest == request.params_digest => {
                    let row = select(&tx, &id)?.ok_or_else(|| StoreError::Invalid {
                        what: format!("deduplication names the missing repair package {id}"),
                    })?;
                    Ok(RepairOutcome::Replayed(Box::new(row)))
                }
                _ => Ok(RepairOutcome::Conflict { op }),
            };
        }
        tx.execute(
            "INSERT INTO repair_packages (repair_package_id, run_id, command_id,
                full_file_revision, principal_id, request_id, created_at, shared_json,
                package_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '[]', ?8)",
            params![
                package.repair_package_id,
                package.run_id,
                package.command_id,
                package.full_file_revision,
                request.principal_id,
                request.request_id,
                package.created_at,
                package.package_json,
            ],
        )?;
        tx.execute(
            "INSERT INTO request_dedup (principal_id, request_id, op, params_digest,
                submitted_at, repair_package_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                request.principal_id,
                request.request_id,
                request.op,
                request.params_digest,
                request.submitted_at,
                package.repair_package_id,
            ],
        )?;
        tx.commit()?;
        Ok(RepairOutcome::Created)
    }

    /// The share transaction: adds `principal_id` to the package's readers, once, in one
    /// commit, and answers the readers in ascending order. A package that is gone, or whose
    /// document retention cleared, is answered as such and nothing is written.
    pub fn share_repair_package(
        &mut self,
        repair_package_id: &str,
        principal_id: &str,
    ) -> Result<ShareOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(row) = select(&tx, repair_package_id)? else {
            return Ok(ShareOutcome::NotFound);
        };
        if row.package_json.is_none() {
            return Ok(ShareOutcome::Expired);
        }
        let mut shared_with = row.shared_with;
        if !shared_with.iter().any(|shared| shared == principal_id) {
            shared_with.push(principal_id.to_owned());
        }
        shared_with.sort();
        let shared_json = serde_json::to_string(&shared_with).map_err(StoreError::Json)?;
        tx.execute(
            "UPDATE repair_packages SET shared_json = ?2 WHERE repair_package_id = ?1",
            params![repair_package_id, shared_json],
        )?;
        tx.commit()?;
        Ok(ShareOutcome::Shared(shared_with))
    }

    /// One package, or none when no package has that ID.
    pub fn repair_package(
        &self,
        repair_package_id: &str,
    ) -> Result<Option<RepairPackageRow>, StoreError> {
        select(&self.conn, repair_package_id)
    }
}
