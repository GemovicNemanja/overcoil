//! Saved secrets imported from a file (`ARCHITECTURE.md` section 8.4; `spec/policy/decisions.md`,
//! `decision.secret_import`; `spec/protocol/operations.md`, `secret.import`).
//!
//! A client asks with `secret.import`, or `request.create` of kind `secret_import`: the request
//! names one file and the entries read from it, each a slot and a key path or the whole file,
//! and holds no value. The runtime reads nothing of the file then. The person answers in the
//! app with one presence assertion that binds the request and every entry; the runtime then
//! reads the file, takes each entry's value, and saves every slot as `decision.secret_set` saves
//! one, or none of them. A value travels from the file to the keychain item and nowhere else:
//! no result, error, log line or row holds one, and a failure names its entry and why, never
//! what the file holds.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_protocol::decisions::{
    DecisionChallengeResult, DecisionSecretImportParams, DecisionSecretImportResult,
    DecisionSecretSetResult, MAX_IMPORT_ENTRIES, MAX_SECRET_BYTES, SecretImportChallenge,
    SecretImportDecision, SecretImportFailure, SecretImportReason,
};
use overcoil_protocol::envelope::{ProtocolError, Request};
use overcoil_protocol::ops::ClientRequestKind;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};
use overcoil_store::chain::ChallengeRow;
use overcoil_store::instant::to_time;
use overcoil_store::keys::SecretValue;
use overcoil_store::open::Store;
use overcoil_store::secrets::{Answered, ImportRefused, SecretError};

use crate::decisions::{checked_presence, internal, invalid, store_error, to_map};
use crate::error;
use crate::ops::{Answer, Caller, parse_params};
use crate::presence;
use crate::requests::{self, Answering};
use crate::secrets;
use crate::server::Shared;

mod yaml;

/// The largest file an import reads, in bytes.
pub(crate) const MAX_FILE_BYTES: u64 = 1_048_576;

/// The longest path a request names, in bytes.
const MAX_PATH_BYTES: usize = 1024;

/// The longest key path an entry names, in bytes.
const MAX_KEY_BYTES: usize = 256;

/// How the runtime reads keys from a file, from its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Json,
    Yaml,
    Env,
    /// A file no key is read from: only its whole content can be imported.
    Whole,
}

/// The format a file's name gives: `.json`, `.yaml` or `.yml`, and `.env`, a name starting
/// `.env.` or one ending `.env`, compared without regard to ASCII case.
pub(crate) fn format_of(file: &str) -> Format {
    let name = file
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.ends_with(".json") {
        Format::Json
    } else if name.ends_with(".yaml") || name.ends_with(".yml") {
        Format::Yaml
    } else if name == ".env" || name.starts_with(".env.") || name.ends_with(".env") {
        Format::Env
    } else {
        Format::Whole
    }
}

/// Why one entry gave no value (`spec/policy/decisions.schema.json`, `secret_import_failure`).
pub(crate) type Reason = SecretImportReason;

/// The reason in a few words, for the refusal's message.
fn words(reason: Reason) -> &'static str {
    match reason {
        Reason::FileMissing => "the file isn\u{2019}t there",
        Reason::FileUnreadable => "the file can\u{2019}t be read",
        Reason::FileTooLarge => "the file is larger than 1 MiB",
        Reason::FormatUnparseable => "the file can\u{2019}t be read as its format",
        Reason::KeyNotFound => "the key isn\u{2019}t in the file",
        Reason::ValueNotScalar => "the key holds a list or a mapping",
        Reason::ValueEmpty => "the value is empty",
        Reason::ValueNotText => "the value isn\u{2019}t text",
        Reason::ValueTooLarge => "the value is larger than 16,384 bytes",
    }
}

/// Where and why an entry gave no value, beyond its reason, for the refusal's message. It holds
/// a place in the file and parts of the request's key path, never anything the file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Detail {
    /// Where reading a JSON file stopped.
    Json(yaml::At),
    /// Why and where reading a YAML file stopped.
    Yaml(yaml::Refused),
    /// The first part of the key path the file doesn't hold, and the parts before it.
    Missing { before: String, part: String },
    /// Where a YAML node with a tag outside the core schema starts.
    Tagged(yaml::At),
}

/// Why one entry gave no value: its reason, and where and why when the reader can say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Why {
    pub reason: Reason,
    pub detail: Option<Detail>,
}

impl From<Reason> for Why {
    fn from(reason: Reason) -> Self {
        Self {
            reason,
            detail: None,
        }
    }
}

/// What reading an import's file gave: each value taken, with the index of its entry, in entry
/// order, each entry that gave none, and the detail of the first of those.
#[derive(Debug, Default)]
pub(crate) struct Extracted {
    pub values: Vec<(usize, SecretValue)>,
    pub failures: Vec<SecretImportFailure>,
    pub detail: Option<Detail>,
}

/// Checks what an import names, as `request.create` and the decision check it, without reading
/// the file: the path, the number of entries, each slot and each entry's key for the file's
/// format. `base` is the member the decision is at.
pub(crate) fn check(decision: &SecretImportDecision, base: &str) -> Result<(), Box<ProtocolError>> {
    if !plain_path(&decision.file) {
        return Err(invalid(
            &format!("{base}/file"),
            "The file is an absolute path or one under the home folder written ~/, at most 1,024 bytes, with no \u{2018}.\u{2019} or \u{2018}..\u{2019} part.",
        ));
    }
    if decision.entries.is_empty() || decision.entries.len() > MAX_IMPORT_ENTRIES {
        return Err(invalid(
            &format!("{base}/entries"),
            "An import names between 1 and 16 entries.",
        ));
    }
    let format = format_of(&decision.file);
    for (index, entry) in decision.entries.iter().enumerate() {
        let at = format!("{base}/entries/{index}");
        if !secrets::referenceable(&entry.slot) {
            return Err(invalid(
                &format!("{at}/slot"),
                "A slot name starts with a lowercase letter, holds only lowercase letters, digits and underscores, and is at most 64 bytes.",
            ));
        }
        if decision.entries[..index]
            .iter()
            .any(|earlier| earlier.slot == entry.slot)
        {
            return Err(invalid(
                &format!("{at}/slot"),
                "Each entry saves a slot of its own.",
            ));
        }
        match (&entry.key, entry.whole_file) {
            (None, Some(true)) => {}
            (_, Some(false)) => {
                return Err(invalid(
                    &format!("{at}/whole_file"),
                    "whole_file is written only as true.",
                ));
            }
            (Some(key), None) => check_key(key, format, &format!("{at}/key"))?,
            (Some(_), Some(true)) | (None, None) => {
                return Err(invalid(
                    &at,
                    "An entry names a key or the whole file, not both.",
                ));
            }
        }
    }
    Ok(())
}

/// A key the format can name: a variable name in a `.env` file, and dot-separated keys, none
/// empty, in a YAML or JSON one.
fn check_key(key: &str, format: Format, at: &str) -> Result<(), Box<ProtocolError>> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES || key.chars().any(char::is_control) {
        return Err(invalid(
            at,
            "A key is between 1 and 256 bytes, with no control character.",
        ));
    }
    match format {
        Format::Env if !env_name(key) => Err(invalid(
            at,
            "A key in a .env file is a variable name: a letter or underscore, then letters, digits and underscores.",
        )),
        Format::Json | Format::Yaml if key.split('.').any(str::is_empty) => Err(invalid(
            at,
            "A key path is keys joined by dots, none of them empty.",
        )),
        Format::Whole => Err(invalid(
            at,
            "Overcoil reads a key only from a .json, .yaml, .yml or .env file; import this file whole instead.",
        )),
        _ => Ok(()),
    }
}

fn env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// An absolute path, or `~/` and a relative one, each with no `.` or `..` part, no empty part
/// and no NUL.
fn plain_path(file: &str) -> bool {
    if file.len() > MAX_PATH_BYTES || file.contains('\0') {
        return false;
    }
    let rest = if let Some(rest) = file.strip_prefix("~/") {
        rest
    } else if let Some(rest) = file.strip_prefix('/') {
        rest
    } else {
        return false;
    };
    !rest.is_empty()
        && rest
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The file's path on this Mac: `~/` stands for the login user's home folder.
pub(crate) fn resolve(file: &str, home: &Path) -> PathBuf {
    match file.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(file),
    }
}

/// Reads the file: a regular file of at most [`MAX_FILE_BYTES`], following links.
pub(crate) fn read(path: &Path) -> Result<Vec<u8>, Reason> {
    let refused = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => Reason::FileMissing,
        _ => Reason::FileUnreadable,
    };
    let file = std::fs::File::open(path).map_err(refused)?;
    let metadata = file.metadata().map_err(refused)?;
    if !metadata.is_file() {
        return Err(Reason::FileUnreadable);
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(Reason::FileTooLarge);
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(refused)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(Reason::FileTooLarge);
    }
    Ok(bytes)
}

/// What a file holds, parsed once for every key entry.
enum Parsed {
    Json(Value),
    Yaml(yaml::Document),
    Env(Vec<(String, String)>),
    Unparseable(Option<Detail>),
    Unread,
}

fn parse(bytes: &[u8], format: Format) -> Parsed {
    match format {
        // Only the error's place is kept: its words can quote the file.
        Format::Json => serde_json::from_slice(bytes).map_or_else(
            |error: serde_json::Error| {
                Parsed::Unparseable(Some(Detail::Json(yaml::At {
                    line: error.line(),
                    column: error.column().max(1),
                })))
            },
            Parsed::Json,
        ),
        Format::Yaml => yaml::parse(bytes).map_or_else(
            |refused| Parsed::Unparseable(Some(Detail::Yaml(refused))),
            Parsed::Yaml,
        ),
        Format::Env => std::str::from_utf8(bytes)
            .ok()
            .and_then(parse_env)
            .map_or(Parsed::Unparseable(None), Parsed::Env),
        Format::Whole => Parsed::Unread,
    }
}

/// Every value an import names, and every entry that gave none, in entry order. `file` is what
/// reading the file gave.
pub(crate) fn extract(decision: &SecretImportDecision, file: Result<&[u8], Reason>) -> Extracted {
    let format = format_of(&decision.file);
    let parsed = match file {
        Ok(bytes) if decision.entries.iter().any(|entry| entry.key.is_some()) => {
            parse(bytes, format)
        }
        _ => Parsed::Unread,
    };
    let mut extracted = Extracted::default();
    for (index, entry) in decision.entries.iter().enumerate() {
        let value = file.map_err(Why::from).and_then(|bytes| match &entry.key {
            None => whole(bytes).map_err(Why::from),
            Some(key) => keyed(&parsed, key),
        });
        match value.and_then(|value| checked_value(value).map_err(Why::from)) {
            Ok(value) => extracted.values.push((index, SecretValue::new(value))),
            Err(why) => {
                if extracted.failures.is_empty() {
                    extracted.detail = why.detail;
                }
                extracted.failures.push(SecretImportFailure {
                    entry: index as u64,
                    slot: entry.slot.clone(),
                    reason: why.reason,
                });
            }
        }
    }
    extracted
}

/// The whole file as text, with one trailing line ending trimmed.
fn whole(bytes: &[u8]) -> Result<String, Reason> {
    let text = std::str::from_utf8(bytes).map_err(|_| Reason::ValueNotText)?;
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(text);
    Ok(text.to_owned())
}

fn keyed(parsed: &Parsed, key: &str) -> Result<String, Why> {
    match parsed {
        Parsed::Json(root) => {
            let mut node = root;
            for (index, part) in key.split('.').enumerate() {
                node = node
                    .as_object()
                    .and_then(|object| object.get(part))
                    .ok_or_else(|| missing(key, index))?;
            }
            json_text(node).map_err(Why::from)
        }
        Parsed::Yaml(document) => match document.find(key) {
            Ok(yaml::Found::Text(text)) => Ok(text),
            Ok(yaml::Found::Null) => Err(Reason::ValueEmpty.into()),
            Ok(yaml::Found::Collection) => Err(Reason::ValueNotScalar.into()),
            Err(yaml::Miss::Missing(index)) => Err(missing(key, index)),
            Err(yaml::Miss::Tagged(at)) => Err(Why {
                reason: Reason::ValueNotText,
                detail: Some(Detail::Tagged(at)),
            }),
        },
        Parsed::Env(pairs) => pairs
            .iter()
            .rev()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
            .ok_or_else(|| Reason::KeyNotFound.into()),
        Parsed::Unparseable(detail) => Err(Why {
            reason: Reason::FormatUnparseable,
            detail: detail.clone(),
        }),
        Parsed::Unread => Err(Reason::FormatUnparseable.into()),
    }
}

/// `key_not_found` at the part of the key path at `index`, which comes from the request.
fn missing(key: &str, index: usize) -> Why {
    let parts: Vec<&str> = key.split('.').collect();
    Why {
        reason: Reason::KeyNotFound,
        detail: Some(Detail::Missing {
            before: parts[..index.min(parts.len())].join("."),
            part: parts.get(index).copied().unwrap_or_default().to_owned(),
        }),
    }
}

/// A JSON scalar as text: a string as it is, a number or a boolean as JSON writes it.
fn json_text(node: &Value) -> Result<String, Reason> {
    match node {
        Value::Null => Err(Reason::ValueEmpty),
        Value::Bool(value) => Ok(value.to_string()),
        Value::Number(value) => Ok(value.to_string()),
        Value::String(value) => Ok(value.clone()),
        Value::Array(_) | Value::Object(_) => Err(Reason::ValueNotScalar),
    }
}

/// A value a slot can hold: not empty, no NUL, at most [`MAX_SECRET_BYTES`].
fn checked_value(value: String) -> Result<String, Reason> {
    if value.is_empty() {
        Err(Reason::ValueEmpty)
    } else if value.contains('\0') {
        Err(Reason::ValueNotText)
    } else if value.len() > MAX_SECRET_BYTES {
        Err(Reason::ValueTooLarge)
    } else {
        Ok(value)
    }
}

/// Parses a `.env` file as `spec/policy/decisions.md` reads one: blank lines and comments,
/// `NAME=value` with an optional `export `, a value double-quoted with escapes, single-quoted
/// as written, or bare up to a comment and trimmed. Any other line makes the file unparseable.
pub(crate) fn parse_env(text: &str) -> Option<Vec<(String, String)>> {
    let mut pairs = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let assignment = trimmed
            .strip_prefix("export")
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map_or(trimmed, |rest| rest.trim_start_matches([' ', '\t']));
        let (name, value) = assignment.split_once('=')?;
        let name = name.trim_end_matches([' ', '\t']);
        if !env_name(name) {
            return None;
        }
        pairs.push((
            name.to_owned(),
            env_value(value.trim_start_matches([' ', '\t']))?,
        ));
    }
    Some(pairs)
}

fn env_value(value: &str) -> Option<String> {
    let after = |rest: &str| {
        let rest = rest.trim_start_matches([' ', '\t']);
        rest.is_empty() || rest.starts_with('#')
    };
    if let Some(quoted) = value.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = quoted.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => return after(&quoted[at + 1..]).then_some(out),
                '\\' => match chars.next()?.1 {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                },
                other => out.push(other),
            }
        }
        None
    } else if let Some(quoted) = value.strip_prefix('\'') {
        let (inside, rest) = quoted.split_once('\'')?;
        after(rest).then(|| inside.to_owned())
    } else {
        let end = value
            .char_indices()
            .find(|&(at, c)| c == '#' && (at == 0 || value[..at].ends_with([' ', '\t'])))
            .map_or(value.len(), |(at, _)| at);
        Some(value[..end].trim_end_matches([' ', '\t']).to_owned())
    }
}

/// Reads the file the import names and takes every value, off the async threads. When no entry
/// gives a value, the import is refused.
async fn values(
    shared: &Arc<Shared>,
    decision: &SecretImportDecision,
) -> Result<Extracted, Box<ProtocolError>> {
    let path = resolve(&decision.file, &shared.user.home);
    let decision = decision.clone();
    let extracted = tokio::task::spawn_blocking(move || {
        let bytes = read(&path);
        extract(&decision, bytes.as_deref().map_err(|reason| *reason))
    })
    .await
    .map_err(|e| internal(e.to_string()))?;
    if extracted.values.is_empty() {
        return Err(failed(&extracted.failures, extracted.detail.as_ref()));
    }
    Ok(extracted)
}

/// Why an entry gave no value, in a few words: where and why when `detail` says, else its
/// reason. Nothing here comes from the file but a line and a column.
fn because(reason: Reason, detail: Option<&Detail>) -> String {
    let place = |at: &yaml::At| format!("line {}, column {}", at.line, at.column);
    let Some(detail) = detail else {
        return words(reason).to_owned();
    };
    match detail {
        Detail::Json(at) => format!("the file isn\u{2019}t valid JSON at {}", place(at)),
        Detail::Yaml(refused) => {
            use yaml::Problem;
            let at = place(&refused.at);
            match refused.problem {
                Problem::Syntax => format!("the file isn\u{2019}t valid YAML at {at}"),
                Problem::Documents => {
                    format!("the file holds a second YAML document, which starts at {at}")
                }
                Problem::Nodes => format!(
                    "the file\u{2019}s aliases expand to more than 1,000,000 nodes, at {at}"
                ),
                Problem::Depth => format!("the file nests deeper than 64 levels, at {at}"),
                Problem::DuplicateKey => {
                    format!("a mapping in the file holds the same key twice, at {at}")
                }
                Problem::Merge => {
                    format!("a merge key in the file names something other than a mapping, at {at}")
                }
                Problem::Enclosing => {
                    format!("an alias in the file names a node that encloses it, at {at}")
                }
            }
        }
        Detail::Missing { before, part } if before.is_empty() => {
            format!("the file has no top-level \u{2018}{part}\u{2019}")
        }
        Detail::Missing { before, part } => {
            format!("the file has no \u{2018}{part}\u{2019} under \u{2018}{before}\u{2019}")
        }
        Detail::Tagged(at) => format!(
            "the value has a YAML tag outside the core schema, at {}",
            place(at)
        ),
    }
}

/// The refusal when no entry gave a value: each named by its index and slot, and the first with
/// why, never with anything the file holds.
fn failed(failures: &[SecretImportFailure], detail: Option<&Detail>) -> Box<ProtocolError> {
    let first = &failures[0];
    let others = match failures.len() - 1 {
        0 => String::new(),
        1 => " The other entry gave none either.".to_owned(),
        more => format!(" The {more} other entries gave none either."),
    };
    let details = serde_json::to_value(failures).unwrap_or(Value::Null);
    error::error(
        "secret_import_failed",
        format!(
            "Nothing was saved: the entry for {} gave no value because {}.{others}",
            first.slot,
            because(first.reason, detail)
        ),
        None,
        json!({ "failures": details }),
    )
}

/// `secret.import`: the request `request.create` makes for kind `secret_import`, its decision
/// at `/params`, deduplicated by the envelope's `request_id`.
pub async fn secret_import(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    crate::examples::deduplicated(shared, caller, request, || async {
        let decision: SecretImportDecision = parse_params(&request.params)?;
        check(&decision, "/params")?;
        let text = requests::decision_text(&decision)?;
        requests::record(shared, caller, ClientRequestKind::SecretImport, text).await
    })
    .await
}

/// `decision.secret_import`: the request checked, the file read and every value taken, the
/// assertion checked, then every slot whose entry gave a value saved in one decision, and the
/// request decided with each entry that gave none.
pub(crate) async fn decide(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionSecretImportParams = parse_params(params)?;
    check(&params.decision, "/params/decision")?;
    let answering = answering(&params.request_id, &params.decision)?;
    let now = shared.now_ms();
    let checking = answering_copy(&answering);
    shared
        .with_store(move |store| checking.check(store, now))
        .await
        .map_err(internal)??;
    let Extracted {
        values, failures, ..
    } = values(shared, &params.decision).await?;
    let DecisionSecretImportParams {
        request_id,
        decision,
        presence: assertion,
    } = params;
    let named: Vec<(String, SecretValue)> = values
        .into_iter()
        .map(|(index, value)| (decision.entries[index].slot.clone(), value))
        .collect();
    let failures_json = String::from_utf8(overcoil_format::canonical_json(
        &serde_json::to_value(&failures).map_err(|e| internal(e.to_string()))?,
    ))
    .map_err(|e| internal(e.to_string()))?;
    let fingerprint = presence::import_fingerprint(&SecretImportChallenge {
        request_id: request_id.clone(),
        decision,
    });
    let owner = Arc::clone(shared);
    let now = shared.now_ms();
    shared
        .with_store(move |store: &mut Store| {
            answering.check(store, now)?;
            let required = crate::presence_settings::asked(
                store,
                overcoil_protocol::presence::PresenceDecision::Secrets,
            )?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                assertion.as_ref(),
                &fingerprint,
                now,
            )?;
            let slots: Vec<&str> = named.iter().map(|(slot, _)| slot.as_str()).collect();
            crate::secrets::revoke_for_replacement(&owner, store, &slots, now)?;
            let answered = Answered {
                request_id: &request_id,
                failures_json: Some(&failures_json),
            };
            let saved = store
                .import_secrets(&named, answered, challenge.as_deref(), now)
                .map_err(|refusal| refused(&owner.log, refusal))?;
            to_map(&DecisionSecretImportResult {
                request_id,
                slots: saved
                    .into_iter()
                    .map(|set| DecisionSecretSetResult {
                        slot: set.row.slot,
                        replaced: set.replaced,
                        created_at: to_time(set.row.created_at),
                        rotated_at: to_time(set.row.rotated_at),
                    })
                    .collect(),
                failures,
                decided_at: to_time(now),
            })
        })
        .await
        .map_err(internal)?
}

fn answering(
    request_id: &str,
    decision: &SecretImportDecision,
) -> Result<Answering, Box<ProtocolError>> {
    Ok(Answering {
        request_id: request_id.to_owned(),
        kind: ClientRequestKind::SecretImport,
        decision_json: requests::decision_text(decision)?,
    })
}

fn answering_copy(answering: &Answering) -> Answering {
    Answering {
        request_id: answering.request_id.clone(),
        kind: answering.kind,
        decision_json: answering.decision_json.clone(),
    }
}

/// A save of slots the keychain or the store refused, with nothing saved. The log counts the
/// keychain items it couldn't put back, never naming their slots.
pub(crate) fn refused(
    log: &crate::runtime_log::RuntimeLog,
    refusal: ImportRefused,
) -> Box<ProtocolError> {
    for slot in &refusal.not_put_back {
        eprintln!(
            "overcoil-runtime: the keychain item of the secret slot {slot} could not be put back after a refused import"
        );
    }
    if !refusal.not_put_back.is_empty() {
        log.failed(crate::runtime_log::Failure::KeychainRestore {
            count: refusal.not_put_back.len() as u64,
        });
    }
    match refusal.cause {
        SecretError::Keychain(error) => {
            secrets::keychain_refused(refusal.slot.as_deref().unwrap_or_default(), &error)
        }
        SecretError::Store(error) => store_error(error),
    }
}

/// `decision.challenge` for an import: every check the decision makes but presence, the file
/// read and every value taken and dropped, refused when no entry gives one, then a challenge bound to the request and its
/// decision. The result carries no payload, since the decision appends no record.
pub(crate) async fn challenge(
    shared: &Arc<Shared>,
    named: SecretImportChallenge,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    check(&named.decision, "/params/secret_import/decision")?;
    let answering = answering(&named.request_id, &named.decision).map_err(|mut refusal| {
        refusal.field = Some("/params/secret_import/request_id".to_owned());
        refusal
    })?;
    shared
        .with_store(move |store| answering.check(store, now))
        .await
        .map_err(internal)?
        .map_err(|mut refusal| {
            if refusal.field.as_deref() == Some("/params/request_id") {
                refusal.field = Some("/params/secret_import/request_id".to_owned());
            }
            refusal
        })?;
    drop(values(shared, &named.decision).await?);
    issue_challenge(shared, presence::import_fingerprint(&named), value, now).await
}

/// Records a challenge bound to `fingerprint` and answers it, with no payload, since the
/// decision it binds appends no record.
pub(crate) async fn issue_challenge(
    shared: &Arc<Shared>,
    fingerprint: String,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    shared
        .with_store(move |store: &mut Store| {
            let expires_at = crate::presence_settings::challenge_expiry(store, now)?;
            store
                .issue_challenge(&ChallengeRow {
                    challenge: value.clone(),
                    decision_fingerprint: fingerprint.clone(),
                    issued_at: now,
                    expires_at,
                    consumed: false,
                    run_id: None,
                })
                .map_err(store_error)?;
            to_map(&DecisionChallengeResult {
                challenge: PresenceChallenge {
                    presence_assertion: PRESENCE_ASSERTION_VERSION,
                    challenge: value,
                    decision_fingerprint: fingerprint,
                    issued_at: to_time(now),
                    expires_at: to_time(expires_at),
                },
                payload: None,
                readmissions: None,
                child_admissions: None,
                reacknowledgments: None,
                setting_changes: None,
            })
        })
        .await
        .map_err(internal)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_protocol::decisions::SecretImportEntry;

    const FAKE: &str = "fake-value-7c1e";

    fn decision(file: &str, entries: Vec<SecretImportEntry>) -> SecretImportDecision {
        SecretImportDecision {
            file: file.to_owned(),
            entries,
        }
    }

    fn one(file: &str, key: &str, bytes: &[u8]) -> Result<String, Reason> {
        let decision = decision(file, vec![SecretImportEntry::key("fake_slot", key)]);
        first(extract(&decision, Ok(bytes)))
    }

    /// The refusal's message for one key entry that gives no value.
    fn refusal(file: &str, key: &str, bytes: &[u8]) -> String {
        let decision = decision(file, vec![SecretImportEntry::key("fake_slot", key)]);
        let extracted = extract(&decision, Ok(bytes));
        assert!(extracted.values.is_empty(), "{key} gave a value");
        let message = failed(&extracted.failures, extracted.detail.as_ref()).message;
        for fake in YAML_FAKES.iter().chain([&FAKE]) {
            assert!(!message.contains(fake), "a value reached a message");
        }
        message
    }

    /// Every fake value the YAML tests write into a file.
    const YAML_FAKES: [&str; 6] = [
        "pk-test-0000",
        "sk-test-0000",
        "pk-test-base-1111",
        "sk-test-block-2222",
        "pk-test-quoted-3333",
        "sk-test-nested-4444",
    ];

    fn first(extracted: Extracted) -> Result<String, Reason> {
        match (extracted.values.first(), extracted.failures.first()) {
            (Some((_, value)), _) => Ok(value.expose().to_owned()),
            (None, Some(failure)) => Err(failure.reason),
            (None, None) => panic!("an entry"),
        }
    }

    #[test]
    fn a_file_name_gives_its_format() {
        assert_eq!(format_of("/a/keys.json"), Format::Json);
        assert_eq!(format_of("~/keys.YAML"), Format::Yaml);
        assert_eq!(format_of("/a/keys.yml"), Format::Yaml);
        for env in ["/a/.env", "/a/.env.local", "/a/prod.env"] {
            assert_eq!(format_of(env), Format::Env, "{env}");
        }
        for whole in ["/a/token", "/a/.envrc", "/a/key.pem"] {
            assert_eq!(format_of(whole), Format::Whole, "{whole}");
        }
    }

    #[test]
    fn a_path_is_absolute_or_under_home_and_plain() {
        for good in ["/a/b.env", "~/Documents/keys.yaml", "/x"] {
            assert!(plain_path(good), "{good}");
        }
        for bad in [
            "",
            "a/b",
            "~",
            "~/",
            "~user/a",
            "/",
            "/a/../b",
            "/a/./b",
            "/a//b",
            "/a/b/",
            &format!("/{}", "a".repeat(1024)),
        ] {
            assert!(!plain_path(bad), "{bad}");
        }
        let home = Path::new("/Users/fake");
        assert_eq!(
            resolve("~/Documents/k.env", home),
            PathBuf::from("/Users/fake/Documents/k.env")
        );
        assert_eq!(resolve("/etc/k.env", home), PathBuf::from("/etc/k.env"));
    }

    #[test]
    fn json_and_yaml_take_a_key_path() {
        let json =
            format!(r#"{{"TOP": "{FAKE}", "a": {{"b": {{"c": "{FAKE}"}}}}, "n": 42, "t": true}}"#);
        assert_eq!(one("/k.json", "TOP", json.as_bytes()).unwrap(), FAKE);
        assert_eq!(one("/k.json", "a.b.c", json.as_bytes()).unwrap(), FAKE);
        assert_eq!(one("/k.json", "n", json.as_bytes()).unwrap(), "42");
        assert_eq!(one("/k.json", "t", json.as_bytes()).unwrap(), "true");
        let yaml = format!("TOP: {FAKE}\na:\n  b:\n    c: \"{FAKE}\"\nport: 42\nf: 1.5\n");
        assert_eq!(one("/k.yaml", "TOP", yaml.as_bytes()).unwrap(), FAKE);
        assert_eq!(one("/k.yaml", "a.b.c", yaml.as_bytes()).unwrap(), FAKE);
        assert_eq!(one("/k.yaml", "port", yaml.as_bytes()).unwrap(), "42");
        assert_eq!(one("/k.yaml", "f", yaml.as_bytes()).unwrap(), "1.5");
    }

    /// A config file as an application writes one: comments, a document start, anchors and
    /// aliases, merge keys, quoted, block and multi-line scalars, nested key paths and keys the
    /// command-file subset refuses, every value a fake one.
    const CONFIG: &str = r#"%YAML 1.2
---
# The service's settings.
defaults: &defaults
  public_key: pk-test-base-1111   # overridden below
  region: eu-west-1
  enabled: yes
langfuse:
  <<: *defaults
  public_key: "pk-test-0000"
  secret_key: 'sk-test-0000'
  host: ~
production:
  <<: [*defaults, {extra: 1}]
  nested:
    deeper:
      key: sk-test-nested-4444
block: |
  sk-test-block-2222
folded: >-
  pk-test-quoted
  -3333
escaped: "pk-test-\x71uoted-3333"
multi: pk-test
  -0000
pin: 0042
hex: 0x1F
version: 1.50
bool: True
same: *defaults
"quoted.key": pk-test-0000
!!str tagged: !!str sk-test-0000
vault: !vault |
  sk-test-0000
list: [pk-test-0000]
"#;

    #[test]
    fn yaml_reads_a_real_config_file_for_its_values() {
        let yaml = |key: &str| one("/config.yaml", key, CONFIG.as_bytes());
        assert_eq!(yaml("langfuse.public_key").unwrap(), "pk-test-0000");
        assert_eq!(yaml("langfuse.secret_key").unwrap(), "sk-test-0000");
        // Merged keys sit behind the mapping's own, and an alias stands for its anchor's node.
        assert_eq!(yaml("langfuse.region").unwrap(), "eu-west-1");
        assert_eq!(yaml("production.public_key").unwrap(), "pk-test-base-1111");
        assert_eq!(yaml("production.extra").unwrap(), "1");
        assert_eq!(yaml("same.public_key").unwrap(), "pk-test-base-1111");
        assert_eq!(
            yaml("production.nested.deeper.key").unwrap(),
            "sk-test-nested-4444"
        );
        // Block scalars after folding and chomping, quotes after escapes, plain text folded.
        assert_eq!(yaml("block").unwrap(), "sk-test-block-2222\n");
        assert_eq!(yaml("folded").unwrap(), "pk-test-quoted -3333");
        assert_eq!(yaml("escaped").unwrap(), "pk-test-quoted-3333");
        assert_eq!(yaml("multi").unwrap(), "pk-test -0000");
        // A plain scalar keeps the characters the file holds.
        assert_eq!(yaml("pin").unwrap(), "0042");
        assert_eq!(yaml("hex").unwrap(), "0x1F");
        assert_eq!(yaml("version").unwrap(), "1.50");
        assert_eq!(yaml("bool").unwrap(), "True");
        assert_eq!(yaml("langfuse.enabled").unwrap(), "yes");
        // A core-schema tag changes nothing; any other gives no value.
        assert_eq!(yaml("tagged").unwrap(), "sk-test-0000");
        assert_eq!(yaml("vault"), Err(Reason::ValueNotText));
        assert_eq!(yaml("langfuse.host"), Err(Reason::ValueEmpty));
        assert_eq!(yaml("list"), Err(Reason::ValueNotScalar));
        assert_eq!(yaml("langfuse"), Err(Reason::ValueNotScalar));
        // A key that holds a dot can't be named by a key path.
        assert_eq!(yaml("quoted.key"), Err(Reason::KeyNotFound));
    }

    #[test]
    fn yaml_null_forms_are_empty_and_quoted_ones_are_text() {
        let text = "a:\nb: ~\nc: null\nd: Null\ne: NULL\nf: \"~\"\ng: 'null'\nh: \"\"\n";
        for key in ["a", "b", "c", "d", "e", "h"] {
            assert_eq!(
                one("/k.yml", key, text.as_bytes()),
                Err(Reason::ValueEmpty),
                "{key}"
            );
        }
        assert_eq!(one("/k.yml", "f", text.as_bytes()).unwrap(), "~");
        assert_eq!(one("/k.yml", "g", text.as_bytes()).unwrap(), "null");
    }

    #[test]
    fn a_missing_key_is_named_by_the_request_s_key_path() {
        let message = refusal("/config.yaml", "langfuse.public", CONFIG.as_bytes());
        assert!(
            message.contains("has no \u{2018}public\u{2019} under \u{2018}langfuse\u{2019}"),
            "{message}"
        );
        let message = refusal("/config.yaml", "absent.public_key", CONFIG.as_bytes());
        assert!(
            message.contains("has no top-level \u{2018}absent\u{2019}"),
            "{message}"
        );
        let message = refusal("/config.yaml", "block.inner", CONFIG.as_bytes());
        assert!(
            message.contains("has no \u{2018}inner\u{2019} under \u{2018}block\u{2019}"),
            "{message}"
        );
        let message = refusal("/k.json", "a.b", br#"{"a": {"c": "pk-test-0000"}}"#);
        assert!(
            message.contains("has no \u{2018}b\u{2019} under \u{2018}a\u{2019}"),
            "{message}"
        );
        // An empty file holds no key.
        assert_eq!(
            one("/k.yaml", "a", b"# nothing\n"),
            Err(Reason::KeyNotFound)
        );
    }

    #[test]
    fn a_malformed_file_is_refused_with_its_line_and_column() {
        let text = "langfuse:\n  public_key: pk-test-0000\n  secret_key: \"sk-test-0000\n";
        let message = refusal("/config.yaml", "langfuse.public_key", text.as_bytes());
        assert!(
            message.contains("isn\u{2019}t valid YAML at line"),
            "{message}"
        );
        let text = "a: pk-test-0000\n  b: [sk-test-0000\n";
        let message = refusal("/config.yaml", "a", text.as_bytes());
        assert!(
            message.contains("isn\u{2019}t valid YAML at line 2"),
            "{message}"
        );
        let message = refusal(
            "/k.json",
            "a",
            b"{\n  \"a\": \"pk-test-0000\",\n  \"b\": \n}",
        );
        assert!(
            message.contains("isn\u{2019}t valid JSON at line 4, column 1"),
            "{message}"
        );
        let message = refusal("/k.yaml", "a", b"a: pk-test-0000\nb: \xff\n");
        assert!(
            message.contains("isn\u{2019}t valid YAML at line 2, column 4"),
            "{message}"
        );
    }

    #[test]
    fn yaml_constructs_the_import_refuses_are_named_with_their_place() {
        let refused = |text: &str| refusal("/k.yaml", "a", text.as_bytes());
        let message = refused("a: pk-test-0000\n---\nb: sk-test-0000\n");
        assert!(
            message.contains("a second YAML document, which starts at line 2, column 1"),
            "{message}"
        );
        let message = refused("a: pk-test-0000\na: sk-test-0000\n");
        assert!(
            message.contains("the same key twice, at line 2, column 1"),
            "{message}"
        );
        let message = refused("a: pk-test-0000\n\"a\": sk-test-0000\n");
        assert!(message.contains("the same key twice"), "{message}");
        let message = refused("b: pk-test-0000\na:\n  <<: sk-test-0000\n");
        assert!(
            message.contains("names something other than a mapping, at line 3, column 3"),
            "{message}"
        );
        let message = refused("a: &x [pk-test-0000, *x]\n");
        assert!(message.contains("a node that encloses it"), "{message}");
        // The top-level mapping is level 1, so 64 sequences inside it are one too many.
        let deep = format!("a: {}pk-test-0000{}\n", "[".repeat(64), "]".repeat(64));
        let message = refused(&deep);
        assert!(message.contains("deeper than 64 levels"), "{message}");
        let fits = format!("a: {}pk-test-0000{}\n", "[".repeat(63), "]".repeat(63));
        assert_eq!(
            one("/k.yaml", "a", fits.as_bytes()),
            Err(Reason::ValueNotScalar)
        );
        // Depth counts through an alias: 40 levels placed 30 deep nest 70.
        let through = format!(
            "x: &x {}pk-test-0000{}\na: {}*x{}\n",
            "[".repeat(39),
            "]".repeat(39),
            "[".repeat(29),
            "]".repeat(29)
        );
        let message = refused(&through);
        assert!(
            message.contains("deeper than 64 levels, at line 2"),
            "{message}"
        );
        let message = refusal("/k.yaml", "b", b"a: !Ref pk-test-0000\nb: !Ref [x]\n");
        assert!(
            message.contains("a YAML tag outside the core schema, at line 2, column 4"),
            "{message}"
        );
        let message = refusal("/k.yaml", "a.b", b"a: !Custom\n  b: pk-test-0000\n");
        assert!(message.contains("outside the core schema"), "{message}");
    }

    #[test]
    fn an_alias_bomb_is_refused() {
        let mut bomb = String::from("l0: &l0 [pk-test-0000, pk-test-0000, pk-test-0000]\n");
        for level in 1..20 {
            let previous = level - 1;
            bomb.push_str(&format!(
                "l{level}: &l{level} [*l{previous}, *l{previous}, *l{previous}, *l{previous}]\n"
            ));
        }
        let message = refusal("/bomb.yaml", "l0", bomb.as_bytes());
        assert!(
            message.contains("aliases expand to more than 1,000,000 nodes, at line 10"),
            "{message}"
        );
        // Aliases that stay within the bound are read.
        let fine = "base: &b {key: pk-test-0000}\nuse: *b\nagain: [*b, *b]\n";
        assert_eq!(
            one("/k.yaml", "use.key", fine.as_bytes()).unwrap(),
            "pk-test-0000"
        );
    }

    #[test]
    fn a_refused_import_s_message_holds_no_value() {
        let decision = decision(
            "/config.yaml",
            vec![
                SecretImportEntry::key("fake_one", "langfuse.absent"),
                SecretImportEntry::key("fake_two", "vault"),
            ],
        );
        let extracted = extract(&decision, Ok(CONFIG.as_bytes()));
        let refusal = failed(&extracted.failures, extracted.detail.as_ref());
        let shown = format!("{refusal:?} {}", refusal.message);
        for fake in YAML_FAKES {
            assert!(!shown.contains(fake), "a value reached the refusal");
        }
        assert!(
            refusal
                .message
                .contains("The other entry gave none either.")
        );
    }

    #[test]
    fn each_failure_has_its_reason() {
        let json =
            br#"{"list": [1], "map": {"x": "y"}, "empty": "", "null": null, "nul": "a\u0000b"}"#;
        assert_eq!(one("/k.json", "missing", json), Err(Reason::KeyNotFound));
        assert_eq!(one("/k.json", "list.0", json), Err(Reason::KeyNotFound));
        assert_eq!(one("/k.json", "list", json), Err(Reason::ValueNotScalar));
        assert_eq!(one("/k.json", "map", json), Err(Reason::ValueNotScalar));
        assert_eq!(one("/k.json", "empty", json), Err(Reason::ValueEmpty));
        assert_eq!(one("/k.json", "null", json), Err(Reason::ValueEmpty));
        assert_eq!(one("/k.json", "nul", json), Err(Reason::ValueNotText));
        assert_eq!(one("/k.json", "a", b"{"), Err(Reason::FormatUnparseable));
        assert_eq!(
            one("/k.yaml", "a", b"a: [1\n"),
            Err(Reason::FormatUnparseable)
        );
        assert_eq!(
            one("/k.env", "A", b"not an assignment\n"),
            Err(Reason::FormatUnparseable)
        );
        let big = format!(r#"{{"big": "{}"}}"#, "a".repeat(MAX_SECRET_BYTES + 1));
        assert_eq!(
            one("/k.json", "big", big.as_bytes()),
            Err(Reason::ValueTooLarge)
        );
        let at_bound = format!(r#"{{"big": "{}"}}"#, "a".repeat(MAX_SECRET_BYTES));
        assert!(one("/k.json", "big", at_bound.as_bytes()).is_ok());
    }

    #[test]
    fn env_handles_quotes_comments_and_export() {
        let text = format!(
            "# a comment\n\nPLAIN={FAKE}\nexport EXPORTED = {FAKE}  # trailing\n\
             DOUBLE=\"a \\\"b\\\" #c\\n\"\nSINGLE='a \\n #b'\nHASH=a#b\nEMPTY=\nTWICE=1\nTWICE=2\r\n"
        );
        let pairs = parse_env(&text).unwrap();
        let get = |name: &str| {
            pairs
                .iter()
                .rev()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(get("PLAIN").unwrap(), FAKE);
        assert_eq!(get("EXPORTED").unwrap(), FAKE);
        assert_eq!(get("DOUBLE").unwrap(), "a \"b\" #c\n");
        assert_eq!(get("SINGLE").unwrap(), "a \\n #b");
        assert_eq!(get("HASH").unwrap(), "a#b");
        assert_eq!(get("EMPTY").unwrap(), "");
        assert_eq!(get("TWICE").unwrap(), "2");
        for bad in ["A=\"open\n", "A='open\n", "1A=x\n", "A=\"x\" y\n", "=x\n"] {
            assert!(parse_env(bad).is_none(), "{bad:?}");
        }
        assert_eq!(
            one("/k.env", "EMPTY", text.as_bytes()),
            Err(Reason::ValueEmpty)
        );
    }

    #[test]
    fn the_whole_file_loses_one_trailing_line_ending() {
        let whole = |bytes: &[u8]| {
            let decision = decision("/token", vec![SecretImportEntry::whole_file("fake_slot")]);
            first(extract(&decision, Ok(bytes)))
        };
        assert_eq!(whole(format!("{FAKE}\n").as_bytes()).unwrap(), FAKE);
        assert_eq!(whole(format!("{FAKE}\r\n").as_bytes()).unwrap(), FAKE);
        assert_eq!(
            whole(format!("{FAKE}\n\n").as_bytes()).unwrap(),
            format!("{FAKE}\n")
        );
        assert_eq!(whole(b"\n"), Err(Reason::ValueEmpty));
        assert_eq!(whole(b"\xff\xfe"), Err(Reason::ValueNotText));
    }

    #[test]
    fn a_file_that_could_not_be_read_fails_every_entry() {
        let decision = decision(
            "/k.env",
            vec![
                SecretImportEntry::key("one", "A"),
                SecretImportEntry::whole_file("two"),
            ],
        );
        let extracted = extract(&decision, Err(Reason::FileMissing));
        assert!(extracted.values.is_empty());
        assert_eq!(
            extracted.failures,
            vec![
                SecretImportFailure {
                    entry: 0,
                    slot: "one".to_owned(),
                    reason: Reason::FileMissing
                },
                SecretImportFailure {
                    entry: 1,
                    slot: "two".to_owned(),
                    reason: Reason::FileMissing
                },
            ]
        );
    }

    #[test]
    fn a_good_entry_beside_a_failed_one_keeps_its_value() {
        let decision = decision(
            "/k.env",
            vec![
                SecretImportEntry::key("one", "MISSING"),
                SecretImportEntry::key("two", "PRESENT"),
            ],
        );
        let extracted = extract(&decision, Ok(format!("PRESENT={FAKE}\n").as_bytes()));
        assert_eq!(extracted.values.len(), 1);
        assert_eq!(extracted.values[0].0, 1);
        assert_eq!(extracted.values[0].1.expose(), FAKE);
        assert_eq!(extracted.failures[0].entry, 0);
        assert_eq!(extracted.failures[0].reason, Reason::KeyNotFound);
    }

    #[test]
    fn reading_refuses_a_missing_file_a_folder_and_a_large_file() {
        let dir =
            std::env::temp_dir().join(format!("overcoil-imports-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir.join("absent")), Err(Reason::FileMissing));
        assert_eq!(read(&dir), Err(Reason::FileUnreadable));
        let large = dir.join("large");
        std::fs::write(&large, vec![b'a'; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(read(&large), Err(Reason::FileTooLarge));
        let fits = dir.join("fits");
        std::fs::write(&fits, vec![b'a'; MAX_FILE_BYTES as usize]).unwrap();
        assert_eq!(read(&fits).unwrap().len(), MAX_FILE_BYTES as usize);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_shape_is_checked_without_the_file() {
        let field = |decision: &SecretImportDecision| {
            check(decision, "/params")
                .err()
                .and_then(|refusal| refusal.field)
        };
        let key = |slot: &str, key: &str| SecretImportEntry::key(slot, key);
        assert_eq!(field(&decision("/k.env", vec![key("a", "A")])), None);
        assert_eq!(
            field(&decision("k.env", vec![key("a", "A")])).as_deref(),
            Some("/params/file")
        );
        assert_eq!(
            field(&decision("/k.env", Vec::new())).as_deref(),
            Some("/params/entries")
        );
        let many = (0..17).map(|i| key(&format!("s{i}"), "A")).collect();
        assert_eq!(
            field(&decision("/k.env", many)).as_deref(),
            Some("/params/entries")
        );
        assert_eq!(
            field(&decision("/k.env", vec![key("Bad", "A")])).as_deref(),
            Some("/params/entries/0/slot")
        );
        assert_eq!(
            field(&decision("/k.env", vec![key("a", "A"), key("a", "B")])).as_deref(),
            Some("/params/entries/1/slot")
        );
        assert_eq!(
            field(&decision("/k.env", vec![key("a", "a.b")])).as_deref(),
            Some("/params/entries/0/key")
        );
        assert_eq!(
            field(&decision("/k.json", vec![key("a", "a..b")])).as_deref(),
            Some("/params/entries/0/key")
        );
        assert_eq!(
            field(&decision("/token", vec![key("a", "A")])).as_deref(),
            Some("/params/entries/0/key")
        );
        let both = SecretImportEntry {
            slot: "a".to_owned(),
            key: Some("A".to_owned()),
            whole_file: Some(true),
        };
        assert_eq!(
            field(&decision("/k.env", vec![both])).as_deref(),
            Some("/params/entries/0")
        );
        let neither = SecretImportEntry {
            slot: "a".to_owned(),
            key: None,
            whole_file: None,
        };
        assert_eq!(
            field(&decision("/k.env", vec![neither])).as_deref(),
            Some("/params/entries/0")
        );
        let false_whole = SecretImportEntry {
            slot: "a".to_owned(),
            key: None,
            whole_file: Some(false),
        };
        assert_eq!(
            field(&decision("/k.env", vec![false_whole])).as_deref(),
            Some("/params/entries/0/whole_file")
        );
    }
}
