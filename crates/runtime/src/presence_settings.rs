//! What the settings file's safety values in force ask of human presence and of the per-run
//! confirmation (`spec/policy/presence.md`, what the settings file changes;
//! `spec/storage/settings-file.md`, safety values).
//!
//! Every value here is the signed chain's, read in the hold on the store that decides, never the
//! file's: [`InForce::read`] takes each `setting_change` in force, and a key the chain records
//! nothing for takes the catalogue's default, which reproduces what the runtime asked before the
//! file could change it. A chain the store can't read refuses the decision that asked, so a gate
//! never falls back to a looser value.

use overcoil_protocol::presence::{PresenceDecision, PresenceMethod, PresenceSettings};
use overcoil_protocol::settings::SettingValue;
use overcoil_store::chain::StoreError;
use overcoil_store::open::Store;

use crate::presence::CHALLENGE_LIFETIME_MS;
use crate::settings_file::resolve::{Context, Known, Read, Recorded};
use crate::settings_file::safety::recorded_checked;

/// The keys this module reads beside each decision's own `presence.<name>`.
pub mod keys {
    pub const ALSO_ASK_FOR: &str = "presence.also_ask_for";
    pub const ALLOW_PASSWORD: &str = "presence.allow_password";
    pub const CHALLENGE_SECONDS: &str = "presence.challenge_seconds";
    pub const CONFIRMATION_LIFETIME: &str = "confirmations.lifetime_seconds";
    pub const DROP_ON_SCREEN_LOCK: &str = "confirmations.drop_on_screen_lock";
}

/// The confirmation's lifetime while nothing gives one: the catalogue's default.
const CONFIRMATION_LIFETIME_MS: i64 = crate::ops::CONFIRMATION_LIFETIME_MS;

/// The safety values in force that decide presence and confirmations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InForce {
    read: Read,
}

impl InForce {
    /// The values the chain holds in force now. A chain in lockdown holds none, so every key is
    /// at its default; every decision but recovery is refused then anyway.
    pub fn read(store: &Store) -> Result<Self, StoreError> {
        Ok(Self::of(recorded_checked(store)?))
    }

    /// The values `records`, a chain a transaction verified, holds in force, read as every gate
    /// reads a safety value (`safety::recorded_in`, `safety::in_force`).
    pub fn of_records(records: &[overcoil_store::chain::ChainRecord]) -> Self {
        Self::of(crate::settings_file::safety::recorded_in(records, None))
    }

    /// The values `recorded` holds, each key it lacks at its default.
    pub fn of(recorded: Recorded) -> Self {
        Self {
            read: Read::empty(&Known {
                safety: recorded,
                ..Known::default()
            }),
        }
    }

    /// A key's top-level value in force, combined as `safety::in_force` combines it.
    fn global(&self, key: &str) -> Option<SettingValue> {
        self.read.value(key, &Context::default())
    }

    /// Whether `decision` takes presence now: one of the eight a `presence` key names unless its
    /// value in force is false, one `presence.also_ask_for` may add when the list in force names
    /// it. A value that can't be read asks.
    pub fn asks(&self, decision: PresenceDecision) -> bool {
        match decision.key() {
            Some(key) => self
                .global(&key)
                .and_then(|value| value.as_bool())
                .unwrap_or(true),
            None => match self.global(keys::ALSO_ASK_FOR) {
                Some(SettingValue::List(names)) => {
                    names.iter().any(|name| name == decision.as_str())
                }
                _ => false,
            },
        }
    }

    /// Whether the account password may stand in for Touch ID; a value that can't be read
    /// doesn't allow it.
    pub fn allows_password(&self) -> bool {
        self.global(keys::ALLOW_PASSWORD)
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
    }

    /// Whether an assertion made with `method` counts.
    pub fn accepts(&self, method: PresenceMethod) -> bool {
        method == PresenceMethod::Biometry || self.allows_password()
    }

    /// How long a challenge lives after it is issued, in milliseconds:
    /// `presence.challenge_seconds` in force.
    pub fn challenge_lifetime_ms(&self) -> i64 {
        self.global(keys::CHALLENGE_SECONDS)
            .and_then(|value| value.as_integer())
            .map_or(CHALLENGE_LIFETIME_MS, |seconds| {
                seconds.saturating_mul(1000)
            })
    }

    /// How long a confirmation of a run in `context` waits for the person, in milliseconds:
    /// `confirmations.lifetime_seconds`, the strictest of the global value and each scope that
    /// applies, a command's approved longer value applying to that command alone.
    pub fn confirmation_lifetime_ms(&self, context: &Context) -> i64 {
        self.read
            .value(keys::CONFIRMATION_LIFETIME, context)
            .and_then(|value| value.as_integer())
            .map_or(CONFIRMATION_LIFETIME_MS, |seconds| {
                seconds.saturating_mul(1000)
            })
    }

    /// [`Self::confirmation_lifetime_ms`] for a run of `command_id` asked for by the client named
    /// `client`, in the folder the catalogue serves the command from.
    pub(crate) fn lifetime_of(
        &self,
        shared: &crate::server::Shared,
        command_id: &str,
        client: Option<&str>,
    ) -> i64 {
        let catalogue = shared.catalogue();
        let folder = catalogue
            .by_id(command_id)
            .first()
            .map(|entry| entry.root.name.clone());
        self.confirmation_lifetime_ms(&Context {
            command: Some(command_id),
            folder: folder.as_deref(),
            client,
            schedule: None,
        })
    }

    /// Whether locking the screen drops every run waiting for its confirmation.
    pub fn drops_on_screen_lock(&self) -> bool {
        self.global(keys::DROP_ON_SCREEN_LOCK)
            .and_then(|value| value.as_bool())
            .unwrap_or(true)
    }

    /// `runtime.status`'s `settings.presence`.
    pub fn settings(&self) -> PresenceSettings {
        PresenceSettings {
            asks_for: PresenceDecision::ALL
                .iter()
                .copied()
                .filter(|decision| self.asks(*decision))
                .collect(),
            allow_password: self.allows_password(),
        }
    }
}

/// Whether `decision` takes presence, read from the chain in this hold on the store. A chain the
/// store can't read refuses the decision.
pub(crate) fn asked(
    store: &Store,
    decision: PresenceDecision,
) -> Result<bool, Box<overcoil_protocol::envelope::ProtocolError>> {
    Ok(InForce::read(store)
        .map_err(crate::decisions::store_error)?
        .asks(decision))
}

/// Whether granting `capability` apart takes presence: `runs.observe_scheduled` as
/// `presence.observe_scheduled` in force says, and every other capability always.
pub(crate) fn grant_asked(
    store: &Store,
    capability: overcoil_protocol::ops::Capability,
) -> Result<bool, Box<overcoil_protocol::envelope::ProtocolError>> {
    match capability {
        overcoil_protocol::ops::Capability::RunsObserveScheduled => {
            asked(store, PresenceDecision::ObserveScheduled)
        }
        _ => Ok(true),
    }
}

/// The presence check of a decision only `presence.also_ask_for` asks presence for: required
/// while the list in force names `decision`, and an assertion carried anyway checked by the same
/// rules. Answers the challenge the decision's commit consumes.
pub(crate) fn checked_when_asked(
    shared: &crate::server::Shared,
    store: &Store,
    decision: PresenceDecision,
    assertion: Option<&overcoil_protocol::presence::PresenceAssertion>,
    fingerprint: &str,
    now: i64,
) -> Result<Option<String>, Box<overcoil_protocol::envelope::ProtocolError>> {
    let required = asked(store, decision)?;
    crate::decisions::checked_presence(shared, store, required, assertion, fingerprint, now)
}

/// [`checked_when_asked`] for a decision that appends no record of its own, run in a hold on the
/// store of its own just before the decision writes: the challenge is consumed there, so an
/// assertion is used once whatever the decision then finds.
pub(crate) async fn consume_when_asked(
    shared: &std::sync::Arc<crate::server::Shared>,
    decision: PresenceDecision,
    assertion: Option<overcoil_protocol::presence::PresenceAssertion>,
    fingerprint: String,
) -> Result<(), Box<overcoil_protocol::envelope::ProtocolError>> {
    let owner = std::sync::Arc::clone(shared);
    let now = shared.now_ms();
    shared
        .with_store(move |store| {
            let challenge = checked_when_asked(
                &owner,
                store,
                decision,
                assertion.as_ref(),
                &fingerprint,
                now,
            )?;
            if let Some(challenge) = challenge {
                store
                    .consume_challenge(&challenge, now)
                    .map_err(crate::decisions::store_error)?;
            }
            Ok(())
        })
        .await
        .map_err(crate::decisions::internal)?
}

/// How long a new confirmation of a run of `command_id` that `principal_id` asked for waits, in
/// milliseconds: `confirmations.lifetime_seconds` in force for the command, the folder it is in
/// and the client by the name its enrollment gave it. A chain the store can't read gives the
/// shortest the catalogue allows, so a confirmation never waits longer than one was approved to.
pub(crate) fn lifetime_for(
    shared: &crate::server::Shared,
    store: &Store,
    command_id: &str,
    principal_id: Option<&str>,
) -> i64 {
    let read = (|| {
        let in_force = InForce::read(store)?;
        let records = store.records()?;
        Ok::<_, StoreError>((in_force, records))
    })();
    let Ok((in_force, records)) = read else {
        return SHORTEST_CONFIRMATION_MS;
    };
    let client = principal_id
        .and_then(|id| crate::chain::ChainView::new(&records).enrollment(id))
        .map(|enrollment| enrollment.payload.name);
    in_force.lifetime_of(shared, command_id, client.as_deref())
}

/// [`lifetime_for`] in a hold on the store of its own, for a request that reports the
/// confirmation's expiry after the hold that records it.
pub(crate) async fn lifetime_read(
    shared: &std::sync::Arc<crate::server::Shared>,
    command_id: String,
    principal_id: Option<String>,
) -> i64 {
    let owner = std::sync::Arc::clone(shared);
    shared
        .with_store(move |store| lifetime_for(&owner, store, &command_id, principal_id.as_deref()))
        .await
        .unwrap_or(SHORTEST_CONFIRMATION_MS)
}

/// The shortest confirmation the catalogue allows, `confirmations.lifetime_seconds`' minimum.
const SHORTEST_CONFIRMATION_MS: i64 = 60_000;

/// When a challenge issued at `now` expires: `presence.challenge_seconds` in force after it.
pub(crate) fn challenge_expiry(
    store: &Store,
    now: i64,
) -> Result<i64, Box<overcoil_protocol::envelope::ProtocolError>> {
    Ok(now.saturating_add(
        InForce::read(store)
            .map_err(crate::decisions::store_error)?
            .challenge_lifetime_ms(),
    ))
}

/// Whether the screen is locked now, which `confirmations.drop_on_screen_lock` reads.
pub trait ScreenLock: Send + Sync {
    fn locked(&self) -> bool;
}

/// A screen that is never locked: for a platform with none to report, and for the tests that
/// don't lock one.
#[derive(Debug, Clone, Copy, Default)]
pub struct NeverLocked;

impl ScreenLock for NeverLocked {
    fn locked(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_file::resolve::Target;
    use overcoil_protocol::settings::catalogue;

    fn recorded(entries: &[(&str, Target, SettingValue)]) -> InForce {
        InForce::of(
            entries
                .iter()
                .map(|(key, target, value)| ((key.to_string(), target.clone()), value.clone()))
                .collect(),
        )
    }

    /// With nothing recorded every value is the catalogue's default, which is what the runtime
    /// asked before the file could change it.
    #[test]
    fn the_defaults_ask_what_the_runtime_always_asked() {
        let defaults = InForce::of(Recorded::new());
        for decision in PresenceDecision::ALL.iter().copied() {
            assert_eq!(
                defaults.asks(decision),
                decision.by_default(),
                "{}",
                decision.as_str()
            );
        }
        assert!(defaults.allows_password());
        assert!(defaults.accepts(PresenceMethod::Password));
        assert_eq!(defaults.challenge_lifetime_ms(), CHALLENGE_LIFETIME_MS);
        assert_eq!(
            defaults.confirmation_lifetime_ms(&Context::default()),
            CONFIRMATION_LIFETIME_MS
        );
        assert!(!defaults.drops_on_screen_lock());
        assert_eq!(defaults.settings(), PresenceSettings::default());
        // Each key's default is the catalogue's, so the constants above are its values too.
        let default = |key: &str| catalogue().key(key).unwrap().default.clone();
        assert_eq!(
            default(keys::CHALLENGE_SECONDS),
            serde_json::json!(CHALLENGE_LIFETIME_MS / 1000)
        );
        assert_eq!(
            default(keys::CONFIRMATION_LIFETIME),
            serde_json::json!(CONFIRMATION_LIFETIME_MS / 1000)
        );
    }

    #[test]
    fn recorded_values_loosen_and_tighten_what_is_asked() {
        let values = recorded(&[
            (
                "presence.approve_version",
                Target::Global,
                SettingValue::Bool(false),
            ),
            (
                keys::ALSO_ASK_FOR,
                Target::Global,
                SettingValue::List(vec!["archive".to_owned(), "take_offer".to_owned()]),
            ),
            (
                keys::ALLOW_PASSWORD,
                Target::Global,
                SettingValue::Bool(false),
            ),
            (
                keys::CHALLENGE_SECONDS,
                Target::Global,
                SettingValue::Integer(60),
            ),
            (
                keys::DROP_ON_SCREEN_LOCK,
                Target::Global,
                SettingValue::Bool(true),
            ),
        ]);
        assert!(!values.asks(PresenceDecision::ApproveVersion));
        assert!(values.asks(PresenceDecision::Secrets));
        assert!(values.asks(PresenceDecision::Archive));
        assert!(values.asks(PresenceDecision::TakeOffer));
        assert!(!values.asks(PresenceDecision::Disable));
        assert!(!values.accepts(PresenceMethod::Password));
        assert!(values.accepts(PresenceMethod::Biometry));
        assert_eq!(values.challenge_lifetime_ms(), 60_000);
        assert!(values.drops_on_screen_lock());
        assert_eq!(
            values.settings().asks_for,
            vec![
                PresenceDecision::Secrets,
                PresenceDecision::ConnectClient,
                PresenceDecision::AddFolder,
                PresenceDecision::ProfileInUse,
                PresenceDecision::EnableOrRestore,
                PresenceDecision::ButtonOn,
                PresenceDecision::ObserveScheduled,
                PresenceDecision::Archive,
                PresenceDecision::TakeOffer,
            ]
        );
    }

    /// The confirmation's lifetime is the strictest of every scope that applies, but a command's
    /// approved longer value applies to that command alone.
    #[test]
    fn a_confirmations_lifetime_is_the_strictest_scope() {
        let command = "3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35";
        let values = recorded(&[
            (
                keys::CONFIRMATION_LIFETIME,
                Target::Folder("Work".to_owned()),
                SettingValue::Integer(120),
            ),
            (
                keys::CONFIRMATION_LIFETIME,
                Target::Client("claude-code".to_owned()),
                SettingValue::Integer(90),
            ),
            (
                keys::CONFIRMATION_LIFETIME,
                Target::Command(command.to_owned()),
                SettingValue::Integer(600),
            ),
        ]);
        let in_work = Context {
            folder: Some("Work"),
            ..Context::default()
        };
        assert_eq!(values.confirmation_lifetime_ms(&in_work), 120_000);
        let asked = Context {
            folder: Some("Work"),
            client: Some("claude-code"),
            ..Context::default()
        };
        assert_eq!(values.confirmation_lifetime_ms(&asked), 90_000);
        let alone = Context {
            command: Some(command),
            ..Context::default()
        };
        assert_eq!(values.confirmation_lifetime_ms(&alone), 600_000);
        let elsewhere = Context {
            folder: Some("Home"),
            ..Context::default()
        };
        assert_eq!(
            values.confirmation_lifetime_ms(&elsewhere),
            CONFIRMATION_LIFETIME_MS
        );
    }
}
