//! The `enrollment` transactions of `spec/storage/transactions.md`: a client's request to be
//! enrolled, the person's rejection, and the expiry of a request nobody answered. The person's
//! approval is an append (`Store::append_decision`), which moves the row to `approved` in the
//! transaction that appends the `client_enrollment` record.
//!
//! Whether a principal is enrolled or revoked is the chain's to say; the `enrollments` table
//! holds only the request and where it stands with the person.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use overcoil_protocol::ops::EnrollmentProgress;

use crate::chain::StoreError;
use crate::open::Store;
use crate::runs::{PRINCIPAL_COLUMNS, PrincipalRow, RawPrincipal};

/// At most this many enrollments await the person at once (`spec/protocol/principals.md`).
pub const MAX_PENDING_ENROLLMENTS: u64 = 8;

/// How long an enrollment waits for the person, in milliseconds.
pub const ENROLLMENT_LIFETIME_MS: i64 = 10 * 60 * 1000;

/// One `enrollments` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentRow {
    pub enrollment_id: String,
    pub principal_id: String,
    pub pairing_code: String,
    /// The principal the runtime proposed: the `protocol` area's principal object, with the
    /// proposed capabilities and no writable roots.
    pub proposed_json: String,
    pub state: EnrollmentProgress,
    pub begun_at: i64,
    pub expires_at: i64,
    pub decided_at: Option<i64>,
    /// The person's note on a rejected request, when they left one.
    pub note: Option<String>,
}

/// Why a request to be enrolled was refused. Nothing was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BeginRefusal {
    /// [`MAX_PENDING_ENROLLMENTS`] enrollments already await the person.
    TooMany,
    /// An enrolled or pending principal already has the name.
    NameInUse,
}

const ENROLLMENT_COLUMNS: &str = "enrollment_id, principal_id, pairing_code, proposed_json, state, \
     begun_at, expires_at, decided_at, note";

fn read_enrollment(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawEnrollment> {
    Ok(RawEnrollment {
        enrollment_id: row.get(0)?,
        principal_id: row.get(1)?,
        pairing_code: row.get(2)?,
        proposed_json: row.get(3)?,
        state: row.get(4)?,
        begun_at: row.get(5)?,
        expires_at: row.get(6)?,
        decided_at: row.get(7)?,
        note: row.get(8)?,
    })
}

struct RawEnrollment {
    enrollment_id: String,
    principal_id: String,
    pairing_code: String,
    proposed_json: String,
    state: String,
    begun_at: i64,
    expires_at: i64,
    decided_at: Option<i64>,
    note: Option<String>,
}

impl RawEnrollment {
    fn into_row(self) -> Result<EnrollmentRow, StoreError> {
        let state = EnrollmentProgress::ALL
            .iter()
            .copied()
            .find(|state| state.as_str() == self.state)
            .ok_or_else(|| StoreError::Invalid {
                what: format!("enrollment state {}", self.state),
            })?;
        Ok(EnrollmentRow {
            enrollment_id: self.enrollment_id,
            principal_id: self.principal_id,
            pairing_code: self.pairing_code,
            proposed_json: self.proposed_json,
            state,
            begun_at: self.begun_at,
            expires_at: self.expires_at,
            decided_at: self.decided_at,
            note: self.note,
        })
    }
}

/// Settles every request past its expiry as `expired`, inside `tx`. An enrollment is live through
/// its expiry instant and expired one millisecond later.
pub(crate) fn settle_expired(tx: &Transaction<'_>, now_ms: i64) -> Result<usize, StoreError> {
    Ok(tx.execute(
        "UPDATE enrollments SET state = 'expired', decided_at = expires_at
         WHERE state = 'awaiting_person' AND expires_at < ?1",
        [now_ms],
    )?)
}

/// Moves one request that still awaits the person, and has not expired, to `approved` or
/// `rejected`. Returns whether it moved.
pub(crate) fn decide(
    tx: &Transaction<'_>,
    enrollment_id: &str,
    state: EnrollmentProgress,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let moved = tx.execute(
        "UPDATE enrollments SET state = ?2, decided_at = ?3
         WHERE enrollment_id = ?1 AND state = 'awaiting_person' AND expires_at >= ?3",
        params![enrollment_id, state.as_str(), now_ms],
    )?;
    Ok(moved == 1)
}

impl Store {
    /// The `begin` step: settles expired requests, then refuses when the limit is reached or the
    /// name is taken by a pending principal or one of `enrolled_names`, the names the chain holds
    /// a current enrollment for; otherwise inserts the principal's row and the request, in one
    /// transaction.
    pub fn begin_enrollment(
        &mut self,
        principal: &PrincipalRow,
        enrollment: &EnrollmentRow,
        enrolled_names: &[String],
        now_ms: i64,
    ) -> Result<Result<(), BeginRefusal>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        settle_expired(&tx, now_ms)?;
        let pending: i64 = tx.query_row(
            "SELECT count(*) FROM enrollments WHERE state = 'awaiting_person'",
            [],
            |row| row.get(0),
        )?;
        if u64::try_from(pending).unwrap_or(u64::MAX) >= MAX_PENDING_ENROLLMENTS {
            tx.commit()?;
            return Ok(Err(BeginRefusal::TooMany));
        }
        let pending_name: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM enrollments e JOIN principals p
                ON p.principal_id = e.principal_id
             WHERE e.state = 'awaiting_person' AND p.name = ?1)",
            [&principal.name],
            |row| row.get(0),
        )?;
        if pending_name || enrolled_names.contains(&principal.name) {
            tx.commit()?;
            return Ok(Err(BeginRefusal::NameInUse));
        }
        tx.execute(
            &format!("INSERT INTO principals ({PRINCIPAL_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
            params![
                principal.principal_id,
                principal.name,
                principal.kind.as_str(),
                principal.display_name,
                principal.client_version,
                principal.claimed_info_json,
                principal.key.as_slice(),
                principal.created_at,
            ],
        )?;
        tx.execute(
            &format!(
                "INSERT INTO enrollments ({ENROLLMENT_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, 'awaiting_person', ?5, ?6, NULL, NULL)"
            ),
            params![
                enrollment.enrollment_id,
                enrollment.principal_id,
                enrollment.pairing_code,
                enrollment.proposed_json,
                enrollment.begun_at,
                enrollment.expires_at,
            ],
        )?;
        tx.commit()?;
        Ok(Ok(()))
    }

    /// The `expire` step on its own: every request past its expiry becomes `expired`. Returns how
    /// many did.
    pub fn settle_expired_enrollments(&mut self, now_ms: i64) -> Result<usize, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let settled = settle_expired(&tx, now_ms)?;
        tx.commit()?;
        Ok(settled)
    }

    /// The `reject` step: the request moves from `awaiting_person` to `rejected`, with the
    /// person's note when they left one, when it has not expired. Returns whether it moved;
    /// nothing is written when it didn't.
    pub fn reject_enrollment(
        &mut self,
        enrollment_id: &str,
        note: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let moved = decide(&tx, enrollment_id, EnrollmentProgress::Rejected, now_ms)?;
        if moved {
            tx.execute(
                "UPDATE enrollments SET note = ?2 WHERE enrollment_id = ?1",
                params![enrollment_id, note],
            )?;
        }
        tx.commit()?;
        Ok(moved)
    }

    /// One request by its ID.
    pub fn enrollment(&self, enrollment_id: &str) -> Result<Option<EnrollmentRow>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {ENROLLMENT_COLUMNS} FROM enrollments WHERE enrollment_id = ?1"),
                [enrollment_id],
                read_enrollment,
            )
            .optional()?
            .map(RawEnrollment::into_row)
            .transpose()
    }

    /// The request that made a principal, or none for a principal no client asked to become,
    /// such as the app principal.
    pub fn enrollment_of(&self, principal_id: &str) -> Result<Option<EnrollmentRow>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {ENROLLMENT_COLUMNS} FROM enrollments WHERE principal_id = ?1"),
                [principal_id],
                read_enrollment,
            )
            .optional()?
            .map(RawEnrollment::into_row)
            .transpose()
    }

    /// Every request still awaiting the person, with its principal's row, oldest first, then by
    /// enrollment ID. A request past its expiry is left out, whether or not it was settled yet.
    pub fn pending_enrollments(
        &self,
        now_ms: i64,
    ) -> Result<Vec<(EnrollmentRow, PrincipalRow)>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {ENROLLMENT_COLUMNS} FROM enrollments
             WHERE state = 'awaiting_person' AND expires_at >= ?1
             ORDER BY begun_at, enrollment_id"
        ))?;
        let rows = statement
            .query_map([now_ms], read_enrollment)?
            .collect::<Result<Vec<_>, _>>()?;
        let mut pending = Vec::with_capacity(rows.len());
        for raw in rows {
            let enrollment = raw.into_row()?;
            let principal =
                self.principal(&enrollment.principal_id)?
                    .ok_or_else(|| StoreError::Invalid {
                        what: format!(
                            "an enrollment of the missing principal {}",
                            enrollment.principal_id
                        ),
                    })?;
            pending.push((enrollment, principal));
        }
        Ok(pending)
    }

    /// Every principal's row, ordered by creation time, then principal ID.
    pub fn principals(&self) -> Result<Vec<PrincipalRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {PRINCIPAL_COLUMNS} FROM principals ORDER BY created_at, principal_id"
        ))?;
        let rows = statement
            .query_map([], RawPrincipal::read)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(RawPrincipal::into_row).collect()
    }
}
