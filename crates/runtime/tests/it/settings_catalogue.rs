//! The settings catalogue (`spec/storage/settings.json`, `spec/storage/eligibility-settings.json`,
//! `spec/storage/settings-file.md`): every
//! key is well formed, its default and the default the runtime uses today are values of its type,
//! `settings-file.schema.json` is the schema generated from it, the file setup would write from it
//! fits well inside the size limit with every line in 80 columns and reads with every key at its
//! default and no problem, the example file's global blocks are the catalogue's, the keys the
//! runtime honours are its keys, and no value that can't change is a key.

use std::collections::{BTreeMap, BTreeSet};

use overcoil_fixtures::words::straight_apostrophe;
use overcoil_fixtures::{spec_dir, spec_json, spec_text};
use overcoil_protocol::settings::SettingValue;
use overcoil_runtime::settings_file::resolve::{Known, Target, resolve};
use serde_json::{Map, Value, json};

/// The size limit of the settings file (`settings-file.md`, where it is).
const FILE_LIMIT: usize = 256 * 1024;

/// The line the comment block of every safety key ends with (`settings-file.md`, the comment
/// block).
const SAFETY_LINE: &str = "Safety: stricter applies when you save; looser waits for your Touch ID.";

/// The line that ends the block of a safety key whose stricter value deletes or revokes.
const SAFETY_PRESENCE_LINE: &str =
    "Safety: any change waits for your Touch ID, since a stricter value deletes or revokes.";

/// The keys whose stricter value deletes kept data or cuts off access, which the owner named:
/// each waits for Touch ID when tightened too (decision 0032).
const DELETE_OR_REVOKE: [&str; 6] = [
    "retention.run_payload_age_days",
    "retention.metadata_only",
    "retention.output_budget",
    "registered",
    "connected",
    "capabilities",
];

#[cfg(test)]
mod helpers {
    use super::*;

    /// The catalogue in force: version 1 with version 2's changes made.
    pub fn catalogue() -> Value {
        overcoil_protocol::settings::catalogue_document().unwrap()
    }

    pub fn keys(catalogue: &Value) -> &Vec<Value> {
        catalogue["keys"].as_array().unwrap()
    }

    pub fn text<'a>(value: &'a Value, member: &str) -> &'a str {
        value[member]
            .as_str()
            .unwrap_or_else(|| panic!("{member} of {value}"))
    }

    /// A size written as `<whole number> <unit>`, in bytes.
    pub fn size(written: &str) -> Option<u64> {
        let (number, unit) = written.split_once(' ')?;
        if number.is_empty() || number.starts_with('0') {
            return None;
        }
        let number: u64 = number.parse().ok()?;
        let unit = match unit {
            "B" => 1,
            "KiB" => 1 << 10,
            "MiB" => 1 << 20,
            "GiB" => 1 << 30,
            _ => return None,
        };
        number.checked_mul(unit)
    }

    fn clock(written: &str) -> bool {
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

    /// Whether `written` is a shortcut as `settings-file.md` spells it: modifiers each once in
    /// the order control, option, shift, command, at least one but shift, then its key.
    fn shortcut(written: &str) -> bool {
        let mut parts: Vec<&str> = written.split('+').collect();
        let Some(key) = parts.pop() else {
            return false;
        };
        let order = ["control", "option", "shift", "command"];
        let places: Option<Vec<usize>> = parts
            .iter()
            .map(|part| order.iter().position(|word| word == part))
            .collect();
        let Some(places) = places else {
            return false;
        };
        let keys: Vec<String> = ('a'..='z')
            .map(String::from)
            .chain((0..=9).map(|digit| digit.to_string()))
            .chain((1..=12).map(|number| format!("f{number}")))
            .chain(["space".to_owned()])
            .collect();
        places.windows(2).all(|pair| pair[0] < pair[1])
            && places.iter().any(|place| *place != 2)
            && keys.iter().any(|known| known == key)
    }

    /// Whether `value` is a value of `kind`, the catalogue's type of a key.
    pub fn valid(kind: &Value, value: &Value) -> bool {
        let none = kind["none"].as_bool().unwrap_or(false) && value.as_str() == Some("none");
        match text(kind, "type") {
            "boolean" => value.is_boolean(),
            "integer" => {
                none || value.as_i64().is_some_and(|number| {
                    kind["minimum"].as_i64().unwrap() <= number
                        && number <= kind["maximum"].as_i64().unwrap()
                })
            }
            "enum" => kind["values"].as_array().unwrap().contains(value),
            "size" => value.as_str().and_then(size).is_some_and(|bytes| {
                size(text(kind, "minimum")).unwrap() <= bytes
                    && bytes <= size(text(kind, "maximum")).unwrap()
            }),
            "list" => value.as_array().is_some_and(|items| {
                items.len() as u64 <= kind["max_items"].as_u64().unwrap()
                    && items.iter().all(Value::is_string)
                    && kind.get("values").is_none_or(|values| {
                        items
                            .iter()
                            .all(|item| values.as_array().unwrap().contains(item))
                    })
            }),
            "text" => value
                .as_str()
                .is_some_and(|written| written.len() as u64 <= kind["max_bytes"].as_u64().unwrap()),
            "clock_time" => value.as_str().is_some_and(clock),
            "time_range" => {
                none || value.as_str().is_some_and(|written| {
                    written
                        .split_once('-')
                        .is_some_and(|(from, to)| clock(from) && clock(to))
                })
            }
            "shortcut" => none || value.as_str().is_some_and(shortcut),
            other => panic!("unknown type {other}"),
        }
    }

    /// A value as the file writes it.
    pub fn written(value: &Value) -> String {
        match value {
            Value::String(written) => written.clone(),
            Value::Array(items) => format!(
                "[{}]",
                items.iter().map(written).collect::<Vec<_>>().join(", ")
            ),
            other => other.to_string(),
        }
    }

    /// A value as its line writes it: in double quotes when it starts with a digit, which the
    /// YAML subset would otherwise read as ambiguous (`spec/format/parsing.md`).
    pub fn line_value(value: &Value) -> String {
        match value {
            Value::String(text) if text.starts_with(|first: char| first.is_ascii_digit()) => {
                format!("\"{text}\"")
            }
            other => written(other),
        }
    }

    /// `words` as comment lines at `indent`, wrapped greedily so that no line is longer than 80
    /// characters unless one word is (`settings-file.md`, the comment block).
    pub fn wrap(words: &str, indent: usize) -> Vec<String> {
        let prefix = format!("{}# ", " ".repeat(indent));
        let mut lines = Vec::new();
        let mut line = prefix.clone();
        for word in words.split(' ') {
            let candidate = if line == prefix {
                format!("{line}{word}")
            } else {
                format!("{line} {word}")
            };
            if candidate.chars().count() > 80 && line != prefix {
                lines.push(line);
                line = format!("{prefix}{word}");
            } else {
                line = candidate;
            }
        }
        lines.push(line);
        lines
    }

    /// A key's comment block and its line at its default, at `indent`.
    pub fn block(key: &Value, indent: usize) -> Vec<String> {
        let comment = &key["comment"];
        let mut lines = wrap(text(comment, "what"), indent);
        lines.extend(wrap(
            &format!("Example: {}", text(comment, "example")),
            indent,
        ));
        lines.extend(wrap(
            &format!(
                "Default {}: {}",
                written(&key["default"]),
                text(comment, "why")
            ),
            indent,
        ));
        if text(key, "class") == "safety" {
            let line = if key["tighten_needs_presence"] == true {
                SAFETY_PRESENCE_LINE
            } else {
                SAFETY_LINE
            };
            lines.extend(wrap(line, indent));
        }
        lines
    }

    /// The file setup writes from the catalogue: the header of the example in
    /// `settings-file.md`, then every global key at its default with its block, each section in
    /// the catalogue's order.
    pub fn setup_file(catalogue: &Value, header: &str) -> String {
        let mut by_section: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
        for key in keys(catalogue) {
            if key["scopes"][0] == "global" {
                let name = text(key, "key");
                let section = name.split('.').next().unwrap();
                by_section.entry(section).or_default().push(key);
            }
        }
        let mut file = header.to_owned();
        for section in catalogue["sections"].as_array().unwrap() {
            let section = text(section, "section");
            file.push('\n');
            let section_keys = &by_section[section];
            if section_keys.len() == 1 && text(section_keys[0], "key") == section {
                file.push_str(&block(section_keys[0], 0).join("\n"));
                file.push_str(&format!(
                    "\n{section}: {}\n",
                    line_value(&section_keys[0]["default"])
                ));
                continue;
            }
            file.push_str(&format!("{section}:\n"));
            let mut groups: Vec<&str> = Vec::new();
            for key in section_keys {
                if key["default"].is_null() {
                    continue;
                }
                let path: Vec<&str> = text(key, "key").split('.').skip(1).collect();
                let (leaf, own_groups) = path.split_last().unwrap();
                let common = groups
                    .iter()
                    .zip(own_groups)
                    .take_while(|(written, own)| written == own)
                    .count();
                for (depth, group) in own_groups.iter().enumerate().skip(common) {
                    file.push_str(&format!("{}{group}:\n", " ".repeat(2 * (depth + 1))));
                }
                groups = own_groups.to_vec();
                let indent = 2 * path.len();
                file.push_str(&block(key, indent).join("\n"));
                file.push_str(&format!(
                    "\n{}{leaf}: {}\n",
                    " ".repeat(indent),
                    line_value(&key["default"])
                ));
            }
        }
        file
    }

    /// The schema of one key's value, from its catalogue type, with its meaning and the default
    /// the runtime uses today.
    fn value_schema(key: &Value) -> Value {
        let kind = &key["type"];
        let mut schema = match text(kind, "type") {
            "boolean" => json!({"type": "boolean"}),
            "integer" => {
                let range = json!({
                    "type": "integer",
                    "minimum": kind["minimum"],
                    "maximum": kind["maximum"]
                });
                if kind["none"] == true {
                    json!({"oneOf": [range, {"const": "none"}]})
                } else {
                    range
                }
            }
            "enum" => json!({"enum": kind["values"]}),
            "size" => json!({
                "$ref": "#/$defs/size",
                "$comment": format!(
                    "From {} to {}.",
                    text(kind, "minimum"),
                    text(kind, "maximum")
                )
            }),
            "list" => {
                let items = match kind.get("values") {
                    Some(values) => json!({"enum": values}),
                    None => {
                        let mut items = json!({"type": "string", "minLength": 1});
                        if kind["items"] == "path" {
                            items["pattern"] = json!("^(/|~/)");
                        }
                        items
                    }
                };
                json!({
                    "type": "array",
                    "maxItems": kind["max_items"],
                    "items": items
                })
            }
            "text" => json!({
                "type": "string",
                "maxLength": kind["max_bytes"],
                "$comment": format!("At most {} bytes in UTF-8.", kind["max_bytes"])
            }),
            "clock_time" => {
                json!({"$ref": "urn:overcoil:spec:scheduling:schedule:1#/$defs/clock_time"})
            }
            "time_range" => {
                if kind["none"] == true {
                    json!({"oneOf": [{"$ref": "#/$defs/time_range"}, {"const": "none"}]})
                } else {
                    json!({"$ref": "#/$defs/time_range"})
                }
            }
            "shortcut" => {
                if kind["none"] == true {
                    json!({"oneOf": [{"$ref": "#/$defs/shortcut"}, {"const": "none"}]})
                } else {
                    json!({"$ref": "#/$defs/shortcut"})
                }
            }
            other => panic!("unknown type {other}"),
        };
        schema["description"] = key["comment"]["what"].clone();
        let default = key.get("default_today").unwrap_or(&key["default"]);
        if !default.is_null() {
            schema["default"] = default.clone();
        }
        schema
    }

    /// Nested object schemas holding each of `keys` at its dotted path, `skip` leading names
    /// dropped, every leaf a reference to the key's definition.
    fn tree<'a>(keys: impl Iterator<Item = &'a Value>, skip: usize) -> Map<String, Value> {
        let mut properties = Map::new();
        for key in keys {
            let name = text(key, "key");
            let parts: Vec<&str> = name.split('.').skip(skip).collect();
            let mut at = &mut properties;
            for group in &parts[..parts.len() - 1] {
                let node = at.entry(group.to_string()).or_insert_with(
                    || json!({"type": "object", "additionalProperties": false, "properties": {}}),
                );
                at = node["properties"].as_object_mut().unwrap();
            }
            at.insert(
                parts[parts.len() - 1].to_owned(),
                json!({"$ref": format!("#/$defs/{name}")}),
            );
        }
        properties
    }

    /// `settings-file.schema.json` as the catalogue gives it: every key's definition under its
    /// dotted name, the top level's sections, and each scope's section holding at most 256
    /// entries of the keys that scope takes.
    pub fn schema(catalogue: &Value) -> Value {
        let mut definitions = Map::new();
        definitions.insert(
            "size".to_owned(),
            json!({
                "description": "A whole number with no leading zero, a space and B, KiB, MiB or GiB, written in double quotes since it starts with a digit.",
                "type": "string",
                "pattern": "^[1-9][0-9]* (B|KiB|MiB|GiB)$"
            }),
        );
        definitions.insert(
            "time_range".to_owned(),
            json!({
                "description": "HH:MM-HH:MM on a 24-hour clock, which may cross midnight, written in double quotes since it starts with a digit.",
                "type": "string",
                "pattern": "^([01][0-9]|2[0-3]):[0-5][0-9]-([01][0-9]|2[0-3]):[0-5][0-9]$"
            }),
        );
        let key = "([a-z0-9]|f([1-9]|1[0-2])|space)";
        definitions.insert(
            "shortcut".to_owned(),
            json!({
                "description": "A keyboard shortcut: the modifiers it holds, each once and in the order control, option, shift, command, each followed by +, then its key, a letter, a digit, f1 to f12 or space, all lowercase. It holds control, option or command.",
                "type": "string",
                "pattern": format!(
                    "^(control\\+(option\\+)?(shift\\+)?(command\\+)?|option\\+(shift\\+)?(command\\+)?|(shift\\+)?command\\+){key}$"
                )
            }),
        );
        for key in keys(catalogue) {
            definitions.insert(text(key, "key").to_owned(), value_schema(key));
        }
        let mut properties = tree(
            keys(catalogue)
                .iter()
                .filter(|key| key["scopes"][0] == "global"),
            0,
        );
        for scope in catalogue["scopes"].as_array().unwrap().iter().skip(1) {
            let name = text(scope, "scope");
            let section = text(scope, "section");
            let entry = format!("{name}_entry");
            let inner = tree(
                keys(catalogue)
                    .iter()
                    .filter(|key| key["scopes"].as_array().unwrap().contains(&json!(name))),
                0,
            );
            definitions.insert(
                entry.clone(),
                json!({
                    "description": format!("One entry of {section}, named by {}.", text(scope, "named_by").to_lowercase()),
                    "type": "object",
                    "additionalProperties": false,
                    "properties": inner
                }),
            );
            let mut member = json!({
                "type": "object",
                "maxProperties": 256,
                "additionalProperties": {"$ref": format!("#/$defs/{entry}")}
            });
            if name == "command" {
                member["propertyNames"] = json!({
                    "pattern": "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$"
                });
            }
            properties.insert(section.to_owned(), member);
        }
        json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$id": "urn:overcoil:spec:storage:settings-file:1",
            "title": "The settings file",
            "description": "~/Overcoil/overcoil.yaml as the YAML subset of spec/format/parsing.md resolves it, generated from the catalogue, settings.json: each key's definition, under its dotted name, holds its type, what it does and the default the runtime uses today. Every key is optional; what a line the schema refuses means is settings-file.md's.",
            "type": "object",
            "additionalProperties": false,
            "$defs": definitions,
            "properties": properties
        })
    }
}

use helpers::*;

/// Every key: a unique dotted path of `snake_case` names under a listed section, a class with the
/// way its scopes combine and, for a safety key alone, its strict direction; scopes in the
/// catalogue's order; a default and a default today of its type; three comment parts with no
/// straight apostrophe; and sources that exist.
#[test]
fn every_key_is_well_formed() {
    let catalogue = catalogue();
    let scopes: Vec<&str> = catalogue["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|scope| text(scope, "scope"))
        .collect();
    let sections: BTreeSet<&str> = catalogue["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|section| text(section, "section"))
        .collect();
    let mut seen = BTreeSet::new();
    for key in keys(&catalogue) {
        let name = text(key, "key");
        assert!(seen.insert(name), "{name} twice");
        for part in name.split('.') {
            assert!(
                part.starts_with(|first: char| first.is_ascii_lowercase())
                    && part
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{name}"
            );
        }
        let own: Vec<&str> = key["scopes"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_str)
            .map(Option::unwrap)
            .collect();
        assert!(!own.is_empty(), "{name}");
        let positions: Vec<usize> = own
            .iter()
            .map(|scope| scopes.iter().position(|known| known == scope).unwrap())
            .collect();
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]), "{name}");
        if own[0] == "global" {
            assert!(sections.contains(name.split('.').next().unwrap()), "{name}");
        } else {
            assert!(
                !name.contains('.'),
                "{name} appears only in a scope's entries"
            );
        }
        match (text(key, "class"), text(key, "combine")) {
            ("safety", "strictest") => {
                assert!(key["tighten_needs_presence"].is_boolean(), "{name}");
                assert!(
                    [
                        "lower",
                        "higher",
                        "true",
                        "false",
                        "add",
                        "remove",
                        "unchanged"
                    ]
                    .contains(&text(key, "strict")),
                    "{name}"
                )
            }
            ("preference", "most_specific" | "smallest") => {
                assert!(key.get("strict").is_none(), "{name}");
                assert!(key.get("tighten_needs_presence").is_none(), "{name}");
            }
            other => panic!("{name}: {other:?}"),
        }
        let kind = &key["type"];
        if key["default"].is_null() {
            // Only the agent, whose absence makes a hand-off ask, and the keys a scope's entry
            // states have none.
            assert!(
                own[0] != "global" || name == "agent.use",
                "{name} has no default"
            );
        } else {
            assert!(valid(kind, &key["default"]), "{name}: {}", key["default"]);
        }
        if let Some(today) = key.get("default_today") {
            // The default today may lie outside a range the catalogue narrowed around the new one.
            let today_valid = if kind["type"] == "integer" {
                today.is_i64()
            } else {
                valid(kind, today)
            };
            assert!(today_valid, "{name}: {today}");
            assert_ne!(today, &key["default"], "{name}");
            assert_eq!(key["needs_code"], true, "{name}");
        }
        for part in ["what", "example", "why"] {
            let words = text(&key["comment"], part);
            assert!(words.ends_with('.'), "{name} {part}");
            assert_eq!(straight_apostrophe(words), None, "{name} {part}");
        }
        for source in key["source"].as_array().unwrap() {
            let file = source.as_str().unwrap().split([' ', '#']).next().unwrap();
            let path = spec_dir().parent().unwrap().join(file);
            assert!(path.is_file(), "{name}: {file}");
        }
        assert!(key["needs_code"].is_boolean(), "{name}");
    }
    for section in &sections {
        assert!(
            keys(&catalogue)
                .iter()
                .any(|key| text(key, "key").split('.').next() == Some(section)),
            "{section} holds no key"
        );
    }
}

/// Every key the owner named whose stricter value deletes or revokes waits for Touch ID when
/// tightened, and so does every retention key whose stricter value removes what is kept.
#[test]
fn tightening_that_deletes_or_revokes_needs_presence() {
    let catalogue = catalogue();
    let by_name: BTreeMap<&str, &Value> = keys(&catalogue)
        .iter()
        .map(|key| (text(key, "key"), key))
        .collect();
    for name in DELETE_OR_REVOKE {
        assert_eq!(by_name[name]["tighten_needs_presence"], true, "{name}");
    }
    for name in [
        "retention.run_payload_count",
        "retention.artifact_expiry_days",
    ] {
        assert_eq!(by_name[name]["tighten_needs_presence"], true, "{name}");
    }
}

/// `settings-file.schema.json` is the schema the catalogue gives, so the keys the runtime reads and
/// the catalogue can't disagree. When they differ, the generated schema is written to
/// `target/tmp/settings-file.schema.json`, to put in its place once its difference is reviewed.
#[test]
fn the_schema_is_generated_from_the_catalogue() {
    let generated = schema(&catalogue());
    let committed = spec_json("storage/settings-file.schema.json").unwrap();
    if committed != generated {
        let out = spec_dir()
            .parent()
            .unwrap()
            .join("target/tmp/settings-file.schema.json");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let mut text = serde_json::to_string_pretty(&generated).unwrap();
        text.push('\n');
        std::fs::write(&out, text).unwrap();
        panic!(
            "spec/storage/settings-file.schema.json is not the catalogue's; the generated one is {}",
            out.display()
        );
    }
}

/// Each key the runtime honours today names a catalogue key, of the type its accessor reads.
#[test]
fn the_keys_the_runtime_honours_are_catalogue_keys() {
    use overcoil_runtime::settings_file::keys;
    let catalogue = catalogue();
    let by_name: BTreeMap<&str, &Value> = keys(&catalogue)
        .iter()
        .map(|key| (text(key, "key"), key))
        .collect();
    for name in keys::ALL {
        let key = by_name
            .get(name)
            .unwrap_or_else(|| panic!("{name} is no key"));
        let expected = match name {
            keys::AT_THE_SAME_TIME
            | keys::QUEUE_LIMIT
            | keys::STOP_GRACE_SECONDS
            | keys::PROBLEMS_KEEP_DAYS
            | keys::LOG_FILE_MEGABYTES
            | keys::LOG_FILES => "integer",
            keys::WHEN_SOMETHING_NEEDS_YOU
            | keys::KEEP_MAC_AWAKE
            | keys::DISABLE_CANCELS_RUNNING
            | keys::MENU_BAR_SHOW
            | keys::OPEN_AT_LOGIN
            | keys::DECISION_WINDOW_OPENS_ITSELF
            | keys::ASK_EACH_TIME => "boolean",
            keys::MENU_SHORTCUT => "shortcut",
            _ => "enum",
        };
        assert_eq!(key["type"]["type"], expected, "{name}");
        assert!(
            key["scopes"].as_array().unwrap().contains(&json!("global")),
            "{name}"
        );
    }
    for name in overcoil_runtime::settings_file::resolve::rule_keys() {
        assert!(by_name.contains_key(name), "{name}");
    }
}

/// The file setup writes from the catalogue, every global key at its default with its block, is
/// at most half the size limit, so overrides fit beside it, and no line is longer than 80
/// characters unless it is one word; the example file's global blocks are the catalogue's.
#[test]
fn the_whole_file_fits_and_the_example_is_the_catalogues() {
    let catalogue = catalogue();
    let document = spec_text("storage/settings-file.md").unwrap();
    let start = document.find("```yaml\n").unwrap() + "```yaml\n".len();
    let example = &document[start..start + document[start..].find("```").unwrap()];
    let header: String = example
        .lines()
        .take_while(|line| line.starts_with('#'))
        .map(|line| format!("{line}\n"))
        .collect();
    let file = setup_file(&catalogue, &header);
    assert!(
        file.len() <= FILE_LIMIT / 2,
        "{} bytes against {FILE_LIMIT}",
        file.len()
    );
    for line in file.lines() {
        let body = line.trim_start().trim_start_matches("# ");
        assert!(line.chars().count() <= 80 || !body.contains(' '), "{line}");
    }
    let by_name: BTreeMap<&str, &Value> = keys(&catalogue)
        .iter()
        .map(|key| (text(key, "key"), key))
        .collect();
    for name in [
        "notifications.when_a_run_finishes",
        "confirmations.lifetime_seconds",
    ] {
        let key = by_name[name];
        let leaf = name.rsplit('.').next().unwrap();
        let mut expected = block(key, 2).join("\n");
        expected.push_str(&format!("\n  {leaf}: {}\n", written(&key["default"])));
        assert!(example.contains(&expected), "{name}:\n{expected}");
        assert!(file.contains(&expected), "{name}");
    }
}

/// The file setup writes from the catalogue reads with no problem, every global key at its
/// default (`settings-file.md`, writes).
#[test]
fn the_whole_file_reads_with_every_key_at_its_default() {
    let catalogue = catalogue();
    let file = setup_file(&catalogue, "# Overcoil settings.\n");
    let read = resolve(file.as_bytes(), &Known::default(), None).unwrap();
    assert_eq!(read.problems, vec![]);
    for key in keys(&catalogue) {
        let name = text(key, "key");
        if key["scopes"][0] != "global" || key["default"].is_null() {
            continue;
        }
        let line = read
            .line(name, &Target::Global)
            .unwrap_or_else(|| panic!("{name} has no line"));
        let value = match &line.value {
            SettingValue::Size(bytes) => json!(overcoil_protocol::settings::written_size(*bytes)),
            other => other.to_json(),
        };
        assert_eq!(value, key["default"], "{name}");
    }
}

/// A value that can't change is no key, each is named once, with its value and its reason.
#[test]
fn fixed_values_are_no_keys() {
    let catalogue = catalogue();
    let names: BTreeSet<&str> = keys(&catalogue)
        .iter()
        .map(|key| text(key, "key"))
        .collect();
    let mut seen = BTreeSet::new();
    for fixed in catalogue["fixed"].as_array().unwrap() {
        let name = text(fixed, "name");
        assert!(seen.insert(name), "{name} twice");
        assert!(!names.contains(name), "{name} is a key");
        assert!(!text(fixed, "value").is_empty(), "{name}");
        let why = text(fixed, "why");
        assert!(why.ends_with('.'), "{name}");
        assert_eq!(straight_apostrophe(why), None, "{name}");
    }
}

/// These contexts exercise the same resolver as a real read, without a client, clock or store.
/// Each case names the identities known to the runtime by using them in a read.
#[test]
fn run_preferences_resolve_for_each_requester_and_report_bad_overrides() {
    use overcoil_fixtures::{Manifest, check_cases};
    use overcoil_runtime::settings_file::resolve::Context;

    let manifest = Manifest::load("storage", "preferences").unwrap();
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let expected = case.expected().ok_or("no expected")?;
        let reads = expected["reads"]
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("no reads")?;
        let names = |scope: &str| {
            reads
                .iter()
                .filter_map(|read| read["scope"][scope].as_str().map(str::to_owned))
                .collect()
        };
        let known = Known {
            commands: names("command"),
            folders: names("folder"),
            clients: names("client"),
            schedules: names("schedule"),
            ..Known::default()
        };
        let found = resolve(&bytes, &known, None).map_err(|e| format!("{e:?}"))?;
        let problems: Vec<_> = found
            .problems
            .iter()
            .map(|p| json!([p.member, p.line, p.reason]))
            .collect();
        if json!(problems) != expected["problems"] {
            return Err(format!(
                "found {problems:?}, expected {}",
                expected["problems"]
            ));
        }
        for read in reads {
            let scope = read["scope"].as_object().ok_or("no scope")?;
            let context = Context {
                command: scope.get("command").and_then(Value::as_str),
                folder: scope.get("folder").and_then(Value::as_str),
                client: scope.get("client").and_then(Value::as_str),
                schedule: scope.get("schedule").and_then(Value::as_str),
            };
            for (key, value) in read["values"]
                .as_object()
                .filter(|v| !v.is_empty())
                .ok_or("no values")?
            {
                let got = found.value(key, &context).map(|v| v.to_json());
                if got.as_ref() != Some(value) {
                    return Err(format!(
                        "{key} for {scope:?}: got {got:?}, expected {value}"
                    ));
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

/// A preference cannot be retired while a runtime accessor or a validation rule uses it.
/// Each unfinished key must account for its consumers, or have a run context to prove.
#[test]
fn the_catalogue_distinguishes_unused_keys_from_partial_and_scoped_uses() {
    use overcoil_runtime::settings_file::{keys::ALL, resolve::rule_keys};

    let manifest = overcoil_fixtures::Manifest::load("storage", "preferences").unwrap();
    let mut exercised = BTreeSet::new();
    for case in &manifest.cases {
        for read in case.expected().unwrap()["reads"].as_array().unwrap() {
            exercised.extend(
                read["values"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str),
            );
        }
    }
    for key in keys(&catalogue()) {
        let name = text(key, "key");
        if key["needs_code"] != true {
            assert!(
                key.get("retire").is_none() && key.get("limited_to").is_none(),
                "{name}"
            );
            continue;
        }
        let accessor = ALL.contains(&name);
        let rule = rule_keys().any(|k| k == name);
        match (key.get("retire"), key.get("limited_to")) {
            (Some(_), None) => {
                let reason = text(key, "retire");
                assert!(reason.ends_with('.') && reason.len() > 1, "{name}");
                assert_eq!(key["class"], "preference", "{name}");
                assert!(!accessor && !rule && !exercised.contains(name), "{name}");
            }
            (None, Some(scope)) if scope == "global" => {
                assert!(
                    accessor && key["scopes"][0] == "global" && key["scopes"][1].is_string(),
                    "{name}"
                );
            }
            (None, Some(scope)) if scope == "validation" => assert!(rule && !accessor, "{name}"),
            (None, None) => assert!(exercised.contains(name), "missing a read for {name}"),
            _ => panic!("ambiguous retirement for {name}"),
        }
    }
}
