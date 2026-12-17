//! Edits to an existing command file that preserve untouched spans (`ARCHITECTURE.md` §3.8).
//!
//! Each edit replaces exactly one span, a frontmatter member's node or the Run block's content
//! lines, with bytes written the way [`serialize`](crate::serialize) writes them. Every byte
//! before the span keeps its offset, and every byte after it keeps its distance from the end, so
//! prose, comments, key order and the style of every other member survive. The result is bytes,
//! not a verdict: the caller parses them to learn whether the edited file is valid.

use serde_json::Value;

use crate::body;
use crate::diagnostic::{Diagnostic, DiagnosticCode, Severity};
use crate::lines::{line_bounds, next_line_start};
use crate::parse::{Layout, layout};
use crate::serialize::{flow_text, member_yaml, timing_yaml, write_member};
use crate::validate::{TOP_LEVEL, TOP_LEVEL_2, Version};
use crate::yaml::{Entry, Value as YamlValue};

/// Why an edit couldn't locate the bytes it replaces.
#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    /// The file fails one of the stages before the document stage, or its frontmatter isn't a
    /// mapping, so no member can be located.
    Unparseable(Diagnostic),
    /// The member isn't one the frontmatter may hold.
    UnknownMember(String),
    /// The body has no Run block to replace; the diagnostics say why.
    NoRunBlock(Vec<Diagnostic>),
    /// A line of the new source would close the Run block's fence.
    SourceClosesFence,
    /// The frontmatter's `schedule` has no entry at the position, or that entry no `timing`.
    NoScheduleEntry(usize),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unparseable(diagnostic) => {
                write!(f, "the file can\u{2019}t be edited: {}", diagnostic.code)
            }
            Self::UnknownMember(key) => write!(f, "`{key}` isn\u{2019}t a frontmatter member"),
            Self::NoRunBlock(_) => write!(f, "the file has no Run block"),
            Self::SourceClosesFence => {
                write!(f, "a source line would close the Run block\u{2019}s fence")
            }
            Self::NoScheduleEntry(position) => {
                write!(
                    f,
                    "the schedule has no entry with a timing at position {position}"
                )
            }
        }
    }
}

impl std::error::Error for EditError {}

/// Sets a top-level frontmatter member, replacing its node when it's present and appending it to
/// the frontmatter otherwise. The member is one the file's declared version may hold.
pub fn set_member(bytes: &[u8], key: &str, value: &Value) -> Result<Vec<u8>, EditError> {
    let unknown = || EditError::UnknownMember(key.to_owned());
    if !TOP_LEVEL_2.contains(&key) {
        return Err(unknown());
    }
    let layout = layout(bytes).map_err(EditError::Unparseable)?;
    if layout.version == Version::One && !TOP_LEVEL.contains(&key) {
        return Err(unknown());
    }
    let entries = entries(&layout)?;
    let eol = terminator(bytes);
    let mut text = String::new();
    write_member(key, &member_yaml(key, value), 0, &mut text);
    let text = text.trim_end_matches('\n').replace('\n', eol);
    match entries.iter().find(|entry| entry.key == key) {
        Some(entry) => Ok(splice(
            bytes,
            entry.key_span.start as usize,
            entry.value.end(),
            text.as_bytes(),
        )),
        None => {
            let insertion = format!("{text}{eol}");
            Ok(splice(
                bytes,
                layout.text_end,
                layout.text_end,
                insertion.as_bytes(),
            ))
        }
    }
}

/// Removes a top-level frontmatter member with the lines it occupies. A member that isn't
/// present leaves the bytes unchanged.
pub fn remove_member(bytes: &[u8], key: &str) -> Result<Vec<u8>, EditError> {
    let layout = layout(bytes).map_err(EditError::Unparseable)?;
    let entries = entries(&layout)?;
    let Some(entry) = entries.iter().find(|entry| entry.key == key) else {
        return Ok(bytes.to_vec());
    };
    let (start, _) = line_bounds(bytes, entry.key_span.start as usize);
    let end = next_line_start(bytes, entry.value.end());
    Ok(splice(bytes, start, end, &[]))
}

/// Replaces the `timing` of the `schedule` entry at `position`, counted from 0 in written order,
/// with `timing`, and leaves every other byte in place: the entry's other members, the other
/// entries, comments outside the replaced node and the file's line terminator. A timing written
/// in block style is written again in block style from its key, at its key's column, as
/// [`serialize`](crate::serialize) writes one; a timing inside a flow collection, or written as
/// one, is written as one flow mapping on one line in place of its value.
pub fn set_schedule_timing(
    bytes: &[u8],
    position: usize,
    timing: &Value,
) -> Result<Vec<u8>, EditError> {
    let layout = layout(bytes).map_err(EditError::Unparseable)?;
    let entries = entries(&layout)?;
    let missing = || EditError::NoScheduleEntry(position);
    let schedule = entries
        .iter()
        .find(|entry| entry.key == "schedule")
        .ok_or_else(missing)?;
    let YamlValue::Sequence(items) = &schedule.value.value else {
        return Err(missing());
    };
    let item = items.get(position).ok_or_else(missing)?;
    let YamlValue::Mapping(members) = &item.value else {
        return Err(missing());
    };
    let member = members
        .iter()
        .find(|member| member.key == "timing")
        .ok_or_else(missing)?;
    let written = timing_yaml(timing);
    let opens_flow = |at: usize| matches!(bytes.get(at), Some(b'[') | Some(b'{'));
    if opens_flow(schedule.value.start())
        || opens_flow(item.start())
        || opens_flow(member.value.start())
    {
        return Ok(splice(
            bytes,
            member.value.start(),
            member.value.end(),
            flow_text(&written).as_bytes(),
        ));
    }
    let key_start = member.key_span.start as usize;
    let (line_start, _) = line_bounds(bytes, key_start);
    let column = key_start - line_start;
    let mut text = String::new();
    write_member("timing", &written, column, &mut text);
    let text = text
        .get(column..)
        .unwrap_or_default()
        .trim_end_matches('\n')
        .replace('\n', terminator(bytes));
    Ok(splice(
        bytes,
        key_start,
        member.value.end(),
        text.as_bytes(),
    ))
}

/// Replaces the Run block's content lines with `source`, whose lines are LF-terminated, keeping
/// the fences and the runner. The source's line feeds take the file's line terminator.
pub fn set_run_source(bytes: &[u8], source: &str) -> Result<Vec<u8>, EditError> {
    let layout = layout(bytes).map_err(EditError::Unparseable)?;
    let body = body::scan(bytes, layout.body_start, layout.version == Version::Two);
    let Some(run) = body.run else {
        return Err(EditError::NoRunBlock(body.diagnostics));
    };
    let (fence_start, fence_end) = line_bounds(bytes, run.content_start.saturating_sub(1));
    let fence_line = bytes.get(fence_start..fence_end).unwrap_or(&[]);
    let fence_char = fence_line.first().copied().unwrap_or(b'`');
    let fence_len = fence_line.iter().take_while(|&&b| b == fence_char).count();
    let mut normalized = source.to_owned();
    if !normalized.ends_with('\n') {
        normalized.push('\n');
    }
    if normalized
        .split('\n')
        .any(|line| body::is_closing_fence(line.as_bytes(), fence_char, fence_len))
    {
        return Err(EditError::SourceClosesFence);
    }
    let replacement = normalized.replace('\n', terminator(bytes));
    Ok(splice(
        bytes,
        run.content_start,
        run.content_end,
        replacement.as_bytes(),
    ))
}

/// The frontmatter's entries: none for an empty frontmatter, and an error for a frontmatter
/// that isn't a mapping.
fn entries(layout: &Layout) -> Result<&[Entry], EditError> {
    match &layout.root.value {
        YamlValue::Mapping(entries) => Ok(entries),
        YamlValue::Null => Ok(&[]),
        _ => Err(EditError::Unparseable(Diagnostic {
            code: DiagnosticCode::FieldType,
            severity: Severity::Error,
            span: layout.root.span,
            field: Some(String::new()),
            message: Some("The frontmatter must be a mapping.".to_owned()),
        })),
    }
}

/// The file's line terminator, read from its first line, which is `---`.
fn terminator(bytes: &[u8]) -> &'static str {
    if bytes.get(3..5) == Some(b"\r\n".as_slice()) {
        "\r\n"
    } else {
        "\n"
    }
}

/// `bytes` with `start..end` replaced.
fn splice(bytes: &[u8], start: usize, end: usize, replacement: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + replacement.len());
    out.extend_from_slice(bytes.get(..start).unwrap_or(&[]));
    out.extend_from_slice(replacement);
    out.extend_from_slice(bytes.get(end..).unwrap_or(&[]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILE: &str = "---\novercoil: 1\nrisk: low # floor\ncwd: /tmp\nparams:\n  - name: a\n    type: text\n---\n\n## Run\n\n```bash\necho\n```\n";

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn a_present_member_is_replaced_in_place_and_its_comment_stays() {
        let edited = text(set_member(FILE.as_bytes(), "risk", &json!("confirm")).unwrap());
        assert_eq!(
            edited,
            FILE.replacen("risk: low # floor", "risk: confirm # floor", 1)
        );
        let edited = text(
            set_member(
                FILE.as_bytes(),
                "cwd",
                &json!({"workspace": "home", "path": "."}),
            )
            .unwrap(),
        );
        assert_eq!(
            edited,
            FILE.replacen("cwd: /tmp", "cwd:\n  workspace: home\n  path: \".\"", 1)
        );
        let edited = text(set_member(FILE.as_bytes(), "params", &json!([])).unwrap());
        assert_eq!(
            edited,
            FILE.replacen("params:\n  - name: a\n    type: text", "params: []", 1)
        );
    }

    #[test]
    fn an_absent_member_is_appended_and_a_removed_one_takes_its_lines() {
        let edited = text(set_member(FILE.as_bytes(), "title", &json!("T")).unwrap());
        assert_eq!(
            edited,
            FILE.replacen("    type: text\n---", "    type: text\ntitle: T\n---", 1)
        );
        let edited = text(remove_member(FILE.as_bytes(), "params").unwrap());
        assert_eq!(
            edited,
            FILE.replacen("params:\n  - name: a\n    type: text\n", "", 1)
        );
        let edited = text(remove_member(FILE.as_bytes(), "risk").unwrap());
        assert_eq!(edited, FILE.replacen("risk: low # floor\n", "", 1));
        assert_eq!(
            remove_member(FILE.as_bytes(), "title").unwrap(),
            FILE.as_bytes()
        );
        let empty = b"---\n---\n";
        assert_eq!(
            text(set_member(empty, "risk", &json!("low")).unwrap()),
            "---\nrisk: low\n---\n"
        );
    }

    #[test]
    fn edits_follow_the_file_line_terminator() {
        let crlf = FILE.replace('\n', "\r\n");
        let edited = text(
            set_member(
                crlf.as_bytes(),
                "cwd",
                &json!({"workspace": "home", "path": "x"}),
            )
            .unwrap(),
        );
        assert_eq!(
            edited,
            crlf.replacen("cwd: /tmp", "cwd:\r\n  workspace: home\r\n  path: x", 1)
        );
        let edited = text(set_run_source(crlf.as_bytes(), "a\nb\n").unwrap());
        assert_eq!(edited, crlf.replacen("echo\r\n", "a\r\nb\r\n", 1));
    }

    #[test]
    fn the_run_source_is_replaced_between_the_fences() {
        let edited = text(set_run_source(FILE.as_bytes(), "set -e\nls").unwrap());
        assert_eq!(edited, FILE.replacen("echo\n", "set -e\nls\n", 1));
        assert_eq!(
            set_run_source(FILE.as_bytes(), "x\n```\ny\n"),
            Err(EditError::SourceClosesFence)
        );
        assert!(set_run_source(FILE.as_bytes(), "x\n ```\n").is_ok());
        let no_block = "---\nrisk: low\n---\n";
        assert!(matches!(
            set_run_source(no_block.as_bytes(), "x"),
            Err(EditError::NoRunBlock(diagnostics)) if !diagnostics.is_empty()
        ));
    }

    #[test]
    fn refusals_name_their_cause() {
        assert_eq!(
            set_member(FILE.as_bytes(), "hotkey", &json!(1)),
            Err(EditError::UnknownMember("hotkey".to_owned()))
        );
        assert!(matches!(
            set_member(b"no frontmatter", "risk", &json!("low")),
            Err(EditError::Unparseable(d)) if d.code == DiagnosticCode::FrontmatterInvalid
        ));
        assert!(matches!(
            set_member(b"---\n- a\n---\n", "risk", &json!("low")),
            Err(EditError::Unparseable(d)) if d.code == DiagnosticCode::FieldType
        ));
        assert!(matches!(
            set_member(b"---\novercoil: 3\n---\n", "risk", &json!("low")),
            Err(EditError::Unparseable(d)) if d.code == DiagnosticCode::FormatVersionUnsupported
        ));
        // A member only version 2 declares is unknown to a version 1 file.
        assert_eq!(
            set_member(FILE.as_bytes(), "outputs", &json!({})),
            Err(EditError::UnknownMember("outputs".to_owned()))
        );
    }

    const SCHEDULED: &str = "---\novercoil: 1\nrisk: low\nschedule:\n  - timing:\n      kind: daily # morning\n      times: [\"09:00\"]\n      time_zone: UTC\n    inputs:\n      a: x\n  # the second\n  - {timing: {kind: once, local: \"2026-07-01T09:00:00\", time_zone: UTC}, overlap: skip_quietly}\n---\n\n## Run\n\n```bash\necho\n```\n";

    #[test]
    fn a_block_timing_is_written_again_in_block_style_at_its_column() {
        let weekly = json!({"kind": "weekly", "time_zone": "Europe/Belgrade", "days": ["monday", "friday"], "times": ["08:30"]});
        let edited = text(set_schedule_timing(SCHEDULED.as_bytes(), 0, &weekly).unwrap());
        assert_eq!(
            edited,
            SCHEDULED.replacen(
                "kind: daily # morning\n      times: [\"09:00\"]\n      time_zone: UTC",
                "kind: weekly\n      days: [monday, friday]\n      times: [\"08:30\"]\n      time_zone: Europe/Belgrade",
                1
            )
        );
        // The timing's key needn't be its entry's first member.
        let later = SCHEDULED.replacen(
            "  - timing:\n      kind: daily # morning\n      times: [\"09:00\"]\n      time_zone: UTC\n    inputs:\n      a: x\n",
            "  - inputs:\n      a: x\n    timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}\n",
            1,
        );
        let interval =
            json!({"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600});
        assert_eq!(
            text(set_schedule_timing(later.as_bytes(), 0, &interval).unwrap()),
            later.replacen(
                "{kind: daily, times: [\"09:00\"], time_zone: UTC}",
                "{kind: interval, anchor: \"2026-06-01T00:00:00Z\", every_seconds: 3600}",
                1
            ),
            "a timing written as a flow mapping stays one"
        );
    }

    #[test]
    fn a_timing_inside_a_flow_entry_is_written_as_one_flow_mapping() {
        let daily = json!({"kind": "daily", "times": ["07:00", "19:00"], "time_zone": "UTC"});
        let edited = text(set_schedule_timing(SCHEDULED.as_bytes(), 1, &daily).unwrap());
        assert_eq!(
            edited,
            SCHEDULED.replacen(
                "{kind: once, local: \"2026-07-01T09:00:00\", time_zone: UTC}",
                "{kind: daily, times: [\"07:00\", \"19:00\"], time_zone: UTC}",
                1
            )
        );
        let crlf = SCHEDULED.replace('\n', "\r\n");
        let once = json!({"kind": "once", "local": "2026-08-01T10:00:00", "time_zone": "UTC"});
        assert_eq!(
            text(set_schedule_timing(crlf.as_bytes(), 0, &once).unwrap()),
            crlf.replacen(
                "kind: daily # morning\r\n      times: [\"09:00\"]\r\n      time_zone: UTC",
                "kind: once\r\n      local: \"2026-08-01T10:00:00\"\r\n      time_zone: UTC",
                1
            )
        );
    }

    #[test]
    fn a_timing_edit_names_a_missing_entry() {
        let daily = json!({"kind": "daily", "times": ["07:00"], "time_zone": "UTC"});
        assert_eq!(
            set_schedule_timing(SCHEDULED.as_bytes(), 2, &daily),
            Err(EditError::NoScheduleEntry(2))
        );
        assert_eq!(
            set_schedule_timing(FILE.as_bytes(), 0, &daily),
            Err(EditError::NoScheduleEntry(0))
        );
    }

    #[test]
    fn a_version_2_file_is_edited_as_a_version_1_file_is() {
        let file = "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: x\n---\n\n## Run\n\n```flow\nsteps: []\n```\n";
        let without = text(remove_member(file.as_bytes(), "id").unwrap());
        assert_eq!(
            without,
            file.replacen("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "", 1)
        );
        let edited =
            text(set_member(without.as_bytes(), "outputs", &json!({"type": "object"})).unwrap());
        assert_eq!(
            edited,
            without.replacen("name: x\n---", "name: x\noutputs:\n  type: object\n---", 1)
        );
        let edited = text(set_run_source(file.as_bytes(), "steps: [a]").unwrap());
        assert_eq!(edited, file.replacen("steps: []", "steps: [a]", 1));
    }
}
