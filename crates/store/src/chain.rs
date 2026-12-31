//! The signed policy chain of `spec/policy/chain.md`: records signed with the chain key, linked
//! by their record hashes, and pinned by the head the keychain holds.
//!
//! A store verifies the whole current chain when it opens, and again inside every transaction
//! that decides from it: the request, expire and dispatch transactions and every append. Any
//! failure puts the store into lockdown with the cause and sequence number the first failing
//! check names. Lockdown lasts for the life of the open store: nothing appends, and every
//! transaction hands the runtime no records and the lockdown, so every gate refuses. Only the
//! key store reaches the keychain, and every read it makes is non-interactive
//! ([`crate::keys::KeyStore`]).
//!
//! The key is generated on first run, when the keychain holds neither key nor head and the
//! store holds no record. It is never generated over an existing record or head.

use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde_json::Value;

use overcoil_format::canonical_json;
use overcoil_protocol::Time;

use crate::base64;
use crate::crypto::{constant_time_eq, hmac_sha256, sha256_hex};
use crate::instant;
use crate::keys::{ChainKey, KEY_BYTES, KeyItem, KeyStore, KeyStoreError};
use crate::migrations::Migrations;
use crate::open::{OpenError, OpenOptions, Store, open_writer};
use crate::platform;
use crate::policy::{
    ClientEnrollment, Head, LockdownCause, POLICY_RECORD_VERSION, Payload, PolicyRecord,
};

/// The label the code's message starts with, before a zero byte and the signing input.
pub const SIGNING_LABEL: &[u8] = b"overcoil-policy-record-1";

/// The `previous_hash` of record 1: 64 zero digits.
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// What verification observed: the chain verified, or the store is in lockdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integrity {
    Verified,
    Lockdown(Lockdown),
}

impl Integrity {
    pub const fn lockdown(self) -> Option<Lockdown> {
        match self {
            Self::Verified => None,
            Self::Lockdown(lockdown) => Some(lockdown),
        }
    }
}

/// Why the store is in lockdown: the cause of the first check that failed, and the sequence
/// number it failed at, or none for a key that is missing or unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lockdown {
    pub cause: LockdownCause,
    pub seq: Option<u64>,
}

impl Lockdown {
    pub const fn at(cause: LockdownCause, seq: Option<u64>) -> Self {
        Self { cause, seq }
    }
}

impl std::fmt::Display for Lockdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.seq {
            Some(seq) => write!(f, "{} at record {seq}", self.cause.as_str()),
            None => f.write_str(self.cause.as_str()),
        }
    }
}

/// The chain key as a verification reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    Present(ChainKey),
    Missing,
    Unreadable,
}

/// The chain head as a verification reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadState {
    Present(Head),
    Absent,
    Unreadable,
}

/// The last record of a verified chain: its sequence number and record hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tip {
    pub seq: u64,
    pub hash: String,
}

impl Tip {
    pub(crate) fn head(&self) -> Head {
        Head {
            hash: self.hash.clone(),
            policy_record: POLICY_RECORD_VERSION,
            seq: self.seq,
        }
    }
}

/// The signing input of a record as the code's message: the label, a zero byte and the
/// record's canonical bytes with its `mac` member removed.
pub fn signing_message(record: &Value) -> Vec<u8> {
    let mut unsigned = record.clone();
    if let Some(members) = unsigned.as_object_mut() {
        members.remove("mac");
    }
    let mut message = SIGNING_LABEL.to_vec();
    message.push(0);
    message.extend_from_slice(&canonical_json(&unsigned));
    message
}

/// The record's code under a key, as base64url without padding.
pub fn record_code(key: &ChainKey, record: &Value) -> String {
    base64::encode_url(&hmac_sha256(key.as_bytes(), &signing_message(record)))
}

/// The record hash: the SHA-256 of the whole record's canonical bytes, `mac` included.
pub fn record_hash(record: &Value) -> String {
    sha256_hex(&canonical_json(record))
}

/// One record read on its own: the record when it passes the schema and its code verifies under
/// the key in constant time, and none otherwise. Its sequence number and link are not checked,
/// so this is never a chain's verification; it is the check `spec/policy/chain.md` (unchanged
/// commands after a re-trust) makes of each record of a replaced chain.
pub fn verifies_alone(record: &Value, key: &ChainKey) -> Option<PolicyRecord> {
    let typed: PolicyRecord = serde_json::from_value(record.clone()).ok()?;
    if typed.policy_record != POLICY_RECORD_VERSION {
        return None;
    }
    let code = record_code(key, record);
    constant_time_eq(code.as_bytes(), typed.mac.as_bytes()).then_some(typed)
}

/// Walks a chain one record at a time, applying the checks of `spec/policy/chain.md` in order:
/// the schema, the sequence number, the link, and the code.
pub(crate) struct Walker<'k> {
    key: &'k ChainKey,
    pub(crate) tip: Option<Tip>,
}

impl<'k> Walker<'k> {
    pub(crate) fn new(key: &'k ChainKey, tip: Option<Tip>) -> Self {
        Self { key, tip }
    }

    pub(crate) fn step(&mut self, record: &Value) -> Result<(), Lockdown> {
        let expected = self.tip.as_ref().map_or(1, |tip| tip.seq + 1);
        // A record that fails the schema names the sequence number it claims, or its position.
        let claimed = record
            .get("seq")
            .and_then(Value::as_u64)
            .unwrap_or(expected);
        let typed: PolicyRecord = serde_json::from_value(record.clone())
            .map_err(|_| Lockdown::at(LockdownCause::RecordAltered, Some(claimed)))?;
        if typed.policy_record != POLICY_RECORD_VERSION {
            return Err(Lockdown::at(LockdownCause::RecordAltered, Some(claimed)));
        }
        if typed.seq != expected {
            return Err(Lockdown::at(LockdownCause::ChainBroken, Some(typed.seq)));
        }
        let previous = self
            .tip
            .as_ref()
            .map_or(GENESIS_HASH, |tip| tip.hash.as_str());
        if typed.previous_hash != previous {
            return Err(Lockdown::at(LockdownCause::ChainBroken, Some(typed.seq)));
        }
        let code = record_code(self.key, record);
        if !constant_time_eq(code.as_bytes(), typed.mac.as_bytes()) {
            return Err(Lockdown::at(LockdownCause::RecordAltered, Some(typed.seq)));
        }
        self.tip = Some(Tip {
            seq: typed.seq,
            hash: record_hash(record),
        });
        Ok(())
    }
}

/// Verifies a chain, given as its records in the order they are stored, against the key and the
/// head the keychain holds (`spec/policy/chain.md`, appending and verifying). The first check
/// that fails decides the lockdown; later records are not examined. Returns the chain's tip,
/// none for a chain with no record.
///
/// A head that is absent while records exist, and a last record ahead of the head, are reported
/// as `head_behind`: the head and the chain disagree, and only a person may settle it.
pub fn verify_chain(
    records: &[Value],
    key: &KeyState,
    head: &HeadState,
) -> Result<Option<Tip>, Lockdown> {
    let key = match key {
        KeyState::Present(key) => key,
        KeyState::Missing => return Err(Lockdown::at(LockdownCause::KeyMissing, None)),
        KeyState::Unreadable => return Err(Lockdown::at(LockdownCause::KeyUnreadable, None)),
    };
    let head = match head {
        HeadState::Present(head) => Some(head),
        HeadState::Absent => None,
        HeadState::Unreadable => return Err(Lockdown::at(LockdownCause::KeyUnreadable, None)),
    };
    let mut walker = Walker::new(key, None);
    for record in records {
        walker.step(record)?;
    }
    match (&walker.tip, head) {
        (None, None) => Ok(None),
        (Some(tip), Some(head))
            if tip.seq == head.seq
                && constant_time_eq(tip.hash.as_bytes(), head.hash.as_bytes()) =>
        {
            Ok(walker.tip)
        }
        (_, Some(head)) => Err(Lockdown::at(LockdownCause::HeadBehind, Some(head.seq))),
        (Some(tip), None) => Err(Lockdown::at(LockdownCause::HeadBehind, Some(tip.seq))),
    }
}

/// Reads the key without asking a person. A key of the wrong length is one that cannot be read.
pub(crate) fn read_key(keys: &dyn KeyStore) -> KeyState {
    match keys.read(KeyItem::Key) {
        Ok(None) => KeyState::Missing,
        Ok(Some(bytes)) => match <[u8; KEY_BYTES]>::try_from(bytes.as_slice()) {
            Ok(bytes) => KeyState::Present(ChainKey::from_bytes(bytes)),
            Err(_) => KeyState::Unreadable,
        },
        Err(_) => KeyState::Unreadable,
    }
}

/// Reads the head without asking a person. A head whose bytes are not the schema's `head` is
/// one that cannot be read.
fn read_head(keys: &dyn KeyStore) -> HeadState {
    match keys.read(KeyItem::Head) {
        Ok(None) => HeadState::Absent,
        Ok(Some(bytes)) => match serde_json::from_slice::<Head>(&bytes) {
            Ok(head) if head.policy_record == POLICY_RECORD_VERSION => HeadState::Present(head),
            _ => HeadState::Unreadable,
        },
        Err(_) => HeadState::Unreadable,
    }
}

/// A profile's content at a new revision, written with the `profile_definition` record that
/// names it (`spec/storage/transactions.md`): the `profile_revisions` row, and the `profiles`
/// row that makes it current. `definition_json` is the `environment` area's profile object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileWrite {
    pub name: String,
    pub revision: u64,
    /// The preset the profile was first stored from, or none.
    pub preset: Option<String>,
    pub definition_json: String,
}

/// A record of the current chain as the store read it. A transaction that decides from records
/// hands them over only when the chain verified.
#[derive(Debug, Clone, PartialEq)]
pub struct ChainRecord {
    pub chain_id: i64,
    pub seq: u64,
    pub recorded_at: Time,
    pub payload: Payload,
}

/// A presence challenge the store issued, as its row holds it: the value, the decision it binds,
/// its lifetime in Unix milliseconds, whether a record or a decision that appends none consumed
/// it, and for a `decision.confirm_run` challenge the run it was issued for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeRow {
    pub challenge: String,
    pub decision_fingerprint: String,
    pub issued_at: i64,
    pub expires_at: i64,
    pub consumed: bool,
    pub run_id: Option<String>,
}

/// The local row a decision writes in its append transaction.
pub(crate) enum Local<'a> {
    None,
    Archive(&'a crate::tombstones::Archive),
    Schedules(&'a [crate::schedules::ScheduleWrite]),
    /// The client's request the decision answers, which moves to `decided` in its transaction.
    Answer(&'a str),
    /// The settings file's safety lines a read judged, written with the stricter values it
    /// records.
    SettingLines(&'a [crate::setting_lines::SettingLine]),
    /// A settings page's approval: its pending rows, as many as it appends records, move to
    /// `approved`.
    SettingsApproval(&'a str, usize),
}

/// The crash points of the `append` transaction, in `spec/storage/crash-points.json`'s words
/// and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendPoint {
    /// The record rows and the local rows were written; the keychain is untouched.
    AfterRecord,
    /// The keychain head names the decision's last record, and the store has not committed.
    AfterHead,
    /// The commit returned.
    AfterCommit,
}

impl AppendPoint {
    pub const ALL: [Self; 3] = [Self::AfterRecord, Self::AfterHead, Self::AfterCommit];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterRecord => "append.after_record",
            Self::AfterHead => "append.after_head",
            Self::AfterCommit => "append.after_commit",
        }
    }
}

/// Why the store could not append or read.
#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    /// A stored document does not deserialize.
    Json(serde_json::Error),
    /// A stored sequence number is not a natural number.
    Sequence {
        seq: i64,
    },
    /// An admission's generation is not one above the command's current generation, or 1 for a
    /// command with none (`spec/policy/admission.md`).
    GenerationOutOfOrder {
        command_id: String,
        expected: u64,
        found: u64,
    },
    /// A row holds something the schema's checks admit but the crate cannot use.
    Invalid {
        what: String,
    },
    /// The challenge an append names is not one this store issued, or a record already
    /// consumed it (`spec/policy/presence.md`).
    ChallengeUnavailable {
        used: bool,
    },
    /// A profile's new revision is not one above its current one, or 1 for a profile with none
    /// (`spec/environment/profiles.md`).
    ProfileRevisionOutOfOrder {
        name: String,
        expected: u64,
        found: u64,
    },
    /// A `profile_deletion` record names a profile that isn't stored at that revision, or one
    /// the same decision also writes (`spec/environment/profiles.md`).
    ProfileNotCurrent {
        name: String,
        revision: u64,
    },
    /// A `client_enrollment` record names an enrollment request that no longer awaits the person,
    /// or is past its expiry, so the approval is not made (`spec/storage/transactions.md`).
    EnrollmentNotPending {
        enrollment_id: String,
    },
    /// A decision names a client's request that is no longer pending, or is past its expiry, so
    /// the decision is not made (`spec/storage/transactions.md`, client requests).
    RequestNotPending {
        request_id: String,
    },
    /// A settings page's approval names a page whose changes are no longer all pending, so
    /// nothing is appended (`spec/storage/transactions.md`, setting lines).
    SettingsPageNotPending {
        page_id: String,
    },
    /// The chain's output folder history establishes no set, or a decision about an output
    /// folder can't stand on it, so nothing is appended.
    OutputFolder(crate::output_folders::OutputFolderError),
    /// The store is in lockdown, so nothing is appended (`spec/policy/chain.md`).
    Lockdown(Lockdown),
    /// The store has observed no lockdown, so there is nothing to recover from.
    NotInLockdown,
    /// The keychain head could not be written, so the decision was not made.
    KeyStore(KeyStoreError),
    /// A run transaction stopped at a crash point because its caller's `crash` argument asked it
    /// to, as a killed process would stop there (`spec/storage/crash-points.json`). Nothing after
    /// the point ran.
    Crashed(crate::runs::Point),
    /// The append transaction stopped at a crash point, as [`Self::Crashed`] does.
    AppendCrashed(AppendPoint),
    /// The recovery transaction stopped at a crash point, as [`Self::Crashed`] does.
    RecoveryCrashed(crate::recovery::RecoveryPoint),
    /// The startup recover transaction stopped at a crash point, as [`Self::Crashed`] does.
    RecoverCrashed(crate::runs::RecoverPoint),
    /// A retention transaction stopped at a crash point, as [`Self::Crashed`] does.
    RetentionCrashed(crate::artifacts::RetentionPoint),
    /// A claim or skip transaction stopped at a crash point, as [`Self::Crashed`] does.
    ScheduleCrashed(crate::schedules::SchedulePoint),
    /// The schedule no longer has the state or revision the decision read, so nothing was
    /// changed.
    ScheduleChanged {
        schedule_id: String,
    },
    /// A flow transaction stopped at a crash point, as [`Self::Crashed`] does.
    FlowCrashed(crate::flows::FlowPoint),
    /// The recover transaction was given no flow recovery while the store holds a running
    /// flow's run, a parked step or an open offer, whose clock readings and endings need one;
    /// nothing was written.
    FlowRecoveryNeeded,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(source) => write!(f, "sqlite: {source}"),
            Self::Json(source) => write!(f, "a stored document does not deserialize: {source}"),
            Self::Sequence { seq } => write!(f, "a stored record has sequence number {seq}"),
            Self::GenerationOutOfOrder {
                command_id,
                expected,
                found,
            } => write!(
                f,
                "admission for {command_id} carries generation {found}, not {expected}"
            ),
            Self::Invalid { what } => write!(f, "the store holds {what}"),
            Self::ChallengeUnavailable { used: true } => {
                f.write_str("the presence challenge was consumed by an earlier record")
            }
            Self::ChallengeUnavailable { used: false } => {
                f.write_str("the presence challenge is not one this store issued")
            }
            Self::ProfileRevisionOutOfOrder {
                name,
                expected,
                found,
            } => write!(
                f,
                "profile {name} is written at revision {found}, not {expected}"
            ),
            Self::ProfileNotCurrent { name, revision } => write!(
                f,
                "profile {name} is not stored at revision {revision}, so it can\u{2019}t be deleted"
            ),
            Self::EnrollmentNotPending { enrollment_id } => write!(
                f,
                "enrollment {enrollment_id} no longer awaits the person, so it can\u{2019}t be approved"
            ),
            Self::RequestNotPending { request_id } => write!(
                f,
                "request {request_id} no longer waits for the person, so no decision can answer it"
            ),
            Self::SettingsPageNotPending { page_id } => write!(
                f,
                "settings page {page_id} no longer waits for the person, so it can\u{2019}t be approved"
            ),
            Self::OutputFolder(source) => write!(f, "{source}"),
            Self::Lockdown(lockdown) => write!(f, "the policy chain is in lockdown: {lockdown}"),
            Self::NotInLockdown => f.write_str("the policy chain is not in lockdown"),
            Self::KeyStore(source) => write!(f, "{source}"),
            Self::Crashed(point) => write!(f, "stopped at the crash point {}", point.as_str()),
            Self::AppendCrashed(point) => {
                write!(f, "stopped at the crash point {}", point.as_str())
            }
            Self::RecoveryCrashed(point) => {
                write!(f, "stopped at the crash point {}", point.as_str())
            }
            Self::RecoverCrashed(point) => {
                write!(f, "stopped at the crash point {}", point.as_str())
            }
            Self::RetentionCrashed(point) => {
                write!(f, "stopped at the crash point {}", point.as_str())
            }
            Self::ScheduleCrashed(point) => {
                write!(f, "stopped at the crash point {}", point.as_str())
            }
            Self::ScheduleChanged { schedule_id } => {
                write!(
                    f,
                    "schedule {schedule_id} changed since the decision read it"
                )
            }
            Self::FlowCrashed(point) => {
                write!(f, "stopped at the crash point {}", point.as_str())
            }
            Self::FlowRecoveryNeeded => f.write_str(
                "the store holds flows the recover transaction needs the flow clock and the \
                 flow results for",
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(source: rusqlite::Error) -> Self {
        Self::Sqlite(source)
    }
}

impl From<crate::output_folders::OutputFolderError> for StoreError {
    fn from(source: crate::output_folders::OutputFolderError) -> Self {
        Self::OutputFolder(source)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(source: serde_json::Error) -> Self {
        Self::Json(source)
    }
}

const CURRENT_ADMISSION: &str = "SELECT r.chain_id, r.seq, r.record_json
     FROM policy_records r JOIN policy_chains c ON c.chain_id = r.chain_id
     WHERE c.replaced_at IS NULL AND r.kind = 'admission'
       AND json_extract(r.record_json, '$.payload.command_id') = ?1
     ORDER BY r.seq DESC LIMIT 1";

/// The current chain's `file_move` records naming a command, which a read of its admission
/// carries over through (`crate::schedule_moves::carry_moves`).
const CURRENT_MOVES: &str = "SELECT r.chain_id, r.seq, r.record_json
     FROM policy_records r JOIN policy_chains c ON c.chain_id = r.chain_id
     WHERE c.replaced_at IS NULL AND r.kind = 'file_move'
       AND json_extract(r.record_json, '$.payload.command_id') = ?1
     ORDER BY r.seq";

/// SQLite hands integers back as `i64`; a sequence number below 1 cannot come from this crate.
pub(crate) fn read_seq(seq: i64) -> Result<u64, StoreError> {
    u64::try_from(seq)
        .ok()
        .filter(|seq| *seq >= 1)
        .ok_or(StoreError::Sequence { seq })
}

pub(crate) fn seq_param(seq: u64) -> Result<i64, StoreError> {
    i64::try_from(seq).map_err(|_| StoreError::Sequence { seq: i64::MAX })
}

pub(crate) fn chain_record(chain_id: i64, seq: i64, json: &str) -> Result<ChainRecord, StoreError> {
    let record: PolicyRecord = serde_json::from_str(json)?;
    Ok(ChainRecord {
        chain_id,
        seq: read_seq(seq)?,
        recorded_at: record.recorded_at,
        payload: record.payload,
    })
}

/// A stored record's sequence number and its bytes.
pub(crate) type Row = (i64, String);

/// The current chain's ID and its rows, in the order of their sequence numbers.
pub(crate) fn current_rows(conn: &Connection) -> Result<(Option<i64>, Vec<Row>), StoreError> {
    let chain_id: Option<i64> = conn
        .query_row(
            "SELECT chain_id FROM policy_chains WHERE replaced_at IS NULL",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(chain_id) = chain_id else {
        return Ok((None, Vec::new()));
    };
    let mut statement = conn
        .prepare("SELECT seq, record_json FROM policy_records WHERE chain_id = ?1 ORDER BY seq")?;
    let rows = statement
        .query_map([chain_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok((Some(chain_id), rows))
}

fn parse_rows(chain_id: i64, rows: &[Row]) -> Result<Vec<ChainRecord>, StoreError> {
    rows.iter()
        .map(|(seq, json)| chain_record(chain_id, *seq, json))
        .collect()
}

/// What verifying the current chain inside a transaction found.
pub(crate) struct ChainRead {
    /// The records, when the chain verified; none in lockdown.
    pub records: Vec<ChainRecord>,
    pub integrity: Integrity,
    /// The current chain's row, when one exists.
    pub chain_id: Option<i64>,
    /// The verified tip, and the key that verified it.
    pub verified: Option<(Option<Tip>, ChainKey)>,
}

/// Verifies the current chain through `conn`, reading the key and head through `keys`. A
/// lockdown already observed stays: nothing is verified again, and no record is handed out.
pub(crate) fn read_chain(
    conn: &Connection,
    keys: &dyn KeyStore,
    earlier: Option<Lockdown>,
) -> Result<ChainRead, StoreError> {
    let (chain_id, rows) = current_rows(conn)?;
    let locked = |lockdown| ChainRead {
        records: Vec::new(),
        integrity: Integrity::Lockdown(lockdown),
        chain_id,
        verified: None,
    };
    if let Some(lockdown) = earlier {
        return Ok(locked(lockdown));
    }
    let key = read_key(keys);
    let head = read_head(keys);
    // A row whose bytes do not parse fails the schema check like any other altered record.
    let values: Vec<Value> = rows
        .iter()
        .map(|(_, json)| serde_json::from_str(json).unwrap_or(Value::Null))
        .collect();
    let tip = match verify_chain(&values, &key, &head) {
        Ok(tip) => tip,
        Err(lockdown) => return Ok(locked(lockdown)),
    };
    let KeyState::Present(key) = key else {
        return Err(StoreError::Invalid {
            what: "a verified chain without a key".to_owned(),
        });
    };
    let mut records = match chain_id {
        Some(chain_id) => parse_rows(chain_id, &rows)?,
        None => Vec::new(),
    };
    crate::schedule_moves::carry_moves(&mut records);
    Ok(ChainRead {
        records,
        integrity: Integrity::Verified,
        chain_id,
        verified: Some((tip, key)),
    })
}

impl Store {
    /// Opens the store under `support` by the procedure of `spec/storage/migrations.md`, then
    /// verifies the chain against the key and head `keys` holds. A store that opens in lockdown
    /// is still returned: the runtime starts, reports the lockdown and dispatches nothing.
    ///
    /// On first run, when the keychain holds neither key nor head and the store no record, a key
    /// is drawn from the kernel's random source and written through `keys` before verifying.
    pub fn open(
        support: &Path,
        migrations: &Migrations,
        options: &OpenOptions<'_>,
        keys: Arc<dyn KeyStore>,
    ) -> Result<Self, OpenError> {
        let (conn, opened) = open_writer(support, migrations, options)?;
        let mut store = Self {
            conn,
            opened,
            keys,
            lockdown: None,
            commitment_key: None,
            run_changes: Vec::new(),
            deciding: None,
            problem_lifetime_ms: i64::try_from(crate::problems::KEEP_DAYS_DEFAULT)
                .unwrap_or(30)
                .saturating_mul(crate::problems::DAY_MS),
        };
        store.create_first_key()?;
        store.verify().map_err(|error| OpenError::Corrupt {
            what: error.to_string(),
        })?;
        Ok(store)
    }

    /// Writes a new key when nothing exists that a key could have signed: no key, no head and
    /// no record in any chain. A read that fails leaves everything as it is, and a key that
    /// cannot be written stays missing; verification then reports the lockdown.
    fn create_first_key(&mut self) -> Result<(), OpenError> {
        let records: i64 =
            self.conn
                .query_row("SELECT count(*) FROM policy_records", [], |row| row.get(0))?;
        if records != 0 {
            return Ok(());
        }
        if !matches!(self.keys.read(KeyItem::Key), Ok(None))
            || !matches!(self.keys.read(KeyItem::Head), Ok(None))
        {
            return Ok(());
        }
        let bytes = platform::random_key().map_err(|source| OpenError::Io {
            path: "/dev/urandom".into(),
            source,
        })?;
        let _ = self.keys.write(KeyItem::Key, &bytes);
        Ok(())
    }

    /// The integrity the store last observed, without reading the keychain.
    pub fn integrity(&self) -> Integrity {
        self.lockdown
            .map_or(Integrity::Verified, Integrity::Lockdown)
    }

    /// Verifies the whole current chain now, reading the key and head. A failure puts the store
    /// into lockdown, which lasts for the life of the open store.
    pub fn verify(&mut self) -> Result<Integrity, StoreError> {
        let read = read_chain(&self.conn, &*self.keys, self.lockdown)?;
        self.observe(&read);
        Ok(read.integrity)
    }

    /// Keeps a lockdown a transaction observed, and the key a verification read for the
    /// commitments computed under it.
    pub(crate) fn observe(&mut self, read: &ChainRead) {
        match (read.integrity, &read.verified) {
            (Integrity::Lockdown(lockdown), _) => {
                self.lockdown.get_or_insert(lockdown);
            }
            (Integrity::Verified, Some((_, key))) => {
                self.commitment_key.get_or_insert_with(|| key.clone());
            }
            (Integrity::Verified, None) => {}
        }
    }

    /// The chain key, for the keyed commitments of `spec/policy/dispatch.md`, once a
    /// verification has read it. None for a store that opened in lockdown.
    pub fn commitment_key(&self) -> Option<&ChainKey> {
        self.commitment_key.as_ref()
    }

    /// Appends a record to the current chain, starting the chain when none exists, in one
    /// `BEGIN IMMEDIATE` transaction. `now_ms` becomes the record's `recorded_at` and, for a new
    /// chain, its `started_at`.
    pub fn append(&mut self, payload: Payload, now_ms: i64) -> Result<ChainRecord, StoreError> {
        self.append_consuming(payload, None, now_ms)
    }

    /// [`Self::append`], consuming a presence challenge in the same transaction when the
    /// decision carried one (`spec/policy/presence.md`). A challenge the store never issued, or
    /// one a record already consumed, refuses the append with
    /// [`StoreError::ChallengeUnavailable`] and writes nothing. The caller checks the
    /// challenge's lifetime and binding before it appends; the store keeps the single-use
    /// accounting.
    pub fn append_consuming(
        &mut self,
        payload: Payload,
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<ChainRecord, StoreError> {
        let mut records = self.append_decision(vec![payload], &[], challenge, now_ms)?;
        records.pop().ok_or_else(|| StoreError::Invalid {
            what: "an append that wrote no record".to_owned(),
        })
    }

    /// Appends the records of one decision, in order, with the local rows the decision changes,
    /// in one `BEGIN IMMEDIATE` transaction (`spec/storage/transactions.md`, append): each
    /// profile write needs a `profile_definition` record among `payloads` naming its name and
    /// revision, and its revision must be one above the profile's current one, a deleted one's
    /// included. Each `profile_deletion` record marks the stored profile it names deleted, and
    /// must name its current revision. Each `client_enrollment` record whose enrollment the
    /// store holds a request for moves that request to `approved`, which must still await the
    /// person and not be past its expiry ([`StoreError::EnrollmentNotPending`] otherwise). An
    /// `output_folder_registration` or the revocation of one must stand on the chain's own
    /// ([`StoreError::OutputFolder`] otherwise). A presence challenge is consumed by the last
    /// record, which is the one the decision's fingerprint covers. The chain is verified first; each
    /// record is signed and walked as it is written, and the keychain head is written before
    /// the commit. Any refusal writes nothing.
    pub fn append_decision(
        &mut self,
        payloads: Vec<Payload>,
        profiles: &[ProfileWrite],
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        self.append_decision_at(payloads, profiles, challenge, now_ms, &mut |_| false)
    }

    /// [`Self::append_decision`], asking `crash` at each point of the `append` transaction and
    /// stopping there with [`StoreError::AppendCrashed`] where it answers true.
    pub fn append_decision_at(
        &mut self,
        payloads: Vec<Payload>,
        profiles: &[ProfileWrite],
        challenge: Option<&str>,
        now_ms: i64,
        crash: &mut dyn FnMut(AppendPoint) -> bool,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        self.append_in(payloads, profiles, Local::None, challenge, now_ms, crash)
    }

    /// A human decision about a schedule: its records appended with the schedule's row changed
    /// in the same transaction (`spec/storage/transactions.md`, append). The row must still have
    /// the state and revision the decision read ([`StoreError::ScheduleChanged`] otherwise).
    pub fn append_schedule_decision(
        &mut self,
        payloads: Vec<Payload>,
        write: &crate::schedules::ScheduleWrite,
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        self.append_in(
            payloads,
            &[],
            Local::Schedules(std::slice::from_ref(write)),
            challenge,
            now_ms,
            &mut |_| false,
        )
    }

    /// An admission that reconnects schedules (`spec/policy/decisions.md`, `decision.admit`):
    /// the records of [`Self::append_decision`], the admission followed by one
    /// `schedule_enablement` per schedule, with each schedule's row changed in the same
    /// transaction. Every row must still have the state and revision the decision read
    /// ([`StoreError::ScheduleChanged`] otherwise), and a refusal appends nothing.
    pub fn append_admission_decision(
        &mut self,
        payloads: Vec<Payload>,
        profiles: &[ProfileWrite],
        schedules: &[crate::schedules::ScheduleWrite],
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        self.append_in(
            payloads,
            profiles,
            Local::Schedules(schedules),
            challenge,
            now_ms,
            &mut |_| false,
        )
    }

    /// [`Self::append_decision`] for a decision that answers a client's request: the request
    /// moves to `decided` in the same transaction, and must still be pending and not past its
    /// expiry ([`StoreError::RequestNotPending`] otherwise, and nothing is written).
    pub fn append_answering(
        &mut self,
        payloads: Vec<Payload>,
        profiles: &[ProfileWrite],
        request_id: Option<&str>,
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        let local = request_id.map_or(Local::None, Local::Answer);
        self.append_in(payloads, profiles, local, challenge, now_ms, &mut |_| false)
    }

    /// A person's retention decision: its `retention_settings` record appended and the presence
    /// challenge consumed, in the same transaction (`spec/storage/transactions.md`, append). The
    /// record is the limits' whole account: [`Store::retention`] reads them from the chain.
    /// A client's request it answers, `request_id`, moves to `decided` in the same transaction.
    pub fn append_retention_decision(
        &mut self,
        settings: &crate::policy::RetentionSettings,
        request_id: Option<&str>,
        challenge: Option<&str>,
        now_ms: i64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        self.append_in(
            vec![Payload::RetentionSettings(settings.clone())],
            &[],
            request_id.map_or(Local::None, Local::Answer),
            challenge,
            now_ms,
            &mut |_| false,
        )
    }

    /// The `append` transaction, with the local row a decision writes beside its records: the
    /// archive (`crate::tombstones`), the schedule's row (`crate::schedules`), the request it
    /// answers (`crate::requests`) or the settings file's lines (`crate::setting_lines`).
    pub(crate) fn append_in(
        &mut self,
        payloads: Vec<Payload>,
        profiles: &[ProfileWrite],
        local: Local<'_>,
        challenge: Option<&str>,
        now_ms: i64,
        crash: &mut dyn FnMut(AppendPoint) -> bool,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let read = read_chain(&tx, &*self.keys, self.lockdown)?;
        let (tip, key) = match (read.integrity, read.verified) {
            (Integrity::Verified, Some(verified)) => verified,
            (Integrity::Lockdown(lockdown), _) => {
                self.lockdown.get_or_insert(lockdown);
                return Err(StoreError::Lockdown(lockdown));
            }
            (Integrity::Verified, None) => {
                return Err(StoreError::Invalid {
                    what: "a verified chain without a key".to_owned(),
                });
            }
        };
        if let Some(challenge) = challenge {
            let consumed: Option<bool> = tx
                .query_row(
                    "SELECT consumed_by_seq IS NOT NULL OR consumed_at IS NOT NULL
                     FROM presence_challenges WHERE challenge = ?1",
                    [challenge],
                    |row| row.get(0),
                )
                .optional()?;
            match consumed {
                Some(false) => {}
                Some(true) => return Err(StoreError::ChallengeUnavailable { used: true }),
                None => return Err(StoreError::ChallengeUnavailable { used: false }),
            }
        }
        let answered = match &local {
            Local::Answer(request_id) => Some(*request_id),
            _ => None,
        };
        crate::output_folders::check_decision(&read.records, &payloads, challenge, answered)?;
        for write in profiles {
            let named = payloads.iter().any(|payload| {
                matches!(payload, Payload::ProfileDefinition(definition)
                    if definition.name == write.name && definition.revision == write.revision)
            });
            if !named {
                return Err(StoreError::Invalid {
                    what: format!(
                        "a write of profile {} with no record naming its revision",
                        write.name
                    ),
                });
            }
            let current: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM profiles WHERE name = ?1",
                    [&write.name],
                    |row| row.get(0),
                )
                .optional()?;
            let expected = match current {
                Some(revision) => read_seq(revision)? + 1,
                None => 1,
            };
            if write.revision != expected {
                return Err(StoreError::ProfileRevisionOutOfOrder {
                    name: write.name.clone(),
                    expected,
                    found: write.revision,
                });
            }
            let revision = seq_param(write.revision)?;
            tx.execute(
                "INSERT INTO profile_revisions (name, revision, definition_json, recorded_at)
                 VALUES (?1, ?2, ?3, ?4)",
                (&write.name, revision, &write.definition_json, now_ms),
            )?;
            tx.execute(
                "INSERT INTO profiles (name, revision, preset, deleted_at)
                 VALUES (?1, ?2, ?3, NULL)
                 ON CONFLICT (name) DO UPDATE SET revision = excluded.revision,
                   preset = excluded.preset, deleted_at = NULL",
                (&write.name, revision, &write.preset),
            )?;
        }
        for payload in &payloads {
            let Payload::ProfileDeletion(deletion) = payload else {
                continue;
            };
            let not_current = || StoreError::ProfileNotCurrent {
                name: deletion.name.clone(),
                revision: deletion.revision,
            };
            if profiles.iter().any(|write| write.name == deletion.name) {
                return Err(not_current());
            }
            let revision = i64::try_from(deletion.revision).map_err(|_| not_current())?;
            let deleted = tx.execute(
                "UPDATE profiles SET deleted_at = ?3
                 WHERE name = ?1 AND revision = ?2 AND deleted_at IS NULL",
                (&deletion.name, revision, now_ms),
            )?;
            if deleted != 1 {
                return Err(not_current());
            }
        }
        // An approved enrollment settles its request in the same transaction. A record for a
        // principal no client asked to become, such as the debug build's built-in one, has no
        // request to settle.
        for payload in &payloads {
            let Payload::ClientEnrollment(enrollment) = payload else {
                continue;
            };
            let requested: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM enrollments WHERE enrollment_id = ?1)",
                [&enrollment.enrollment_id],
                |row| row.get(0),
            )?;
            if !requested {
                continue;
            }
            crate::enrollments::settle_expired(&tx, now_ms)?;
            if !crate::enrollments::decide(
                &tx,
                &enrollment.enrollment_id,
                overcoil_protocol::ops::EnrollmentProgress::Approved,
                now_ms,
            )? {
                return Err(StoreError::EnrollmentNotPending {
                    enrollment_id: enrollment.enrollment_id.clone(),
                });
            }
        }
        // A revoked principal's pending requests are declined in the same transaction.
        for payload in &payloads {
            if let Payload::Revocation(revocation) = payload
                && revocation.subject == crate::policy::RevocationSubject::ClientEnrollment
                && let Some(principal_id) = &revocation.principal_id
            {
                crate::requests::decline_all_of(&tx, principal_id, now_ms)?;
            }
        }
        let mut changes = Vec::new();
        match local {
            Local::None => {}
            Local::Archive(archive) => crate::tombstones::insert_archive(&tx, archive)?,
            Local::Schedules(writes) => {
                for write in writes {
                    changes.extend(crate::schedules::apply_change(&tx, write)?);
                }
            }
            Local::Answer(request_id) => {
                crate::requests::settle_expired(&tx, now_ms)?;
                crate::requests::answer(&tx, request_id, now_ms)?;
            }
            Local::SettingLines(rows) => crate::setting_lines::write_rows(&tx, rows)?,
            Local::SettingsApproval(page_id, count) => {
                crate::setting_lines::approve_page(&tx, page_id, count, now_ms)?;
            }
        }
        let chain_id = match read.chain_id {
            Some(chain_id) => chain_id,
            None => {
                tx.execute(
                    "INSERT INTO policy_chains (started_at) VALUES (?1)",
                    [now_ms],
                )?;
                tx.last_insert_rowid()
            }
        };
        let mut walker = Walker::new(&key, tip);
        let mut appended = Vec::with_capacity(payloads.len());
        for payload in payloads {
            if let Payload::Admission(admission) = &payload {
                let current: Option<u64> = tx
                    .query_row(CURRENT_ADMISSION, [&admission.command_id], |row| {
                        row.get::<_, String>(2)
                    })
                    .optional()?
                    .map(|json| serde_json::from_str::<PolicyRecord>(&json))
                    .transpose()?
                    .and_then(|record| match record.payload {
                        Payload::Admission(previous) => Some(previous.generation),
                        _ => None,
                    });
                let expected = current.map_or(1, |generation| generation + 1);
                if admission.generation != expected {
                    return Err(StoreError::GenerationOutOfOrder {
                        command_id: admission.command_id.clone(),
                        expected,
                        found: admission.generation,
                    });
                }
            }
            let (seq, previous_hash) = match &walker.tip {
                Some(tip) => (tip.seq + 1, tip.hash.clone()),
                None => (1, GENESIS_HASH.to_owned()),
            };
            let mut record = PolicyRecord {
                mac: String::new(),
                payload,
                policy_record: POLICY_RECORD_VERSION,
                previous_hash,
                recorded_at: instant::to_time(now_ms),
                seq,
            };
            record.mac = record_code(&key, &serde_json::to_value(&record)?);
            let value = serde_json::to_value(&record)?;
            // The new record passes the same walk that verifies the chain before it is kept.
            walker.step(&value).map_err(StoreError::Lockdown)?;
            let json =
                String::from_utf8(canonical_json(&value)).map_err(|_| StoreError::Invalid {
                    what: "a record whose canonical bytes are not UTF-8".to_owned(),
                })?;
            tx.execute(
                "INSERT INTO policy_records (chain_id, seq, record_hash, record_json)
                 VALUES (?1, ?2, ?3, ?4)",
                (chain_id, seq_param(seq)?, record_hash(&value), &json),
            )?;
            appended.push(ChainRecord {
                chain_id,
                seq,
                recorded_at: record.recorded_at,
                payload: record.payload,
            });
        }
        let (Some(last), Some(tip)) = (appended.last(), walker.tip.as_ref()) else {
            return Err(StoreError::Invalid {
                what: "a decision with no record".to_owned(),
            });
        };
        // An approval resolves its command's problems, then the decision resolves the refused
        // decisions it makes again, in this commit (`spec/storage/transactions.md`, problems).
        for record in &appended {
            if let Payload::Admission(admission) = &record.payload {
                crate::problems::command_resolved(
                    &tx,
                    &admission.command_id,
                    crate::problems::Resolution::Approved,
                    now_ms,
                )?;
            }
        }
        crate::problems::decided(&tx, self.deciding.as_ref(), now_ms)?;
        if let Some(challenge) = challenge {
            tx.execute(
                "UPDATE presence_challenges SET consumed_by_chain_id = ?1, consumed_by_seq = ?2
                 WHERE challenge = ?3",
                (chain_id, seq_param(last.seq)?, challenge),
            )?;
        }
        if crash(AppendPoint::AfterRecord) {
            return Err(StoreError::AppendCrashed(AppendPoint::AfterRecord));
        }
        let head = serde_json::to_value(tip.head())?;
        self.keys
            .write(KeyItem::Head, &canonical_json(&head))
            .map_err(StoreError::KeyStore)?;
        if crash(AppendPoint::AfterHead) {
            return Err(StoreError::AppendCrashed(AppendPoint::AfterHead));
        }
        tx.commit()?;
        self.run_changes.extend(changes);
        if crash(AppendPoint::AfterCommit) {
            return Err(StoreError::AppendCrashed(AppendPoint::AfterCommit));
        }
        Ok(appended)
    }

    /// Records a presence challenge the runtime issued for one decision fingerprint
    /// (`spec/policy/presence.md`). The value is the runtime's to draw; the store refuses a
    /// value it already holds.
    pub fn issue_challenge(&mut self, row: &ChallengeRow) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO presence_challenges
                 (challenge, decision_fingerprint, issued_at, expires_at, run_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                &row.challenge,
                &row.decision_fingerprint,
                row.issued_at,
                row.expires_at,
                &row.run_id,
            ),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Consumes a presence challenge in a transaction of its own, for a decision whose own
    /// writes can't carry it: one the settings file's `presence.also_ask_for` adds presence to
    /// that appends no record, consumed in the same hold on the store just before its writes, so
    /// its assertion is used once whatever follows. A challenge the store never issued, or one
    /// already consumed, is refused with [`StoreError::ChallengeUnavailable`].
    pub fn consume_challenge(&mut self, challenge: &str, now_ms: i64) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::consume_without_record(&tx, challenge, now_ms)?;
        tx.commit()?;
        Ok(())
    }

    /// Consumes a presence challenge for a decision that appends no record, inside `tx`, the
    /// transaction that commits the decision's rows: `consumed_at` becomes `now_ms`. A challenge
    /// the store never issued, or one already consumed by a record or by such a decision, is
    /// refused with [`StoreError::ChallengeUnavailable`], as an append refuses it.
    pub(crate) fn consume_without_record(
        tx: &rusqlite::Transaction<'_>,
        challenge: &str,
        now_ms: i64,
    ) -> Result<(), StoreError> {
        let consumed: Option<bool> = tx
            .query_row(
                "SELECT consumed_by_seq IS NOT NULL OR consumed_at IS NOT NULL
                 FROM presence_challenges WHERE challenge = ?1",
                [challenge],
                |row| row.get(0),
            )
            .optional()?;
        match consumed {
            Some(false) => {}
            Some(true) => return Err(StoreError::ChallengeUnavailable { used: true }),
            None => return Err(StoreError::ChallengeUnavailable { used: false }),
        }
        tx.execute(
            "UPDATE presence_challenges SET consumed_at = ?2 WHERE challenge = ?1",
            rusqlite::params![challenge, now_ms],
        )?;
        Ok(())
    }

    /// The challenge row for a value, or none when this store never issued it.
    pub fn challenge(&self, challenge: &str) -> Result<Option<ChallengeRow>, StoreError> {
        self.conn
            .query_row(
                "SELECT challenge, decision_fingerprint, issued_at, expires_at,
                        consumed_by_seq IS NOT NULL OR consumed_at IS NOT NULL, run_id
                 FROM presence_challenges WHERE challenge = ?1",
                [challenge],
                |row| {
                    Ok(ChallengeRow {
                        challenge: row.get(0)?,
                        decision_fingerprint: row.get(1)?,
                        issued_at: row.get(2)?,
                        expires_at: row.get(3)?,
                        consumed: row.get(4)?,
                        run_id: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(StoreError::from)
    }

    /// Whether a presence challenge this store issued can still be answered at `now_ms`: neither
    /// consumed nor past its expiry.
    pub fn challenge_open(&self, now_ms: i64) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM presence_challenges
                            WHERE consumed_by_seq IS NULL AND consumed_at IS NULL
                              AND expires_at > ?1)",
            [now_ms],
            |row| row.get(0),
        )?)
    }

    /// The latest `admission` record for a command in the current chain, whose generation is the
    /// command's current one (`spec/policy/admission.md`). None when the command was never
    /// admitted, and none in lockdown, where the chain names nothing.
    pub fn current_admission(&self, command_id: &str) -> Result<Option<ChainRecord>, StoreError> {
        if self.lockdown.is_some() {
            return Ok(None);
        }
        let Some(admission) = self
            .conn
            .query_row(CURRENT_ADMISSION, [command_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .optional()?
            .map(|(chain_id, seq, json)| chain_record(chain_id, seq, &json))
            .transpose()?
        else {
            return Ok(None);
        };
        let mut records = vec![admission];
        let mut statement = self.conn.prepare(CURRENT_MOVES)?;
        let moves = statement
            .query_map([command_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (chain_id, seq, json) in moves {
            records.push(chain_record(chain_id, seq, &json)?);
        }
        crate::schedule_moves::carry_moves(&mut records);
        Ok(records.into_iter().next())
    }

    /// Every record of the current chain, in sequence order, as the store holds them now, for
    /// what the runtime reads outside a transaction that decides. The transactions that decide
    /// verify them; this read does not. In lockdown there are none: a chain that failed
    /// verification grants and names nothing.
    pub fn records(&self) -> Result<Vec<ChainRecord>, StoreError> {
        if self.lockdown.is_some() {
            return Ok(Vec::new());
        }
        let mut records = self.records_as_stored()?;
        crate::schedule_moves::carry_moves(&mut records);
        Ok(records)
    }

    /// Every record of the current chain that parses, in sequence order, whether or not the
    /// chain verifies: what the store shows a person, including in lockdown, when they review
    /// what it holds before recovering (`spec/policy/chain.md`, recovery). Nothing may decide
    /// from these records; a record that does not parse is left out.
    pub fn records_as_stored(&self) -> Result<Vec<ChainRecord>, StoreError> {
        match current_rows(&self.conn)? {
            (Some(chain_id), rows) => Ok(rows
                .iter()
                .filter_map(|(seq, json)| chain_record(chain_id, *seq, json).ok())
                .collect()),
            (None, _) => Ok(Vec::new()),
        }
    }

    /// The record at `seq` of a chain, current or replaced, as the store holds it: what a run's
    /// dispatch record names, read so `run.status` can say what the run rested on after a
    /// recovery replaced that chain. Nothing may decide from it. None when the chain has no
    /// record there, or the record does not parse.
    pub fn record_as_stored(
        &self,
        chain_id: i64,
        seq: u64,
    ) -> Result<Option<ChainRecord>, StoreError> {
        let Ok(seq) = i64::try_from(seq) else {
            return Ok(None);
        };
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT record_json FROM policy_records WHERE chain_id = ?1 AND seq = ?2",
                rusqlite::params![chain_id, seq],
                |row| row.get(0),
            )
            .optional()?;
        Ok(json.and_then(|json| chain_record(chain_id, seq, &json).ok()))
    }

    /// Every record of a chain, current or replaced, later than `seq`, in sequence order, as the
    /// store holds them: what `run.status` reads of the chain a flow's dispatch record names,
    /// after a recovery replaced it too. Nothing may decide from them. A record that does not
    /// parse is left out.
    pub fn records_after_as_stored(
        &self,
        chain_id: i64,
        seq: u64,
    ) -> Result<Vec<ChainRecord>, StoreError> {
        let Ok(seq) = i64::try_from(seq) else {
            return Ok(Vec::new());
        };
        let mut statement = self.conn.prepare(
            "SELECT seq, record_json FROM policy_records WHERE chain_id = ?1 AND seq > ?2
             ORDER BY seq",
        )?;
        let rows: Vec<Row> = statement
            .query_map(rusqlite::params![chain_id, seq], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .iter()
            .filter_map(|(seq, json)| chain_record(chain_id, *seq, json).ok())
            .collect())
    }

    /// The latest `client_enrollment` record naming the principal, as the store holds it: in the
    /// current chain, or, when a recovery left none there, in the latest replaced chain that held
    /// one. A revocation leaves it in place. It names the principal as the person enrolled it,
    /// for what a person reads; nothing may decide from it, since a replaced chain is never
    /// verified again (`spec/protocol/operations.md`, `run.status`).
    pub fn enrollment_as_stored(
        &self,
        principal_id: &str,
    ) -> Result<Option<ClientEnrollment>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.chain_id, r.seq, r.record_json
             FROM policy_records r JOIN policy_chains c ON c.chain_id = r.chain_id
             WHERE r.kind = 'client_enrollment'
               AND json_extract(r.record_json, '$.payload.principal_id') = ?1
             ORDER BY (c.replaced_at IS NULL) DESC, c.chain_id DESC, r.seq DESC",
        )?;
        let rows = statement
            .query_map([principal_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.iter().find_map(|(chain_id, seq, json)| {
            match chain_record(*chain_id, *seq, json).ok()?.payload {
                Payload::ClientEnrollment(enrollment)
                    if enrollment.principal_id == principal_id =>
                {
                    Some(enrollment)
                }
                _ => None,
            }
        }))
    }
}
