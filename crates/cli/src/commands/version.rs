//! `overcoil --version`: the CLI version, the protocol versions it speaks and the JSON output
//! versions it writes. It never connects.

use std::io;

use serde_json::{Map, Value};

use overcoil_protocol::cli_output::VersionResult;

use crate::document::Outcome;
use crate::{CLI_VERSION, OUTPUT_VERSIONS, PROTOCOL_VERSIONS, Streams};

pub fn outcome() -> Outcome {
    let result = VersionResult {
        cli_version: CLI_VERSION.to_owned(),
        protocol_versions: PROTOCOL_VERSIONS.to_vec(),
        output_versions: OUTPUT_VERSIONS.to_vec(),
    };
    match serde_json::to_value(&result) {
        Ok(Value::Object(map)) => Outcome::ok("version", map),
        _ => Outcome::ok("version", Map::new()),
    }
}

pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let versions = |name: &str| -> String {
        result
            .get(name)
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    writeln!(
        streams.stdout,
        "overcoil {}",
        result
            .get("cli_version")
            .and_then(Value::as_str)
            .unwrap_or_default()
    )?;
    writeln!(
        streams.stdout,
        "protocol versions: {}",
        versions("protocol_versions")
    )?;
    writeln!(
        streams.stdout,
        "output versions: {}",
        versions("output_versions")
    )
}
