//! Which commands ask for the person's approval (`spec/policy/eligibility.md`,
//! `spec/policy/fixtures/eligibility.json`): each case of the manifest one evaluation of the
//! gates can decide, and a folder of commands like a person's own served by a real runtime.
//!
//! A case another part decides is named in a list beside the test, with what decides it; the
//! test asserts that each is in the manifest and that no case is left out unsaid.

#![cfg(debug_assertions)]

use std::sync::Arc;

use overcoil_engine::environment::LoginUser;
use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::ops::{ClientKind, FullDiskAccess};
use overcoil_runtime::serve::start;
use overcoil_store::invocation::{EligibilityBasis, Responsibility};
use serde_json::{Value, json};

use crate::approval_settings::helpers::{ACCESS, ALWAYS, BUTTON, RISK_CONFIRM, SECRET};
use crate::approval_settings::helpers::{decline, folder, global, record};
use crate::support::{self, Client, FakeUnapproved, Temp};
use crate::without_approval::helpers::*;

/// Cases the scheduler decides with what it holds of a schedule, a pause or a queued run, which
/// `unapproved_schedules` runs over a real runtime.
const SCHEDULED: [&str; 2] = ["paused", "changed-timing"];

/// Cases a flow decides, which `flows_without_approval` and `unapproved_schedules` run over a real
/// runtime.
const FLOWS: [&str; 11] = [
    "new-flow",
    "child-caller",
    "child-pinned",
    "child-pinned-high",
    "child-held",
    "child-offer",
    "child-detach",
    "child-high",
    "child-high-approved",
    "child-high-alone",
    "review-tamper",
];

/// Cases the answer of a script reviewer decides. No reviewer can be authorized, so none answers.
const REVIEWED: [&str; 17] = [
    "false-low",
    "review-changing",
    "review-withdrawn",
    "review-withdrawn-finding",
    "review-outage",
    "review-signed-out",
    "review-forgery",
    "review-restart",
    "review-queued",
    "review-higher",
    "review-lower",
    "review-approved",
    "review-change",
    "review-return",
    "review-pause",
    "self-review",
    "dynamic-script",
];

/// Cases a button's principal is answered before any gate: it sees only the commands whose file
/// lists its button (`exports`, `keys`).
const UNSEEN: [&str; 2] = ["old-export", "old-key"];

#[cfg(test)]
mod helpers {
    use super::*;

    /// The file a case describes: the base command with what its input adds.
    pub fn file(world: &World, input: &Value) -> String {
        let mut text = base();
        let mut add = |member: &str| {
            text = text.replacen(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\n{member}\n"),
                1,
            );
        };
        if input["secret"] == true {
            add("env:\n  TOKEN: {secret: token}");
        }
        if input["profile"] == true {
            add("profiles:\n  - claude-code");
        }
        if input["schedule"] == true {
            add("schedule:\n  - timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}");
        }
        if let Some(buttons) = input["buttons"].as_array() {
            let names: Vec<&str> = buttons.iter().filter_map(Value::as_str).collect();
            add(&format!("buttons: [{}]", names.join(", ")));
        }
        let run = input["run"].as_str().unwrap_or("automatic");
        if run != "default" {
            add(&format!("run: {run}"));
        }
        let risk = input["risk"].as_str().unwrap_or("low");
        text = text.replace("risk: low\n", &format!("risk: {risk}\n"));
        match input["protected"].as_str() {
            Some("file") => {
                text = text.replace(
                    "cwd: /tmp\n",
                    "cwd: {workspace: home, path: Documents/reports}\n",
                );
            }
            Some("input") => {
                text = text.replace("    type: text\n    default: hello\n", "    type: path\n");
            }
            _ => {}
        }
        match input["program"].as_str() {
            Some("bundled_bash") => {
                text = text.replace(
                    "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
                    "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
                );
            }
            Some("overcoil_bundle") => {
                let helper = world
                    .temp
                    .root
                    .parent()
                    .unwrap()
                    .join("Overcoil.app/Contents/Helpers/overcoil");
                executable(&helper, "#!/bin/sh\n");
                text = text.replace(
                    "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
                    &format!("[\"{}\"]", helper.display()),
                );
            }
            _ => {}
        }
        if input["inline"] == "deletes_files" {
            text = text.replace(
                "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
                "[\"/bin/rm\", \"-rf\", \"/tmp/nothing-here\"]",
            );
        }
        assert!(
            overcoil_format::parse(text.as_bytes()).command.is_some(),
            "{text}"
        );
        text
    }

    /// What the chain and the runtime hold for a case.
    pub fn prepare(world: &mut World, input: &Value, text: &mut String) {
        world.grant = FullDiskAccess::Granted;
        let scope = if input["scope"] == "folder" {
            folder("fixtures")
        } else {
            global()
        };
        let strict = match input["strict"].as_str() {
            Some("access") => Some(ACCESS),
            Some("secret") => Some(SECRET),
            Some("always") => Some(ALWAYS),
            Some("risk_confirm") => Some(RISK_CONFIRM),
            Some(other) => panic!("no setting for {other}"),
            None => None,
        };
        // A stricter value an earlier release's file or chain held for what the file uses is on the
        // chain once the file was read, and an earlier default nobody edited is not
        // (`settings_file::upgrade`).
        let kept = input["upgrade"]
            .as_str()
            .filter(|upgrade| *upgrade != "untouched_twice")
            .map(|_| {
                if input["schedule"] == true {
                    overcoil_runtime::unapproved::NEEDED_WHEN_SCHEDULE
                } else {
                    BUTTON
                }
            });
        for key in strict.into_iter().chain(kept) {
            record(&mut world.store, key, scope.clone(), json!(true), None);
        }
        match input["caller"].as_str() {
            Some("mcp") => enroll(&mut world.store, ClientKind::Mcp),
            Some(other) => panic!("no caller {other}"),
            None => {}
        }
        if input["admission"] == "prior" {
            let earlier = base().replace("title: Base command", "title: Base command, before");
            world.admit(&earlier);
        }
        if input["declined"] == true {
            let declined = text.clone();
            decline(world, &declined);
            if input["edit"] == "signature" {
                *text = text.replacen("---\n", "---\n# overcoil-signature ed25519\n", 1);
            }
        }
        if input["bundles"] == "ruled_out" {
            let fake = FakeUnapproved::new();
            fake.signing_fails
                .store(true, std::sync::atomic::Ordering::SeqCst);
            world.starter = overcoil_runtime::unapproved::Starter::new(
                fake,
                &world.temp.support,
                Some(&world.bash_dir),
            );
        }
    }

    /// The inputs a case's run binds: a path in a protected location only the run names, or the
    /// default.
    pub fn bound(world: &World, input: &Value) -> overcoil_engine::bind::Bound {
        let mut bound = word();
        if input["protected"] == "input" {
            bound.get_mut("word").unwrap().value = overcoil_engine::bind::Value::Text(
                world.home.join("Documents/reports").display().to_string(),
            );
        }
        bound
    }

    /// The basis and the spawn of a case, in the manifest's words. A case with a schedule is the
    /// schedule's own run, which nobody is there to confirm.
    pub fn decided(input: &Value) -> Value {
        let mut world = world();
        let mut text = file(&world, input);
        prepare(&mut world, input, &mut text);
        let schedule = (input["schedule"] == true).then_some("sch_01j8x3n1b3c5d7e9f1g3h5j7k9");
        match world.evaluate_with(&text, &bound(&world, input), true, schedule) {
            Ok(prepared) if schedule.is_some() && !prepared.covered => json!({"basis": "blocked"}),
            Ok(prepared) => {
                let evidence = &prepared.invocation.basis.eligibility.as_ref().unwrap()[0];
                assert_eq!(evidence.responsibility, Some(prepared.responsibility));
                json!({
                    "basis": match evidence.basis {
                        EligibilityBasis::Ordinary => "ordinary",
                        EligibilityBasis::Admitted => "admitted",
                    },
                    "spawn": match prepared.responsibility {
                        Responsibility::Disclaimed => "disclaimed",
                        Responsibility::Overcoil => "overcoil",
                    },
                })
            }
            // A refusal the person's approval would lift waits for it; any other is a block of
            // its own.
            Err(refused) => {
                let waits = matches!(
                    refused.details["reason"].as_str(),
                    Some("never_approved" | "changed_since_approval")
                ) && !refused.message.contains("own copy of Bash");
                json!({"basis": if waits { "review" } else { "blocked" }})
            }
        }
    }

    /// Over a folder a runtime serves for `person`: the commands that need approval, checked
    /// against the admission gate of their previews, and the ones that need none but whose
    /// preview's admission gate fails all the same, a flow refused for a child. Nothing is
    /// started.
    pub async fn asking_in(temp: &Temp, person: LoginUser) -> (Vec<String>, Vec<String>) {
        let mut config = temp.config();
        config.unapproved =
            Some(FakeUnapproved::new() as Arc<dyn overcoil_runtime::unapproved::Platform>);
        config.login_user = Some(person);
        let bash_dir = temp
            .root
            .parent()
            .unwrap()
            .join("Overcoil.app/Contents/Resources/bash");
        executable(&bash_dir.join("bash"), "#!/bin/sh\nprintf done\n");
        config.bash_dir = Some(bash_dir);
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&temp.credential()).await;
        let listing = client
            .call("command.list", json!({}), None)
            .await
            .result
            .unwrap();
        let mut asking = Vec::new();
        let mut held = Vec::new();
        for item in listing["items"].as_array().unwrap() {
            let name = item["name"].as_str().unwrap().to_owned();
            let needs = item["needs_approval"] == true;
            assert_eq!(
                item["eligibility"]["basis"],
                if needs { "review" } else { "ordinary" },
                "{name}"
            );
            if needs {
                asking.push(name.clone());
            }
            let schema = &item["schema_digest"];
            let preview = client
                .call(
                    "run.preview",
                    json!({"command": name, "inputs": {}, "expected_schema_digest": schema}),
                    None,
                )
                .await;
            let Some(preview) = preview.result else {
                continue;
            };
            let admission = preview["gates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|gate| gate["gate"] == "admission")
                .unwrap()
                .clone();
            if admission["status"] == "fail" && !needs {
                held.push(format!("{name}: {}", admission["details"]));
            }
            assert!(
                !needs || admission["status"] == "fail",
                "{name}: {admission}"
            );
        }
        running.stop().await;
        asking.sort();
        held.sort();
        (asking, held)
    }
}

use helpers::*;

/// Every case the gates decide on their own gives its basis and how its run starts.
#[test]
fn the_gates_decide_each_case() {
    let manifest = Manifest::load("policy", "eligibility").unwrap();
    let elsewhere: Vec<&str> = [&SCHEDULED[..], &FLOWS, &REVIEWED, &UNSEEN].concat();
    for name in &elsewhere {
        assert!(
            manifest.cases.iter().any(|case| case.name == *name),
            "{name} is no case"
        );
    }
    check_cases(&manifest, |case| {
        if elsewhere.contains(&case.name.as_str()) {
            return Ok(());
        }
        let input = &case.input().ok_or("no input")?["json"];
        let expected = case.expected().ok_or("no outcome")?;
        let found = decided(input);
        for member in ["basis", "spawn"] {
            if found[member] != expected[member] {
                return Err(format!(
                    "{member} is {}, not {}",
                    found[member], expected[member]
                ));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// A folder like the ones people keep: low-risk commands that use saved secrets, a profile and a
/// protected folder, a service, flows over them, and one high-risk command. Only the high-risk
/// one asks, wherever it is used.
#[tokio::test]
async fn only_the_high_risk_command_of_a_folder_asks() {
    const PRINTF: &str = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";
    let temp = Temp::new();
    let person = temp.person();
    temp.register_root(&mut temp.open_store());
    let command = |suffix: &str, name: &str, member: &str| {
        let text = String::from_utf8(support::variant(suffix, name, PRINTF))
            .unwrap()
            .replacen(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\n{member}"),
                1,
            );
        temp.write_command(name, text.as_bytes());
        text
    };
    command(
        "0701",
        "send-report",
        "env:\n  TOKEN: {secret: chat_token}\n",
    );
    command("0702", "ask-agent", "profiles:\n  - claude-code\n");
    let survey = command("0703", "survey-notes", "buttons: [raycast, stream_deck]\n").replace(
        "cwd: /tmp\n",
        "cwd: {workspace: home, path: Documents/reports}\n",
    );
    temp.write_command("survey-notes", survey.as_bytes());
    let release = command("0704", "release", "").replace("risk: low\n", "risk: high\n");
    temp.write_command("release", release.as_bytes());

    let calm = format!(
        "steps:\n{}{}result: [second]\n",
        crate::flows::helpers::step("first", "0703", "hi", "stop"),
        crate::flows::helpers::step("second", "0701", "{input: word}", "stop"),
    );
    let flow = |id: &str, name: &str, block: &str| {
        temp.write_command(name, &crate::flows::helpers::flow(id, name, 60, block));
    };
    flow("ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a7c1", "morning", &calm);
    // The high-risk step waits for the person, so the flow starts and asks when it gets there.
    let releasing = format!(
        "steps:\n{}{}result: [first]\n",
        crate::flows::helpers::step("first", "0702", "hi", "stop"),
        crate::flows::helpers::step("second", "0704", "{input: word}", "stop").replace(
            "    on_failure: stop\n",
            "    on_failure: stop\n    person: wait\n    wait_seconds: 600\n"
        ),
    );
    flow("ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a7c2", "ship", &releasing);

    let (asking, held) = asking_in(&temp, person).await;
    assert_eq!(asking, ["release"]);
    assert!(held.is_empty(), "{held:?}");
}

/// A preview says why a low-risk command can't run: a profile nobody saved is named, never taken
/// for a missing approval, and a program that isn't there leaves the admission gate passing.
#[tokio::test]
async fn a_preview_never_takes_another_obstacle_for_a_missing_approval() {
    let temp = Temp::new();
    let person = temp.person();
    temp.register_root(&mut temp.open_store());
    let unsaved = String::from_utf8(support::variant("0705", "unsaved", "[\"/bin/echo\"]"))
        .unwrap()
        .replacen(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nprofiles:\n  - my-tools\n",
            1,
        );
    temp.write_command("unsaved", unsaved.as_bytes());
    let gone = support::variant("0706", "gone", "[\"no-such-program-here\"]");
    temp.write_command("gone", &gone);
    let (asking, held) = asking_in(&temp, person).await;
    assert!(asking.is_empty(), "{asking:?}");
    assert_eq!(
        held,
        ["unsaved: {\"profile\":\"my-tools\",\"reason\":\"needs_acknowledgment\"}"]
    );
}
