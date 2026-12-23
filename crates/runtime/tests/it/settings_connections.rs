//! The settings file's connections keys and its folders' and clients' entries
//! (`spec/storage/settings-file.md`, safety values, folders and clients; `spec/policy/decisions.md`,
//! `decision.settings`):
//!
//! - `connections.enrollment_minutes` bounds how long a new enrollment waits,
//!   `connections.install_missing_hosts` is what `runtime.status` tells the app, and
//!   `connections.agents_write_new_folders` opens the folders registered after a client connected,
//!   each at its value in force on the chain: the default keeps what the runtime did before, a
//!   stricter line applies on save, a looser one waits for Touch ID, and a file line alone changes
//!   nothing;
//! - a folder's `path` and `registered` and a client's `connected` and `capabilities` change only
//!   through a page the person approves with presence, which appends the records the app's own
//!   decisions append, and a line asking for what only the app does is a problem and asks nothing;
//! - a chain that can't be verified offers no install.
//!
//! Every file and folder is in the test's own directory, never the person's.

#![cfg(debug_assertions)]

use crate::settings_safety::helpers::{approve, code, connect_app, pages, save, started};
use crate::support;

use overcoil_protocol::envelope::Response;
use overcoil_runtime::base64;
use overcoil_runtime::serve::Running;
use overcoil_store::policy::{Payload, RootRegistration};
use serde_json::{Value, json};
use support::{AGENT_HOST, Client, NOW_MS, Temp, start_runtime};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// The root registered after the agent host connected.
    pub const LATER_ROOT: &str = "root_01j8x3n1b3c5d7e9f1g3h5j7m0";

    fn database(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    /// The payload of every record of `kind` the chain holds, in sequence order.
    pub fn payloads(temp: &Temp, kind: &str) -> Vec<Value> {
        let conn = database(temp);
        let mut statement = conn
            .prepare("SELECT record_json FROM policy_records WHERE kind = ?1 ORDER BY seq")
            .unwrap();
        statement
            .query_map([kind], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|json| serde_json::from_str::<Value>(&json.unwrap()).unwrap()["payload"].clone())
            .collect()
    }

    /// How long the enrollment a new command-line client asks for under `name` waits for the
    /// person, in milliseconds.
    pub async fn lifetime(temp: &Temp, running: &Running, name: &str) -> i64 {
        let begun = begin(running, name).await;
        assert!(begun.ok, "{:?}", begun.error);
        let enrollment_id = begun.result.unwrap()["enrollment_id"]
            .as_str()
            .unwrap()
            .to_owned();
        database(temp)
            .query_row(
                "SELECT expires_at - begun_at FROM enrollments WHERE enrollment_id = ?1",
                [enrollment_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// A new command-line client asks to enroll under `name` on the protocol endpoint.
    async fn begin(running: &Running, name: &str) -> Response {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.hello().await.ok);
        client
            .call(
                "client.enroll.begin",
                json!({
                    "name": name,
                    "kind": "cli",
                    "display_name": name,
                    "client_version": "1",
                    "claimed_info": {},
                    "key": base64::encode_url(&[3; 32]),
                }),
                None,
            )
            .await
    }

    pub async fn status(app: &mut Client) -> Value {
        Value::Object(
            app.call("runtime.status", json!({}), None)
                .await
                .result
                .expect("runtime.status answers"),
        )
    }

    /// The members of the settings file's problems `runtime.status` reports with `reason`.
    pub async fn problems(app: &mut Client, reason: &str) -> Vec<String> {
        status(app).await["settings"]["problems"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|problem| problem["reason"] == reason)
            .map(|problem| problem["member"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Each root `root.list` lists to `client`, by name, with whether it may write there.
    pub async fn roots(client: &mut Client) -> Vec<(String, bool)> {
        let listed = client.call("root.list", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|root| {
                (
                    root["name"].as_str().unwrap().to_owned(),
                    root["writable"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    /// The agent host as `client.list` lists it to the app.
    pub async fn codex(app: &mut Client) -> Value {
        let listed = app.call("client.list", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|client| client["principal_id"] == AGENT_HOST)
            .cloned()
            .unwrap()
    }

    /// A folder beside the test's root, created, and its canonical path.
    pub fn folder(temp: &Temp, name: &str) -> String {
        let path = temp.root.parent().unwrap().join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::canonicalize(path)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// The chain the connections tests start from: the test's root, then the agent host, with
    /// `runs.without_approval` granted when `allowed`, then a root registered after it connected.
    /// Answers the host's credential.
    pub fn connected(temp: &Temp, allowed: bool) -> overcoil_protocol::credential::Credential {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let credential = support::enroll_agent_host(&mut store, allowed);
        store
            .append(
                Payload::RootRegistration(RootRegistration {
                    name: "later".to_owned(),
                    path: folder(temp, "later"),
                    root_id: LATER_ROOT.to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
        credential
    }

    /// The agent host, authenticated on the protocol endpoint.
    pub async fn agent(
        running: &Running,
        credential: &overcoil_protocol::credential::Credential,
    ) -> Client {
        let mut agent = Client::connect(&running.protocol_socket()).await;
        let authenticated = agent.authenticate(credential).await;
        assert!(authenticated.ok, "{:?}", authenticated.error);
        agent
    }

    /// The capabilities a list of wire names holds, in the order a settings line writes them.
    pub fn flow_list(capabilities: &[String]) -> String {
        format!("[{}]", capabilities.join(", "))
    }
}

use helpers::*;

/// With no line, everything is as it was before the keys existed: an enrollment waits ten
/// minutes, the app may install a missing host, and a folder registered after a client connected
/// is not writable for it.
#[tokio::test]
async fn the_defaults_keep_what_connecting_did() {
    let temp = Temp::new();
    let credential = connected(&temp, false);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    assert_eq!(
        status(&mut app).await["settings"]["connections"],
        json!({"install_missing_hosts": true})
    );
    assert_eq!(lifetime(&temp, &running, "reader").await, 10 * 60_000);
    let mut agent = agent(&running, &credential).await;
    assert_eq!(
        roots(&mut agent).await,
        [("fixtures".to_owned(), false), ("later".to_owned(), false)]
    );
    running.stop().await;
}

/// A stricter connections line applies at the read with no presence, and the next enrollment
/// and the app's next status meet it.
#[tokio::test]
async fn a_stricter_connections_line_applies_on_save() {
    let temp = Temp::new();
    connected(&temp, false);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let waiting = save(
        &temp,
        &mut app,
        "connections:\n  enrollment_minutes: 5\n  install_missing_hosts: false\n",
    )
    .await;
    assert!(waiting.is_empty(), "nothing waits: {waiting:?}");
    let recorded: Vec<Value> = payloads(&temp, "setting_change")
        .iter()
        .map(|change| json!([change["key"], change["value"], change["page_id"]]))
        .collect();
    assert_eq!(
        recorded,
        [
            json!(["connections.enrollment_minutes", 5, null]),
            json!(["connections.install_missing_hosts", false, null]),
        ]
    );
    assert_eq!(
        status(&mut app).await["settings"]["connections"]["install_missing_hosts"],
        false
    );
    assert_eq!(lifetime(&temp, &running, "reader").await, 5 * 60_000);
    running.stop().await;
}

/// Setup's box once a folder is registered: asked through `settings.set`, being asked before
/// low-risk work uses a secret, a profile or a protected folder applies at once and the app's
/// next status says so, and not being asked again waits for the person's Touch ID on its page.
#[tokio::test]
async fn the_one_choice_tightens_at_once_and_loosens_only_with_touch_id() {
    let temp = Temp::new();
    connected(&temp, false);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let set = |value: bool| json!({"member": "approval.needed_when.access", "value": value});
    let approval =
        |asks: bool| json!({"always": false, "access": asks, "secret": false, "other": false});
    assert_eq!(
        status(&mut app).await["settings"]["approval"],
        approval(false)
    );
    let refused = app
        .call(
            "settings.set",
            json!({"member": "approval.needed_when.access", "value": "no"}),
            None,
        )
        .await;
    assert_eq!(
        refused.error.unwrap().field.as_deref(),
        Some("/params/value")
    );

    let written = app.call("settings.set", set(true), None).await;
    assert_eq!(
        Value::Object(written.result.expect("the line as written")),
        set(true)
    );
    assert_eq!(
        status(&mut app).await["settings"]["approval"],
        approval(true)
    );
    assert!(pages(&mut app).await.is_empty(), "stricter asks nothing");

    assert!(app.call("settings.set", set(false), None).await.ok);
    assert_eq!(
        status(&mut app).await["settings"]["approval"],
        approval(true),
        "the file only asks"
    );
    let waiting = pages(&mut app).await;
    assert_eq!(waiting.len(), 1);
    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(
        status(&mut app).await["settings"]["approval"],
        approval(false)
    );
    running.stop().await;
}

/// `other` is true while some low-risk work the three values reported beside it don't cover needs
/// approval: by one folder's or client's value, or by another approval setting, a retired one
/// included; and not for a value the ones in force everywhere already cover.
#[tokio::test]
async fn a_value_beyond_the_three_reported_ones_is_reported_as_other() {
    use crate::approval_settings::helpers::{
        ACCESS, ALWAYS, BUTTON, RISK_CONFIRM, SECRET, client, folder, global, record,
    };
    for (values, other) in [
        (vec![(ACCESS, client("codex"))], true),
        (vec![(ALWAYS, folder("personal"))], true),
        (vec![(BUTTON, global())], true),
        (vec![(RISK_CONFIRM, folder("personal"))], true),
        (vec![(SECRET, global())], false),
        (
            vec![(ACCESS, global()), (SECRET, folder("personal"))],
            false,
        ),
        (vec![(ACCESS, global()), (ALWAYS, client("codex"))], true),
        (vec![(ALWAYS, global()), (BUTTON, global())], false),
    ] {
        let temp = Temp::new();
        connected(&temp, false);
        {
            let mut store = temp.open_store();
            for (key, scope) in &values {
                record(&mut store, key, scope.clone(), json!(true), None);
            }
        }
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        started(&temp, &mut app).await;
        assert_eq!(
            status(&mut app).await["settings"]["approval"]["other"],
            other,
            "{values:?}"
        );
        running.stop().await;
    }
}

/// A looser connections line waits for Touch ID: until the person approves its page, an
/// enrollment still waits ten minutes and the later folder stays closed to the host; once
/// approved, both follow it, in the host's open session too, and the folders it connected
/// without stay closed. A stricter line in the client's own entry applies at once, and emptying
/// the file changes nothing.
#[tokio::test]
async fn a_looser_connections_line_waits_for_touch_id() {
    let temp = Temp::new();
    let credential = connected(&temp, false);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let mut agent = agent(&running, &credential).await;
    started(&temp, &mut app).await;
    let looser = "connections:\n  agents_write_new_folders: true\n  enrollment_minutes: 20\n";
    let waiting = save(&temp, &mut app, looser).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let changes = waiting[0]["changes"].as_array().unwrap();
    let keys: Vec<&Value> = changes.iter().map(|change| &change["key"]).collect();
    assert_eq!(
        keys,
        [
            "connections.agents_write_new_folders",
            "connections.enrollment_minutes"
        ]
    );
    assert!(changes.iter().all(|change| change["direction"] == "looser"));
    assert_eq!(
        lifetime(&temp, &running, "first").await,
        10 * 60_000,
        "the line alone changes nothing"
    );
    assert_eq!(
        roots(&mut agent).await,
        [("fixtures".to_owned(), false), ("later".to_owned(), false)]
    );

    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(lifetime(&temp, &running, "second").await, 20 * 60_000);
    assert_eq!(
        roots(&mut agent).await,
        [("fixtures".to_owned(), false), ("later".to_owned(), true)],
        "only the folder added after it connected opens"
    );

    let tighter = format!(
        "{looser}clients:\n  codex:\n    connections:\n      agents_write_new_folders: false\n"
    );
    assert!(save(&temp, &mut app, &tighter).await.is_empty());
    assert_eq!(
        roots(&mut agent).await,
        [("fixtures".to_owned(), false), ("later".to_owned(), false)],
        "the client's own stricter line applies on save"
    );
    assert!(save(&temp, &mut app, "").await.is_empty());
    assert_eq!(
        roots(&mut agent).await,
        [("fixtures".to_owned(), false), ("later".to_owned(), false)],
        "an empty file undoes nothing"
    );
    assert_eq!(lifetime(&temp, &running, "third").await, 20 * 60_000);
    running.stop().await;
}

/// A folder's entry adds and removes a folder only through a page approved with presence, which
/// appends the registration or its revocation as the app's own decisions do; another path for a
/// registered folder asks for what only the app does.
#[tokio::test]
async fn a_folder_entry_adds_and_removes_folders_with_touch_id() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let home = temp
        .settings
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    std::fs::create_dir_all(home.join("automation")).unwrap();
    let canonical = std::fs::canonicalize(home.join("automation"))
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;

    let adding = "folders:\n  Automation:\n    path: \"~/automation\"\n";
    let waiting = save(&temp, &mut app, adding).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let change = &waiting[0]["changes"][0];
    assert_eq!(change["key"], "path");
    assert_eq!(
        change["scope"],
        json!({"kind": "folder", "name": "Automation"})
    );
    assert_eq!(
        (change["in_force"].clone(), change["asked"].clone()),
        (Value::Null, json!("~/automation"))
    );
    assert_eq!(change["direction"], "looser");
    assert_eq!(
        roots(&mut app).await.len(),
        1,
        "nothing is added before Touch ID"
    );
    let refused = app
        .call(
            "decision.settings",
            json!({"page_id": waiting[0]["page_id"], "answer": "approve", "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&refused), "presence_required");

    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    let registrations = payloads(&temp, "root_registration");
    assert_eq!(registrations.len(), 2);
    assert_eq!(registrations[1]["name"], "Automation");
    assert_eq!(registrations[1]["path"], json!(canonical));
    assert!(payloads(&temp, "setting_change").is_empty());
    let names: Vec<String> = roots(&mut app)
        .await
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["Automation", "fixtures"]);
    assert!(
        save(&temp, &mut app, adding).await.is_empty(),
        "nothing asks again"
    );
    assert!(problems(&mut app, "needs_the_app").await.is_empty());

    let removing = format!("{adding}    registered: false\n");
    let waiting = save(&temp, &mut app, &removing).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let change = &waiting[0]["changes"][0];
    assert_eq!(change["key"], "registered");
    assert_eq!(change["direction"], "stricter");
    assert_eq!(
        roots(&mut app).await.len(),
        2,
        "nothing is removed before Touch ID"
    );
    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    let revoked = payloads(&temp, "revocation");
    assert_eq!(revoked.len(), 1);
    assert_eq!(revoked[0]["subject"], "root_registration");
    assert_eq!(revoked[0]["root_id"], registrations[1]["root_id"]);
    let names: Vec<String> = roots(&mut app)
        .await
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["fixtures"]);

    let moving = format!(
        "folders:\n  fixtures:\n    path: \"{}\"\n",
        folder(&temp, "elsewhere")
    );
    assert!(save(&temp, &mut app, &moving).await.is_empty());
    assert_eq!(
        problems(&mut app, "needs_the_app").await,
        ["folders.fixtures.path"]
    );
    assert_eq!(payloads(&temp, "root_registration").len(), 2);
    running.stop().await;
}

/// A client's entry withdraws and grants capabilities granted apart, and disconnects it, only
/// through a page approved with presence, which appends the records the app's own decisions
/// append; a capability its connection granted, one no client may ask for, and connecting a
/// client again ask for what only the app does.
#[tokio::test]
async fn a_client_entry_changes_grants_and_disconnects_with_touch_id() {
    let temp = Temp::new();
    let credential = connected(&temp, true);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let mut agent = agent(&running, &credential).await;
    started(&temp, &mut app).await;
    let mut held: Vec<String> = codex(&mut app).await["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|capability| capability.as_str().unwrap().to_owned())
        .collect();
    held.sort();
    assert!(held.contains(&"runs.without_approval".to_owned()));
    let without: Vec<String> = held
        .iter()
        .filter(|capability| *capability != "runs.without_approval")
        .cloned()
        .collect();
    let line = |capabilities: &[String]| {
        format!(
            "clients:\n  codex:\n    capabilities: {}\n",
            flow_list(capabilities)
        )
    };

    let waiting = save(&temp, &mut app, &line(&without)).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let change = &waiting[0]["changes"][0];
    assert_eq!(change["key"], "capabilities");
    assert_eq!(change["scope"], json!({"kind": "client", "name": "codex"}));
    assert_eq!(change["direction"], "stricter");
    assert_eq!(change["in_force"], json!(held));
    assert!(payloads(&temp, "revocation").is_empty());
    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    let revoked = payloads(&temp, "revocation");
    assert_eq!(
        revoked,
        [
            json!({"kind": "revocation", "subject": "capability_grant", "principal_id": AGENT_HOST, "capability": "runs.without_approval"})
        ]
    );
    assert_eq!(codex(&mut app).await["capability_grants"], json!([]));

    // Granting runs without approval back is the person's own initiative, never a line's.
    assert!(save(&temp, &mut app, &line(&held)).await.is_empty());
    assert_eq!(
        problems(&mut app, "needs_the_app").await,
        ["clients.codex.capabilities"]
    );
    let cut: Vec<String> = without
        .iter()
        .filter(|capability| *capability != "runs.cancel_own")
        .cloned()
        .collect();
    assert!(save(&temp, &mut app, &line(&cut)).await.is_empty());
    assert_eq!(
        problems(&mut app, "needs_the_app").await,
        ["clients.codex.capabilities"],
        "what connecting granted changes only by connecting again"
    );

    let mut observing = without.clone();
    observing.push("runs.observe_scheduled".to_owned());
    let waiting = save(&temp, &mut app, &line(&observing)).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["changes"][0]["direction"], "looser");
    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    let grants = payloads(&temp, "capability_grant");
    assert_eq!(
        grants.last().unwrap(),
        &json!({"kind": "capability_grant", "principal_id": AGENT_HOST, "capability": "runs.observe_scheduled"})
    );

    let disconnecting = format!("{}    connected: false\n", line(&observing));
    let waiting = save(&temp, &mut app, &disconnecting).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let change = &waiting[0]["changes"][0];
    assert_eq!(change["key"], "connected");
    assert_eq!(change["direction"], "stricter");
    let still = agent.call("runtime.status", json!({}), None).await;
    assert!(still.ok, "the client stays connected before Touch ID");
    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    let revoked = payloads(&temp, "revocation");
    assert_eq!(revoked.last().unwrap()["subject"], "client_enrollment");
    assert_eq!(revoked.last().unwrap()["principal_id"], AGENT_HOST);
    assert_eq!(codex(&mut app).await["state"], "revoked");
    let mut again = Client::connect(&running.protocol_socket()).await;
    assert!(!again.authenticate(&credential).await.ok);

    let reconnecting = "clients:\n  codex:\n    connected: true\n";
    assert!(save(&temp, &mut app, reconnecting).await.is_empty());
    assert_eq!(
        problems(&mut app, "needs_the_app").await,
        ["clients.codex.connected"],
        "connecting again takes Connect in Overcoil"
    );
    running.stop().await;
}

/// A `capabilities` line that adds one a client may ask for beside one only the app grants asks
/// for nothing: no page waits, nothing is granted, and `needs_the_app` names the line, so the
/// capability a client may ask for is no way in for the one it may not.
#[tokio::test]
async fn a_list_adding_what_only_the_app_grants_asks_for_none_of_it() {
    let temp = Temp::new();
    let credential = connected(&temp, false);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let _agent = agent(&running, &credential).await;
    started(&temp, &mut app).await;
    let held: Vec<String> = codex(&mut app).await["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|capability| capability.as_str().unwrap().to_owned())
        .collect();
    assert!(!held.contains(&"runs.without_approval".to_owned()));
    let mut asked = held.clone();
    asked.extend(
        [
            "runs.observe_scheduled",
            "runs.without_approval",
            "schedules.propose",
        ]
        .map(str::to_owned),
    );
    let text = format!(
        "clients:\n  codex:\n    capabilities: {}\n",
        flow_list(&asked)
    );

    assert!(
        save(&temp, &mut app, &text).await.is_empty(),
        "no page waits"
    );
    assert_eq!(
        problems(&mut app, "needs_the_app").await,
        ["clients.codex.capabilities"]
    );
    assert!(
        payloads(&temp, "capability_grant")
            .iter()
            .all(|grant| grant["principal_id"] != AGENT_HOST),
        "nothing is granted to the client"
    );
    assert_eq!(codex(&mut app).await["capability_grants"], json!([]));
    running.stop().await;
}

/// A chain that can't be verified offers no install, whatever the default, and asks nothing
/// for a folder's entry.
#[tokio::test]
async fn a_chain_that_cant_be_verified_offers_no_install() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let db = temp.support.join("store").join("overcoil.db");
    let changed = rusqlite::Connection::open(db)
        .unwrap()
        .execute(
            "UPDATE policy_records SET record_json = json_set(record_json, '$.payload.name', 'edited')
             WHERE seq = 1",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let status = status(&mut app).await;
    assert_eq!(status["integrity"], "lockdown");
    assert_eq!(
        status["settings"]["connections"]["install_missing_hosts"],
        false
    );
    assert_eq!(
        status["settings"]["approval"],
        json!({"always": true, "access": true, "secret": true, "other": true}),
        "no word promises a run without asking"
    );
    let adding = format!(
        "folders:\n  Work:\n    path: \"{}\"\n",
        folder(&temp, "work")
    );
    assert!(save(&temp, &mut app, &adding).await.is_empty());
    assert!(pages(&mut app).await.is_empty());
    running.stop().await;
}
