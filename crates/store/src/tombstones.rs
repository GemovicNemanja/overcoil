//! The store's side of the `archive` and `restore` transactions of
//! `spec/storage/transactions.md`: a tombstone keeps an archived command's revision, with its
//! bytes, for as long as the row exists, and a restore marks it restored once the file is back.
//!
//! An archive of a command with an approval in force is an append: the `revocation` record and
//! the tombstone commit together ([`Store::archive_command`]). The runtime removes the file only
//! after that commit, and writes it back before [`Store::record_restore`], so a crash between
//! the two leaves a file present beside an unrestored tombstone, which is a command that is not
//! archived.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::catalogue::{CatalogueRow, NewRevision, RevisionOrigin, insert_revision, upsert_entry};
use crate::chain::{AppendPoint, ChainRecord, StoreError};
use crate::open::Store;
use crate::policy::Payload;
use crate::runs::Request;

/// One `tombstones` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tombstone {
    pub command_id: String,
    pub archived_at: i64,
    pub root_id: String,
    pub path: String,
    pub full_file_revision: String,
    /// The principal that archived the command: the app principal for the person's decision.
    pub archived_by: Option<String>,
    pub restored_at: Option<i64>,
}

/// What an archive commits: the archived revision with its bytes, kept as an observed one when
/// the store holds no row for it, and the tombstone that names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archive {
    pub revision: NewRevision,
    pub tombstone: Tombstone,
}

/// Inserts the archive's rows in the caller's transaction: the revision first, since the
/// tombstone names it.
pub(crate) fn insert_archive(tx: &Transaction<'_>, archive: &Archive) -> Result<(), StoreError> {
    let (revision, tombstone) = (&archive.revision, &archive.tombstone);
    if revision.origin != RevisionOrigin::External
        || revision.written_by.is_some()
        || revision.command_id != tombstone.command_id
        || revision.full_file_revision != tombstone.full_file_revision
        || tombstone.restored_at.is_some()
    {
        return Err(StoreError::Invalid {
            what: "an archive keeps its tombstone\u{2019}s revision as an observed one, unrestored"
                .to_owned(),
        });
    }
    insert_revision(tx, revision, true)?;
    tx.execute(
        "INSERT INTO tombstones (command_id, archived_at, root_id, path, full_file_revision,
            archived_by, restored_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
        params![
            tombstone.command_id,
            tombstone.archived_at,
            tombstone.root_id,
            tombstone.path,
            tombstone.full_file_revision,
            tombstone.archived_by,
        ],
    )?;
    crate::problems::command_resolved(
        tx,
        &tombstone.command_id,
        crate::problems::Resolution::Archived,
        tombstone.archived_at,
    )?;
    Ok(())
}

const TOMBSTONE_COLUMNS: &str =
    "command_id, archived_at, root_id, path, full_file_revision, archived_by, restored_at";

fn read_tombstone(row: &rusqlite::Row<'_>) -> rusqlite::Result<Tombstone> {
    Ok(Tombstone {
        command_id: row.get(0)?,
        archived_at: row.get(1)?,
        root_id: row.get(2)?,
        path: row.get(3)?,
        full_file_revision: row.get(4)?,
        archived_by: row.get(5)?,
        restored_at: row.get(6)?,
    })
}

impl Store {
    /// The first transaction of an archive: the archived revision and the tombstone, and the
    /// `revocation` of the approval in force when there is one, which makes it an append whose
    /// local row is the tombstone. Returns the appended record, or none for a command with no
    /// approval in force. `crash` is asked at the append's points, as
    /// [`Store::append_decision_at`] asks it.
    pub fn archive_command(
        &mut self,
        archive: &Archive,
        revocation: Option<Payload>,
        now_ms: i64,
        crash: &mut dyn FnMut(AppendPoint) -> bool,
    ) -> Result<Option<ChainRecord>, StoreError> {
        if let Some(payload) = revocation {
            if !matches!(payload, Payload::Revocation(_)) {
                return Err(StoreError::Invalid {
                    what: "an archive appends only a revocation".to_owned(),
                });
            }
            let mut appended = self.append_in(
                vec![payload],
                &[],
                crate::chain::Local::Archive(archive),
                None,
                now_ms,
                crash,
            )?;
            return Ok(appended.pop());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_archive(&tx, archive)?;
        crate::problems::decided(&tx, self.deciding.as_ref(), now_ms)?;
        tx.commit()?;
        Ok(None)
    }

    /// The first transaction of a principal's `proposal.archive`: the archived revision and the
    /// tombstone, which names the principal as `archived_by`, and the deduplication row with the
    /// operation's result, in one commit. It appends nothing: the caller has read in the same
    /// hold on the store that the command has no approval in force.
    pub fn archive_proposal(
        &mut self,
        archive: &Archive,
        request: &Request,
        result_json: &str,
    ) -> Result<(), StoreError> {
        if archive.tombstone.archived_by.as_deref() != Some(request.principal_id.as_str()) {
            return Err(StoreError::Invalid {
                what: "a proposal archive names its principal as archived_by".to_owned(),
            });
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_archive(&tx, archive)?;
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

    /// The command's latest tombstone, restored or not.
    pub fn latest_tombstone(&self, command_id: &str) -> Result<Option<Tombstone>, StoreError> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {TOMBSTONE_COLUMNS} FROM tombstones WHERE command_id = ?1
                     ORDER BY archived_at DESC LIMIT 1"
                ),
                [command_id],
                read_tombstone,
            )
            .optional()
            .map_err(StoreError::from)
    }

    /// The commands whose latest tombstone is not restored, ordered by ID.
    pub fn archived_commands(&self) -> Result<Vec<String>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id FROM tombstones AS t
             WHERE restored_at IS NULL
               AND archived_at = (SELECT max(archived_at) FROM tombstones
                                  WHERE command_id = t.command_id)
             ORDER BY command_id",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::from)
    }

    /// When each command whose latest tombstone is not restored was archived, by command ID:
    /// the commands [`Store::archived_commands`] lists, with their tombstones' `archived_at`.
    pub fn archive_times(&self) -> Result<BTreeMap<String, i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, archived_at FROM tombstones AS t
             WHERE restored_at IS NULL
               AND archived_at = (SELECT max(archived_at) FROM tombstones
                                  WHERE command_id = t.command_id)",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        rows.collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(StoreError::from)
    }

    /// The last transaction of a restore, once the file is back at the tombstone's path: the
    /// tombstone marked restored and the path's catalogue row, in one commit. A tombstone that
    /// is not the command's latest, or is already restored, refuses it and writes nothing.
    pub fn record_restore(
        &mut self,
        command_id: &str,
        archived_at: i64,
        row: &CatalogueRow,
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(challenge) = challenge {
            Store::consume_without_record(&tx, challenge, now_ms)?;
        }
        let restored = tx.execute(
            "UPDATE tombstones SET restored_at = ?3
             WHERE command_id = ?1 AND archived_at = ?2 AND restored_at IS NULL
               AND archived_at = (SELECT max(archived_at) FROM tombstones WHERE command_id = ?1)",
            params![command_id, archived_at, now_ms],
        )?;
        if restored != 1 {
            return Err(StoreError::Invalid {
                what: format!("no unrestored latest tombstone of {command_id} at {archived_at}"),
            });
        }
        upsert_entry(&tx, &row.root_id, row)?;
        tx.commit()?;
        Ok(())
    }
}
