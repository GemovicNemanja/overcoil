//! The catalogue's tables: the rebuildable cache in `catalogue_entries` and the observed
//! revisions in `command_revisions` (`spec/storage/tables.json`, `spec/storage/schema.md`).
//!
//! The `catalogue` crate owns what these rows say; this module is the one writer of them, in
//! the `observe` transaction of `spec/storage/transactions.md`: one commit per root scanned,
//! updating the rows of the files the scan saw, dropping the rows of paths a command moved away
//! from, and keeping a revision the store had not seen as an external one with its bytes.
//! Rebuilding the cache changes no approval: nothing here is read by a gate.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use overcoil_format::{Risk, string_enum};
use overcoil_protocol::ops::CatalogueState;

use crate::chain::StoreError;
use crate::open::Store;

/// One `catalogue_entries` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueRow {
    pub root_id: String,
    pub path: String,
    pub command_id: Option<String>,
    pub name: Option<String>,
    pub catalogue_state: CatalogueState,
    pub full_file_revision: Option<String>,
    pub executable_digest: Option<String>,
    pub schema_digest: Option<String>,
    pub title: Option<String>,
    pub risk: Option<Risk>,
    /// The `format` area's `tags` member, as a JSON array.
    pub tags_json: String,
    /// The `format` area's diagnostics, as a JSON array.
    pub diagnostics_json: String,
    pub file_device: Option<i64>,
    pub file_inode: Option<i64>,
    pub file_size: Option<i64>,
    pub observed_at: i64,
}

string_enum! {
    /// Where a revision came from, as the `command_revisions.origin` column names it.
    pub enum RevisionOrigin {
        Managed = "managed",
        Adoption = "adoption",
        External = "external",
    }
}

/// A revision to record, with its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRevision {
    pub command_id: String,
    pub full_file_revision: String,
    pub origin: RevisionOrigin,
    /// The writing principal, for a managed or adopted revision only.
    pub written_by: Option<String>,
    pub first_observed_at: i64,
    pub source: Vec<u8>,
}

/// A `command_revisions` row without its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionRow {
    pub command_id: String,
    pub full_file_revision: String,
    pub origin: RevisionOrigin,
    pub written_by: Option<String>,
    pub first_observed_at: i64,
    pub source_bytes: u64,
    /// Whether the bytes are still held, or retention removed them.
    pub source_retained: bool,
}

const ROW_COLUMNS: &str = "root_id, path, command_id, name, catalogue_state, full_file_revision,
    executable_digest, schema_digest, title, risk, tags_json, diagnostics_json, file_device,
    file_inode, file_size, observed_at";

fn state_from(text: &str) -> Result<CatalogueState, StoreError> {
    CatalogueState::ALL
        .iter()
        .copied()
        .find(|state| state.as_str() == text)
        .ok_or_else(|| StoreError::Invalid {
            what: format!("catalogue state {text}"),
        })
}

fn risk_from(text: Option<String>) -> Result<Option<Risk>, StoreError> {
    text.map(|text| {
        Risk::ALL
            .iter()
            .copied()
            .find(|risk| risk.as_str() == text)
            .ok_or_else(|| StoreError::Invalid {
                what: format!("risk {text}"),
            })
    })
    .transpose()
}

fn origin_from(text: &str) -> Result<RevisionOrigin, StoreError> {
    RevisionOrigin::ALL
        .iter()
        .copied()
        .find(|origin| origin.as_str() == text)
        .ok_or_else(|| StoreError::Invalid {
            what: format!("revision origin {text}"),
        })
}

fn row_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<(CatalogueRow, String, Option<String>)> {
    Ok((
        CatalogueRow {
            root_id: row.get(0)?,
            path: row.get(1)?,
            command_id: row.get(2)?,
            name: row.get(3)?,
            catalogue_state: CatalogueState::Invalid,
            full_file_revision: row.get(5)?,
            executable_digest: row.get(6)?,
            schema_digest: row.get(7)?,
            title: row.get(8)?,
            risk: None,
            tags_json: row.get(10)?,
            diagnostics_json: row.get(11)?,
            file_device: row.get(12)?,
            file_inode: row.get(13)?,
            file_size: row.get(14)?,
            observed_at: row.get(15)?,
        },
        row.get(4)?,
        row.get(9)?,
    ))
}

/// Writes one `catalogue_entries` row, replacing the row at its path.
pub(crate) fn upsert_entry(
    tx: &rusqlite::Transaction<'_>,
    root_id: &str,
    row: &CatalogueRow,
) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO catalogue_entries (root_id, path, command_id, name, catalogue_state,
            full_file_revision, executable_digest, schema_digest, title, risk, tags_json,
            diagnostics_json, file_device, file_inode, file_size, observed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT (root_id, path) DO UPDATE SET
            command_id = excluded.command_id, name = excluded.name,
            catalogue_state = excluded.catalogue_state,
            full_file_revision = excluded.full_file_revision,
            executable_digest = excluded.executable_digest,
            schema_digest = excluded.schema_digest, title = excluded.title,
            risk = excluded.risk, tags_json = excluded.tags_json,
            diagnostics_json = excluded.diagnostics_json,
            file_device = excluded.file_device, file_inode = excluded.file_inode,
            file_size = excluded.file_size, observed_at = excluded.observed_at",
    )?
    .execute(params![
        root_id,
        row.path,
        row.command_id,
        row.name,
        row.catalogue_state.as_str(),
        row.full_file_revision,
        row.executable_digest,
        row.schema_digest,
        row.title,
        row.risk.map(Risk::as_str),
        row.tags_json,
        row.diagnostics_json,
        row.file_device,
        row.file_inode,
        row.file_size,
        row.observed_at,
    ])?;
    Ok(())
}

/// Keeps a revision with its bytes. A row already there keeps its origin, principal and first
/// observation. With `restore`, a row whose bytes retention removed holds them again: a
/// managed write keeps the revision it replaces and the one it writes with their bytes
/// (`spec/storage/transactions.md`, `write`); an observation leaves such a row as it is.
pub(crate) fn insert_revision(
    tx: &rusqlite::Transaction<'_>,
    revision: &NewRevision,
    restore: bool,
) -> Result<(), StoreError> {
    let source_bytes = i64::try_from(revision.source.len()).map_err(|_| StoreError::Invalid {
        what: "a source longer than the column holds".to_owned(),
    })?;
    tx.execute(
        "INSERT INTO command_revisions (command_id, full_file_revision, origin, written_by,
            first_observed_at, source_bytes, source)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (command_id, full_file_revision) DO UPDATE SET
            source = excluded.source, source_bytes = excluded.source_bytes,
            source_expired_at = NULL
         WHERE ?8 AND command_revisions.source IS NULL",
        params![
            revision.command_id,
            revision.full_file_revision,
            revision.origin.as_str(),
            revision.written_by,
            revision.first_observed_at,
            source_bytes,
            revision.source.as_slice(),
            restore,
        ],
    )?;
    Ok(())
}

impl Store {
    /// The `observe` transaction for one root: every row given is written, the retired paths
    /// are dropped, and each revision the store has no row for is kept with its bytes. One
    /// commit. The runtime gives only the rows whose content changed.
    pub fn observe_root(
        &mut self,
        root_id: &str,
        rows: &[CatalogueRow],
        retired: &[String],
        revisions: &[NewRevision],
    ) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for path in retired {
            tx.execute(
                "DELETE FROM catalogue_entries WHERE root_id = ?1 AND path = ?2",
                params![root_id, path],
            )?;
        }
        for row in rows {
            upsert_entry(&tx, root_id, row)?;
        }
        for revision in revisions {
            insert_revision(&tx, revision, false)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Every cached entry, ordered by root ID and path.
    pub fn catalogue_entries(&self) -> Result<Vec<CatalogueRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {ROW_COLUMNS} FROM catalogue_entries ORDER BY root_id, path"
        ))?;
        let rows: Vec<(CatalogueRow, String, Option<String>)> = statement
            .query_map([], row_from)?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(mut row, state, risk)| {
                row.catalogue_state = state_from(&state)?;
                row.risk = risk_from(risk)?;
                Ok(row)
            })
            .collect()
    }

    /// A command's observed revisions, newest first, then by revision
    /// (`spec/protocol/operations.md`, `command.revisions`).
    pub fn revisions(&self, command_id: &str) -> Result<Vec<RevisionRow>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT command_id, full_file_revision, origin, written_by, first_observed_at,
                    source_bytes, source IS NOT NULL
             FROM command_revisions WHERE command_id = ?1
             ORDER BY first_observed_at DESC, full_file_revision",
        )?;
        let rows: Vec<(RevisionRow, String)> = statement
            .query_map([command_id], |row| {
                let bytes: i64 = row.get(5)?;
                Ok((
                    RevisionRow {
                        command_id: row.get(0)?,
                        full_file_revision: row.get(1)?,
                        origin: RevisionOrigin::External,
                        written_by: row.get(3)?,
                        first_observed_at: row.get(4)?,
                        source_bytes: u64::try_from(bytes).unwrap_or_default(),
                        source_retained: row.get(6)?,
                    },
                    row.get(2)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(mut row, origin)| {
                row.origin = origin_from(&origin)?;
                Ok(row)
            })
            .collect()
    }

    /// The bytes of one observed revision: `None` when the store never saw it, `Some(None)`
    /// when retention removed the bytes and the row remains.
    pub fn revision_source(
        &self,
        command_id: &str,
        full_file_revision: &str,
    ) -> Result<Option<Option<Vec<u8>>>, StoreError> {
        self.conn
            .query_row(
                "SELECT source FROM command_revisions
                 WHERE command_id = ?1 AND full_file_revision = ?2",
                params![command_id, full_file_revision],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()
            .map_err(StoreError::from)
    }
}
