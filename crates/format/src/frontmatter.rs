//! The frontmatter as a command file writes it: `spec/format/frontmatter.schema.json`.
//!
//! Members a file may leave out are `Option`s, so a value serializes with exactly the members it
//! was read with; the canonical form is where defaults are materialized.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::schedule::ScheduleEntry;
use crate::string_enum;

/// Format version 1, which [`parse`](crate::parse) reads, recorded in the `overcoil` member.
/// Version 2's is [`v2::FORMAT_VERSION`](crate::v2::FORMAT_VERSION).
pub const FORMAT_VERSION: u32 = 1;

/// The defaults `spec/format/frontmatter.schema.json` declares for the behavior members a file
/// may leave out. The canonical form materializes them, and the parameter rules count them.
pub(crate) const DEFAULT_TIMEOUT_SECONDS: u32 = 60;
pub(crate) const DEFAULT_SUCCESS_EXIT_CODES: &[u8] = &[0];
pub(crate) const DEFAULT_MIN_LENGTH: u32 = 0;
pub(crate) const DEFAULT_MAX_LENGTH: u32 = 4096;

string_enum! {
    /// The `risk` member: the author's statement of whether a person should decide on the command
    /// (`spec/format/parsing.md`, the risk). It sets the run setting's default. The variants are
    /// the canonical form's words, which every digest was computed with, so `high` reads as
    /// [`Risk::Destructive`] and gives the same digest.
    pub enum Risk {
        Low = "low",
        Confirm = "confirm",
        #[serde(alias = "high")]
        Destructive = "destructive",
    }
}

string_enum! {
    /// The `run` member, the run setting: how an approved run proceeds
    /// (`spec/format/parsing.md`, the run setting).
    pub enum RunSetting {
        Automatic = "automatic",
        TouchId = "touch_id",
    }
}

impl RunSetting {
    /// The run setting of a file that writes `run` as `written`, or leaves it out, with this
    /// `risk`: a missing `run` is `automatic` with `risk: low` and `touch_id` otherwise; a written
    /// `run` holds whatever the `risk`.
    pub fn in_force(written: Option<Self>, risk: Risk) -> Self {
        written.unwrap_or(match risk {
            Risk::Low => Self::Automatic,
            Risk::Confirm | Risk::Destructive => Self::TouchId,
        })
    }

    /// The canonical form's `run_setting`: the setting when it differs from the default `risk`
    /// gives it, `touch_id` with `risk: low` or `automatic` with any other `risk`
    /// (`spec/format/digests.md`, the run setting).
    pub(crate) fn canonical(written: Option<Self>, risk: Risk) -> Option<Self> {
        let setting = Self::in_force(written, risk);
        (setting != Self::in_force(None, risk)).then_some(setting)
    }
}

string_enum! {
    /// A value of `buttons`: a kind of button a person can press the command from, in the order
    /// the runtime writes and reports them (`spec/format/parsing.md`, the buttons).
    pub enum Button {
        Raycast = "raycast",
        StreamDeck = "stream_deck",
    }
}

string_enum! {
    /// The Run block's runner, from its fence.
    pub enum Runner {
        Argv = "argv",
        Bash = "bash",
    }
}

string_enum! {
    /// The `type` of a parameter declaration.
    pub enum ParameterType {
        Text = "text",
        Enum = "enum",
        Integer = "integer",
        Boolean = "boolean",
        Path = "path",
    }
}

string_enum! {
    /// What a `path` parameter must name. `file` and `directory` imply that it must exist.
    pub enum PathKind {
        Any = "any",
        File = "file",
        Directory = "directory",
    }
}

/// The frontmatter mapping, format version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frontmatter {
    pub overcoil: u32,
    pub id: String,
    pub name: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    pub risk: Risk,
    /// The run setting as written; [`Frontmatter::run_setting`] gives the one in force.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RunSetting>,
    /// The command's schedules, in written order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Vec<ScheduleEntry>>,
    /// The buttons the command is on, as written; outside the executable digest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buttons: Option<Vec<Button>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Vec<Parameter>>,
    pub cwd: Cwd,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, EnvValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_exit_codes: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Inert: shown, never read as behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    /// Inert, for note-editor compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    /// Inert, for note-editor compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cssclasses: Option<Vec<String>>,
}

impl Frontmatter {
    /// The run setting in force: `run` as written, or its default from `risk`.
    pub fn run_setting(&self) -> RunSetting {
        RunSetting::in_force(self.run, self.risk)
    }

    /// The buttons the file lists, in [`Button::ALL`]'s order, empty when it lists none.
    pub fn buttons(&self) -> Vec<Button> {
        Button::listed(self.buttons.as_deref())
    }
}

impl Button {
    /// The buttons a written `buttons` member lists, each once, in [`Button::ALL`]'s order.
    pub fn listed(written: Option<&[Button]>) -> Vec<Button> {
        let written = written.unwrap_or_default();
        Self::ALL
            .iter()
            .copied()
            .filter(|button| written.contains(button))
            .collect()
    }
}

/// The working directory: an absolute path, or a path inside a named workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Cwd {
    Absolute(String),
    Workspace {
        workspace: String,
        /// Relative to the workspace folder; `.` is the folder itself.
        path: String,
    },
}

/// An `env` value: a literal string, or a reference to a keychain slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum EnvValue {
    Literal(String),
    Secret(SecretReference),
}

/// Names a keychain slot, never a value. Grants decide whether the command may use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretReference {
    pub secret: String,
}

/// A parameter declaration. The members a declaration may carry depend on its `type`, so each
/// variant lists its own; the members every type shares come first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Parameter {
    #[serde(rename = "text")]
    Text {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitive: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        multiline: Option<bool>,
    },
    #[serde(rename = "enum")]
    Enum {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitive: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        values: Vec<String>,
    },
    #[serde(rename = "integer")]
    Integer {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitive: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
    },
    #[serde(rename = "boolean")]
    Boolean {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitive: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<bool>,
    },
    #[serde(rename = "path")]
    Path {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitive: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        must_exist: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<PathKind>,
    },
}

impl Parameter {
    /// The declared name, which binds `OC_` plus the name in uppercase.
    pub fn name(&self) -> &str {
        match self {
            Self::Text { name, .. }
            | Self::Enum { name, .. }
            | Self::Integer { name, .. }
            | Self::Boolean { name, .. }
            | Self::Path { name, .. } => name,
        }
    }

    /// The declared type.
    pub const fn parameter_type(&self) -> ParameterType {
        match self {
            Self::Text { .. } => ParameterType::Text,
            Self::Enum { .. } => ParameterType::Enum,
            Self::Integer { .. } => ParameterType::Integer,
            Self::Boolean { .. } => ParameterType::Boolean,
            Self::Path { .. } => ParameterType::Path,
        }
    }
}
