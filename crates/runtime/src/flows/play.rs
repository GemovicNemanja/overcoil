//! A flow case's run (`spec/results/verification.md`, a flow case): the flow's own run passes
//! its boundary like any verification run, and then its steps are played rather than run. Each
//! step settles as the flow's rules make it settle, with its child's run ending as the case's
//! stub for it says; no step run is requested, so no gate, confirmation, slot, process or
//! artifact exists for one, and its rows settle with no run (`spec/protocol/operations.md`,
//! `run.steps`).
//!
//! A service's played run is ready with its stub's readiness value, or never ready without one,
//! and each scope item's leases are the lowest integers of their ranges, as though nothing else
//! held one: the play takes no lease. A step that fans out, itself or through the fan-out scope
//! around it, plays one run of its stub's list per instance, in the order [`index_of`] counts. A
//! `flow` step is played as any call step, its stub standing for its sub-flow's report, so the
//! sub-flow never runs. An offering step settles offered and makes no offer, and a detached step
//! settles handed off once its inputs and key bound, handing nothing off and taking no key, so no
//! deduplication or cap applies; one with `person: offer` is an offering step.
//!
//! What a played run reported is never stored: it is read again from the case at every
//! evaluation. The verification holds the case and its folder for its life, and after a restart
//! reads them again from the examples folder while its revision is unchanged; a restart that
//! finds it changed stops the flow as a cancellation does. So does a step that fans out to an
//! item its stub's list doesn't cover, which the verification's record reports as
//! `example_stub_missing`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value};

use overcoil_engine::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};
use overcoil_engine::example::{Assertion, ChildOutputs, Example, StepStub, Stub, StubRunState};
use overcoil_engine::result::ResultStatus;
use overcoil_engine::verify;
use overcoil_format::v2::ValueSchema;
use overcoil_format::{Document, Severity};
use overcoil_store::flows::{InstanceRow, Lane, Settlement, SkipReason, StepRunRow};
use overcoil_store::runs::RunRow;

use super::compose::{Report, RunFacts};
use super::control;
use super::plan::{Plan, PlanStep};

/// The case a flow case's run plays, with the folder its deliverables' paths are relative to and
/// the outputs type of each sub-flow its flow names, by command ID, as composition read it when
/// the case was read.
#[derive(Debug, Clone)]
pub(crate) struct Play {
    pub example: Example,
    pub case_dir: PathBuf,
    pub sub_flows: BTreeMap<String, ChildOutputs>,
}

impl Play {
    /// The outputs a played run of a `flow` step whose sub-flow is `child` is read against:
    /// unknown for a sub-flow composition read no outputs type of.
    pub fn sub_flow_outputs(&self, child: &str) -> ChildOutputs {
        self.sub_flows
            .get(child)
            .cloned()
            .unwrap_or(ChildOutputs::Unknown)
    }
}

/// Whether a flow's run is a flow case's run: a verification requested it, and a flow is never a
/// verifier, so every verification run of a flow plays a case.
pub(crate) fn is_flow_case(run: &RunRow) -> bool {
    run.flow && run.requested_by == "verification"
}

/// What one played run of a step reported, as a run of its child would have.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Played {
    pub state: String,
    /// The task outcome's status: the stub's, or `failed` when its child declares outputs and
    /// the stub gives none valid against them.
    pub result_status: Option<ResultStatus>,
    /// The outputs the engine accepts, which a later step binds.
    pub outputs: Option<Map<String, Value>>,
    pub stub: Stub,
}

impl Played {
    /// Whether its step failed, as a step run's end decides it: its run didn't succeed, or its
    /// task failed.
    pub fn failed(&self) -> bool {
        self.state != StubRunState::Succeeded.as_str()
            || self.result_status == Some(ResultStatus::Failed)
    }

    /// The settlement of its instance. A poll's played run is its last attempt, and every
    /// attempt would report the stub's outputs, so a poll whose `until` doesn't hold over them
    /// fails as one does once `max_seconds` has passed (`spec/results/verification.md`, a flow
    /// case); outputs the engine didn't accept hold no `until`.
    pub fn settlement(&self, until: Option<&Assertion>) -> Settlement {
        let held = |until: &Assertion| {
            self.outputs.as_ref().is_some_and(|outputs| {
                verify::evaluate(until, Some(&Value::Object(outputs.clone()))).passed
            })
        };
        Settlement::Ran {
            failed: self.failed() || until.is_some_and(|until| !held(until)),
        }
    }
}

/// The outputs a child declares in the source the flow's boundary captured; none for a version 1
/// command or one that declares none.
pub(crate) fn declared_outputs(child: Option<&Document>) -> ChildOutputs {
    match child {
        Some(Document::V2(command)) => command
            .frontmatter
            .outputs
            .clone()
            .map_or(ChildOutputs::None, ChildOutputs::Schema),
        Some(Document::V1(_)) | None => ChildOutputs::None,
    }
}

/// The readiness value a service declares in the source the flow's boundary captured; none for
/// any other child.
pub(crate) fn declared_ready(child: Option<&Document>) -> Option<ValueSchema> {
    match child? {
        Document::V2(command) => command.frontmatter.ready.clone(),
        Document::V1(_) => None,
    }
}

/// Which run of its stub's list the instance of `step` at `items` plays, counted from 0
/// (`spec/results/examples.md`, flow cases): its own item's index; inside a fan-out scope, the
/// scope's items in order, each one's own items before the next scope item's; 0 for a step that
/// fans out in neither. None while that count isn't known yet: an earlier item of the scope
/// neither read the step's list nor settled.
pub(crate) fn index_of(
    plan: &Plan,
    instances: &[InstanceRow],
    step: &PlanStep,
    items: &[u16],
) -> Option<usize> {
    let Some(scope) = plan.scope_of(step).filter(|scope| scope.for_each.is_some()) else {
        return Some(items.first().map_or(0, |index| usize::from(*index)));
    };
    let (&scope_item, own) = items.split_first()?;
    if step.for_each.is_none() {
        return Some(usize::from(scope_item));
    }
    let mut before = 0;
    for earlier in 0..scope_item {
        if control::row_at(instances, &step.name, &[earlier]).is_some() {
            before += control::items_at(instances, &step.name, &[earlier]).len();
        } else if !control::row_at(instances, &scope.name, &[earlier])
            .is_some_and(|row| row.lane == Lane::Settled)
        {
            return None;
        }
    }
    Some(before + own.first().map_or(0, |index| usize::from(*index)))
}

/// The played run of an instance: the run of its stub at `index` ([`index_of`]), read against
/// what its child declares. Outputs of no known type are accepted by none, so its task fails, as
/// one whose outputs the engine didn't accept does. None when the case has no stub for that run.
pub(crate) fn played(
    example: &Example,
    step: &str,
    index: usize,
    outputs: &ChildOutputs,
) -> Option<Played> {
    let stub = example.stub(step)?.run(index)?.clone();
    let accepted = match (&stub.outputs, outputs) {
        (Value::Object(values), ChildOutputs::Schema(schema)) if schema.accepts(&stub.outputs) => {
            Some(values.clone())
        }
        _ => None,
    };
    let result_status = if *outputs != ChildOutputs::None && accepted.is_none() {
        Some(ResultStatus::Failed)
    } else {
        stub.task_status
    };
    Some(Played {
        state: stub.run_state.as_str().to_owned(),
        result_status,
        outputs: accepted,
        stub,
    })
}

/// The ID a played run goes by among a flow's step runs, which no run in the store has.
pub(crate) fn run_id_of(row: &InstanceRow) -> String {
    let items: Vec<String> = row.instance.items.iter().map(ToString::to_string).collect();
    format!("played:{}:{}", row.instance.step, items.join("."))
}

/// A played run as the coordinator reads a step run: its row beside the flow's step runs, with
/// what it reported for the flow, and what composing the flow's end reads of it, its inputs
/// left for the caller to bind. A service's played run is ready with its stub's readiness value
/// when `ready`, the service's declaration, accepts it, as of the instant its row settled.
pub(crate) fn as_step_run(
    row: &InstanceRow,
    played: &Played,
    ready: Option<&ValueSchema>,
) -> (StepRunRow, RunFacts) {
    let run_id = run_id_of(row);
    let ready_json = played
        .stub
        .ready
        .clone()
        .map(Value::Object)
        .filter(|value| ready.is_some_and(|schema| schema.accepts(value)))
        .map(|value| value.to_string());
    let step_run = StepRunRow {
        run_id: run_id.clone(),
        instance: row.instance.clone(),
        attempt: 1,
        claim: 1,
        dedupe_key: None,
        stopped_by: None,
        ready_at: ready_json
            .as_ref()
            .map(|_| row.settled_at.or(row.began_at).unwrap_or_default()),
        ready_json,
        outputs_json: played
            .outputs
            .as_ref()
            .map(|outputs| Value::Object(outputs.clone()).to_string()),
        deliverables_json: serde_json::to_string(&played.stub.deliverables).ok(),
    };
    // A run that reported a task outcome left a valid result, which the flow's report reads.
    let result = played.stub.task_status.map(|_| Report {
        summary: played.stub.summary.clone(),
        links: played.stub.links.clone(),
    });
    let facts = RunFacts {
        state: played.state.clone(),
        result_status: played
            .result_status
            .map(|status| status.as_str().to_owned()),
        inputs_json: "null".to_owned(),
        result,
    };
    (step_run, facts)
}

/// What composing reads of a flow case's offering or detached step, which settled with no run:
/// only the inputs it bound, which the caller binds.
pub(crate) fn offered() -> RunFacts {
    RunFacts {
        state: String::new(),
        result_status: None,
        inputs_json: "null".to_owned(),
        result: None,
    }
}

/// Whether the play itself stopped the run: it was cancelled, and no principal asked for it.
/// A person's or a client's cancellation names its principal.
pub(crate) fn stopped_by_play(run: &RunRow) -> bool {
    run.cancel_requested_at.is_some() && run.cancel_principal_id.is_none()
}

/// `example_stub_missing` at each step that reached an item its stub's list doesn't cover, in a
/// run the play stopped, in the order the stubs name them. A step reached such an item when the
/// first item past its list, in the order [`index_of`] counts them in `plan`, or by its first
/// index for a step `plan` doesn't name, settled skipped by the stop while none before it did; an
/// item that a failure, a deadline or a principal's cancellation kept from starting was never
/// reached.
pub(crate) fn short_lists(
    example: &Example,
    run: &RunRow,
    plan: &Plan,
    instances: &[InstanceRow],
) -> Vec<ResultsDiagnostic> {
    if !stopped_by_play(run) {
        return Vec::new();
    }
    let kept_out = |settled: &Option<Settlement>| {
        matches!(
            settled,
            Some(Settlement::Skipped(
                SkipReason::FlowStopped | SkipReason::FlowDeadline
            ))
        )
    };
    let reached = |step: &str, covered: usize| {
        let of_step = instances.iter().filter(|row| row.instance.step == step);
        let mut items: Vec<(usize, &Option<Settlement>)> = match plan.step(step) {
            Some(planned) => {
                let depth = plan.depth(planned);
                of_step
                    .filter(|row| row.instance.items.len() == depth)
                    .filter_map(|row| {
                        Some((
                            index_of(plan, instances, planned, &row.instance.items)?,
                            &row.settlement,
                        ))
                    })
                    .collect()
            }
            // A plan that doesn't name the step, as when the block couldn't be read again, counts
            // each item by its first index, which is a fan-out's own outside any fan-out scope.
            None => of_step
                .filter_map(|row| {
                    Some((usize::from(*row.instance.items.first()?), &row.settlement))
                })
                .collect(),
        };
        items.sort_by_key(|(index, _)| *index);
        let first_past = items.iter().find(|(index, _)| *index >= covered);
        first_past.is_some_and(|(_, settled)| {
            **settled == Some(Settlement::Skipped(SkipReason::FlowStopped))
        }) && items
            .iter()
            .filter(|(index, _)| *index < covered)
            .all(|(_, settled)| settled.is_some() && !kept_out(settled))
    };
    example
        .steps
        .iter()
        .flatten()
        .filter(|(step, stub)| match stub {
            StepStub::Items { items } => reached(step.as_str(), items.len()),
            StepStub::One(_) => false,
        })
        .map(|(step, _)| {
            let code = ResultsDiagnosticCode::ExampleStubMissing;
            ResultsDiagnostic {
                code,
                severity: Severity::Error,
                field: Some(overcoil_engine::json::child("/steps", step)),
                message: Some(code.message().to_owned()),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::plan::{Binding, FanOut, PlanKind};
    use overcoil_store::flows::Instance;
    use serde_json::json;

    fn example(steps: Value) -> Example {
        serde_json::from_value(json!({
            "overcoil_example": 2,
            "steps": steps,
            "expect": [{"check": "exists", "path": ""}]
        }))
        .unwrap()
    }

    fn schema() -> ValueSchema {
        serde_json::from_value(json!({
            "type": "object",
            "required": ["count"],
            "properties": {"count": {"type": "integer"}}
        }))
        .unwrap()
    }

    #[test]
    fn a_stub_plays_as_a_run_of_its_child_would_end() {
        let case = example(json!({
            "scan": {"outputs": {"count": 2}, "summary": "two"},
            "missing": {"summary": "none"},
            "wrong": {"outputs": {"count": "two"}},
            "slow": {"run_state": "timed_out", "task_status": null},
            "each": {"items": [{}, {"task_status": "incomplete"}]}
        }));
        let scan = played(&case, "scan", 0, &ChildOutputs::Schema(schema())).unwrap();
        assert_eq!(
            scan.outputs,
            Some(json!({"count": 2}).as_object().unwrap().clone())
        );
        assert_eq!(scan.result_status, Some(ResultStatus::Complete));
        assert!(!scan.failed());
        // Outputs a child declares that the stub doesn't give, or gives invalid, fail the task.
        for step in ["missing", "wrong"] {
            let run = played(&case, step, 0, &ChildOutputs::Schema(schema())).unwrap();
            assert_eq!(run.outputs, None, "{step}");
            assert_eq!(run.result_status, Some(ResultStatus::Failed), "{step}");
            assert!(run.failed(), "{step}");
        }
        // A child that declares none reports none, whatever a stub says.
        let missing = played(&case, "missing", 0, &ChildOutputs::None).unwrap();
        assert_eq!(missing.result_status, Some(ResultStatus::Complete));
        // A sub-flow of no known outputs type accepts none, with or without a stub's outputs.
        for step in ["scan", "missing"] {
            let run = played(&case, step, 0, &ChildOutputs::Unknown).unwrap();
            assert_eq!(run.outputs, None, "{step}");
            assert_eq!(run.result_status, Some(ResultStatus::Failed), "{step}");
        }
        let slow = played(&case, "slow", 0, &ChildOutputs::None).unwrap();
        assert_eq!(
            (slow.state.as_str(), slow.result_status),
            ("timed_out", None)
        );
        assert!(slow.failed());
        assert!(
            !played(&case, "each", 0, &ChildOutputs::None)
                .unwrap()
                .failed()
        );
        assert_eq!(
            played(&case, "each", 1, &ChildOutputs::None)
                .unwrap()
                .result_status,
            Some(ResultStatus::Incomplete)
        );
        assert_eq!(played(&case, "each", 2, &ChildOutputs::None), None);
        assert_eq!(played(&case, "other", 0, &ChildOutputs::None), None);
    }

    /// A `flow` step's sub-flow is read against the outputs type the case holds from when it was
    /// read, and one it holds none of has no known type, so its step fails.
    #[test]
    fn a_played_sub_flow_reads_the_outputs_type_held_with_its_case() {
        let case = Play {
            example: example(json!({"nested": {"outputs": {"count": 2}}})),
            case_dir: PathBuf::new(),
            sub_flows: BTreeMap::from([
                ("held".to_owned(), ChildOutputs::Schema(schema())),
                ("unknown".to_owned(), ChildOutputs::Unknown),
            ]),
        };
        let run = |child: &str| {
            played(&case.example, "nested", 0, &case.sub_flow_outputs(child)).unwrap()
        };
        assert!(!run("held").failed());
        for child in ["unknown", "absent"] {
            assert_eq!(
                run(child).result_status,
                Some(ResultStatus::Failed),
                "{child}"
            );
        }
    }

    /// A poll's played run settles failed when its `until` doesn't hold over the stub's
    /// outputs, or the engine accepted none, as every attempt would report the same; any other
    /// step's settles by its run alone.
    #[test]
    fn a_played_poll_fails_unless_its_until_holds_over_the_stubs_outputs() {
        let case = example(json!({
            "done": {"outputs": {"count": 0}},
            "busy": {"outputs": {"count": 2}},
            "rejected": {"outputs": {"count": "two"}},
            "broken": {"outputs": {"count": 0}, "run_state": "failed"}
        }));
        let until: Assertion =
            serde_json::from_value(json!({"check": "equals", "path": "/count", "value": 0}))
                .unwrap();
        let settle = |step: &str, until: Option<&Assertion>| {
            played(&case, step, 0, &ChildOutputs::Schema(schema()))
                .unwrap()
                .settlement(until)
        };
        assert_eq!(settle("done", Some(&until)), RAN);
        for step in ["busy", "rejected", "broken"] {
            assert_eq!(
                settle(step, Some(&until)),
                Settlement::Ran { failed: true },
                "{step}"
            );
        }
        assert_eq!(settle("busy", None), RAN);
    }

    fn row(step: &str, items: &[u16]) -> InstanceRow {
        InstanceRow {
            instance: Instance::new("run_f", step, items),
            lane: Lane::Pending,
            parked_on: None,
            parked_at: None,
            until: None,
            active_run_id: None,
            lease_wait_at: None,
            settlement: None,
            duplicate_of_run_id: None,
            duplicate_of_offer_id: None,
            began_at: None,
            settled_at: None,
        }
    }

    fn settled(step: &str, items: &[u16], settlement: Settlement) -> InstanceRow {
        InstanceRow {
            lane: Lane::Settled,
            settlement: Some(settlement),
            ..row(step, items)
        }
    }

    const RAN: Settlement = Settlement::Ran { failed: false };
    const STOPPED: Settlement = Settlement::Skipped(SkipReason::FlowStopped);

    /// A flow case's run, cancelled by `principal`, none for the play's own stop.
    fn cancelled(principal: Option<&str>) -> RunRow {
        RunRow {
            run_id: "run_f".to_owned(),
            command_id: "flow".to_owned(),
            root_id: "root".to_owned(),
            path: "flow.md".to_owned(),
            name: "flow".to_owned(),
            title: None,
            requested_by: "verification".to_owned(),
            principal_id: Some("principal".to_owned()),
            schedule_id: None,
            verification_id: Some("ver_1".to_owned()),
            request_id: None,
            state: "cancelled".to_owned(),
            requested_at: 0,
            started_at: Some(0),
            ended_at: Some(1),
            full_file_revision: "f".to_owned(),
            executable_digest: "e".to_owned(),
            schema_digest: "s".to_owned(),
            inputs_json: "{}".to_owned(),
            exit_code: None,
            signal: None,
            spawn_error: None,
            duration_ms: None,
            stdout: None,
            stderr: None,
            result_file: None,
            result_status: None,
            rejection_json: None,
            cancel_requested_at: Some(1),
            cancel_principal_id: principal.map(str::to_owned),
            cancel_before_dispatch: None,
            last_output_seq: 0,
            bash_version: None,
            payloads_expired_at: None,
            state_started_empty: None,
            verification_case: Some("case".to_owned()),
            verification_repetition: Some(1),
            verification_principal_id: None,
            verification_proposal: false,
            accepted_exit_codes: None,
            flow: true,
            outputs_accepted: None,
        }
    }

    /// A plan whose steps `each` and `fits` fan out and `whole` doesn't.
    fn fanned() -> Plan {
        let fan = |name: &str| PlanStep {
            for_each: Some(FanOut {
                over: Binding::Literal(json!([])),
                item: name.to_owned(),
                max_items: 10,
                max_parallel: 1,
            }),
            ..PlanStep::new(name, "c")
        };
        Plan {
            steps: vec![fan("each"), PlanStep::new("whole", "c"), fan("fits")],
            ..Plan::default()
        }
    }

    /// A fan-out scope `splits` whose inner step `test` fans out too and whose inner step `sum`
    /// doesn't, beside the top-level fan-out `each`.
    fn scoped() -> Plan {
        let fan = |item: &str| FanOut {
            over: Binding::Literal(json!([])),
            item: item.to_owned(),
            max_items: 10,
            max_parallel: 1,
        };
        let inner = |name: &str| PlanStep {
            scope: Some("splits".to_owned()),
            ..PlanStep::new(name, "c")
        };
        Plan {
            steps: vec![
                PlanStep {
                    kind: PlanKind::Scope,
                    for_each: Some(fan("split")),
                    ..PlanStep::new("splits", "")
                },
                PlanStep {
                    for_each: Some(fan("case")),
                    ..inner("test")
                },
                inner("sum"),
                PlanStep {
                    for_each: Some(fan("name")),
                    ..PlanStep::new("each", "c")
                },
            ],
            ..Plan::default()
        }
    }

    /// A step that fans out inside a fan-out scope plays its stub's runs in the scope's items'
    /// order, each one's own items before the next scope item's; a later scope item's runs wait
    /// until every earlier one read its list or settled.
    #[test]
    fn a_fan_out_scopes_items_play_their_stubs_in_order() {
        let plan = scoped();
        let step = |name: &str| plan.step(name).unwrap();
        let rows = [
            row("splits", &[]),
            row("splits", &[0]),
            row("splits", &[1]),
            row("test", &[0]),
            row("test", &[0, 0]),
            row("test", &[0, 1]),
            row("test", &[1]),
            row("test", &[1, 0]),
        ];
        let index = |rows: &[InstanceRow], name: &str, items: &[u16]| {
            index_of(&plan, rows, step(name), items)
        };
        assert_eq!(index(&rows, "test", &[0, 1]), Some(1));
        assert_eq!(index(&rows, "test", &[1, 0]), Some(2));
        assert_eq!(index(&rows, "sum", &[1]), Some(1));
        assert_eq!(index(&rows, "each", &[3]), Some(3));
        // The first scope item's list isn't read yet.
        let unread = [
            row("splits", &[0]),
            row("splits", &[1]),
            row("test", &[1, 0]),
        ];
        assert_eq!(index(&unread, "test", &[1, 0]), None);
        // A scope item that settled holds no run of it.
        let settled_first = [
            settled("splits", &[0], STOPPED),
            row("splits", &[1]),
            row("test", &[1, 0]),
        ];
        assert_eq!(index(&settled_first, "test", &[1, 0]), Some(0));
        // The stub list past which a scope item's run would play is reported as any other.
        let case = example(json!({"test": {"items": [{}, {}]}}));
        let past = [
            row("splits", &[]),
            settled("splits", &[0], RAN),
            settled("splits", &[1], STOPPED),
            settled("test", &[0], RAN),
            settled("test", &[0, 0], RAN),
            settled("test", &[0, 1], RAN),
            settled("test", &[1], RAN),
            settled("test", &[1, 0], STOPPED),
        ];
        let found = short_lists(&case, &cancelled(None), &plan, &past);
        assert_eq!(fields(&found), [Some("/steps/test")]);
    }

    fn fields(found: &[ResultsDiagnostic]) -> Vec<Option<&str>> {
        found.iter().map(|d| d.field.as_deref()).collect()
    }

    #[test]
    fn a_list_the_play_ran_past_is_reported_at_its_step() {
        let case = example(json!({
            "each": {"items": [{}, {}]},
            "whole": {},
            "fits": {"items": [{}]}
        }));
        let rows = [
            row("each", &[]),
            settled("each", &[0], RAN),
            settled("each", &[1], Settlement::Ran { failed: true }),
            settled("each", &[2], STOPPED),
            settled("each", &[3], STOPPED),
            settled("whole", &[5], STOPPED),
            settled("fits", &[0], RAN),
        ];
        let found = short_lists(&case, &cancelled(None), &fanned(), &rows);
        assert_eq!(
            found.iter().map(|d| d.code).collect::<Vec<_>>(),
            [ResultsDiagnosticCode::ExampleStubMissing]
        );
        assert_eq!(fields(&found), [Some("/steps/each")]);
        // Without the plan, a top-level fan-out's items are still counted by their own index.
        assert_eq!(
            short_lists(&case, &cancelled(None), &Plan::default(), &rows),
            found
        );
        // A list the items never ran past is not reported.
        assert!(short_lists(&case, &cancelled(None), &fanned(), &rows[..3]).is_empty());
    }

    #[test]
    fn items_the_play_never_reached_are_not_reported() {
        let case = example(json!({"each": {"items": [{"run_state": "failed"}]}}));
        let failure = Settlement::Skipped(SkipReason::StoppedByFailure);
        // A failure under `on_failure: stop` keeps the rest of the list from starting.
        let stopped_by_failure = [
            settled("each", &[0], Settlement::Ran { failed: true }),
            settled("each", &[1], failure),
            settled("each", &[2], failure),
        ];
        assert!(short_lists(&case, &cancelled(None), &fanned(), &stopped_by_failure).is_empty());
        // A principal's cancellation, or a deadline, stops the items still pending.
        let pending_at_stop = [settled("each", &[0], RAN), settled("each", &[1], STOPPED)];
        assert!(
            short_lists(
                &case,
                &cancelled(Some("principal")),
                &fanned(),
                &pending_at_stop
            )
            .is_empty()
        );
        let deadline = Settlement::Skipped(SkipReason::FlowDeadline);
        let at_deadline = [settled("each", &[0], RAN), settled("each", &[1], deadline)];
        assert!(short_lists(&case, &cancelled(None), &fanned(), &at_deadline).is_empty());
        // So does any stop before the step reached its list's end.
        let before_the_end = [
            settled("each", &[0], STOPPED),
            settled("each", &[1], STOPPED),
        ];
        assert!(short_lists(&case, &cancelled(None), &fanned(), &before_the_end).is_empty());
        let mut uncancelled = cancelled(None);
        uncancelled.cancel_requested_at = None;
        assert!(short_lists(&case, &uncancelled, &fanned(), &pending_at_stop).is_empty());
    }

    #[test]
    fn a_played_run_reads_as_a_step_run_with_its_report() {
        let case = example(json!({
            "scan": {"outputs": {"count": 2}, "summary": "two", "deliverables": [{"path": "out.md", "label": "report"}]}
        }));
        let run = played(&case, "scan", 0, &ChildOutputs::Schema(schema())).unwrap();
        let (step_run, facts) = as_step_run(&row("scan", &[]), &run, None);
        assert_eq!(step_run.run_id, "played:scan:");
        assert_eq!(step_run.outputs_json.as_deref(), Some(r#"{"count":2}"#));
        assert_eq!(
            step_run.deliverables_json.as_deref(),
            Some(r#"[{"path":"out.md","label":"report"}]"#)
        );
        assert_eq!(facts.state, "succeeded");
        assert_eq!(facts.result_status.as_deref(), Some("complete"));
        assert_eq!(
            facts.result.map(|result| result.summary),
            Some("two".to_owned())
        );
        assert_eq!(run_id_of(&row("each", &[3])), "played:each:3");
    }

    /// A service's played run is ready with its stub's readiness value when the service's
    /// `ready` accepts it, and never otherwise.
    #[test]
    fn a_played_service_is_ready_with_its_stubs_value() {
        let case = example(json!({
            "server": {"ready": {"count": 5181}},
            "never": {"run_state": "timed_out", "task_status": null},
            "wrong": {"ready": {"count": "port"}}
        }));
        let mut settled = row("server", &[]);
        settled.settled_at = Some(7);
        let ready = |step: &str| {
            let run = played(&case, step, 0, &ChildOutputs::None).unwrap();
            let (step_run, _) = as_step_run(&settled, &run, Some(&schema()));
            (step_run.ready_at, step_run.ready_json)
        };
        assert_eq!(
            ready("server"),
            (Some(7), Some(r#"{"count":5181}"#.to_owned()))
        );
        assert_eq!(ready("never"), (None, None));
        assert_eq!(ready("wrong"), (None, None));
        let run = played(&case, "server", 0, &ChildOutputs::None).unwrap();
        assert_eq!(as_step_run(&settled, &run, None).0.ready_json, None);
    }
}
