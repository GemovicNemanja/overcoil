//! Profiles over the real sockets: a preset stored on its first grant, a person's profile
//! composed into a run with its provenance in the preview and in `run.status`, `profile.list`
//! and `profile.show` for stored profiles and ungranted presets, the admission binding each
//! profile's revision, a changed profile holding the command until the person acknowledges it
//! with a new admission, and a name that is neither stored nor shipped reported as unresolved.
//! The definition digest a `profile_definition` record carries is checked against
//! `spec/environment/fixtures/definition-digest.json`.
//!
//! The person's own profile and its edit are written through the store's own API while the runtime
//! is stopped, as `tests/it/serve.rs` admits commands; `tests/it/profile_decisions.rs` makes the
//! same changes as human decisions on the approval endpoint.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_engine::profile::Profile;
use overcoil_fixtures::{Manifest, check_cases, sha256_hex};
use overcoil_runtime::platform;
use overcoil_runtime::profiles::definition_digest;
use overcoil_runtime::serve::{Config, start};
use overcoil_store::chain::ProfileWrite;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, ProfileDefinition};
use serde_json::{Map, Value, json};
use support::{Client, Temp, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0001";

    /// A command that prints its environment and lists `profiles`, and asks before every run.
    pub fn profiled(id_suffix: &str, name: &str, profiles: &[&str]) -> Vec<u8> {
        let listed: String = profiles
            .iter()
            .map(|profile| format!("  - {profile}\n"))
            .collect();
        let text = String::from_utf8(variant(id_suffix, name, "[\"/usr/bin/env\"]")).unwrap();
        support::touch_id(
            text.replace(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\nprofiles:\n{listed}"),
            )
            .into_bytes(),
        )
    }

    /// The person's own profile at a revision, written as a decision would write it.
    pub fn store_profile(store: &mut Store, name: &str, revision: u64, profile: &Profile) {
        store
            .append_decision(
                vec![Payload::ProfileDefinition(ProfileDefinition {
                    definition_digest: definition_digest(profile),
                    name: name.to_owned(),
                    revision,
                })],
                &[ProfileWrite {
                    name: name.to_owned(),
                    revision,
                    preset: None,
                    definition_json: serde_json::to_string(profile).unwrap(),
                }],
                None,
                support::NOW_MS,
            )
            .unwrap();
    }

    pub fn tools(format: &str) -> Profile {
        let mut profile = Profile::empty();
        profile.path_prepend = vec!["/opt/tools/bin".to_owned()];
        profile.pass = vec!["CARGO_MANIFEST_DIR".to_owned()];
        profile
            .set
            .insert("REPORT_FORMAT".to_owned(), format.to_owned());
        profile
            .set
            .insert("LANG".to_owned(), "de_DE.UTF-8".to_owned());
        profile
    }

    pub fn config(temp: &Temp) -> Config {
        temp.config()
    }

    pub async fn app_client(running: &overcoil_runtime::serve::Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub async fn local(temp: &Temp, running: &overcoil_runtime::serve::Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub async fn preview(client: &mut Client, command: &str) -> Map<String, Value> {
        let previewed = client
            .call(
                "run.preview",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                None,
            )
            .await;
        previewed.result.expect("a preview")
    }

    pub async fn decide(app: &mut Client, command: &str, profiles: Value) -> Map<String, Value> {
        let shown = app
            .call("command.show", json!({"command": command}), None)
            .await
            .result
            .unwrap();
        let admitted = app
            .admit(json!({
                "decision": {
                    "command_id": shown["id"],
                    "executable_digest": shown["executable_digest"],
                    "schema_digest": shown["schema_digest"],
                    "policy": "confirm",
                    "scope": null,
                    "target": null,
                    "profiles": profiles,
                    "secret_grants": [],
                },
            }))
            .await;
        match (admitted.result, admitted.error) {
            (Some(result), _) => result,
            (None, Some(error)) => {
                let mut refusal = Map::new();
                refusal.insert("code".to_owned(), json!(error.code));
                refusal.insert("field".to_owned(), json!(error.field));
                refusal.insert("details".to_owned(), Value::Object(error.details));
                refusal
            }
            (None, None) => panic!("an answer"),
        }
    }

    /// Runs the command and returns its run ID and its environment as the process printed it.
    pub async fn run_env(
        client: &mut Client,
        app: &mut Client,
        command: &str,
        request_id: &str,
    ) -> (String, Vec<String>) {
        let requested = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        let requested = requested.result.expect("a run");
        let confirmed = app
            .confirm_pending(requested["run_id"].as_str().unwrap())
            .await;
        assert!(confirmed.ok, "{:?}", confirmed.error);
        let run = client
            .wait_for_run(requested["run_id"].as_str().unwrap())
            .await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
        let output = client
            .call("run.output", json!({"run_id": run["run_id"]}), None)
            .await
            .result
            .unwrap();
        let text: String = output["chunks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|chunk| chunk["data"].as_str().unwrap())
            .collect();
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines.sort();
        (run["run_id"].as_str().unwrap().to_owned(), lines)
    }

    /// `run.status` for a run, as the raw result.
    pub async fn status(client: &mut Client, run_id: &str) -> Map<String, Value> {
        client
            .call("run.status", json!({"run_id": run_id}), None)
            .await
            .result
            .expect("a run")
    }

    pub fn variable<'a>(preview: &'a Map<String, Value>, name: &str) -> &'a Value {
        preview["resolved"]["environment"]
            .as_array()
            .unwrap()
            .iter()
            .find(|variable| variable["name"] == name)
            .unwrap_or_else(|| panic!("{name} in the preview"))
    }

    pub fn gate<'a>(preview: &'a Map<String, Value>, name: &str) -> &'a Value {
        preview["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|gate| gate["gate"] == name)
            .unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn a_granted_profile_revision_binds_the_run_until_the_person_acknowledges_a_change() {
    let passed = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it for a test");
    let temp = Temp::new();
    temp.write_command(
        "env",
        &profiled("0001", "show-env", &["local-bin", "tools"]),
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        store_profile(&mut store, "tools", 1, &tools("text"));
    }
    let home = platform::login_user().unwrap().home;
    let home = home.to_string_lossy();
    let running = start(config(&temp)).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;

    // Before any grant, the preview composes the preset and the stored profile as a grant
    // would, names their revisions, and forecasts the admission gate's refusal.
    let previewed = preview(&mut client, "show-env").await;
    assert_eq!(
        previewed["resolved"]["profiles"],
        json!([{"name": "local-bin", "revision": 1}, {"name": "tools", "revision": 1}])
    );
    assert_eq!(
        variable(&previewed, "PATH")["value"],
        json!(format!(
            "{home}/.local/bin:/opt/tools/bin:/usr/bin:/bin:/usr/sbin:/sbin"
        ))
    );
    assert_eq!(variable(&previewed, "PATH")["source"], "baseline");
    assert_eq!(
        variable(&previewed, "REPORT_FORMAT"),
        &json!({"name": "REPORT_FORMAT", "source": "profile", "profile": "tools", "value": "text"})
    );
    assert_eq!(
        variable(&previewed, "LANG"),
        &json!({"name": "LANG", "source": "profile", "profile": "tools", "value": "de_DE.UTF-8"})
    );
    assert_eq!(
        variable(&previewed, "CARGO_MANIFEST_DIR"),
        &json!({"name": "CARGO_MANIFEST_DIR", "source": "profile", "profile": "tools", "value": passed})
    );
    assert_eq!(gate(&previewed, "admission")["code"], "not_approved");

    // Stored profiles are listed, and so is every shipped preset no grant has stored yet, at
    // the revision its first grant stores, in one order by name.
    let listed = app
        .call("profile.list", json!({}), None)
        .await
        .result
        .unwrap();
    let shipped = |name: &str| json!({"name": name, "revision": 1, "preset": name, "stored": false, "used_by": 0});
    assert_eq!(
        listed["items"],
        json!([
            shipped("claude-code"),
            shipped("claude-code-repo"),
            shipped("codex"),
            shipped("homebrew"),
            shipped("local-bin"),
            shipped("ssh"),
            {"name": "tools", "revision": 1, "preset": null, "stored": true, "used_by": 0}
        ])
    );
    // A shipped preset nobody has granted is shown with its content, marked as not stored, at
    // the revision its first grant stores.
    let shipped = app
        .call("profile.show", json!({"name": "local-bin"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        Value::Object(shipped),
        json!({
            "name": "local-bin",
            "revision": 1,
            "preset": "local-bin",
            "stored": false,
            "profile": {"overcoil_profile": 1, "path_prepend": ["~/.local/bin"], "pass": [], "set": {}},
            "used_by": []
        })
    );
    let stored = app
        .call("profile.show", json!({"name": "tools"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(stored["stored"], true);
    assert_eq!(stored["preset"], Value::Null);
    assert_eq!(
        stored["profile"],
        serde_json::to_value(tools("text")).unwrap()
    );

    // A decision grants exactly the profiles the file lists, in its order, at their revisions.
    let reordered = decide(
        &mut app,
        "show-env",
        json!([{"name": "tools", "revision": 1}, {"name": "local-bin", "revision": 1}]),
    )
    .await;
    assert_eq!(reordered["code"], "invalid_params");
    assert_eq!(reordered["field"], "/params/decision/profiles");
    let stale = decide(
        &mut app,
        "show-env",
        json!([{"name": "local-bin", "revision": 1}, {"name": "tools", "revision": 2}]),
    )
    .await;
    assert_eq!(stale["code"], "revision_conflict");
    assert_eq!(stale["field"], "/params/decision/profiles/1");
    assert_eq!(stale["details"]["current_revision"], "1");
    assert_eq!(
        temp_records(&temp).len(),
        4,
        "a refused decision appends nothing"
    );

    let admitted = decide(
        &mut app,
        "show-env",
        json!([{"name": "local-bin", "revision": 1}, {"name": "tools", "revision": 1}]),
    )
    .await;
    assert_eq!(admitted["generation"], 1, "{admitted:?}");
    // The preset's first grant stored it at revision 1, in the admission's transaction.
    let records = temp_records(&temp);
    let kinds: Vec<&str> = records
        .iter()
        .map(|payload| payload.kind().as_str())
        .collect();
    assert_eq!(
        kinds,
        [
            "root_registration",
            "profile_definition",
            "client_enrollment",
            "capability_grant",
            "profile_definition",
            "admission"
        ]
    );
    let Payload::ProfileDefinition(stored) = &records[4] else {
        panic!("{:?}", records[4]);
    };
    assert_eq!(stored.name, "local-bin");
    assert_eq!(stored.revision, 1);
    let shown = app
        .call("profile.show", json!({"name": "local-bin"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["preset"], "local-bin");
    assert_eq!(shown["stored"], true);
    assert_eq!(shown["revision"], 1);
    assert_eq!(shown["used_by"], json!([COMMAND_ID]));
    assert_eq!(
        shown["profile"],
        json!({"overcoil_profile": 1, "path_prepend": ["~/.local/bin"], "pass": [], "set": {}})
    );
    let listed = app
        .call("profile.list", json!({}), None)
        .await
        .result
        .unwrap();
    let stored: Vec<&Value> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["stored"] == true)
        .collect();
    assert_eq!(
        stored,
        [
            &json!({"name": "local-bin", "revision": 1, "preset": "local-bin", "stored": true, "used_by": 1}),
            &json!({"name": "tools", "revision": 1, "preset": null, "stored": true, "used_by": 1})
        ]
    );
    // Once stored, a preset is listed once, as the stored profile.
    let named = |name: &str| {
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["name"] == name)
            .count()
    };
    assert_eq!(named("local-bin"), 1);
    assert_eq!(named("homebrew"), 1);

    // The run gets the baseline plus exactly what the granted profiles add: the passed name and
    // nothing else of the runtime's own environment.
    let (run_id, env) = run_env(&mut client, &mut app, "show-env", "p-1").await;
    let names: Vec<&str> = env
        .iter()
        .map(|line| line.split('=').next().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "CARGO_MANIFEST_DIR",
            "HOME",
            "LANG",
            "LOGNAME",
            "OC_ARTIFACT_DIR",
            "OC_RESULT",
            "OC_RUN_ID",
            "OC_STATE_DIR",
            "OC_WORD",
            "PATH",
            "REPORT_FORMAT",
            "TMPDIR",
            "USER"
        ]
    );
    assert!(env.contains(&format!("CARGO_MANIFEST_DIR={passed}")));
    assert!(env.contains(&"REPORT_FORMAT=text".to_owned()));
    assert!(env.contains(&"LANG=de_DE.UTF-8".to_owned()));
    assert!(env.contains(&format!(
        "PATH={home}/.local/bin:/opt/tools/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    )));

    // `run.status` reports the environment the dispatch recorded: every variable the run
    // received, by name and source with its profile, and no value, so the passed value from the
    // login session never appears.
    let reported = status(&mut client, &run_id).await;
    let environment = reported["run"]["environment"].as_array().unwrap();
    let recorded: Vec<&str> = environment
        .iter()
        .map(|variable| variable["name"].as_str().unwrap())
        .collect();
    assert_eq!(recorded, names, "the names the process saw, in name order");
    for variable in environment {
        assert!(variable.get("value").is_none(), "{variable}");
    }
    let find = |name: &str| {
        environment
            .iter()
            .find(|variable| variable["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(
        find("CARGO_MANIFEST_DIR"),
        json!({"name": "CARGO_MANIFEST_DIR", "source": "profile", "profile": "tools"})
    );
    assert_eq!(
        find("LANG"),
        json!({"name": "LANG", "source": "profile", "profile": "tools"})
    );
    assert_eq!(find("PATH"), json!({"name": "PATH", "source": "baseline"}));
    assert_eq!(
        find("OC_WORD"),
        json!({"name": "OC_WORD", "source": "param"})
    );
    assert_eq!(
        find("TMPDIR"),
        json!({"name": "TMPDIR", "source": "baseline"})
    );
    let whole = serde_json::to_string(&reported).unwrap();
    assert!(
        !whole.contains(&passed),
        "the passed value is never reported"
    );
    assert!(!whole.contains("de_DE.UTF-8"), "no value is reported");
    running.stop().await;

    // The person changes the profile. The admitted command now waits for acknowledgment.
    {
        let mut store = temp.open_store();
        store_profile(&mut store, "tools", 2, &tools("markdown"));
    }
    let running = start(config(&temp)).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let refused = client
        .call(
            "run.request",
            json!({"command": "show-env", "inputs": {}, "expected_schema_digest": null}),
            Some("p-2"),
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "not_approved");
    assert_eq!(refused.details["reason"], "needs_acknowledgment");
    // The refusal names the profile that changed: `local-bin`, listed first, did not.
    assert_eq!(refused.details["profile"], "tools");
    // A run refused before the dispatch boundary has no recorded environment.
    let rejected = status(&mut client, refused.details["run_id"].as_str().unwrap()).await;
    assert_eq!(rejected["run"]["state"], "rejected");
    assert_eq!(rejected["run"]["environment"], Value::Null);
    let previewed = preview(&mut client, "show-env").await;
    assert_eq!(
        previewed["resolved"]["profiles"][1],
        json!({"name": "tools", "revision": 2})
    );
    assert_eq!(variable(&previewed, "REPORT_FORMAT")["value"], "markdown");
    // The forecast carries the same refusal, details and all, and passing gates carry none.
    assert_eq!(
        gate(&previewed, "admission"),
        &json!({
            "gate": "admission",
            "status": "fail",
            "code": "not_approved",
            "details": {"reason": "needs_acknowledgment", "profile": "tools"}
        })
    );
    assert_eq!(gate(&previewed, "enabled")["details"], Value::Null);

    // Acknowledging is a new admission naming the new revision.
    let acknowledged = decide(
        &mut app,
        "show-env",
        json!([{"name": "local-bin", "revision": 1}, {"name": "tools", "revision": 2}]),
    )
    .await;
    assert_eq!(acknowledged["generation"], 2, "{acknowledged:?}");
    let (_, env) = run_env(&mut client, &mut app, "show-env", "p-3").await;
    assert!(env.contains(&"REPORT_FORMAT=markdown".to_owned()));
    running.stop().await;
}

#[tokio::test]
async fn a_profile_that_is_neither_stored_nor_shipped_is_never_granted() {
    let temp = Temp::new();
    temp.write_command("nowhere", &profiled("0002", "nowhere", &["nowhere"]));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(config(&temp)).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let previewed = preview(&mut client, "nowhere").await;
    assert_eq!(previewed["resolved"]["profiles"], json!([]));
    assert_eq!(
        previewed["unresolved"],
        json!([{
            "fact": "profile",
            "field": null,
            "reason": "No profile is named nowhere: it is neither stored nor shipped."
        }])
    );
    assert_eq!(gate(&previewed, "admission")["code"], "not_approved");
    let absent = app
        .call("profile.show", json!({"name": "nowhere"}), None)
        .await
        .error
        .unwrap();
    assert_eq!(absent.code, "not_found");
    assert_eq!(absent.field.as_deref(), Some("/params/name"));
    assert_eq!(absent.details["resource"], "profile");
    let refused = decide(
        &mut app,
        "nowhere",
        json!([{"name": "nowhere", "revision": 1}]),
    )
    .await;
    assert_eq!(refused["code"], "not_found");
    assert_eq!(refused["field"], "/params/decision/profiles/0");
    assert_eq!(refused["details"]["resource"], "profile");
    let refused = client
        .call(
            "run.request",
            json!({"command": "nowhere", "inputs": {}, "expected_schema_digest": null}),
            Some("n-1"),
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "not_approved");
    assert_eq!(refused.details["reason"], "never_approved");
    running.stop().await;
}

/// `spec/environment/profiles.md`: the definition digest is the SHA-256 of the profile object's
/// canonical bytes, asserted exactly against the fixture.
#[test]
fn the_definition_digest_is_the_fixture_value() {
    let manifest = Manifest::load("environment", "definition-digest").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected member")?;
        let profile = overcoil_engine::profile::validate(input).map_err(|e| e.to_string())?;
        let canonical = serde_json::to_value(&profile)
            .map_err(|e| e.to_string())?
            .to_string();
        if canonical != expected["canonical"] {
            return Err(format!("canonical bytes {canonical}"));
        }
        if sha256_hex(canonical.as_bytes()) != expected["definition_digest"] {
            return Err("the fixture's digest is not the SHA-256 of its bytes".to_owned());
        }
        let digest = definition_digest(&profile);
        if digest != expected["definition_digest"] {
            return Err(format!("definition digest {digest}"));
        }
        Ok(())
    })
    .unwrap();
}

/// The payloads of the current chain, in order.
fn temp_records(temp: &Temp) -> Vec<Payload> {
    temp.open_store()
        .records()
        .into_iter()
        .flatten()
        .map(|record| record.payload)
        .collect()
}
