//! Profiles as the store holds them (`spec/storage/schema.md`): `profiles` names each profile's
//! current revision and the preset it was first stored from, and `profile_revisions` keeps the
//! content of every revision, so a run can always name the definition it received. Both are
//! written only by [`Store::append_decision`], in the transaction that appends the
//! `profile_definition` record the chain holds for the revision.

use rusqlite::OptionalExtension;

use crate::chain::StoreError;
use crate::open::Store;

/// A profile at its current revision, with that revision's content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileRow {
    pub name: String,
    pub revision: u64,
    /// The preset the profile was first stored from, or none.
    pub preset: Option<String>,
    /// The `environment` area's profile object, as written.
    pub definition_json: String,
    /// When this revision was written, in Unix milliseconds.
    pub recorded_at: i64,
}

fn revision(value: i64) -> Result<u64, StoreError> {
    u64::try_from(value)
        .ok()
        .filter(|revision| *revision >= 1)
        .ok_or(StoreError::Invalid {
            what: format!("a profile revision of {value}"),
        })
}

/// Every stored profile that isn't deleted, at its current revision, ordered by name, read
/// through any connection or transaction.
pub(crate) fn read_profiles(conn: &rusqlite::Connection) -> Result<Vec<ProfileRow>, StoreError> {
    let mut statement = conn.prepare(
        "SELECT p.name, p.revision, p.preset, r.definition_json, r.recorded_at
         FROM profiles p JOIN profile_revisions r ON r.name = p.name AND r.revision = p.revision
         WHERE p.deleted_at IS NULL ORDER BY p.name",
    )?;
    let rows: Vec<(String, i64, Option<String>, String, i64)> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|(name, rev, preset, definition_json, recorded_at)| {
            Ok(ProfileRow {
                name,
                revision: revision(rev)?,
                preset,
                definition_json,
                recorded_at,
            })
        })
        .collect()
}

impl Store {
    /// Every stored profile that isn't deleted, at its current revision, ordered by name.
    pub fn profiles(&self) -> Result<Vec<ProfileRow>, StoreError> {
        read_profiles(&self.conn)
    }

    /// The content of one revision of a profile, or none when it was never written.
    pub fn profile_revision(
        &self,
        name: &str,
        revision: u64,
    ) -> Result<Option<String>, StoreError> {
        let revision = i64::try_from(revision).map_err(|_| StoreError::Invalid {
            what: format!("a profile revision of {revision}"),
        })?;
        self.conn
            .query_row(
                "SELECT definition_json FROM profile_revisions WHERE name = ?1 AND revision = ?2",
                (name, revision),
                |row| row.get(0),
            )
            .optional()
            .map_err(StoreError::from)
    }
}
