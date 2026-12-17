//! The `client requests` transactions of `spec/storage/transactions.md`: a client's request for
//! a decision only the person makes, its decline, its expiry, and the moves the decisions that
//! answer it and the revocation of its requester make inside their own transactions.
//!
//! A request decides nothing. This table holds what a client asked for and where it stands with
//! the person; what the person decided is the chain's, or the row the decision itself changes.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use overcoil_protocol::ops::{ClientRequestKind, ClientRequestState};

use crate::chain::StoreError;
use crate::open::Store;

/// At most this many requests of one principal wait for the person at once
/// (`spec/protocol/operations.md`, `request.create`).
pub const MAX_PENDING_REQUESTS: u64 = 8;

/// How long a request waits for the person, in milliseconds: 7 days.
pub const REQUEST_LIFETIME_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// One `client_requests` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestRow {
    pub request_id: String,
    pub principal_id: String,
    pub kind: ClientRequestKind,
    /// The decision the request holds, as canonical JSON text.
    pub decision_json: String,
    pub state: ClientRequestState,
    pub created_at: i64,
    pub expires_at: i64,
    /// When it stopped being pending; none while it is pending.
    pub ended_at: Option<i64>,
    /// The person's note on a declined request, when they left one.
    pub note: Option<String>,
    /// For a decided secret import, each entry that gave no value, as JSON text.
    pub failures_json: Option<String>,
}

/// What `create` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateOutcome {
    /// The request was inserted.
    Created(RequestRow),
    /// A pending request of the same principal already holds the same kind and decision, and
    /// answers instead; nothing was written.
    Existing(RequestRow),
    /// [`MAX_PENDING_REQUESTS`] requests of the principal already wait; nothing was written.
    TooMany,
}

const COLUMNS: &str = "request_id, principal_id, kind, decision_json, state, created_at, \
     expires_at, ended_at, note, failures_json";

struct Raw {
    request_id: String,
    principal_id: String,
    kind: String,
    decision_json: String,
    state: String,
    created_at: i64,
    expires_at: i64,
    ended_at: Option<i64>,
    note: Option<String>,
    failures_json: Option<String>,
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Raw> {
    Ok(Raw {
        request_id: row.get(0)?,
        principal_id: row.get(1)?,
        kind: row.get(2)?,
        decision_json: row.get(3)?,
        state: row.get(4)?,
        created_at: row.get(5)?,
        expires_at: row.get(6)?,
        ended_at: row.get(7)?,
        note: row.get(8)?,
        failures_json: row.get(9)?,
    })
}

impl Raw {
    fn into_row(self) -> Result<RequestRow, StoreError> {
        let kind = ClientRequestKind::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == self.kind)
            .ok_or_else(|| StoreError::Invalid {
                what: format!("request kind {}", self.kind),
            })?;
        let state = ClientRequestState::ALL
            .iter()
            .copied()
            .find(|state| state.as_str() == self.state)
            .ok_or_else(|| StoreError::Invalid {
                what: format!("request state {}", self.state),
            })?;
        Ok(RequestRow {
            request_id: self.request_id,
            principal_id: self.principal_id,
            kind,
            decision_json: self.decision_json,
            state,
            created_at: self.created_at,
            expires_at: self.expires_at,
            ended_at: self.ended_at,
            note: self.note,
            failures_json: self.failures_json,
        })
    }
}

fn collect(
    statement: &mut rusqlite::Statement<'_>,
    args: impl rusqlite::Params,
) -> Result<Vec<RequestRow>, StoreError> {
    let raws = statement
        .query_map(args, read)?
        .collect::<Result<Vec<_>, _>>()?;
    raws.into_iter().map(Raw::into_row).collect()
}

/// Settles every pending request past its expiry as `expired`, inside `tx`. A request is live
/// through its expiry instant and expired one millisecond later.
pub(crate) fn settle_expired(tx: &Transaction<'_>, now_ms: i64) -> Result<usize, StoreError> {
    Ok(tx.execute(
        "UPDATE client_requests SET state = 'expired', ended_at = expires_at
         WHERE state = 'pending' AND expires_at < ?1",
        [now_ms],
    )?)
}

/// Moves one pending request not past its expiry to `decided`, inside the transaction that
/// commits the decision answering it. Returns whether it moved.
pub(crate) fn decide(
    tx: &Transaction<'_>,
    request_id: &str,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let moved = tx.execute(
        "UPDATE client_requests SET state = 'decided', ended_at = ?2
         WHERE request_id = ?1 AND state = 'pending' AND expires_at >= ?2",
        params![request_id, now_ms],
    )?;
    Ok(moved == 1)
}

/// Records, inside the transaction that decides a secret import, each entry that gave no value.
pub(crate) fn record_failures(
    tx: &Transaction<'_>,
    request_id: &str,
    failures_json: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE client_requests SET failures_json = ?2 WHERE request_id = ?1",
        params![request_id, failures_json],
    )?;
    Ok(())
}

/// [`decide`], refusing with [`StoreError::RequestNotPending`] when the request didn't move, so
/// the transaction it runs in writes nothing.
pub(crate) fn answer(
    tx: &Transaction<'_>,
    request_id: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    if decide(tx, request_id, now_ms)? {
        Ok(())
    } else {
        Err(StoreError::RequestNotPending {
            request_id: request_id.to_owned(),
        })
    }
}

/// Declines every pending request of a principal, with no note, inside the transaction that
/// appends the revocation of its enrollment.
pub(crate) fn decline_all_of(
    tx: &Transaction<'_>,
    principal_id: &str,
    now_ms: i64,
) -> Result<usize, StoreError> {
    Ok(tx.execute(
        "UPDATE client_requests SET state = 'declined', ended_at = ?2, note = NULL
         WHERE principal_id = ?1 AND state = 'pending'",
        params![principal_id, now_ms],
    )?)
}

impl Store {
    /// The `create` step: settles expired requests, then answers with a pending request of the
    /// same principal, kind and decision when one exists, refuses when the principal has
    /// [`MAX_PENDING_REQUESTS`] pending, and otherwise inserts `row` as pending, in one
    /// transaction.
    pub fn create_request(
        &mut self,
        row: &RequestRow,
        now_ms: i64,
    ) -> Result<CreateOutcome, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        settle_expired(&tx, now_ms)?;
        let existing = tx
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM client_requests
                     WHERE principal_id = ?1 AND kind = ?2 AND decision_json = ?3
                       AND state = 'pending'
                     ORDER BY created_at, request_id LIMIT 1"
                ),
                params![row.principal_id, row.kind.as_str(), row.decision_json],
                read,
            )
            .optional()?;
        if let Some(existing) = existing {
            tx.commit()?;
            return Ok(CreateOutcome::Existing(existing.into_row()?));
        }
        let pending: i64 = tx.query_row(
            "SELECT count(*) FROM client_requests WHERE principal_id = ?1 AND state = 'pending'",
            [&row.principal_id],
            |found| found.get(0),
        )?;
        if u64::try_from(pending).unwrap_or(u64::MAX) >= MAX_PENDING_REQUESTS {
            tx.commit()?;
            return Ok(CreateOutcome::TooMany);
        }
        tx.execute(
            &format!(
                "INSERT INTO client_requests ({COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, 'pending', ?5, ?6, NULL, NULL, NULL)"
            ),
            params![
                row.request_id,
                row.principal_id,
                row.kind.as_str(),
                row.decision_json,
                row.created_at,
                row.expires_at,
            ],
        )?;
        tx.commit()?;
        Ok(CreateOutcome::Created(RequestRow {
            state: ClientRequestState::Pending,
            ended_at: None,
            note: None,
            ..row.clone()
        }))
    }

    /// The `expire` step on its own. Returns how many requests expired.
    pub fn settle_expired_requests(&mut self, now_ms: i64) -> Result<usize, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let settled = settle_expired(&tx, now_ms)?;
        tx.commit()?;
        Ok(settled)
    }

    /// The `restart` step: every pending request of `kind` ends `expired` at `now_ms`, in one
    /// commit. A typed value's request held its value only in the memory of the runtime that
    /// took it, so the runtime that starts next can't answer it. Returns how many moved.
    pub fn expire_pending_of_kind(
        &mut self,
        kind: ClientRequestKind,
        now_ms: i64,
    ) -> Result<usize, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let moved = tx.execute(
            "UPDATE client_requests SET state = 'expired', ended_at = ?2
             WHERE kind = ?1 AND state = 'pending'",
            params![kind.as_str(), now_ms],
        )?;
        tx.commit()?;
        Ok(moved)
    }

    /// The `decline` step: a pending request not past its expiry moves to `declined` with the
    /// person's note. Returns whether it moved; nothing is written when it didn't.
    pub fn decline_request(
        &mut self,
        request_id: &str,
        note: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let moved = tx.execute(
            "UPDATE client_requests SET state = 'declined', ended_at = ?2, note = ?3
             WHERE request_id = ?1 AND state = 'pending' AND expires_at >= ?2",
            params![request_id, now_ms, note],
        )?;
        tx.commit()?;
        Ok(moved == 1)
    }

    /// One request by its ID.
    pub fn client_request(&self, request_id: &str) -> Result<Option<RequestRow>, StoreError> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM client_requests WHERE request_id = ?1"),
                [request_id],
                read,
            )
            .optional()?
            .map(Raw::into_row)
            .transpose()
    }

    /// Every pending request not past its expiry, oldest first, then by request ID.
    pub fn pending_requests(&self, now_ms: i64) -> Result<Vec<RequestRow>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM client_requests
             WHERE state = 'pending' AND expires_at >= ?1
             ORDER BY created_at, request_id"
        ))?;
        collect(&mut statement, [now_ms])
    }
}
