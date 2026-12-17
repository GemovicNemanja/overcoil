//! Format version 2: `spec/format/frontmatter-2.schema.json`, `spec/format/runners.md`,
//! `spec/format/value-schemas.md`, `spec/format/flows.md` and the version 2 canonical form of
//! `spec/format/digests.md`.
//!
//! A version 2 file is a work command, a service or a flow. Its frontmatter keeps every
//! version 1 member and adds typed outputs, `json` parameters, `within`, services, `exclusive`,
//! `effects` and `max_parallel`; a flow's Run block is a [`FlowGraph`].
//! [`parse_document`](crate::parse_document) reads a version 2 file into a [`Command`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as JsonValue, json};

use crate::canonical::json_string_form;
use crate::canonical::{CanonicalParameter, rfc8785};
use crate::diagnostic::ByteSpan;
use crate::digest::sha256_hex;
use crate::frontmatter::{
    Button, Cwd, DEFAULT_MAX_LENGTH, DEFAULT_MIN_LENGTH, DEFAULT_SUCCESS_EXIT_CODES,
    DEFAULT_TIMEOUT_SECONDS, EnvValue, PathKind, Risk, RunSetting,
};
use crate::parse::{MemberSpan, RunBlock};
use crate::schedule::ScheduleEntry;
use crate::string_enum;

pub use crate::flow::{
    Assertion, Binding, ChildRef, Condition, ConditionForm, DEFAULT_OFFER_SECONDS, Detach,
    FlowGraph, FlowName, FlowOutput, FlowScope, FlowService, FlowStep, ForEach, Inputs, Lease,
    MAX_OFFER_SECONDS, OnFailure, Person, Poll, Retry, Source, SourceForm, StepBody,
};
pub use crate::value_schema::{Broken, MAX_JSON_VALUE_BYTES, ValueProblem, ValueSchema};

/// The format version this module reads, recorded in the `overcoil` member.
pub const FORMAT_VERSION: u32 = 2;

/// The canonical form version of a version 2 file, recorded in the `canonicalization` member.
pub const CANONICALIZATION_VERSION: u32 = 2;

/// A service's `ready_timeout_seconds` when it leaves it out.
pub const DEFAULT_READY_TIMEOUT_SECONDS: u32 = 60;

/// A service's `stop_grace_seconds` when it leaves it out: the 2 seconds every other run has
/// between `SIGTERM` and `SIGKILL`.
pub const DEFAULT_STOP_GRACE_SECONDS: u32 = 2;

/// A flow's `max_parallel` when it leaves it out.
const DEFAULT_MAX_PARALLEL: u32 = 1;

string_enum! {
    /// `lifetime`: a command that works until it ends, or a service that serves until its flow
    /// scope stops it.
    pub enum Lifetime {
        Run = "run",
        Service = "service",
    }
}

string_enum! {
    /// `effects`: the author's statement of what a run changes, which Overcoil never checks.
    pub enum Effects {
        None = "none",
        Local = "local",
        External = "external",
    }
}

string_enum! {
    /// A version 2 command's kind, from its Run block and its `lifetime`
    /// (`spec/format/runners.md`).
    pub enum Kind {
        Work = "work",
        Service = "service",
        Flow = "flow",
    }
}

string_enum! {
    /// The `type` of a version 2 parameter declaration.
    pub enum ParameterType {
        Text = "text",
        Enum = "enum",
        Integer = "integer",
        Boolean = "boolean",
        Path = "path",
        Json = "json",
    }
}

/// The frontmatter mapping, format version 2. Members a file may leave out are `Option`s, as in
/// version 1's [`Frontmatter`](crate::Frontmatter); which of them a kind requires or refuses is
/// `spec/format/runners.md`'s, and a valid file follows it.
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
    /// Required by a work command and a service; a flow has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<Cwd>,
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
    pub metadata: Option<Map<String, JsonValue>>,
    /// Inert, for note-editor compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    /// Inert, for note-editor compatibility.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cssclasses: Option<Vec<String>>,
    /// The values a work command's result file reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<ValueSchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifetime: Option<Lifetime>,
    /// What a service writes to its readiness file once it serves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<ValueSchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_timeout_seconds: Option<u32>,
    /// How long a service the runtime stops has between `SIGTERM` and `SIGKILL`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_grace_seconds: Option<u32>,
    /// Names of one-at-a-time resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclusive: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effects: Option<Effects>,
    /// How many of a flow's step runs may be live at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel: Option<u32>,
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

/// A version 2 parameter declaration: version 1's types, `within` on a `path` parameter, and the
/// `json` type with its value schema.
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
        /// Roots the resolved path must lie under, each written as `cwd` is. Checked when a run
        /// binds the value and again at dispatch; it confines nothing a command does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Vec<Cwd>>,
    },
    #[serde(rename = "json")]
    Json {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Always false when present: a `json` value is delivered as a file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sensitive: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<JsonValue>,
        schema: ValueSchema,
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
            | Self::Path { name, .. }
            | Self::Json { name, .. } => name,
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
            Self::Json { .. } => ParameterType::Json,
        }
    }

    /// The declaration as the value schema of the values it takes: `text`, `enum` and `path`
    /// are strings, `integer` and `boolean` are themselves, and `json` is its `schema`. A
    /// `text` parameter's length bounds are written out with their defaults.
    pub fn value_schema(&self) -> ValueSchema {
        match self {
            Self::Text {
                min_length,
                max_length,
                pattern,
                ..
            } => ValueSchema::String {
                values: None,
                min_length: Some(u64::from(min_length.unwrap_or(DEFAULT_MIN_LENGTH))),
                max_length: Some(u64::from(max_length.unwrap_or(DEFAULT_MAX_LENGTH))),
                pattern: pattern.clone(),
            },
            Self::Enum { values, .. } => ValueSchema::String {
                values: Some(values.clone()),
                min_length: None,
                max_length: None,
                pattern: None,
            },
            Self::Integer { min, max, .. } => ValueSchema::Integer {
                values: None,
                minimum: *min,
                maximum: *max,
            },
            Self::Boolean { .. } => ValueSchema::Boolean {},
            Self::Path { .. } => ValueSchema::String {
                values: None,
                min_length: Some(1),
                max_length: None,
                pattern: None,
            },
            Self::Json { schema, .. } => schema.clone(),
        }
    }

    /// Whether a value is valid for the declaration (`spec/format/parameters.md`, values), by
    /// every rule the value alone decides: [`Self::value_schema`], no U+0000 in a string,
    /// `multiline`, and a `json` value's string form within its length bound. `must_exist`,
    /// `kind` and `within` depend on the file system, so binding checks them.
    pub fn accepts(&self, value: &JsonValue) -> bool {
        if value.as_str().is_some_and(|text| text.contains('\0')) {
            return false;
        }
        let rest = match self {
            Self::Text { multiline, .. } => {
                multiline.unwrap_or(false)
                    || value
                        .as_str()
                        .is_none_or(|text| !text.contains(['\n', '\r']))
            }
            Self::Json { .. } => {
                json_string_form(value).is_some_and(|form| form.len() <= MAX_JSON_VALUE_BYTES)
            }
            Self::Enum { .. } | Self::Integer { .. } | Self::Boolean { .. } | Self::Path { .. } => {
                true
            }
        };
        rest && self.value_schema().accepts(value)
    }

    /// The declaration as version 1 writes it, for a type version 1 has. A `path` parameter
    /// leaves out `within`, and a `json` parameter has none.
    pub fn version_1(&self) -> Option<crate::Parameter> {
        Some(match self.clone() {
            Self::Text {
                name,
                description,
                sensitive,
                default,
                min_length,
                max_length,
                pattern,
                multiline,
            } => crate::Parameter::Text {
                name,
                description,
                sensitive,
                default,
                min_length,
                max_length,
                pattern,
                multiline,
            },
            Self::Enum {
                name,
                description,
                sensitive,
                default,
                values,
            } => crate::Parameter::Enum {
                name,
                description,
                sensitive,
                default,
                values,
            },
            Self::Integer {
                name,
                description,
                sensitive,
                default,
                min,
                max,
            } => crate::Parameter::Integer {
                name,
                description,
                sensitive,
                default,
                min,
                max,
            },
            Self::Boolean {
                name,
                description,
                sensitive,
                default,
            } => crate::Parameter::Boolean {
                name,
                description,
                sensitive,
                default,
            },
            Self::Path {
                name,
                description,
                sensitive,
                default,
                must_exist,
                kind,
                ..
            } => crate::Parameter::Path {
                name,
                description,
                sensitive,
                default,
                must_exist,
                kind,
            },
            Self::Json { .. } => return None,
        })
    }

    /// The declaration in the canonical form: version 1's members with defaults materialized,
    /// `within` on a `path` parameter, and a `json` parameter's schema and default as written.
    fn canonical(&self) -> JsonValue {
        match self {
            Self::Json {
                name,
                default,
                schema,
                ..
            } => json!({
                "default": default.clone().unwrap_or(JsonValue::Null),
                "name": name,
                "schema": schema_value(schema),
                "sensitive": false,
                "type": "json",
            }),
            Self::Path { within, .. } => {
                let mut value = self.version_1_canonical();
                if let Some(members) = value.as_object_mut() {
                    members.insert(
                        "within".to_owned(),
                        within.as_ref().map_or(JsonValue::Null, |roots| {
                            JsonValue::Array(roots.iter().map(canonical_cwd).collect())
                        }),
                    );
                }
                value
            }
            _ => self.version_1_canonical(),
        }
    }

    /// A declaration of a type version 1 has, as version 1's canonical form writes it.
    fn version_1_canonical(&self) -> JsonValue {
        match self.version_1() {
            Some(parameter) => to_json(&CanonicalParameter::from(&parameter)),
            None => JsonValue::Null,
        }
    }
}

/// A valid version 2 command file.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub frontmatter: Frontmatter,
    pub kind: Kind,
    pub run: Run,
    /// Where each top-level frontmatter member sits in the original file, in file order.
    pub members: Vec<MemberSpan>,
    /// The Markdown body in the original file: every byte after the closing `---` line.
    pub body: ByteSpan,
}

/// A version 2 Run block.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    /// An `argv` or `bash` block, of a work command or a service.
    Process(RunBlock),
    /// A `flow` block.
    Flow(FlowBlock),
}

/// A flow's Run block.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowBlock {
    pub graph: FlowGraph,
    /// The block's value as written, every child's `name` hint included, which a client shows.
    pub value: JsonValue,
    /// The block's value as the canonical form takes it: as written, with every child's `name`
    /// hint removed.
    pub canonical: JsonValue,
    /// The block's content lines, from the first content byte to the start of the closing fence
    /// line.
    pub span: ByteSpan,
}

impl Command {
    /// A work command or service as version 1 writes its members: every parameter of a type
    /// version 1 has, and none of what version 2 adds, so whatever reads a version 1 command,
    /// the environment area's scan among them, reads it the same way. None for a flow, and for
    /// a command that declares no working directory, which no valid one is.
    pub fn version_1(&self) -> Option<crate::Command> {
        let Run::Process(run) = &self.run else {
            return None;
        };
        let frontmatter = &self.frontmatter;
        Some(crate::Command {
            frontmatter: crate::Frontmatter {
                overcoil: frontmatter.overcoil,
                id: frontmatter.id.clone(),
                name: frontmatter.name.clone(),
                title: frontmatter.title.clone(),
                description: frontmatter.description.clone(),
                tags: frontmatter.tags.clone(),
                risk: frontmatter.risk,
                run: frontmatter.run,
                schedule: frontmatter.schedule.clone(),
                buttons: frontmatter.buttons.clone(),
                params: frontmatter
                    .params
                    .as_ref()
                    .map(|params| params.iter().filter_map(Parameter::version_1).collect()),
                cwd: frontmatter.cwd.clone()?,
                env: frontmatter.env.clone(),
                profiles: frontmatter.profiles.clone(),
                timeout_seconds: frontmatter.timeout_seconds,
                success_exit_codes: frontmatter.success_exit_codes.clone(),
                enabled: frontmatter.enabled,
                metadata: frontmatter.metadata.clone(),
                aliases: frontmatter.aliases.clone(),
                cssclasses: frontmatter.cssclasses.clone(),
            },
            run: run.clone(),
            members: self.members.clone(),
            body: self.body,
        })
    }

    /// The canonical form, version 2 (`spec/format/digests.md`): every member present but
    /// `run_setting`, `schedule` and `stop_grace_seconds`, defaults materialized from
    /// `frontmatter-2.schema.json`, a member the
    /// kind refuses null except a service's `exclusive`, value schemas and the flow block as
    /// written.
    pub fn canonical_form(&self) -> JsonValue {
        let front = &self.frontmatter;
        let flow = self.kind == Kind::Flow;
        let process = |value: JsonValue| if flow { JsonValue::Null } else { value };
        let only = |kind: Kind, value: JsonValue| {
            if self.kind == kind {
                value
            } else {
                JsonValue::Null
            }
        };
        let run = match &self.run {
            Run::Process(block) => json!({"runner": block.runner.as_str(), "source": block.source}),
            Run::Flow(block) => json!({"flow": block.canonical, "runner": "flow"}),
        };
        let mut form = json!({
            "canonicalization": CANONICALIZATION_VERSION,
            "cwd": front.cwd.as_ref().map_or(JsonValue::Null, canonical_cwd),
            "effects": process(json!(front.effects.unwrap_or(Effects::Local).as_str())),
            "env": process(to_json(&front.env.clone().unwrap_or_default())),
            // A service refuses `exclusive` but keeps its empty default here, the value every
            // valid service has, so no valid service's digest moves.
            "exclusive": process(json!(front.exclusive.clone().unwrap_or_default())),
            "format": FORMAT_VERSION,
            "id": front.id,
            "lifetime": process(json!(front.lifetime.unwrap_or(Lifetime::Run).as_str())),
            "max_parallel": only(Kind::Flow, json!(front.max_parallel.unwrap_or(DEFAULT_MAX_PARALLEL))),
            "outputs": only(Kind::Work, front.outputs.as_ref().map_or(JsonValue::Null, schema_value)),
            "params": self.canonical_params(),
            "profiles": process(json!(front.profiles.clone().unwrap_or_default())),
            "ready": only(Kind::Service, front.ready.as_ref().map_or(JsonValue::Null, schema_value)),
            "ready_timeout_seconds": only(
                Kind::Service,
                json!(front.ready_timeout_seconds.unwrap_or(DEFAULT_READY_TIMEOUT_SECONDS)),
            ),
            "risk": front.risk.as_str(),
            "run": run,
            "success_exit_codes": process(json!(
                front
                    .success_exit_codes
                    .clone()
                    .unwrap_or_else(|| DEFAULT_SUCCESS_EXIT_CODES.to_vec())
            )),
            "timeout_seconds": front.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS),
        });
        // Members only off their defaults, so every form a file without them had keeps its bytes.
        if let Some(setting) = RunSetting::canonical(front.run, front.risk)
            && let JsonValue::Object(members) = &mut form
        {
            members.insert("run_setting".to_owned(), json!(setting.as_str()));
        }
        if let Some(entries) = crate::schedule::canonical(front.schedule.as_deref())
            && let JsonValue::Object(members) = &mut form
        {
            members.insert("schedule".to_owned(), to_json(&entries));
        }
        let grace = self.stop_grace_seconds();
        if grace != DEFAULT_STOP_GRACE_SECONDS
            && let JsonValue::Object(members) = &mut form
        {
            members.insert("stop_grace_seconds".to_owned(), json!(grace));
        }
        form
    }

    /// How long the runtime gives the command's process group between `SIGTERM` and `SIGKILL`:
    /// a service's `stop_grace_seconds`, and the default for every other kind, which refuses it.
    pub fn stop_grace_seconds(&self) -> u32 {
        match self.kind {
            Kind::Service => self
                .frontmatter
                .stop_grace_seconds
                .unwrap_or(DEFAULT_STOP_GRACE_SECONDS),
            Kind::Work | Kind::Flow => DEFAULT_STOP_GRACE_SECONDS,
        }
    }

    fn canonical_params(&self) -> JsonValue {
        JsonValue::Array(
            self.frontmatter
                .params
                .iter()
                .flatten()
                .map(Parameter::canonical)
                .collect(),
        )
    }

    /// The canonical bytes: the canonical form by RFC 8785, which the executable digest hashes.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        rfc8785(&self.canonical_form())
    }

    /// The schema form's bytes: the canonical form's `canonicalization`, `format` and `params`
    /// alone, by RFC 8785, which the parameter-schema digest hashes.
    pub fn schema_bytes(&self) -> Vec<u8> {
        rfc8785(&json!({
            "canonicalization": CANONICALIZATION_VERSION,
            "format": FORMAT_VERSION,
            "params": self.canonical_params(),
        }))
    }

    /// The parameter-schema digest: the SHA-256 of [`schema_bytes`](Self::schema_bytes).
    pub fn schema_digest(&self) -> String {
        sha256_hex(&self.schema_bytes())
    }
}

fn canonical_cwd(cwd: &Cwd) -> JsonValue {
    match cwd {
        Cwd::Absolute(path) => json!({"path": path, "workspace": null}),
        Cwd::Workspace { workspace, path } => json!({"path": path, "workspace": workspace}),
    }
}

fn schema_value(schema: &ValueSchema) -> JsonValue {
    to_json(schema)
}

/// A shape of this crate as JSON, for the canonical form.
#[expect(
    clippy::expect_used,
    reason = "every shape here is string-keyed maps, integers, booleans, strings, null and lists of those, which always become a JSON value"
)]
fn to_json<T: Serialize>(value: &T) -> JsonValue {
    serde_json::to_value(value).expect("a shape of this crate is a JSON value")
}
