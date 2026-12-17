//! A flow from the command-line tool against a runtime in this process, as the built-in `local`
//! principal: `run steps` and `run cancel --step` over a flow's run the runtime's in-process
//! entry requested, the step rows in both modes, one step's run cancelled by name and the
//! refusals the runtime answers; `run` naming a flow with typed `--param` values, a `json` one
//! included; `offers` listing what a flow left for the person; and `show --graph --used-by`.

#![cfg(debug_assertions)]

use crate::support;

use std::time::Duration;

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use overcoil_store::runs::RunChange;
use serde_json::{Map, Value, json};
use support::runtime::Fixture;
use support::{Captured, cli, variant};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d1";

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn run(args: &[&str], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, b"", &local, host)
    }

    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The ID of the first run of `command_id` the runtime reports in `state`, within a bound
    /// no passing run reaches.
    pub fn reaches(
        fixture: &Fixture,
        changes: &mut tokio::sync::broadcast::Receiver<RunChange>,
        command_id: &str,
        state: &str,
    ) -> String {
        fixture.tokio.block_on(async {
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    if let Ok(RunChange::State {
                        run_id,
                        command_id: changed,
                        state: now,
                        ..
                    }) = changes.recv().await
                        && changed == command_id
                        && now == state
                    {
                        return run_id;
                    }
                }
            })
            .await
            .expect("the run reaches the state within the bound")
        })
    }
}

use helpers::*;

#[test]
fn run_steps_lists_a_flows_steps_and_run_cancel_stops_one() {
    let mut fixture = Fixture::new();
    let never = fixture.temp.path("never");
    let held = variant(
        "0002",
        "held",
        &serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                never.display()
            )
        ]))
        .unwrap(),
    );
    let say = variant(
        "0001",
        "say",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    );
    let admitted = Some((Policy::AllowScoped, Some(Scope::AnyValid)));
    fixture.command("held", &held, admitted.clone());
    fixture.command("say", &say, admitted);
    let step = |name: &str, suffix: &str| {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: hi}}\n",
            child_id(suffix)
        )
    };
    let flow = format!(
        "---\novercoil: 2\nid: \"{FLOW}\"\nname: waits\ntitle: A flow\nrisk: low\n\
         timeout_seconds: 60\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n\
         steps:\n{}{}```\n",
        step("wait", "0002"),
        step("after", "0001")
    );
    fixture.flow(
        "waits",
        flow.as_bytes(),
        &[("wait", &held[..]), ("after", &say[..])],
    );
    fixture.start();
    let host = fixture.host();
    let running = fixture.running.as_ref().unwrap();
    let mut changes = running.run_changes();
    let principal: Value = serde_json::from_slice(
        &std::fs::read(fixture.support.join("clients").join("local.json")).unwrap(),
    )
    .unwrap();
    let (flow_run, _) = fixture
        .tokio
        .block_on(running.request_flow(
            principal["principal_id"].as_str().unwrap(),
            FLOW,
            &Map::new(),
            "f-1",
        ))
        .unwrap();
    let step_run = reaches(&fixture, &mut changes, &child_id("0002"), "running");

    // The rows, in JSON as the runtime answered and in human mode one line each.
    let listed = run(&["--json", "run", "steps", &flow_run], &host);
    let document = listed.document();
    assert_eq!(listed.code, 0, "{document:?}");
    assert_eq!(document.command, "run steps");
    assert_eq!(document.run_id.as_deref(), Some(flow_run.as_str()));
    assert_eq!(document.state.as_deref(), Some("running"));
    let result = document.result.unwrap();
    assert_eq!(result["items"][0]["run_id"], step_run.as_str());
    assert_eq!(result["next_cursor"], Value::Null);
    let human = run(&["run", "steps", &flow_run], &host);
    assert_eq!(human.stdout_text(), "wait\tactive\nafter\tpending\n");
    let paged = run(&["run", "steps", &flow_run, "--limit", "1"], &host);
    assert_eq!(paged.stdout_text(), "wait\tactive\n");
    assert!(paged.stderr_text().contains("--cursor"));

    // The step's run is cancelled by naming the step; the flow goes on to fail.
    let human = run(&["run", "cancel", &flow_run, "--step", "wait"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert_eq!(
        human.stdout_text(),
        format!(
            "{flow_run}: flow state running\n\
             {step_run}: cancellation requested; state running; recorded after the run started\n"
        )
    );
    fixture.tokio.block_on(async {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(RunChange::State { run_id, state, .. }) = changes.recv().await
                    && run_id == flow_run
                    && state == "failed"
                {
                    return;
                }
            }
        })
        .await
        .expect("the flow ends within the bound");
    });
    let human = run(&["run", "steps", &flow_run], &host);
    assert_eq!(
        human.stdout_text(),
        "wait\tsettled\tran\t-\tcancelled\t-\nafter\tsettled\tskipped\tstopped_by_failure\t-\t-\n"
    );
    let again = run(
        &["--json", "run", "cancel", &flow_run, "--step", "wait"],
        &host,
    );
    let result = again.document().result.unwrap();
    assert_eq!(result["cancel"], "not_needed");
    assert_eq!(result["step_runs"], json!([]));
    let human = run(&["run", "cancel", &flow_run, "--step", "wait"], &host);
    assert_eq!(
        human.stdout_text(),
        format!("{flow_run}: flow state failed\nno run of the step was in flight\n")
    );

    // The runtime's refusals, with their registry exits.
    for args in [
        &["--json", "run", "steps", step_run.as_str()][..],
        &["--json", "run", "cancel", &flow_run, "--step", "nowhere"][..],
        &[
            "--json", "run", "cancel", &flow_run, "--step", "wait", "--item", "0",
        ][..],
    ] {
        let refused = run(args, &host);
        let error = refused.document().error.unwrap();
        assert_eq!(error.code, "invalid_params", "{args:?}");
        assert_eq!(
            Some(refused.code),
            overcoil_cli::registry::exit_code("invalid_params")
        );
    }
}

/// `run` names a flow by its name and converts each `--param` by the flow's declarations, a
/// `json` parameter's string read as one JSON value, and the flow's run ends composed. A value
/// that holds no JSON value is refused before anything is sent.
#[test]
fn run_takes_a_flow_by_name_with_typed_params() {
    let mut fixture = Fixture::new();
    let say = variant(
        "0001",
        "say",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    );
    fixture.command(
        "say",
        &say,
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    let flow = format!(
        "---\novercoil: 2\nid: \"{FLOW}\"\nname: shaped\ntitle: A flow\nrisk: low\n\
         timeout_seconds: 60\nparams:\n  - name: word\n    type: text\n\
         \x20 - name: shape\n    type: json\n    default: {{}}\n    schema: {{type: object}}\n\
         ---\n\n# A flow\n\nRuns its step.\n\n## Run\n\n```flow\nsteps:\n\
         \x20 - id: first\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{input: word}}}}\n```\n",
        child_id("0001")
    );
    fixture.flow("shaped", flow.as_bytes(), &[("first", &say[..])]);
    fixture.start();
    let host = fixture.host();

    let waited = run(
        &[
            "--json",
            "run",
            "shaped",
            "--param",
            "word=hi",
            "--param",
            "shape={\"a\": [1, \"x\"]}",
            "--wait",
        ],
        &host,
    );
    let document = waited.document();
    assert_eq!(waited.code, 0, "{document:?}");
    assert_eq!(document.state.as_deref(), Some("succeeded"));
    let record = &document.result.unwrap()["run"];
    assert_eq!(record["command"]["id"], FLOW);
    assert_eq!(
        record["inputs"],
        json!({"word": "hi", "shape": {"a": [1, "x"]}})
    );
    assert_eq!(record["task_outcome"]["result_file"], "composed");

    let refused = run(&["--json", "run", "shaped", "--param", "shape=null"], &host);
    let error = refused.document().error.unwrap();
    assert_eq!(error.code, "invalid_input");
    assert_eq!(error.field.as_deref(), Some("/params/inputs/shape"));
    assert_eq!(error.details["constraint"], "type");
}

/// `show --graph` writes a flow's steps as a numbered outline, and `show --used-by` the flows
/// that use a command, each with its review state and the steps that name it; in JSON mode both
/// are the operations' results inside one `show_result`.
#[test]
fn show_outlines_a_flow_and_names_the_flows_that_use_a_command() {
    let mut fixture = Fixture::new();
    let say = variant(
        "0001",
        "say",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    );
    fixture.command(
        "say",
        &say,
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    let step = |name: &str, needs: &str| {
        format!(
            "  - id: {name}\n{needs}    command: {{id: \"{}\", name: say}}\n    inputs: {{word: hi}}\n",
            child_id("0001")
        )
    };
    let flow = format!(
        "---\novercoil: 2\nid: \"{FLOW}\"\nname: twice\ntitle: A flow\nrisk: low\n\
         timeout_seconds: 60\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n\
         steps:\n{}{}```\n",
        step("first", ""),
        step("again", "    needs: [first]\n")
    );
    fixture.flow(
        "twice",
        flow.as_bytes(),
        &[("first", &say[..]), ("again", &say[..])],
    );
    fixture.start();
    let host = fixture.host();

    let human = run(&["show", "twice", "--graph"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert!(
        human
            .stdout_text()
            .ends_with("steps:\n1. first (call) say\n2. again (call) say after first\n"),
        "{}",
        human.stdout_text()
    );
    let human = run(&["show", "say", "--used-by"], &host);
    assert!(
        human
            .stdout_text()
            .ends_with("used by:\nfixtures/twice\tapproved\tfirst, again\n"),
        "{}",
        human.stdout_text()
    );
    let both = run(&["--json", "show", "twice", "--graph", "--used-by"], &host);
    let result = both.document().result.unwrap();
    assert_eq!(result["graph"]["command"]["id"], FLOW);
    assert_eq!(result["dependents"]["items"], json!([]));
    assert_eq!(result["source"], Value::Null);

    // A command that is no flow has no graph, and the runtime's refusal ends the command.
    let refused = run(&["--json", "show", "say", "--graph"], &host);
    let error = refused.document().error.unwrap();
    assert_eq!(error.details["reason"], "not_a_flow");
}

/// `offers` lists what flows left for the person, in JSON as the runtime answered and in human
/// mode one line each, every flow run's or one flow's run alone; a run that is no flow's is
/// refused as `offer.list` refuses it.
#[test]
fn offers_lists_what_a_flow_left_for_the_person() {
    let mut fixture = Fixture::new();
    let say = variant(
        "0001",
        "say",
        "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
    );
    fixture.command(
        "say",
        &say,
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    let flow = format!(
        "---\novercoil: 2\nid: \"{FLOW}\"\nname: offering\ntitle: A flow\nrisk: low\n\
         timeout_seconds: 60\n---\n\n# A flow\n\nOffers its step.\n\n## Run\n\n```flow\n\
         steps:\n  - id: offered\n    command: {{id: \"{}\"}}\n    inputs: {{word: hi}}\n\
         \x20   person: offer\n```\n",
        child_id("0001")
    );
    fixture.flow("offering", flow.as_bytes(), &[("offered", &say[..])]);
    fixture.start();
    let host = fixture.host();
    let running = fixture.running.as_ref().unwrap();
    let mut changes = running.run_changes();
    let principal: Value = serde_json::from_slice(
        &std::fs::read(fixture.support.join("clients").join("local.json")).unwrap(),
    )
    .unwrap();
    let (flow_run, _) = fixture
        .tokio
        .block_on(running.request_flow(
            principal["principal_id"].as_str().unwrap(),
            FLOW,
            &Map::new(),
            "f-1",
        ))
        .unwrap();
    // The offering step settles at once, so the flow ends with its offer open.
    reaches(&fixture, &mut changes, FLOW, "succeeded");

    let listed = run(&["--json", "offers"], &host);
    let document = listed.document();
    assert_eq!(listed.code, 0, "{document:?}");
    assert_eq!(document.command, "offers");
    let result = document.result.unwrap();
    assert_eq!(result["items"].as_array().unwrap().len(), 1, "{result:?}");
    let offer = &result["items"][0];
    assert_eq!(offer["kind"], "offer");
    assert_eq!(offer["run_id"], flow_run.as_str());
    assert_eq!(offer["inputs"], json!({"word": "hi"}));
    let of_run = run(&["--json", "offers", "--run", &flow_run], &host);
    let of_run = of_run.document();
    assert_eq!(of_run.run_id.as_deref(), Some(flow_run.as_str()));
    assert_eq!(of_run.result.unwrap()["items"], result["items"]);
    let human = run(&["offers"], &host);
    assert_eq!(
        human.stdout_text(),
        format!(
            "offer\toffering\toffered\tsay\tperson_offer\t{}\n",
            offer["expires_at"].as_str().unwrap()
        )
    );
    let refused = run(
        &[
            "--json",
            "offers",
            "--run",
            "run_01j8x3n1b3c5d7e9f1g3h5j7k9",
        ],
        &host,
    );
    assert_eq!(refused.document().error.unwrap().code, "run_not_found");
}
