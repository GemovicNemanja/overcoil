//! Recovery from integrity lockdown (`spec/policy/chain.md`, recovery): the person's decision
//! closes the current chain as evidence and starts a new one whose record 1 is the
//! `integrity_recovery` payload, in the recovery form of the `append` transaction of
//! `spec/storage/transactions.md`.
//!
//! A `retrust` keeps the key when the keychain holds one that reads, and signs every record of
//! the replaced chain that passes the schema into the new chain after record 1, except the
//! approvals (admissions, run policies and schedule enablements), so every command is reviewed
//! again, and the output folder registrations with their revocations. A `reset` draws a new key and carries nothing: after record 1 comes a
//! `profile_deletion` for every profile the store holds, so no revision of a name is reused.
//! Either way the key, when new, and then the head are written before the commit, and the
//! lockdown ends only when the commit returns. The `recovery` points of
//! `spec/storage/crash-points.json` are asked on the way.

use rusqlite::{OptionalExtension, TransactionBehavior};
use serde_json::Value;

use overcoil_format::canonical_json;

use crate::chain::{
    ChainRecord, GENESIS_HASH, KeyState, StoreError, Walker, current_rows, read_key, read_seq,
    record_code, record_hash, seq_param,
};
use crate::crypto::sha256_hex;
use crate::instant;
use crate::keys::{ChainKey, KeyItem};
use crate::open::Store;
use crate::platform;
use crate::policy::{
    IntegrityRecovery, POLICY_RECORD_VERSION, Payload, PolicyRecord, ProfileDeletion,
    RecoveryResolution, RevocationSubject,
};

/// The crash points of the recovery transaction, in `spec/storage/crash-points.json`'s words and
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryPoint {
    /// The new chain's rows are written and the key the resolution uses is in the keychain; the
    /// head is untouched and the store has not committed.
    AfterKey,
    /// The keychain head names the new chain's last record, and the store has not committed.
    AfterHead,
    /// The commit returned.
    AfterCommit,
}

impl RecoveryPoint {
    pub const ALL: [Self; 3] = [Self::AfterKey, Self::AfterHead, Self::AfterCommit];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AfterKey => "recovery.after_key",
            Self::AfterHead => "recovery.after_head",
            Self::AfterCommit => "recovery.after_commit",
        }
    }
}

/// Whether a record of the replaced chain is one no recovery carries: an approval, so every
/// command is reviewed again, a capability granted apart, so the person grants it again, or an
/// output folder's registration or its revocation, so the person registers the folder again
/// (`spec/policy/chain.md`, recovery).
fn is_left_out(payload: &Payload) -> bool {
    if let Payload::Revocation(revocation) = payload {
        return revocation.subject == RevocationSubject::OutputFolderRegistration;
    }
    matches!(
        payload,
        Payload::Admission(_)
            | Payload::RunPolicy(_)
            | Payload::ScheduleEnablement(_)
            | Payload::FileMove(_)
            | Payload::CapabilityGrant(_)
            | Payload::OutputFolderRegistration(_)
    )
}

/// What a recovery wrote: every record of the new chain, record 1 first, and how many of them
/// the replaced chain carried.
#[derive(Debug, Clone, PartialEq)]
pub struct Recovered {
    pub records: Vec<ChainRecord>,
    pub carried: u64,
}

/// A stored record of the chain the current one replaced, read on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplacedRecord {
    /// The record's stored text, whatever it holds.
    pub json: String,
    /// The record, when it passes the schema and its code verifies under the chain key in force
    /// ([`crate::chain::verifies_alone`]); none otherwise.
    pub verified: Option<ChainRecord>,
}

/// The chain the current one replaced, read for the one use `spec/policy/chain.md` allows after
/// a recovery: offering unchanged commands for re-approval. Nothing here authorizes anything.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplacedChain {
    /// The resolution of the recovery that started the current chain.
    pub resolution: RecoveryResolution,
    /// Every stored record of the replaced chain, in the order of its stored sequence numbers.
    pub records: Vec<ReplacedRecord>,
}

/// The replaced chain's head: the sequence number and record hash of its last stored record,
/// computed from the stored value, or 0 and 64 zero digits when it holds none.
fn replaced_head(rows: &[(i64, String)]) -> Result<(u64, String), StoreError> {
    let Some((seq, json)) = rows.last() else {
        return Ok((0, GENESIS_HASH.to_owned()));
    };
    let hash = match serde_json::from_str::<Value>(json) {
        Ok(value) => record_hash(&value),
        Err(_) => sha256_hex(json.as_bytes()),
    };
    Ok((read_seq(*seq)?, hash))
}

impl Store {
    /// The chain the current one replaced, when the current chain began with a recovery: each
    /// of its stored records with whether it verifies on its own under the chain key in force
    /// (`spec/policy/chain.md`, unchanged commands after a re-trust). Its order and links are
    /// not verified again. None in lockdown, where the current chain names nothing, and when the
    /// current chain's record 1 is not an `integrity_recovery`. Under a key the recovery drew,
    /// no record of the replaced chain verifies.
    pub fn replaced_chain(&self) -> Result<Option<ReplacedChain>, StoreError> {
        if self.lockdown.is_some() {
            return Ok(None);
        }
        let (Some(current), rows) = current_rows(&self.conn)? else {
            return Ok(None);
        };
        let resolution = rows.first().and_then(|(seq, json)| {
            let record = serde_json::from_str::<PolicyRecord>(json).ok()?;
            match record.payload {
                Payload::IntegrityRecovery(recovery) if *seq == 1 && record.seq == 1 => {
                    Some(recovery.resolution)
                }
                _ => None,
            }
        });
        let Some(resolution) = resolution else {
            return Ok(None);
        };
        let replaced: Option<i64> = self
            .conn
            .query_row(
                "SELECT chain_id FROM policy_chains
                 WHERE chain_id < ?1 AND replaced_at IS NOT NULL
                 ORDER BY chain_id DESC LIMIT 1",
                [current],
                |row| row.get(0),
            )
            .optional()?;
        let Some(replaced) = replaced else {
            return Ok(Some(ReplacedChain {
                resolution,
                records: Vec::new(),
            }));
        };
        let mut statement = self
            .conn
            .prepare("SELECT record_json FROM policy_records WHERE chain_id = ?1 ORDER BY seq")?;
        let stored: Vec<String> = statement
            .query_map([replaced], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let key = self.commitment_key.as_ref();
        let mut records: Vec<ReplacedRecord> = stored
            .into_iter()
            .map(|json| {
                let verified = key
                    .zip(serde_json::from_str::<Value>(&json).ok())
                    .and_then(|(key, value)| crate::chain::verifies_alone(&value, key))
                    .map(|record| ChainRecord {
                        chain_id: replaced,
                        seq: record.seq,
                        recorded_at: record.recorded_at,
                        payload: record.payload,
                    });
                ReplacedRecord { json, verified }
            })
            .collect();
        // A `file_move` that counts carries over the admission it moved, as in the current chain.
        let mut verified: Vec<ChainRecord> = records
            .iter()
            .filter_map(|record| record.verified.clone())
            .collect();
        crate::schedule_moves::carry_moves(&mut verified);
        let mut carried = verified.into_iter();
        for record in records
            .iter_mut()
            .filter(|record| record.verified.is_some())
        {
            record.verified = carried.next();
        }
        Ok(Some(ReplacedChain {
            resolution,
            records,
        }))
    }

    /// The `integrity_recovery` payload a recovery with `resolution` appends now: the cause of
    /// the lockdown the store observed and the current chain's head. It is what a presence
    /// challenge for the recovery fingerprints. [`StoreError::NotInLockdown`] when the store has
    /// observed none.
    pub fn recovery_payload(
        &self,
        resolution: RecoveryResolution,
    ) -> Result<IntegrityRecovery, StoreError> {
        let lockdown = self.lockdown.ok_or(StoreError::NotInLockdown)?;
        let (_, rows) = current_rows(&self.conn)?;
        let (replaced_seq, replaced_head) = replaced_head(&rows)?;
        Ok(IntegrityRecovery {
            cause: lockdown.cause,
            replaced_head,
            replaced_seq,
            resolution,
        })
    }

    /// Recovers from lockdown in one `BEGIN IMMEDIATE` transaction: the current chain closed
    /// with the cause, a new chain started with the recovery payload as record 1, which consumes
    /// the presence challenge, then the records the resolution carries; the key, when new, and
    /// the head written before the commit. Any refusal or failure writes nothing and leaves the
    /// lockdown in place. Afterwards the store verifies under the new chain and names its records.
    pub fn recover_chain(
        &mut self,
        resolution: RecoveryResolution,
        challenge: &str,
        now_ms: i64,
    ) -> Result<Recovered, StoreError> {
        self.recover_chain_at(resolution, challenge, now_ms, &mut |_| false)
    }

    /// [`Self::recover_chain`], asking `crash` at each point of the recovery transaction and
    /// stopping there with [`StoreError::RecoveryCrashed`] where it answers true, as a killed
    /// process would: nothing after the point runs, and an uncommitted transaction rolls back.
    pub fn recover_chain_at(
        &mut self,
        resolution: RecoveryResolution,
        challenge: &str,
        now_ms: i64,
        crash: &mut dyn FnMut(RecoveryPoint) -> bool,
    ) -> Result<Recovered, StoreError> {
        let lockdown = self.lockdown.ok_or(StoreError::NotInLockdown)?;
        let payload = self.recovery_payload(resolution)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
        let (key, new_key) = match (resolution, read_key(&*self.keys)) {
            (RecoveryResolution::Retrust, KeyState::Present(key)) => (key, false),
            _ => {
                let bytes = platform::random_key().map_err(|source| StoreError::Invalid {
                    what: format!("no random source for a new key: {source}"),
                })?;
                (ChainKey::from_bytes(bytes), true)
            }
        };
        let (chain_id, rows) = current_rows(&tx)?;
        if let Some(chain_id) = chain_id {
            tx.execute(
                "UPDATE policy_chains SET replaced_at = ?2, replaced_cause = ?3 WHERE chain_id = ?1",
                (chain_id, now_ms, lockdown.cause.as_str()),
            )?;
        }
        tx.execute(
            "INSERT INTO policy_chains (started_at) VALUES (?1)",
            [now_ms],
        )?;
        let new_chain = tx.last_insert_rowid();
        let now = instant::to_time(now_ms);
        let mut entries: Vec<(Payload, String)> =
            vec![(Payload::IntegrityRecovery(payload), now.clone())];
        match resolution {
            RecoveryResolution::Retrust => {
                for (_, json) in &rows {
                    let Ok(record) = serde_json::from_str::<PolicyRecord>(json) else {
                        continue;
                    };
                    if record.policy_record != POLICY_RECORD_VERSION
                        || is_left_out(&record.payload)
                        || matches!(record.payload, Payload::IntegrityRecovery(_))
                    {
                        continue;
                    }
                    entries.push((record.payload, record.recorded_at));
                }
            }
            RecoveryResolution::Reset => {
                let profiles: Vec<(String, i64)> = {
                    let mut statement =
                        tx.prepare("SELECT name, revision FROM profiles ORDER BY name")?;
                    statement
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<_, _>>()?
                };
                for (name, revision) in profiles {
                    let revision = read_seq(revision)?;
                    entries.push((
                        Payload::ProfileDeletion(ProfileDeletion { name, revision }),
                        now.clone(),
                    ));
                }
                tx.execute(
                    "UPDATE profiles SET deleted_at = ?1 WHERE deleted_at IS NULL",
                    [now_ms],
                )?;
                // Every safety value starts from its default on the new chain, so the next read
                // of the settings file judges each line as new (`spec/storage/transactions.md`,
                // setting lines).
                crate::setting_lines::forget_all(&tx)?;
            }
        }
        let carried = match resolution {
            RecoveryResolution::Retrust => (entries.len() - 1) as u64,
            RecoveryResolution::Reset => 0,
        };
        let mut walker = Walker::new(&key, None);
        let mut records = Vec::with_capacity(entries.len());
        for (payload, recorded_at) in entries {
            let (seq, previous_hash) = match &walker.tip {
                Some(tip) => (tip.seq + 1, tip.hash.clone()),
                None => (1, GENESIS_HASH.to_owned()),
            };
            let mut record = PolicyRecord {
                mac: String::new(),
                payload,
                policy_record: POLICY_RECORD_VERSION,
                previous_hash,
                recorded_at,
                seq,
            };
            record.mac = record_code(&key, &serde_json::to_value(&record)?);
            let value = serde_json::to_value(&record)?;
            walker.step(&value).map_err(StoreError::Lockdown)?;
            let json =
                String::from_utf8(canonical_json(&value)).map_err(|_| StoreError::Invalid {
                    what: "a record whose canonical bytes are not UTF-8".to_owned(),
                })?;
            tx.execute(
                "INSERT INTO policy_records (chain_id, seq, record_hash, record_json)
                 VALUES (?1, ?2, ?3, ?4)",
                (new_chain, seq_param(seq)?, record_hash(&value), &json),
            )?;
            records.push(ChainRecord {
                chain_id: new_chain,
                seq,
                recorded_at: record.recorded_at,
                payload: record.payload,
            });
        }
        tx.execute(
            "UPDATE presence_challenges SET consumed_by_chain_id = ?1, consumed_by_seq = 1
             WHERE challenge = ?2",
            (new_chain, challenge),
        )?;
        let Some(tip) = walker.tip.as_ref() else {
            return Err(StoreError::Invalid {
                what: "a recovery with no record".to_owned(),
            });
        };
        if new_key {
            self.keys
                .write(KeyItem::Key, key.as_bytes())
                .map_err(StoreError::KeyStore)?;
        }
        if crash(RecoveryPoint::AfterKey) {
            return Err(StoreError::RecoveryCrashed(RecoveryPoint::AfterKey));
        }
        let head = serde_json::to_value(tip.head())?;
        self.keys
            .write(KeyItem::Head, &canonical_json(&head))
            .map_err(StoreError::KeyStore)?;
        if crash(RecoveryPoint::AfterHead) {
            return Err(StoreError::RecoveryCrashed(RecoveryPoint::AfterHead));
        }
        tx.commit()?;
        self.lockdown = None;
        self.commitment_key = Some(key);
        if crash(RecoveryPoint::AfterCommit) {
            return Err(StoreError::RecoveryCrashed(RecoveryPoint::AfterCommit));
        }
        Ok(Recovered { records, carried })
    }
}
