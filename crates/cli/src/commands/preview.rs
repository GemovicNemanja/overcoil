//! `overcoil preview`: the invocation a run would get, described by the runtime from known
//! state (`spec/protocol/cli.md`). It converts inputs exactly as `run` does and sends
//! `run.preview`, which starts nothing and records nothing.

use std::io;

use serde_json::{Map, Value, json};

use overcoil_protocol::ops::{
    BoundInputs, BoundValue, CommandShowResult, FlowPreview, GateResult, OperationName,
    PreviewChildKind, PreviewConfirmation, PreviewInput, RunPreviewResult,
};

use crate::args::PreviewArgs;
use crate::client::{self, ClientError};
use crate::commands::run::Context;
use crate::document::Outcome;
use crate::{Streams, inputs};

/// `preview <command> [inputs]`.
pub async fn request(
    args: &PreviewArgs,
    inputs_json: Option<Map<String, Value>>,
    context: &Context,
) -> Outcome {
    let support = match context.support.as_ref() {
        Ok(support) => support,
        Err(reason) => {
            return Outcome::error("preview", ClientError::Support(reason.clone()).into_error());
        }
    };
    let mut session = match client::open_session(support, &context.identity).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("preview", error.into_error()),
    };
    let shown = session
        .connection
        .call(
            OperationName::CommandShow.as_str(),
            json_map(json!({"command": args.command})),
            None,
        )
        .await
        .and_then(|response| {
            client::typed::<CommandShowResult>(response.result.unwrap_or_default())
        });
    let shown = match shown {
        Ok(shown) => shown,
        Err(error) => return Outcome::error("preview", error.into_error()),
    };
    let declared = shown
        .authored
        .map(|authored| authored.params)
        .unwrap_or_default();
    let converted = match inputs::convert(&declared, &args.params, inputs_json) {
        Ok(converted) => converted,
        Err(error) => return Outcome::error("preview", error),
    };
    let params = json_map(json!({
        "command": args.command,
        "inputs": converted,
        "expected_schema_digest": shown.core.schema_digest,
    }));
    match session
        .connection
        .call(OperationName::RunPreview.as_str(), params, None)
        .await
    {
        Ok(response) => Outcome::ok("preview", response.result.unwrap_or_default()),
        Err(error) => Outcome::error("preview", error.into_error()),
    }
}

fn json_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// `preview` in human mode: the command, the resolved invocation with masked values shown as
/// their parameter's name, every variable by name and source, each unresolved fact and each
/// gate's forecast; for a flow, which starts no process of its own, its deadline and each step
/// with its child and inputs in place of the process. Nothing here is a claim that the run is
/// safe or will succeed.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let preview: RunPreviewResult = match serde_json::from_value(Value::Object(result.clone())) {
        Ok(preview) => preview,
        Err(_) => return Ok(()),
    };
    let out = &mut streams.stdout;
    writeln!(
        out,
        "command: {}/{} ({})",
        preview.command.root, preview.command.name, preview.authored.title
    )?;
    writeln!(out, "risk: {}", preview.authored.risk.as_str())?;
    // A work command's statements about what it changes and reports, never checked.
    if let Some(effects) = preview.authored.effects {
        writeln!(out, "effects: {} (stated by the author)", effects.as_str())?;
    }
    if let Some(outputs) = &preview.authored.outputs {
        writeln!(out, "outputs: {outputs} (stated by the author)")?;
    }
    writeln!(out, "runner: {}", preview.resolved.runner.as_str())?;
    if let Some(flow) = &preview.flow {
        writeln!(
            out,
            "deadline: {} s for the whole flow",
            preview.resolved.timeout_seconds
        )?;
        inputs(out, &preview.inputs)?;
        steps(out, flow)?;
        gates(out, &preview.gates)?;
        confirmation(out, preview.confirmation)?;
        writeln!(
            out,
            "nothing was run; each step's child runs under its own approval, and dispatch checks every gate again"
        )?;
        return Ok(());
    }
    writeln!(
        out,
        "cwd: {}",
        preview.resolved.cwd.as_deref().unwrap_or("unresolved")
    )?;
    writeln!(
        out,
        "executable: {}",
        preview
            .resolved
            .executable
            .as_deref()
            .unwrap_or("unresolved")
    )?;
    let argv: Vec<String> = preview
        .resolved
        .argv
        .iter()
        .map(|item| match item {
            overcoil_protocol::ops::ArgvItem::Text(text) => text.clone(),
            overcoil_protocol::ops::ArgvItem::Masked(masked) => {
                format!("<{}>", masked.param.as_deref().unwrap_or("masked"))
            }
        })
        .collect();
    writeln!(out, "argv: {}", argv.join(" "))?;
    writeln!(out, "timeout: {} s", preview.resolved.timeout_seconds)?;
    inputs(out, &preview.inputs)?;
    writeln!(out, "environment:")?;
    for variable in &preview.resolved.environment {
        let detail = match (&variable.value, &variable.slot) {
            (Some(value), _) => format!(" = {value}"),
            (None, Some(slot)) => format!(" from slot {slot}"),
            (None, None) => String::new(),
        };
        writeln!(
            out,
            "  {} ({}){detail}",
            variable.name,
            variable.source.as_str()
        )?;
    }
    if !preview.unresolved.is_empty() {
        writeln!(out, "unresolved:")?;
        for fact in &preview.unresolved {
            match &fact.field {
                Some(field) => writeln!(out, "  {} {field}: {}", fact.fact.as_str(), fact.reason)?,
                None => writeln!(out, "  {}: {}", fact.fact.as_str(), fact.reason)?,
            }
        }
    }
    gates(out, &preview.gates)?;
    confirmation(out, preview.confirmation)?;
    writeln!(out, "nothing was run; dispatch checks every gate again")?;
    Ok(())
}

/// Whether the run waits for the person's Touch ID before it starts; nothing when no run is known
/// to start.
fn confirmation(
    out: &mut dyn io::Write,
    confirmation: Option<PreviewConfirmation>,
) -> io::Result<()> {
    match confirmation {
        Some(PreviewConfirmation::TouchId) => writeln!(
            out,
            "confirmation: the run waits for the person's Touch ID in the app before it starts"
        ),
        Some(PreviewConfirmation::None) => {
            writeln!(out, "confirmation: none, the run starts at once")
        }
        None => Ok(()),
    }
}

/// A value as the preview shows it: its string form, or `<masked>` for a sensitive one.
fn shown(value: &BoundValue) -> String {
    value.string_form().unwrap_or_else(|| "<masked>".to_owned())
}

fn inputs(out: &mut dyn io::Write, inputs: &BoundInputs) -> io::Result<()> {
    writeln!(out, "inputs:")?;
    for (name, value) in inputs {
        writeln!(out, "  {name} = {}", shown(value))?;
    }
    Ok(())
}

fn gates(out: &mut dyn io::Write, gates: &[GateResult]) -> io::Result<()> {
    writeln!(out, "gates:")?;
    for gate in gates {
        match &gate.code {
            Some(code) => writeln!(out, "  {}: {} ({code})", gate.gate, gate.status.as_str())?,
            None => writeln!(out, "  {}: {}", gate.gate, gate.status.as_str())?,
        }
    }
    Ok(())
}

/// One input of a step: its value when known now, or what decides it at run time.
fn step_input(input: &PreviewInput) -> String {
    match input {
        PreviewInput::Now { value } => format!("= {}", shown(value)),
        PreviewInput::RunTime { from, .. } => {
            format!("decided at run time ({})", from.as_str())
        }
    }
}

/// A flow's steps, services and scopes in written order, each with its child, what it follows,
/// the facts that change how it runs, and its inputs. A sub-flow is one step; its own steps are
/// its own preview's.
fn steps(out: &mut dyn io::Write, flow: &FlowPreview) -> io::Result<()> {
    writeln!(out, "steps:")?;
    for step in &flow.steps {
        let child = step.child.as_ref().map(|child| {
            let named = child.name.as_deref().unwrap_or(child.command_id.as_str());
            match child.kind {
                PreviewChildKind::Command => named.to_owned(),
                PreviewChildKind::Flow => format!("flow {named}"),
            }
        });
        let mut head = format!("  {} ({}", step.step, step.kind.as_str());
        if let Some(scope) = &step.scope {
            head.push_str(&format!(" in {scope}"));
        }
        head.push(')');
        if let Some(child) = child {
            head.push_str(&format!(": {child}"));
        }
        if step
            .child
            .as_ref()
            .is_some_and(|child| child.name.is_none())
        {
            head.push_str(" (no single valid file claims it)");
        }
        writeln!(out, "{head}")?;
        let mut facts = Vec::new();
        if !step.follows.is_empty() {
            facts.push(format!("after {}", step.follows.join(", ")));
        }
        if step.conditional {
            facts.push("only when its condition holds".to_owned());
        }
        if step.always {
            facts.push("clean-up step".to_owned());
        }
        if let Some(person) = step.person {
            facts.push(format!("person: {}", person.as_str()));
        }
        if let Some(fan) = &step.for_each {
            facts.push(format!(
                "for each item, at most {}, {} at once, of a list {}",
                fan.max_items,
                fan.max_parallel,
                step_input(&fan.over)
            ));
        }
        if step.poll {
            facts.push("polls".to_owned());
        }
        if step.retry {
            facts.push("retries".to_owned());
        }
        if let Some(detach) = &step.detach {
            facts.push(format!(
                "hands off: at most {} live and {} a day",
                detach.max_live, detach.max_per_day
            ));
        }
        if let Some(seconds) = step.offer_seconds {
            facts.push(format!("an offer it makes stays open {seconds} s"));
        }
        for fact in facts {
            writeln!(out, "    {fact}")?;
        }
        for (name, input) in &step.inputs {
            writeln!(out, "    {name} {}", step_input(input))?;
        }
    }
    if flow.truncated {
        writeln!(
            out,
            "  {} more left out at the preview's size bound",
            flow.omitted
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(authored: Value) -> String {
        let result = json!({
            "simulated": false,
            "command": {"id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "root": "work", "name": "mover",
                        "full_file_revision": "a".repeat(64), "executable_digest": "b".repeat(64),
                        "schema_digest": "c".repeat(64)},
            "authored": authored,
            "inputs": {"shape": {"size": 3}},
            "resolved": {"runner": "argv", "cwd": "/tmp", "executable": "/bin/sh",
                         "argv": ["/bin/sh", {"masked": true, "param": "shape"}],
                         "environment": [], "profiles": [], "timeout_seconds": 30},
            "unresolved": [{"fact": "input_file", "field": "/params/inputs/shape",
                            "reason": "The file exists only once a run does."}],
            "gates": [],
            "invocation_fingerprint": null,
            "confirmation": null
        });
        let (mut stdin, mut stdout, mut stderr) = (&b""[..], Vec::new(), Vec::new());
        let mut streams = Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        };
        render(result.as_object().unwrap(), &mut streams).unwrap();
        String::from_utf8(stdout).unwrap()
    }

    /// A flow's preview shows its deadline and each step with its child, the facts that change
    /// how it runs, an offer's lifetime among them, and its inputs, a sensitive one masked and one decided at run time by what
    /// decides it, in place of a process it doesn't start; a child no file claims is said so.
    #[test]
    fn a_flows_steps_are_shown_in_place_of_a_process() {
        let manifest = overcoil_fixtures::Manifest::load("protocol", "flows").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == "run-preview-flow")
            .unwrap();
        let mut result = case.expected().unwrap()["response"]["result"].clone();
        result["flow"]["steps"][0]["inputs"]["folder"] =
            json!({"bound": "now", "value": {"masked": true, "param": "folder"}});
        result["flow"]["steps"][3]["child"]["name"] = Value::Null;
        result["flow"]["truncated"] = json!(true);
        result["flow"]["omitted"] = json!(2);
        let (mut stdin, mut stdout, mut stderr) = (&b""[..], Vec::new(), Vec::new());
        let mut streams = Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        };
        render(result.as_object().unwrap(), &mut streams).unwrap();
        let text = String::from_utf8(stdout).unwrap();
        for line in [
            "runner: flow\n",
            "deadline: 3600 s for the whole flow\n",
            "  scan (call): list-old-files\n",
            "    folder = <masked>\n",
            "    kinds = [\"log\",\"tmp\"]\n",
            "  archive (call): archive-files\n    after scan\n    only when its condition holds\n",
            "    files decided at run time (output)\n",
            "  remove (call): remove-files\n    after archive\n    only when its condition holds\n    person: offer\n    an offer it makes stays open 86400 s\n",
            "  note (call): 4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d (no single valid file claims it)\n    after remove\n    clean-up step\n",
            "  2 more left out at the preview's size bound\n",
            "  admission: pass\n",
            "confirmation: the run waits for the person's Touch ID in the app before it starts\n",
        ] {
            assert!(text.contains(line), "{line:?} in {text}");
        }
        assert!(!text.contains("cwd:") && !text.contains("argv:"), "{text}");
    }

    /// A work command's `effects` and `outputs` are shown as the author's statements, and its
    /// `json` input's file as an unresolved fact; a version 1 command's preview has neither line.
    #[test]
    fn a_work_commands_statements_are_the_authors() {
        let text = rendered(
            json!({"title": "Mover", "risk": "low", "effects": "external",
                                   "outputs": {"type": "object"}}),
        );
        assert!(
            text.contains("effects: external (stated by the author)"),
            "{text}"
        );
        assert!(
            text.contains(r#"outputs: {"type":"object"} (stated by the author)"#),
            "{text}"
        );
        assert!(text.contains("argv: /bin/sh <shape>"), "{text}");
        assert!(
            text.contains("  input_file /params/inputs/shape: "),
            "{text}"
        );
        let plain = rendered(json!({"title": "Mover", "risk": "low"}));
        assert!(
            !plain.contains("effects:") && !plain.contains("outputs:"),
            "{plain}"
        );
        // No run is known to start, so nothing is said of a confirmation.
        assert!(!plain.contains("confirmation:"), "{plain}");
    }
}
