//! Flagged findings and the attention count over the real sockets
//! (`spec/results/result-file.md`, Flagged findings; `spec/design/core-screens.md`,
//! Notifications; `spec/protocol/operations.md`, `runtime.status` and `events.watch`), with a
//! fake notifier behind the platform interface. Any run whose result flags findings notifies its
//! command's findings item once, a later valid result that flags none clears it, and
//! `command.list` says whether the last run flagged them. `runtime.status` counts the waiting
//! runs, the open items and a notifications-off item, and the `attention` topic reports each
//! change of that count. The finish notification posts as the settings file's
//! `notifications.when_a_run_finishes` says, at every end its findings notice doesn't cover, with
//! no attention item, but never for a run that never started or a verification's run. No
//! notification is posted and no permission is asked.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::time::Duration;

use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_runtime::base64;
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::{PrincipalRow, RunChange};
use serde_json::{Map, Value, json};
use support::{Client, FakeNotifier, GatedClock, GatedNotifier, NOW_MS, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FINDER: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7a01";
    pub const HELD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7a02";
    pub const OBSERVER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7mc";
    pub const OBSERVER_KEY: [u8; 32] = [12; 32];

    /// Writes a result whose findings are the `flag` input's JSON.
    const SCRIPT: &str =
        r#"printf '{"overcoil_result":1,"status":"complete","findings":%s}' "$1" > "$OC_RESULT""#;

    fn command(id: &str, name: &str) -> Vec<u8> {
        let argv =
            serde_json::to_string(&json!(["/bin/sh", "-c", SCRIPT, "sh", {"param": "flag"}]))
                .unwrap();
        format!(
            "---\novercoil: 1\nid: \"{id}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 10\nparams:\n  - name: flag\n    type: text\n---\n\n# {name}\n\n\
             Reports findings.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// `finder` runs without a confirmation and `held` waits for one; an `mcp` observer sees
    /// only its own runs.
    pub fn world() -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (id, name, policy, scope) in [
            (FINDER, "finder", Policy::AllowScoped, Some(Scope::AnyValid)),
            (HELD, "held", Policy::Confirm, None),
        ] {
            let bytes = temp.write_command(name, &command(id, name));
            temp.admit(&mut store, &format!("{name}.md"), &bytes, policy, scope);
        }
        store
            .ensure_principal(&PrincipalRow {
                principal_id: OBSERVER.to_owned(),
                name: "observer".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Observer".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: OBSERVER_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![Capability::CatalogueRead, Capability::RunsObserveOwn],
                    client_kind: ClientKind::Mcp,
                    enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mc".to_owned(),
                    name: "observer".to_owned(),
                    principal_id: OBSERVER.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
        temp
    }

    pub fn observer_credential() -> Credential {
        Credential {
            overcoil_credential: 1,
            principal_id: OBSERVER.to_owned(),
            name: "observer".to_owned(),
            key: base64::encode_url(&OBSERVER_KEY),
            enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mc".to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        }
    }

    pub async fn serve(temp: &Temp, notifier: &Arc<FakeNotifier>) -> Running {
        let mut config = temp.config();
        config.notifier = notifier.clone();
        start(config).await.unwrap()
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        ok(client.authenticate(&temp.credential()).await);
        client
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// Requests a run of `command` with the `flag` input and returns its ID and state.
    pub async fn request(
        client: &mut Client,
        command: &str,
        flag: &str,
        id: &str,
    ) -> (String, String) {
        let requested = ok(client
            .call(
                "run.request",
                json!({"command": command, "inputs": {"flag": flag}, "expected_schema_digest": null}),
                Some(id),
            )
            .await);
        (
            requested["run_id"].as_str().unwrap().to_owned(),
            requested["state"].as_str().unwrap().to_owned(),
        )
    }

    /// Runs `finder` with `flag` and waits for it to end.
    pub async fn find(client: &mut Client, flag: &str, id: &str) {
        let (run_id, _) = request(client, "finder", flag, id).await;
        let run = client.wait_for_run(&run_id).await;
        assert_eq!(run["state"], "succeeded");
    }

    /// Whether `command.list` says the last run of `name` flagged findings.
    pub async fn last_run_findings(client: &mut Client, name: &str) -> Value {
        let listed = ok(client.call("command.list", json!({}), None).await);
        let entry = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap()
            .clone();
        entry["last_run"]["findings"].clone()
    }

    pub async fn app_client(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    /// Saves `when_a_run_finishes` in the settings file and waits until the runtime holds it.
    pub async fn finishing(temp: &Temp, client: &mut Client, when: &str) {
        temp.saved_settings(
            client,
            &format!("notifications:\n  when_a_run_finishes: {when}\n"),
            |status| status["settings"]["notifications"]["when_a_run_finishes"] == when,
        )
        .await;
    }

    /// What `command.show` reports of the finish setting.
    pub async fn shown_setting(client: &mut Client, name: &str) -> Value {
        let shown = ok(client
            .call("command.show", json!({"command": name}), None)
            .await);
        shown["notify_when_finished"].clone()
    }

    /// Wait for a read after the actual save baseline, including the startup read.
    pub async fn save(temp: &Temp, client: &mut Client, text: String) {
        let previous = ok(client.call("runtime.status", json!({}), None).await);
        let after = previous["settings"]["read"]["number"].as_u64().unwrap();
        temp.saved_settings(client, &text, |status| {
            status["settings"]["read"]["number"].as_u64() > Some(after)
                && status["settings"]["problems"] == json!([])
        })
        .await;
    }

    pub async fn attention_items(client: &mut Client) -> u64 {
        let status = ok(client.call("runtime.status", json!({}), None).await);
        status["attention_items"].as_u64().unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn findings_are_notified_once_until_a_result_without_them_clears_them() {
    let temp = world();
    // No finish notification, so the notices are the findings' alone.
    temp.write_settings("notifications:\n  when_a_run_finishes: none\n");
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    let item = format!("findings.{FINDER}");

    // Nothing flagged: nothing posted, nothing open.
    find(&mut client, "null", "f-1").await;
    find(&mut client, "[]", "f-2").await;
    find(&mut client, "{}", "f-3").await;
    assert!(notifier.items().is_empty(), "{:?}", notifier.items());
    assert_eq!(last_run_findings(&mut client, "finder").await, false);
    assert_eq!(attention_items(&mut client).await, 0);

    // Flagged twice: one notice, naming the command and none of what the findings say. A run
    // shows its end only once its notices are posted, so each check sees its own run's.
    find(&mut client, r#"["stale entry"]"#, "f-4").await;
    assert_eq!(notifier.items(), std::slice::from_ref(&item));
    find(&mut client, r#"{"count":2}"#, "f-5").await;
    assert_eq!(
        notifier.items(),
        std::slice::from_ref(&item),
        "the second flag posts nothing while the item is open"
    );
    let notice = notifier.posted.lock().unwrap()[0].clone();
    assert_eq!(notice.title, "finder has findings");
    assert!(!notice.body.contains("stale entry"), "{}", notice.body);
    assert_eq!(last_run_findings(&mut client, "finder").await, true);
    assert_eq!(attention_items(&mut client).await, 1);

    // A valid result that flags none clears the item; the next flag posts again.
    find(&mut client, "[]", "f-6").await;
    assert_eq!(last_run_findings(&mut client, "finder").await, false);
    assert_eq!(attention_items(&mut client).await, 0);
    find(&mut client, "0", "f-7").await;
    assert_eq!(notifier.items(), [item.clone(), item.clone()]);

    // An invalid result neither flags nor clears.
    find(&mut client, "oops", "f-8").await;
    assert_eq!(last_run_findings(&mut client, "finder").await, false);
    assert_eq!(attention_items(&mut client).await, 1);
    assert_eq!(notifier.items().len(), 2);
    running.stop().await;
}

/// Which finished runs post is the settings file's: by default only those that didn't end well,
/// with `all` every one, with `none` none, each as the command and its row and task words, and
/// for a run that ended well the routine's summary, replacing the last one, never an attention item; an end that posts the findings notice posts
/// nothing more. A `finish_notification` record an earlier release appended changes nothing, and
/// no endpoint takes that decision now.
#[tokio::test]
async fn a_finish_notification_posts_as_the_settings_file_says() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app = app_client(&running).await;
    let item = format!("finished.{FINDER}");
    let said = |notifier: &FakeNotifier| {
        notifier
            .posted
            .lock()
            .unwrap()
            .iter()
            .map(|notice| {
                (
                    notice.item.clone(),
                    notice.title.clone(),
                    notice.body.clone(),
                )
            })
            .collect::<Vec<_>>()
    };

    // Failures by default: a quiet success posts nothing, an unreadable report posts.
    assert_eq!(shown_setting(&mut client, "finder").await, false);
    find(&mut client, "null", "n-1").await;
    assert!(notifier.items().is_empty(), "{:?}", notifier.items());
    find(&mut client, "oops", "n-2").await;
    assert_eq!(
        said(&notifier),
        [(
            item.clone(),
            "finder".to_owned(),
            "Finished \u{b7} report unreadable".to_owned()
        )]
    );
    assert_eq!(attention_items(&mut client).await, 0, "no attention item");

    // With `all`, a success says so too.
    finishing(&temp, &mut client, "all").await;
    find(&mut client, "null", "n-3").await;
    assert_eq!(
        said(&notifier).last().unwrap(),
        &(
            item.clone(),
            "finder".to_owned(),
            "Finished \u{b7} reports done".to_owned()
        )
    );

    // A run that ended well carries the routine's summary on a line of its own.
    find(
        &mut client,
        r#"null,"summary":"Saved 12 new messages.""#,
        "n-3s",
    )
    .await;
    assert_eq!(
        said(&notifier).last().unwrap(),
        &(
            item.clone(),
            "finder".to_owned(),
            "Finished \u{b7} reports done\nSaved 12 new messages.".to_owned()
        )
    );

    // Findings say more: their notice alone.
    find(&mut client, r#"["stale entry"]"#, "n-4").await;
    assert_eq!(
        notifier.items(),
        [
            item.clone(),
            item.clone(),
            item.clone(),
            format!("findings.{FINDER}")
        ]
    );

    // With `none`, nothing more, an unreadable report included.
    finishing(&temp, &mut client, "none").await;
    find(&mut client, "oops", "n-5").await;
    assert_eq!(notifier.items().len(), 4);

    // The per-command decision is no operation on either endpoint.
    for endpoint in [&mut app, &mut client] {
        let refused = endpoint
            .call(
                "decision.finish_notification",
                json!({"command_id": FINDER, "notify": true}),
                None,
            )
            .await;
        assert!(!refused.ok);
        assert_eq!(refused.error.unwrap().code, "unknown_operation");
    }
    running.stop().await;
}

/// A command's, folder's or client's entry in the settings file decides its runs' finish
/// notification over the top level's, the command's first (`spec/storage/settings-file.md`,
/// precedence).
#[tokio::test]
async fn a_commands_folders_and_clients_entry_decide_its_finish_notification() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    let finished = format!("finished.{FINDER}");
    let posted = |notifier: &FakeNotifier| {
        notifier
            .items()
            .iter()
            .filter(|item| **item == finished)
            .count()
    };

    // The command's entry asks for every run while the top level asks for none.
    save(
        &temp,
        &mut client,
        format!(
            "notifications:\n  when_a_run_finishes: none\n\ncommands:\n  \"{FINDER}\":\n    \
             notifications:\n      when_a_run_finishes: all\n"
        ),
    )
    .await;
    find(&mut client, "null", "s-1").await;
    assert_eq!(posted(&notifier), 1, "the command's entry");

    // The folder's entry silences what the top level asks for.
    save(
        &temp,
        &mut client,
        "notifications:\n  when_a_run_finishes: all\n\nfolders:\n  fixtures:\n    \
         notifications:\n      when_a_run_finishes: none\n"
            .to_owned(),
    )
    .await;
    find(&mut client, "null", "s-2").await;
    assert_eq!(posted(&notifier), 1, "the folder's entry");

    // The entry of the client that requested the run.
    save(
        &temp,
        &mut client,
        "notifications:\n  when_a_run_finishes: none\n\nclients:\n  local:\n    \
         notifications:\n      when_a_run_finishes: all\n"
            .to_owned(),
    )
    .await;
    find(&mut client, "null", "s-3").await;
    assert_eq!(posted(&notifier), 2, "the client's entry");

    // The command's entry comes before the folder's.
    save(
        &temp,
        &mut client,
        format!(
            "folders:\n  fixtures:\n    notifications:\n      when_a_run_finishes: all\n\n\
             commands:\n  \"{FINDER}\":\n    notifications:\n      when_a_run_finishes: none\n"
        ),
    )
    .await;
    find(&mut client, "null", "s-4").await;
    assert_eq!(posted(&notifier), 2, "the command's entry first");
    running.stop().await;
}

/// A replacement enrollment under the same name cannot supply a run's
/// client context. Historical notification records have no effect on posting.
#[tokio::test]
async fn notifications_follow_the_requesting_principal_and_never_an_old_switch() {
    use overcoil_runtime::settings_file::RunScope;
    let temp = world();
    temp.open_store()
        .append(
            Payload::FinishNotification(overcoil_store::policy::FinishNotification {
                command_id: FINDER.to_owned(),
                notify: true,
            }),
            NOW_MS,
        )
        .unwrap();
    temp.write_settings("notifications:\n  when_a_run_finishes: none\nclients:\n  observer:\n    notifications:\n      when_a_run_finishes: all\n");
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    let (id, _) = request(&mut client, "finder", "null", "prior").await;
    assert_eq!(client.wait_for_run(&id).await["state"], "succeeded");
    assert!(notifier.items().is_empty());
    running.stop().await;

    let store = temp.open_store();
    let run = store.run(&id).unwrap().unwrap();
    let mut records = store.records().unwrap();
    assert_eq!(
        RunScope::of(&run, &[], &records).client.as_deref(),
        Some("local")
    );
    // Model a different chain with no enrollment for this principal.
    for record in &mut records {
        if let Payload::ClientEnrollment(enrollment) = &mut record.payload
            && enrollment.name == "local"
        {
            enrollment.principal_id = OBSERVER.to_owned();
        }
    }
    assert_eq!(RunScope::of(&run, &[], &records).client, None);
}

/// A notice about one run, posted under its command's item so each replaces the last, opens that
/// run when clicked, never whichever run of the command ended last: a finish notification and a
/// findings notice each name their own run as what they open (`spec/design/core-screens.md`,
/// Notifications).
#[tokio::test]
async fn a_notice_about_one_run_opens_that_run() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    finishing(&temp, &mut client, "all").await;
    let mut ended = Vec::new();
    for (flag, id) in [("null", "o-1"), ("null", "o-2"), (r#"["stale"]"#, "o-3")] {
        let (run_id, _) = request(&mut client, "finder", flag, id).await;
        assert_eq!(client.wait_for_run(&run_id).await["state"], "succeeded");
        ended.push(run_id);
    }
    let opened: Vec<(String, String)> = notifier
        .posted
        .lock()
        .unwrap()
        .iter()
        .map(|notice| (notice.item.clone(), notice.opens.clone()))
        .collect();
    assert_eq!(
        opened,
        [
            (format!("finished.{FINDER}"), ended[0].clone()),
            (format!("finished.{FINDER}"), ended[1].clone()),
            (format!("findings.{FINDER}"), ended[2].clone()),
        ]
    );
    running.stop().await;
}

/// The terminal state a change gives `run_id`, if it ends that run.
#[cfg(test)]
fn ends(change: &RunChange, run_id: &str) -> Option<String> {
    match change {
        RunChange::State {
            run_id: changed,
            state,
            ..
        } if changed == run_id
            && [
                "succeeded",
                "failed",
                "cancelled",
                "timed_out",
                "interrupted_unknown",
                "rejected",
            ]
            .contains(&state.as_str()) =>
        {
            Some(state.clone())
        }
        _ => None,
    }
}

/// A run shows its end only once what its end does is done. The runtime sends a run's changes
/// to watches as the hold on the store that committed them ends, and `run.status` reads the
/// store. So while the run's findings notice is being posted, its directory, which kept no
/// artifact, is already removed and nothing has said the run ended; the retention job after the
/// finish reads the clock after that post and still before anything has said so; and once the
/// change that ends it is sent, the notice is posted and the job has taken the payloads of the
/// run before it, under a count of one. The held post and the held clock read block the thread
/// that holds the store, so the test runs on more than one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_shows_its_end_once_its_notices_are_posted_and_the_job_after_it_ran() {
    let temp = world();
    temp.decide_retention(overcoil_store::policy::RetentionSettings {
        run_max_count: Some(1),
        ..support::retention(None)
    });
    let (notifier, mut posting, release_post) = GatedNotifier::new();
    let (clock, mut reading, release_read) = GatedClock::new();
    let mut config = temp.config();
    config.notifier = notifier.clone();
    config.clock = clock;
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let bound = Duration::from_secs(30);

    // A quiet run posts nothing, so the first post held is the flagged run's.
    let (earlier, _) = request(&mut client, "finder", "null", "g-1").await;
    assert_eq!(client.wait_for_run(&earlier).await["state"], "succeeded");
    let mut changes = running.run_changes();
    let (flagged, _) = request(&mut client, "finder", r#"["stale entry"]"#, "g-2").await;
    let not_ended = |changes: &mut tokio::sync::broadcast::Receiver<RunChange>, now: &str| {
        while let Ok(change) = changes.try_recv() {
            assert_eq!(ends(&change, &flagged), None, "ended {now}");
        }
    };

    // Its notice is being posted: its directory is trimmed and nothing has said the run ended.
    let item = tokio::time::timeout(bound, posting.recv())
        .await
        .expect("the findings notice is posted within the bound")
        .unwrap();
    assert_eq!(item, format!("findings.{FINDER}"));
    let run_dir = temp.support.join("runs").join(&flagged);
    assert!(
        std::fs::symlink_metadata(&run_dir).is_err(),
        "the run directory is still there while the notice is posted"
    );
    not_ended(&mut changes, "while posting");
    release_post.send(()).unwrap();

    // The job after the finish reads the clock, and still nothing has said the run ended.
    tokio::time::timeout(bound, reading.recv())
        .await
        .expect("the job after the finish reads the clock within the bound")
        .unwrap();
    not_ended(&mut changes, "before the job after the finish");
    release_read.send(()).unwrap();

    // The change that ends it follows the post and the job.
    let state = tokio::time::timeout(bound, async {
        loop {
            if let Some(state) = ends(&changes.recv().await.unwrap(), &flagged) {
                return state;
            }
        }
    })
    .await
    .expect("the run ends within the bound");
    assert_eq!(state, "succeeded");
    assert_eq!(notifier.items(), [format!("findings.{FINDER}")]);
    let expired = client
        .call("result.get", json!({"run_id": earlier}), None)
        .await;
    assert_eq!(expired.error.unwrap().code, "payload_expired");
    let kept = client
        .call("result.get", json!({"run_id": flagged}), None)
        .await;
    assert!(kept.ok, "{:?}", kept.error);
    running.stop().await;
}

/// A run that never started posts no finish notification, as a rejected one doesn't: a run the
/// person cancels while it waits for confirmation. Nor does a verification's run, whose verdict
/// the examples sheet reports. An ordinary run after them still posts it.
#[tokio::test]
async fn a_run_that_never_started_or_checks_the_routine_posts_no_finish_notification() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    finishing(&temp, &mut client, "all").await;

    // Cancelled while it waits for the person: it never started.
    let (waiting, state) = request(&mut client, "held", "null", "w-1").await;
    assert_eq!(state, "awaiting_confirmation");
    ok(client
        .call("run.cancel", json!({"run_id": waiting}), None)
        .await);
    assert_eq!(client.wait_for_run(&waiting).await["state"], "cancelled");

    // A verification of `finder` runs its case, which flags no findings.
    let example = json!({
        "overcoil_example": 1,
        "params": {"flag": "null"},
        "expect": [{"check": "equals", "path": "/status", "value": "complete"}]
    });
    ok(client
        .call(
            "example.put",
            json!({
                "command": "finder",
                "case": "quiet",
                "expected_examples_revision": null,
                "files": [{"path": "example.json", "encoding": "utf8", "content": example.to_string()}]
            }),
            Some("e-1"),
        )
        .await);
    let requested = ok(client
        .call(
            "verify.request",
            json!({"command": "finder", "cases": [], "expected_revision": null}),
            Some("v-1"),
        )
        .await);
    let verification = requested["verification_id"].as_str().unwrap().to_owned();
    let mut verdict = Value::Null;
    for _ in 0..300 {
        let status = ok(client
            .call(
                "verify.status",
                json!({"verification_id": verification}),
                None,
            )
            .await);
        if status["state"] != "in_progress" {
            verdict = status["state"].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(verdict, "passed");

    // An ordinary run posts it, and it is the only finish notification.
    find(&mut client, "null", "n-1").await;
    let finished: Vec<String> = notifier
        .items()
        .into_iter()
        .filter(|item| item.starts_with("finished."))
        .collect();
    assert_eq!(finished, [format!("finished.{FINDER}")]);
    running.stop().await;
}

#[tokio::test]
async fn the_attention_topic_reports_each_change_of_the_count() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;

    // One topic per subscription, and only a principal that observes every run.
    let mut watcher = local(&temp, &running).await;
    let mixed = watcher
        .call(
            "events.watch",
            json!({"topics": ["attention", "schedules"]}),
            None,
        )
        .await;
    let error = mixed.error.unwrap();
    assert_eq!(
        (error.code.as_str(), error.field.as_deref()),
        ("invalid_params", Some("/params/topics"))
    );
    let mut observer = Client::connect(&running.protocol_socket()).await;
    ok(observer.authenticate(&observer_credential()).await);
    let denied = observer
        .call("events.watch", json!({"topics": ["attention"]}), None)
        .await;
    assert_eq!(denied.error.unwrap().code, "capability_denied");

    let subscribed = ok(watcher
        .call("events.watch", json!({"topics": ["attention"]}), None)
        .await);
    let subscription = subscribed["subscription_id"].clone();
    let mut seq = 0;
    let mut next = async |watcher: &mut Client| {
        let event = tokio::time::timeout(Duration::from_secs(10), watcher.next_object())
            .await
            .expect("an event arrives")
            .unwrap();
        seq += 1;
        assert_eq!(event["type"], "event");
        assert_eq!(event["subscription"], subscription);
        assert_eq!(event["seq"], seq);
        assert_eq!(event["event"], "attention.changed");
        event["data"]["open_items"].as_u64().unwrap()
    };

    // A run without findings changes nothing, so the first event is the flagged run's.
    find(&mut client, "null", "a-1").await;
    find(&mut client, r#"["x"]"#, "a-2").await;
    assert_eq!(next(&mut watcher).await, 1);
    // A run waiting for its confirmation.
    let (_, state) = request(&mut client, "held", "null", "a-3").await;
    assert_eq!(state, "awaiting_confirmation");
    assert_eq!(next(&mut watcher).await, 2);
    assert_eq!(attention_items(&mut client).await, 2);
    // The findings cleared.
    find(&mut client, "[]", "a-4").await;
    assert_eq!(next(&mut watcher).await, 1);
    // Notifications turned off, read at the next status.
    *notifier.state.lock().unwrap() = Some(NotificationState::Off);
    assert_eq!(attention_items(&mut client).await, 2);
    assert_eq!(next(&mut watcher).await, 2);
    running.stop().await;
}

/// Notifications the helper can't post count once, in each state that posts nothing for want of
/// the person's word, and not at all while the settings file has both kinds off; a save that turns
/// one on again counts them at once, which the `attention` topic reports.
#[tokio::test]
async fn notifications_off_count_once_unless_the_file_turns_both_kinds_off() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    for (state, counted) in [
        (NotificationState::Authorized, 0),
        (NotificationState::NotAsked, 1),
        (NotificationState::Asking, 1),
        (NotificationState::Refused, 1),
        (NotificationState::Off, 1),
        (NotificationState::Unavailable, 0),
        (NotificationState::NotAsked, 1),
    ] {
        *notifier.state.lock().unwrap() = Some(state);
        assert_eq!(attention_items(&mut client).await, counted, "{state:?}");
    }

    let mut watcher = local(&temp, &running).await;
    ok(watcher
        .call("events.watch", json!({"topics": ["attention"]}), None)
        .await);
    let file = |finishes: &str, needs_you: bool| {
        format!(
            "notifications:\n  when_a_run_finishes: {finishes}\n  when_something_needs_you: {needs_you}\n"
        )
    };
    for (finishes, needs_you, counted) in [
        ("none", false, 0),
        ("none", true, 1),
        ("none", false, 0),
        ("failures", false, 1),
    ] {
        let status = temp
            .saved_settings(&mut client, &file(finishes, needs_you), |status| {
                let read = &status["settings"]["notifications"];
                read["when_a_run_finishes"] == finishes
                    && read["when_something_needs_you"] == needs_you
            })
            .await;
        assert_eq!(status["attention_items"], counted, "{finishes} {needs_you}");
        let event = tokio::time::timeout(Duration::from_secs(10), watcher.next_object())
            .await
            .expect("an event arrives")
            .unwrap();
        assert_eq!(event["event"], "attention.changed");
        assert_eq!(event["data"]["open_items"], counted);
    }
    running.stop().await;
}

/// How many state changes `changes` holds now, and how many changes of any other kind.
fn drain(changes: &mut tokio::sync::broadcast::Receiver<RunChange>) -> (u64, u64) {
    let (mut states, mut others) = (0, 0);
    loop {
        match changes.try_recv() {
            Ok(RunChange::State { .. }) => states += 1,
            Ok(_) => others += 1,
            Err(_) => return (states, others),
        }
    }
}

/// An `attention` watch counts its items again after a run's state change, but output and step
/// changes, which move no run's waiting, read nothing. That a watch that fell behind counts
/// again is `subscriptions::counts_again`'s unit test: whether a watch falls behind depends on
/// how fast it reads.
#[tokio::test]
async fn the_attention_topic_counts_again_only_when_a_run_state_may_have_moved() {
    let temp = world();
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = serve(&temp, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut watcher = local(&temp, &running).await;
    ok(watcher
        .call("events.watch", json!({"topics": ["attention"]}), None)
        .await);
    let mut changes = running.run_changes();
    let next = async |watcher: &mut Client| {
        let event = tokio::time::timeout(Duration::from_secs(10), watcher.next_object())
            .await
            .expect("an event arrives")
            .unwrap();
        assert_eq!(event["event"], "attention.changed");
        event["data"]["open_items"].as_u64().unwrap()
    };

    let output = (1..=100).map(|last_seq| RunChange::Output {
        run_id: "run_quiet".to_owned(),
        last_seq,
    });
    let steps = (0..10).map(|_| RunChange::Steps {
        flow_run_id: "run_flow".to_owned(),
    });
    running
        .send_run_changes(output.chain(steps).collect())
        .await;
    // The broadcast keeps its order, so the event for the waiting run comes after the watch read
    // every change sent before it.
    let (waiting, state) = request(&mut client, "held", "null", "c-1").await;
    assert_eq!(state, "awaiting_confirmation");
    assert_eq!(next(&mut watcher).await, 1);
    let (states, others) = drain(&mut changes);
    assert_eq!(others, 110, "the output and step changes were sent");
    assert_eq!(states, 1, "the request's one state change");
    assert_eq!(
        running.attention_recounts(),
        states,
        "only the state change"
    );

    // A run that stops waiting counts again too.
    ok(client
        .call("run.cancel", json!({"run_id": waiting}), None)
        .await);
    assert_eq!(next(&mut watcher).await, 0);
    let (later, _) = drain(&mut changes);
    assert_eq!(later, 1, "the cancellation's one state change");
    assert_eq!(running.attention_recounts(), states + later);
    running.stop().await;
}
