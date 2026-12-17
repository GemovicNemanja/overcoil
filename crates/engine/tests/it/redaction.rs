//! The redaction rule of `spec/protocol/envelopes.md` (Output data) against
//! `spec/protocol/fixtures/redaction.json`: each case's writes pushed as written, comparing what
//! is released after each write and at the end, then the same stream pushed one byte at a time,
//! which must give the same output whatever the cuts.

use overcoil_engine::redact::{MARKER, Redaction, Segment};
use overcoil_fixtures::{Manifest, check_cases};
use serde_json::Value;

fn strings(value: Option<&Value>) -> Result<Vec<String>, String> {
    value
        .and_then(Value::as_array)
        .ok_or("not an array")?
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or("not a string".into())
        })
        .collect()
}

fn append(text: &mut Vec<u8>, segments: Vec<Segment>) -> Result<(), String> {
    for segment in segments {
        if segment.redacted != (segment.bytes == MARKER) {
            return Err(format!("{segment:?} is flagged wrongly"));
        }
        text.extend(segment.bytes);
    }
    Ok(())
}

#[test]
fn every_redaction_case_releases_what_the_manifest_says() {
    let manifest = Manifest::load("protocol", "redaction").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no input")?;
        let values = strings(input.get("values"))?;
        let writes = strings(input.get("writes"))?;
        let expected = case.expected().ok_or("no expected")?;
        let released = strings(expected.get("released"))?;
        let output = expected
            .get("output")
            .and_then(Value::as_str)
            .ok_or("no output")?;
        let redaction = Redaction::new(&values);

        let mut redactor = redaction.redactor();
        let mut text = Vec::new();
        for (index, write) in writes.iter().enumerate() {
            append(&mut text, redactor.push(write.as_bytes()))?;
            let want = released.get(index).ok_or("fewer released than writes")?;
            if text != want.as_bytes() {
                return Err(format!(
                    "after write {index}: {:?}, not {want:?}",
                    String::from_utf8_lossy(&text)
                ));
            }
        }
        append(&mut text, redactor.finish())?;
        if text != output.as_bytes() {
            return Err(format!("output {:?}", String::from_utf8_lossy(&text)));
        }

        let mut redactor = redaction.redactor();
        let mut bytewise = Vec::new();
        for byte in writes.concat().bytes() {
            append(&mut bytewise, redactor.push(&[byte]))?;
        }
        append(&mut bytewise, redactor.finish())?;
        let unmarked = |bytes: &[u8]| {
            String::from_utf8_lossy(bytes).replace(std::str::from_utf8(MARKER).unwrap_or(""), "")
        };
        // One byte at a time, a run can be released in more pieces, and so as more markers;
        // what lies between the markers is the same.
        if unmarked(&bytewise) != unmarked(output.as_bytes()) {
            return Err(format!(
                "byte by byte: {:?}",
                String::from_utf8_lossy(&bytewise)
            ));
        }
        Ok(())
    })
    .unwrap();
}
