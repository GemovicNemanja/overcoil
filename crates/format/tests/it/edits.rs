//! `timing-edits.json`: a schedule entry's timing rewritten as `decision.set_schedule_timing`
//! writes it, byte for byte, into a file that stays valid and holds the new timing at the entry.

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_format::schedule::Timing;
use overcoil_format::{Document, Severity, parse_document, set_schedule_timing};
use serde_json::Value;

/// The timing the entry at `position` of a file's `schedule` holds.
fn timing_at(bytes: &[u8], position: usize) -> Result<Timing, String> {
    let parsed = parse_document(bytes);
    if let Some(error) = parsed
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.severity == Severity::Error)
    {
        return Err(format!("the file is invalid: {error:?}"));
    }
    let entries = match parsed.document.ok_or("no document")? {
        Document::V1(command) => command.frontmatter.schedule,
        Document::V2(command) => command.frontmatter.schedule,
    }
    .unwrap_or_default();
    entries
        .get(position)
        .map(|entry| entry.timing.clone())
        .ok_or_else(|| format!("no entry at {position}"))
}

#[test]
fn a_timing_edit_writes_exactly_the_recorded_file() {
    let manifest = Manifest::load("format", "timing-edits").unwrap();
    check_cases(&manifest, |case| {
        let input = manifest
            .input_bytes(case.input().ok_or("input")?)
            .map_err(|e| e.to_string())?;
        let output = manifest
            .input_bytes(case.member("output").ok_or("output")?)
            .map_err(|e| e.to_string())?;
        let position = case
            .member("position")
            .and_then(Value::as_u64)
            .and_then(|position| usize::try_from(position).ok())
            .ok_or("position")?;
        let timing = case.member("timing").ok_or("timing")?;
        let wanted: Timing = serde_json::from_value(timing.clone()).map_err(|e| e.to_string())?;
        if timing_at(&input, position)? == wanted {
            return Err("the input already holds the timing".to_owned());
        }
        let written = set_schedule_timing(&input, position, timing).map_err(|e| e.to_string())?;
        if written != output {
            return Err(format!(
                "wrote\n{}\nnot\n{}",
                String::from_utf8_lossy(&written),
                String::from_utf8_lossy(&output)
            ));
        }
        if timing_at(&written, position)? != wanted {
            return Err("the written entry doesn\u{2019}t hold the timing".to_owned());
        }
        Ok(())
    })
    .unwrap();
}
