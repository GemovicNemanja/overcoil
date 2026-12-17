//! The Raycast export over the real socket, as the built-in principal, with the export folder
//! under the test's own support directory: the export following the files' `buttons` at start,
//! after a catalogue change and when `export.raycast` asks, `export.status`, and the one-time
//! move of the exports into the files. The commands are those of `spec/export/fixtures/`, in
//! disposable roots; no shim is run and nothing touches Raycast.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicI64;

use overcoil_fixtures::Manifest;
use overcoil_integrations::export::shim;
use overcoil_runtime::serve::start;
use overcoil_runtime::watching::Change;
use overcoil_store::invocation::Scope;
use overcoil_store::keys::KeyItem;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::{OpenOptions, Store};
use overcoil_store::policy::{FileMove, Moved, Payload, Policy};
use serde_json::{Value, json};
use support::{
    Client, FakeClock, FakeVerifier, FakeWatcher, NOW_MS, RecordingNotifier, Temp, start_runtime,
};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn fixture(name: &str) -> Vec<u8> {
        Manifest::load("export", "shims")
            .unwrap()
            .file(&format!("files/{name}.md"))
            .unwrap()
    }

    /// The file with `buttons: [raycast]`.
    pub fn on_raycast(bytes: &[u8]) -> Vec<u8> {
        overcoil_format::set_member(bytes, "buttons", &json!(["raycast"])).unwrap()
    }

    /// A command whose only input is sensitive, so no Raycast argument can carry it.
    pub fn sensitive() -> Vec<u8> {
        b"---\novercoil: 1\nid: \"6e1d0c4b-2a3f-4d5e-8b7c-9a0f1e2d3c4b\"\nname: token-check\ntitle: Check a token\nrisk: low\ncwd: /\nparams:\n  - name: token\n    type: text\n    sensitive: true\n---\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n".to_vec()
    }

    /// A command with four inputs and no default, one more than Raycast's three arguments.
    pub fn crowded() -> Vec<u8> {
        let params: String = ["a", "b", "c", "d"]
            .iter()
            .map(|name| format!("  - name: {name}\n    type: text\n"))
            .collect();
        format!(
            "---\novercoil: 1\nid: \"7f2e1d5c-3b4a-4e6f-9c8d-0b1a2f3e4d5c\"\nname: crowded\ntitle: Take four inputs\nrisk: low\ncwd: /\nparams:\n{params}---\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n"
        )
        .into_bytes()
    }

    /// The command-line tool a shim calls, under the login user's home as the runtime resolves
    /// it.
    pub fn cli_path() -> String {
        overcoil_runtime::platform::login_user()
            .unwrap()
            .home
            .join(".local/bin/overcoil")
            .to_string_lossy()
            .into_owned()
    }

    /// The shim a file gives, as the runtime builds it.
    pub fn shim_of(bytes: &[u8]) -> overcoil_integrations::export::Shim {
        let document = overcoil_format::parse_document(bytes).document.unwrap();
        shim(&document, &cli_path()).unwrap()
    }

    pub fn folder(temp: &Temp) -> PathBuf {
        temp.support.join("exports").join("raycast")
    }

    /// The file names in the export folder, sorted; none when it doesn't exist.
    pub fn shims(temp: &Temp) -> Vec<String> {
        let Ok(entries) = fs::read_dir(folder(temp)) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// `names`, sorted.
    pub fn sorted(mut names: Vec<String>) -> Vec<String> {
        names.sort();
        names
    }

    pub async fn ok(client: &mut Client, op: &str, params: Value, id: Option<&str>) -> Value {
        let response = client.call(op, params, id).await;
        assert!(response.ok, "{op}: {:?}", response.error);
        Value::Object(response.result.unwrap())
    }

    pub async fn local(temp: &Temp, running: &overcoil_runtime::serve::Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// Each row of `export.status` as its path and state.
    pub async fn states(client: &mut Client) -> Vec<(String, String)> {
        let status = ok(client, "export.status", json!({"target": "raycast"}), None).await;
        status["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["path"].as_str().unwrap().to_owned(),
                    item["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// Waits, within a bound no healthy run reaches, until the export folder holds `wanted`.
    pub async fn until_shims(temp: &Temp, wanted: &[String]) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while shims(temp) != wanted {
            assert!(
                std::time::Instant::now() < deadline,
                "the folder holds {:?}, not {wanted:?}",
                shims(temp)
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// A store at version 20, the one before the move, with the root registered.
    pub fn store_before_the_move(temp: &Temp) -> Store {
        let through_18 = Migrations::new(
            Migrations::builtin()
                .steps()
                .iter()
                .filter(|step| step.version <= 20)
                .cloned()
                .collect(),
        )
        .unwrap();
        let mut store = Store::open(
            &temp.support,
            &through_18,
            &OpenOptions {
                product_version: "previous",
                now_ms: NOW_MS,
            },
            temp.keys.clone(),
        )
        .unwrap();
        temp.register_root(&mut store);
        store
    }

    fn insert_row(temp: &Temp, path: &str, command_id: &str, values: [&str; 3]) {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
            .unwrap()
            .execute(
                "INSERT INTO raycast_exports (path, command_id, target, schema_digest,
                    metadata_revision, generated_hash, generated_at)
                 VALUES (?1, ?2, 'raycast', ?3, ?4, ?5, ?6)",
                rusqlite::params![path, command_id, values[0], values[1], values[2], NOW_MS],
            )
            .unwrap();
    }

    /// Records a shim an earlier release exported, with its file in the folder.
    pub fn exported_earlier(temp: &Temp, bytes: &[u8]) -> String {
        let built = shim_of(bytes);
        fs::create_dir_all(folder(temp)).unwrap();
        let path = folder(temp).join(&built.file_name);
        fs::write(&path, &built.bytes).unwrap();
        insert_row(
            temp,
            &path.to_string_lossy(),
            &built.command_id,
            [
                &built.schema_revision,
                &built.metadata_revision,
                &built.generated_hash,
            ],
        );
        built.file_name
    }

    /// Records a row for a command an earlier release exported, whose file is gone.
    pub fn row_without_a_file(temp: &Temp, command_id: &str) {
        let path = folder(temp).join(format!("overcoil-gone-{}.sh", &command_id[..8]));
        insert_row(
            temp,
            &path.to_string_lossy(),
            command_id,
            ["s", "m", &"0".repeat(64)],
        );
    }

    /// Requests a run and waits for its end: the end state, or the refusal's code and reason.
    pub async fn request(client: &mut Client, command: &str, request_id: &str) -> Value {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        match response.error {
            Some(error) => json!({"code": error.code, "reason": error.details.get("reason")}),
            None => {
                let run_id = response.result.unwrap()["run_id"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                json!({"state": client.wait_for_run(&run_id).await["state"]})
            }
        }
    }

    pub async fn review_state(client: &mut Client, command: &str) -> Value {
        ok(client, "command.show", json!({"command": command}), None).await["review_state"].clone()
    }

    /// Starts the runtime posting to a notifier the test reads.
    pub async fn start_noticed(
        temp: &Temp,
    ) -> (overcoil_runtime::serve::Running, Arc<RecordingNotifier>) {
        let notifier = Arc::new(RecordingNotifier::default());
        let mut config = temp.config();
        config.notifier = Arc::clone(&notifier) as _;
        (start(config).await.unwrap(), notifier)
    }
}

use helpers::*;

/// The export holds exactly the shims of the commands whose files list `raycast` and that can be
/// exported: written at start byte for byte, reported current, brought in step at once by
/// `export.raycast`, which names no commands, and followed after a catalogue change, which
/// removes the shim of a command that lost the button and leaves an edited one in place.
#[tokio::test]
async fn the_export_follows_the_files_and_never_overwrites_an_edit() {
    let temp = Temp::new();
    let hello = temp.write_command("hello", &on_raycast(&fixture("hello")));
    let archive = temp.write_command("archive-logs", &on_raycast(&fixture("archive-logs")));
    temp.write_command("token-check", &on_raycast(&sensitive()));
    temp.write_command("crowded", &crowded());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let folder = folder(&temp);

    // The start wrote the two commands on Raycast that can be exported, and nothing for the one
    // whose sensitive input no shim passes, nor for the one off Raycast.
    let (hello_shim, archive_shim) = (shim_of(&hello), shim_of(&archive));
    let both = sorted(vec![
        hello_shim.file_name.clone(),
        archive_shim.file_name.clone(),
    ]);
    assert_eq!(shims(&temp), both);
    for built in [&hello_shim, &archive_shim] {
        let path = folder.join(&built.file_name);
        assert_eq!(fs::read(&path).unwrap(), built.bytes);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }
    assert_eq!(
        fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let current: Vec<(String, String)> = both
        .iter()
        .map(|name| (name.clone(), "current".to_owned()))
        .collect();
    assert_eq!(states(&mut client).await, current);

    // `export.raycast` names nothing and finds the folder in step; the same request replays.
    let exported = ok(&mut client, "export.raycast", json!({}), Some("x-1")).await;
    assert_eq!(exported["written"], json!([]));
    assert_eq!(exported["removed"], json!([]));
    assert_eq!(exported["unchanged"].as_array().unwrap().len(), 2);
    let again = client.call("export.raycast", json!({}), Some("x-1")).await;
    assert_eq!(again.deduplicated, Some(true));
    assert_eq!(Value::Object(again.result.unwrap()), exported);
    // The member the app still sends is refused when it names a command.
    let named = client
        .call(
            "export.raycast",
            json!({"commands": ["hello"]}),
            Some("x-2"),
        )
        .await
        .error
        .unwrap();
    assert_eq!(
        (named.code.as_str(), named.field.as_deref()),
        ("invalid_params", Some("/params/commands"))
    );

    // An edited shim is reported; once both files drop the button, the catalogue change removes
    // the unedited shim and leaves the edited one with its row.
    let hello_path = folder.join(&hello_shim.file_name);
    fs::write(&hello_path, b"#!/bin/sh\necho mine\n").unwrap();
    temp.write_command("hello", &fixture("hello"));
    temp.write_command("archive-logs", &fixture("archive-logs"));
    watcher.report(vec![Change::Lost]);
    until_shims(&temp, std::slice::from_ref(&hello_shim.file_name)).await;
    assert_eq!(fs::read(&hello_path).unwrap(), b"#!/bin/sh\necho mine\n");
    assert_eq!(
        states(&mut client).await,
        [(hello_shim.file_name.clone(), "user_edited".to_owned())]
    );
    let followed = ok(&mut client, "export.raycast", json!({}), Some("x-3")).await;
    assert_eq!(
        followed["conflicts"],
        json!([{"command_id": hello_shim.command_id, "path": hello_shim.file_name, "reason": "user_edited"}])
    );

    // A command that gains the button gains its shim at the next catalogue change.
    temp.write_command("archive-logs", &archive);
    watcher.report(vec![Change::Lost]);
    until_shims(&temp, &both).await;
    running.stop().await;
}

/// A managed write that adds the button exports the command as part of the write, and nothing
/// is written in the export folder before a shim needs it.
#[tokio::test]
async fn a_managed_write_that_adds_the_button_exports_the_command() {
    let temp = Temp::new();
    let hello = temp.write_command("hello", &fixture("hello"));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    assert!(shims(&temp).is_empty());
    let shown = ok(
        &mut client,
        "command.show",
        json!({"command": "hello"}),
        None,
    )
    .await;
    let updated = on_raycast(&hello);
    ok(
        &mut client,
        "proposal.update",
        json!({
            "command": "hello",
            "expected_revision": shown["full_file_revision"],
            "content": String::from_utf8(updated.clone()).unwrap(),
        }),
        Some("w-1"),
    )
    .await;
    assert_eq!(shims(&temp), [shim_of(&updated).file_name]);
    running.stop().await;
}

/// Each catalogue entry says why the export would leave it out, and `export.status` says when
/// Overcoil wrote each shim.
#[tokio::test]
async fn an_entry_says_why_it_cannot_be_exported_and_a_row_when_it_was_written() {
    let temp = Temp::new();
    temp.write_command("hello", &on_raycast(&fixture("hello")));
    temp.write_command("token-check", &on_raycast(&sensitive()));
    temp.write_command("crowded", &on_raycast(&crowded()));
    temp.write_command("broken", b"---\novercoil: 1\nname: broken\n---\n");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;

    let listing = ok(&mut client, "command.list", json!({}), None).await;
    let refusal = |name: &str| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name || item["source"]["path"] == format!("{name}.md"))
            .unwrap_or_else(|| panic!("{name} is listed"))["raycast_refusal"]
            .clone()
    };
    assert_eq!(refusal("hello"), Value::Null);
    // An input without a default that is sensitive, which no shim passes, and one past the
    // third argument are told apart from the declarations.
    assert_eq!(
        refusal("token-check"),
        json!({"reason": "sensitive", "parameters": ["token"]})
    );
    assert_eq!(
        refusal("crowded"),
        json!({"reason": "inputs", "parameters": ["d"]})
    );
    assert_eq!(
        refusal("broken"),
        json!({"reason": "unavailable", "parameters": []})
    );
    // Only the command that can be exported is; the others are left out, never refused.
    assert_eq!(
        shims(&temp),
        [shim_of(&on_raycast(&fixture("hello"))).file_name]
    );
    let exported = ok(&mut client, "export.raycast", json!({}), Some("x-1")).await;
    assert_eq!(exported["conflicts"], json!([]));
    let status = ok(
        &mut client,
        "export.status",
        json!({"target": "raycast"}),
        None,
    )
    .await;
    assert_eq!(
        status["items"][0]["generated_at"],
        overcoil_store::instant::to_time(NOW_MS)
    );
    running.stop().await;
}

/// A flow and a version 2 work command export like any command: each shim is written byte for
/// byte as the integrations module builds it from the file, the flow's showing its run since one
/// of its steps waits for the person, both are reported `current`, and neither entry has a
/// `raycast_refusal`. A service, which can't list a button, is never exported.
#[tokio::test]
async fn a_flow_and_a_version_2_work_command_export_and_a_service_does_not() {
    let valid = Manifest::load("format", "valid-2").unwrap();
    let flow = on_raycast(&fixture("review-feedback"));
    let typed = on_raycast(&valid.file("files/typed-command.md").unwrap());
    let temp = Temp::new();
    temp.write_command("review-feedback", &flow);
    temp.write_command("typed", &typed);
    temp.write_command("serve", &valid.file("files/service-command.md").unwrap());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let folder = folder(&temp);

    let listing = ok(&mut client, "command.list", json!({}), None).await;
    let refusals: Vec<(Value, Value)> = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (item["name"].clone(), item["raycast_refusal"].clone()))
        .collect();
    assert_eq!(
        refusals,
        [
            (json!("list-old-files"), Value::Null),
            (json!("review-feedback"), Value::Null),
            (
                json!("static-preview"),
                json!({"reason": "service", "parameters": []})
            ),
        ]
    );

    assert_eq!(shims(&temp).len(), 2);
    for (bytes, app) in [(flow, "--show"), (typed, "--open")] {
        let built = shim_of(&bytes);
        let written = fs::read(folder.join(&built.file_name)).unwrap();
        assert_eq!(written, built.bytes);
        let text = String::from_utf8(written).unwrap();
        assert!(text.contains(&format!(" {app}\n")), "{text}");
    }
    let states: Vec<String> = states(&mut client)
        .await
        .into_iter()
        .map(|(_, state)| state)
        .collect();
    assert_eq!(states, ["current", "current"]);
    running.stop().await;
}

/// A start follows what changed while the runtime was stopped: a command whose file is no longer
/// valid loses its shim, and a flow whose title changed gets its new shim, current.
#[tokio::test]
async fn a_start_follows_the_files_as_they_are_now() {
    let typed = on_raycast(
        &Manifest::load("format", "valid-2")
            .unwrap()
            .file("files/typed-command.md")
            .unwrap(),
    );
    let flow = on_raycast(&fixture("review-feedback"));
    let temp = Temp::new();
    temp.write_command("hello", &on_raycast(&fixture("hello")));
    temp.write_command("review-feedback", &flow);
    temp.write_command("typed", &typed);
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start(temp.config()).await.unwrap();
    assert_eq!(shims(&temp).len(), 3);
    running.stop().await;

    temp.write_command("hello", b"---\novercoil: 1\nname: hello\n---\n");
    temp.write_command("typed", b"---\novercoil: 2\nname: typed\n---\n");
    let retitled = String::from_utf8(flow)
        .unwrap()
        .replace("title: Review feedback", "title: Review new feedback")
        .into_bytes();
    temp.write_command("review-feedback", &retitled);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let renewed = shim_of(&retitled);
    assert_eq!(shims(&temp), std::slice::from_ref(&renewed.file_name));
    assert_eq!(
        fs::read(folder(&temp).join(&renewed.file_name)).unwrap(),
        renewed.bytes
    );
    assert_eq!(
        states(&mut client).await,
        [(renewed.file_name, "current".to_owned())]
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: every export of an updated install is in its file and still runs. The first
/// start over a store from before `buttons` writes `raycast` into each exported command's file,
/// changing no other byte; an approval from before the move covers the written line, so the
/// approved command keeps running and keeps its shim. A file the move can't write is named in
/// one attention item and loses its shim, and a command whose file is gone is named nowhere. The
/// move happens once.
#[tokio::test]
async fn the_exports_move_into_their_files_once_and_keep_their_approval() {
    let temp = Temp::new();
    let hello = temp.write_command("hello", &fixture("hello"));
    let archive = temp.write_command("archive-logs", &fixture("archive-logs"));
    // A command in a folder the runtime can read but not write.
    let locked = temp.root.join("locked");
    fs::create_dir(&locked).unwrap();
    let token = sensitive();
    fs::write(locked.join("token-check.md"), &token).unwrap();
    {
        let mut store = store_before_the_move(&temp);
        temp.admit(
            &mut store,
            "hello.md",
            &hello,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let hello_shim = exported_earlier(&temp, &hello);
    let archive_shim = exported_earlier(&temp, &archive);
    // The sensitive command was never exportable, so its row and the gone command's are made
    // by hand.
    row_without_a_file(&temp, "6e1d0c4b-2a3f-4d5e-8b7c-9a0f1e2d3c4b");
    row_without_a_file(&temp, "0d0e0a0d-0000-4000-8000-000000000000");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();

    let (running, notifier) = start_noticed(&temp).await;
    let mut client = local(&temp, &running).await;

    // Each written file is the managed edit of its bytes and nothing else.
    for (name, bytes) in [("hello", &hello), ("archive-logs", &archive)] {
        assert_eq!(
            fs::read(temp.root.join(format!("{name}.md"))).unwrap(),
            on_raycast(bytes),
            "{name}"
        );
    }
    let revisions = ok(
        &mut client,
        "command.revisions",
        json!({"command": "hello"}),
        None,
    )
    .await;
    let written = overcoil_format::full_file_revision(&on_raycast(&hello));
    let origin = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["full_file_revision"] == json!(written))
        .map(|item| item["origin"].clone());
    assert_eq!(origin, Some(json!("managed_write")), "{revisions}");

    // The approval from before the move covers the written line: the command is approved, runs,
    // and keeps its shim, which the edit didn't change; the unapproved one keeps needing
    // approval and keeps its shim too.
    assert_eq!(review_state(&mut client, "hello").await, "approved");
    assert_eq!(
        request(&mut client, "hello", "m-1").await,
        json!({"state": "succeeded"})
    );
    assert_eq!(review_state(&mut client, "archive-logs").await, "proposed");
    assert_eq!(shim_of(&on_raycast(&hello)).file_name, hello_shim);
    assert_eq!(
        shims(&temp),
        sorted(vec![hello_shim.clone(), archive_shim.clone()])
    );
    assert_eq!(states(&mut client).await.len(), 2);

    // The file it couldn't write keeps its bytes and is named in the attention item.
    assert_eq!(fs::read(locked.join("token-check.md")).unwrap(), token);
    notifier.posted_under("raycast-move").await;
    let notice = notifier
        .posted()
        .into_iter()
        .find(|notice| notice.item == "raycast-move")
        .unwrap();
    assert!(notice.body.contains("token-check"), "{}", notice.body);
    for name in ["hello", "archive-logs", "0d0e0a0d"] {
        assert!(!notice.body.contains(name), "{name}: {}", notice.body);
    }
    let attention = ok(&mut client, "runtime.status", json!({}), None).await["attention_items"]
        .as_u64()
        .unwrap();
    running.stop().await;

    // The approval was carried over by one signed record in the chain, for the approved command
    // only, naming its admission and the revision written.
    let moves: Vec<FileMove> = temp
        .open_store()
        .records()
        .unwrap()
        .into_iter()
        .filter_map(|record| match record.payload {
            Payload::FileMove(moved) => Some(moved),
            _ => None,
        })
        .collect();
    let admitted = overcoil_format::parse_document(&hello).document.unwrap();
    assert_eq!(
        moves,
        [FileMove {
            command_id: "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05".to_owned(),
            executable_digest: admitted.executable_digest(),
            full_file_revision: overcoil_format::full_file_revision(&on_raycast(&hello)),
            generation: 1,
            moved: Moved::Raycast,
            schedule_ids: None,
            written_executable_digest: None,
        }]
    );

    // The move happens once: a button taken away isn't written again at the next start, and
    // the item clears once the file the move couldn't write lists the button.
    temp.write_command("hello", &hello);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(locked.join("token-check.md"), on_raycast(&token)).unwrap();
    let (running, notifier) = start_noticed(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(fs::read(temp.root.join("hello.md")).unwrap(), hello);
    assert!(
        notifier
            .posted()
            .iter()
            .all(|notice| notice.item != "raycast-move"),
        "{:?}",
        notifier.posted()
    );
    let now = ok(&mut client, "runtime.status", json!({}), None).await["attention_items"]
        .as_u64()
        .unwrap();
    assert_eq!(now + 1, attention, "the item is no longer open");
    assert_eq!(shims(&temp), [archive_shim]);
    // Taking the button away kept the approval.
    assert_eq!(review_state(&mut client, "hello").await, "approved");
    running.stop().await;
}

/// The move carries over only the approval its signed record names: an admission appended
/// afterwards that records no button doesn't cover a `raycast` line added later, though the
/// move's own row says it wrote the file, since the row decides nothing.
#[tokio::test]
async fn only_an_approval_from_before_the_move_covers_the_line_it_wrote() {
    let temp = Temp::new();
    let hello = temp.write_command("hello", &fixture("hello"));
    {
        let mut store = store_before_the_move(&temp);
        temp.admit(
            &mut store,
            "hello.md",
            &hello,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    exported_earlier(&temp, &hello);
    let running = start_runtime(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(review_state(&mut client, "hello").await, "approved");
    running.stop().await;

    // The command is approved again with the button taken away: that admission records none,
    // and it was recorded after the move.
    temp.write_command("hello", &hello);
    {
        let mut store = temp.open_store();
        temp.admit(
            &mut store,
            "hello.md",
            &hello,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    temp.write_command("hello", &on_raycast(&hello));
    let running = start_runtime(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(review_state(&mut client, "hello").await, "needs_review");
    assert_eq!(
        request(&mut client, "hello", "b-1").await,
        json!({"code": "not_approved", "reason": "button_not_approved"})
    );
    running.stop().await;
}

/// While a move is pending, the export doesn't follow the files on its own: a scan leaves every
/// shim and row as it was, since no file says `raycast` yet. A store in lockdown is such a case:
/// the move can't append its record, so it waits, writing nothing. Once a start settles the move,
/// the export follows the files.
#[tokio::test]
async fn the_export_waits_for_a_pending_move_and_follows_once_it_settles() {
    let temp = Temp::new();
    let hello = temp.write_command("hello", &fixture("hello"));
    let archive = temp.write_command("archive-logs", &fixture("archive-logs"));
    {
        let mut store = store_before_the_move(&temp);
        temp.admit(
            &mut store,
            "hello.md",
            &hello,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let hello_shim = exported_earlier(&temp, &hello);
    let archive_shim = exported_earlier(&temp, &archive);
    let earlier = sorted(vec![hello_shim.clone(), archive_shim.clone()]);
    // Another command, on Raycast from the start, that the lockdown's scan finds.
    let greet = on_raycast(
        String::from_utf8(fixture("hello"))
            .unwrap()
            .replace(
                "3f9c2a71-5b6e-4d08-9a1c-7e2f4b8d6c05",
                "5d2e8b40-1c3a-4f6e-9b7d-2a4c6e8f0b13",
            )
            .replace("name: hello", "name: greet")
            .as_bytes(),
    );
    let shim_bytes = |name: &str| fs::read(folder(&temp).join(name)).unwrap();
    let before: Vec<Vec<u8>> = earlier.iter().map(|name| shim_bytes(name)).collect();
    let moves = |temp: &Temp| -> Vec<(String, String)> {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = conn
            .prepare("SELECT command_id, state FROM raycast_moves ORDER BY command_id")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };

    // The keychain head names a record the store doesn't hold, as a store restored from an
    // earlier copy leaves it, so the runtime starts in lockdown.
    let head = temp.keys.get(KeyItem::Head).unwrap();
    let seq = serde_json::from_slice::<Value>(&head).unwrap()["seq"]
        .as_u64()
        .unwrap();
    let ahead = json!({"hash": "ab".repeat(32), "policy_record": 1, "seq": seq + 1});
    temp.keys.set(KeyItem::Head, ahead.to_string().as_bytes());
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    assert!(running.integrity().lockdown().is_some());
    // No client is enrolled yet, so the app reads.
    let mut client = Client::connect(&running.approval_socket()).await;
    assert!(client.hello().await.ok);
    let rows = states(&mut client).await;

    // A scan finds a new command on Raycast; the shims, the rows and the files stay as they were.
    temp.write_command("greet", &greet);
    watcher.report(vec![Change::Lost]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let listed = ok(&mut client, "command.list", json!({}), None).await;
        if listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "greet")
        {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the scan never ran");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(shims(&temp), earlier);
    let after: Vec<Vec<u8>> = earlier.iter().map(|name| shim_bytes(name)).collect();
    assert_eq!(after, before);
    assert_eq!(states(&mut client).await, rows);
    assert_eq!(fs::read(temp.root.join("hello.md")).unwrap(), hello);
    assert_eq!(
        fs::read(temp.root.join("archive-logs.md")).unwrap(),
        archive
    );
    let pending: Vec<String> = moves(&temp).into_iter().map(|(_, state)| state).collect();
    assert_eq!(pending, ["pending", "pending"]);
    running.stop().await;

    // With the head back, the next start settles the move, and the export follows the files:
    // the moved commands keep their shims, and the new command's arrives.
    temp.keys.set(KeyItem::Head, &head);
    let watcher = FakeWatcher::new();
    let mut config = temp.config();
    config.watcher = Arc::clone(&watcher) as _;
    let running = start(config).await.unwrap();
    assert!(running.integrity().lockdown().is_none());
    let mut client = local(&temp, &running).await;
    let settled: Vec<String> = moves(&temp).into_iter().map(|(_, state)| state).collect();
    assert_eq!(settled, ["written", "written"]);
    assert_eq!(
        shims(&temp),
        sorted(vec![hello_shim, archive_shim, shim_of(&greet).file_name])
    );
    let current: Vec<String> = states(&mut client)
        .await
        .into_iter()
        .map(|(_, state)| state)
        .collect();
    assert_eq!(current, ["current", "current", "current"]);
    assert_eq!(review_state(&mut client, "hello").await, "approved");
    running.stop().await;
}

/// The start creates the export folder, empty and with mode `0700`, while no command has the
/// button, so the person can add it to Raycast before the first shim; a folder already there
/// keeps what it holds.
#[tokio::test]
async fn the_start_creates_the_export_folder_before_any_shim() {
    let temp = Temp::new();
    temp.write_command("hello", &fixture("hello"));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    assert!(!folder(&temp).exists());
    let running = start(temp.config()).await.unwrap();
    let meta = fs::symlink_metadata(folder(&temp)).unwrap();
    assert!(meta.is_dir());
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    assert!(shims(&temp).is_empty());
    running.stop().await;

    let kept = folder(&temp).join("mine.sh");
    fs::write(&kept, b"#!/bin/sh\n").unwrap();
    let running = start(temp.config()).await.unwrap();
    assert_eq!(fs::read(&kept).unwrap(), b"#!/bin/sh\n");
    running.stop().await;
}

/// A file where the export folder belongs leaves the start serving: the folder is not created
/// over it, and the file stays as it was.
#[tokio::test]
async fn a_file_in_place_of_the_export_folder_leaves_the_start_serving() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    fs::create_dir_all(temp.support.join("exports")).unwrap();
    fs::write(folder(&temp), b"not a folder").unwrap();
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    ok(
        &mut client,
        "export.status",
        json!({"target": "raycast"}),
        None,
    )
    .await;
    assert_eq!(fs::read(folder(&temp)).unwrap(), b"not a folder");
    running.stop().await;
}
