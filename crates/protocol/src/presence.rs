//! The human-presence challenge and assertion: `spec/policy/presence.schema.json`.
//!
//! The runtime issues the challenge and the app's trusted backend returns the assertion with the
//! decision it binds, over the approval channel. Both sides read this one definition.

use serde::{Deserialize, Serialize};

use overcoil_format::string_enum;

use crate::{Key, Time};

/// The one assertion format version this crate reads, carried in `presence_assertion`.
pub const PRESENCE_ASSERTION_VERSION: u32 = 1;

/// What the runtime issues for one decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceChallenge {
    pub presence_assertion: u32,
    pub challenge: Key,
    /// The SHA-256 of the decision's canonical payload bytes, as 64 lowercase hexadecimal digits.
    pub decision_fingerprint: String,
    pub issued_at: Time,
    pub expires_at: Time,
}

string_enum! {
    /// How the person authenticated through LocalAuthentication.
    pub enum PresenceMethod {
        Biometry = "biometry",
        Password = "password",
    }
}

/// What the app returns with the decision the challenge was issued for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceAssertion {
    pub presence_assertion: u32,
    pub challenge: Key,
    pub decision_fingerprint: String,
    pub method: PresenceMethod,
    pub authenticated_at: Time,
}

string_enum! {
    /// A decision whose presence the settings file's safety values decide
    /// (`spec/policy/presence.md`, what the settings file changes): the eight a `presence` key of
    /// the catalogue names, which take presence by default, then the nine
    /// `presence.also_ask_for` may add, which don't.
    pub enum PresenceDecision {
        ApproveVersion = "approve_version",
        Secrets = "secrets",
        ConnectClient = "connect_client",
        AddFolder = "add_folder",
        ProfileInUse = "profile_in_use",
        EnableOrRestore = "enable_or_restore",
        ButtonOn = "button_on",
        ObserveScheduled = "observe_scheduled",
        Disable = "disable",
        Archive = "archive",
        PauseSchedules = "pause_schedules",
        Disconnect = "disconnect",
        WithdrawCapability = "withdraw_capability",
        SkipCleanup = "skip_cleanup",
        TakeOffer = "take_offer",
        OpenWaitingStep = "open_waiting_step",
        RemoveFolder = "remove_folder",
    }
}

impl PresenceDecision {
    /// The catalogue key that turns this decision's presence off, `presence.<name>`, for the eight
    /// that take it by default; none for one only `presence.also_ask_for` adds.
    pub fn key(self) -> Option<String> {
        self.by_default()
            .then(|| format!("presence.{}", self.as_str()))
    }

    /// Whether the decision takes presence while no record says otherwise.
    pub fn by_default(self) -> bool {
        matches!(
            self,
            Self::ApproveVersion
                | Self::Secrets
                | Self::ConnectClient
                | Self::AddFolder
                | Self::ProfileInUse
                | Self::EnableOrRestore
                | Self::ButtonOn
                | Self::ObserveScheduled
        )
    }

    /// The decision a name of the catalogue gives, none for a name it doesn't know.
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|known| known.as_str() == name)
    }
}

/// `runtime.status`'s `settings.presence`: what the safety values in force ask of presence. Each
/// decision of [`PresenceDecision`] that takes it now, in declaration order, and whether the
/// account password may stand in for Touch ID. An earlier release's runtime leaves it out, and
/// the default is what every runtime asked before the settings file could change it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceSettings {
    pub asks_for: Vec<PresenceDecision>,
    pub allow_password: bool,
}

impl Default for PresenceSettings {
    fn default() -> Self {
        Self {
            asks_for: PresenceDecision::ALL
                .iter()
                .copied()
                .filter(|decision| decision.by_default())
                .collect(),
            allow_password: true,
        }
    }
}

impl PresenceSettings {
    /// Whether `decision` takes presence now.
    pub fn asks(&self, decision: PresenceDecision) -> bool {
        self.asks_for.contains(&decision)
    }
}
