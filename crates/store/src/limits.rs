//! The limits the store applies itself, in force on the signed chain: the retention limits
//! (`spec/storage/retention.md`, limits) and how many interrupted runs in a row pause a schedule
//! (`spec/scheduling/schedules.md`), each a safety key of the settings file
//! (`spec/storage/settings-file.md`, safety values).
//!
//! Each key has its value in force at a scope in the latest record that sets it there: a
//! `setting_change` the settings file asked for and the chain recorded, or, for the six
//! `retention.*` keys, a `retention_settings` the person decided in the app, which sets every
//! retention limit of its scope at once, null putting the default or the global value back. A
//! command's value applies to its runs only where it is stricter than the global one, except a
//! looser `setting_change` the person approved for that command, which applies to it alone while
//! the admission generation it names is the command's current one. Nothing here reads the
//! settings file, and in lockdown no limit is known, so [`Store::limits`] refuses.

use std::collections::BTreeMap;

use overcoil_protocol::settings::{SettingValue, catalogue};

use crate::chain::{StoreError, chain_record};
use crate::open::Store;
use crate::policy::{Payload, RetentionSettings, SettingScope};

/// The run payload age limit by default: 30 days.
pub const RUN_MAX_AGE_MS: i64 = 2_592_000_000;
/// The run payload count limit by default.
pub const RUN_MAX_COUNT: u64 = 100_000;
/// The captured output budget by default: 1 GiB.
pub const RUN_MAX_OUTPUT_BYTES: u64 = 1_073_741_824;
/// The artifact expiry by default: 30 days, in milliseconds.
pub const ARTIFACT_MAX_AGE_MS: i64 = 2_592_000_000;
/// The artifact budget by default, in bytes.
pub const ARTIFACT_BUDGET_BYTES: u64 = 1_073_741_824;
/// How many runs of a command in a row that end `interrupted_unknown` pause its schedule, by
/// default.
pub const PAUSE_AFTER_INTERRUPTED: u64 = 3;

const DAY_MS: u64 = 86_400_000;

impl crate::artifacts::ArtifactLimits {
    /// What admission keeps under when no limit is known: the largest budget and expiry the
    /// settings file allows, so nothing a person may have decided to keep is refused or removed.
    pub const KEEPING: Self = Self {
        budget_bytes: 68_719_476_736,
        max_age_ms: 365 * DAY_MS as i64,
        metadata_only: false,
    };
}

/// A limit the settings file names, with the unit the store keeps it in: milliseconds for an
/// age, runs for a count, bytes for a budget, 1 for metadata only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Limit {
    RunMaxAge,
    RunMaxCount,
    RunMaxOutput,
    ArtifactMaxAge,
    ArtifactBudget,
    MetadataOnly,
    PauseAfterInterrupted,
}

impl Limit {
    pub const ALL: [Self; 7] = [
        Self::RunMaxAge,
        Self::RunMaxCount,
        Self::RunMaxOutput,
        Self::ArtifactMaxAge,
        Self::ArtifactBudget,
        Self::MetadataOnly,
        Self::PauseAfterInterrupted,
    ];

    /// The settings catalogue's key.
    pub const fn key(self) -> &'static str {
        match self {
            Self::RunMaxAge => "retention.run_payload_age_days",
            Self::RunMaxCount => "retention.run_payload_count",
            Self::RunMaxOutput => "retention.output_budget",
            Self::ArtifactMaxAge => "retention.artifact_expiry_days",
            Self::ArtifactBudget => "retention.artifact_budget",
            Self::MetadataOnly => "retention.metadata_only",
            Self::PauseAfterInterrupted => "scheduling.pause_after_interrupted",
        }
    }

    fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|limit| limit.key() == key)
    }

    /// The value in force where no record sets one, in the store's unit.
    pub const fn default_value(self) -> u64 {
        match self {
            Self::RunMaxAge => RUN_MAX_AGE_MS as u64,
            Self::RunMaxCount => RUN_MAX_COUNT,
            Self::RunMaxOutput => RUN_MAX_OUTPUT_BYTES,
            Self::ArtifactMaxAge => ARTIFACT_MAX_AGE_MS as u64,
            Self::ArtifactBudget => ARTIFACT_BUDGET_BYTES,
            Self::MetadataOnly => 0,
            Self::PauseAfterInterrupted => PAUSE_AFTER_INTERRUPTED,
        }
    }

    /// Whether `value` keeps more than `reference`: a larger limit, or metadata only off where
    /// it was on.
    pub fn looser(self, value: u64, reference: u64) -> bool {
        match self {
            Self::MetadataOnly => value < reference,
            _ => value > reference,
        }
    }

    /// A `setting_change` value in the store's unit, none for one the key's type refuses.
    fn of_setting(self, value: &serde_json::Value) -> Option<u64> {
        let parsed = catalogue().key(self.key())?.kind.parse(value)?;
        match (self, parsed) {
            (Self::RunMaxAge | Self::ArtifactMaxAge, SettingValue::Integer(days)) => {
                u64::try_from(days).ok()?.checked_mul(DAY_MS)
            }
            (Self::RunMaxCount | Self::PauseAfterInterrupted, SettingValue::Integer(count)) => {
                u64::try_from(count).ok()
            }
            (Self::RunMaxOutput | Self::ArtifactBudget, SettingValue::Size(bytes)) => Some(bytes),
            (Self::MetadataOnly, SettingValue::Bool(flag)) => Some(u64::from(flag)),
            _ => None,
        }
    }

    /// The value as the settings file states it: an age in whole days, rounded up, so a line
    /// compares with it as with the limit itself; a count; a size; a flag.
    pub fn to_setting(self, value: u64) -> SettingValue {
        let integer = |value: u64| SettingValue::Integer(i64::try_from(value).unwrap_or(i64::MAX));
        match self {
            Self::RunMaxAge | Self::ArtifactMaxAge => integer(value.div_ceil(DAY_MS)),
            Self::RunMaxCount | Self::PauseAfterInterrupted => integer(value),
            Self::RunMaxOutput | Self::ArtifactBudget => SettingValue::Size(value),
            Self::MetadataOnly => SettingValue::Bool(value != 0),
        }
    }

    /// What a `retention_settings` says of this limit: a value, or none to put back the default
    /// or the global value. Metadata only is said by a command's record alone.
    fn said_by(self, settings: &RetentionSettings) -> Option<Option<u64>> {
        match self {
            Self::RunMaxAge => Some(settings.run_max_age_ms),
            Self::RunMaxCount => Some(settings.run_max_count),
            Self::RunMaxOutput => Some(settings.run_max_output_bytes),
            Self::ArtifactMaxAge => Some(settings.artifact_max_age_ms),
            Self::ArtifactBudget => settings
                .command_id
                .is_none()
                .then_some(settings.artifact_budget_bytes),
            Self::MetadataOnly => settings
                .command_id
                .is_some()
                .then_some(settings.metadata_only.then_some(1)),
            Self::PauseAfterInterrupted => None,
        }
    }
}

/// A command's own value of one limit in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Own {
    pub value: u64,
    /// A looser value the person approved for this command, which applies to it alone.
    pub loosened: bool,
}

/// The limits in force: the global value of each limit and each command's own values.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Limits {
    /// The global value of each limit a record sets; the others are at their default.
    global: BTreeMap<Limit, u64>,
    /// Each command's own values: stricter than the global one, or a looser one approved for it.
    commands: BTreeMap<String, BTreeMap<Limit, Own>>,
}

/// What one record says of one limit at one scope.
struct Said {
    value: Option<u64>,
    /// For a command's looser value the person approved, the admission generation it holds for.
    generation: Option<Option<u64>>,
}

impl Limits {
    /// The global value of `limit` in force.
    pub fn global(&self, limit: Limit) -> u64 {
        self.global
            .get(&limit)
            .copied()
            .unwrap_or(limit.default_value())
    }

    /// `command_id`'s own value of `limit`, none where the global one applies.
    pub fn own(&self, command_id: &str, limit: Limit) -> Option<Own> {
        self.commands.get(command_id)?.get(&limit).copied()
    }

    /// The value of `limit` a run of `command_id` is held to.
    pub fn for_command(&self, command_id: &str, limit: Limit) -> u64 {
        self.own(command_id, limit)
            .map_or(self.global(limit), |own| own.value)
    }

    /// The commands with an own value in force, in ID order.
    pub fn commands(&self) -> impl Iterator<Item = &str> {
        self.commands.keys().map(String::as_str)
    }

    /// Every value a record set, by key and scope (none for the global scope), as the settings
    /// file states it.
    pub fn recorded(&self) -> Vec<(&'static str, Option<String>, SettingValue)> {
        let global = self
            .global
            .iter()
            .map(|(limit, value)| (limit.key(), None, limit.to_setting(*value)));
        let commands = self.commands.iter().flat_map(|(command_id, own)| {
            own.iter().map(|(limit, own)| {
                (
                    limit.key(),
                    Some(command_id.clone()),
                    limit.to_setting(own.value),
                )
            })
        });
        global.chain(commands).collect()
    }

    /// The run payload limits of the global scope.
    pub fn run_limits(&self) -> crate::retention::RunLimits {
        crate::retention::RunLimits {
            max_age_ms: signed(self.global(Limit::RunMaxAge)),
            max_count: self.global(Limit::RunMaxCount),
            max_output_bytes: self.global(Limit::RunMaxOutput),
        }
    }

    /// Each command's own run payload limits, by command ID.
    pub fn command_limits(&self) -> BTreeMap<String, crate::retention::CommandLimits> {
        self.commands
            .iter()
            .map(|(command_id, own)| {
                let value = |limit: Limit| own.get(&limit).map(|own| own.value);
                let loosened = |limit: Limit| own.get(&limit).is_some_and(|own| own.loosened);
                (
                    command_id.clone(),
                    crate::retention::CommandLimits {
                        max_age_ms: value(Limit::RunMaxAge).map(signed),
                        max_count: value(Limit::RunMaxCount),
                        max_output_bytes: value(Limit::RunMaxOutput),
                        loosened: crate::retention::Loosened {
                            max_age_ms: loosened(Limit::RunMaxAge),
                            max_count: loosened(Limit::RunMaxCount),
                            max_output_bytes: loosened(Limit::RunMaxOutput),
                        },
                    },
                )
            })
            .collect()
    }

    /// The limits admission applies to a run of `command_id`.
    pub fn artifact_limits(&self, command_id: &str) -> crate::artifacts::ArtifactLimits {
        crate::artifacts::ArtifactLimits {
            budget_bytes: self.global(Limit::ArtifactBudget),
            max_age_ms: signed(self.for_command(command_id, Limit::ArtifactMaxAge)),
            metadata_only: self.for_command(command_id, Limit::MetadataOnly) != 0,
        }
    }

    /// The global scope as `retention.show` reports it: every limit in force.
    pub fn global_choice(&self) -> RetentionSettings {
        RetentionSettings {
            artifact_budget_bytes: Some(self.global(Limit::ArtifactBudget)),
            artifact_max_age_ms: Some(self.global(Limit::ArtifactMaxAge)),
            command_id: None,
            metadata_only: false,
            run_max_age_ms: Some(self.global(Limit::RunMaxAge)),
            run_max_count: Some(self.global(Limit::RunMaxCount)),
            run_max_output_bytes: Some(self.global(Limit::RunMaxOutput)),
        }
    }

    /// One command's scope as `retention.show` reports it: its own values, each none where the
    /// global one applies, and whether its runs keep metadata only.
    pub fn command_choice(&self, command_id: &str) -> RetentionSettings {
        let own = |limit: Limit| self.own(command_id, limit).map(|own| own.value);
        RetentionSettings {
            artifact_budget_bytes: None,
            artifact_max_age_ms: own(Limit::ArtifactMaxAge),
            command_id: Some(command_id.to_owned()),
            metadata_only: self.for_command(command_id, Limit::MetadataOnly) != 0,
            run_max_age_ms: own(Limit::RunMaxAge),
            run_max_count: own(Limit::RunMaxCount),
            run_max_output_bytes: own(Limit::RunMaxOutput),
        }
    }
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// The records of the current chain that can set a limit, in sequence order.
const LIMIT_RECORDS: &str = "SELECT r.chain_id, r.seq, r.record_json
     FROM policy_records r JOIN policy_chains c ON c.chain_id = r.chain_id
     WHERE c.replaced_at IS NULL
       AND (r.kind = 'retention_settings'
            OR (r.kind = 'setting_change'
                AND (json_extract(r.record_json, '$.payload.key') LIKE 'retention.%'
                     OR json_extract(r.record_json, '$.payload.key')
                        = 'scheduling.pause_after_interrupted')))
     ORDER BY r.seq";

impl Store {
    /// The limits in force, from the chain's records. Refused in lockdown, where no record can
    /// be trusted to say what the person decided.
    pub fn limits(&self) -> Result<Limits, StoreError> {
        if let Some(lockdown) = self.lockdown {
            return Err(StoreError::Lockdown(lockdown));
        }
        let mut statement = self.conn.prepare(LIMIT_RECORDS)?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<Vec<(i64, i64, String)>, _>>()?;
        let mut history: BTreeMap<(Limit, Option<String>), Vec<Said>> = BTreeMap::new();
        for (chain_id, seq, json) in rows {
            match chain_record(chain_id, seq, &json)?.payload {
                Payload::RetentionSettings(settings) => {
                    for limit in Limit::ALL {
                        if let Some(value) = limit.said_by(&settings) {
                            history
                                .entry((limit, settings.command_id.clone()))
                                .or_default()
                                .push(Said {
                                    value,
                                    generation: None,
                                });
                        }
                    }
                }
                Payload::SettingChange(change) => {
                    let Some(limit) = Limit::of(&change.key) else {
                        continue;
                    };
                    let command = match change.scope {
                        SettingScope::Global => None,
                        SettingScope::Command { name } => Some(name),
                        // No key here takes another scope.
                        _ => continue,
                    };
                    let Some(value) = limit.of_setting(&change.value) else {
                        continue;
                    };
                    history.entry((limit, command)).or_default().push(Said {
                        value: Some(value),
                        generation: change.generation,
                    });
                }
                _ => {}
            }
        }
        let mut generations: BTreeMap<String, Option<u64>> = BTreeMap::new();
        let mut decided: Vec<((Limit, Option<String>), u64, bool)> = Vec::new();
        for ((limit, command), said) in history {
            for entry in said.iter().rev() {
                if let (Some(command_id), Some(bound)) = (&command, entry.generation) {
                    let current = match generations.get(command_id) {
                        Some(current) => *current,
                        None => {
                            let current =
                                self.current_admission(command_id)?
                                    .and_then(|record| match record.payload {
                                        Payload::Admission(admission) => Some(admission.generation),
                                        _ => None,
                                    });
                            generations.insert(command_id.clone(), current);
                            current
                        }
                    };
                    if current != bound {
                        continue;
                    }
                }
                if let Some(value) = entry.value {
                    decided.push(((limit, command.clone()), value, entry.generation.is_some()));
                }
                break;
            }
        }
        let mut limits = Limits::default();
        for ((limit, command), value, _) in &decided {
            if command.is_none() {
                limits.global.insert(*limit, *value);
            }
        }
        for ((limit, command), value, bound) in decided {
            let Some(command_id) = command else {
                continue;
            };
            let global = limits.global(limit);
            let looser = limit.looser(value, global);
            // A command's value that isn't an approved loosening only tightens.
            if looser && !bound {
                continue;
            }
            limits.commands.entry(command_id).or_default().insert(
                limit,
                Own {
                    value,
                    loosened: looser,
                },
            );
        }
        Ok(limits)
    }
}
