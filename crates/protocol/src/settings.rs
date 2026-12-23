//! The settings catalogue of `spec/storage/settings.json` with the changes of
//! `spec/storage/eligibility-settings.json`: every key of the settings file with its class, how
//! values from several scopes combine, its type, default and scopes, and the values a key's type
//! allows (`spec/storage/settings-file.md`).
//!
//! The catalogue is embedded and read where it applies, never copied into constants. Nothing here
//! reads the file or decides what a value means for a run; [`Kind::parse`] only says whether a
//! value is one the key's type allows, and which.

use std::cmp::Ordering;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value as Json;

use crate::string_enum;

const CATALOGUE_JSON: &str = include_str!("../../../spec/storage/settings.json");

/// Version 2 of the catalogue, as the changes it makes to version 1 (`settings-file.md`,
/// eligibility upgrade).
const CHANGES_JSON: &str = include_str!("../../../spec/storage/eligibility-settings.json");

/// The largest settings file the runtime reads (`settings-file.md`, where it is).
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

/// The most entries one scope section holds (`settings-file.md`, a broken file).
pub const MAX_SCOPE_ENTRIES: usize = 256;

string_enum! {
    /// Whether a key is a preference, which applies on save, or a safety key, whose value in the
    /// file is a proposal the signed chain decides.
    pub enum Class {
        Preference = "preference",
        Safety = "safety",
    }
}

string_enum! {
    /// How the values of several scopes give the value in force (`settings-file.md`,
    /// precedence).
    pub enum Combine {
        MostSpecific = "most_specific",
        Smallest = "smallest",
        Strictest = "strictest",
    }
}

string_enum! {
    /// The direction in which a safety key's value is stricter.
    pub enum Strict {
        Lower = "lower",
        Higher = "higher",
        True = "true",
        False = "false",
        Add = "add",
        Remove = "remove",
        Unchanged = "unchanged",
    }
}

string_enum! {
    /// Where a key may be set: the file's top level, or one command's, folder's, client's or
    /// schedule's entry. The order is the catalogue's, which is also the order a preference's
    /// value is looked for after the command's.
    pub enum Scope {
        Global = "global",
        Command = "command",
        Folder = "folder",
        Client = "client",
        Schedule = "schedule",
    }
}

impl Scope {
    /// The section of the file that holds this scope's entries; none for the top level.
    pub fn section(self) -> Option<&'static str> {
        match self {
            Self::Global => None,
            Self::Command => Some("commands"),
            Self::Folder => Some("folders"),
            Self::Client => Some("clients"),
            Self::Schedule => Some("schedules"),
        }
    }

    /// The scope whose entries `section` holds.
    pub fn of_section(section: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|scope| scope.section() == Some(section))
    }
}

/// What a key's value may be, as the catalogue's `type` says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Boolean,
    Integer {
        minimum: i64,
        maximum: i64,
        /// Whether the word `none` is a value too.
        #[serde(default)]
        none: bool,
    },
    Enum {
        values: Vec<String>,
    },
    /// A whole number, a space and `B`, `KiB`, `MiB` or `GiB`.
    Size {
        minimum: String,
        maximum: String,
    },
    /// A YAML sequence of strings; `items` names what each one is, and `values`, when given,
    /// every string an item may be. A `path` item is a folder written as an absolute path or as
    /// one starting `~/` for the home folder.
    List {
        items: String,
        max_items: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        values: Option<Vec<String>>,
    },
    Text {
        max_bytes: usize,
    },
    /// One local time on the same clock as a range.
    ClockTime,
    /// `HH:MM-HH:MM` on a 24-hour clock, which may cross midnight.
    TimeRange {
        #[serde(default)]
        none: bool,
    },
    /// A keyboard shortcut as [`Shortcut::parse`] reads it.
    Shortcut {
        #[serde(default)]
        none: bool,
    },
}

/// The key a [`Shortcut`] presses with its modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShortcutKey {
    /// A letter, `a` to `z`, lowercase.
    Letter(char),
    /// A digit, 0 to 9.
    Digit(u8),
    /// A function key, f1 to f12 as the file writes it.
    Function(u8),
    Space,
}

/// A keyboard shortcut as the settings file writes it (`settings-file.md`, values): its modifiers
/// each once, in the order macOS's menus show them, `control`, `option`, `shift` and `command`,
/// each followed by `+`, then its key: a letter `a` to `z`, a digit, `f1` to `f12` or `space`, all
/// lowercase. At least one of control, option and command is held, so the shortcut never takes a
/// key the person types into another app. `option+command+o` is Option-Command-O. One shortcut
/// has one spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
    pub key: ShortcutKey,
}

impl Shortcut {
    /// The modifiers' words, in the order a shortcut writes them.
    const MODIFIERS: [&'static str; 4] = ["control", "option", "shift", "command"];

    /// The shortcut `written` spells; none for anything else.
    pub fn parse(written: &str) -> Option<Self> {
        let mut parts: Vec<&str> = written.split('+').collect();
        let key = parts.pop()?;
        // Each modifier at most once, in its place in the order.
        let mut held = [false; 4];
        let mut next = 0;
        for part in parts {
            let at = Self::MODIFIERS[next..]
                .iter()
                .position(|word| *word == part)?
                + next;
            held[at] = true;
            next = at + 1;
        }
        let [control, option, shift, command] = held;
        if !(control || option || command) {
            return None;
        }
        let key = match key.as_bytes() {
            [letter @ b'a'..=b'z'] => ShortcutKey::Letter(char::from(*letter)),
            [digit @ b'0'..=b'9'] => ShortcutKey::Digit(digit - b'0'),
            _ if key == "space" => ShortcutKey::Space,
            _ => {
                let number = key.strip_prefix('f')?;
                if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let number: u8 = number.parse().ok()?;
                if !(1..=12).contains(&number) {
                    return None;
                }
                ShortcutKey::Function(number)
            }
        };
        Some(Self {
            control,
            option,
            shift,
            command,
            key,
        })
    }

    /// The shortcut as the file writes it, the one spelling [`parse`](Self::parse) reads.
    pub fn written(&self) -> String {
        let held = [self.control, self.option, self.shift, self.command];
        let mut written = String::new();
        for (word, on) in Self::MODIFIERS.iter().zip(held) {
            if on {
                written.push_str(word);
                written.push('+');
            }
        }
        match self.key {
            ShortcutKey::Letter(letter) => written.push(letter),
            ShortcutKey::Digit(digit) => written.push_str(&digit.to_string()),
            ShortcutKey::Function(number) => written.push_str(&format!("f{number}")),
            ShortcutKey::Space => written.push_str("space"),
        }
        written
    }
}

/// One value of a key, as its type reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    Bool(bool),
    Integer(i64),
    /// A size, in bytes.
    Size(u64),
    /// An enumeration's value, a text or a time range, as written.
    Text(String),
    /// The word `none`, where the type allows it.
    None,
    List(Vec<String>),
}

impl SettingValue {
    /// The value as the file writes it and as JSON carries it: a size in its largest whole unit.
    pub fn to_json(&self) -> Json {
        match self {
            Self::Bool(value) => Json::Bool(*value),
            Self::Integer(value) => Json::from(*value),
            Self::Size(bytes) => Json::String(written_size(*bytes)),
            Self::Text(text) => Json::String(text.clone()),
            Self::None => Json::String("none".to_owned()),
            Self::List(items) => Json::Array(items.iter().cloned().map(Json::String).collect()),
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Self::Integer(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The order of two values of one bounded type, a cap's: `none`, no bound at all, is the
    /// largest. None for values no order compares.
    pub fn compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Integer(a), Self::Integer(b)) => Some(a.cmp(b)),
            (Self::Size(a), Self::Size(b)) => Some(a.cmp(b)),
            (Self::None, Self::None) => Some(Ordering::Equal),
            (Self::None, Self::Integer(_) | Self::Size(_)) => Some(Ordering::Greater),
            (Self::Integer(_) | Self::Size(_), Self::None) => Some(Ordering::Less),
            _ => None,
        }
    }
}

/// The bytes a size names: a whole number with no leading zero, a space and `B`, `KiB`, `MiB` or
/// `GiB`; none for anything else.
pub fn parse_size(written: &str) -> Option<u64> {
    let (number, unit) = written.split_once(' ')?;
    if number.is_empty() || number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let number: u64 = number.parse().ok()?;
    let unit: u64 = match unit {
        "B" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        _ => return None,
    };
    number.checked_mul(unit)
}

/// A size in its largest unit that divides it whole, as the file writes it.
pub fn written_size(bytes: u64) -> String {
    for (unit, size) in [("GiB", 1u64 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if bytes != 0 && bytes.is_multiple_of(size) {
            return format!("{} {unit}", bytes / size);
        }
    }
    format!("{bytes} B")
}

/// Whether `written` is `HH:MM` on a 24-hour clock.
fn is_clock(written: &str) -> bool {
    let Some((hours, minutes)) = written.split_once(':') else {
        return false;
    };
    hours.len() == 2
        && minutes.len() == 2
        && hours.bytes().all(|b| b.is_ascii_digit())
        && minutes.bytes().all(|b| b.is_ascii_digit())
        && hours.parse::<u8>().is_ok_and(|hours| hours < 24)
        && minutes.parse::<u8>().is_ok_and(|minutes| minutes < 60)
}

impl Kind {
    /// The value `value` is when the type allows it; none when the type refuses it: a wrong
    /// type, a number out of range or not whole, a word not among the values, a list or text
    /// over its bound. A number with no fractional part is a whole number, so `4.0` is 4.
    pub fn parse(&self, value: &Json) -> Option<SettingValue> {
        let none = |allowed: bool| allowed && value.as_str() == Some("none");
        match self {
            Self::Boolean => value.as_bool().map(SettingValue::Bool),
            Self::Integer {
                minimum,
                maximum,
                none: allows_none,
            } => {
                if none(*allows_none) {
                    return Some(SettingValue::None);
                }
                let whole = match value {
                    Json::Number(number) => number.as_i64().or_else(|| {
                        number
                            .as_f64()
                            .filter(|float| float.fract() == 0.0 && float.abs() < 9.0e15)
                            .map(|float| float as i64)
                    }),
                    _ => None,
                }?;
                (*minimum..=*maximum)
                    .contains(&whole)
                    .then_some(SettingValue::Integer(whole))
            }
            Self::Enum { values } => {
                let word = value.as_str()?;
                values
                    .iter()
                    .any(|allowed| allowed == word)
                    .then(|| SettingValue::Text(word.to_owned()))
            }
            Self::Size { minimum, maximum } => {
                let bytes = parse_size(value.as_str()?)?;
                let (low, high) = (parse_size(minimum)?, parse_size(maximum)?);
                (low..=high)
                    .contains(&bytes)
                    .then_some(SettingValue::Size(bytes))
            }
            Self::List {
                items: kind,
                max_items,
                values,
            } => {
                let items = value.as_array()?;
                if items.len() > *max_items {
                    return None;
                }
                let path = kind == "path";
                let allowed = |item: &&str| {
                    !item.is_empty()
                        && (!path || item.starts_with('/') || item.starts_with("~/"))
                        && values
                            .as_ref()
                            .is_none_or(|values| values.iter().any(|value| value == item))
                };
                items
                    .iter()
                    .map(|item| item.as_str().filter(allowed).map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                    .map(SettingValue::List)
            }
            Self::Text { max_bytes } => value
                .as_str()
                .filter(|text| text.len() <= *max_bytes)
                .map(|text| SettingValue::Text(text.to_owned())),
            Self::ClockTime => value
                .as_str()
                .filter(|written| is_clock(written))
                .map(|written| SettingValue::Text(written.to_owned())),
            Self::TimeRange { none: allows_none } => {
                if none(*allows_none) {
                    return Some(SettingValue::None);
                }
                let written = value.as_str()?;
                let (from, to) = written.split_once('-')?;
                (is_clock(from) && is_clock(to)).then(|| SettingValue::Text(written.to_owned()))
            }
            Self::Shortcut { none: allows_none } => {
                if none(*allows_none) {
                    return Some(SettingValue::None);
                }
                let written = value.as_str()?;
                Shortcut::parse(written).map(|_| SettingValue::Text(written.to_owned()))
            }
        }
    }
}

/// The shortcut `menu_bar.shortcut` names, `option+command+o`, when the file gives none.
pub const MENU_SHORTCUT_DEFAULT: Shortcut = Shortcut {
    control: false,
    option: true,
    shift: false,
    command: true,
    key: ShortcutKey::Letter('o'),
};

/// A shortcut, or none when the file turns it off, as JSON carries it: the shortcut's one
/// spelling, or the word `none`.
pub mod shortcut_or_none {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use super::Shortcut;

    pub fn serialize<S: Serializer>(value: &Option<Shortcut>, out: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(shortcut) => out.serialize_str(&shortcut.written()),
            None => out.serialize_str("none"),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Shortcut>, D::Error> {
        let written = String::deserialize(input)?;
        if written == "none" {
            return Ok(None);
        }
        Shortcut::parse(&written)
            .map(Some)
            .ok_or_else(|| D::Error::custom(format!("not a shortcut: {written}")))
    }
}

/// The three parts of the comment block the runtime writes above a key.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Comment {
    pub what: String,
    pub example: String,
    pub why: String,
}

/// One key of the catalogue.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Key {
    /// The dotted path, such as `runs.at_the_same_time`.
    pub key: String,
    pub class: Class,
    pub combine: Combine,
    /// A safety key's direction; none for a preference.
    #[serde(default)]
    pub strict: Option<Strict>,
    /// Whether a stricter value waits for Touch ID too, since it deletes kept data or cuts off
    /// access.
    #[serde(default)]
    pub tighten_needs_presence: bool,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Null for a key with no default, such as `agent.use` or a scope entry's own keys.
    pub default: Json,
    /// The value the runtime uses until the catalogue's default is built.
    #[serde(default)]
    pub default_today: Option<Json>,
    pub scopes: Vec<Scope>,
    /// Whether the runtime reads the key but doesn't yet honour it as the catalogue says.
    pub needs_code: bool,
    /// Whether nothing reads the key, so the runtime adds no line for it. A line the person
    /// writes is still valid.
    #[serde(default)]
    pub unread: bool,
    pub comment: Comment,
    #[serde(default)]
    pub source: Vec<String>,
}

impl Key {
    /// The value the runtime uses while no line or record gives one: `default_today` while the
    /// catalogue's default isn't built, else the default; none for a key with neither.
    pub fn default_in_force(&self) -> Option<SettingValue> {
        let default = self.default_today.as_ref().unwrap_or(&self.default);
        if default.is_null() {
            return None;
        }
        self.kind.parse(default)
    }

    /// Whether the key may be set in `scope`.
    pub fn takes(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope)
    }

    /// The section the key belongs to: its first name.
    pub fn section(&self) -> &str {
        self.key.split('.').next().unwrap_or(&self.key)
    }
}

/// One section of the file, in the catalogue's order.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Section {
    pub section: String,
    pub holds: String,
}

/// A value that can't safely change, which the file never holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Fixed {
    pub name: String,
    pub value: String,
    pub why: String,
}

/// The catalogue.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Catalogue {
    pub sections: Vec<Section>,
    pub keys: Vec<Key>,
    pub fixed: Vec<Fixed>,
    /// Each key an earlier version of the catalogue defined otherwise, as it defined it: the
    /// comment and default an earlier release wrote, which the upgrade recognizes.
    #[serde(default)]
    pub earlier: Vec<Key>,
    /// The names of the earlier keys no longer offered. A value signed for one keeps the meaning
    /// `retired` gives it.
    #[serde(default)]
    pub retired: Vec<String>,
}

impl Catalogue {
    /// The key named `name`.
    pub fn key(&self, name: &str) -> Option<&Key> {
        self.keys.iter().find(|key| key.key == name)
    }

    /// The key `name` as the catalogue's earlier version defined it, for a key that changed since.
    pub fn earlier(&self, name: &str) -> Option<&Key> {
        self.earlier.iter().find(|key| key.key == name)
    }

    /// The key `name` as its earlier version defined it, when it is no longer offered.
    pub fn retired(&self, name: &str) -> Option<&Key> {
        self.retired
            .iter()
            .any(|retired| retired == name)
            .then(|| self.earlier(name))
            .flatten()
    }

    /// Whether `path` names a section or a group of keys: a proper prefix of some key's dotted
    /// path.
    pub fn is_group(&self, path: &str) -> bool {
        self.keys.iter().any(|key| {
            key.key
                .strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('.'))
        })
    }
}

/// The embedded catalogue, parsed once. The file is the contract's own, checked into the
/// repository; one that doesn't parse is a build defect, which the tests catch, and reads as a
/// catalogue of no keys, so every line is reported and nothing in the file applies.
pub fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| parse_catalogue().unwrap_or_default())
}

/// The embedded catalogue, or why it doesn't parse.
pub fn parse_catalogue() -> Result<Catalogue, String> {
    serde_json::from_value(catalogue_document()?).map_err(|e| format!("settings.json: {e}"))
}

/// The catalogue in force as one document: version 1 with version 2's changes made
/// (`settings-file.md`, eligibility upgrade). Each key the changes list takes the place of its
/// earlier definition, the keys version 1 lacks stand with them, the retired keys and the rules
/// `fixed_removed` names are left out, and `earlier` and `retired` hold what was replaced.
pub fn catalogue_document() -> Result<Json, String> {
    let read = |name: &str, text: &str| {
        serde_json::from_str::<Json>(text).map_err(|e| format!("{name}: {e}"))
    };
    let mut catalogue = read("settings.json", CATALOGUE_JSON)?;
    let changes = read("eligibility-settings.json", CHANGES_JSON)?;
    let list = |value: &Json, member: &str| -> Result<Vec<Json>, String> {
        value
            .get(member)
            .and_then(Json::as_array)
            .cloned()
            .ok_or_else(|| format!("{member} is no list"))
    };
    let named = |entry: &Json, member: &str| -> Option<String> {
        entry.get(member).and_then(Json::as_str).map(str::to_owned)
    };
    let changed = list(&changes, "keys")?;
    let retired: Vec<String> = list(&changes, "retired")?
        .iter()
        .filter_map(|entry| named(entry, "key"))
        .collect();
    let replaced: Vec<String> = changed
        .iter()
        .filter_map(|entry| named(entry, "key"))
        .chain(retired.iter().cloned())
        .collect();
    let (earlier, mut keys): (Vec<Json>, Vec<Json>) = list(&catalogue, "keys")?
        .into_iter()
        .partition(|entry| named(entry, "key").is_some_and(|name| replaced.contains(&name)));
    let place = list(&catalogue, "keys")?
        .iter()
        .position(|entry| named(entry, "key").is_some_and(|name| replaced.contains(&name)))
        .unwrap_or(keys.len());
    keys.splice(place..place, changed);
    let removed = list(&changes, "fixed_removed")?;
    let mut fixed: Vec<Json> = list(&catalogue, "fixed")?
        .into_iter()
        .filter(|entry| entry.get("name").is_none_or(|name| !removed.contains(name)))
        .collect();
    fixed.extend(list(&changes, "fixed")?);
    let document = catalogue
        .as_object_mut()
        .ok_or("settings.json is no object")?;
    document.insert("keys".to_owned(), Json::Array(keys));
    document.insert("fixed".to_owned(), Json::Array(fixed));
    document.insert("earlier".to_owned(), Json::Array(earlier));
    document.insert("retired".to_owned(), Json::from(retired));
    if let Some(version) = changes.get("settings_catalogue") {
        document.insert("settings_catalogue".to_owned(), version.clone());
    }
    Ok(catalogue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_embedded_catalogue_parses_with_every_key() {
        let catalogue = parse_catalogue().unwrap();
        assert_eq!(catalogue, *super::catalogue());
        assert!(catalogue.key("runs.at_the_same_time").is_some());
        assert!(catalogue.is_group("approval.needed_when"));
        assert!(catalogue.is_group("runs"));
        assert!(!catalogue.is_group("runs.at_the_same_time"));
        assert!(!catalogue.is_group("run"));
        // Version 2's changes are made: the one choice is a key, the earlier defaults are kept to
        // recognize what an earlier release wrote, and the retired key is no key.
        for name in ["access", "secret", "schedule", "button", "always"] {
            let key = catalogue
                .key(&format!("approval.needed_when.{name}"))
                .unwrap();
            assert_eq!(key.default, json!(false), "{name}");
        }
        let secret = catalogue.earlier("approval.needed_when.secret").unwrap();
        assert_eq!(secret.default, json!(true));
        let retired = "approval.needed_when.risk_confirm";
        assert!(catalogue.key(retired).is_none());
        assert_eq!(catalogue.retired(retired).unwrap().default, json!(false));
        assert!(catalogue.retired("approval.needed_when.secret").is_none());
        for key in &catalogue.keys {
            assert_eq!(
                key.strict.is_some(),
                key.class == Class::Safety,
                "{}",
                key.key
            );
            if !key.default.is_null() {
                assert!(key.kind.parse(&key.default).is_some(), "{}", key.key);
            }
        }
    }

    #[test]
    fn sizes_read_and_write_in_whole_units() {
        assert_eq!(parse_size("256 KiB"), Some(256 * 1024));
        assert_eq!(parse_size("1 GiB"), Some(1 << 30));
        assert_eq!(parse_size("12 B"), Some(12));
        for refused in [
            "0 KiB", "01 KiB", "1KiB", "1 kib", "1.5 MiB", "-1 MiB", "1  MiB", "",
        ] {
            assert_eq!(parse_size(refused), None, "{refused}");
        }
        assert_eq!(written_size(256 * 1024), "256 KiB");
        assert_eq!(written_size(1 << 30), "1 GiB");
        assert_eq!(written_size(1536), "1536 B");
        assert_eq!(written_size(0), "0 B");
    }

    #[test]
    fn each_type_takes_its_values_and_refuses_the_rest() {
        let integer = Kind::Integer {
            minimum: 1,
            maximum: 8,
            none: false,
        };
        assert_eq!(integer.parse(&json!(4)), Some(SettingValue::Integer(4)));
        assert_eq!(integer.parse(&json!(4.0)), Some(SettingValue::Integer(4)));
        for refused in [json!(9), json!(0), json!(2.5), json!("3"), json!("none")] {
            assert_eq!(integer.parse(&refused), None, "{refused}");
        }
        let capped = Kind::Integer {
            minimum: 1,
            maximum: 3600,
            none: true,
        };
        assert_eq!(capped.parse(&json!("none")), Some(SettingValue::None));
        let size = Kind::Size {
            minimum: "16 KiB".to_owned(),
            maximum: "1 MiB".to_owned(),
        };
        assert_eq!(
            size.parse(&json!("1024 KiB")),
            Some(SettingValue::Size(1 << 20))
        );
        assert_eq!(size.parse(&json!("2 MiB")), None);
        assert_eq!(size.parse(&json!("8 KiB")), None);
        let list = Kind::List {
            items: "name".to_owned(),
            max_items: 2,
            values: None,
        };
        assert_eq!(
            list.parse(&json!(["a", "b"])),
            Some(SettingValue::List(vec!["a".to_owned(), "b".to_owned()]))
        );
        assert_eq!(list.parse(&json!(["a", "b", "c"])), None);
        assert_eq!(list.parse(&json!(["a", 1])), None);
        assert_eq!(list.parse(&json!([""])), None);
        // A list whose items are named takes only those names.
        let named = Kind::List {
            items: "decision".to_owned(),
            max_items: 2,
            values: Some(vec!["archive".to_owned(), "disable".to_owned()]),
        };
        assert_eq!(
            named.parse(&json!(["disable"])),
            Some(SettingValue::List(vec!["disable".to_owned()]))
        );
        assert_eq!(named.parse(&json!(["disable", "archiv"])), None);
        let folders = Kind::List {
            items: "path".to_owned(),
            max_items: 4,
            values: None,
        };
        assert_eq!(
            folders.parse(&json!(["~/Work/clients", "/srv/data"])),
            Some(SettingValue::List(vec![
                "~/Work/clients".to_owned(),
                "/srv/data".to_owned()
            ]))
        );
        for refused in ["Work/clients", "~", "~other/x", "./x", ""] {
            assert_eq!(
                folders.parse(&json!(["/srv/data", refused])),
                None,
                "{refused}"
            );
        }
        let text = Kind::Text { max_bytes: 4 };
        assert_eq!(
            text.parse(&json!("ab")),
            Some(SettingValue::Text("ab".to_owned()))
        );
        // Bytes, not characters: two of these are four bytes and three are six.
        assert!(text.parse(&json!("\u{e9}\u{e9}")).is_some());
        assert_eq!(text.parse(&json!("\u{e9}\u{e9}\u{e9}")), None);
        for time in ["00:00", "08:00", "23:59"] {
            assert_eq!(
                Kind::ClockTime.parse(&json!(time)),
                Some(SettingValue::Text(time.to_owned()))
            );
        }
        for refused in ["24:00", "09:60", "9:00", "+1:00", "09:00-10:00", "none"] {
            assert_eq!(Kind::ClockTime.parse(&json!(refused)), None, "{refused}");
        }
        assert_eq!(Kind::ClockTime.parse(&json!(800)), None);
        let range = Kind::TimeRange { none: true };
        assert!(range.parse(&json!("22:00-07:00")).is_some());
        assert_eq!(range.parse(&json!("none")), Some(SettingValue::None));
        for refused in [
            "24:00-07:00",
            "22:60-07:00",
            "2:00-07:00",
            "22:00",
            "22:00-07:00-08:00",
        ] {
            assert_eq!(range.parse(&json!(refused)), None, "{refused}");
        }
        let words = Kind::Enum {
            values: vec!["all".to_owned(), "none".to_owned()],
        };
        assert_eq!(
            words.parse(&json!("none")),
            Some(SettingValue::Text("none".to_owned()))
        );
        assert_eq!(words.parse(&json!("All")), None);
        assert_eq!(Kind::Boolean.parse(&json!("true")), None);
    }

    #[test]
    fn a_shortcut_has_one_spelling() {
        let menu = Shortcut::parse("option+command+o").unwrap();
        assert_eq!(
            menu,
            Shortcut {
                control: false,
                option: true,
                shift: false,
                command: true,
                key: ShortcutKey::Letter('o'),
            }
        );
        for written in [
            "option+command+o",
            "control+o",
            "command+1",
            "control+option+shift+command+z",
            "shift+command+f12",
            "control+f1",
            "option+space",
        ] {
            let shortcut = Shortcut::parse(written).unwrap();
            assert_eq!(shortcut.written(), written);
        }
        assert_eq!(
            Shortcut::parse("command+f10").map(|s| s.key),
            Some(ShortcutKey::Function(10))
        );
        assert_eq!(
            Shortcut::parse("command+0").map(|s| s.key),
            Some(ShortcutKey::Digit(0))
        );
        for refused in [
            // Out of order, twice, or a modifier with no key.
            "command+option+o",
            "option+option+o",
            "option+command",
            // No modifier but shift, which would take a key typed into another app.
            "o",
            "shift+o",
            "shift+f5",
            // Not lowercase, or not a key the type names.
            "Option+Command+O",
            "option+command+O",
            "option+command+Space",
            "option+command+f0",
            "option+command+f13",
            "option+command+f01",
            "option+command+tab",
            "option+command+",
            "option+command+oo",
            "option++o",
            "cmd+o",
            "alt+command+o",
            " option+command+o",
            "option + command + o",
            "",
            "none",
        ] {
            assert_eq!(Shortcut::parse(refused), None, "{refused}");
        }
        let kind = Kind::Shortcut { none: true };
        assert_eq!(
            kind.parse(&json!("option+command+o")),
            Some(SettingValue::Text("option+command+o".to_owned()))
        );
        assert_eq!(kind.parse(&json!("none")), Some(SettingValue::None));
        assert_eq!(kind.parse(&json!("command+option+o")), None);
        assert_eq!(kind.parse(&json!(true)), None);
        assert_eq!(Kind::Shortcut { none: false }.parse(&json!("none")), None);
    }

    #[test]
    fn none_is_the_largest_cap() {
        assert_eq!(
            SettingValue::None.compare(&SettingValue::Integer(i64::MAX)),
            Some(Ordering::Greater)
        );
        assert_eq!(
            SettingValue::Integer(2).compare(&SettingValue::Integer(3)),
            Some(Ordering::Less)
        );
        assert_eq!(
            SettingValue::Bool(true).compare(&SettingValue::Bool(false)),
            None
        );
    }
}
