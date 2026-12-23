//! The settings file's write-back (`spec/storage/settings-file.md`, writes): a safety decision
//! the person makes in the app is written into the line that mirrors it, so the file states the
//! value in force.
//!
//! [`changed`] compares the values in force before and after a decision and names each key and
//! scope that moved; [`plan`] turns those into the edits the file needs, against its bytes and
//! the values in force now; [`apply`] makes them, leaving every other byte, and checks that the
//! result reads as asked. [`write_back`] does all of it under the settings file's write lock, as
//! a managed edit that replaces the file only while it still holds what was read. A line it
//! writes states the value in force, so the read that follows judges it equal and proposes
//! nothing. A write that fails leaves the decision as it is: the keys and scopes it couldn't write
//! wait in [`super::Held`] and are reported as `not_written_back`, and the next write that
//! succeeds writes them too, unless their line changed meanwhile. Nothing is written in lockdown.
//!
//! [`update`] brings the file up to date at the start: the file an earlier release wrote gets
//! the current header and its keys' blocks ([`migrated`]), and each top-level key the file lacks
//! is added with its block ([`missing`]), a safety key at its value in force, so adding a line
//! never asks for or decides anything.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use overcoil_format::subset::{self, Entry, Node, Value};
use overcoil_protocol::ops::{SettingsProblem, SettingsProblemReason};
use overcoil_protocol::settings::{Class, Key, Scope, SettingValue, catalogue, written_size};
use serde_json::Value as Json;

use super::resolve::{Recorded, Target, decided_by_records, expand_home, safety_in_force};
use super::safety::{judged, recorded_checked};
use super::{MAX_BYTES, Unwritable, column, next_line, read_for_edit, splice, terminator};
use crate::server::Shared;

/// A key and the scope entry it is set in.
pub type Slot = (String, Target);

/// What a decision moved, by key and scope: for a folder's `path`, the path it had before, which
/// a removed folder's entry keeps.
pub type Moved = BTreeMap<Slot, Option<SettingValue>>;

/// A slot the runtime couldn't write: the path a removed folder's entry keeps, and the line the
/// file held when the write failed, none for no line. A line that changed since is the person's,
/// and the slot is dropped rather than written over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    pub hint: Option<SettingValue>,
    pub line: Option<SettingValue>,
}

/// What a line is to become.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    Set(SettingValue),
    Remove,
}

/// One line's edit.
#[derive(Debug, Clone, PartialEq)]
pub struct Edit {
    pub key: &'static Key,
    pub target: Target,
    pub want: Want,
}

/// What the edits need from outside the file: the account's home folder, from which a folder's
/// path is written with `~`, and, for each command an added entry names, the comment above it.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub home: Option<PathBuf>,
    pub commands: BTreeMap<String, String>,
}

/// Each key and scope whose value in force differs between `before` and `after`, each judged
/// safety key's, with the path a folder had before.
pub fn changed(before: &Recorded, after: &Recorded) -> Moved {
    let mut moved = Moved::new();
    for slot in before.keys().chain(after.keys()) {
        if before.get(slot) == after.get(slot) {
            continue;
        }
        if !catalogue().key(&slot.0).is_some_and(judged) {
            continue;
        }
        let hint = (slot.0 == "path")
            .then(|| before.get(slot).cloned())
            .flatten();
        moved.insert(slot.clone(), hint);
    }
    moved
}

/// The mapping keys from the file's top level to `key`'s line at `target`.
pub(super) fn path_of(key: &Key, target: &Target) -> Vec<String> {
    let mut path = match target {
        Target::Global => Vec::new(),
        Target::Command(name)
        | Target::Folder(name)
        | Target::Client(name)
        | Target::Schedule(name) => vec![
            target.scope().section().unwrap_or_default().to_owned(),
            name.clone(),
        ],
    };
    path.extend(key.key.split('.').map(str::to_owned));
    path
}

/// Where a path of mapping keys stands in a file: its entry, or how far it reaches.
pub(super) enum Located<'a> {
    /// The entry the whole path names.
    Found(&'a Entry),
    /// The path's first `depth` keys are there, the last of them `parent` (none at the top
    /// level); the rest are not.
    Missing {
        depth: usize,
        parent: Option<&'a Entry>,
    },
    /// A key on the way holds something other than a block mapping, so nothing can be put under
    /// it.
    Blocked,
}

pub(super) fn entries(node: &Node) -> Option<&[Entry]> {
    match &node.value {
        Value::Null => Some(&[]),
        Value::Mapping(entries) => Some(entries),
        _ => None,
    }
}

pub(super) fn locate<'a>(root: &'a Node, path: &[String]) -> Located<'a> {
    let Some(mut level) = entries(root) else {
        return Located::Blocked;
    };
    let mut parent = None;
    for (depth, name) in path.iter().enumerate() {
        let Some(entry) = level.iter().find(|entry| entry.key == *name) else {
            return Located::Missing { depth, parent };
        };
        if depth + 1 == path.len() {
            return Located::Found(entry);
        }
        match entries(&entry.value) {
            Some(inner) => level = inner,
            None => return Located::Blocked,
        }
        parent = Some(entry);
    }
    Located::Blocked
}

/// A node as the JSON value its key's type reads.
pub(super) fn line_value(key: &Key, entry: &Entry) -> Option<SettingValue> {
    key.kind.parse(&super::resolve::to_json(&entry.value.value))
}

/// A folder's path as the runtime compares it: `~` read from the home folder, with no trailing
/// slash but the root's.
fn normal_path(path: &str, home: Option<&Path>) -> String {
    let expanded = expand_home(path, home);
    match expanded.trim_end_matches('/') {
        "" => "/".to_owned(),
        trimmed => trimmed.to_owned(),
    }
}

/// Whether a line's value already states `want`: a path that reads as the same folder, a list
/// with the same items in any order, or the same value.
fn states(key: &Key, line: &SettingValue, want: &SettingValue, home: Option<&Path>) -> bool {
    match (key.key.as_str(), line, want) {
        ("path", SettingValue::Text(line), SettingValue::Text(want)) => {
            normal_path(line, home) == normal_path(want, home)
        }
        (_, SettingValue::List(line), SettingValue::List(want)) => {
            let (mut line, mut want) = (line.clone(), want.clone());
            line.sort();
            want.sort();
            line == want
        }
        _ => line == want,
    }
}

/// What `key`'s line at `target` is to become, with the values in force `recorded`: the value in
/// force, or no line where none is. A folder or client no longer registered or connected keeps an
/// entry the file has, saying so, with the path the folder had, and its client's capabilities
/// line goes, since a client not connected holds none; a top-level line the file lacks stays
/// absent while the value in force is the default. None when the line stays as it is.
fn want_of(
    key: &Key,
    target: &Target,
    recorded: &Recorded,
    hint: Option<&SettingValue>,
    entry_there: bool,
    line_there: bool,
) -> Option<Want> {
    let at = recorded.get(&(key.key.clone(), target.clone()));
    if decided_by_records(key) {
        return match (key.key.as_str(), at) {
            (_, Some(value)) => Some(Want::Set(value.clone())),
            ("path", None) => (entry_there && !line_there)
                .then(|| hint.cloned().map(Want::Set))
                .flatten(),
            ("registered" | "connected", None) => {
                entry_there.then_some(Want::Set(SettingValue::Bool(false)))
            }
            (_, None) => Some(Want::Remove),
        };
    }
    if *target == Target::Global {
        let value = safety_in_force(key, target, recorded)?;
        if !line_there && Some(&value) == key.default_in_force().as_ref() {
            return None;
        }
        return Some(Want::Set(value));
    }
    Some(at.map_or(Want::Remove, |value| Want::Set(value.clone())))
}

/// The edits the file `bytes` needs for the slots `moved`, against the values in force
/// `recorded`, in the catalogue's order of keys within each scope; none for a slot whose line
/// already states its value, or a file that isn't YAML in the subset.
pub fn plan(
    bytes: &[u8],
    moved: &BTreeMap<Slot, Option<SettingValue>>,
    recorded: &Recorded,
    home: Option<&Path>,
) -> Vec<Edit> {
    let Ok(root) = subset::parse(bytes) else {
        return Vec::new();
    };
    let order = |key: &Key| {
        catalogue()
            .keys
            .iter()
            .position(|known| known.key == key.key)
    };
    let mut edits = Vec::new();
    for ((name, target), hint) in moved {
        let Some(key) = catalogue().key(name).filter(|key| judged(key)) else {
            continue;
        };
        if !key.takes(target.scope()) {
            continue;
        }
        let path = path_of(key, target);
        let entry_there =
            *target == Target::Global || matches!(locate(&root, &path[..2]), Located::Found(_));
        let found = match locate(&root, &path) {
            Located::Found(entry) => Some(entry),
            _ => None,
        };
        let Some(want) = want_of(
            key,
            target,
            recorded,
            hint.as_ref(),
            entry_there,
            found.is_some(),
        ) else {
            continue;
        };
        let stated = match (&want, found) {
            (Want::Remove, None) => true,
            (Want::Set(value), Some(entry)) => {
                line_value(key, entry).is_some_and(|line| states(key, &line, value, home))
            }
            _ => false,
        };
        if !stated {
            edits.push(Edit {
                key,
                target: target.clone(),
                want,
            });
        }
    }
    edits.sort_by(|a, b| (&a.target, order(a.key)).cmp(&(&b.target, order(b.key))));
    edits
}

/// `text` as a scalar the subset reads back as that text: plain where it can be, otherwise in
/// double quotes. `inside_flow` asks for a scalar a flow sequence holds.
fn scalar(text: &str, inside_flow: bool) -> String {
    let reads = |written: &str| {
        let document = if inside_flow {
            format!("k: [{written}]\n")
        } else {
            format!("k: {written}\n")
        };
        let Ok(root) = subset::parse(document.as_bytes()) else {
            return false;
        };
        let Value::Mapping(entries) = root.value else {
            return false;
        };
        let value = entries.into_iter().next().map(|entry| entry.value.value);
        match (inside_flow, value) {
            (false, Some(Value::String(read))) => read == text,
            (true, Some(Value::Sequence(items))) => {
                matches!(items.as_slice(), [item] if item.value == Value::String(text.to_owned()))
            }
            _ => false,
        }
    };
    if !text.is_empty() && !text.contains('\n') && reads(text) {
        return text.to_owned();
    }
    quoted(text)
}

/// `text` in double quotes, escaped as YAML escapes it.
fn quoted(text: &str) -> String {
    let mut written = String::with_capacity(text.len() + 2);
    written.push('"');
    for ch in text.chars() {
        match ch {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\t' => written.push_str("\\t"),
            ch if (ch as u32) < 0x20 || ch == '\u{7f}' => {
                written.push_str(&format!("\\u{:04x}", ch as u32));
            }
            ch => written.push(ch),
        }
    }
    written.push('"');
    written
}

/// A mapping key as the file writes it: plain where the subset reads it back, otherwise quoted.
fn key_text(name: &str) -> String {
    let reads = |written: &str| {
        subset::parse(format!("{written}: 1\n").as_bytes()).is_ok_and(|root| {
            matches!(root.value, Value::Mapping(entries)
                if entries.first().is_some_and(|entry| entry.key == name))
        })
    };
    if !name.is_empty() && !name.contains('\n') && reads(name) {
        return name.to_owned();
    }
    quoted(name)
}

/// A folder's path as the file writes it: below the home folder with `~`, as setup and the
/// examples write it, so the line reads the same on the person's other Macs.
fn shown_path(path: &str, home: Option<&Path>) -> String {
    let Some(home) = home.map(|home| home.to_string_lossy().into_owned()) else {
        return path.to_owned();
    };
    if path == home {
        return "~".to_owned();
    }
    match path.strip_prefix(&home) {
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

/// A value as its line writes it (`settings-file.md`, keys and sections).
fn value_text(key: &Key, value: &SettingValue, home: Option<&Path>) -> String {
    match value {
        SettingValue::Bool(flag) => flag.to_string(),
        SettingValue::Integer(number) => number.to_string(),
        SettingValue::Size(bytes) => quoted(&written_size(*bytes)),
        SettingValue::None => "none".to_owned(),
        SettingValue::Text(text) if key.key == "path" => scalar(&shown_path(text, home), false),
        SettingValue::Text(text) => scalar(text, false),
        SettingValue::List(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|item| scalar(item, true))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// A catalogue default as a comment states it.
fn default_text(default: &Json) -> String {
    match default {
        Json::String(text) => text.clone(),
        Json::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(default_text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => other.to_string(),
    }
}

/// `words` as comment lines at `indent`, wrapped greedily so that no line is longer than 80
/// characters unless one word is (`settings-file.md`, the comment block).
fn wrap(words: &str, indent: usize) -> Vec<String> {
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

/// The line that ends a safety key's block.
fn safety_line(key: &Key) -> &'static str {
    if key.tighten_needs_presence {
        "Safety: any change waits for your Touch ID, since a stricter value deletes or revokes."
    } else {
        "Safety: stricter applies when you save; looser waits for your Touch ID."
    }
}

/// The block written above a line the write-back adds (`settings-file.md`, the comment block):
/// at the top level, what the key does, an example and its default with the reason, then the
/// safety line; in a scope's entry, for a key the top level takes too, the override's shorter
/// block, whose reason is that the person set it in Overcoil; for a folder's or client's own key,
/// what it does, an example, its default with the reason when it has a default, then the safety
/// line.
pub fn block(key: &Key, target: &Target, value: &str, indent: usize) -> Vec<String> {
    let comment = &key.comment;
    let mut lines = Vec::new();
    if *target != Target::Global && key.takes(Scope::Global) {
        let scope = target.scope().as_str();
        lines.extend(wrap(
            &format!("For this {scope}; elsewhere {} applies.", key.key),
            indent,
        ));
        lines.extend(wrap(&comment.what, indent));
        lines.extend(wrap(
            &format!("Set to {value}: you decided this in Overcoil."),
            indent,
        ));
        return lines;
    }
    lines.extend(wrap(&comment.what, indent));
    lines.extend(wrap(&format!("Example: {}", comment.example), indent));
    if !key.default.is_null() {
        lines.extend(wrap(
            &format!("Default {}: {}", default_text(&key.default), comment.why),
            indent,
        ));
    }
    if key.class == Class::Safety {
        lines.extend(wrap(safety_line(key), indent));
    }
    lines
}

/// Where the line after the entry `entry` ends: the end of the line its value ends on, or of
/// its key's line when it has none.
fn entry_end(bytes: &[u8], entry: &Entry) -> usize {
    let span = entry.value.span;
    let last = if span.end > span.start {
        span.end as usize - 1
    } else {
        entry.key_span.end as usize
    };
    next_line(bytes, last).0
}

/// Where the line holding `offset` starts.
pub(super) fn line_start(bytes: &[u8], offset: usize) -> usize {
    offset - column(bytes, offset)
}

/// The order of a top-level name in the file: the catalogue's sections, then the scope
/// sections, `commands`, `folders`, `clients` and `schedules`; none for a name it doesn't know.
fn section_order(name: &str) -> Option<usize> {
    let sections = &catalogue().sections;
    sections
        .iter()
        .position(|section| section.section == name)
        .or_else(|| {
            [
                Scope::Command,
                Scope::Folder,
                Scope::Client,
                Scope::Schedule,
            ]
            .iter()
            .position(|scope| scope.section() == Some(name))
            .map(|at| sections.len() + at)
        })
}

/// Where the comment lines directly above the line starting at `start` begin.
pub(super) fn comments_above(bytes: &[u8], start: usize) -> usize {
    let mut at = start;
    while at > 0 {
        let before = line_start(bytes, at - 1);
        let line = bytes.get(before..at).unwrap_or_default();
        if !String::from_utf8_lossy(line).trim_start().starts_with('#') {
            break;
        }
        at = before;
    }
    at
}

/// The lines that add `key` at `target`, from the path's key at `depth` down, starting at
/// column `indent`: each missing mapping key, the comment naming a command above an entry it
/// adds, and the key's block above its line.
fn added_lines(
    edit: &Edit,
    path: &[String],
    depth: usize,
    indent: usize,
    value: &str,
    context: &Context,
    eol: &str,
) -> String {
    let mut text = String::new();
    for (at, name) in path.iter().enumerate().skip(depth) {
        let pad = indent + 2 * (at - depth);
        let spaces = " ".repeat(pad);
        if at + 1 == path.len() {
            for line in block(edit.key, &edit.target, value, pad) {
                text.push_str(&line);
                text.push_str(eol);
            }
            text.push_str(&format!("{spaces}{}: {value}{eol}", key_text(name)));
            break;
        }
        if at == 1
            && let Target::Command(command_id) = &edit.target
            && let Some(about) = context.commands.get(command_id)
        {
            for line in wrap(about, pad) {
                text.push_str(&line);
                text.push_str(eol);
            }
        }
        text.push_str(&format!("{spaces}{}:{eol}", key_text(name)));
    }
    text
}

/// The bytes with one edit made, leaving every other byte.
fn apply_one(bytes: &[u8], edit: &Edit, context: &Context) -> Result<Vec<u8>, Unwritable> {
    let root = subset::parse(bytes).map_err(|_| Unwritable::NotYaml)?;
    let eol = terminator(bytes);
    let path = path_of(edit.key, &edit.target);
    let home = context.home.as_deref();
    match (locate(&root, &path), &edit.want) {
        (Located::Blocked, _) => Err(Unwritable::NotAMapping),
        (Located::Found(entry), Want::Set(value)) => {
            let new = value_text(edit.key, value, home);
            let replaced = replace(bytes, entry, &new);
            // The override block names the value it was written for; it follows the line.
            let old = line_value(edit.key, entry).map(|old| value_text(edit.key, &old, home));
            Ok(match old {
                Some(old) => restate(replaced, entry, edit, &old, &new),
                None => replaced,
            })
        }
        (Located::Found(entry), Want::Remove) => Ok(remove(bytes, entry, edit)),
        (Located::Missing { .. }, Want::Remove) => Ok(bytes.to_vec()),
        (Located::Missing { depth, parent }, Want::Set(value)) => {
            let value = value_text(edit.key, value, home);
            insert(
                bytes, &root, &path, depth, parent, edit, &value, context, eol,
            )
        }
    }
}

/// The entry's value replaced: a scalar or flow collection where it stands, the comment after
/// it kept; a value on the lines below its key from the key's colon on.
fn replace(bytes: &[u8], entry: &Entry, value: &str) -> Vec<u8> {
    let span = entry.value.span;
    let (start, end) = (span.start as usize, span.end as usize);
    if start == end {
        return splice(bytes, start, end, &format!(" {value}"));
    }
    let key_line_end = next_line(bytes, entry.key_span.end as usize).0;
    if start < key_line_end {
        return splice(bytes, start, end, value);
    }
    let colon = bytes
        .get(entry.key_span.end as usize..)
        .and_then(|rest| rest.iter().position(|&b| b == b':'))
        .map_or(entry.key_span.end as usize, |at| {
            entry.key_span.end as usize + at
        });
    let rest = String::from_utf8_lossy(bytes.get(colon + 1..key_line_end).unwrap_or_default());
    let comment = rest.trim();
    let trailing = if comment.starts_with('#') {
        format!("  {comment}")
    } else {
        String::new()
    };
    splice(bytes, colon + 1, end, &format!(" {value}{trailing}"))
}

/// `bytes`, whose entry `entry` has just had its value replaced after its key, with the block
/// directly above the entry rewritten for `new` when it is the block the runtime writes for
/// `old`. Nothing above the key moved, so the entry's offsets still hold there.
fn restate(bytes: Vec<u8>, entry: &Entry, edit: &Edit, old: &str, new: &str) -> Vec<u8> {
    let start = line_start(&bytes, entry.key_span.start as usize);
    let indent = column(&bytes, entry.key_span.start as usize);
    let written = block(edit.key, &edit.target, old, indent);
    let restated = block(edit.key, &edit.target, new, indent);
    if written == restated {
        return bytes;
    }
    let eol = terminator(&bytes);
    let above = String::from_utf8_lossy(bytes.get(..start).unwrap_or_default()).into_owned();
    let expected: String = written.iter().map(|line| format!("{line}{eol}")).collect();
    if !above.ends_with(&expected) {
        return bytes;
    }
    let from = start - expected.len();
    let text: String = restated.iter().map(|line| format!("{line}{eol}")).collect();
    splice(&bytes, from, start, &text)
}

/// The entry's lines removed, with the block above it when it is the block the runtime writes
/// for the key there.
fn remove(bytes: &[u8], entry: &Entry, edit: &Edit) -> Vec<u8> {
    let start = line_start(bytes, entry.key_span.start as usize);
    let end = entry_end(bytes, entry);
    let indent = column(bytes, entry.key_span.start as usize);
    let first = block(edit.key, &edit.target, "", indent)
        .into_iter()
        .next()
        .unwrap_or_default();
    let above = comments_above(bytes, start);
    let mut from = start;
    let mut at = above;
    while at < start {
        let (next, _) = next_line(bytes, at);
        let line = String::from_utf8_lossy(bytes.get(at..next).unwrap_or_default());
        if line.trim_end_matches(['\r', '\n']) == first {
            from = at;
            break;
        }
        at = next;
    }
    splice(bytes, from, end, "")
}

/// The missing part of the path added: under the deepest mapping the file holds, after its last
/// member, or, for a new top-level section, after the last section the catalogue puts before it.
#[expect(
    clippy::too_many_arguments,
    reason = "each is one part of the place the lines go"
)]
fn insert(
    bytes: &[u8],
    root: &Node,
    path: &[String],
    depth: usize,
    parent: Option<&Entry>,
    edit: &Edit,
    value: &str,
    context: &Context,
    eol: &str,
) -> Result<Vec<u8>, Unwritable> {
    let Some(parent) = parent else {
        let top = entries(root).ok_or(Unwritable::NotAMapping)?;
        let lines = added_lines(edit, path, 0, 0, value, context, eol);
        let own = path.first().and_then(|name| section_order(name));
        let before = top.iter().rev().find(|entry| {
            own.is_some_and(|own| section_order(&entry.key).is_some_and(|at| at < own))
        });
        let after = top.iter().find(|entry| {
            own.is_some_and(|own| section_order(&entry.key).is_some_and(|at| at > own))
        });
        return Ok(match (before, after) {
            (Some(entry), _) => {
                let at = entry_end(bytes, entry);
                let lead = if bytes.get(..at).is_some_and(|b| b.ends_with(b"\n")) || at == 0 {
                    eol.to_owned()
                } else {
                    format!("{eol}{eol}")
                };
                splice(bytes, at, at, &format!("{lead}{lines}"))
            }
            (None, Some(entry)) => {
                let at = comments_above(bytes, line_start(bytes, entry.key_span.start as usize));
                splice(bytes, at, at, &format!("{lines}{eol}"))
            }
            (None, None) => {
                let mut edited = bytes.to_vec();
                if !edited.is_empty() && !edited.ends_with(b"\n") {
                    edited.extend_from_slice(eol.as_bytes());
                }
                if root.value != Value::Null {
                    edited.extend_from_slice(eol.as_bytes());
                }
                edited.extend_from_slice(lines.as_bytes());
                edited
            }
        });
    };
    let parent_column = column(bytes, parent.key_span.start as usize);
    match &parent.value.value {
        Value::Mapping(members) if !members.is_empty() => {
            let start = parent.value.span.start as usize;
            if bytes.get(start) == Some(&b'{') {
                return Err(Unwritable::NotAMapping);
            }
            let indent = members.first().map_or(parent_column + 2, |first| {
                column(bytes, first.key_span.start as usize)
            });
            let last = members.last().ok_or(Unwritable::NotAMapping)?;
            let at = entry_end(bytes, last);
            let lines = added_lines(edit, path, depth, indent, value, context, eol);
            let lead = if at > 0 && !bytes.get(..at).is_some_and(|b| b.ends_with(b"\n")) {
                eol
            } else {
                ""
            };
            Ok(splice(bytes, at, at, &format!("{lead}{lines}")))
        }
        Value::Null if parent.value.span.start == parent.value.span.end => {
            let (at, ended) = next_line(bytes, parent.key_span.end as usize);
            let lines = added_lines(edit, path, depth, parent_column + 2, value, context, eol);
            let lead = if ended { "" } else { eol };
            Ok(splice(bytes, at, at, &format!("{lead}{lines}")))
        }
        _ => Err(Unwritable::NotAMapping),
    }
}

/// The bytes with every edit made, checked: the result is YAML in the subset, no larger than
/// [`MAX_BYTES`], and holds each line as its edit asks.
pub fn apply(bytes: &[u8], edits: &[Edit], context: &Context) -> Result<Vec<u8>, Unwritable> {
    let mut edited = bytes.to_vec();
    for edit in edits {
        edited = apply_one(&edited, edit, context)?;
    }
    if edited.len() as u64 > MAX_BYTES {
        return Err(Unwritable::Unreadable);
    }
    let root = subset::parse(&edited).map_err(|_| Unwritable::NotYaml)?;
    let home = context.home.as_deref();
    for edit in edits {
        let found = match locate(&root, &path_of(edit.key, &edit.target)) {
            Located::Found(entry) => Some(entry),
            _ => None,
        };
        let holds = match (&edit.want, found) {
            (Want::Remove, None) => true,
            (Want::Set(value), Some(entry)) => {
                line_value(edit.key, entry).is_some_and(|line| states(edit.key, &line, value, home))
            }
            _ => false,
        };
        if !holds {
            return Err(Unwritable::NotYaml);
        }
    }
    Ok(edited)
}

/// The line `key` has at `target` in `bytes`: its value, or none for no line or one that isn't
/// a value of its key.
fn line_in(bytes: &[u8], key: &Key, target: &Target) -> Option<SettingValue> {
    let root = subset::parse(bytes).ok()?;
    match locate(&root, &path_of(key, target)) {
        Located::Found(entry) => line_value(key, entry),
        _ => None,
    }
}

/// The problems the slots the runtime couldn't write are, each at its line in `read` when it has
/// one (`not_written_back`).
pub fn problems(
    behind: &BTreeMap<Slot, Behind>,
    read: &super::resolve::Read,
) -> Vec<SettingsProblem> {
    behind
        .keys()
        .map(|(key, target)| SettingsProblem {
            member: Some(format!("{}{key}", target.prefix())),
            line: read.line(key, target).map(|line| line.line),
            reason: SettingsProblemReason::NotWrittenBack,
            nearest: None,
            other: None,
        })
        .collect()
}

/// The values in force on the chain, by key and scope; none in lockdown or when the store can't
/// say, so no decision then writes anything back.
pub async fn in_force(shared: &Arc<Shared>) -> Option<Recorded> {
    shared.settings.path()?;
    shared
        .with_store(|store| {
            if store.integrity().lockdown().is_some() {
                return None;
            }
            recorded_checked(store).ok()
        })
        .await
        .ok()
        .flatten()
}

/// After a decision: writes back what moved since `before`, the values in force when it began.
pub async fn after_decision(shared: &Arc<Shared>, before: Option<Recorded>) {
    let Some(before) = before else {
        return;
    };
    let Some(after) = in_force(shared).await else {
        return;
    };
    let moved = changed(&before, &after);
    if moved.is_empty() && shared.settings.behind().is_empty() {
        return;
    }
    write_back(shared, moved).await;
}

/// Writes the lines `moved` names, with every slot an earlier write left behind, into the
/// settings file, then reads the file again. Nothing in lockdown, for a runtime that reads no
/// file, or when no file is there: an absent file states no value.
pub async fn write_back(shared: &Arc<Shared>, moved: Moved) {
    let Some(path) = shared.settings.path().map(Path::to_path_buf) else {
        return;
    };
    let roots = shared.roots();
    let commands: Vec<String> = moved
        .keys()
        .chain(shared.settings.behind().keys())
        .filter_map(|(_, target)| match target {
            Target::Command(command_id) => Some(command_id.clone()),
            _ => None,
        })
        .collect();
    let looked = shared
        .with_store(move |store| {
            if store.integrity().lockdown().is_some() {
                return None;
            }
            let recorded = recorded_checked(store).ok()?;
            let rows = store.catalogue_entries().unwrap_or_default();
            let about: BTreeMap<String, String> = commands
                .iter()
                .filter_map(|command_id| {
                    let row = rows
                        .iter()
                        .find(|row| row.command_id.as_deref() == Some(command_id.as_str()))?;
                    let root = roots
                        .iter()
                        .find(|root| root.root.root_id == row.root_id)
                        .map_or(String::new(), |root| format!("{}/", root.root.name));
                    let title = row.title.clone().or_else(|| row.name.clone())?;
                    Some((command_id.clone(), format!("{title} ({root}{})", row.path)))
                })
                .collect();
            Some((recorded, about))
        })
        .await
        .ok()
        .flatten();
    let Some((recorded, about)) = looked else {
        return;
    };
    let context = Context {
        home: super::home_of(&path),
        commands: about,
    };
    let behind = shared.settings.take_behind();
    let writing = Arc::clone(&shared.settings.writing);
    let uid = crate::platform::current_uid();
    let target = path.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        let _held = writing.lock().unwrap_or_else(PoisonError::into_inner);
        write_file(&target, uid, moved, behind, &recorded, &context)
    })
    .await;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(_) => {
            eprintln!(
                "overcoil-runtime: the settings file\u{2019}s write-back stopped; its lines are written at the next write"
            );
            return;
        }
    };
    let wrote = match outcome {
        Written::Done { wrote } => wrote,
        Written::Failed { reason, slots } => {
            eprintln!(
                "overcoil-runtime: the settings file\u{2019}s write-back failed ({}); its lines are written at the next write",
                reason.as_str()
            );
            let read = shared.settings.current().lines;
            let kept = slots
                .into_iter()
                .map(|(slot, (hint, line))| {
                    let line = match line {
                        Some(line) => line,
                        None => read.line(&slot.0, &slot.1).map(|line| line.value.clone()),
                    };
                    (slot, Behind { hint, line })
                })
                .collect();
            shared.settings.keep_behind(kept);
            false
        }
    };
    if wrote {
        super::reload(shared).await;
    }
}

/// What one write-back did.
enum Written {
    /// Every slot is written, or needed nothing; `wrote` when the file changed.
    Done { wrote: bool },
    /// Nothing was written; each slot with its folder's path and, where it was read, its line.
    Failed {
        reason: Unwritable,
        slots: BTreeMap<Slot, (Option<SettingValue>, Option<Option<SettingValue>>)>,
    },
}

/// Reads the file, makes the edits the slots need and replaces it, while it still holds what was
/// read: a file changed meanwhile is read again, three times at most.
fn write_file(
    path: &Path,
    uid: u32,
    moved: Moved,
    behind: BTreeMap<Slot, Behind>,
    recorded: &Recorded,
    context: &Context,
) -> Written {
    let failed = |reason: Unwritable, moved: &Moved, behind: &BTreeMap<Slot, Behind>| {
        let mut slots: BTreeMap<Slot, (Option<SettingValue>, Option<Option<SettingValue>>)> =
            BTreeMap::new();
        for (slot, behind) in behind {
            slots.insert(
                slot.clone(),
                (behind.hint.clone(), Some(behind.line.clone())),
            );
        }
        for (slot, hint) in moved {
            slots.insert(slot.clone(), (hint.clone(), None));
        }
        Written::Failed { reason, slots }
    };
    for _ in 0..3 {
        let (bytes, mode) = match read_for_edit(path, uid) {
            Ok(Some(read)) => read,
            Ok(None) => return Written::Done { wrote: false },
            Err(reason) => return failed(reason, &moved, &behind),
        };
        // A slot left behind is written only while its line is still the one the failed write
        // met; a line changed since is the person's, and stays.
        let mut slots: BTreeMap<Slot, Option<SettingValue>> = behind
            .iter()
            .filter(|((key, target), behind)| {
                catalogue()
                    .key(key)
                    .is_some_and(|key| line_in(&bytes, key, target) == behind.line)
            })
            .map(|(slot, behind)| (slot.clone(), behind.hint.clone()))
            .collect();
        slots.extend(
            moved
                .iter()
                .map(|(slot, hint)| (slot.clone(), hint.clone())),
        );
        let edits = plan(&bytes, &slots, recorded, context.home.as_deref());
        if edits.is_empty() {
            if subset::parse(&bytes).is_err() && !slots.is_empty() {
                return failed(Unwritable::NotYaml, &moved, &behind);
            }
            return Written::Done { wrote: false };
        }
        let edited = match apply(&bytes, &edits, context) {
            Ok(edited) => edited,
            Err(reason) => return failed(reason, &moved, &behind),
        };
        match read_for_edit(path, uid) {
            Ok(Some((now, _))) if now == bytes => {}
            Ok(_) => continue,
            Err(reason) => return failed(reason, &moved, &behind),
        }
        return match super::put(path, &edited, mode, true) {
            Ok(_) => Written::Done { wrote: true },
            Err(_) => failed(Unwritable::WriteFailed, &moved, &behind),
        };
    }
    failed(Unwritable::WriteFailed, &moved, &behind)
}

/// The header the runtime writes at the top of the file (`settings-file.md`, an example).
pub const HEADER: &str = "# Overcoil settings. You or your agent can edit this file.\n\
# Preferences apply when you save. A looser safety setting waits for\n\
# Touch ID in Overcoil, as does deleting kept data or cutting off access.\n\
# Other changes that make Overcoil stricter apply when you save.\n";

/// Historical bytes used only to recognize the exact generated header.
const REFERENCE_HEADER: &str = "# Overcoil settings. You or your agent can edit this file.\n\
# Preferences apply when you save. A safety setting that makes Overcoil\n\
# stricter applies when you save; one that makes it looser waits in Overcoil\n\
# for your Touch ID. `overcoil settings show` lists every value in force and\n\
# where it comes from; `overcoil settings reference` lists what can\u{2019}t change.\n";

/// The compact setup file gets its full header and comment blocks together.
pub(super) const SETUP_HEADER: &str = "# Overcoil settings. You or your agent can edit this file.\n\
# Preferences apply on save. Changes that loosen safety, delete kept\n\
# data or cut off access require Touch ID in Overcoil.\n";

/// The header of the file an earlier release's setup wrote (`settings-file.md`, the file an
/// earlier release wrote), which an update replaces byte for byte.
pub const EARLIER_HEADER: &str = "# Overcoil settings. You or your agent can edit this file.\n\
# Folders, secrets, connections and how long history is kept\n\
# are not here: those take Touch ID in Overcoil.\n";

/// The file an earlier release wrote, brought up to date: its header replaced with [`HEADER`],
/// and the block of each top-level key it holds added above the key's line where no comment is.
/// A file with [`REFERENCE_HEADER`] already has blocks. Replace only its header and
/// keep the rest byte for byte, including edited blocks and values.
pub fn migrated(bytes: &[u8]) -> Option<Vec<u8>> {
    let eol = terminator(bytes);
    if let Some(rest) = bytes.strip_prefix(REFERENCE_HEADER.replace('\n', eol).as_bytes()) {
        entries(&subset::parse(bytes).ok()?)?;
        let mut edited = HEADER.replace('\n', eol).into_bytes();
        edited.extend_from_slice(rest);
        return Some(edited);
    }
    let rest = [EARLIER_HEADER, SETUP_HEADER]
        .iter()
        .find_map(|header| bytes.strip_prefix(header.replace('\n', eol).as_bytes()))?;
    let mut edited = HEADER.replace('\n', eol).into_bytes();
    edited.extend_from_slice(rest);
    let root = subset::parse(&edited).ok()?;
    entries(&root)?;
    let mut blocks: Vec<(usize, String)> = catalogue()
        .keys
        .iter()
        .filter(|key| key.takes(Scope::Global))
        .filter_map(|key| {
            let Located::Found(entry) = locate(&root, &path_of(key, &Target::Global)) else {
                return None;
            };
            let start = line_start(&edited, entry.key_span.start as usize);
            if comments_above(&edited, start) != start {
                return None;
            }
            let indent = column(&edited, entry.key_span.start as usize);
            let text: String = block(key, &Target::Global, "", indent)
                .iter()
                .map(|line| format!("{line}{eol}"))
                .collect();
            Some((start, text))
        })
        .collect();
    blocks.sort_by_key(|block| std::cmp::Reverse(block.0));
    for (at, text) in blocks {
        edited = splice(&edited, at, at, &text);
    }
    Some(edited)
}

/// The edits that add each top-level key `bytes` lacks (`settings-file.md`, writes, an update):
/// a safety key at its value in force in `recorded`, so the read that follows asks nothing, and
/// a preference at its default; none for a key with no default, such as `agent.use`, one whose
/// default the runtime doesn't use yet (`default_today`), which a line would misstate, one
/// nothing reads (`unread`), whose line would promise what doesn't happen, one whose place holds something other than a mapping, or a file that isn't YAML in the subset.
pub fn missing(bytes: &[u8], recorded: &Recorded) -> Vec<Edit> {
    let Ok(root) = subset::parse(bytes) else {
        return Vec::new();
    };
    catalogue()
        .keys
        .iter()
        .filter(|key| {
            key.takes(Scope::Global)
                && !decided_by_records(key)
                && key.default_today.is_none()
                && !key.unread
        })
        .filter(|key| {
            matches!(
                locate(&root, &path_of(key, &Target::Global)),
                Located::Missing { .. }
            )
        })
        .filter_map(|key| {
            let value = match key.class {
                Class::Safety => safety_in_force(key, &Target::Global, recorded),
                Class::Preference => key.kind.parse(&key.default),
            }?;
            Some(Edit {
                key,
                target: Target::Global,
                want: Want::Set(value),
            })
        })
        .collect()
}

/// The file brought up to date: [`migrated`] when an earlier release wrote it, then each key
/// [`missing`] names added with its block, every other byte left. A key that can't be added, or
/// would take the file past its size limit, is left out. None when nothing changes.
pub fn updated(bytes: &[u8], recorded: &Recorded, context: &Context) -> Option<Vec<u8>> {
    let base = migrated(bytes).unwrap_or_else(|| bytes.to_vec());
    let edits = missing(&base, recorded);
    let edited = apply(&base, &edits, context).unwrap_or_else(|_| {
        edits.iter().fold(base.clone(), |file, edit| {
            apply(&file, std::slice::from_ref(edit), context).unwrap_or(file)
        })
    });
    (edited != bytes).then_some(edited)
}

/// At the start: brings the file up to date ([`updated`]) as a managed edit that replaces it only
/// while it still holds what was read, then reads it again. Nothing in lockdown, when the chain
/// can't be read, for a runtime that reads no file, or when no file is there; a file that can't
/// be read or written is left as it is, and its problems are the read's.
pub async fn update(shared: &Arc<Shared>) {
    let Some(path) = shared.settings.path().map(Path::to_path_buf) else {
        return;
    };
    let Some(recorded) = in_force(shared).await else {
        return;
    };
    let context = Context {
        home: super::home_of(&path),
        commands: BTreeMap::new(),
    };
    let writing = Arc::clone(&shared.settings.writing);
    let uid = crate::platform::current_uid();
    let target = path.clone();
    let wrote = tokio::task::spawn_blocking(move || {
        let _held = writing.lock().unwrap_or_else(PoisonError::into_inner);
        update_file(&target, uid, &recorded, &context)
    })
    .await;
    match wrote {
        Ok(Ok(true)) => super::reload(shared).await,
        Ok(Ok(false)) => {}
        Ok(Err(reason)) => eprintln!(
            "overcoil-runtime: the settings file was not brought up to date ({})",
            reason.as_str()
        ),
        Err(_) => eprintln!("overcoil-runtime: bringing the settings file up to date stopped"),
    }
}

/// Reads the file, brings it up to date and replaces it ([`replace_file`]). True when it wrote.
fn update_file(
    path: &Path,
    uid: u32,
    recorded: &Recorded,
    context: &Context,
) -> Result<bool, Unwritable> {
    replace_file(path, uid, |bytes| updated(bytes, recorded, context))
}

/// Replaces the file with what `edit` makes of it, while it still holds what was read: a file
/// changed meanwhile is read again, three times at most. True when it wrote; false when no file
/// is there or `edit` changes nothing.
pub(super) fn replace_file(
    path: &Path,
    uid: u32,
    edit: impl Fn(&[u8]) -> Option<Vec<u8>>,
) -> Result<bool, Unwritable> {
    for _ in 0..3 {
        let Some((bytes, mode)) = read_for_edit(path, uid)? else {
            return Ok(false);
        };
        let Some(edited) = edit(&bytes) else {
            return Ok(false);
        };
        if edited.len() as u64 > MAX_BYTES {
            return Err(Unwritable::Unreadable);
        }
        match read_for_edit(path, uid)? {
            Some((now, _)) if now == bytes => {}
            _ => continue,
        }
        return super::put(path, &edited, mode, true).map_err(|_| Unwritable::WriteFailed);
    }
    Err(Unwritable::WriteFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> &'static Key {
        catalogue().key(name).unwrap()
    }

    fn folder(name: &str) -> Target {
        Target::Folder(name.to_owned())
    }

    fn client(name: &str) -> Target {
        Target::Client(name.to_owned())
    }

    fn home() -> Option<PathBuf> {
        Some(PathBuf::from("/Users/someone"))
    }

    fn written(bytes: &str, moved: &Moved, recorded: &Recorded) -> String {
        let context = Context {
            home: home(),
            commands: [(
                "3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35".to_owned(),
                "Weekly metrics report (Overcoil/weekly-metrics.md)".to_owned(),
            )]
            .into(),
        };
        let edits = plan(bytes.as_bytes(), moved, recorded, home().as_deref());
        String::from_utf8(apply(bytes.as_bytes(), &edits, &context).unwrap()).unwrap()
    }

    fn registered(name: &str, path: &str) -> Recorded {
        [
            (
                ("path".to_owned(), folder(name)),
                SettingValue::Text(path.to_owned()),
            ),
            (
                ("registered".to_owned(), folder(name)),
                SettingValue::Bool(true),
            ),
        ]
        .into()
    }

    #[test]
    fn a_registered_folder_is_written_with_its_blocks_after_the_last_section() {
        let before = Recorded::new();
        let after = registered("Work", "/Users/someone/Work");
        let moved = changed(&before, &after);
        let file = "# Mine.\nruns:\n  at_the_same_time: 2  # two at once\n";
        let text = written(file, &moved, &after);
        let mut expected = String::from(file);
        expected.push_str("\nfolders:\n  Work:\n");
        expected.push_str(&block(key("path"), &folder("Work"), "~/Work", 4).join("\n"));
        expected.push_str("\n    path: ~/Work\n");
        expected.push_str(&block(key("registered"), &folder("Work"), "true", 4).join("\n"));
        expected.push_str("\n    registered: true\n");
        assert_eq!(text, expected);
        assert!(
            text.lines().all(|line| line.chars().count() <= 80),
            "{text}"
        );
    }

    #[test]
    fn a_removed_folder_keeps_its_entry_saying_so() {
        let before = registered("Work", "/Users/someone/Work");
        let after = Recorded::new();
        let moved = changed(&before, &after);
        let file = "folders:\n  # The person's note.\n  Work:\n    catalogue:\n      skip_dependency_folders: false\n";
        let text = written(file, &moved, &after);
        assert!(text.starts_with(file), "{text}");
        assert!(text.contains("    path: ~/Work\n"), "{text}");
        assert!(text.ends_with("    registered: false\n"), "{text}");
        // A folder the file names nowhere stays out of it.
        assert_eq!(
            written("runs:\n  at_the_same_time: 2\n", &moved, &after),
            "runs:\n  at_the_same_time: 2\n"
        );
        // A line already saying so is left as it is.
        let said = "folders:\n  Work:\n    path: ~/Work\n    registered: false\n";
        assert_eq!(written(said, &moved, &after), said);
    }

    #[test]
    fn a_client_is_written_connected_and_disconnected() {
        let held = SettingValue::List(vec!["catalogue.read".to_owned(), "runs.request".to_owned()]);
        let connected: Recorded = [
            (
                ("connected".to_owned(), client("Claude Code")),
                SettingValue::Bool(true),
            ),
            (("capabilities".to_owned(), client("Claude Code")), held),
        ]
        .into();
        let moved = changed(&Recorded::new(), &connected);
        let text = written("clients:\n", &moved, &connected);
        assert!(text.contains("  Claude Code:\n"), "{text}");
        let connected_at = text.find("    connected: true\n").unwrap();
        let capabilities_at = text
            .find("    capabilities: [catalogue.read, runs.request]\n")
            .unwrap();
        assert!(connected_at < capabilities_at, "{text}");

        let moved = changed(&connected, &Recorded::new());
        let after = written(&text, &moved, &Recorded::new());
        assert!(after.contains("    connected: false\n"), "{after}");
        assert!(
            !after.contains("capabilities"),
            "the line and its block go: {after}"
        );
        assert!(!after.contains("What the client may do"), "{after}");
    }

    #[test]
    fn a_capability_granted_changes_the_list_alone() {
        let before: Recorded = [(
            ("capabilities".to_owned(), client("codex")),
            SettingValue::List(vec!["catalogue.read".to_owned()]),
        )]
        .into();
        let after: Recorded = [(
            ("capabilities".to_owned(), client("codex")),
            SettingValue::List(vec![
                "catalogue.read".to_owned(),
                "runs.observe_scheduled".to_owned(),
            ]),
        )]
        .into();
        let file = "clients:\n  codex:\n    # Mine.\n    capabilities: [catalogue.read]  # kept\n";
        assert_eq!(
            written(file, &changed(&before, &after), &after),
            "clients:\n  codex:\n    # Mine.\n    capabilities: [catalogue.read, runs.observe_scheduled]  # kept\n"
        );
        let block_list = "clients:\n  codex:\n    capabilities:  # mine\n      - catalogue.read\n    connected: true\n";
        assert_eq!(
            written(block_list, &changed(&before, &after), &after),
            "clients:\n  codex:\n    capabilities: [catalogue.read, runs.observe_scheduled]  # mine\n    connected: true\n"
        );
    }

    #[test]
    fn retention_is_written_at_the_top_level_and_for_a_command() {
        let days = "retention.run_payload_age_days";
        let command = Target::Command("3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35".to_owned());
        let after: Recorded = [
            ((days.to_owned(), Target::Global), SettingValue::Integer(14)),
            (
                ("retention.output_budget".to_owned(), Target::Global),
                SettingValue::Size(256 << 20),
            ),
            ((days.to_owned(), command.clone()), SettingValue::Integer(7)),
        ]
        .into();
        let moved = changed(&Recorded::new(), &after);
        let file =
            "notifications:\n  when_a_run_finishes: all\n\nfolders:\n  Work:\n    path: ~/Work\n";
        let text = written(file, &moved, &after);
        let retention = text.find("retention:\n").unwrap();
        assert!(retention < text.find("folders:").unwrap(), "{text}");
        assert!(text.contains("  run_payload_age_days: 14\n"), "{text}");
        assert!(text.contains("  output_budget: \"256 MiB\"\n"), "{text}");
        assert!(text.contains("# Weekly metrics report (Overcoil/weekly-metrics.md)\n  \"3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35\":\n"), "{text}");
        assert!(
            text.contains(
                "      # For this command; elsewhere retention.run_payload_age_days applies.\n"
            ),
            "{text}"
        );
        assert!(text.contains("      run_payload_age_days: 7\n"), "{text}");

        // A new value for the command restates the override's block with it.
        let mut five = after.clone();
        five.insert((days.to_owned(), command.clone()), SettingValue::Integer(5));
        let restated = written(&text, &changed(&after, &five), &five);
        assert_eq!(
            restated,
            text.replace(
                "Set to 7: you decided this in Overcoil.\n      run_payload_age_days: 7\n",
                "Set to 5: you decided this in Overcoil.\n      run_payload_age_days: 5\n"
            )
        );

        // Back to the default and to the global value: the top-level line says the default, and
        // the command's line goes with its block.
        let back = changed(&after, &Recorded::new());
        let reset = written(&text, &back, &Recorded::new());
        assert!(reset.contains("  run_payload_age_days: 30\n"), "{reset}");
        assert!(reset.contains("  output_budget: \"1 GiB\"\n"), "{reset}");
        assert!(!reset.contains("For this command"), "{reset}");
        assert!(!reset.contains("run_payload_age_days: 7"), "{reset}");
        assert!(
            reset.starts_with(file.split("\nfolders").next().unwrap()),
            "{reset}"
        );
    }

    #[test]
    fn a_value_at_its_default_adds_no_line_and_a_stated_value_changes_nothing() {
        let days = "retention.run_payload_age_days";
        let before: Recorded =
            [((days.to_owned(), Target::Global), SettingValue::Integer(14))].into();
        let moved = changed(&before, &Recorded::new());
        assert_eq!(
            written("runs:\n  at_the_same_time: 2\n", &moved, &Recorded::new()),
            "runs:\n  at_the_same_time: 2\n"
        );
        let after = registered("Work", "/Users/someone/Work");
        let file = "folders:\n  Work:\n    path: \"/Users/someone/Work/\"\n    registered: true\n";
        assert!(
            plan(
                file.as_bytes(),
                &changed(&Recorded::new(), &after),
                &after,
                home().as_deref()
            )
            .is_empty()
        );
    }

    #[test]
    fn names_and_values_the_subset_would_misread_are_quoted() {
        assert_eq!(key_text("codex"), "codex");
        assert_eq!(key_text("3f1d8c2e"), "\"3f1d8c2e\"");
        assert_eq!(key_text("a: b"), "\"a: b\"");
        assert_eq!(scalar("~", false), "\"~\"");
        assert_eq!(scalar("/tmp/a #b", false), "\"/tmp/a #b\"");
        assert_eq!(scalar("\"hi\"", false), "\"\\\"hi\\\"\"");
        assert_eq!(scalar("a, b", true), "\"a, b\"");
        let after = registered("My: Work", "/Users/someone/odd #folder");
        let text = written("", &changed(&Recorded::new(), &after), &after);
        let root = subset::parse(text.as_bytes()).unwrap();
        let Located::Found(entry) = locate(
            &root,
            &[
                "folders".to_owned(),
                "My: Work".to_owned(),
                "path".to_owned(),
            ],
        ) else {
            panic!("{text}");
        };
        assert_eq!(entry.value.value, Value::String("~/odd #folder".to_owned()));
    }

    #[test]
    fn a_file_it_cant_place_a_line_in_is_refused() {
        let after = registered("Work", "/Users/someone/Work");
        let moved = changed(&Recorded::new(), &after);
        let edits = plan(b"folders: [a]\n", &moved, &after, home().as_deref());
        assert!(!edits.is_empty());
        assert_eq!(
            apply(b"folders: [a]\n", &edits, &Context::default()),
            Err(Unwritable::NotAMapping)
        );
        assert!(plan(b"a: yes\n", &moved, &after, home().as_deref()).is_empty());
    }

    fn update(bytes: &str, recorded: &Recorded) -> String {
        let context = Context {
            home: home(),
            commands: BTreeMap::new(),
        };
        let edited = updated(bytes.as_bytes(), recorded, &context).unwrap();
        String::from_utf8(edited).unwrap()
    }

    /// Each top-level key with a default has a line in `text` that reads with no problem.
    fn every_key_has_a_line(text: &str) -> super::super::resolve::Read {
        let read = super::super::resolve::resolve(
            text.as_bytes(),
            &super::super::resolve::Known::default(),
            None,
        )
        .unwrap();
        // The only problem is a line the person wrote that names no key.
        assert!(
            read.problems
                .iter()
                .all(|problem| problem.member.as_deref() == Some("mystery")),
            "{:?}\n{text}",
            read.problems
        );
        for key in catalogue()
            .keys
            .iter()
            .filter(|key| key.takes(Scope::Global))
        {
            let added = !key.default.is_null() && key.default_today.is_none() && !key.unread;
            if added {
                assert!(
                    read.line(&key.key, &Target::Global).is_some(),
                    "{}",
                    key.key
                );
            }
        }
        // A key whose default the runtime doesn't use yet gets no line, which would misstate it.
        assert!(!text.contains("scheduled_and_confirmed_first"), "{text}");
        for line in text.lines() {
            let body = line.trim_start().trim_start_matches("# ");
            assert!(line.chars().count() <= 80 || !body.contains(' '), "{line}");
        }
        read
    }

    /// The header is the one the contract's example shows.
    #[test]
    fn the_header_is_the_contracts() {
        let text = overcoil_fixtures::spec_text("storage/settings-file.md").unwrap();
        let start = text.find("```yaml\n").unwrap() + "```yaml\n".len();
        let header: String = text[start..]
            .lines()
            .take_while(|line| line.starts_with('#'))
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(HEADER, header);
        assert!(super::super::template(None).starts_with(SETUP_HEADER));
        assert!(!HEADER.contains("overcoil settings"));
        assert!(!SETUP_HEADER.contains("overcoil settings"));
        for header in [REFERENCE_HEADER, EARLIER_HEADER, SETUP_HEADER] {
            let invalid = format!("{header}- 1\n");
            assert_eq!(migrated(invalid.as_bytes()), None);
            let crlf =
                format!("{header}\nruns:\n  queue_limit: 42  # custom\n").replace('\n', "\r\n");
            let upgraded = String::from_utf8(migrated(crlf.as_bytes()).unwrap()).unwrap();
            assert!(upgraded.starts_with(&HEADER.replace('\n', "\r\n")));
            assert!(upgraded.ends_with("  queue_limit: 42  # custom\r\n"));
            assert!(!upgraded.replace("\r\n", "").contains('\n'));
        }
    }

    #[test]
    fn the_reference_header_is_replaced_only_while_intact() {
        let body = "# A note I wrote.\nruns:\n  # Keep my limit.\n  queue_limit: 42  # work\n";
        for eol in ["\n", "\r\n"] {
            let earlier = format!("{REFERENCE_HEADER}{body}").replace('\n', eol);
            let expected = format!("{HEADER}{body}").replace('\n', eol);
            let migrated_file = migrated(earlier.as_bytes()).unwrap();
            assert_eq!(migrated_file, expected.as_bytes());
            assert_eq!(migrated(&migrated_file), None);
            let custom = earlier.replacen("You or your agent", "Only my editor", 1);
            assert_eq!(migrated(custom.as_bytes()), None);
            let broken = format!("{earlier}commands: [");
            assert_eq!(migrated(broken.as_bytes()), None);
        }
        let custom = REFERENCE_HEADER.replacen("You or your agent", "Only my editor", 1);
        // A blank line separates the generated header from comments belonging to a
        // section. Without it the whole block belongs to that section and travels with it.
        let together = update(&format!("{custom}{body}"), &Recorded::new());
        assert!(together.contains(&format!("{custom}{body}")));
        let full = update(&format!("{custom}\n{body}"), &Recorded::new());
        assert!(full.starts_with(&custom));
        assert!(full.contains("  # Keep my limit.\n  queue_limit: 42  # work\n"));
        assert!(full.contains("# A note I wrote.\n"));
        assert_eq!(
            updated(full.as_bytes(), &Recorded::new(), &Context::default()),
            None
        );
    }

    /// The file an earlier release wrote gets the current header, the block of each key it
    /// holds, and every key it lacks with its block, at its section's end; its values and its
    /// trailing comments stay, and bringing it up to date again changes nothing.
    #[test]
    fn the_file_an_earlier_release_wrote_is_brought_up_to_date() {
        let earlier = super::super::template(Some(overcoil_protocol::ops::AgentName::ClaudeCode))
            .replacen(SETUP_HEADER, EARLIER_HEADER, 1);
        let text = update(&earlier, &Recorded::new());
        assert!(text.starts_with(HEADER), "{text}");
        let read = every_key_has_a_line(&text);
        assert_eq!(
            read.line("agent.use", &Target::Global)
                .map(|line| &line.value),
            Some(&SettingValue::Text("claude-code".to_owned()))
        );
        for kept in [
            "  when_a_run_finishes: failures    # all, failures or none\n",
            "appearance: system    # or light, dark\n",
            "  use: claude-code        # or codex\n",
        ] {
            assert!(text.contains(kept), "{kept}");
        }
        // A key it held has its block directly above its line.
        let mut above = block(key("runs.at_the_same_time"), &Target::Global, "", 2).join("\n");
        above.push_str("\n  at_the_same_time: 4\n");
        assert!(text.contains(&above), "{text}");
        // A key it lacked joins its section after the section's last key.
        let mut joined = String::from("  keep_mac_awake: false\n");
        joined.push_str(&block(key("runs.queue_limit"), &Target::Global, "", 2).join("\n"));
        joined.push_str("\n  queue_limit: 64\n");
        assert!(text.contains(&joined), "{text}");
        let mut lacked = block(key("auto_update"), &Target::Global, "", 0).join("\n");
        lacked.push_str("\nauto_update: true\n");
        assert!(text.ends_with(&lacked), "{text}");
        let context = Context::default();
        assert_eq!(updated(text.as_bytes(), &Recorded::new(), &context), None);
    }

    /// Neither a fresh file nor one brought up to date gains a line for a key nothing reads. A
    /// line the person wrote for one stays, reads with no problem and gains no sibling.
    #[test]
    fn a_key_nothing_reads_gets_no_line() {
        let unread: Vec<&str> = catalogue()
            .keys
            .iter()
            .filter(|key| key.unread)
            .map(|key| key.key.as_str())
            .collect();
        assert_eq!(
            unread,
            ["git.morning_sync.enabled", "git.morning_sync.time"]
        );
        let fresh = super::super::template(None);
        let earlier = fresh.replacen(SETUP_HEADER, EARLIER_HEADER, 1);
        for before in [fresh.as_str(), &earlier, "runs:\n  at_the_same_time: 2\n"] {
            assert!(!before.contains("git:"), "{before}");
            let text = update(before, &Recorded::new());
            let read = every_key_has_a_line(&text);
            assert!(!text.contains("git:"), "{text}");
            for name in &unread {
                assert!(read.line(name, &Target::Global).is_none(), "{name}");
            }
        }

        let mine = "git:\n  morning_sync:\n    enabled: false\n";
        let text = update(mine, &Recorded::new());
        assert!(text.contains(mine), "{text}");
        let read = every_key_has_a_line(&text);
        assert_eq!(
            read.line("git.morning_sync.enabled", &Target::Global)
                .map(|line| &line.value),
            Some(&SettingValue::Bool(false))
        );
        assert!(
            read.line("git.morning_sync.time", &Target::Global)
                .is_none()
        );
    }

    /// The person's own file keeps every byte it had, in its order, and the keys it lacks are
    /// added around them; a file that isn't YAML in the subset is left as it is.
    #[test]
    fn a_persons_own_file_keeps_its_lines_and_gains_the_rest() {
        let mine = "# Mine.\nruns:\n  at_the_same_time: 2  # two at once\nmystery: 1\n";
        let text = update(mine, &Recorded::new());
        every_key_has_a_line(&text);
        let at = text.find("# Mine.\nruns:\n  at_the_same_time: 2  # two at once\n");
        assert!(at.is_some(), "{text}");
        assert!(text.contains("\nmystery: 1\n"), "{text}");
        assert!(!text.starts_with(HEADER));
        let context = Context::default();
        assert_eq!(updated(b"runs: [\n", &Recorded::new(), &context), None);
    }

    /// A safety key is added at its value in force, the chain's or the store's, so the read
    /// that follows records and proposes nothing: `auto_update: true` added to a file that
    /// lacked it is the default in force, never the person turning it on.
    #[test]
    fn an_added_safety_line_states_the_value_in_force_and_asks_nothing() {
        for (auto_update, kept_days) in [(None, None), (Some(false), Some(7))] {
            let mut recorded = Recorded::new();
            if let Some(on) = auto_update {
                recorded.insert(
                    ("auto_update".to_owned(), Target::Global),
                    SettingValue::Bool(on),
                );
            }
            if let Some(days) = kept_days {
                recorded.insert(
                    ("retention.run_payload_age_days".to_owned(), Target::Global),
                    SettingValue::Integer(days),
                );
            }
            let text = update("runs:\n  at_the_same_time: 2\n", &recorded);
            let read = every_key_has_a_line(&text);
            assert_eq!(
                read.line("auto_update", &Target::Global)
                    .map(|line| &line.value),
                Some(&SettingValue::Bool(auto_update.unwrap_or(true)))
            );
            assert_eq!(
                read.line("retention.run_payload_age_days", &Target::Global)
                    .map(|line| &line.value),
                Some(&SettingValue::Integer(kept_days.unwrap_or(30)))
            );
            let judgement = super::super::safety::judge(
                &read,
                &Default::default(),
                1,
                0,
                &[],
                &recorded,
                &mut || "page".to_owned(),
            );
            assert_eq!(judgement.records, vec![]);
            assert!(
                judgement.rows.iter().all(|row| row.proposal.is_none()),
                "{:?}",
                judgement.rows
            );
        }
    }
}
