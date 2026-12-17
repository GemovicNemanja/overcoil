//! An environment profile: `spec/environment/profile.schema.json`, the rules of
//! `spec/environment/profiles.md` that decide whether one may be saved, and the presets of
//! `spec/environment/presets.json`.
//!
//! [`validate`] is the one check a profile passes before it is stored or composed: the schema's
//! members, names, paths, values and bounds, then the protected names of
//! `spec/environment/protected-names.json`. A refusal names the offending value by JSON Pointer,
//! chosen as `spec/environment/fixtures/README.md` states, and never repeats a value.
//!
//! The presets are read from the embedded registry, never copied into constants, so a preset
//! changed there is shipped here without a code change. A registry that doesn't parse offers no
//! preset.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::protected;

/// The one profile format version this crate reads, carried in `overcoil_profile`.
pub const PROFILE_VERSION: u32 = 1;

/// The most directories `path_prepend` holds.
pub const MAX_PATH_PREPEND: usize = 16;
/// The most names `pass` holds.
pub const MAX_PASS: usize = 32;
/// The most variables `set` holds.
pub const MAX_SET: usize = 64;
/// The longest profile name, in characters.
pub const MAX_PROFILE_NAME: usize = 64;
/// The longest variable name, in characters.
pub const MAX_VARIABLE_NAME: usize = 128;
/// The longest path and the longest literal value, in characters.
pub const MAX_VALUE: usize = 4096;

const PRESETS_JSON: &str = include_str!("../../../spec/environment/presets.json");

/// The members a profile object holds, in the schema's `required` order.
const MEMBERS: [&str; 4] = ["overcoil_profile", "path_prepend", "pass", "set"];

/// A profile object, as stored and as `profile.show` carries it. Every member is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub overcoil_profile: u32,
    /// Directories added to `PATH` after the bundled Bash directory, in this order.
    pub path_prepend: Vec<String>,
    /// Names copied from the login-session snapshot when it holds them.
    pub pass: Vec<String>,
    /// Literal, non-secret values.
    pub set: BTreeMap<String, String>,
}

impl Profile {
    /// A profile that adds nothing, which is valid and still counts as granted.
    pub fn empty() -> Self {
        Self {
            overcoil_profile: PROFILE_VERSION,
            path_prepend: Vec::new(),
            pass: Vec::new(),
            set: BTreeMap::new(),
        }
    }
}

/// Why a profile can't be saved or composed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    /// The object breaks `profile.schema.json`; `field` points at the offending value.
    Invalid { field: String },
    /// `pass` or `set` offers a name `protected-names.json` protects; `entry` is the `name` of
    /// the registry entry that matched.
    Protected {
        field: String,
        name: String,
        entry: String,
    },
    /// The protected-name registry couldn't be read, so no name can be shown to be allowed.
    Registry(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid { field } => write!(f, "the profile is invalid at {field}"),
            Self::Protected { name, entry, .. } => {
                write!(f, "{name} is protected by the registry entry {entry}")
            }
            Self::Registry(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for ProfileError {}

fn invalid(field: impl Into<String>) -> ProfileError {
    ProfileError::Invalid {
        field: field.into(),
    }
}

/// Whether `name` is a profile name: `$defs/profile_name`, lowercase words joined by hyphens.
pub fn is_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_PROFILE_NAME
        && name.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// Whether `name` is an environment variable name: `$defs/variable_name`.
pub fn is_variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.chars().count() <= MAX_VARIABLE_NAME
        && bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_control(c: char) -> bool {
    c <= '\u{1f}' || c == '\u{7f}'
}

/// Whether `path` is a profile path: `$defs/profile_path`, an absolute path or one under `~/`,
/// with no empty, `.` or `..` segment, no trailing separator and no control character.
pub fn is_profile_path(path: &str) -> bool {
    let rest = if let Some(rest) = path.strip_prefix("~/") {
        rest
    } else if let Some(rest) = path.strip_prefix('/') {
        rest
    } else {
        return false;
    };
    path.chars().count() <= MAX_VALUE
        && !rest.is_empty()
        && rest.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && !segment.chars().any(is_control)
        })
}

/// Whether `value` is a literal a profile may hold: `$defs/literal_value`.
pub fn is_literal(value: &str) -> bool {
    value.chars().count() <= MAX_VALUE && !value.chars().any(is_control)
}

/// A `path_prepend` entry with a leading `~/` expanded against the login user's home directory;
/// any other entry as written.
pub fn expand(path: &str, home: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches('/')),
        None => path.to_owned(),
    }
}

fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// An array member of at most `max` distinct entries, each passing `valid`, as strings.
fn strings(
    object: &Map<String, Value>,
    member: &str,
    max: usize,
    valid: fn(&str) -> bool,
) -> Result<Vec<String>, ProfileError> {
    let field = format!("/{member}");
    let items = object
        .get(member)
        .and_then(Value::as_array)
        .ok_or_else(|| invalid(&field))?;
    if items.len() > max {
        return Err(invalid(&field));
    }
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        match item.as_str() {
            Some(text) if valid(text) => out.push(text.to_owned()),
            _ => return Err(invalid(format!("{field}/{index}"))),
        }
    }
    let mut distinct = out.clone();
    distinct.sort();
    distinct.dedup();
    if distinct.len() != out.len() {
        return Err(invalid(&field));
    }
    Ok(out)
}

/// Checks a profile object against `profile.schema.json` and the protected names, and returns it
/// when it may be saved.
pub fn validate(value: &Value) -> Result<Profile, ProfileError> {
    let object = value.as_object().ok_or_else(|| invalid(""))?;
    for member in MEMBERS {
        if !object.contains_key(member) {
            return Err(invalid(format!("/{member}")));
        }
    }
    if let Some(unknown) = object.keys().find(|key| !MEMBERS.contains(&key.as_str())) {
        return Err(invalid(format!("/{}", pointer_token(unknown))));
    }
    if object.get("overcoil_profile").and_then(Value::as_u64) != Some(u64::from(PROFILE_VERSION)) {
        return Err(invalid("/overcoil_profile"));
    }
    let path_prepend = strings(object, "path_prepend", MAX_PATH_PREPEND, is_profile_path)?;
    let pass = strings(object, "pass", MAX_PASS, is_variable_name)?;
    let set_object = object
        .get("set")
        .and_then(Value::as_object)
        .ok_or_else(|| invalid("/set"))?;
    if set_object.len() > MAX_SET {
        return Err(invalid("/set"));
    }
    let mut set = BTreeMap::new();
    for (name, value) in set_object {
        let field = format!("/set/{}", pointer_token(name));
        if !is_variable_name(name) {
            return Err(invalid(field));
        }
        match value.as_str() {
            Some(text) if is_literal(text) => {
                set.insert(name.clone(), text.to_owned());
            }
            _ => return Err(invalid(field)),
        }
    }
    let profile = Profile {
        overcoil_profile: PROFILE_VERSION,
        path_prepend,
        pass,
        set,
    };
    refuse_protected(&profile)?;
    Ok(profile)
}

/// Refuses a profile whose `pass` or `set` offers a protected name
/// (`spec/environment/profiles.md`).
pub fn refuse_protected(profile: &Profile) -> Result<(), ProfileError> {
    let offered = profile
        .pass
        .iter()
        .enumerate()
        .map(|(index, name)| (format!("/pass/{index}"), name))
        .chain(
            profile
                .set
                .keys()
                .map(|name| (format!("/set/{}", pointer_token(name)), name)),
        );
    for (field, name) in offered {
        let entry = protected::protecting(name)
            .map_err(|error| ProfileError::Registry(error.to_string()))?;
        if let Some(entry) = entry {
            return Err(ProfileError::Protected {
                field,
                name: name.clone(),
                entry: entry.name.clone(),
            });
        }
    }
    Ok(())
}

/// A profile Overcoil ships: a name and a profile object.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Preset {
    pub name: String,
    pub summary: String,
    pub profile: Profile,
}

#[derive(Deserialize)]
struct PresetRegistry {
    presets: Vec<Preset>,
}

/// The embedded preset registry didn't parse, or holds a preset that isn't a valid profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetError(pub String);

impl std::fmt::Display for PresetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the preset registry is unreadable: {}", self.0)
    }
}

impl std::error::Error for PresetError {}

/// Every preset, in the registry's order. Each one passed [`validate`] when the registry was
/// read; a registry holding one that doesn't is unreadable.
pub fn presets() -> Result<&'static [Preset], PresetError> {
    static REGISTRY: OnceLock<Result<Vec<Preset>, PresetError>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            let registry: PresetRegistry = serde_json::from_str(PRESETS_JSON)
                .map_err(|error| PresetError(error.to_string()))?;
            for preset in &registry.presets {
                if !is_profile_name(&preset.name) {
                    return Err(PresetError(format!(
                        "{} is not a profile name",
                        preset.name
                    )));
                }
                let value = serde_json::to_value(&preset.profile)
                    .map_err(|error| PresetError(error.to_string()))?;
                validate(&value)
                    .map_err(|error| PresetError(format!("{}: {error}", preset.name)))?;
            }
            Ok(registry.presets)
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(Clone::clone)
}

/// The preset with this name, or none.
pub fn preset(name: &str) -> Result<Option<&'static Preset>, PresetError> {
    Ok(presets()?.iter().find(|preset| preset.name == name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_paths_and_literals_follow_the_schema_patterns() {
        for good in ["homebrew", "local-bin", "a", "a1-b2"] {
            assert!(is_profile_name(good), "{good}");
        }
        let long = "a".repeat(65);
        for bad in ["", "Home", "a--b", "-a", "a-", "a_b", long.as_str()] {
            assert!(!is_profile_name(bad), "{bad}");
        }
        assert!(is_profile_name(&"a".repeat(64)));
        for good in ["_", "Ab9", "ssh_auth_sock"] {
            assert!(is_variable_name(good), "{good}");
        }
        let long = "A".repeat(129);
        for bad in ["", "1A", "A-B", "A B", long.as_str()] {
            assert!(!is_variable_name(bad), "{bad}");
        }
        assert!(is_variable_name(&"A".repeat(128)));
        for good in ["/a", "~/a", "/opt/~/b", "~/.local/bin", "/a/.b"] {
            assert!(is_profile_path(good), "{good}");
        }
        for bad in [
            "/", "~/", "~", "a", "//a", "/a//b", "/a/", "/a/./b", "/..", "~/..", "/a\tb",
        ] {
            assert!(!is_profile_path(bad), "{bad}");
        }
        assert!(is_literal(""));
        assert!(is_literal("caf\u{e9} $HOME ~"));
        assert!(!is_literal("a\u{7f}"));
        assert!(is_literal(&"x".repeat(4096)));
        assert!(!is_literal(&"x".repeat(4097)));
    }

    #[test]
    fn a_home_relative_entry_expands_and_nothing_else_does() {
        assert_eq!(expand("~/.local/bin", "/Users/t"), "/Users/t/.local/bin");
        assert_eq!(expand("~/.local/bin", "/Users/t/"), "/Users/t/.local/bin");
        assert_eq!(expand("/opt/~/bin", "/Users/t"), "/opt/~/bin");
    }

    #[test]
    fn a_protected_name_is_refused_with_its_pointer_and_entry() {
        // A name that isn't a variable name is the schema's refusal, before the registry is asked.
        let value = json!({
            "overcoil_profile": 1,
            "path_prepend": [],
            "pass": ["SSH_AUTH_SOCK", "BASH_FUNC_x%%"],
            "set": {}
        });
        assert_eq!(
            validate(&value),
            Err(ProfileError::Invalid {
                field: "/pass/1".to_owned()
            })
        );
        let value = json!({
            "overcoil_profile": 1,
            "path_prepend": [],
            "pass": ["SSH_AUTH_SOCK", "DYLD_LIBRARY_PATH"],
            "set": {}
        });
        assert_eq!(
            validate(&value),
            Err(ProfileError::Protected {
                field: "/pass/1".to_owned(),
                name: "DYLD_LIBRARY_PATH".to_owned(),
                entry: "DYLD_".to_owned(),
            })
        );
        let value = json!({
            "overcoil_profile": 1,
            "path_prepend": [],
            "pass": [],
            "set": {"LANG": "de_DE.UTF-8", "OC_WEEK": "1"}
        });
        assert_eq!(
            validate(&value),
            Err(ProfileError::Protected {
                field: "/set/OC_WEEK".to_owned(),
                name: "OC_WEEK".to_owned(),
                entry: "OC_".to_owned(),
            })
        );
    }

    #[test]
    fn bounds_hold_at_their_limit_and_fail_one_past_it() {
        let names: Vec<String> = (0..MAX_PASS).map(|i| format!("V{i}")).collect();
        let mut value =
            json!({"overcoil_profile": 1, "path_prepend": [], "pass": names, "set": {}});
        assert!(validate(&value).is_ok());
        value["pass"].as_array_mut().unwrap().push(json!("EXTRA"));
        assert_eq!(
            validate(&value),
            Err(ProfileError::Invalid {
                field: "/pass".to_owned()
            })
        );
        let set: Map<String, Value> = (0..MAX_SET)
            .map(|i| (format!("V{i}"), json!("x")))
            .collect();
        let mut value = json!({"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": set});
        assert!(validate(&value).is_ok());
        value["set"]["EXTRA"] = json!("x");
        assert_eq!(
            validate(&value),
            Err(ProfileError::Invalid {
                field: "/set".to_owned()
            })
        );
        assert_eq!(
            validate(&json!([])),
            Err(ProfileError::Invalid {
                field: String::new()
            })
        );
    }

    #[test]
    fn the_embedded_presets_parse_and_validate() {
        let presets = presets().unwrap();
        assert!(!presets.is_empty());
        assert_eq!(
            preset("ssh").unwrap().unwrap().profile.pass,
            ["SSH_AUTH_SOCK"]
        );
        assert_eq!(preset("no-such-preset").unwrap(), None);
        // The Claude Code presets turn the CLI's background update off for a run, so no run
        // replaces the installation another run is using.
        for name in ["claude-code", "claude-code-repo"] {
            let profile = &preset(name).unwrap().unwrap().profile;
            assert_eq!(profile.path_prepend, ["~/.local/bin"], "{name}");
            assert_eq!(
                profile.set.get("DISABLE_AUTOUPDATER").map(String::as_str),
                Some("1"),
                "{name}"
            );
        }
        let empty = json!({"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {}});
        assert_eq!(validate(&empty).unwrap(), Profile::empty());
    }
}
