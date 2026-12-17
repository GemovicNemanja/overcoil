//! String arguments become typed inputs as `spec/protocol/fixtures/arguments.json` states: the
//! command line is parsed as `run <command> <arguments>`, `--inputs-json -` reads the case's
//! `inputs_json` value, and the inputs are converted against the case's declarations.

use std::ffi::OsString;

use overcoil_cli::args::{self, Command};
use overcoil_cli::inputs;
use overcoil_fixtures::{Manifest, check_cases};
use overcoil_format::v2::Parameter;
use serde_json::{Map, Value, json};

/// Runs one case: the argument parser, then the conversion against the declarations.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn convert_case(input: &Value) -> Result<Map<String, Value>, Value> {
        let declared: Vec<Parameter> = serde_json::from_value(input["params"].clone()).unwrap();
        let mut argv: Vec<OsString> = vec![OsString::from("run"), OsString::from("some-command")];
        argv.extend(
            input["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| OsString::from(arg.as_str().unwrap())),
        );
        let run = match args::parse(&argv) {
            Ok(invocation) => match invocation.command {
                Command::Run(run) => run,
                other => panic!("the arguments parse as run, not {other:?}"),
            },
            Err(_) => return Err(json!({"code": "usage_error", "field": null})),
        };
        let inputs_json = match run.inputs_json.as_deref() {
            Some("-") => Some(inputs::require_object(input["inputs_json"].clone(), "-")),
            Some(other) => panic!("the fixtures read --inputs-json from stdin, not {other}"),
            None => None,
        };
        let inputs_json = match inputs_json {
            Some(Ok(object)) => Some(object),
            Some(Err(error)) => return Err(json!({"code": error.code, "field": error.field})),
            None => None,
        };
        inputs::convert(&declared, &run.params, inputs_json).map_err(|error| {
            let mut expected = json!({"code": error.code, "field": error.field});
            if let Some(constraint) = error.details.get("constraint") {
                expected["constraint"] = constraint.clone();
            }
            expected
        })
    }
}

use helpers::*;

#[test]
fn arguments_convert_as_the_fixtures_state() {
    let manifest = Manifest::load("protocol", "arguments").unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().unwrap()["json"];
        assert_eq!(
            input["overcoil_cli"], 1,
            "{}: the fixture's version",
            case.name
        );
        let expected = case.expected().unwrap();
        match convert_case(input) {
            Ok(inputs) => {
                let wanted = expected
                    .get("inputs")
                    .ok_or_else(|| format!("converted, but the case expects {expected}"))?;
                if Value::Object(inputs.clone()) != *wanted {
                    return Err(format!("converted to {inputs:?}, expected {wanted}"));
                }
            }
            Err(error) => {
                if expected.get("inputs").is_some() {
                    return Err(format!("refused with {error}, expected {expected}"));
                }
                for key in ["code", "field", "constraint"] {
                    if expected.get(key) != error.get(key) && expected.get(key).is_some() {
                        return Err(format!("refused with {error}, expected {expected}"));
                    }
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_param_value_that_is_not_utf8_is_refused_by_encoding() {
    use std::os::unix::ffi::OsStringExt;
    let declared: Vec<Parameter> =
        serde_json::from_value(json!([{"name": "message", "type": "text"}])).unwrap();
    let argv = vec![
        OsString::from("run"),
        OsString::from("x"),
        OsString::from("--param"),
        OsString::from_vec(b"message=\xff".to_vec()),
    ];
    let Command::Run(run) = args::parse(&argv).unwrap().command else {
        panic!("a run");
    };
    let error = inputs::convert(&declared, &run.params, None).unwrap_err();
    assert_eq!(error.code, "invalid_input");
    assert_eq!(error.details["constraint"], "encoding");
    assert_eq!(error.field.as_deref(), Some("/params/inputs/message"));
}
