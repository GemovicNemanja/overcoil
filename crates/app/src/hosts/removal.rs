//! Taking Overcoil's server out of a host's configuration (`spec/storage/host-cleanup.md`). A
//! server is Overcoil's when its parsed values are exactly what Connect writes; how it is
//! written, where it stands and who saved the file last don't matter. Only the server's own
//! bytes go, and the edited text must read back as the original without it.

use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::{self, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::files::{self, Exchange, Unsaved};
use super::{SERVER_NAME, claude_entry, config_path, removal_backup_path, server_args};
use crate::core::AgentHost;
use crate::core::placement::installed_locations;
use crate::installation::CLI_IN_BUNDLE;

/// How often a removal starts again from a version another program just saved.
const ATTEMPTS: usize = 5;

/// What a removal did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removal {
    /// The server is out of the file.
    Removed,
    /// There is no file, or no server of the name in it.
    Absent,
    /// The server of the name isn't what Overcoil writes, so it stays.
    Different,
}

/// Why a removal left the file as it was. No reason quotes the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalFailure {
    /// The file doesn't parse or names a key twice, or the server's bytes can't be taken out
    /// without anything else, such as a comment inside them.
    Unclear,
    /// The file couldn't be read or written.
    File,
    /// The copy beside the file couldn't be made.
    Backup,
    /// Another program kept saving the file.
    Busy,
}

/// The programs a server of Overcoil's can run: the command-line tool in the app at either place
/// it is installed, whether or not that copy is still there. An update leaves the path as it is,
/// and a copy moved between the two leaves the earlier one in the file.
pub fn installed_programs(home: &Path) -> Vec<PathBuf> {
    installed_locations(Some(home))
        .into_iter()
        .map(|app| app.join(CLI_IN_BUNDLE))
        .collect()
}

/// Takes Overcoil's server out of `host`'s configuration under `home`. The file is copied first,
/// for its owner alone to read, over the copy the removal before this one made. Whether the host
/// is still connected isn't asked here: the caller has revoked it.
pub fn remove(
    platform: &dyn Exchange,
    home: &Path,
    host: AgentHost,
) -> Result<Removal, RemovalFailure> {
    let path = config_path(home, host);
    let programs = installed_programs(home);
    for _ in 0..ATTEMPTS {
        let Some(document) = files::read(&path).map_err(|_| RemovalFailure::File)? else {
            return Ok(Removal::Absent);
        };
        let text = std::str::from_utf8(&document.bytes).map_err(|_| RemovalFailure::Unclear)?;
        let edited = match without_server(host, text, &programs) {
            Some(Edited::Text(edited)) => edited,
            Some(Edited::Absent) => return Ok(Removal::Absent),
            Some(Edited::Different) => return Ok(Removal::Different),
            None => return Err(RemovalFailure::Unclear),
        };
        files::overwrite(&removal_backup_path(&path), &document.bytes, 0o600)
            .map_err(|_| RemovalFailure::Backup)?;
        match files::replace(platform, &document, edited.as_bytes()) {
            Ok(()) => return Ok(Removal::Removed),
            Err(Unsaved::Overtaken) => {}
            Err(Unsaved::Failed(_)) => return Err(RemovalFailure::File),
        }
    }
    Err(RemovalFailure::Busy)
}

/// A file's text without Overcoil's server, or why there is none to take out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edited {
    Text(String),
    Absent,
    Different,
}

/// Edits `text`, parsed whole and strictly first; none when it doesn't parse or can't be edited
/// alone. A file of nothing but whitespace holds no server.
pub fn without_server(host: AgentHost, text: &str, programs: &[PathBuf]) -> Option<Edited> {
    if text.trim().is_empty() {
        return Some(Edited::Absent);
    }
    match host {
        AgentHost::ClaudeCode => without_json_server(text, programs),
        AgentHost::Codex => without_toml_server(text, programs),
    }
}

/// `text` without the bytes of each range.
fn cut(text: &str, ranges: &[Range<usize>]) -> String {
    text.char_indices()
        .filter(|(at, _)| !ranges.iter().any(|range| range.contains(at)))
        .map(|(_, c)| c)
        .collect()
}

fn without_json_server(text: &str, programs: &[PathBuf]) -> Option<Edited> {
    let mut expected = parse_json(text)?;
    let Some(entry) = expected
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(SERVER_NAME))
    else {
        return Some(Edited::Absent);
    };
    let ours = programs
        .iter()
        .filter_map(|program| program.to_str())
        .any(|program| entry == claude_entry(program));
    if !ours {
        return Some(Edited::Different);
    }
    let top = members(text, text.find('{')?)?;
    let servers = top.iter().find(|member| member.key == "mcpServers")?;
    let inside = members(text, servers.value.start)?;
    let server = inside.iter().find(|member| member.key == SERVER_NAME)?;
    // The comma after it goes along, or the one before when it is the last.
    let comma = server.comma_after.or(server.comma_before);
    let edited = cut(
        text,
        &[
            server.start..server.value.end,
            comma.map_or(0..0, |at| at..at + 1),
        ],
    );
    (parse_json(&edited)? == expected).then_some(Edited::Text(edited))
}

/// One member of a JSON object, by byte offsets into the text.
struct Member {
    key: String,
    /// The key's opening quote.
    start: usize,
    value: Range<usize>,
    comma_before: Option<usize>,
    comma_after: Option<usize>,
}

/// The members of the object whose brace is at `open`, in text that already parsed as JSON; none
/// when the text isn't what a parsed one would be.
fn members(text: &str, open: usize) -> Option<Vec<Member>> {
    let bytes = text.as_bytes();
    let next = |from: usize| {
        (from..bytes.len()).find(|at| !matches!(bytes[*at], b' ' | b'\t' | b'\n' | b'\r'))
    };
    if bytes.get(open) != Some(&b'{') {
        return None;
    }
    let mut found: Vec<Member> = Vec::new();
    let mut at = next(open + 1)?;
    let mut comma_before = None;
    while bytes[at] != b'}' {
        let start = at;
        let key_end = string_end(bytes, start)?;
        let key = serde_json::from_str(text.get(start..key_end)?).ok()?;
        let colon = next(key_end)?;
        if bytes[colon] != b':' {
            return None;
        }
        let value_start = next(colon + 1)?;
        let value = value_start..value_end(bytes, value_start)?;
        let after = next(value.end)?;
        let comma_after = (bytes[after] == b',').then_some(after);
        found.push(Member {
            key,
            start,
            value,
            comma_before,
            comma_after,
        });
        comma_before = comma_after;
        at = match comma_after {
            Some(comma) => next(comma + 1)?,
            None if bytes[after] == b'}' => after,
            None => return None,
        };
    }
    Some(found)
}

/// The offset after the string whose opening quote is at `start`.
fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut at = start + 1;
    loop {
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            b'\\' => at += 2,
            _ => at += 1,
        }
    }
}

/// The offset after the value that starts at `start`.
fn value_end(bytes: &[u8], start: usize) -> Option<usize> {
    if !matches!(bytes.get(start)?, b'"' | b'{' | b'[') {
        return (start..bytes.len()).find(|end| {
            matches!(
                bytes[*end],
                b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r'
            )
        });
    }
    let mut at = start;
    let mut depth = 0usize;
    loop {
        match bytes.get(at)? {
            b'"' => at = string_end(bytes, at)?,
            b'{' | b'[' => {
                depth += 1;
                at += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                at += 1;
            }
            _ => at += 1,
        }
        if depth == 0 {
            return Some(at);
        }
    }
}

fn parse_json(text: &str) -> Option<Value> {
    serde_json::from_str::<Strict>(text)
        .ok()
        .map(|strict| strict.0)
}

/// A JSON value none of whose objects names a key twice. Keys are compared after their escapes
/// are read, so two spellings of one key are the same key.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Self)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(Strict(value)) = seq.next_element()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut object = Map::new();
        while let Some((key, Strict(value))) = map.next_entry::<String, Strict>()? {
            if object.insert(key, value).is_some() {
                return Err(de::Error::custom("a key appears twice"));
            }
        }
        Ok(Value::Object(object))
    }
}

fn without_toml_server(text: &str, programs: &[PathBuf]) -> Option<Edited> {
    let mut expected: toml::Table = text.parse().ok()?;
    let Some(servers) = expected
        .get_mut("mcp_servers")
        .and_then(toml::Value::as_table_mut)
    else {
        return Some(Edited::Absent);
    };
    let Some(entry) = servers.remove(SERVER_NAME) else {
        return Some(Edited::Absent);
    };
    let none_left = servers.is_empty();
    let Some(program) = programs
        .iter()
        .filter_map(|program| program.to_str())
        .find(|program| entry == codex_entry(program))
    else {
        return Some(Edited::Different);
    };
    let edited = cut(text, &toml_server_ranges(text, program)?);
    let read: toml::Table = edited.parse().ok()?;
    // The server's own header can be all that made the table of servers, which then goes too.
    if none_left && !read.contains_key("mcp_servers") {
        expected.remove("mcp_servers");
    }
    (read == expected).then_some(Edited::Text(edited))
}

fn codex_entry(program: &str) -> toml::Value {
    let text = |text: &str| toml::Value::String(text.to_owned());
    let args = server_args(AgentHost::Codex).into_iter().map(text);
    toml::Value::Table(toml::Table::from_iter([
        ("command".to_owned(), text(program)),
        ("args".to_owned(), toml::Value::Array(args.collect())),
    ]))
}

type Item<'t, 'i> = (
    &'t Spanned<toml::de::DeString<'i>>,
    &'t Spanned<DeValue<'i>>,
);

/// The bytes of the server in a file that parses and holds it: its header and assignments with
/// their line endings, or its member and one comma inside an inline table. A comment beside or
/// between them stays; none when one is inside a value.
fn toml_server_ranges(text: &str, program: &str) -> Option<Vec<Range<usize>>> {
    let file = DeTable::parse(text).ok()?.into_inner();
    let (_, servers) = item(&file, "mcp_servers")?;
    let (key, server) = item(servers.get_ref().as_table()?, SERVER_NAME)?;
    let inline = |value: &Spanned<DeValue<'_>>| text[value.span()].starts_with('{');
    // A comment inside a value is the person's, and nothing would be left to hold it. The values
    // hold no `#` but one the program's path has.
    let comment = |value: &Spanned<DeValue<'_>>| {
        text[value.span()].matches('#').count() > program.matches('#').count()
    };

    if inline(server) {
        if comment(server) {
            return None;
        }
        if !inline(servers) {
            return Some(vec![statement(text, key.span().start, server.span().end)?]);
        }
        let bytes = key.span().start..server.span().end;
        let blank = |c: char| c.is_whitespace();
        let after = text[bytes.end..].trim_start_matches(blank);
        let before = text[..bytes.start].trim_end_matches(blank);
        let comma = if after.starts_with(',') {
            let at = text.len() - after.len();
            at..at + 1
        } else if before.ends_with(',') {
            before.len() - 1..before.len()
        } else {
            0..0
        };
        return Some(vec![bytes, comma]);
    }

    let mut ranges = Vec::new();
    if text[server.span()].starts_with('[') {
        ranges.push(statement(text, server.span().start, server.span().end)?);
    }
    for (key, value) in server.get_ref().as_table()? {
        if comment(value) {
            return None;
        }
        ranges.push(statement(text, key.span().start, value.span().end)?);
    }
    Some(ranges)
}

fn item<'t, 'i>(table: &'t DeTable<'i>, name: &str) -> Option<Item<'t, 'i>> {
    table.iter().find(|(key, _)| key.get_ref() == name)
}

/// The line or lines a statement from `start` to `end` takes, its line ending included. With a
/// comment after it, only the statement goes and the comment keeps the line.
fn statement(text: &str, start: usize, end: usize) -> Option<Range<usize>> {
    let start = text[..start].rfind('\n').map_or(0, |at| at + 1);
    let rest = &text[end..];
    let line = rest.trim_start_matches([' ', '\t']);
    let end = text.len() - line.len();
    let ending = if line.starts_with("\r\n") {
        2
    } else if line.starts_with('\n') {
        1
    } else if line.is_empty() || line.starts_with('#') {
        0
    } else {
        return None;
    };
    Some(start..end + ending)
}
