//! A flow's end composed from its rows (`spec/results/flows.md`): each step's settlement from its
//! instance and its latest run, the flow's state from the stops that committed and its top-level
//! steps, the result step's report from its run's stored result, and the flow's outputs and the
//! deliverables of the steps `keep` names from what their runs reported for the flow. The engine's `flow_result` decides the shapes and the
//! rules; this reads the rows they take.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde_json::{Map, Value};

use overcoil_engine::deliverable;
use overcoil_engine::flow_result::{
    self, FlowResult, Reported, Settled, Settlement, Stop, TopLevel,
};
use overcoil_engine::result::{Deliverable, Link, ResultFile, ResultStatus};
use overcoil_store::flows::{
    ComposedFlow, Instance, InstanceRow, KeptArtifact, Settlement as Row, StepRunRow,
};

use super::control;
use super::plan::{Plan, PlanStep};

/// What composing reads of one step run.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RunFacts {
    /// The state the run ended in.
    pub state: String,
    /// The routine's task status, from a valid result file.
    pub result_status: Option<String>,
    /// The bound inputs, each sensitive value masked, as the run records them.
    pub inputs_json: String,
    /// What the run reported, when it left a valid result, or for a sub-flow's run its flow
    /// result.
    pub result: Option<Report>,
}

/// The summary and links a step run reported: its normalized result's, or for a sub-flow's run
/// those of its flow result (`spec/results/flows.md`, the flow's task outcome).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Report {
    pub summary: String,
    pub links: Vec<Link>,
}

impl From<&ResultFile> for Report {
    fn from(result: &ResultFile) -> Self {
        Self {
            summary: result.summary.clone(),
            links: result.links.clone().unwrap_or_default(),
        }
    }
}

impl From<&FlowResult> for Report {
    fn from(result: &FlowResult) -> Self {
        Self {
            summary: result.summary.clone(),
            links: result.links.clone(),
        }
    }
}

/// The accepted outputs a step run reported for its flow, which its finish recorded whatever its
/// command's retention (`spec/storage/transactions.md`, step.finish); none when it has none.
pub(crate) fn reported_outputs(run: &StepRunRow) -> Option<Map<String, Value>> {
    serde_json::from_str(run.outputs_json.as_deref()?).ok()
}

/// The deliverables a step run reported for its flow, as its result wrote them; none before its
/// result was read.
pub(crate) fn reported_deliverables(run: &StepRunRow) -> Vec<Deliverable> {
    run.deliverables_json
        .as_deref()
        .and_then(|json| serde_json::from_str(json).ok())
        .unwrap_or_default()
}

fn status(text: Option<&str>) -> Option<ResultStatus> {
    ResultStatus::ALL
        .iter()
        .copied()
        .find(|status| Some(status.as_str()) == text)
}

/// The settlement a row records, as the flow result writes it.
fn settled(row: Row) -> Settled {
    match row {
        Row::Ran { .. } => Settled::Ran,
        Row::Skipped(_) => Settled::Skipped,
        Row::Offered(_) => Settled::Offered,
        Row::HandedOff => Settled::HandedOff,
        Row::Refused(_) => Settled::Refused,
    }
}

/// The latest run of `instance` that isn't detached, with what composing reads of it.
fn latest<'a>(
    instance: &Instance,
    step_runs: &'a [StepRunRow],
    runs: &'a HashMap<String, RunFacts>,
) -> Option<(&'a StepRunRow, &'a RunFacts)> {
    step_runs
        .iter()
        .rev()
        .find(|run| run.instance == *instance && !run.detached())
        .and_then(|run| runs.get(&run.run_id).map(|facts| (run, facts)))
}

/// The inputs of the offer each instance made, as the flow result records them: each sensitive
/// one masked.
pub(crate) type Offered = HashMap<Instance, Value>;

/// The run `instance` handed off, with what composing reads of it.
fn handed_off<'a>(
    instance: &Instance,
    step_runs: &'a [StepRunRow],
    runs: &'a HashMap<String, RunFacts>,
) -> Option<&'a RunFacts> {
    step_runs
        .iter()
        .find(|run| run.instance == *instance && run.detached())
        .and_then(|run| runs.get(&run.run_id))
}

/// How one instance settled, with its latest run's state, task status and inputs when it ran,
/// the inputs of the run it handed off or of the offer it made, and the run it ran.
fn settlement_of<'a>(
    row: &InstanceRow,
    step_runs: &'a [StepRunRow],
    runs: &'a HashMap<String, RunFacts>,
    offered: &Offered,
) -> (Settlement, Option<(&'a StepRunRow, &'a RunFacts)>) {
    let ran = matches!(row.settlement, Some(Row::Ran { .. }));
    let run = latest(&row.instance, step_runs, runs).filter(|_| ran);
    let facts = run.map(|(_, facts)| facts);
    let inputs_of = |run: &RunFacts| serde_json::from_str::<Value>(&run.inputs_json).ok();
    // A flow case's offering or detached step reports the inputs it bound, under its played ID.
    let played = || runs.get(&super::play::run_id_of(row));
    // A hand-off records what it bound for its child, and nothing of what the run then did; an
    // offer records the inputs it holds.
    let inputs = match row.settlement {
        Some(Row::HandedOff) => handed_off(&row.instance, step_runs, runs)
            .or_else(played)
            .and_then(inputs_of),
        Some(Row::Offered(_)) => offered
            .get(&row.instance)
            .cloned()
            .or_else(|| played().and_then(inputs_of)),
        _ => facts.and_then(inputs_of),
    }
    .filter(|inputs| !inputs.is_null());
    let settlement = match row.settlement {
        Some(settlement) => Settlement {
            settled: settled(settlement),
            failed: settlement.failed(),
            run_state: facts.map(|run| run.state.clone()),
            task_status: facts.and_then(|run| status(run.result_status.as_deref())),
            inputs,
            items: None,
        },
        None => never_settled(),
    };
    (settlement, run)
}

/// A step that never began, which the flow's end records as skipped.
fn never_settled() -> Settlement {
    Settlement {
        settled: Settled::Skipped,
        failed: false,
        run_state: None,
        task_status: None,
        inputs: None,
        items: None,
    }
}

/// How the instance of `step` at the items path `at` settled, with the latest run of each of its
/// instances there that ran: a fan-out step's row as a whole holding each item's settlement in
/// item order once it ran, or its one instance; a step with no row there never began. An instance
/// that made an offer records the inputs `offered` holds for it.
fn settled_at<'a>(
    step: &PlanStep,
    at: &[u16],
    instances: &[InstanceRow],
    step_runs: &'a [StepRunRow],
    runs: &'a HashMap<String, RunFacts>,
    offered: &Offered,
) -> (Settlement, Vec<(&'a StepRunRow, &'a RunFacts)>) {
    let Some(row) = control::row_at(instances, &step.name, at) else {
        return (never_settled(), Vec::new());
    };
    if step.for_each.is_none() {
        let (settlement, run) = settlement_of(row, step_runs, runs, offered);
        return (settlement, run.into_iter().collect());
    }
    let items = control::items_at(instances, &step.name, at);
    let read = matches!(row.settlement, Some(Row::Ran { .. }));
    let mut ran_runs = Vec::new();
    let mut settled_items = Vec::new();
    for item in items {
        let (settlement, run) = settlement_of(item, step_runs, runs, offered);
        ran_runs.extend(run);
        settled_items.push(settlement);
    }
    let (settlement, _) = settlement_of(row, step_runs, runs, offered);
    if !read {
        return (settlement, ran_runs);
    }
    let settlement = Settlement {
        settled: Settled::Ran,
        failed: settlement.failed || settled_items.iter().any(|item| item.failed),
        items: Some(settled_items),
        ..settlement
    };
    (settlement, ran_runs)
}

/// The deliverables of a step run that name a path inside its artifact directory, as the
/// artifact rows name it.
fn kept_of(run: &StepRunRow) -> Vec<KeptArtifact> {
    reported_deliverables(run)
        .into_iter()
        .filter_map(|delivered| deliverable::locate(&delivered.path, Path::new(""), &[]).ok())
        .map(|located| KeptArtifact {
            run_id: run.run_id.clone(),
            path: located.path.to_string_lossy().into_owned(),
        })
        .collect()
}

/// The flow's end, composed: every step, service and scope of `plan` settled as its instance
/// did, a fan-out step with each item's settlement, a step that never began skipped, with
/// `stops` the stops that committed while it ran, and `offered` the inputs of the offers its
/// steps made. A service or an inner step of a fan-out scope fans out relative to the flow block:
/// once the scope's list was read, which wrote a row for each of the scope's items, it `ran`,
/// holding one settlement per scope item in item order, each with its own items when it fans out
/// too, and failed when one of them did
/// (`spec/results/flows.md`, how a step settles). The flow's state reads its top-level list.
pub(crate) fn compose(
    plan: &Plan,
    instances: &[InstanceRow],
    step_runs: &[StepRunRow],
    runs: &HashMap<String, RunFacts>,
    offered: &Offered,
    stops: &[Stop],
) -> ComposedFlow {
    let mut steps = BTreeMap::new();
    let mut top_level = Vec::with_capacity(plan.steps.len());
    // The latest run of each step that ran and doesn't fan out relative to the flow block, with
    // its row; for a step that does, each of its instances' that ran, in item order.
    let mut latest: HashMap<&str, (&StepRunRow, &RunFacts)> = HashMap::new();
    let mut items_latest: HashMap<&str, Vec<&StepRunRow>> = HashMap::new();
    for step in &plan.steps {
        let fan_out_scope = plan.scope_of(step).filter(|scope| scope.for_each.is_some());
        let settlement = match fan_out_scope {
            Some(scope) => {
                let scope_items = control::scope_items(instances, scope);
                let read = !scope_items.is_empty()
                    || control::row_of(instances, &scope.name)
                        .is_some_and(|row| matches!(row.settlement, Some(Row::Ran { .. })));
                let ran_runs = items_latest.entry(step.name.as_str()).or_default();
                let mut settled_items = Vec::new();
                for at in scope_items {
                    let (settlement, ran) =
                        settled_at(step, &at, instances, step_runs, runs, offered);
                    ran_runs.extend(ran.into_iter().map(|(run, _)| run));
                    settled_items.push(settlement);
                }
                if read {
                    Settlement {
                        settled: Settled::Ran,
                        failed: settled_items.iter().any(|item| item.failed),
                        run_state: None,
                        task_status: None,
                        inputs: None,
                        items: Some(settled_items),
                    }
                } else {
                    never_settled()
                }
            }
            None => {
                let (settlement, ran) = settled_at(step, &[], instances, step_runs, runs, offered);
                if step.for_each.is_some() {
                    items_latest
                        .entry(step.name.as_str())
                        .or_default()
                        .extend(ran.into_iter().map(|(run, _)| run));
                } else if let Some(run) = ran.into_iter().next() {
                    latest.insert(step.name.as_str(), run);
                }
                settlement
            }
        };
        // A failure inside a scope fails the scope, which the top-level list counts.
        if step.scope.is_none() {
            top_level.push(TopLevel {
                failed: settlement.failed,
                on_failure: step.on_failure,
            });
        }
        steps.insert(step.name.clone(), settlement);
    }
    // The first result step that ran gives the task status and links; every one that ran adds
    // its summary, in `result`'s order.
    let ran: Vec<(&String, &RunFacts)> = plan
        .result
        .iter()
        .filter_map(|name| latest.get(name.as_str()).map(|(_, run)| (name, *run)))
        .collect();
    let reported = ran.first().map(|(name, run)| {
        let result = run.result.as_ref();
        Reported {
            step: (*name).clone(),
            task_status: status(run.result_status.as_deref()),
            summary: flow_result::join_summaries(ran.iter().map(|(_, run)| {
                run.result
                    .as_ref()
                    .map_or("", |result| result.summary.as_str())
            })),
            links: result
                .map(|result| result.links.clone())
                .unwrap_or_default(),
        }
    });
    // The flow's outputs, once every one it declares is available: its step ran and the value
    // is at its pointer in the outputs that run had accepted; or, collected from a fan-out's
    // items, the values found at the pointer, always available.
    let outputs: Option<Map<String, Value>> = plan
        .outputs
        .iter()
        .map(|output| {
            let value = if output.collect {
                Value::Array(
                    items_latest
                        .get(output.step.as_str())
                        .into_iter()
                        .flatten()
                        .filter_map(|run| {
                            Value::Object(reported_outputs(run)?)
                                .pointer(&output.pointer)
                                .cloned()
                        })
                        .collect(),
                )
            } else {
                let (run, _) = latest.get(output.step.as_str())?;
                Value::Object(reported_outputs(run)?)
                    .pointer(&output.pointer)
                    .cloned()?
            };
            Some((output.name.clone(), value))
        })
        .collect();
    // What `keep` keeps: each deliverable of a kept step's latest run, or of each of a kept
    // fan-out's items' latest runs, that names a path inside its artifact directory.
    let kept = plan
        .keep
        .iter()
        .flat_map(|name| {
            let runs: Vec<&StepRunRow> = match items_latest.get(name.as_str()) {
                Some(items) => items.clone(),
                None => latest
                    .get(name.as_str())
                    .map(|(run, _)| *run)
                    .into_iter()
                    .collect(),
            };
            runs.into_iter().flat_map(kept_of).collect::<Vec<_>>()
        })
        .collect();
    // A kept `flow` step keeps what its sub-flow kept when it ended, of each of its items' latest
    // runs for a fan-out (`spec/results/flows.md`, artifacts and keep).
    let kept_flows = plan
        .keep
        .iter()
        .filter(|name| plan.step(name).is_some_and(|step| step.sub_flow))
        .flat_map(|name| match items_latest.get(name.as_str()) {
            Some(items) => items.iter().map(|run| run.run_id.clone()).collect(),
            None => latest
                .get(name.as_str())
                .map(|(run, _)| run.run_id.clone())
                .into_iter()
                .collect::<Vec<_>>(),
        })
        .collect();
    let outputs_accepted = (!plan.outputs.is_empty()).then_some(outputs.is_some());
    let state = flow_result::state(stops, &top_level);
    let result = flow_result::compose(
        state,
        reported,
        !plan.outputs.is_empty(),
        outputs.filter(|_| !plan.outputs.is_empty()),
        steps,
    );
    ComposedFlow {
        result_json: serde_json::to_string(&result).unwrap_or_else(|_| "null".to_owned()),
        result_status: result.task_status.map(|status| status.as_str().to_owned()),
        outputs_accepted,
        continued_past_failure: result.continued_past_failure,
        kept,
        kept_flows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::plan::{Binding, FanOut, PlanOutput, PlanStep};
    use overcoil_format::v2::OnFailure;
    use overcoil_store::flows::{Instance, Lane, OfferReason, SkipReason};

    fn plan() -> Plan {
        let step = |name: &str, on_failure| PlanStep {
            bindings: vec![("word".to_owned(), Binding::Literal(Value::from("hi")))],
            on_failure,
            ..PlanStep::new(name, "c")
        };
        Plan {
            steps: vec![
                step("fetch", OnFailure::Continue),
                step("report", OnFailure::Stop),
                step("tidy", OnFailure::Stop),
            ],
            result: vec!["tidy".to_owned(), "report".to_owned()],
            ..Plan::default()
        }
    }

    fn instance(step: &str, settlement: Row) -> InstanceRow {
        InstanceRow {
            instance: Instance::new("run_f", step, &[]),
            lane: Lane::Settled,
            parked_on: None,
            parked_at: None,
            until: None,
            active_run_id: None,
            lease_wait_at: None,
            settlement: Some(settlement),
            duplicate_of_run_id: None,
            duplicate_of_offer_id: None,
            began_at: Some(1),
            settled_at: Some(2),
        }
    }

    fn step_run(run_id: &str, step: &str) -> StepRunRow {
        StepRunRow {
            run_id: run_id.to_owned(),
            instance: Instance::new("run_f", step, &[]),
            attempt: 1,
            claim: 1,
            dedupe_key: None,
            stopped_by: None,
            ready_at: None,
            ready_json: None,
            outputs_json: None,
            deliverables_json: None,
        }
    }

    /// A handed-off step records the inputs it bound for its child and nothing of what the run
    /// then did, and never fails; one offered over a cap records its offer's inputs, each
    /// sensitive one masked; a deduplicated one records none.
    #[test]
    fn a_hand_off_records_its_inputs_and_not_its_run() {
        let plan = Plan {
            steps: vec![
                PlanStep::new("hand", "c"),
                PlanStep::new("over", "c"),
                PlanStep::new("again", "c"),
            ],
            ..Plan::default()
        };
        let offer_inputs = serde_json::json!({
            "word": "issue-2",
            "token": {"masked": true, "param": "token"}
        });
        let offered: Offered = [(Instance::new("run_f", "over", &[]), offer_inputs.clone())]
            .into_iter()
            .collect();
        let runs: HashMap<String, RunFacts> = [(
            "run_d".to_owned(),
            RunFacts {
                state: "failed".to_owned(),
                result_status: Some("failed".to_owned()),
                inputs_json: r#"{"word":"issue-1"}"#.to_owned(),
                result: None,
            },
        )]
        .into_iter()
        .collect();
        let detached = StepRunRow {
            dedupe_key: Some(r#""issue-1""#.to_owned()),
            ..step_run("run_d", "hand")
        };
        let composed = compose(
            &plan,
            &[
                instance("hand", Row::HandedOff),
                instance("over", Row::Offered(OfferReason::LiveCap)),
                instance("again", Row::Skipped(SkipReason::Deduplicated)),
            ],
            &[detached],
            &runs,
            &offered,
            &[],
        );
        let flow: Value = serde_json::from_str(&composed.result_json).unwrap();
        assert_eq!(
            flow["steps"]["hand"],
            serde_json::json!({
                "settled": "handed_off",
                "failed": false,
                "run_state": null,
                "task_status": null,
                "inputs": {"word": "issue-1"},
                "items": null
            })
        );
        assert_eq!(
            flow["steps"]["over"],
            serde_json::json!({
                "settled": "offered",
                "failed": false,
                "run_state": null,
                "task_status": null,
                "inputs": offer_inputs,
                "items": null
            })
        );
        assert_eq!(flow["steps"]["again"]["settled"], "skipped");
        assert_eq!(flow["steps"]["again"]["inputs"], Value::Null);
        assert_eq!(flow["state"], "succeeded");
        assert!(composed.kept.is_empty());
    }

    #[test]
    fn the_result_step_is_the_first_named_that_ran() {
        let runs: HashMap<String, RunFacts> = [
            (
                "run_a".to_owned(),
                RunFacts {
                    state: "failed".to_owned(),
                    result_status: None,
                    inputs_json: r#"{"word":"hi"}"#.to_owned(),
                    result: None,
                },
            ),
            (
                "run_b".to_owned(),
                RunFacts {
                    state: "succeeded".to_owned(),
                    result_status: Some("incomplete".to_owned()),
                    inputs_json: r#"{"word":"hi"}"#.to_owned(),
                    result: serde_json::from_value::<ResultFile>(serde_json::json!({
                        "overcoil_result": 1, "status": "incomplete", "summary": "Half done"
                    }))
                    .ok()
                    .as_ref()
                    .map(Report::from),
                },
            ),
        ]
        .into_iter()
        .collect();
        let composed = compose(
            &plan(),
            &[
                instance("fetch", Row::Ran { failed: true }),
                instance("report", Row::Ran { failed: false }),
            ],
            &[step_run("run_a", "fetch"), step_run("run_b", "report")],
            &runs,
            &Offered::new(),
            &[],
        );
        let result: Value = serde_json::from_str(&composed.result_json).unwrap();
        assert_eq!(result["state"], "succeeded");
        assert!(composed.continued_past_failure);
        assert_eq!(result["result_step"], "report");
        assert_eq!(result["summary"], "Half done");
        assert_eq!(composed.result_status.as_deref(), Some("incomplete"));
        assert_eq!(
            composed.outputs_accepted, None,
            "the flow declares no outputs"
        );
        assert_eq!(result["steps"]["fetch"]["run_state"], "failed");
        assert_eq!(result["steps"]["tidy"]["settled"], "skipped");
        assert_eq!(result["steps"]["tidy"]["inputs"], Value::Null);

        let stopped = compose(
            &plan(),
            &[
                instance("fetch", Row::Ran { failed: false }),
                instance("report", Row::Skipped(SkipReason::FlowStopped)),
            ],
            &[step_run("run_b", "fetch")],
            &runs,
            &Offered::new(),
            &[Stop::Other],
        );
        let result: Value = serde_json::from_str(&stopped.result_json).unwrap();
        assert_eq!(result["state"], "cancelled");
        assert_eq!(result["result_step"], Value::Null);
        assert_eq!(stopped.result_status, None);
    }
    /// Every result step that ran adds its summary, in `result`'s order, and one that left no
    /// valid result adds nothing; the first that ran still gives the task status and links.
    #[test]
    fn the_summary_joins_every_result_step_that_ran() {
        let facts = |status: &str, summary: Option<&str>| RunFacts {
            state: "succeeded".to_owned(),
            result_status: Some(status.to_owned()),
            inputs_json: r#"{"word":"hi"}"#.to_owned(),
            result: summary.map(|summary| Report {
                summary: summary.to_owned(),
                links: Vec::new(),
            }),
        };
        let runs: HashMap<String, RunFacts> = [
            ("run_a".to_owned(), facts("complete", None)),
            (
                "run_b".to_owned(),
                facts("incomplete", Some("Pruned 2 worktrees")),
            ),
            (
                "run_c".to_owned(),
                facts("complete", Some("Removed 3 caches")),
            ),
        ]
        .into_iter()
        .collect();
        let plan = Plan {
            result: vec!["tidy".to_owned(), "fetch".to_owned(), "report".to_owned()],
            ..plan()
        };
        let composed = compose(
            &plan,
            &[
                instance("fetch", Row::Ran { failed: false }),
                instance("report", Row::Ran { failed: false }),
                instance("tidy", Row::Ran { failed: false }),
            ],
            &[
                step_run("run_a", "fetch"),
                step_run("run_b", "report"),
                step_run("run_c", "tidy"),
            ],
            &runs,
            &Offered::new(),
            &[],
        );
        let result: Value = serde_json::from_str(&composed.result_json).unwrap();
        assert_eq!(result["result_step"], "tidy");
        assert_eq!(
            result["summary"],
            "Removed 3 caches \u{b7} Pruned 2 worktrees"
        );
        assert_eq!(composed.result_status.as_deref(), Some("complete"));
    }

    /// What composing reads of a run that ran, which keeps metadata only, so it has no stored
    /// result: the flow's outputs and `keep` read what it reported for its flow.
    #[test]
    fn the_flows_outputs_and_what_keep_keeps_come_from_the_runs_that_ran() {
        let facts = RunFacts {
            state: "succeeded".to_owned(),
            result_status: Some("complete".to_owned()),
            inputs_json: "{}".to_owned(),
            result: None,
        };
        let reporting = |run_id: &str, step: &str, outputs: Option<Value>| StepRunRow {
            outputs_json: outputs.map(|outputs| outputs.to_string()),
            deliverables_json: Some(
                serde_json::json!([
                    {"path": "./out/../report.md", "label": "report"},
                    {"path": "/elsewhere/file.txt", "label": "outside"},
                ])
                .to_string(),
            ),
            ..step_run(run_id, step)
        };
        let runs: HashMap<String, RunFacts> = [
            ("run_a".to_owned(), facts.clone()),
            ("run_b".to_owned(), facts),
        ]
        .into_iter()
        .collect();
        let with_outputs = |step_runs: &[StepRunRow]| {
            let plan = Plan {
                outputs: vec![PlanOutput {
                    name: "count".to_owned(),
                    step: "report".to_owned(),
                    pointer: "/count".to_owned(),
                    collect: false,
                }],
                keep: vec!["report".to_owned(), "tidy".to_owned()],
                ..plan()
            };
            compose(
                &plan,
                &[
                    instance("fetch", Row::Ran { failed: false }),
                    instance("report", Row::Ran { failed: false }),
                    instance("tidy", Row::Skipped(SkipReason::StoppedByFailure)),
                ],
                step_runs,
                &runs,
                &Offered::new(),
                &[],
            )
        };
        let composed = with_outputs(&[
            reporting("run_a", "fetch", Some(serde_json::json!({"count": 1}))),
            reporting("run_b", "report", Some(serde_json::json!({"count": 2}))),
        ]);
        let flow: Value = serde_json::from_str(&composed.result_json).unwrap();
        assert_eq!(flow["outputs"], serde_json::json!({"count": 2}));
        assert_eq!(composed.result_status.as_deref(), Some("complete"));
        assert_eq!(composed.outputs_accepted, Some(true));
        // Only the kept step's deliverable inside its artifact directory, by its path there.
        assert_eq!(
            composed.kept,
            [KeptArtifact {
                run_id: "run_b".to_owned(),
                path: "report.md".to_owned()
            }]
        );

        // An output that isn't available leaves the flow's outputs null and fails its task.
        let composed = with_outputs(&[
            reporting("run_a", "fetch", Some(serde_json::json!({"count": 1}))),
            reporting("run_b", "report", None),
        ]);
        let flow: Value = serde_json::from_str(&composed.result_json).unwrap();
        assert_eq!(flow["outputs"], Value::Null);
        assert_eq!(composed.result_status.as_deref(), Some("failed"));
        assert_eq!(composed.outputs_accepted, Some(false));
    }

    /// A fan-out step reports each item's settlement in item order, its row's own run state
    /// null; the flow collects its items' outputs and `keep` keeps every item's deliverables.
    #[test]
    fn a_fan_out_step_reports_its_items_and_collects_their_outputs() {
        let plan = Plan {
            steps: vec![PlanStep {
                for_each: Some(FanOut {
                    over: Binding::Literal(serde_json::json!(["a", "b", "c"])),
                    item: "word".to_owned(),
                    max_items: 3,
                    max_parallel: 1,
                }),
                ..PlanStep::new("each", "c")
            }],
            outputs: vec![PlanOutput {
                name: "said".to_owned(),
                step: "each".to_owned(),
                pointer: "/said".to_owned(),
                collect: true,
            }],
            keep: vec!["each".to_owned()],
            ..Plan::default()
        };
        let item = |items: &[u16], settlement: Row| InstanceRow {
            instance: Instance::new("run_f", "each", items),
            ..instance("each", settlement)
        };
        let item_run = |run_id: &str, index: u16, said: Option<&str>| StepRunRow {
            instance: Instance::new("run_f", "each", &[index]),
            outputs_json: said.map(|said| serde_json::json!({"said": said}).to_string()),
            deliverables_json: Some(
                serde_json::json!([{"path": format!("{run_id}.md"), "label": "page"}]).to_string(),
            ),
            ..step_run(run_id, "each")
        };
        let facts = |state: &str| RunFacts {
            state: state.to_owned(),
            result_status: Some("complete".to_owned()),
            inputs_json: r#"{"word":"a"}"#.to_owned(),
            result: None,
        };
        let runs: HashMap<String, RunFacts> = [
            ("run_0".to_owned(), facts("succeeded")),
            ("run_1".to_owned(), facts("failed")),
        ]
        .into_iter()
        .collect();
        let composed = compose(
            &plan,
            &[
                item(&[], Row::Ran { failed: true }),
                item(&[1], Row::Ran { failed: true }),
                item(&[0], Row::Ran { failed: false }),
                item(&[2], Row::Skipped(SkipReason::StoppedByFailure)),
            ],
            &[item_run("run_0", 0, Some("a")), item_run("run_1", 1, None)],
            &runs,
            &Offered::new(),
            &[],
        );
        let result: Value = serde_json::from_str(&composed.result_json).unwrap();
        let each = &result["steps"]["each"];
        assert_eq!(each["settled"], "ran");
        assert_eq!(each["failed"], true);
        assert_eq!(each["run_state"], Value::Null);
        assert_eq!(each["inputs"], Value::Null);
        let items = each["items"].as_array().unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| (item["settled"].clone(), item["run_state"].clone()))
                .collect::<Vec<_>>(),
            [
                (Value::from("ran"), Value::from("succeeded")),
                (Value::from("ran"), Value::from("failed")),
                (Value::from("skipped"), Value::Null),
            ]
        );
        assert_eq!(items[0]["inputs"], serde_json::json!({"word": "a"}));
        assert_eq!(result["state"], "failed");
        // The item whose outputs weren't accepted is left out of the collection.
        assert_eq!(result["outputs"], serde_json::json!({"said": ["a"]}));
        assert_eq!(composed.outputs_accepted, Some(true));
        assert_eq!(
            composed.kept,
            [
                KeptArtifact {
                    run_id: "run_0".to_owned(),
                    path: "run_0.md".to_owned()
                },
                KeptArtifact {
                    run_id: "run_1".to_owned(),
                    path: "run_1.md".to_owned()
                },
            ]
        );
    }

    /// A service and an inner step of a fan-out scope fan out relative to the flow block: each
    /// reports one settlement per scope item, an inner fan-out's holding its own items, and fails
    /// when one of them did; the flow collects an inner step's outputs from each scope item and
    /// `keep` keeps each one's deliverables. Before the scope's list was read, its members never
    /// began.
    #[test]
    fn a_fan_out_scopes_members_report_each_scope_item() {
        let fan = |item: &str| FanOut {
            over: Binding::Literal(serde_json::json!(["a", "b"])),
            item: item.to_owned(),
            max_items: 2,
            max_parallel: 1,
        };
        let inner = |name: &str| PlanStep {
            scope: Some("splits".to_owned()),
            ..PlanStep::new(name, "c")
        };
        let plan = Plan {
            steps: vec![
                PlanStep {
                    kind: crate::flows::plan::PlanKind::Scope,
                    for_each: Some(fan("split")),
                    ..PlanStep::new("splits", "")
                },
                PlanStep {
                    for_each: Some(fan("case")),
                    ..inner("check")
                },
                inner("sum"),
            ],
            outputs: vec![PlanOutput {
                name: "reports".to_owned(),
                step: "sum".to_owned(),
                pointer: "/report".to_owned(),
                collect: true,
            }],
            keep: vec!["sum".to_owned()],
            ..Plan::default()
        };
        let at = |step: &str, items: &[u16], settlement: Row| InstanceRow {
            instance: Instance::new("run_f", step, items),
            ..instance(step, settlement)
        };
        let ok = Row::Ran { failed: false };
        let bad = Row::Ran { failed: true };
        let instances = [
            at("splits", &[], bad),
            at("splits", &[0], ok),
            at("splits", &[1], bad),
            at("check", &[0], ok),
            at("check", &[0, 0], ok),
            at("check", &[1], bad),
            at("check", &[1, 0], bad),
            at("sum", &[0], ok),
            at("sum", &[1], Row::Skipped(SkipReason::StoppedByFailure)),
        ];
        let run_at = |run_id: &str, step: &str, items: &[u16], report: Option<&str>| StepRunRow {
            instance: Instance::new("run_f", step, items),
            outputs_json: report.map(|report| serde_json::json!({"report": report}).to_string()),
            deliverables_json: Some(
                serde_json::json!([{"path": format!("{run_id}.md"), "label": "report"}])
                    .to_string(),
            ),
            ..step_run(run_id, step)
        };
        let facts = |state: &str| RunFacts {
            state: state.to_owned(),
            result_status: Some("complete".to_owned()),
            inputs_json: "{}".to_owned(),
            result: None,
        };
        let runs: HashMap<String, RunFacts> = [
            ("run_c0".to_owned(), facts("succeeded")),
            ("run_c1".to_owned(), facts("failed")),
            ("run_s0".to_owned(), facts("succeeded")),
        ]
        .into_iter()
        .collect();
        let step_runs = [
            run_at("run_c0", "check", &[0, 0], None),
            run_at("run_c1", "check", &[1, 0], None),
            run_at("run_s0", "sum", &[0], Some("a")),
        ];
        let composed = compose(&plan, &instances, &step_runs, &runs, &Offered::new(), &[]);
        let result: Value = serde_json::from_str(&composed.result_json).unwrap();
        let sum = &result["steps"]["sum"];
        assert_eq!(
            (&sum["settled"], &sum["failed"], &sum["run_state"]),
            (&Value::from("ran"), &Value::from(false), &Value::Null)
        );
        let sum_items = sum["items"].as_array().unwrap();
        assert_eq!(sum_items[0]["run_state"], "succeeded");
        assert_eq!(sum_items[1]["settled"], "skipped");
        assert_eq!(sum_items[1]["items"], Value::Null);
        let check = &result["steps"]["check"];
        assert_eq!(check["failed"], true);
        assert_eq!(
            check["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| (
                    item["failed"].clone(),
                    item["items"][0]["run_state"].clone()
                ))
                .collect::<Vec<_>>(),
            [
                (Value::from(false), Value::from("succeeded")),
                (Value::from(true), Value::from("failed")),
            ]
        );
        assert_eq!(
            result["steps"]["splits"]["items"].as_array().unwrap().len(),
            2
        );
        assert_eq!(result["outputs"], serde_json::json!({"reports": ["a"]}));
        assert_eq!(
            composed.kept,
            [KeptArtifact {
                run_id: "run_s0".to_owned(),
                path: "run_s0.md".to_owned()
            }]
        );
        assert_eq!(result["state"], "failed");

        let unread = compose(
            &plan,
            &[at("splits", &[], Row::Skipped(SkipReason::Condition))],
            &[],
            &runs,
            &Offered::new(),
            &[],
        );
        let result: Value = serde_json::from_str(&unread.result_json).unwrap();
        assert_eq!(result["steps"]["sum"]["settled"], "skipped");
        assert_eq!(result["steps"]["sum"]["items"], Value::Null);
        assert_eq!(result["outputs"], serde_json::json!({"reports": []}));
    }

    /// An inner step of a fan-out scope that made an offer records, in each scope item, the
    /// inputs of the offer that item made, and so does each item of an inner fan-out; an item
    /// that made none records no inputs.
    #[test]
    fn each_scope_item_records_the_inputs_its_offer_holds() {
        let fan = |item: &str| FanOut {
            over: Binding::Literal(serde_json::json!(["a", "b"])),
            item: item.to_owned(),
            max_items: 2,
            max_parallel: 1,
        };
        let inner = |name: &str| PlanStep {
            scope: Some("sites".to_owned()),
            ..PlanStep::new(name, "c")
        };
        let plan = Plan {
            steps: vec![
                PlanStep {
                    kind: crate::flows::plan::PlanKind::Scope,
                    for_each: Some(fan("site")),
                    ..PlanStep::new("sites", "")
                },
                inner("ask"),
                PlanStep {
                    for_each: Some(fan("case")),
                    ..inner("each")
                },
            ],
            ..Plan::default()
        };
        let at = |step: &str, items: &[u16], settlement: Row| InstanceRow {
            instance: Instance::new("run_f", step, items),
            ..instance(step, settlement)
        };
        let ok = Row::Ran { failed: false };
        let offer = Row::Offered(OfferReason::PersonOffer);
        let over_cap = Row::Offered(OfferReason::LiveCap);
        let instances = [
            at("sites", &[], ok),
            at("sites", &[0], ok),
            at("sites", &[1], ok),
            at("ask", &[0], offer),
            at("ask", &[1], over_cap),
            at("each", &[0], ok),
            at("each", &[0, 0], offer),
            at("each", &[0, 1], Row::Skipped(SkipReason::Deduplicated)),
            at("each", &[1], ok),
            at("each", &[1, 0], offer),
            at("each", &[1, 1], offer),
        ];
        let inputs = |site: &str, case: Option<&str>| match case {
            Some(case) => serde_json::json!({"site": site, "case": case}),
            None => serde_json::json!({"site": site}),
        };
        let offered: Offered = [
            (&[0][..], "ask", inputs("a", None)),
            (&[1][..], "ask", inputs("b", None)),
            (&[0, 0][..], "each", inputs("a", Some("a"))),
            (&[1, 0][..], "each", inputs("b", Some("a"))),
            (&[1, 1][..], "each", inputs("b", Some("b"))),
        ]
        .into_iter()
        .map(|(items, step, inputs)| (Instance::new("run_f", step, items), inputs))
        .collect();
        let composed = compose(&plan, &instances, &[], &HashMap::new(), &offered, &[]);
        let result: Value = serde_json::from_str(&composed.result_json).unwrap();
        let ask = &result["steps"]["ask"]["items"];
        assert_eq!(
            (&ask[0]["settled"], &ask[0]["inputs"]),
            (&Value::from("offered"), &inputs("a", None))
        );
        assert_eq!(
            (&ask[1]["settled"], &ask[1]["inputs"]),
            (&Value::from("offered"), &inputs("b", None))
        );
        let each = &result["steps"]["each"]["items"];
        assert_eq!(each[0]["items"][0]["inputs"], inputs("a", Some("a")));
        assert_eq!(each[0]["items"][1]["settled"], "skipped");
        assert_eq!(each[0]["items"][1]["inputs"], Value::Null);
        assert_eq!(each[1]["items"][0]["inputs"], inputs("b", Some("a")));
        assert_eq!(each[1]["items"][1]["inputs"], inputs("b", Some("b")));
        assert_eq!(result["state"], "succeeded");
    }
}
