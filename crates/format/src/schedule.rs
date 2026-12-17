//! The file's `schedule` (`spec/format/parsing.md`, the schedule): its entries' shapes, whose
//! value grammar is the scheduling area's (`spec/scheduling/schedule.schema.json`), the schema
//! applied to them with spans, the rules that relate them to the other members, and the
//! canonical member (`spec/format/digests.md`, the schedule).
//!
//! The scheduling area's proposal and schedule object take the same `timing`, `missed`,
//! `overlap` and saved inputs, so the protocol reads these shapes from here rather than
//! declaring them twice.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;

use crate::diagnostic::DiagnosticCode;
use crate::string_enum;
use crate::validate::{StringRule, Validator, pointer};
use crate::yaml::{Entry, Node, Value};

string_enum! {
    /// A day of the week in a weekly timing.
    pub enum Weekday {
        Monday = "monday",
        Tuesday = "tuesday",
        Wednesday = "wednesday",
        Thursday = "thursday",
        Friday = "friday",
        Saturday = "saturday",
        Sunday = "sunday",
    }
}

/// When a schedule is due.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields)]
pub enum Timing {
    #[serde(rename = "once")]
    Once {
        /// A local date and time with no offset, resolved in `time_zone`.
        local: String,
        time_zone: String,
    },
    #[serde(rename = "interval")]
    Interval {
        /// A UTC instant on a whole second.
        anchor: String,
        every_seconds: u64,
    },
    #[serde(rename = "daily")]
    Daily {
        /// Local times of day, `HH:MM`.
        times: Vec<String>,
        time_zone: String,
    },
    #[serde(rename = "weekly")]
    Weekly {
        days: Vec<Weekday>,
        times: Vec<String>,
        time_zone: String,
    },
}

/// What happens to an occurrence the runtime couldn't run on time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "policy", deny_unknown_fields)]
pub enum Missed {
    #[serde(rename = "skip")]
    Skip,
    #[serde(rename = "run_latest")]
    RunLatest { max_lateness_seconds: u64 },
}

string_enum! {
    /// What an occurrence does while a run of the schedule's command is still ahead of it
    /// (`spec/scheduling/occurrences.md`, overlap): `block` claims it and the conflict check
    /// refuses its run, `skip_quietly` skips or blocks it with reason `overlap` and raises
    /// nothing. A schedule blocks unless it says otherwise.
    #[derive(Default)]
    pub enum Overlap {
        #[default]
        Block = "block",
        SkipQuietly = "skip_quietly",
    }
}

impl Overlap {
    /// Whether this is the default, which a schedule object leaves out so a schedule that never
    /// chose otherwise reads as it did before the member existed.
    pub fn is_block(&self) -> bool {
        *self == Self::Block
    }
}

/// A saved input: a string, an integer or a boolean, or a `json` parameter's JSON value itself,
/// which binding checks against the declaration. Sensitive parameters have no saved form, so a
/// commitment never appears here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SavedValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
    Json(JsonValue),
}

impl SavedValue {
    /// The value as JSON, as a version 2 declaration binds it.
    pub fn to_json(&self) -> JsonValue {
        match self {
            Self::Text(text) => JsonValue::String(text.clone()),
            Self::Integer(number) => JsonValue::from(*number),
            Self::Boolean(flag) => JsonValue::Bool(*flag),
            Self::Json(value) => value.clone(),
        }
    }
}

/// Saved inputs by parameter name.
pub type SavedInputs = BTreeMap<String, SavedValue>;

/// One entry of the file's `schedule`, as written: a schedule proposal's members but
/// `overcoil_schedule`. The members a file may leave out are `Option`s; the methods give the
/// value in force.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleEntry {
    pub timing: Timing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<SavedInputs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed: Option<Missed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<Overlap>,
}

impl ScheduleEntry {
    /// The saved inputs: those written, or none.
    pub fn inputs_in_force(&self) -> SavedInputs {
        self.inputs.clone().unwrap_or_default()
    }

    /// The missed-run policy: the one written, or `skip`.
    pub fn missed_in_force(&self) -> Missed {
        self.missed.clone().unwrap_or(Missed::Skip)
    }

    /// The overlap choice: the one written, or `block`.
    pub fn overlap_in_force(&self) -> Overlap {
        self.overlap.unwrap_or_default()
    }

    /// The entry as the canonical form holds it: `timing` as written, and `inputs`, `missed`
    /// and `overlap` with their defaults materialized.
    pub fn canonical(&self) -> CanonicalScheduleEntry {
        CanonicalScheduleEntry {
            inputs: self.inputs_in_force(),
            missed: self.missed_in_force(),
            overlap: self.overlap_in_force(),
            timing: self.timing.clone(),
        }
    }
}

/// One entry of the canonical form's `schedule` (`spec/format/canonical.schema.json`), its
/// members declared in the byte order of their names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalScheduleEntry {
    pub inputs: SavedInputs,
    pub missed: Missed,
    pub overlap: Overlap,
    pub timing: Timing,
}

/// The canonical form's `schedule` member of a file's entries, or none when it has none.
pub(crate) fn canonical(entries: Option<&[ScheduleEntry]>) -> Option<Vec<CanonicalScheduleEntry>> {
    entries.map(|entries| entries.iter().map(ScheduleEntry::canonical).collect())
}

/// The largest number of entries a `schedule` holds.
const MAX_ENTRIES: usize = 16;
const ENTRY_MEMBERS: &[&str] = &["timing", "inputs", "missed", "overlap"];
const TIMING_KINDS: &[&str] = &["once", "interval", "daily", "weekly"];
const MISSED_POLICIES: &[&str] = &["skip", "run_latest"];
const OVERLAPS: &[&str] = &["block", "skip_quietly"];
const WEEKDAYS: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
/// A duration's bounds: longer than the 60-second grace period, at most 366 days.
const MIN_DURATION: i64 = 61;
const MAX_DURATION: i64 = 31_622_400;

/// The members each timing kind takes, every one of them required.
fn timing_members(kind: &str) -> &'static [&'static str] {
    match kind {
        "once" => &["kind", "local", "time_zone"],
        "interval" => &["kind", "anchor", "every_seconds"],
        "daily" => &["kind", "times", "time_zone"],
        _ => &["kind", "days", "times", "time_zone"],
    }
}

fn digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0_u32, |total, &byte| {
        byte.is_ascii_digit()
            .then(|| total * 10 + u32::from(byte - b'0'))
    })
}

/// `HH:MM`, from 00:00 to 23:59.
fn is_clock_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 5
        && bytes.get(2) == Some(&b':')
        && digits(bytes.get(..2).unwrap_or_default()).is_some_and(|hour| hour <= 23)
        && digits(bytes.get(3..).unwrap_or_default()).is_some_and(|minute| minute <= 59)
}

/// `YYYY-MM-DDTHH:MM:SS`, with a month from 01 to 12, a day from 01 to 31 and the clock to the
/// second, as the schema's pattern has it.
fn is_local_date_time(text: &str) -> bool {
    let bytes = text.as_bytes();
    let part = |from: usize, to: usize| digits(bytes.get(from..to).unwrap_or_default());
    bytes.len() == 19
        && bytes.get(4) == Some(&b'-')
        && bytes.get(7) == Some(&b'-')
        && bytes.get(10) == Some(&b'T')
        && bytes.get(13) == Some(&b':')
        && bytes.get(16) == Some(&b':')
        && part(0, 4).is_some()
        && part(5, 7).is_some_and(|month| (1..=12).contains(&month))
        && part(8, 10).is_some_and(|day| (1..=31).contains(&day))
        && part(11, 13).is_some_and(|hour| hour <= 23)
        && part(14, 16).is_some_and(|minute| minute <= 59)
        && part(17, 19).is_some_and(|second| second <= 59)
}

/// A local date and time followed by `Z`: a UTC instant on a whole second.
fn is_instant(text: &str) -> bool {
    text.strip_suffix('Z').is_some_and(is_local_date_time)
}

/// An IANA zone identifier's shape: `^[A-Za-z][A-Za-z0-9_+-]*(/[A-Za-z0-9_+-]+)*$`.
fn is_time_zone(text: &str) -> bool {
    let tail = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+' | b'-');
    let mut segments = text.split('/');
    let first = segments.next().unwrap_or_default().as_bytes();
    first.first().is_some_and(u8::is_ascii_alphabetic)
        && first.iter().copied().all(tail)
        && segments.all(|segment| !segment.is_empty() && segment.bytes().all(tail))
}

/// What the schema pass learned about one entry, for the rules between members.
pub(crate) struct EntryInputs<'n> {
    /// The entry's pointer, `/schedule/<index>`.
    pub field: String,
    pub entry: &'n Node,
    /// The entry's `inputs`, when it is a mapping whose every key and value passed the schema.
    pub inputs: Option<&'n Node>,
    /// Whether the entry leaves `inputs` out.
    pub absent: bool,
}

impl Validator {
    /// The schema of the `schedule` member: a list of one to 16 entries, each a mapping with a
    /// `timing` and, optionally, `inputs`, `missed` and `overlap` in the scheduling area's
    /// grammar. Returns what the rules between members read, or none when the list itself
    /// fails.
    pub(crate) fn schedule<'n>(
        &mut self,
        node: &'n Node,
        field: &str,
    ) -> Option<Vec<EntryInputs<'n>>> {
        let items = self.sequence(node, field)?;
        if !self.count(node, items.len(), field, 1, MAX_ENTRIES) {
            return None;
        }
        let mut entries = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let entry_field = format!("{field}/{index}");
            if let Some(entry) = self.schedule_entry(item, &entry_field) {
                entries.push(entry);
            }
        }
        Some(entries)
    }

    fn schedule_entry<'n>(&mut self, node: &'n Node, field: &str) -> Option<EntryInputs<'n>> {
        let members = self.mapping(node, field)?;
        self.members(
            members,
            ENTRY_MEMBERS,
            &["timing"],
            field,
            node.span,
            "A schedule holds timing, inputs, missed and overlap.",
        );
        let mut inputs = None;
        for entry in members {
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "timing" => self.timing(value, &member_field),
                "missed" => self.missed(value, &member_field),
                "overlap" => self.enumeration(value, &member_field, OVERLAPS),
                "inputs" if self.saved_inputs(value, &member_field) => inputs = Some(value),
                _ => {}
            }
        }
        Some(EntryInputs {
            field: field.to_owned(),
            entry: node,
            inputs,
            absent: Self::member(members, "inputs").is_none(),
        })
    }

    /// A tagged mapping: its `tag` is required and one of `tags`, and only then are its other
    /// members checked, against the subschema the tag picks, as a flow assertion's `check` is
    /// (`spec/format/diagnostics.md`, stages).
    fn tagged<'n>(
        &mut self,
        node: &'n Node,
        field: &str,
        tag: &str,
        tags: &[&str],
    ) -> Option<(&'n str, &'n [Entry])> {
        let members = self.mapping(node, field)?;
        let tag_field = pointer(field, tag);
        let Some(tag_node) = Self::member(members, tag) else {
            self.report(
                DiagnosticCode::FieldMissing,
                node.span,
                &tag_field,
                format!("`{tag}` is required: {}.", tags.join(", ")),
            );
            return None;
        };
        let text = self.string(tag_node, &tag_field, &StringRule::any())?;
        if !tags.contains(&text) {
            self.report(
                DiagnosticCode::ValueNotAllowed,
                tag_node.span,
                &tag_field,
                format!("`{text}` isn\u{2019}t one of {}.", tags.join(", ")),
            );
            return None;
        }
        Some((text, members))
    }

    fn timing(&mut self, node: &Node, field: &str) {
        let Some((kind, members)) = self.tagged(node, field, "kind", TIMING_KINDS) else {
            return;
        };
        let known = timing_members(kind);
        self.members(
            members,
            known,
            known,
            field,
            node.span,
            &format!("A {kind} timing holds {}.", known.join(", ")),
        );
        for entry in members {
            if !known.contains(&entry.key.as_str()) {
                continue;
            }
            let value = &entry.value;
            let member_field = pointer(field, &entry.key);
            match entry.key.as_str() {
                "local" => {
                    self.string(
                        value,
                        &member_field,
                        &StringRule {
                            pattern: Some((
                                is_local_date_time,
                                "A local date and time is written \"YYYY-MM-DDTHH:MM:SS\", quoted, with no offset.",
                            )),
                            ..StringRule::any()
                        },
                    );
                }
                "anchor" => {
                    self.string(
                        value,
                        &member_field,
                        &StringRule {
                            pattern: Some((
                                is_instant,
                                "An anchor is a UTC instant written \"YYYY-MM-DDTHH:MM:SSZ\", quoted.",
                            )),
                            ..StringRule::any()
                        },
                    );
                }
                "time_zone" => {
                    self.string(
                        value,
                        &member_field,
                        &StringRule {
                            min: 1,
                            max: Some(64),
                            pattern: Some((
                                is_time_zone,
                                "A time zone is an IANA identifier, such as Europe/Belgrade.",
                            )),
                            ..StringRule::any()
                        },
                    );
                }
                "every_seconds" => self.duration(value, &member_field),
                "times" => self.times(value, &member_field),
                "days" => self.days(value, &member_field),
                _ => {}
            }
        }
    }

    fn duration(&mut self, node: &Node, field: &str) {
        if let Some(seconds) = self.integer(node, field) {
            self.range(node, seconds, field, MIN_DURATION, MAX_DURATION);
        }
    }

    fn times(&mut self, node: &Node, field: &str) {
        let Some(items) = self.sequence(node, field) else {
            return;
        };
        if !self.count(node, items.len(), field, 1, 24) {
            return;
        }
        self.unique(items, field);
        for (index, item) in items.iter().enumerate() {
            self.string(
                item,
                &format!("{field}/{index}"),
                &StringRule {
                    pattern: Some((
                        is_clock_time,
                        "A time of day is written \"HH:MM\", quoted, from 00:00 to 23:59.",
                    )),
                    ..StringRule::any()
                },
            );
        }
    }

    fn days(&mut self, node: &Node, field: &str) {
        let Some(items) = self.sequence(node, field) else {
            return;
        };
        if !self.count(node, items.len(), field, 1, 7) {
            return;
        }
        self.unique(items, field);
        for (index, item) in items.iter().enumerate() {
            self.enumeration(item, &format!("{field}/{index}"), WEEKDAYS);
        }
    }

    fn missed(&mut self, node: &Node, field: &str) {
        let Some((policy, members)) = self.tagged(node, field, "policy", MISSED_POLICIES) else {
            return;
        };
        let known: &[&str] = if policy == "skip" {
            &["policy"]
        } else {
            &["policy", "max_lateness_seconds"]
        };
        self.members(
            members,
            known,
            known,
            field,
            node.span,
            &format!("A {policy} policy holds {}.", known.join(", ")),
        );
        if let Some(lateness) = Self::member(members, "max_lateness_seconds")
            && known.contains(&"max_lateness_seconds")
        {
            self.duration(lateness, &pointer(field, "max_lateness_seconds"));
        }
    }

    /// Saved inputs: names a parameter could have, each with a value of a form an input takes.
    /// True when every key and value passed.
    fn saved_inputs(&mut self, node: &Node, field: &str) -> bool {
        let Some(members) = self.mapping(node, field) else {
            return false;
        };
        let before = self.diagnostics.len();
        for entry in members {
            let member_field = pointer(field, &entry.key);
            if !crate::validate::is_parameter_name(&entry.key) {
                self.report(
                    DiagnosticCode::ValueFormat,
                    entry.key_span,
                    &member_field,
                    "An input is named as a parameter is: lowercase letters, digits and underscores, starting with a letter, at most 48 long.".to_owned(),
                );
                continue;
            }
            self.saved_value(&entry.value, &member_field, true);
        }
        self.diagnostics.len() == before
    }

    /// A saved value is a string, an integer, a boolean, a list or a mapping, never null at its
    /// top, and every number in it is an integer.
    fn saved_value(&mut self, node: &Node, field: &str, top: bool) {
        match &node.value {
            Value::Null if top => self.field_type(
                node,
                field,
                "a string, an integer, true or false, a list or a mapping",
            ),
            Value::Number(_) => self.field_type(node, field, "an integer"),
            Value::Sequence(items) => {
                for (index, item) in items.iter().enumerate() {
                    self.saved_value(item, &format!("{field}/{index}"), false);
                }
            }
            Value::Mapping(members) => {
                for member in members {
                    self.saved_value(&member.value, &pointer(field, &member.key), false);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_grammar_predicates_hold_at_their_edges() {
        for (text, valid) in [
            ("00:00", true),
            ("23:59", true),
            ("24:00", false),
            ("09:60", false),
            ("9:00", false),
            ("09:00:00", false),
            ("0a:00", false),
        ] {
            assert_eq!(is_clock_time(text), valid, "{text}");
        }
        for (text, valid) in [
            ("2026-01-01T00:00:00", true),
            ("2026-12-31T23:59:59", true),
            ("2026-13-01T00:00:00", false),
            ("2026-00-01T00:00:00", false),
            ("2026-01-32T00:00:00", false),
            ("2026-01-00T00:00:00", false),
            ("2026-01-01T24:00:00", false),
            ("2026-01-01 00:00:00", false),
            ("2026-01-01T00:00:00Z", false),
        ] {
            assert_eq!(is_local_date_time(text), valid, "{text}");
        }
        assert!(is_instant("2026-01-01T00:00:00Z"));
        assert!(!is_instant("2026-01-01T00:00:00"));
        assert!(!is_instant("2026-01-01T00:00:00+01:00"));
        for (text, valid) in [
            ("UTC", true),
            ("Europe/Belgrade", true),
            ("America/Argentina/Buenos_Aires", true),
            ("Etc/GMT+1", true),
            ("1Europe", false),
            ("Europe/", false),
            ("Europe//Belgrade", false),
            ("Europe/Bel grade", false),
            ("", false),
        ] {
            assert_eq!(is_time_zone(text), valid, "{text}");
        }
    }

    /// The predicates are the schema's own patterns, checked against the patterns it writes.
    #[test]
    fn the_predicates_are_the_schema_patterns() {
        use crate::pattern::compile;
        use overcoil_fixtures::spec_json;
        let schema = spec_json("scheduling/schedule.schema.json").unwrap();
        let defs = &schema["$defs"];
        for (name, check, samples) in [
            (
                "clock_time",
                is_clock_time as fn(&str) -> bool,
                &["00:00", "23:59", "24:00", "9:00", "12:5x"][..],
            ),
            (
                "local_date_time",
                is_local_date_time,
                &[
                    "2026-02-31T12:00:00",
                    "2026-13-01T00:00:00",
                    "2026-01-01T00:00:60",
                    "2026-01-01T00:00",
                ][..],
            ),
            (
                "instant",
                is_instant,
                &["2026-01-01T00:00:00Z", "2026-01-01T00:00:00"][..],
            ),
            (
                "time_zone",
                is_time_zone,
                &["UTC", "Etc/GMT-14", "a/b/c", "_x", "A/", "A b"][..],
            ),
        ] {
            let pattern = compile(defs[name]["pattern"].as_str().unwrap()).unwrap();
            for sample in samples {
                assert_eq!(check(sample), pattern.matches(sample), "{name} {sample}");
            }
        }
        let enumerated = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        overcoil_fixtures::enum_matches(&enumerated(WEEKDAYS), &defs["weekday"]["enum"]).unwrap();
        overcoil_fixtures::enum_matches(&enumerated(OVERLAPS), &defs["overlap"]["enum"]).unwrap();
        assert_eq!(
            Weekday::ALL
                .iter()
                .map(|day| day.as_str())
                .collect::<Vec<_>>(),
            WEEKDAYS
        );
        assert_eq!(
            defs["duration_seconds"]["exclusiveMinimum"],
            MIN_DURATION - 1
        );
        assert_eq!(defs["duration_seconds"]["maximum"], MAX_DURATION);
        assert_eq!(defs["times"]["maxItems"], 24);
        let frontmatter = spec_json("format/frontmatter.schema.json").unwrap();
        assert_eq!(
            frontmatter["properties"]["schedule"]["maxItems"],
            MAX_ENTRIES
        );
    }

    #[test]
    fn an_entry_materializes_its_defaults_in_the_canonical_form() {
        let entry = ScheduleEntry {
            timing: Timing::Daily {
                times: vec!["09:00".to_owned()],
                time_zone: "UTC".to_owned(),
            },
            inputs: None,
            missed: None,
            overlap: None,
        };
        assert_eq!(
            crate::canonical_json(&serde_json::to_value(entry.canonical()).unwrap()),
            br#"{"inputs":{},"missed":{"policy":"skip"},"overlap":"block","timing":{"kind":"daily","time_zone":"UTC","times":["09:00"]}}"#
        );
        let written = ScheduleEntry {
            inputs: Some(SavedInputs::new()),
            missed: Some(Missed::Skip),
            overlap: Some(Overlap::Block),
            ..entry.clone()
        };
        assert_eq!(written.canonical(), entry.canonical());
        assert_eq!(canonical(None), None);
    }
}
