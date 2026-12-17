//! The `setting lines` transactions of `spec/storage/transactions.md`: what the runtime last read
//! of each safety line of the settings file and the change proposed from it, the page the person
//! answers, and the reset a recovery makes.
//!
//! The rows decide nothing. A safety value is in force only through its `setting_change` record
//! in the chain; the rows keep a restart from asking again what the person answered.

use rusqlite::{Transaction, TransactionBehavior, params};
use serde_json::Value;

use overcoil_format::{canonical_json, string_enum};
use overcoil_protocol::decisions::SettingScope;
use overcoil_protocol::settings::Scope;

use crate::chain::{ChainRecord, Local, StoreError};
use crate::open::Store;
use crate::policy::Payload;

string_enum! {
    /// Where the change proposed from a line stands with the person.
    pub enum ProposalState {
        Pending = "pending",
        Approved = "approved",
        Declined = "declined",
        Superseded = "superseded",
    }
}

/// The latest change proposed from a line: its page, the value asked for, the value in force it
/// was judged against, the read that proposed it, and the person's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub state: ProposalState,
    pub page_id: String,
    pub asked: Value,
    pub in_force: Value,
    pub read_number: u64,
    pub read_at: i64,
    /// When the person approved or declined it; none otherwise.
    pub decided_at: Option<i64>,
    /// The person's note on a decline, when they left one.
    pub note: Option<String>,
}

/// One `setting_lines` row: a safety key and scope, the valid value the latest read found on its
/// line, none while that read found none, and the latest change proposed from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingLine {
    pub key: String,
    pub scope: SettingScope,
    pub line: Option<Value>,
    pub proposal: Option<Proposal>,
}

const COLUMNS: &str = "key, scope_kind, scope_name, line_json, state, page_id, asked_json, \
     in_force_json, read_number, read_at, decided_at, note";

fn json_text(value: &Value) -> Result<String, StoreError> {
    String::from_utf8(canonical_json(value)).map_err(|_| StoreError::Invalid {
        what: "a setting value whose canonical bytes are not UTF-8".to_owned(),
    })
}

fn json_value(text: &str) -> Result<Value, StoreError> {
    Ok(serde_json::from_str(text)?)
}

fn invalid(what: &str) -> StoreError {
    StoreError::Invalid {
        what: what.to_owned(),
    }
}

type Raw = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

fn read_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<Raw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
    ))
}

fn into_line(raw: Raw) -> Result<SettingLine, StoreError> {
    let (
        key,
        kind,
        name,
        line,
        state,
        page_id,
        asked,
        in_force,
        read_number,
        read_at,
        decided,
        note,
    ) = raw;
    let kind = Scope::ALL
        .iter()
        .copied()
        .find(|scope| scope.as_str() == kind)
        .ok_or_else(|| invalid("a setting line of no known scope"))?;
    let proposal = match (state, page_id, asked, in_force, read_number, read_at) {
        (Some(state), Some(page_id), Some(asked), Some(in_force), Some(number), Some(read_at)) => {
            Some(Proposal {
                state: ProposalState::ALL
                    .iter()
                    .copied()
                    .find(|known| known.as_str() == state)
                    .ok_or_else(|| invalid("a setting proposal in no known state"))?,
                page_id,
                asked: json_value(&asked)?,
                in_force: json_value(&in_force)?,
                read_number: u64::try_from(number)
                    .map_err(|_| invalid("a setting proposal's read number"))?,
                read_at,
                decided_at: decided,
                note,
            })
        }
        (None, None, None, None, None, None) => None,
        _ => return Err(invalid("a setting proposal with some of its columns")),
    };
    Ok(SettingLine {
        key,
        scope: SettingScope::of(kind, &name),
        line: line.as_deref().map(json_value).transpose()?,
        proposal,
    })
}

/// Writes each row whole, inserting it or replacing the one of its key and scope.
pub(crate) fn write_rows(tx: &Transaction<'_>, rows: &[SettingLine]) -> Result<(), StoreError> {
    for row in rows {
        let line = row.line.as_ref().map(json_text).transpose()?;
        let proposal = row.proposal.as_ref();
        let asked = proposal.map(|p| json_text(&p.asked)).transpose()?;
        let in_force = proposal.map(|p| json_text(&p.in_force)).transpose()?;
        let read_number = proposal
            .map(|p| i64::try_from(p.read_number))
            .transpose()
            .map_err(|_| invalid("a read number past the store's range"))?;
        tx.execute(
            &format!(
                "INSERT OR REPLACE INTO setting_lines ({COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                row.key,
                row.scope.kind().as_str(),
                row.scope.name(),
                line,
                proposal.map(|p| p.state.as_str()),
                proposal.map(|p| p.page_id.as_str()),
                asked,
                in_force,
                read_number,
                proposal.map(|p| p.read_at),
                proposal.and_then(|p| p.decided_at),
                proposal.and_then(|p| p.note.as_deref()),
            ],
        )?;
    }
    Ok(())
}

/// Moves the page's pending rows to `approved`; exactly `count` must be pending, one for each
/// record the approval appends, or nothing is written.
pub(crate) fn approve_page(
    tx: &Transaction<'_>,
    page_id: &str,
    count: usize,
    now_ms: i64,
) -> Result<(), StoreError> {
    let moved = tx.execute(
        "UPDATE setting_lines SET state = 'approved', decided_at = ?2
         WHERE page_id = ?1 AND state = 'pending'",
        params![page_id, now_ms],
    )?;
    if moved == count && count > 0 {
        Ok(())
    } else {
        Err(StoreError::SettingsPageNotPending {
            page_id: page_id.to_owned(),
        })
    }
}

/// Deletes every row, inside a recovery that resets the chain.
pub(crate) fn forget_all(tx: &Transaction<'_>) -> Result<(), StoreError> {
    tx.execute("DELETE FROM setting_lines", [])?;
    Ok(())
}

impl Store {
    /// Every row, by key, then scope kind, then scope name.
    pub fn setting_lines(&self) -> Result<Vec<SettingLine>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM setting_lines ORDER BY key, scope_kind, scope_name"
        ))?;
        let raws = statement
            .query_map([], read_raw)?
            .collect::<Result<Vec<_>, _>>()?;
        raws.into_iter().map(into_line).collect()
    }

    /// The `judge` step: `rows` written whole and `records` appended in one transaction, the
    /// records through the `append` transaction when there are any. Refused in lockdown, writing
    /// nothing.
    pub fn judge_setting_lines(
        &mut self,
        rows: &[SettingLine],
        records: Vec<Payload>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        if let Some(lockdown) = self.lockdown {
            return Err(StoreError::Lockdown(lockdown));
        }
        if !records.is_empty() {
            return self.append_in(
                records,
                &[],
                Local::SettingLines(rows),
                None,
                now_ms,
                &mut |_| false,
            );
        }
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        write_rows(&tx, rows)?;
        tx.commit()?;
        Ok(Vec::new())
    }

    /// The `approve` step: the page's records appended, its pending rows moved to `approved` and
    /// the presence challenge consumed, in one transaction. A page whose rows aren't all still
    /// pending is [`StoreError::SettingsPageNotPending`], and nothing is written.
    pub fn approve_settings(
        &mut self,
        page_id: &str,
        records: Vec<Payload>,
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        let count = records.len();
        self.append_in(
            records,
            &[],
            Local::SettingsApproval(page_id, count),
            challenge,
            now_ms,
            &mut |_| false,
        )
    }

    /// The `decline` step: the page's pending rows moved to `declined`, with the person's note;
    /// false, writing nothing, when none is pending.
    pub fn decline_settings(
        &mut self,
        page_id: &str,
        note: Option<&str>,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let moved = tx.execute(
            "UPDATE setting_lines SET state = 'declined', decided_at = ?2, note = ?3
             WHERE page_id = ?1 AND state = 'pending'",
            params![page_id, now_ms, note],
        )?;
        tx.commit()?;
        Ok(moved > 0)
    }
}
