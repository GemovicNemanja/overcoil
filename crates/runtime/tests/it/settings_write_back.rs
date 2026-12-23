//! The settings file's write-back (`spec/storage/settings-file.md`, writes): a decision the
//! person makes in the app that a settings key states is written into its line, so the file says
//! what is in force:
//!
//! - a folder registered or removed, a client connected or disconnected, a capability granted or
//!   withdrawn, retention changed and a settings page approved each write the lines they move,
//!   with the catalogue's block above a line the write adds;
//! - the person's comments, order and unknown lines stay, byte for byte;
//! - the read that follows the write proposes nothing;
//! - a file the runtime can't write keeps the decision, reports each line it couldn't write, and
//!   the next write that succeeds writes them;
//! - nothing is written in lockdown;
//! - at the start, the file an earlier release wrote gets the current header and every key it
//!   lacks, each with its block, a safety key at its value in force, so nothing is asked or
//!   recorded.
//!
//! Every file and folder is in the test's own directory, never the person's.

#![cfg(debug_assertions)]

use crate::settings_connections::helpers::{agent, codex, connected, folder, problems};
use crate::settings_safety::helpers::{
    approve, connect_app, line_rows, pages, save, setting_changes, started,
};
use crate::support;

use std::fs;
use std::path::{Path, PathBuf};

use overcoil_protocol::envelope::Response;
use overcoil_runtime::base64;
use overcoil_runtime::serve::Running;
use serde_json::{Value, json};
use support::{AGENT_HOST, Client, Temp, answering, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The person's own file: a header of their words, a line no key names and a preference with
    /// a trailing comment.
    pub const MINE: &str = "# The person's own words.\nmystery: 1  # no key of Overcoil's\n\nruns:\n  at_the_same_time: 2  # two at once\n";

    pub fn text(temp: &Temp) -> String {
        fs::read_to_string(&temp.settings).unwrap()
    }

    /// The test's home folder, which the settings file's folder sits in.
    pub fn home(temp: &Temp) -> PathBuf {
        temp.settings
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    /// A folder in the test's home folder, created.
    pub fn in_home(temp: &Temp, name: &str) -> PathBuf {
        let path = home(temp).join(name);
        fs::create_dir_all(&path).unwrap();
        fs::canonicalize(path).unwrap()
    }

    /// Registers the folder at `path` under `name` as the app does after the person's Touch ID.
    pub async fn register(app: &mut Client, name: &str, path: &Path) -> Response {
        let root = json!({"name": name, "path": path, "create": false});
        let issued = app
            .call("decision.challenge", json!({"register_root": root}), None)
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let issued = issued.result.unwrap();
        app.call(
            "decision.register_root",
            json!({"root_id": issued["payload"]["root_id"], "decision": root, "example": false,
                   "presence": answering(&issued["challenge"])}),
            None,
        )
        .await
    }

    /// The root ID `root.list` lists for `name`.
    pub async fn root_id(app: &mut Client, name: &str) -> Option<String> {
        let listed = app.call("root.list", json!({}), None).await;
        listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|root| root["name"] == name)
            .map(|root| root["root_id"].as_str().unwrap().to_owned())
    }

    /// Every problem `runtime.status` reports, as its reason and member.
    pub async fn all_problems(app: &mut Client) -> Vec<(String, String)> {
        let status = app.call("runtime.status", json!({}), None).await;
        status.result.unwrap()["settings"]["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|problem| {
                (
                    problem["reason"].as_str().unwrap().to_owned(),
                    problem["member"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// Asserts that nothing waits for the person and no line asks for anything: the read after
    /// a write-back judged every line it wrote equal to the value in force.
    pub async fn nothing_asked(temp: &Temp, app: &mut Client) {
        assert!(started(temp, app).await.is_empty(), "no page");
        assert!(
            line_rows(temp)
                .iter()
                .all(|(_, _, _, state)| state.as_deref() != Some("pending")),
            "{:?}",
            line_rows(temp)
        );
    }

    pub async fn ok(response: Response) -> serde_json::Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// Enrolls a new command-line client named `name` as the app does after the person's Touch
    /// ID, granting what its kind is proposed.
    pub async fn enroll(running: &Running, app: &mut Client, name: &str) {
        let mut asking = Client::connect(&running.protocol_socket()).await;
        assert!(asking.hello().await.ok);
        let begun = ok(asking
            .call(
                "client.enroll.begin",
                json!({"name": name, "kind": "cli", "display_name": name, "client_version": "1",
                       "claimed_info": {}, "key": base64::encode_url(&[5; 32])}),
                None,
            )
            .await)
        .await;
        let decision = json!({"enrollment_id": begun["enrollment_id"], "name": name,
            "capabilities": begun["proposed_capabilities"], "writable_roots": []});
        let issued = ok(app
            .call(
                "decision.challenge",
                json!({"enroll_client": decision}),
                None,
            )
            .await)
        .await;
        ok(app
            .call(
                "decision.enroll_client",
                json!({"decision": decision, "presence": answering(&issued["challenge"])}),
                None,
            )
            .await)
        .await;
    }

    /// `items` as the flow sequence the write-back writes.
    pub fn flow(items: &[String]) -> String {
        format!("[{}]", items.join(", "))
    }

    /// The capabilities the agent host holds, sorted, as `client.list` lists them.
    pub async fn held(app: &mut Client) -> Vec<String> {
        let mut held: Vec<String> = codex(app).await["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|capability| capability.as_str().unwrap().to_owned())
            .collect();
        held.sort();
        held
    }
}

use helpers::*;

/// Registering a folder writes its entry, its path below the home folder with `~` and each line
/// with the catalogue's block, after the person's lines, which stay as they were; removing it
/// says so in the same entry. Neither asks anything.
#[tokio::test]
async fn a_folder_registered_or_removed_is_written_into_its_entry() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    temp.write_settings(MINE);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let work = in_home(&temp, "Work");

    ok(register(&mut app, "Work", &work).await).await;
    let written = text(&temp);
    assert!(written.starts_with(MINE), "{written}");
    let added = &written[MINE.len()..];
    assert!(
        added.starts_with("\nfolders:\n  Work:\n    # The folder"),
        "{added}"
    );
    assert!(added.contains("\n    path: ~/Work\n"), "{added}");
    assert!(added.ends_with("\n    registered: true\n"), "{added}");
    assert!(
        added.lines().all(|line| line.chars().count() <= 80),
        "{added}"
    );
    nothing_asked(&temp, &mut app).await;
    assert_eq!(
        all_problems(&mut app).await,
        [("unknown_member".to_owned(), "mystery".to_owned())]
    );

    let work_id = root_id(&mut app, "Work").await.unwrap();
    ok(app
        .call("decision.remove_root", json!({"root_id": work_id}), None)
        .await)
    .await;
    let removed = text(&temp);
    assert_eq!(
        removed,
        written.replace("    registered: true\n", "    registered: false\n")
    );
    nothing_asked(&temp, &mut app).await;
    assert_eq!(root_id(&mut app, "Work").await, None);
    running.stop().await;
}

/// A capability withdrawn or granted writes the client's list, a disconnection says so and takes
/// the list out with its block, and a client connected in the app is written with what it was
/// granted; none asks anything.
#[tokio::test]
async fn a_client_connected_granted_withdrawn_or_disconnected_is_written() {
    let temp = Temp::new();
    let credential = connected(&temp, true);
    temp.write_settings(MINE);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let _agent = agent(&running, &credential).await;
    started(&temp, &mut app).await;

    ok(app
        .call(
            "decision.withdraw_capability",
            json!({"principal_id": AGENT_HOST, "capability": "runs.without_approval"}),
            None,
        )
        .await)
    .await;
    let without = held(&mut app).await;
    assert!(!without.contains(&"runs.without_approval".to_owned()));
    let written = text(&temp);
    assert!(written.starts_with(MINE), "{written}");
    assert!(
        written.ends_with(&format!("    capabilities: {}\n", flow(&without))),
        "{written}"
    );
    assert!(
        written.contains("\nclients:\n  codex:\n    # What the client may do."),
        "{written}"
    );
    nothing_asked(&temp, &mut app).await;

    let grant = json!({"principal_id": AGENT_HOST, "capability": "runs.observe_scheduled"});
    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"grant_capability": grant}),
            None,
        )
        .await)
    .await;
    ok(app
        .call(
            "decision.grant_capability",
            json!({"decision": grant, "presence": answering(&issued["challenge"])}),
            None,
        )
        .await)
    .await;
    let observing = held(&mut app).await;
    assert!(observing.contains(&"runs.observe_scheduled".to_owned()));
    let granted = text(&temp);
    assert_eq!(
        granted,
        written.replace(&flow(&without), &flow(&observing)),
        "only the list changes"
    );
    nothing_asked(&temp, &mut app).await;

    ok(app
        .call(
            "decision.revoke_client",
            json!({"principal_id": AGENT_HOST}),
            None,
        )
        .await)
    .await;
    let revoked = text(&temp);
    assert!(revoked.starts_with(MINE), "{revoked}");
    assert!(revoked.contains("\nclients:\n  codex:\n"), "{revoked}");
    assert!(revoked.ends_with("    connected: false\n"), "{revoked}");
    assert!(!revoked.contains("capabilities"), "{revoked}");
    assert!(!revoked.contains("What the client may do"), "{revoked}");
    nothing_asked(&temp, &mut app).await;
    assert!(problems(&mut app, "needs_the_app").await.is_empty());

    enroll(&running, &mut app, "reader").await;
    let enrolled = text(&temp);
    assert!(enrolled.starts_with(&revoked), "{enrolled}");
    let reader = &enrolled[revoked.len()..];
    assert!(reader.starts_with("  reader:\n"), "{reader}");
    assert!(reader.contains("\n    connected: true\n"), "{reader}");
    assert!(reader.contains("\n    capabilities: ["), "{reader}");
    nothing_asked(&temp, &mut app).await;
    running.stop().await;
}

/// Retention the person changes in the app is written at the top level, in its section, with
/// each line's block; a limit left at its default adds no line, and putting one back writes the
/// default over the person's line.
#[tokio::test]
async fn retention_changed_in_the_app_is_written() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    temp.write_settings(MINE);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let choice = |days: Option<u64>| {
        json!({"command_id": null, "artifact_budget_bytes": null, "artifact_max_age_ms": null,
               "metadata_only": false, "run_max_age_ms": days.map(|days| days * 86_400_000),
               "run_max_count": null, "run_max_output_bytes": 268_435_456})
    };
    ok(app.retain(choice(Some(7))).await).await;
    let written = text(&temp);
    assert!(written.starts_with(MINE), "{written}");
    let added = &written[MINE.len()..];
    assert!(added.starts_with("\nretention:\n  # Days a run"), "{added}");
    assert!(added.contains("\n  run_payload_age_days: 7\n"), "{added}");
    assert!(
        added.contains("\n  output_budget: \"256 MiB\"\n"),
        "{added}"
    );
    assert!(!added.contains("run_payload_count"), "{added}");
    assert!(!added.contains("artifact_"), "{added}");
    nothing_asked(&temp, &mut app).await;

    ok(app.retain(choice(None)).await).await;
    assert_eq!(
        text(&temp),
        written.replace("run_payload_age_days: 7\n", "run_payload_age_days: 30\n")
    );
    nothing_asked(&temp, &mut app).await;
    running.stop().await;
}

/// Approving a settings page writes what it allowed: the folder a path line added is written
/// registered, the person's path line left as they wrote it, and a looser line the page allowed
/// is left as it stands, since it states the value in force.
#[tokio::test]
async fn an_approved_page_writes_what_it_allowed() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    in_home(&temp, "automation");
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;

    let asking = format!(
        "{MINE}\nconfirmations:\n  lifetime_seconds: 400\n\nfolders:\n  Automation:\n    path: \"~/automation/\"\n"
    );
    let waiting = save(&temp, &mut app, &asking).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["changes"].as_array().unwrap().len(), 2);
    ok(approve(&mut app, &waiting[0]["page_id"]).await).await;
    let written = text(&temp);
    assert!(written.starts_with(&asking), "{written}");
    let added = &written[asking.len()..];
    assert!(added.starts_with("    # Whether Overcoil reads"), "{added}");
    assert!(added.ends_with("\n    registered: true\n"), "{added}");
    nothing_asked(&temp, &mut app).await;
    assert!(problems(&mut app, "needs_the_app").await.is_empty());
    running.stop().await;
}

/// A file the runtime can't write keeps the decision: the folder is registered, and each line
/// it couldn't write is a `not_written_back` problem, with no page. Once the file can be written
/// again, the next write writes those lines too, and the problems go.
#[tokio::test]
async fn a_write_that_fails_keeps_the_decision_and_the_next_one_catches_up() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    temp.write_settings(MINE);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let broken = "runs: [\n";
    save(&temp, &mut app, broken).await;
    let work = in_home(&temp, "Work");

    ok(register(&mut app, "Work", &work).await).await;
    assert!(
        root_id(&mut app, "Work").await.is_some(),
        "the decision holds"
    );
    assert_eq!(text(&temp), broken, "the file is left as it was");
    let reported: Vec<(String, String)> = all_problems(&mut app)
        .await
        .into_iter()
        .filter(|(reason, _)| reason == "not_written_back")
        .collect();
    assert_eq!(
        reported,
        [
            (
                "not_written_back".to_owned(),
                "folders.Work.path".to_owned()
            ),
            (
                "not_written_back".to_owned(),
                "folders.Work.registered".to_owned()
            ),
        ]
    );
    assert!(pages(&mut app).await.is_empty(), "no page");

    save(&temp, &mut app, MINE).await;
    let more = in_home(&temp, "More");
    ok(register(&mut app, "More", &more).await).await;
    let written = text(&temp);
    assert!(written.starts_with(MINE), "{written}");
    assert!(written.contains("\n  Work:\n"), "{written}");
    assert!(written.contains("\n    path: ~/Work\n"), "{written}");
    assert!(written.contains("\n  More:\n"), "{written}");
    assert!(written.contains("\n    path: ~/More\n"), "{written}");
    assert!(
        !all_problems(&mut app)
            .await
            .iter()
            .any(|(reason, _)| reason == "not_written_back")
    );
    nothing_asked(&temp, &mut app).await;
    running.stop().await;
}

/// A line the person changed after a write failed is theirs: the next write leaves it, and the
/// problem goes with the slot.
#[tokio::test]
async fn a_line_changed_after_a_failed_write_is_left_to_the_person() {
    let temp = Temp::new();
    let credential = connected(&temp, true);
    let line =
        |capabilities: &str| format!("clients:\n  codex:\n    capabilities: {capabilities}\n");
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let _agent = agent(&running, &credential).await;
    started(&temp, &mut app).await;
    let before = held(&mut app).await;
    save(&temp, &mut app, &line(&flow(&before))).await;
    let broken = "runs: [\n";
    save(&temp, &mut app, broken).await;
    ok(app
        .call(
            "decision.withdraw_capability",
            json!({"principal_id": AGENT_HOST, "capability": "runs.without_approval"}),
            None,
        )
        .await)
    .await;
    assert_eq!(text(&temp), broken);

    // The person writes the list again with a capability the client may ask for, which is a
    // page of its own, not the withdrawal's line.
    let mut observing = held(&mut app).await;
    observing.push("runs.observe_scheduled".to_owned());
    observing.sort();
    let theirs = line(&flow(&observing));
    let waiting = save(&temp, &mut app, &theirs).await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    let work = folder(&temp, "Work");
    ok(register(&mut app, "Work", Path::new(&work)).await).await;
    let written = text(&temp);
    assert!(
        written.ends_with(&theirs),
        "the person's line stays: {written}"
    );
    assert!(
        !all_problems(&mut app)
            .await
            .iter()
            .any(|(reason, _)| reason == "not_written_back")
    );
    running.stop().await;
}

/// In lockdown nothing is written back: the decisions are refused, and the preference line the
/// app changes is the only change the file sees.
#[tokio::test]
async fn nothing_is_written_back_in_lockdown() {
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
    temp.write_settings(MINE);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    let status = app.call("runtime.status", json!({}), None).await;
    assert_eq!(status.result.unwrap()["integrity"], "lockdown");
    let work = in_home(&temp, "Work");
    let root = json!({"name": "Work", "path": work, "create": false});
    let refused = app
        .call(
            "decision.register_root",
            json!({"root_id": "root_01j8x3n1b3c5d7e9f1g3h5j7m1", "decision": root,
                   "example": false, "presence": null}),
            None,
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "integrity_lockdown");
    assert_eq!(text(&temp), MINE);
    ok(app
        .call(
            "settings.set",
            json!({"member": "appearance", "value": "dark"}),
            None,
        )
        .await)
    .await;
    assert_eq!(text(&temp), format!("{MINE}appearance: dark\n"));
    running.stop().await;
}

/// At the start the runtime brings the file up to date: the file an earlier release wrote, which
/// lacks `auto_update`, gains it at the value in force, `false` after the person turned it off and
/// `true`, the default, with nothing recorded, and every other key it lacked; its own lines stay,
/// and nothing is asked or recorded.
#[tokio::test]
async fn at_the_start_the_file_gains_each_key_it_lacks_at_its_value_in_force() {
    use overcoil_runtime::settings_file::write_back::HEADER;
    let contract = overcoil_fixtures::spec_text("storage/settings-file.md").unwrap();
    let (_, section) = contract
        .split_once("## The file an earlier release wrote\n")
        .unwrap();
    let (_, yaml) = section.split_once("```yaml\n").unwrap();
    let (earlier, _) = yaml.split_once("```").unwrap();
    for turned_off in [false, true] {
        let temp = Temp::new();
        if turned_off {
            let running = start_runtime(&temp).await;
            let mut app = connect_app(&running).await;
            started(&temp, &mut app).await;
            assert!(
                save(&temp, &mut app, "auto_update: false\n")
                    .await
                    .is_empty()
            );
            running.stop().await;
        }
        let recorded = if turned_off {
            setting_changes(&temp).len()
        } else {
            0
        };
        temp.write_settings(earlier);
        let mut config = temp.config();
        config.update_settings_file = true;
        let running = overcoil_runtime::serve::start(config).await.unwrap();
        let deadline = std::time::Instant::now() + support::BOUND;
        while !text(&temp).starts_with(HEADER) {
            assert!(std::time::Instant::now() < deadline, "{}", text(&temp));
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let written = text(&temp);
        let line = format!("\nauto_update: {}\n", !turned_off);
        assert!(written.ends_with(&line), "{written}");
        for kept in earlier.lines().skip(3) {
            assert!(written.contains(kept), "{kept}");
        }
        let mut app = connect_app(&running).await;
        nothing_asked(&temp, &mut app).await;
        assert_eq!(setting_changes(&temp).len(), recorded);
        assert!(all_problems(&mut app).await.is_empty());
        let status = ok(app.call("update.status", json!({}), None).await).await;
        assert_eq!(status["auto_update"], !turned_off);
        running.stop().await;
    }
}
