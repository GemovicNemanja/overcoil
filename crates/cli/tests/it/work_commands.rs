//! A version 2 work command from the command-line tool against a runtime in this process, as
//! the built-in `local` principal: `run` names it by its name and converts each `--param` by its
//! declarations, a `json` one read as one JSON value, and the run reports its outputs accepted.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::json;
use support::runtime::Fixture;
use support::{Captured, cli};

fn run(args: &[&str], host: &Host) -> Captured {
    let local = Environment {
        client: Some("local".to_owned()),
        run_context: None,
    };
    cli(args, b"", &local, host)
}

/// A work command reporting the `json` value it reads from its file as its outputs.
const SIZED: &str = r##"---
overcoil: 2
id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0311"
name: sized
title: Sized
risk: low
cwd: /tmp
timeout_seconds: 30
params:
  - name: shape
    type: json
    schema: {type: object, required: [size], properties: {size: {type: integer}}}
outputs:
  type: object
  required: [size]
  properties:
    size: {type: integer}
---

# Sized

Reports a size.

## Run

```argv
["/bin/sh", "-c", "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Sized\", \"outputs\": %s}' \"$(cat \"$OC_SHAPE\")\" > \"$OC_RESULT\""]
```
"##;

/// `run` names a version 2 work command by its name, its `json` parameter's string read as one
/// JSON value, and waits for its run, which reads the value from its file and reports it as an
/// output its declaration accepts. A value that holds no JSON value is refused before anything
/// is sent.
#[test]
fn run_takes_a_work_command_with_a_json_param() {
    let mut fixture = Fixture::new();
    fixture.command(
        "sized",
        SIZED.as_bytes(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();

    let waited = run(
        &[
            "--json",
            "run",
            "sized",
            "--param",
            "shape={\"size\": 7}",
            "--wait",
        ],
        &host,
    );
    let document = waited.document();
    assert_eq!(waited.code, 0, "{document:?}");
    assert_eq!(document.state.as_deref(), Some("succeeded"));
    let record = &document.result.unwrap()["run"];
    assert_eq!(record["inputs"], json!({"shape": {"size": 7}}));
    assert_eq!(
        record["task_outcome"],
        json!({"status": "complete", "result_file": "valid", "outputs_accepted": true})
    );

    let refused = run(&["--json", "run", "sized", "--param", "shape=null"], &host);
    let error = refused.document().error.unwrap();
    assert_eq!(error.code, "invalid_input");
    assert_eq!(error.field.as_deref(), Some("/params/inputs/shape"));
}
