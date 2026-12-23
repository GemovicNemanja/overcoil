//! First-run setup's one decision on the approval endpoint (`spec/policy/decisions.md`,
//! `decision.setup`; decision 0049): it registers the first folder and approves the enrollments
//! the app began, appending one signed record for each in one transaction under the one
//! assertion its challenge bound; it is refused without that assertion or with one for another
//! decision, refused once a folder is registered, so it is served at most once per chain, and
//! never served on the protocol endpoint. Every folder is in the test's own temporary
//! directory.

#![cfg(debug_assertions)]

use crate::support;

use std::path::PathBuf;

use overcoil_protocol::capabilities;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::ClientKind;
use overcoil_runtime::base64;
use overcoil_runtime::serve::{Running, start};
use serde_json::{Value, json};
use support::{Client, Temp, answering, appended_and_consumed};

#[cfg(test)]
mod helpers {
    use super::*;

    pub struct World {
        pub temp: Temp,
        pub running: Running,
        pub app: Client,
    }

    /// A runtime whose chain registers no folder, as Overcoil's first run finds it: the test
    /// runtime's configured root is left out.
    pub async fn world() -> World {
        let temp = Temp::new();
        let mut config = temp.config();
        config.roots.clear();
        let running = start(config).await.unwrap();
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        World { temp, running, app }
    }

    pub fn ok(response: Response) -> Value {
        assert!(response.ok, "{:?}", response.error);
        Value::Object(response.result.unwrap())
    }

    pub fn code(response: &Response) -> (String, Option<String>) {
        let error = response
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("an error response: {:?}", response.result));
        (error.code.clone(), error.field.clone())
    }

    impl World {
        /// A folder beside the fixtures root, inside the test's directory.
        pub fn beside(&self, name: &str) -> PathBuf {
            self.temp.root.parent().unwrap().join(name)
        }

        /// The folder setup registers, created by the decision.
        pub fn folder(&self) -> Value {
            json!({"name": "Overcoil", "path": self.beside("Overcoil"), "create": true})
        }

        /// A root ID a `register_root` challenge draws for `root`.
        pub async fn root_id(&mut self, root: &Value) -> Value {
            let issued = ok(self
                .app
                .call("decision.challenge", json!({"register_root": root}), None)
                .await);
            issued["payload"]["root_id"].clone()
        }

        /// Begins an enrollment as the app does from a tool's card, answering its ID.
        pub async fn begin(&mut self, name: &str, kind: &str, display: &str, key: u8) -> Value {
            let begun = ok(self
                .app
                .call(
                    "client.enroll.begin",
                    json!({"name": name, "kind": kind, "display_name": display,
                        "client_version": "1", "claimed_info": {},
                        "key": base64::encode_url(&[key; 32])}),
                    None,
                )
                .await);
            begun["enrollment_id"].clone()
        }

        pub async fn challenge(&mut self, decision: &Value) -> Response {
            self.app
                .call("decision.challenge", json!({"setup": decision}), None)
                .await
        }

        pub async fn set_up(&mut self, decision: &Value, presence: Value) -> Response {
            self.app
                .call(
                    "decision.setup",
                    json!({"decision": decision, "example": true, "settings_file": false,
                        "presence": presence}),
                    None,
                )
                .await
        }

        pub async fn pending_ids(&mut self) -> Vec<Value> {
            let pending = ok(self.app.call("client.pending", json!({}), None).await);
            pending["enrollments"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["enrollment_id"].clone())
                .collect()
        }
    }

    pub fn enrollment(
        id: &Value,
        name: &str,
        kind: ClientKind,
        roots: Value,
        grants: Value,
    ) -> Value {
        json!({"enrollment_id": id, "name": name,
            "capabilities": capabilities::proposed(kind).unwrap(),
            "writable_roots": roots, "grants": grants})
    }
}

use helpers::*;

#[tokio::test]
async fn setup_registers_the_folder_and_connects_each_tool_under_one_assertion() {
    let mut world = world().await;
    let (records, consumed) = appended_and_consumed(&world.temp);
    let claude = world.begin("claude-code", "mcp", "Claude Code", 1).await;
    let raycast = world.begin("raycast", "raycast", "Raycast", 2).await;
    let folder = world.folder();
    let root_id = world.root_id(&folder).await;
    let decision = json!({
        "root_id": root_id,
        "register_root": folder,
        "enrollments": [
            // An agent host writes into the folder this decision registers, and may run
            // commands that need no approval.
            enrollment(&claude, "claude-code", ClientKind::Mcp, json!([root_id]),
                json!(["runs.without_approval"])),
            enrollment(&raycast, "raycast", ClientKind::Raycast, json!([]), json!([])),
        ],
    });

    // The challenge checks everything the decision checks and answers the registration.
    let issued = ok(world.challenge(&decision).await);
    assert_eq!(issued["payload"]["root_id"], root_id);
    assert_eq!(issued["payload"]["path"], json!(world.beside("Overcoil")));
    assert!(
        !world.beside("Overcoil").exists(),
        "a challenge makes nothing"
    );

    let decided = ok(world
        .set_up(&decision, answering(&issued["challenge"]))
        .await);
    assert_eq!(decided["root"]["root_id"], root_id);
    assert_eq!(decided["created"], true);
    assert!(decided["example"].is_string());
    assert_eq!(decided["settings_file"], Value::Null);
    assert_eq!(
        decided["decision_fingerprint"],
        issued["challenge"]["decision_fingerprint"]
    );
    let principals = decided["principals"].as_array().unwrap();
    assert_eq!(principals.len(), 2);
    assert_eq!(principals[0]["name"], "claude-code");
    assert!(
        principals[0]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runs.without_approval"))
    );
    assert_eq!(principals[1]["name"], "raycast");
    assert!(world.beside("Overcoil").is_dir());

    // One signed record per decision: the registration, each enrollment and the grant, under
    // the one challenge, consumed once.
    assert_eq!(
        appended_and_consumed(&world.temp),
        (records + 4, consumed + 1)
    );
    let kinds: Vec<String> = {
        let conn = world.temp.db();
        let mut statement = conn
            .prepare("SELECT kind FROM policy_records ORDER BY chain_id DESC, seq DESC LIMIT 4")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        kinds,
        [
            "client_enrollment",
            "capability_grant",
            "client_enrollment",
            "root_registration"
        ]
    );
    assert!(
        world.pending_ids().await.is_empty(),
        "both requests settled"
    );
    let roots = ok(world.app.call("root.list", json!({}), None).await);
    assert_eq!(roots["items"][0]["root_id"], root_id);

    // Setup is over: neither its challenge nor its decision is served again, the same
    // assertion included.
    let again = world.challenge(&decision).await;
    assert_eq!(code(&again).0, "setup_done");
    let replay = world
        .set_up(&decision, answering(&issued["challenge"]))
        .await;
    assert_eq!(code(&replay).0, "setup_done");
    assert_eq!(
        appended_and_consumed(&world.temp),
        (records + 4, consumed + 1)
    );
    world.running.stop().await;
}

/// The person turned off running low-risk commands without asking: the choice is recorded ahead of
/// the folder, for everything, under the one assertion, and with nothing else to ask for it takes
/// none of its own, since it only tightens. The settings file and the app's status then say it.
#[tokio::test]
async fn the_choice_to_be_asked_is_recorded_ahead_of_the_folder() {
    let mut world = world().await;
    let (records, consumed) = appended_and_consumed(&world.temp);
    let folder = world.folder();
    let root_id = world.root_id(&folder).await;
    let plain = json!({"root_id": root_id, "register_root": folder, "enrollments": []});
    let mut decision = plain.clone();
    decision["ask_for_access"] = json!(true);

    // An assertion for the folder alone covers no choice the person didn't see.
    let without = ok(world.challenge(&plain).await);
    let refused = world
        .set_up(&decision, answering(&without["challenge"]))
        .await;
    assert_eq!(code(&refused).0, "presence_required");
    decision["ask_for_access"] = json!(false);
    assert_eq!(code(&world.challenge(&decision).await).0, "invalid_params");
    decision["ask_for_access"] = json!(true);

    let issued = ok(world.challenge(&decision).await);
    assert_eq!(issued["payload"]["root_id"], root_id);
    let decided = ok(world
        .app
        .call(
            "decision.setup",
            json!({"decision": decision, "example": true, "settings_file": true,
                "presence": answering(&issued["challenge"])}),
            None,
        )
        .await);
    assert_eq!(
        appended_and_consumed(&world.temp),
        (records + 2, consumed + 1)
    );
    let appended: Vec<(u64, Value)> = {
        let conn = world.temp.db();
        let mut statement = conn
            .prepare("SELECT seq, record_json FROM policy_records ORDER BY seq DESC LIMIT 2")
            .unwrap();
        statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .map(|row| {
                let (seq, json) = row.unwrap();
                let record: Value = serde_json::from_str(&json).unwrap();
                (u64::try_from(seq).unwrap(), record["payload"].clone())
            })
            .collect()
    };
    let (registered, choice) = (&appended[0], &appended[1]);
    assert_eq!(registered.1["kind"], "root_registration");
    assert_eq!(decided["seq"], registered.0);
    assert_eq!(
        choice.1,
        json!({"kind": "setting_change", "key": "approval.needed_when.access",
            "scope": {"kind": "global"}, "previous": false, "value": true, "read": 0,
            "page_id": null})
    );

    let status = ok(world.app.call("runtime.status", json!({}), None).await);
    assert_eq!(
        status["settings"]["approval"],
        json!({"always": false, "access": true, "secret": false, "other": false})
    );
    let written = std::fs::read_to_string(&world.temp.settings).unwrap();
    assert!(written.contains("\n    access: true\n"), "{written}");
    let pending = ok(world.app.call("settings.pending", json!({}), None).await);
    assert_eq!(pending["pages"], json!([]), "nothing is left to ask");
    world.running.stop().await;
}

#[tokio::test]
async fn setup_needs_the_assertion_its_challenge_bound() {
    let mut world = world().await;
    let (records, consumed) = appended_and_consumed(&world.temp);
    let codex = world.begin("codex", "mcp", "Codex", 3).await;
    let folder = world.folder();
    let root_id = world.root_id(&folder).await;
    let decision = json!({
        "root_id": root_id,
        "register_root": folder,
        "enrollments": [enrollment(&codex, "codex", ClientKind::Mcp, json!([root_id]), json!([]))],
    });

    // No assertion.
    let missing = world.set_up(&decision, Value::Null).await;
    assert_eq!(code(&missing).0, "presence_required");
    // An assertion for the folder's registration alone binds another decision.
    let alone = ok(world
        .app
        .call("decision.challenge", json!({"register_root": folder}), None)
        .await);
    let other = world
        .set_up(&decision, answering(&alone["challenge"]))
        .await;
    assert_eq!(code(&other).0, "presence_required");
    assert_eq!(
        other.error.as_ref().unwrap().details["reason"],
        "decision_mismatch"
    );
    // An assertion for a setup that connects nothing binds another decision too.
    let fewer = json!({"root_id": root_id, "register_root": folder, "enrollments": []});
    let issued = ok(world.challenge(&fewer).await);
    let narrower = world
        .set_up(&decision, answering(&issued["challenge"]))
        .await;
    assert_eq!(code(&narrower).0, "presence_required");
    assert_eq!(appended_and_consumed(&world.temp), (records, consumed));
    assert!(!world.beside("Overcoil").exists());
    assert_eq!(world.pending_ids().await, std::slice::from_ref(&codex));
    world.running.stop().await;
}

#[tokio::test]
async fn setup_checks_each_part_as_its_own_decision_and_points_at_it() {
    let mut world = world().await;
    let (records, consumed) = appended_and_consumed(&world.temp);
    let claude = world.begin("claude-code", "mcp", "Claude Code", 4).await;
    let folder = world.folder();
    let root_id = world.root_id(&folder).await;

    // A writable root neither registered nor this decision's.
    let decision = json!({
        "root_id": root_id,
        "register_root": folder,
        "enrollments": [enrollment(&claude, "claude-code", ClientKind::Mcp,
            json!(["root_01j8x3n1b3c5d7e9f1g3h5j7zz"]), json!([]))],
    });
    let refused = world.challenge(&decision).await;
    assert_eq!(
        code(&refused),
        (
            "not_found".to_owned(),
            Some("/params/setup/enrollments/0/writable_roots/0".to_owned())
        )
    );
    // The same enrollment named twice.
    let twice = enrollment(
        &claude,
        "claude-code",
        ClientKind::Mcp,
        json!([]),
        json!([]),
    );
    let decision = json!({"root_id": root_id, "register_root": folder,
        "enrollments": [twice, twice]});
    let refused = world.challenge(&decision).await;
    assert_eq!(
        code(&refused),
        (
            "invalid_params".to_owned(),
            Some("/params/setup/enrollments/1/enrollment_id".to_owned())
        )
    );
    // A root ID that isn't one.
    let decision = json!({"root_id": "nope", "register_root": folder, "enrollments": []});
    let refused = world.set_up(&decision, Value::Null).await;
    assert_eq!(
        code(&refused),
        (
            "invalid_params".to_owned(),
            Some("/params/decision/root_id".to_owned())
        )
    );
    assert_eq!(appended_and_consumed(&world.temp), (records, consumed));
    world.running.stop().await;
}

#[tokio::test]
async fn setup_is_refused_once_a_folder_is_registered() {
    let mut world = world().await;
    let first = world.folder();
    let issued = ok(world
        .app
        .call("decision.challenge", json!({"register_root": first}), None)
        .await);
    ok(world
        .app
        .call(
            "decision.register_root",
            json!({"root_id": issued["payload"]["root_id"], "decision": first,
                "example": false, "presence": answering(&issued["challenge"])}),
            None,
        )
        .await);
    let (records, consumed) = appended_and_consumed(&world.temp);
    let second = json!({"name": "More", "path": world.beside("More"), "create": true});
    let root_id = world.root_id(&second).await;
    let decision = json!({"root_id": root_id, "register_root": second, "enrollments": []});
    assert_eq!(code(&world.challenge(&decision).await).0, "setup_done");
    assert_eq!(
        code(&world.set_up(&decision, Value::Null).await).0,
        "setup_done"
    );
    assert_eq!(appended_and_consumed(&world.temp), (records, consumed));
    assert!(!world.beside("More").exists());
    world.running.stop().await;
}

#[tokio::test]
async fn the_protocol_endpoint_never_reaches_setup() {
    let world = world().await;
    let mut cli = Client::connect(&world.running.protocol_socket()).await;
    assert!(cli.authenticate(&world.temp.credential()).await.ok);
    let decision = json!({"root_id": "root_01j8x3n1b3c5d7e9f1g3h5j7k1",
        "register_root": world.folder(), "enrollments": []});
    for (op, params) in [
        ("decision.challenge", json!({"setup": decision})),
        (
            "decision.setup",
            json!({"decision": decision, "example": true, "presence": null}),
        ),
    ] {
        let refused = cli.call(op, params, None).await;
        assert_eq!(code(&refused).0, "approval_channel_required", "{op}");
    }
    assert!(!world.beside("Overcoil").exists());
    world.running.stop().await;
}
