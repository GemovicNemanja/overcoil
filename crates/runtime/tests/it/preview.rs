//! `run.preview` over the real socket: the invocation described from known state, sensitive
//! values masked, every gate forecast, unresolved facts named, the input refusals every surface
//! gets, and nothing recorded by any of it.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_fixtures::{Manifest, spec_json};
use overcoil_runtime::platform;
use overcoil_runtime::support::Paths;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{Client, Temp, base_command, exact_word, start_runtime};

/// Reading the registries and the preview's members.
#[cfg(test)]
mod helpers {
    use super::*;

    /// The gate names of `spec/policy/gates.json`, in the registry's order.
    pub fn registry_gates() -> Vec<String> {
        spec_json("policy/gates.json").unwrap()["gates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|gate| gate["gate"].as_str().unwrap().to_owned())
            .collect()
    }

    /// The member names of an object, sorted.
    pub fn members(value: &Value) -> Vec<String> {
        let mut names: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names
    }

    pub fn gate_statuses(preview: &Value) -> Vec<(String, String, Option<String>)> {
        preview["gates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|gate| {
                (
                    gate["gate"].as_str().unwrap().to_owned(),
                    gate["status"].as_str().unwrap().to_owned(),
                    gate["code"].as_str().map(str::to_owned),
                )
            })
            .collect()
    }
}

use helpers::*;

#[tokio::test]
async fn a_preview_describes_the_invocation_and_records_nothing() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &bytes,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let shown = client
        .call("command.show", json!({"command": "base-command"}), None)
        .await
        .result
        .unwrap();
    let previewed = client
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": shown["schema_digest"]}),
            None,
        )
        .await;
    assert!(previewed.ok, "{:?}", previewed.error);
    assert_eq!(previewed.request_id, None);
    let preview = Value::Object(previewed.result.unwrap());

    // The result has exactly the members the protocol example has.
    let manifest = Manifest::load("protocol", "examples").unwrap();
    let example = manifest
        .cases
        .iter()
        .find(|case| case.name == "run-preview")
        .unwrap();
    let example = &example.expected().unwrap()["response"]["result"];
    assert_eq!(members(&preview), members(example));
    assert_eq!(members(&preview["command"]), members(&example["command"]));
    assert_eq!(members(&preview["resolved"]), members(&example["resolved"]));

    assert_eq!(preview["simulated"], false);
    assert_eq!(preview["command"]["id"], shown["id"]);
    assert_eq!(preview["command"]["root"], "fixtures");
    assert_eq!(preview["command"]["name"], "base-command");
    assert_eq!(
        preview["command"]["full_file_revision"],
        shown["full_file_revision"]
    );
    assert_eq!(
        preview["command"]["executable_digest"],
        shown["executable_digest"]
    );
    assert_eq!(preview["command"]["schema_digest"], shown["schema_digest"]);
    // The catalogue's digests are the format contract's, as `valid.json` records them.
    let recorded = Manifest::load("format", "valid").unwrap();
    let recorded = &recorded
        .cases
        .iter()
        .find(|case| case.name == "base-command")
        .unwrap()
        .value;
    assert_eq!(shown["schema_digest"], recorded["schema_digest"]);
    assert_eq!(shown["executable_digest"], recorded["executable_digest"]);
    assert_eq!(
        preview["authored"],
        json!({"title": "Base command", "risk": "low"})
    );
    assert_eq!(preview["inputs"], json!({"word": "hello"}));

    let resolved = &preview["resolved"];
    assert_eq!(resolved["runner"], "argv");
    assert_eq!(resolved["cwd"], "/tmp");
    assert_eq!(resolved["executable"], "/usr/bin/printf");
    assert_eq!(resolved["argv"], json!(["/usr/bin/printf", "%s", "hello"]));
    assert_eq!(resolved["profiles"], json!([]));
    assert_eq!(resolved["timeout_seconds"], 10);
    let environment = resolved["environment"].as_array().unwrap();
    let names: Vec<&str> = environment
        .iter()
        .map(|variable| variable["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "HOME",
            "LANG",
            "LOGNAME",
            "OC_ARTIFACT_DIR",
            "OC_RESULT",
            "OC_RUN_ID",
            "OC_STATE_DIR",
            "OC_WORD",
            "PATH",
            "TMPDIR",
            "USER"
        ]
    );
    let variable = |name: &str| {
        environment
            .iter()
            .find(|variable| variable["name"] == name)
            .unwrap()
            .clone()
    };
    let user = platform::login_user().unwrap();
    assert_eq!(
        variable("HOME"),
        json!({"name": "HOME", "source": "baseline", "value": user.home.to_string_lossy()})
    );
    assert_eq!(
        variable("PATH"),
        json!({"name": "PATH", "source": "baseline", "value": "/usr/bin:/bin:/usr/sbin:/sbin"})
    );
    assert_eq!(
        variable("TMPDIR"),
        json!({"name": "TMPDIR", "source": "baseline"}),
        "a value that exists only once a run does is absent, never guessed"
    );
    assert_eq!(
        variable("OC_STATE_DIR")["value"],
        Paths::under(&temp.support)
            .state_dir_of(shown["id"].as_str().unwrap())
            .to_string_lossy()
            .into_owned()
    );
    assert_eq!(
        variable("OC_WORD"),
        json!({"name": "OC_WORD", "source": "param"}),
        "a parameter's value is never in the environment list"
    );
    assert_eq!(preview["unresolved"], json!([]));

    // Every registered gate, in the registry's order. Integrity is unknown, since a preview reads
    // no keychain head, and the exact scope covers the defaulted input.
    let gates = gate_statuses(&preview);
    let names: Vec<String> = gates.iter().map(|(gate, _, _)| gate.clone()).collect();
    assert_eq!(names, registry_gates());
    assert_eq!(
        gates
            .iter()
            .map(|(_, status, code)| (status.as_str(), code.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("pass", None),
            ("unknown", None),
            ("pass", None),
            ("pass", None),
            ("pass", None),
            ("pass", None)
        ]
    );
    assert!(
        preview["gates"]
            .as_array()
            .unwrap()
            .iter()
            .all(|gate| gate["details"] == Value::Null),
        "a gate that passes or is unknown carries no details"
    );

    // Outside the scope, the invocation gate is a confirmation's to decide.
    let outside = client
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {"word": "other"}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let outside = Value::Object(outside);
    assert_eq!(outside["inputs"], json!({"word": "other"}));
    assert_eq!(outside["resolved"]["argv"][2], "other");
    assert_eq!(gate_statuses(&outside)[5].1, "unknown");

    // Nothing was recorded: no run exists, and the command has no last run.
    let status = client
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["runs"]["running"], 0);
    assert_eq!(status["runs"]["queued"], 0);
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["last_run"], Value::Null);
    let no_run = client
        .call(
            "run.status",
            json!({"run_id": "run_00000000000000000000000000"}),
            None,
        )
        .await;
    assert_eq!(no_run.error.unwrap().code, "run_not_found");
    running.stop().await;
}

#[tokio::test]
async fn a_preview_masks_sensitive_inputs_and_forecasts_refusals() {
    let temp = Temp::new();
    let text = String::from_utf8(base_command()).unwrap();
    let sensitive = text
        .replace("    default: hello\n", "    sensitive: true\n")
        .replace("name: base-command", "name: masked")
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0011",
        );
    let disabled = text
        .replace("name: base-command", "name: switched-off\nenabled: false")
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0012",
        );
    temp.write_command("masked", sensitive.as_bytes());
    let disabled = temp.write_command("off", disabled.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "off.md",
            &disabled,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let previewed = client
        .call(
            "run.preview",
            json!({"command": "masked", "inputs": {"word": "fake-sensitive-word"}, "expected_schema_digest": null}),
            None,
        )
        .await;
    let preview = Value::Object(previewed.result.clone().unwrap());
    assert_eq!(
        preview["inputs"],
        json!({"word": {"masked": true, "param": "word"}})
    );
    assert_eq!(
        preview["resolved"]["argv"],
        json!(["/usr/bin/printf", "%s", {"masked": true, "param": "word"}])
    );
    assert_eq!(
        preview["resolved"]["environment"]
            .as_array()
            .unwrap()
            .iter()
            .find(|variable| variable["name"] == "OC_WORD")
            .unwrap(),
        &json!({"name": "OC_WORD", "source": "param"})
    );
    assert!(
        !serde_json::to_string(&previewed.result)
            .unwrap()
            .contains("fake-sensitive-word"),
        "the sensitive value is nowhere in the response"
    );
    let gates = gate_statuses(&preview);
    assert_eq!(
        gates[2],
        (
            "admission".to_owned(),
            "fail".to_owned(),
            Some("not_approved".to_owned())
        )
    );
    assert_eq!(
        preview["gates"][2]["details"],
        json!({"reason": "never_approved"}),
        "a failing gate carries the details its refusal would carry"
    );
    assert_eq!(gates[3].1, "pass");
    assert_eq!(gates[4].1, "pass");
    assert_eq!(gates[5].1, "unknown", "no admission, so no scope to cover");

    let off = client
        .call(
            "run.preview",
            json!({"command": "switched-off", "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let off = Value::Object(off);
    let gates = gate_statuses(&off);
    assert_eq!(off["gates"][3]["details"], json!({"by": "file"}));
    assert_eq!(gates[2].1, "pass");
    assert_eq!(
        gates[3],
        (
            "enabled".to_owned(),
            "fail".to_owned(),
            Some("command_disabled".to_owned())
        )
    );
    assert_eq!(gates[5].1, "pass", "the any_valid scope covers the inputs");
    running.stop().await;
}

#[tokio::test]
async fn a_preview_names_unresolved_facts_and_refuses_bad_inputs_like_a_request() {
    let temp = Temp::new();
    let text = String::from_utf8(base_command()).unwrap();
    let paths = text
        .replace(
            "  - name: word\n    type: text\n    default: hello\n",
            "  - name: word\n    type: text\n    default: hello\n  - name: report\n    type: path\n    kind: file\n",
        )
        .replace("name: base-command", "name: with-paths")
        .replace(
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            "[\"no-such-tool-anywhere\", {\"param\": \"word\"}, {\"param\": \"report\"}]",
        )
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0021",
        );
    let bytes = temp.write_command("paths", paths.as_bytes());
    let bash = text
        .replace("name: base-command", "name: script")
        .replace(
            "cwd: /tmp",
            "cwd:\n  workspace: home\n  path: overcoil-no-such-folder",
        )
        .replace(
            "params:\n",
            "env:\n  MODE: quiet\n  TOKEN: {secret: fake_slot}\nparams:\n",
        )
        .replace(
            "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
            "```bash\nprintf '%s\\n' \"$OC_WORD\"\n```",
        )
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0022",
        );
    temp.write_command("script", bash.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "paths.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let file = temp.root.join("report.txt");
    fs::write(&file, "x").unwrap();
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    // An executable that no PATH entry provides, and a path input that names nothing.
    let preview = client
        .call(
            "run.preview",
            json!({"command": "with-paths", "inputs": {"report": "missing.txt"}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let preview = Value::Object(preview);
    assert_eq!(preview["resolved"]["executable"], Value::Null);
    assert_eq!(preview["resolved"]["cwd"], "/tmp");
    assert_eq!(
        preview["resolved"]["argv"],
        json!(["no-such-tool-anywhere", "hello", "missing.txt"])
    );
    let unresolved = preview["unresolved"].as_array().unwrap();
    assert_eq!(unresolved.len(), 2);
    assert_eq!(unresolved[0]["fact"], "executable");
    assert_eq!(unresolved[0]["field"], Value::Null);
    assert_eq!(
        unresolved[1],
        json!({"fact": "path_input", "field": "/params/inputs/report", "reason": "The path doesn\u{2019}t exist."})
    );
    assert_eq!(gate_statuses(&preview)[5].1, "pass");

    // A path that exists satisfies the declaration; a directory doesn't satisfy `kind: file`.
    let preview = client
        .call(
            "run.preview",
            json!({"command": "with-paths", "inputs": {"report": file.to_string_lossy()}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(preview["unresolved"].as_array().unwrap().len(), 1);
    let preview = client
        .call(
            "run.preview",
            json!({"command": "with-paths", "inputs": {"report": "/tmp"}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(
        preview["unresolved"][1],
        json!({"fact": "path_input", "field": "/params/inputs/report", "reason": "The path isn\u{2019}t a file."})
    );

    // A bash command: no bundled Bash here, a workspace path that doesn't exist, a literal
    // shown and a secret slot named but never read.
    let script = client
        .call(
            "run.preview",
            json!({"command": "script", "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await
        .result
        .unwrap();
    let script = Value::Object(script);
    assert_eq!(script["resolved"]["runner"], "bash");
    assert_eq!(script["resolved"]["cwd"], Value::Null);
    assert_eq!(script["resolved"]["executable"], Value::Null);
    assert_eq!(script["resolved"]["argv"], json!([]));
    let environment = script["resolved"]["environment"].as_array().unwrap();
    assert!(environment.contains(&json!({"name": "MODE", "source": "literal", "value": "quiet"})));
    assert!(
        environment.contains(&json!({"name": "TOKEN", "source": "secret", "slot": "fake_slot"}))
    );
    let facts: Vec<&str> = script["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|fact| fact["fact"].as_str().unwrap())
        .collect();
    assert_eq!(facts, ["cwd", "executable", "secret"]);
    assert_eq!(gate_statuses(&script)[2].2.as_deref(), Some("not_approved"));

    // The input refusals, the same for a preview and a request, and none of them recorded.
    for op in ["run.preview", "run.request"] {
        let request_id = (op == "run.request").then_some("p-1");
        let missing = client
            .call(
                op,
                json!({"command": "with-paths", "inputs": {}, "expected_schema_digest": null}),
                request_id,
            )
            .await
            .error
            .unwrap();
        assert_eq!(missing.code, "missing_input", "{op}");
        assert_eq!(missing.field.as_deref(), Some("/params/inputs/report"));
        assert_eq!(
            missing.details,
            json!({"missing": ["report"]}).as_object().unwrap().clone()
        );
        let unknown = client
            .call(
                op,
                json!({"command": "with-paths", "inputs": {"report": "x", "nope": 1}, "expected_schema_digest": null}),
                request_id,
            )
            .await
            .error
            .unwrap();
        assert_eq!(unknown.code, "unknown_input");
        assert_eq!(unknown.details["unknown"], json!(["nope"]));
        let invalid = client
            .call(
                op,
                json!({"command": "with-paths", "inputs": {"report": "", "word": "x"}, "expected_schema_digest": null}),
                request_id,
            )
            .await
            .error
            .unwrap();
        assert_eq!(invalid.code, "invalid_input");
        assert_eq!(invalid.field.as_deref(), Some("/params/inputs/report"));
        assert_eq!(invalid.details["constraint"], "min_length");
        let stale = client
            .call(
                op,
                json!({"command": "with-paths", "inputs": {"report": "x"}, "expected_schema_digest": "0".repeat(64)}),
                request_id,
            )
            .await
            .error
            .unwrap();
        assert_eq!(stale.code, "stale_schema");
        let not_found = client
            .call(
                op,
                json!({"command": "no-such", "inputs": {}, "expected_schema_digest": null}),
                request_id,
            )
            .await
            .error
            .unwrap();
        assert_eq!(not_found.code, "command_not_found");
        // A path input that names nothing breaks its declaration before any record exists.
        let absent = client
            .call(
                op,
                json!({"command": "with-paths", "inputs": {"report": "/tmp"}, "expected_schema_digest": null}),
                request_id,
            )
            .await;
        if op == "run.request" {
            let absent = absent.error.unwrap();
            assert_eq!(absent.code, "invalid_input");
            assert_eq!(absent.field.as_deref(), Some("/params/inputs/report"));
            assert_eq!(absent.details["constraint"], "kind");
            assert!(absent.details.get("run_id").is_none(), "no record was made");
        } else {
            assert!(
                absent.ok,
                "a preview reports the path as unresolved instead"
            );
        }
    }
    let status = client
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["runs"]["queued"], 0);
    running.stop().await;
}

#[tokio::test]
async fn an_invocation_past_the_size_bound_is_refused_before_and_after_a_record() {
    let temp = Temp::new();
    let text = String::from_utf8(base_command()).unwrap();
    let wide = text
        .replace(
            "  - name: word\n    type: text\n    default: hello\n",
            "  - name: word\n    type: text\n    default: hello\n    max_length: 65536\n",
        )
        .replace("name: base-command", "name: wide")
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0031",
        );
    let bytes = temp.write_command("wide", wide.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "wide.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    // The value alone is under the bound, but it appears twice: once as an argument and once
    // as its OC_ binding, each 150,000 bytes of three-byte characters.
    let value = "\u{20ac}".repeat(50_000);
    let preview = client
        .call(
            "run.preview",
            json!({"command": "wide", "inputs": {"word": value}, "expected_schema_digest": null}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(preview.code, "invocation_too_large");
    assert_eq!(preview.details["limit"], 262_144);
    assert!(preview.details["size"].as_u64().unwrap() > 300_000);
    assert!(preview.details.get("run_id").is_none());

    let requested = client
        .call(
            "run.request",
            json!({"command": "wide", "inputs": {"word": value}, "expected_schema_digest": null}),
            Some("w-1"),
        )
        .await
        .error
        .unwrap();
    assert_eq!(requested.code, "invocation_too_large");
    let run_id = requested.details["run_id"].as_str().unwrap().to_owned();
    let recorded = client
        .call("run.status", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(recorded["run"]["state"], "rejected");
    assert_eq!(recorded["run"]["rejection"]["code"], "invocation_too_large");

    // Under the bound, the same command runs.
    let small = "a".repeat(100);
    let requested = client
        .call(
            "run.request",
            json!({"command": "wide", "inputs": {"word": small}, "expected_schema_digest": null}),
            Some("w-2"),
        )
        .await
        .result
        .unwrap();
    let run = client
        .wait_for_run(requested["run_id"].as_str().unwrap())
        .await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    running.stop().await;
}

/// The longest text parameter a file may declare, 65,536 characters, which the invocation holds
/// twice, with a typical environment, an `env` block of the 64 variables a file may declare at 1
/// KiB each, runs under the bound (`ARCHITECTURE.md` section 5.7).
#[tokio::test]
async fn the_longest_text_parameter_with_a_typical_environment_runs() {
    let temp = Temp::new();
    let text = String::from_utf8(base_command()).unwrap();
    let env: String = (0..64)
        .map(|index| format!("  V{index:02}: {}\n", "e".repeat(1024)))
        .collect();
    let widest = text
        .replace(
            "  - name: word\n    type: text\n    default: hello\n",
            "  - name: word\n    type: text\n    default: hello\n    max_length: 65536\n",
        )
        .replace(
            "timeout_seconds: 10\n",
            &format!("timeout_seconds: 10\nenv:\n{env}"),
        )
        .replace("name: base-command", "name: widest")
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0032",
        );
    let bytes = temp.write_command("widest", widest.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "widest.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let value = "a".repeat(65_536);
    let requested = client
        .call(
            "run.request",
            json!({"command": "widest", "inputs": {"word": value}, "expected_schema_digest": null}),
            Some("x-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let run = client
        .wait_for_run(requested.result.unwrap()["run_id"].as_str().unwrap())
        .await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    running.stop().await;
}
