//! A person's decisions about roots and the helper's notifications on the approval endpoint
//! (`spec/policy/decisions.md`, roots and notifications): `decision.register_root` registers a
//! folder only with a presence assertion bound to the payload its challenge named, creates the
//! folder when asked and writes the shipped example with a new command ID when asked; the rules
//! refuse a bad name, a path that isn't a plain absolute one, a missing or non-folder path, a
//! folder that overlaps a root or the support folder, and a taken name, before anything is made
//! or appended; `decision.remove_root` stops reading a root and leaves its files; and
//! `decision.request_notifications` asks the notifier once and answers the state, and while the
//! request waits for the person `runtime.status` reports `asking` whatever the system reads,
//! until the answer arrives. Every folder
//! is in the test's own temporary directory; the notifier is a fake.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use overcoil_protocol::envelope::Response;
use overcoil_runtime::notifications::{
    Answer, Answered, Notice, NotificationState, Notifier, OneRequest, Permission,
};
use overcoil_runtime::serve::{Running, start};
use serde_json::{Map, Value, json};
use support::{Client, Temp, answering, appended_and_consumed, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    pub struct World {
        pub temp: Temp,
        pub running: Running,
        pub app: Client,
    }

    pub async fn world() -> World {
        let temp = Temp::new();
        let running = start_runtime(&temp).await;
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        World { temp, running, app }
    }

    impl World {
        /// A folder beside the fixtures root, inside the test's directory.
        pub fn beside(&self, name: &str) -> PathBuf {
            self.temp.root.parent().unwrap().join(name)
        }

        pub async fn challenge(&mut self, root: &Value) -> Response {
            self.app
                .call("decision.challenge", json!({"register_root": root}), None)
                .await
        }

        /// Challenges the registration of `root` and registers it with the assertion the
        /// person gives for that challenge.
        pub async fn register(&mut self, root: &Value, example: bool) -> Response {
            self.register_asking(root, example, None).await
        }

        /// Registers `root` as [`World::register`] does, with `settings_file` when it is some.
        pub async fn register_asking(
            &mut self,
            root: &Value,
            example: bool,
            settings_file: Option<bool>,
        ) -> Response {
            let issued = self.challenge(root).await;
            assert!(issued.ok, "{:?}", issued.error);
            let issued = issued.result.unwrap();
            let root_id = issued["payload"]["root_id"].clone();
            let mut params = json!({"root_id": root_id, "decision": root, "example": example,
                "presence": answering(&issued["challenge"])});
            if let Some(settings_file) = settings_file {
                params["settings_file"] = json!(settings_file);
            }
            self.app.call("decision.register_root", params, None).await
        }

        pub async fn roots(&mut self) -> Vec<Value> {
            let listed = self.app.call("root.list", json!({}), None).await;
            assert!(listed.ok, "{:?}", listed.error);
            listed.result.unwrap()["items"].as_array().unwrap().clone()
        }

        pub async fn command_names(&mut self) -> Vec<String> {
            let listed = self.app.call("command.list", json!({}), None).await;
            assert!(listed.ok, "{:?}", listed.error);
            listed.result.unwrap()["items"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| item["name"].as_str().map(str::to_owned))
                .collect()
        }
    }

    pub fn code(response: &Response) -> (&str, Option<&str>, &Map<String, Value>) {
        let error = response
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("an error response: {:?}", response.result));
        (error.code.as_str(), error.field.as_deref(), &error.details)
    }

    pub fn root(name: &str, path: &Path, create: bool) -> Value {
        json!({"name": name, "path": path, "create": create})
    }

    /// A notifier whose settings nobody has answered, and which counts the requests.
    #[derive(Default)]
    pub struct Asking(pub AtomicUsize);

    impl Notifier for Asking {
        fn post(&self, _notice: &Notice) {}

        fn state(&self) -> Option<NotificationState> {
            Some(NotificationState::NotAsked)
        }

        fn request(&self) -> Option<NotificationState> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Some(NotificationState::NotAsked)
        }
    }

    /// The system's settings as the test sets them, with each request held until the person
    /// answers it.
    pub struct Prompt {
        pub read: Mutex<NotificationState>,
        pub waiting: Mutex<Vec<Answered>>,
        pub asked: AtomicUsize,
    }

    impl Prompt {
        pub fn reading(state: NotificationState) -> Arc<Self> {
            Arc::new(Self {
                read: Mutex::new(state),
                waiting: Mutex::new(Vec::new()),
                asked: AtomicUsize::new(0),
            })
        }

        /// The person answers, and the settings read `state` from then on.
        pub fn answer(&self, state: NotificationState) {
            *self.read.lock().unwrap() = state;
            self.answered(Answer::Given);
        }

        /// The system answers with an error and no prompt, which leaves the settings as they were.
        pub fn refuse(&self) {
            self.answered(Answer::Error);
        }

        fn answered(&self, answer: Answer) {
            let waiting: Vec<_> = self.waiting.lock().unwrap().drain(..).collect();
            for answered in waiting {
                answered(answer);
            }
        }
    }

    pub struct PromptSettings(pub Arc<Prompt>);

    impl Permission for PromptSettings {
        fn read(&self) -> Option<NotificationState> {
            Some(*self.0.read.lock().unwrap())
        }

        fn ask(&self, answered: Answered) -> bool {
            self.0.asked.fetch_add(1, Ordering::SeqCst);
            self.0.waiting.lock().unwrap().push(answered);
            true
        }
    }

    /// A notifier whose permission goes through the runtime's one request, as the helper's does.
    pub struct Prompting(pub OneRequest<PromptSettings>);

    impl Notifier for Prompting {
        fn post(&self, _notice: &Notice) {}

        fn state(&self) -> Option<NotificationState> {
            self.0.state()
        }

        fn request(&self) -> Option<NotificationState> {
            self.0.request()
        }
    }

    pub async fn notifications_of(client: &mut Client) -> Value {
        let status = client.call("runtime.status", json!({}), None).await;
        assert!(status.ok, "{:?}", status.error);
        status.result.unwrap()["notifications"].clone()
    }
}

use helpers::*;

#[tokio::test]
async fn a_created_root_with_the_example_is_registered_with_presence_and_served() {
    let mut world = world().await;
    let (records, consumed) = appended_and_consumed(&world.temp);
    let folder = world.beside("Overcoil Commands");
    let registered = world.register(&root("commands", &folder, true), true).await;
    assert!(registered.ok, "{:?}", registered.error);
    let registered = Value::Object(registered.result.unwrap());
    assert_eq!(registered["created"], true);
    assert_eq!(registered["example"], "print-message.md");
    assert_eq!(registered["root"]["name"], "commands");
    assert_eq!(
        registered["root"]["path"],
        fs::canonicalize(&folder).unwrap().to_str().unwrap()
    );
    assert_eq!(registered["root"]["state"], "available");
    assert_eq!(registered["root"]["writable"], false);
    assert_eq!(
        appended_and_consumed(&world.temp),
        (records + 1, consumed + 1),
        "one record, one challenge spent"
    );

    // The example is the shipped one with a new command ID, and it arrives as a proposal.
    let written = fs::read_to_string(folder.join("print-message.md")).unwrap();
    assert!(!written.contains("8730cfc7-f70a-4e48-b37f-bff7d321c5e0"));
    assert_eq!(
        written,
        overcoil_runtime::roots::example_bytes(
            written
                .lines()
                .find_map(|line| line.strip_prefix("id: \""))
                .and_then(|rest| rest.strip_suffix('"'))
                .unwrap()
        )
    );
    let names: Vec<Value> = world
        .roots()
        .await
        .iter()
        .map(|root| root["name"].clone())
        .collect();
    assert_eq!(names, [json!("commands"), json!("fixtures")]);
    assert!(
        world
            .command_names()
            .await
            .contains(&"print-message".to_owned())
    );
    let listed = world
        .app
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    let example = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "print-message")
        .unwrap()
        .clone();
    assert_eq!(example["catalogue_state"], "valid");
    assert_eq!(
        example["review_state"], "proposed",
        "a new command starts unapproved"
    );
    assert_eq!(example["source"]["root"], "commands");

    // A registration's ID is drawn once: the same decision again is refused.
    let again = world
        .app
        .call(
            "decision.register_root",
            json!({"root_id": registered["root"]["root_id"],
                "decision": root("other", &world.beside("Other"), true),
                "example": false, "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&again).0, "invalid_params");
    world.running.stop().await;
}

/// Setup's registration writes the settings file with its defaults when none exists, and the
/// runtime reads it at once; a registration that doesn't ask writes none, and one that asks
/// never replaces a file (`spec/policy/decisions.md`, `decision.register_root`). Either way the
/// registered folder's entry is written back after the file's own lines
/// (`spec/storage/settings-file.md`, writes).
#[tokio::test]
async fn setup_writes_the_settings_file_once_and_never_over_one() {
    let mut world = world().await;
    let settings = world.temp.settings.clone();
    // Without the member, and with it false, nothing is written.
    let plain = world
        .register(&root("plain", &world.beside("Plain"), true), false)
        .await;
    assert_eq!(plain.result.unwrap()["settings_file"], Value::Null);
    let declined = world
        .register_asking(
            &root("declined", &world.beside("Declined"), true),
            false,
            Some(false),
        )
        .await;
    assert_eq!(declined.result.unwrap()["settings_file"], Value::Null);
    assert!(!settings.exists());

    // Asked, the file is setup's, with no agent named yet, and it is read at once.
    let asked = world
        .register_asking(
            &root("commands", &world.beside("Commands"), true),
            true,
            Some(true),
        )
        .await;
    assert!(asked.ok, "{:?}", asked.error);
    assert_eq!(
        asked.result.unwrap()["settings_file"],
        settings.to_str().unwrap()
    );
    let written = fs::read_to_string(&settings).unwrap();
    let template = overcoil_runtime::settings_file::template(None);
    assert!(written.starts_with(&template), "{written}");
    let entry = &written[template.len()..];
    assert!(entry.starts_with("\nfolders:\n  commands:\n"), "{entry}");
    assert!(entry.ends_with("\n    registered: true\n"), "{entry}");
    let status = world
        .app
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(status["settings"]["problems"], json!([]));
    assert_eq!(status["runs"]["running_limit"], 4);

    // A file that is there already, the person's own, is never replaced.
    fs::write(&settings, b"runs:\n  at_the_same_time: 2\n").unwrap();
    let again = world
        .register_asking(
            &root("more", &world.beside("More"), true),
            false,
            Some(true),
        )
        .await;
    assert!(again.ok, "{:?}", again.error);
    assert_eq!(again.result.unwrap()["settings_file"], Value::Null);
    let kept = fs::read_to_string(&settings).unwrap();
    assert!(
        kept.starts_with("runs:\n  at_the_same_time: 2\n\nfolders:\n  more:\n"),
        "{kept}"
    );
    assert!(!kept.contains("commands:"), "{kept}");
    world.running.stop().await;
}

#[tokio::test]
async fn an_existing_folder_is_registered_as_it_is_and_its_files_are_kept() {
    let mut world = world().await;
    let folder = world.beside("Mine");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("print-message.md"), "the person's own file").unwrap();
    let registered = world.register(&root("mine", &folder, true), true).await;
    assert!(registered.ok, "{:?}", registered.error);
    let registered = registered.result.unwrap();
    assert_eq!(registered["created"], false);
    assert_eq!(
        registered["example"],
        Value::Null,
        "an existing file is never replaced"
    );
    assert_eq!(
        fs::read_to_string(folder.join("print-message.md")).unwrap(),
        "the person's own file"
    );
    world.running.stop().await;
}

#[tokio::test]
async fn nothing_is_made_or_appended_without_the_assertion_the_challenge_bound() {
    let mut world = world().await;
    let base = appended_and_consumed(&world.temp);
    let folder = world.beside("Unasked");
    let decision = root("unasked", &folder, true);
    let issued = world.challenge(&decision).await.result.unwrap();
    let root_id = issued["payload"]["root_id"].clone();

    let bare = world
        .app
        .call(
            "decision.register_root",
            json!({"root_id": root_id, "decision": decision, "example": true, "presence": null}),
            None,
        )
        .await;
    assert_eq!(code(&bare).0, "presence_required");
    // Another root ID, or another folder, is another payload than the challenge bound.
    let other_id = world.challenge(&decision).await.result.unwrap()["payload"]["root_id"].clone();
    for (id, body) in [
        (other_id, decision.clone()),
        (
            root_id.clone(),
            root("unasked", &world.beside("Elsewhere"), true),
        ),
    ] {
        let refused = world
            .app
            .call(
                "decision.register_root",
                json!({"root_id": id, "decision": body, "example": false,
                    "presence": answering(&issued["challenge"])}),
                None,
            )
            .await;
        assert_eq!(code(&refused).0, "presence_required", "{refused:?}");
    }
    assert!(!folder.exists());
    assert!(!world.beside("Elsewhere").exists());
    assert_eq!(appended_and_consumed(&world.temp), base);
    world.running.stop().await;
}

#[tokio::test]
async fn the_rules_refuse_before_a_challenge_is_drawn() {
    let mut world = world().await;
    let file = world.beside("a-file");
    fs::write(&file, "x").unwrap();
    let inside = world.temp.root.join("sub");
    let support = world.temp.support.join("roots");
    let cases: Vec<(Value, &str, &str, Option<&str>)> = vec![
        (
            root("a/b", &world.beside("Slash"), true),
            "invalid_params",
            "/params/register_root/name",
            None,
        ),
        (
            json!({"name": "rel", "path": "relative/folder", "create": true}),
            "invalid_params",
            "/params/register_root/path",
            None,
        ),
        (
            json!({"name": "dots", "path": format!("{}/../x", world.temp.root.display()), "create": true}),
            "invalid_params",
            "/params/register_root/path",
            None,
        ),
        (
            root("missing", &world.beside("Missing"), false),
            "invalid_params",
            "/params/register_root/path",
            Some("folder_missing"),
        ),
        (
            root("deep", &world.beside("No/Such/Parent"), true),
            "invalid_params",
            "/params/register_root/path",
            Some("folder_missing"),
        ),
        (
            root("file", &file, false),
            "invalid_params",
            "/params/register_root/path",
            Some("not_a_folder"),
        ),
        (
            root("inside", &inside, true),
            "invalid_params",
            "/params/register_root/path",
            Some("root_overlaps"),
        ),
        (
            root("holds", world.temp.root.parent().unwrap(), false),
            "invalid_params",
            "/params/register_root/path",
            Some("root_overlaps"),
        ),
        (
            root("support", &support, true),
            "invalid_params",
            "/params/register_root/path",
            Some("root_overlaps"),
        ),
        (
            root("fixtures", &world.beside("Taken"), true),
            "already_exists",
            "/params/register_root/name",
            None,
        ),
    ];
    let base = appended_and_consumed(&world.temp);
    for (decision, expected, field, reason) in cases {
        let refused = world.challenge(&decision).await;
        let (got, got_field, details) = code(&refused);
        assert_eq!((got, got_field), (expected, Some(field)), "{decision}");
        assert_eq!(
            details.get("reason").and_then(Value::as_str),
            reason,
            "{decision}"
        );
    }
    assert!(!inside.exists() && !world.beside("Taken").exists());
    assert_eq!(appended_and_consumed(&world.temp), base);
    world.running.stop().await;
}

#[tokio::test]
async fn a_removed_root_is_no_longer_read_and_its_files_stay() {
    let mut world = world().await;
    let fixtures = world.roots().await[0]["root_id"].clone();
    fs::write(world.temp.root.join("kept.md"), "not a command").unwrap();
    let removed = world
        .app
        .call("decision.remove_root", json!({"root_id": fixtures}), None)
        .await;
    assert!(removed.ok, "{:?}", removed.error);
    assert_eq!(removed.result.unwrap()["root_id"], fixtures);
    assert!(world.roots().await.is_empty());
    assert!(world.command_names().await.is_empty());
    assert!(world.temp.root.join("kept.md").is_file());

    let again = world
        .app
        .call("decision.remove_root", json!({"root_id": fixtures}), None)
        .await;
    assert_eq!(code(&again).0, "not_found");
    assert_eq!(code(&again).2["resource"], "root");

    // Its folder can be registered again, under a new ID.
    let path = world.temp.root.clone();
    let registered = world.register(&root("again", &path, false), false).await;
    assert!(registered.ok, "{:?}", registered.error);
    assert_ne!(registered.result.unwrap()["root"]["root_id"], fixtures);
    world.running.stop().await;
}

#[tokio::test]
async fn the_protocol_endpoint_serves_none_of_these_decisions() {
    let world = world().await;
    let mut local = Client::connect(&world.running.protocol_socket()).await;
    assert!(local.authenticate(&world.temp.credential()).await.ok);
    for (op, params) in [
        (
            "decision.register_root",
            json!({"root_id": "root_01j8x3n1b3c5d7e9f1g3h5j7k0", "decision": root("x", &world.beside("X"), true), "example": false, "presence": null}),
        ),
        (
            "decision.remove_root",
            json!({"root_id": world.temp.root_id}),
        ),
        ("decision.request_notifications", json!({})),
    ] {
        let refused = local.call(op, params, None).await;
        assert_eq!(code(&refused).0, "approval_channel_required", "{op}");
    }
    world.running.stop().await;
}

#[tokio::test]
async fn the_notification_request_asks_the_notifier_and_answers_its_state() {
    // The recording notifier of every other test answers `unavailable`, as a runtime outside
    // the helper's bundle does.
    let mut world = world().await;
    let answered = world
        .app
        .call("decision.request_notifications", json!({}), None)
        .await;
    assert_eq!(answered.result.unwrap()["notifications"], "unavailable");
    world.running.stop().await;

    let temp = Temp::new();
    let asking = Arc::new(Asking::default());
    let mut config = temp.config();
    config.notifier = asking.clone();
    let running = start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let answered = app
        .call("decision.request_notifications", json!({}), None)
        .await;
    assert_eq!(answered.result.unwrap()["notifications"], "not_asked");
    assert_eq!(asking.0.load(Ordering::SeqCst), 1);
    let malformed = app
        .call(
            "decision.request_notifications",
            json!({"again": true}),
            None,
        )
        .await;
    assert_eq!(code(&malformed).0, "invalid_params");
    assert_eq!(asking.0.load(Ordering::SeqCst), 1);
    running.stop().await;
}

#[tokio::test]
async fn the_status_waits_for_the_persons_answer_to_the_notification_request() {
    let temp = Temp::new();
    let prompt = Prompt::reading(NotificationState::NotAsked);
    let mut config = temp.config();
    config.notifier = Arc::new(Prompting(OneRequest::new(PromptSettings(prompt.clone()))));
    let running = start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let answered = app
        .call("decision.request_notifications", json!({}), None)
        .await;
    assert_eq!(answered.result.unwrap()["notifications"], "asking");
    assert_eq!(prompt.asked.load(Ordering::SeqCst), 1);
    // What the request read is the last read, which a status that reads nothing reports.
    let last = app
        .call(
            "runtime.status",
            json!({"notifications": "last_read"}),
            None,
        )
        .await;
    assert_eq!(last.result.unwrap()["notifications"], "asking");
    assert_eq!(notifications_of(&mut app).await, "asking");
    let status = app.call("runtime.status", json!({}), None).await;
    assert_eq!(
        status.result.unwrap()["attention_items"],
        1,
        "a helper that posts nothing yet is one attention item"
    );

    // While the prompt is on the screen the system reads the settings off; nobody has answered.
    *prompt.read.lock().unwrap() = NotificationState::Off;
    assert_eq!(notifications_of(&mut app).await, "asking");
    let again = app
        .call("decision.request_notifications", json!({}), None)
        .await;
    assert_eq!(again.result.unwrap()["notifications"], "asking");
    assert_eq!(prompt.asked.load(Ordering::SeqCst), 1, "one request");

    // The person's answer shows in the next status.
    prompt.answer(NotificationState::Authorized);
    assert_eq!(notifications_of(&mut app).await, "authorized");
    running.stop().await;

    // A person who turns them off is told so once the answer arrives, and is never asked again.
    let temp = Temp::new();
    let prompt = Prompt::reading(NotificationState::NotAsked);
    let mut config = temp.config();
    config.notifier = Arc::new(Prompting(OneRequest::new(PromptSettings(prompt.clone()))));
    let running = start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    app.call("decision.request_notifications", json!({}), None)
        .await;
    prompt.answer(NotificationState::Off);
    assert_eq!(notifications_of(&mut app).await, "off");
    let again = app
        .call("decision.request_notifications", json!({}), None)
        .await;
    assert_eq!(again.result.unwrap()["notifications"], "off");
    assert_eq!(prompt.asked.load(Ordering::SeqCst), 1);
    running.stop().await;
}

/// A request the system answers with an error and no prompt is `refused` in the status and counts
/// as one item, and `decision.request_notifications` sends another, which clears it once answered.
#[tokio::test]
async fn a_request_the_system_refuses_shows_and_can_be_sent_again() {
    let temp = Temp::new();
    let prompt = Prompt::reading(NotificationState::NotAsked);
    let mut config = temp.config();
    config.notifier = Arc::new(Prompting(OneRequest::new(PromptSettings(prompt.clone()))));
    let running = start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    for requests in 1..=2 {
        let answered = app
            .call("decision.request_notifications", json!({}), None)
            .await;
        assert_eq!(answered.result.unwrap()["notifications"], "asking");
        assert_eq!(prompt.asked.load(Ordering::SeqCst), requests);
        prompt.refuse();
        assert_eq!(notifications_of(&mut app).await, "refused");
        let last = app
            .call(
                "runtime.status",
                json!({"notifications": "last_read"}),
                None,
            )
            .await
            .result
            .unwrap();
        assert_eq!(last["notifications"], "refused");
        assert_eq!(last["attention_items"], 1);
    }
    app.call("decision.request_notifications", json!({}), None)
        .await;
    prompt.answer(NotificationState::Authorized);
    assert_eq!(notifications_of(&mut app).await, "authorized");
    running.stop().await;
}
