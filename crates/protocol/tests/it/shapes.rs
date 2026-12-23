//! The protocol crate's types against the fixtures and schemas under `spec/protocol/`, the
//! scheduling shapes under `spec/scheduling/`, and the presence and human-decision shapes under
//! `spec/policy/`.
//!
//! Every case that carries a JSON envelope, document or object round-trips through the type that
//! owns it, so a member the type drops, invents or retypes fails here. Validation of meaning, such
//! as a pattern, a bound or a rule between members, is the runtime's and stays out of these tests.

use overcoil_fixtures::{
    Manifest, check_cases, enum_matches, member_names, pointer, round_trip, spec_json, spec_text,
    variant_strings,
};
use overcoil_protocol::PROTOCOL_VERSION;
use overcoil_protocol::capabilities;
use overcoil_protocol::cli_output::{
    CLI_OUTPUT_VERSION, CliDocument, CliEvent, DoctorResult, ResultDocument, ShowResult,
};
use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::decisions::{
    APPROVAL_ONLY, AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult,
    CapabilityDecision, ClientPendingResult, ConfirmationPolicy, DECISION_GRANT_CAPABILITY,
    DECISION_WITHDRAW_CAPABILITY, DecisionAdmitParams, DecisionAdmitResult,
    DecisionArchiveCommandParams, DecisionArchiveCommandResult, DecisionChallengeParams,
    DecisionChallengeResult, DecisionCommandSettingsParams, DecisionCommandSettingsResult,
    DecisionConfirmRunParams, DecisionConfirmRunResult, DecisionDisableCommandParams,
    DecisionDisableCommandResult, DecisionEnrollClientParams, DecisionEnrollClientResult,
    DecisionGrantCapabilityParams, DecisionGrantCapabilityResult, DecisionProfileDeleteParams,
    DecisionProfileResult, DecisionProfileSaveParams, DecisionRecoverParams, DecisionRecoverResult,
    DecisionRejectClientParams, DecisionRejectClientResult, DecisionRejectParams,
    DecisionRejectResult, DecisionRestoreCommandParams, DecisionRestoreCommandResult,
    DecisionRevokeAdmissionParams, DecisionRevokeAdmissionResult, DecisionRevokeClientParams,
    DecisionRevokeClientResult, DecisionSecretRemoveParams, DecisionSecretRemoveResult,
    DecisionSecretSetParams, DecisionSecretSetResult, DecisionSetButtonsParams,
    DecisionSetButtonsResult, DecisionSetScheduleTimingParams, DecisionSetScheduleTimingResult,
    DecisionShareRepairPackageParams, DecisionShareRepairPackageResult,
    DecisionWithdrawCapabilityParams, DecisionWithdrawCapabilityResult,
    DecisionWriteRepairFileParams, DecisionWriteRepairFileResult, DisableCommandDecision,
    EnrollmentDecision, FlowForecast, FlowRunner, GrantExcess, GrantForecast, PendingDispatch,
    PendingEnrollment, PendingFlowInvocation, PendingInvocation, PendingRequester, PendingRun,
    PinnedChild, ProfileDeleteDecision, ProfileSaveDecision, Reacknowledgment,
    ReacknowledgmentForecast, Readmission, Readmitted, RecoveryDecision, RecoveryResolution,
    RejectedState, Requester, RestoreCommandDecision, RunAnswer, RunPendingResult, RunningFlows,
    SetButtonsDecision, StepRequester,
};
use overcoil_protocol::envelope::{
    Chunk, DiagnosticSeverity, Encoding, Envelope, EnvelopeKind, Event, ProtocolError, Request,
    Response, Stream,
};
use overcoil_protocol::errors::{AreaErrorRegistry, ErrorRegistry};
use overcoil_protocol::frame::{self, FrameError};
use overcoil_protocol::ops::{self, EventName, OperationName};
use overcoil_protocol::presence::{
    PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceChallenge, PresenceMethod,
};
use overcoil_protocol::scheduling::{
    Missed, OccurrenceOutcome, Overlap, Proposal, SCHEDULE_VERSION, ScheduleState, Timing, Weekday,
};
use serde_json::Value;

/// The approval-endpoint operations that grant and withdraw a capability granted apart, which
/// the capability-grant cases name.
const GRANTED_APART_DECISIONS: [&str; 2] =
    [DECISION_GRANT_CAPABILITY, DECISION_WITHDRAW_CAPABILITY];

/// Round-trips an operation's parameters through the type the schema gives them.
fn round_trip_params(op: OperationName, params: &Value) -> Result<(), String> {
    use OperationName as O;
    use ops::*;
    match op {
        O::SessionHello => round_trip::<SessionHelloParams>(params).map(drop),
        O::SessionAuthenticate => round_trip::<SessionAuthenticateParams>(params).map(drop),
        O::RuntimeStatus => round_trip::<RuntimeStatusParams>(params).map(drop),
        O::ClientEnrollBegin => round_trip::<ClientEnrollBeginParams>(params).map(drop),
        O::ClientEnrollStatus => round_trip::<ClientEnrollStatusParams>(params).map(drop),
        O::ClientList => round_trip::<ClientListParams>(params).map(drop),
        O::RequestCreate => round_trip::<RequestCreateParams>(params).map(drop),
        O::RequestStatus => round_trip::<RequestStatusParams>(params).map(drop),
        O::SubscriptionCancel => round_trip::<SubscriptionCancelParams>(params).map(drop),
        O::CommandList => round_trip::<CommandListParams>(params).map(drop),
        O::CommandShow => round_trip::<CommandParams>(params).map(drop),
        O::CommandGraph => round_trip::<CommandParams>(params).map(drop),
        O::CommandDependents => round_trip::<CommandDependentsParams>(params).map(drop),
        O::CommandSource => round_trip::<CommandSourceParams>(params).map(drop),
        O::CommandRevisions => round_trip::<CommandRevisionsParams>(params).map(drop),
        O::ProposalCreate => round_trip::<ProposalCreateParams>(params).map(drop),
        O::ProposalUpdate => round_trip::<ProposalUpdateParams>(params).map(drop),
        O::ProposalAdopt => round_trip::<ProposalAdoptParams>(params).map(drop),
        O::ProposalArchive => round_trip::<ProposalArchiveParams>(params).map(drop),
        O::ExampleList => round_trip::<ExampleListParams>(params).map(drop),
        O::ExamplePut => round_trip::<ExamplePutParams>(params).map(drop),
        O::ExampleRemove => round_trip::<ExampleRemoveParams>(params).map(drop),
        O::RunPreview | O::RunRequest => round_trip::<InvocationParams>(params).map(drop),
        O::RunStatus | O::ResultGet => round_trip::<RunParams>(params).map(drop),
        O::RunCancel => round_trip::<RunCancelParams>(params).map(drop),
        O::RunSteps => round_trip::<RunStepsParams>(params).map(drop),
        O::OfferList => round_trip::<OfferListParams>(params).map(drop),
        O::RunOutput => round_trip::<RunOutputParams>(params).map(drop),
        O::RunWatch => round_trip::<RunWatchParams>(params).map(drop),
        O::ArtifactList => round_trip::<ArtifactListParams>(params).map(drop),
        O::ArtifactRead => round_trip::<ArtifactReadParams>(params).map(drop),
        O::StateList => round_trip::<StateListParams>(params).map(drop),
        O::StateRead => round_trip::<StateReadParams>(params).map(drop),
        O::VerifyRequest => round_trip::<VerifyRequestParams>(params).map(drop),
        O::VerifyStatus => round_trip::<VerifyStatusParams>(params).map(drop),
        O::HistoryList => round_trip::<HistoryListParams>(params).map(drop),
        O::ProblemList => round_trip::<ProblemListParams>(params).map(drop),
        O::ProblemShow => round_trip::<ProblemShowParams>(params).map(drop),
        O::RepairBuild => round_trip::<RepairBuildParams>(params).map(drop),
        O::RepairGet => round_trip::<RepairGetParams>(params).map(drop),
        O::ScheduleList => round_trip::<ScheduleListParams>(params).map(drop),
        O::ScheduleShow => round_trip::<ScheduleShowParams>(params).map(drop),
        O::AppOpen => round_trip::<AppOpenParams>(params).map(drop),
        O::RootList | O::ProfileList | O::SecretList => round_trip::<PageParams>(params).map(drop),
        O::ProfileShow => round_trip::<ProfileShowParams>(params).map(drop),
        O::SecretImport => {
            round_trip::<overcoil_protocol::decisions::SecretImportDecision>(params).map(drop)
        }
        O::SecretAdd => round_trip::<SecretAddParams>(params).map(drop),
        O::ProfileSave => {
            round_trip::<overcoil_protocol::decisions::ProfileSaveDecision>(params).map(drop)
        }
        O::ProfileDelete => {
            round_trip::<overcoil_protocol::decisions::ProfileDeleteDecision>(params).map(drop)
        }
        O::ExportStatus => round_trip::<ExportStatusParams>(params).map(drop),
        O::ExportRaycast => round_trip::<ExportRaycastParams>(params).map(drop),
        O::KeyRecord => round_trip::<KeyRecordParams>(params).map(drop),
        O::RetentionShow => round_trip::<RetentionShowParams>(params).map(drop),
        O::DoctorReport => round_trip::<DoctorReportParams>(params).map(drop),
        O::LogRead => round_trip::<ops::LogReadParams>(params).map(drop),
        O::DoctorProbe => round_trip::<DoctorProbeParams>(params).map(drop),
        O::EventsWatch => round_trip::<EventsWatchParams>(params).map(drop),
    }
}

/// Round-trips an operation's result through the type the schema gives it.
fn round_trip_result(op: OperationName, result: &Value) -> Result<(), String> {
    use OperationName as O;
    use ops::*;
    match op {
        O::SessionHello => round_trip::<SessionHelloResult>(result).map(drop),
        O::SessionAuthenticate => round_trip::<SessionAuthenticateResult>(result).map(drop),
        O::RuntimeStatus => round_trip::<RuntimeStatusResult>(result).map(drop),
        O::ClientEnrollBegin => round_trip::<ClientEnrollBeginResult>(result).map(drop),
        O::ClientEnrollStatus => round_trip::<ClientEnrollStatusResult>(result).map(drop),
        O::ClientList => round_trip::<ClientListResult>(result).map(drop),
        O::RequestCreate => round_trip::<RequestCreateResult>(result).map(drop),
        O::RequestStatus => round_trip::<ClientRequest>(result).map(drop),
        O::SubscriptionCancel => round_trip::<SubscriptionCancelResult>(result).map(drop),
        O::CommandList => round_trip::<CommandListResult>(result).map(drop),
        O::CommandShow => round_trip::<CommandShowResult>(result).map(drop),
        O::CommandGraph => round_trip::<CommandGraphResult>(result).map(drop),
        O::CommandDependents => round_trip::<CommandDependentsResult>(result).map(drop),
        O::CommandSource => round_trip::<CommandSourceResult>(result).map(drop),
        O::CommandRevisions => round_trip::<CommandRevisionsResult>(result).map(drop),
        O::ProposalCreate => round_trip::<ProposalCreateResult>(result).map(drop),
        O::ProposalUpdate => round_trip::<ProposalUpdateResult>(result).map(drop),
        O::ProposalAdopt => round_trip::<ProposalAdoptResult>(result).map(drop),
        O::ProposalArchive => round_trip::<ProposalArchiveResult>(result).map(drop),
        O::ExampleList => round_trip::<ExampleListResult>(result).map(drop),
        O::ExamplePut => round_trip::<ExamplePutResult>(result).map(drop),
        O::ExampleRemove => round_trip::<ExampleRemoveResult>(result).map(drop),
        O::RunPreview => round_trip::<RunPreviewResult>(result).map(drop),
        O::RunRequest => round_trip::<RunRequestResult>(result).map(drop),
        O::RunStatus => round_trip::<RunStatusResult>(result).map(drop),
        O::RunOutput => round_trip::<RunOutputResult>(result).map(drop),
        O::RunWatch => round_trip::<RunWatchResult>(result).map(drop),
        O::RunCancel => round_trip::<RunCancelResult>(result).map(drop),
        O::RunSteps => round_trip::<RunStepsResult>(result).map(drop),
        O::OfferList => round_trip::<OfferListResult>(result).map(drop),
        O::ResultGet => round_trip::<ResultGetResult>(result).map(drop),
        O::ArtifactList => round_trip::<ArtifactListResult>(result).map(drop),
        O::ArtifactRead => round_trip::<ArtifactReadResult>(result).map(drop),
        O::StateList => round_trip::<StateListResult>(result).map(drop),
        O::StateRead => round_trip::<StateReadResult>(result).map(drop),
        O::VerifyRequest => round_trip::<VerifyRequestResult>(result).map(drop),
        O::VerifyStatus => round_trip::<VerifyStatusResult>(result).map(drop),
        O::HistoryList => round_trip::<HistoryListResult>(result).map(drop),
        O::ProblemList => round_trip::<ProblemListResult>(result).map(drop),
        O::ProblemShow => round_trip::<ProblemShowResult>(result).map(drop),
        O::RepairBuild => round_trip::<RepairBuildResult>(result).map(drop),
        O::RepairGet => round_trip::<RepairGetResult>(result).map(drop),
        O::ScheduleList => round_trip::<ScheduleListResult>(result).map(drop),
        O::ScheduleShow => round_trip::<ScheduleShowResult>(result).map(drop),
        O::AppOpen => round_trip::<AppOpenResult>(result).map(drop),
        O::RootList => round_trip::<RootListResult>(result).map(drop),
        O::ProfileList => round_trip::<ProfileListResult>(result).map(drop),
        O::ProfileShow => round_trip::<ProfileShowResult>(result).map(drop),
        O::ProfileSave | O::ProfileDelete => {
            round_trip::<overcoil_protocol::decisions::DecisionProfileResult>(result).map(drop)
        }
        O::SecretList => round_trip::<SecretListResult>(result).map(drop),
        O::SecretImport | O::SecretAdd => round_trip::<RequestCreateResult>(result).map(drop),
        O::ExportStatus => round_trip::<ExportStatusResult>(result).map(drop),
        O::ExportRaycast => round_trip::<ExportRaycastResult>(result).map(drop),
        O::KeyRecord => round_trip::<KeyRecordResult>(result).map(drop),
        O::RetentionShow => round_trip::<RetentionShowResult>(result).map(drop),
        O::DoctorReport => round_trip::<DoctorReportResult>(result).map(drop),
        O::LogRead => round_trip::<ops::LogReadResult>(result).map(drop),
        O::DoctorProbe => round_trip::<DoctorProbeResult>(result).map(drop),
        O::EventsWatch => round_trip::<EventsWatchResult>(result).map(drop),
    }
}

/// Round-trips an event's data through the type the schema gives it.
fn round_trip_event_data(event: EventName, data: &Value) -> Result<(), String> {
    use EventName as E;
    use ops::*;
    match event {
        E::SessionClosing => round_trip::<SessionClosing>(data).map(drop),
        E::SubscriptionEnded => round_trip::<SubscriptionEnded>(data).map(drop),
        E::RunState => round_trip::<RunStateEvent>(data).map(drop),
        E::RunOutput => round_trip::<RunOutputEvent>(data).map(drop),
        E::RunEnded => round_trip::<RunEndedEvent>(data).map(drop),
        E::RunStep => round_trip::<RunStepEvent>(data).map(drop),
        E::CatalogueChanged => round_trip::<CatalogueChangedEvent>(data).map(drop),
        E::ScheduleChanged => round_trip::<ScheduleChangedEvent>(data).map(drop),
        E::AttentionChanged => round_trip::<AttentionChangedEvent>(data).map(drop),
        E::RuntimeChanged => round_trip::<RuntimeChangedEvent>(data).map(drop),
    }
}

fn operation_name(op: &str) -> Result<OperationName, String> {
    serde_json::from_value(Value::String(op.to_owned()))
        .map_err(|_| format!("{op} isn't an operation this crate knows"))
}

fn event_name(event: &str) -> Result<EventName, String> {
    serde_json::from_value(Value::String(event.to_owned()))
        .map_err(|_| format!("{event} isn't an event this crate knows"))
}

/// A request envelope and its typed parameters.
fn typed_request(value: &Value) -> Result<Request, String> {
    let request = round_trip::<Request>(value)?;
    if request.protocol != PROTOCOL_VERSION {
        return Err(format!("protocol {} isn't version 1", request.protocol));
    }
    let op = operation_name(&request.op)?;
    round_trip_params(op, &Value::Object(request.params.clone()))?;
    Ok(request)
}

fn typed_event(value: &Value) -> Result<(), String> {
    let event = round_trip::<Event>(value)?;
    let name = event_name(&event.event)?;
    round_trip_event_data(name, &Value::Object(event.data.clone()))
}

#[test]
fn every_operation_example_round_trips_typed() {
    let manifest = Manifest::load("protocol", "examples").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        let request = typed_request(input)?;
        let op = operation_name(&request.op)?;
        let expected = case.expected().ok_or("no expected member")?;
        let response = round_trip::<Response>(expected.get("response").ok_or("no response")?)?;
        if response.ok {
            let result = response.result.clone().ok_or("ok without result")?;
            round_trip_result(op, &Value::Object(result))?;
        } else if response.error.is_none() {
            return Err("failure without error".to_owned());
        }
        if let Some(events) = expected.get("events").and_then(Value::as_array) {
            for event in events {
                typed_event(event)?;
            }
        }
        Ok(())
    })
    .unwrap();
}

/// The `run.status` cases of `spec/protocol/fixtures/flows.json` read as the crate's types: a step
/// run's `parent`, a flow's run's `flow` and a run taken from an offer's `offer`, each present
/// only on its own kind of run, and a step run's whole record, with the requester kind `flow`
/// and the scope kind `mixed`.
#[test]
fn a_flows_runs_round_trip_typed() {
    let manifest = Manifest::load("protocol", "flows").unwrap();
    let mut seen = Vec::new();
    check_cases(&manifest, |case| {
        if case.covers != "run.status" {
            return Ok(());
        }
        let expected = case.expected().ok_or("no expected member")?;
        let result = &expected["response"]["result"];
        let run = &result["run"];
        if let Some(parent) = run.get("parent") {
            round_trip::<ops::RunParent>(parent)?;
            if !parent["detached"].as_bool().unwrap_or(true) {
                round_trip::<ops::RunStatusResult>(result)?;
            }
        }
        if let Some(offer) = run.get("offer") {
            round_trip::<ops::RunOffer>(offer)?;
        }
        if let Some(flow) = run.get("flow") {
            round_trip::<ops::RunFlow>(flow)?;
        }
        seen.push((
            run.get("parent").is_some(),
            run.get("offer").is_some(),
            run.get("flow").is_some(),
        ));
        Ok(())
    })
    .unwrap();
    for members in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        assert!(
            seen.contains(&members),
            "no run.status case with {members:?}"
        );
    }
}

/// A task outcome says whether outputs were accepted only for a run of a command that declares
/// them: the `result-get-outputs-refused` case of `spec/protocol/fixtures/flows.json` reads it
/// as false beside the status `failed`, and an outcome with no such member writes none.
#[test]
fn a_task_outcome_states_accepted_outputs_only_when_declared() {
    let manifest = Manifest::load("protocol", "flows").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "result-get-outputs-refused")
        .unwrap();
    let outcome = &case.expected().unwrap()["response"]["result"]["task_outcome"];
    let typed = round_trip::<ops::TaskOutcome>(outcome).unwrap();
    assert_eq!(typed.outputs_accepted, Some(false));
    assert_eq!(typed.status, Some(ops::TaskStatus::Failed));
    let undeclared = serde_json::json!({"status": "complete", "result_file": "valid"});
    assert_eq!(
        round_trip::<ops::TaskOutcome>(&undeclared)
            .unwrap()
            .outputs_accepted,
        None
    );
}

/// A `json` input is its JSON value itself wherever inputs appear (`$defs/value`): a run's
/// bound inputs and a client's inputs read an array or an object as `Json`, null within it
/// included, and write it back unchanged, beside the other types.
#[test]
fn a_json_input_is_its_value_itself() {
    use serde_json::json;

    let manifest = Manifest::load("protocol", "flows").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "run-status-taken-from-an-offer")
        .unwrap();
    let inputs = &case.expected().unwrap()["response"]["result"]["run"]["inputs"];
    let read: ops::BoundInputs = round_trip(inputs).unwrap();
    assert_eq!(
        read["files"],
        ops::BoundValue::Json(json!(["/Users/example/Downloads/a.log"]))
    );
    assert_eq!(read["count"], ops::BoundValue::Integer(1));
    let sent: ops::Inputs =
        round_trip(&json!({"kinds": {"a": [1, "x"], "b": null}, "n": 1, "label": "weekly"}))
            .unwrap();
    assert_eq!(
        sent["kinds"],
        ops::InputValue::Json(json!({"a": [1, "x"], "b": null}))
    );
    assert_eq!(sent["n"], ops::InputValue::Integer(1));
    assert_eq!(sent["label"], ops::InputValue::Text("weekly".to_owned()));
    // Each value's string form, a `json` one's RFC 8785 form, and none for a mask.
    assert_eq!(sent["kinds"].string_form(), r#"{"a":[1,"x"],"b":null}"#);
    assert_eq!(sent["n"].string_form(), "1");
    assert_eq!(ops::InputValue::Boolean(true).string_form(), "true");
    assert_eq!(
        read["files"].string_form().as_deref(),
        Some(r#"["/Users/example/Downloads/a.log"]"#)
    );
    assert_eq!(read["count"].string_form().as_deref(), Some("1"));
    let masked = ops::BoundValue::Masked(ops::Masked {
        masked: true,
        param: Some("token".to_owned()),
    });
    assert_eq!(masked.string_form(), None);
}

/// The operations whose `spec/protocol/fixtures/flows.json` cases read as the crate's types.
const TYPED_FLOW_CASES: [OperationName; 8] = [
    OperationName::RunPreview,
    OperationName::RunWatch,
    OperationName::RunSteps,
    OperationName::OfferList,
    OperationName::RunCancel,
    OperationName::CommandShow,
    OperationName::CommandGraph,
    OperationName::CommandDependents,
];

/// The `run.preview`, `run.watch`, `run.steps`, `offer.list`, `run.cancel`, `command.show`,
/// `command.graph` and `command.dependents` cases of `spec/protocol/fixtures/flows.json` read as
/// the crate's types, requests, responses and events alike: a flow's preview with its steps, a
/// watch of a flow's run with its `run.step` events, the step rows of a flow's run, what flows
/// left for the person, a step's cancellation with the runs it reached, a flow described with its
/// approval's step grants and verdict, its graph, and the flows that use a command.
#[test]
fn a_flows_step_reads_and_cancels_round_trip_typed() {
    let manifest = Manifest::load("protocol", "flows").unwrap();
    let mut seen = Vec::new();
    check_cases(&manifest, |case| {
        let Ok(op) = operation_name(&case.covers) else {
            return Ok(());
        };
        if !TYPED_FLOW_CASES.contains(&op) {
            return Ok(());
        }
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        typed_request(input)?;
        let expected = case.expected().ok_or("no expected")?;
        let response = round_trip::<Response>(&expected["response"])?;
        if let Some(result) = response.result {
            round_trip_result(op, &Value::Object(result))?;
        }
        for event in expected["events"].as_array().into_iter().flatten() {
            typed_event(event)?;
        }
        seen.push(op);
        Ok(())
    })
    .unwrap();
    for op in TYPED_FLOW_CASES {
        assert!(seen.contains(&op), "flows.json has no {op} case");
    }
}

/// A flow's approval in force, as `flows.json`'s `command.show` case reports it, has exactly the
/// members the schema requires: its `flow`, each step grant and a grant's mixed scope.
#[test]
fn a_flows_approval_has_exactly_the_schema_members() {
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let required = |path: &str| {
        pointer(&operations, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let manifest = Manifest::load("protocol", "flows").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "command-show-flow")
        .unwrap();
    let shown: ops::CommandShowResult =
        round_trip(&case.expected().unwrap()["response"]["result"]).unwrap();
    let flow = shown.core.approval.unwrap().flow.unwrap();
    let grant = flow
        .step_grants
        .iter()
        .find(|grant| grant.scope.is_some())
        .unwrap();
    for (members, path) in [
        (
            member_names(&flow).unwrap(),
            "/$defs/approval/oneOf/0/properties/flow",
        ),
        (member_names(grant).unwrap(), "/$defs/approved_step_grant"),
        (
            member_names(&grant.scope).unwrap(),
            "/$defs/approved_step_grant/properties/scope/oneOf/0",
        ),
    ] {
        enum_matches(&members, &required(path)).unwrap_or_else(|error| panic!("{path}: {error}"));
    }
}

/// A flow's preview has exactly the members the schema requires, every optional one written: the
/// `flow` member, a step with its child, fan-out and hand-off caps, and an input bound now and one
/// decided at run time. A preview of any other command writes no `flow`.
#[test]
fn a_flows_preview_has_exactly_the_schema_members() {
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let required = |path: &str| {
        pointer(&operations, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let now = ops::PreviewInput::Now {
        value: ops::BoundValue::Text("Downloads".to_owned()),
    };
    let later = ops::PreviewInput::RunTime {
        from: ops::PreviewSource::Output,
        schema: serde_json::json!({"type": "string"})
            .as_object()
            .unwrap()
            .clone(),
    };
    let step = ops::PreviewStep {
        step: "fix".to_owned(),
        kind: ops::StepKind::Call,
        scope: Some("pages".to_owned()),
        child: Some(ops::PreviewChild {
            command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
            kind: ops::PreviewChildKind::Flow,
            name: Some("fix-issue".to_owned()),
        }),
        follows: vec!["scan".to_owned()],
        conditional: true,
        always: false,
        person: Some(overcoil_format::v2::Person::Offer),
        for_each: Some(ops::PreviewForEach {
            over: later.clone(),
            max_items: 20,
            max_parallel: 2,
        }),
        poll: false,
        retry: true,
        detach: Some(ops::PreviewDetach {
            max_live: 3,
            max_per_day: 6,
        }),
        offer_seconds: Some(604_800),
        inputs: [
            ("folder".to_owned(), now.clone()),
            ("issue".to_owned(), later.clone()),
        ]
        .into_iter()
        .collect(),
    };
    let flow = ops::FlowPreview {
        steps: vec![step.clone()],
        truncated: false,
        omitted: 0,
    };
    let read: ops::PreviewStep = round_trip(&serde_json::to_value(&step).unwrap()).unwrap();
    assert_eq!(read, step);
    for (members, path) in [
        (
            member_names(&flow).unwrap(),
            "/$defs/operations/run.preview/result/properties/flow",
        ),
        (member_names(&step).unwrap(), "/$defs/preview_step"),
        (
            member_names(&step.child).unwrap(),
            "/$defs/preview_step/properties/child/oneOf/0",
        ),
        (
            member_names(&step.for_each).unwrap(),
            "/$defs/preview_step/properties/for_each/oneOf/0",
        ),
        (
            member_names(&step.detach).unwrap(),
            "/$defs/preview_step/properties/detach/oneOf/0",
        ),
        (member_names(&now).unwrap(), "/$defs/preview_input/oneOf/0"),
        (
            member_names(&later).unwrap(),
            "/$defs/preview_input/oneOf/1",
        ),
    ] {
        enum_matches(&members, &required(path)).unwrap_or_else(|error| panic!("{path}: {error}"));
    }
    let manifest = Manifest::load("protocol", "examples").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "run-preview")
        .unwrap();
    let preview: ops::RunPreviewResult =
        round_trip(&case.expected().unwrap()["response"]["result"]).unwrap();
    assert!(preview.flow.is_none());
    assert!(!member_names(&preview).unwrap().contains(&"flow".to_owned()));
}

/// A flow's `result.get` carries its flow result: the `result-get-flow-run` case of
/// `spec/protocol/fixtures/flows.json` reads it as data, a flow's run that hasn't ended writes it
/// null, and any other run writes none.
#[test]
fn a_flows_result_carries_its_flow_result() {
    let manifest = Manifest::load("protocol", "flows").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "result-get-flow-run")
        .unwrap();
    let mut result = case.expected().unwrap()["response"]["result"].clone();
    let typed = round_trip::<ops::ResultGetResult>(&result).unwrap();
    let flow_result = typed.flow_result.flatten().unwrap();
    assert_eq!(flow_result["result_step"], "scan");
    assert_eq!(flow_result["summary"], "12 old files");
    result["flow_result"] = Value::Null;
    let running = round_trip::<ops::ResultGetResult>(&result).unwrap();
    assert_eq!(running.flow_result, Some(None));
    result.as_object_mut().unwrap().remove("flow_result");
    let other = round_trip::<ops::ResultGetResult>(&result).unwrap();
    assert_eq!(other.flow_result, None);
}

/// The bounds of an items path the runtime checks `run.cancel`'s `items` against are the
/// schema's.
#[test]
fn an_items_paths_bounds_are_the_schemas() {
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    assert_eq!(
        pointer(
            &operations,
            "/$defs/operations/run.cancel/params/properties/items/oneOf/0/$ref"
        )
        .unwrap(),
        "#/$defs/items_path"
    );
    let path = pointer(&operations, "/$defs/items_path").unwrap();
    assert_eq!(path["maxItems"], ops::ITEMS_PATH_MAX);
    assert_eq!(path["items"]["minimum"], 0);
    assert_eq!(path["items"]["maximum"], ops::ITEM_INDEX_MAX);
}

/// A page's limits are the schema's.
#[test]
fn a_pages_limits_are_the_schemas() {
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let limit = pointer(&operations, "/$defs/page/properties/limit").unwrap();
    assert_eq!(limit["minimum"], 1);
    assert_eq!(limit["maximum"], ops::PAGE_LIMIT_MAX);
    assert_eq!(limit["default"], ops::PAGE_LIMIT_DEFAULT);
}

/// Every operation the crate knows has an example: in `examples.json`, or, for an operation
/// flows add, in `flows.json`.
#[test]
fn examples_cover_every_operation() {
    let covered: Vec<String> = ["examples", "flows"]
        .into_iter()
        .flat_map(|name| Manifest::load("protocol", name).unwrap().cases)
        .map(|case| case.covers)
        .collect();
    for op in OperationName::ALL {
        assert!(
            covered.iter().any(|covers| covers == op.as_str()),
            "no example covers {op}"
        );
    }
}

#[test]
fn valid_envelopes_round_trip_with_their_kind() {
    let manifest = Manifest::load("protocol", "envelopes").unwrap();
    let valid = |case: &overcoil_fixtures::Case| {
        case.expected()
            .and_then(|expected| expected.get("valid"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let mut seen = 0;
    check_cases(&manifest, |case| {
        if !valid(case) {
            return Ok(());
        }
        seen += 1;
        let input = case.input().ok_or("no input")?;
        let bytes = manifest
            .input_bytes(input)
            .map_err(|error| error.to_string())?;
        let payload = frame::payload_object(&bytes).map_err(|error| error.to_string())?;
        let value = Value::Object(payload);
        let envelope = round_trip::<Envelope>(&value)?;
        let kind: EnvelopeKind = serde_json::from_value(case.expected().unwrap()["kind"].clone())
            .map_err(|error| error.to_string())?;
        if envelope.kind() != kind {
            return Err(format!("decoded as {:?}, expected {kind}", envelope.kind()));
        }
        match envelope {
            Envelope::Request(_) => typed_request(&value).map(drop),
            Envelope::Event(_) => typed_event(&value),
            Envelope::Response(_) => Ok(()),
        }
    })
    .unwrap();
    assert!(seen > 0, "envelopes.json has valid cases");
}

#[test]
fn requests_refuse_unknown_and_missing_members() {
    let manifest = Manifest::load("protocol", "envelopes").unwrap();
    for name in ["request-unknown-member", "request-missing-params"] {
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("envelopes.json has {name}"));
        let input = &case.input().unwrap()["json"];
        assert!(
            serde_json::from_value::<Request>(input.clone()).is_err(),
            "{name} deserialized as a request"
        );
    }
}

#[test]
fn frames_decode_or_are_refused_before_the_payload() {
    let manifest = Manifest::load("protocol", "framing").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().ok_or("no input")?;
        let bytes = manifest
            .input_bytes(input)
            .map_err(|error| error.to_string())?;
        let expected = case.expected().ok_or("no expected member")?;
        if let Some(frames) = expected.get("frames").and_then(Value::as_array) {
            let mut decoded = Vec::new();
            let mut rest = bytes.as_slice();
            while !rest.is_empty() {
                let frame = frame::decode(rest)
                    .map_err(|error| error.to_string())?
                    .ok_or("the input ends inside a frame")?;
                let payload =
                    frame::payload_object(frame.payload).map_err(|error| error.to_string())?;
                decoded.push(Value::Object(payload));
                let encoded = frame::encode(frame.payload).map_err(|error| error.to_string())?;
                if encoded != rest[..frame.consumed] {
                    return Err("encoding the payload doesn't give the input bytes".to_owned());
                }
                rest = &rest[frame.consumed..];
            }
            if decoded == *frames {
                Ok(())
            } else {
                Err(format!("decoded {decoded:?}, expected {frames:?}"))
            }
        } else {
            let code = expected["error"].as_str().unwrap_or_default();
            if code != "invalid_frame" {
                return Err(format!("unexpected error {code}"));
            }
            match frame::decode(&bytes) {
                Err(FrameError::LengthOutOfBounds { .. }) => Ok(()),
                other => Err(format!("expected a length out of bounds, got {other:?}")),
            }
        }
    })
    .unwrap();
}

#[test]
fn cli_documents_round_trip_and_carry_their_exit_code() {
    let manifest = Manifest::load("protocol", "exit-codes").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        let document = round_trip::<ResultDocument>(input)?;
        round_trip::<CliDocument>(input)?;
        if document.overcoil_cli != CLI_OUTPUT_VERSION {
            return Err(format!(
                "overcoil_cli {} isn't version 1",
                document.overcoil_cli
            ));
        }
        let expected = case
            .expected()
            .and_then(|e| e["exit_code"].as_i64())
            .ok_or("no exit_code")?;
        if i64::from(document.exit_code) == expected {
            Ok(())
        } else {
            Err(format!(
                "exit_code {} differs from {expected}",
                document.exit_code
            ))
        }
    })
    .unwrap();
}

#[test]
fn hello_and_run_requests_in_other_manifests_round_trip_typed() {
    for (group, path) in [
        ("negotiation", "/hello"),
        ("nested-runs", "/hello"),
        ("deduplication", "/submissions"),
    ] {
        let manifest = Manifest::load("protocol", group).unwrap();
        check_cases(&manifest, |case| {
            let json = case
                .input()
                .and_then(|input| input.get("json"))
                .ok_or("no json input")?;
            let target = json
                .pointer(path)
                .ok_or_else(|| format!("nothing at {path}"))?;
            match target {
                Value::Array(submissions) => {
                    for submission in submissions {
                        typed_request(&submission["request"])?;
                    }
                    Ok(())
                }
                other => typed_request(other).map(drop),
            }
        })
        .unwrap_or_else(|failures| panic!("{group}: {failures}"));
    }
}

#[test]
fn the_error_registry_loads_and_is_consistent() {
    let registry: ErrorRegistry =
        serde_json::from_value(spec_json("protocol/errors.json").unwrap()).unwrap();
    assert_eq!(registry.protocol, PROTOCOL_VERSION);
    assert_eq!(registry.overcoil_cli, CLI_OUTPUT_VERSION);
    let exits: Vec<i32> = registry.exit_codes.iter().map(|row| row.exit).collect();
    let actions: Vec<&str> = registry
        .next_step_actions
        .iter()
        .map(|row| row.action.as_str())
        .collect();
    for code in &registry.codes {
        let exit = code
            .exit
            .unwrap_or_else(|| panic!("{} has no exit code", code.code));
        assert!(
            exits.contains(&exit),
            "{} exits with unlisted {exit}",
            code.code
        );
        assert!(
            actions.contains(&code.next_step.as_str()),
            "{} names unlisted action {}",
            code.code,
            code.next_step
        );
    }
    let schema = spec_json("protocol/cli-output.schema.json").unwrap();
    let listed: Vec<i64> = pointer(&schema, "/$defs/result_document/properties/exit_code/enum")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let mut table: Vec<i64> = exits.iter().map(|exit| i64::from(*exit)).collect();
    table.sort_unstable();
    let mut listed = listed;
    listed.sort_unstable();
    assert_eq!(table, listed, "the exit table and the CLI schema disagree");
    for area in ["policy", "scheduling"] {
        let registry: AreaErrorRegistry =
            serde_json::from_value(spec_json(&format!("{area}/errors.json")).unwrap()).unwrap();
        assert!(!registry.codes.is_empty(), "{area}/errors.json lists codes");
    }
}

#[test]
fn operation_and_event_names_match_the_schema() {
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let operations: Vec<Value> = pointer(&schema, "/$defs/operations")
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .map(|key| Value::String(key.clone()))
        .collect();
    enum_matches(
        &variant_strings(OperationName::ALL).unwrap(),
        &Value::Array(operations),
    )
    .unwrap();
    let events: Vec<Value> = pointer(&schema, "/$defs/events")
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .map(|key| Value::String(key.clone()))
        .collect();
    enum_matches(
        &variant_strings(EventName::ALL).unwrap(),
        &Value::Array(events),
    )
    .unwrap();
    let envelope = spec_json("protocol/envelope.schema.json").unwrap();
    for op in pointer(&envelope, "/$defs/deduplicated_operation/enum")
        .unwrap()
        .as_array()
        .unwrap()
    {
        operation_name(op.as_str().unwrap()).unwrap();
    }
}

#[test]
fn operation_enums_match_the_schema() {
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let checks: Vec<(Vec<String>, &str)> = vec![
        (
            variant_strings(ops::ClientKind::ALL).unwrap(),
            "/$defs/client_kind/enum",
        ),
        (
            variant_strings(ops::EnrollmentState::ALL).unwrap(),
            "/$defs/enrollment_state/enum",
        ),
        (
            variant_strings(ops::SubjectKind::ALL).unwrap(),
            "/$defs/subject_kind/enum",
        ),
        (
            variant_strings(ops::Capability::ALL).unwrap(),
            "/$defs/capability/enum",
        ),
        (
            variant_strings(ops::CatalogueState::ALL).unwrap(),
            "/$defs/catalogue_state/enum",
        ),
        (
            variant_strings(ops::ReviewState::ALL).unwrap(),
            "/$defs/review_state/enum",
        ),
        (
            variant_strings(ops::RunState::ALL).unwrap(),
            "/$defs/run_state/enum",
        ),
        (
            variant_strings(ops::AppView::ALL).unwrap(),
            "/$defs/app_view/enum",
        ),
        (
            variant_strings(ops::AdvisoryKind::ALL).unwrap(),
            "/$defs/advisory_kind/enum",
        ),
        (
            variant_strings(Encoding::ALL).unwrap(),
            "/$defs/encoding/enum",
        ),
        (
            variant_strings(ops::RuntimeState::ALL).unwrap(),
            "/$defs/operations/runtime.status/result/properties/state/enum",
        ),
        (
            variant_strings(ops::HelloState::ALL).unwrap(),
            "/$defs/operations/session.hello/result/properties/state/enum",
        ),
        (
            variant_strings(ops::Integrity::ALL).unwrap(),
            "/$defs/operations/runtime.status/result/properties/integrity/enum",
        ),
        (
            variant_strings(ops::FullDiskAccess::ALL).unwrap(),
            "/$defs/operations/runtime.status/result/properties/full_disk_access/enum",
        ),
        (
            variant_strings(ops::Notifications::ALL).unwrap(),
            "/$defs/notifications/enum",
        ),
        (
            variant_strings(ops::NotificationsRead::ALL).unwrap(),
            "/$defs/operations/runtime.status/params/properties/notifications/enum",
        ),
        (
            variant_strings(ops::EnrollmentProgress::ALL).unwrap(),
            "/$defs/operations/client.enroll.status/result/properties/state/enum",
        ),
        (
            variant_strings(ops::RevisionOrigin::ALL).unwrap(),
            "/$defs/operations/command.revisions/result/properties/items/items/properties/origin/enum",
        ),
        (
            variant_strings(ops::VerificationStatus::ALL).unwrap(),
            "/$defs/operations/example.list/result/properties/verification/items/properties/status/enum",
        ),
        (
            variant_strings(ops::EnvSource::ALL).unwrap(),
            "/$defs/environment_variable/properties/source/enum",
        ),
        (
            variant_strings(ops::UnresolvedFact::ALL).unwrap(),
            "/$defs/operations/run.preview/result/properties/unresolved/items/properties/fact/enum",
        ),
        (
            variant_strings(ops::GateStatus::ALL).unwrap(),
            "/$defs/operations/run.preview/result/properties/gates/items/properties/status/enum",
        ),
        (
            variant_strings(ops::CancelOutcome::ALL).unwrap(),
            "/$defs/cancel_outcome/enum",
        ),
        (
            variant_strings(ops::VerifyState::ALL).unwrap(),
            "/$defs/operations/verify.status/result/properties/state/enum",
        ),
        (
            variant_strings(ops::RootState::ALL).unwrap(),
            "/$defs/folder_state/enum",
        ),
        (
            variant_strings(ops::ExportState::ALL).unwrap(),
            "/$defs/operations/export.status/result/properties/items/items/properties/state/enum",
        ),
        (
            variant_strings(ops::Topic::ALL).unwrap(),
            "/$defs/operations/events.watch/params/properties/topics/items/enum",
        ),
        (
            variant_strings(ops::ResultFileState::ALL).unwrap(),
            "/$defs/task_outcome/oneOf/0/properties/result_file/enum",
        ),
        (
            variant_strings(ops::RequesterKind::ALL).unwrap(),
            "/$defs/run/properties/requested_by/properties/kind/enum",
        ),
        (
            variant_strings(ops::ScopeKind::ALL).unwrap(),
            "/$defs/run/properties/scope_kind/oneOf/0/enum",
        ),
        (
            variant_strings(ops::StepStop::ALL).unwrap(),
            "/$defs/run/properties/parent/properties/stopped_by/enum",
        ),
        (
            variant_strings(ops::FlowStopCause::ALL).unwrap(),
            "/$defs/run/properties/flow/properties/stop/oneOf/0/properties/cause/enum",
        ),
        (
            variant_strings(ops::ConfirmationState::ALL).unwrap(),
            "/$defs/run/properties/confirmation/oneOf/0/properties/state/enum",
        ),
        (
            variant_strings(ConfirmationPolicy::ALL).unwrap(),
            "/$defs/run/properties/confirmation/oneOf/0/properties/policy/enum",
        ),
        (
            variant_strings(ops::FindingSeverity::ALL).unwrap(),
            "/$defs/finding/properties/severity/enum",
        ),
        (
            variant_strings(ops::EnvKind::ALL).unwrap(),
            "/$defs/authored_command/oneOf/0/properties/env/items/properties/kind/enum",
        ),
        (
            variant_strings(ops::ClosingReason::ALL).unwrap(),
            "/$defs/events/session.closing/properties/reason/enum",
        ),
        (
            variant_strings(ops::EndedReason::ALL).unwrap(),
            "/$defs/events/subscription.ended/properties/reason/enum",
        ),
        (
            variant_strings(ops::CatalogueChange::ALL).unwrap(),
            "/$defs/events/catalogue.changed/properties/change/enum",
        ),
        (
            variant_strings(ops::ChildRole::ALL).unwrap(),
            "/$defs/operations/command.graph/result/properties/children/items/properties/kind/enum",
        ),
        (
            variant_strings(ops::EdgeVia::ALL).unwrap(),
            "/$defs/operations/command.graph/result/properties/edges/items/properties/via/enum",
        ),
        (
            variant_strings(ops::PreviewChildKind::ALL).unwrap(),
            "/$defs/preview_step/properties/child/oneOf/0/properties/kind/enum",
        ),
        (
            variant_strings(ops::PreviewSource::ALL).unwrap(),
            "/$defs/preview_input/oneOf/1/properties/from/enum",
        ),
    ];
    for (variants, path) in checks {
        enum_matches(&variants, pointer(&schema, path).unwrap())
            .unwrap_or_else(|error| panic!("{path}: {error}"));
    }
    // Enums the schema lists with a null member: the null is the Option, not a variant.
    for (variants, path) in [
        (
            variant_strings(ops::RunPolicy::ALL).unwrap(),
            "/$defs/effective_policy/enum",
        ),
        (
            variant_strings(ops::TaskStatus::ALL).unwrap(),
            "/$defs/task_outcome/oneOf/0/properties/status/enum",
        ),
    ] {
        let listed: Vec<Value> = pointer(&schema, path)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .filter(|value| !value.is_null())
            .cloned()
            .collect();
        enum_matches(&variants, &Value::Array(listed))
            .unwrap_or_else(|error| panic!("{path}: {error}"));
    }
}

#[test]
fn envelope_enums_match_the_schema() {
    let schema = spec_json("protocol/envelope.schema.json").unwrap();
    enum_matches(
        &variant_strings(Stream::ALL).unwrap(),
        pointer(&schema, "/$defs/chunk/oneOf/0/properties/stream/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Encoding::ALL).unwrap(),
        pointer(&schema, "/$defs/chunk/oneOf/0/properties/encoding/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(DiagnosticSeverity::ALL).unwrap(),
        pointer(&schema, "/$defs/diagnostic/properties/severity/enum").unwrap(),
    )
    .unwrap();
    let cli = spec_json("protocol/cli-output.schema.json").unwrap();
    let events = variant_strings(CliEvent::ALL).unwrap();
    let path = "/$defs/event_document/properties/event/enum";
    enum_matches(&events, pointer(&cli, path).unwrap()).unwrap();
    let _: Chunk = serde_json::from_value(serde_json::json!({
        "kind": "gap", "stream": "stderr", "seq": 2, "offset": 10, "length": 5
    }))
    .unwrap();
    let _: ProtocolError = serde_json::from_value(serde_json::json!({
        "code": "internal_error", "message": "x", "field": null, "spans": [],
        "diagnostics": [], "retryable": false, "next_step": null, "details": {}
    }))
    .unwrap();
}

#[test]
fn the_credential_has_exactly_the_schema_members() {
    let schema = spec_json("protocol/credential.schema.json").unwrap();
    let credential = Credential {
        overcoil_credential: CREDENTIAL_VERSION,
        principal_id: "prn_0000000000000000000000000".to_owned(),
        name: "cli".to_owned(),
        key: "fake".to_owned(),
        enrollment_id: "enr_0000000000000000000000000".to_owned(),
        created_at: "2026-01-01T00:00:00Z".to_owned(),
    };
    enum_matches(
        &member_names(&credential).unwrap(),
        pointer(&schema, "/required").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(&schema, "/properties/overcoil_credential/const").unwrap(),
        &Value::from(CREDENTIAL_VERSION)
    );
}

#[test]
fn accepted_schedule_proposals_round_trip() {
    let manifest = Manifest::load("scheduling", "proposals").unwrap();
    let mut accepted = 0;
    check_cases(&manifest, |case| {
        let verdict = case
            .expected()
            .and_then(|e| e["verdict"].as_str())
            .unwrap_or_default();
        if verdict != "accepted" {
            return Ok(());
        }
        accepted += 1;
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        let proposal = round_trip::<Proposal>(input)?;
        if proposal.overcoil_schedule != SCHEDULE_VERSION {
            return Err("an accepted proposal carries version 1".to_owned());
        }
        let missed = case.expected().unwrap()["missed"].clone();
        let effective = proposal.missed.unwrap_or(Missed::Skip);
        if serde_json::to_value(effective).map_err(|e| e.to_string())? == missed {
            Ok(())
        } else {
            Err(format!("missed policy differs from {missed}"))
        }
    })
    .unwrap();
    assert!(accepted > 0, "proposals.json has accepted cases");
}

#[test]
fn timings_in_occurrence_and_timeline_cases_round_trip() {
    let occurrences = Manifest::load("scheduling", "occurrences").unwrap();
    check_cases(&occurrences, |case| {
        let timing = case
            .input()
            .and_then(|i| i.pointer("/json/timing"))
            .ok_or("no timing")?;
        round_trip::<Timing>(timing).map(drop)
    })
    .unwrap();
    let timelines = Manifest::load("scheduling", "timelines").unwrap();
    check_cases(&timelines, |case| {
        let schedules = case
            .input()
            .and_then(|i| i.pointer("/json/schedules"))
            .and_then(Value::as_array)
            .ok_or("no schedules")?;
        for schedule in schedules {
            round_trip::<Timing>(&schedule["timing"])?;
            if let Some(missed) = schedule.get("missed") {
                round_trip::<Missed>(missed)?;
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn scheduling_enums_match_the_schema_and_registries() {
    let schema = spec_json("scheduling/schedule.schema.json").unwrap();
    enum_matches(
        &variant_strings(ScheduleState::ALL).unwrap(),
        pointer(&schema, "/$defs/state/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(OccurrenceOutcome::ALL).unwrap(),
        pointer(&schema, "/$defs/outcome/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Weekday::ALL).unwrap(),
        pointer(&schema, "/$defs/weekday/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Overlap::ALL).unwrap(),
        pointer(&schema, "/$defs/overlap/enum").unwrap(),
    )
    .unwrap();
    // A proposal and a schedule object that leave the choice out read as its default.
    assert_eq!(
        pointer(&schema, "/$defs/proposal/properties/overlap/default").unwrap(),
        &serde_json::to_value(Overlap::default()).unwrap()
    );
    assert_eq!(
        pointer(&schema, "/$defs/schedule/properties/overlap/default").unwrap(),
        &serde_json::to_value(Overlap::default()).unwrap()
    );
    assert_eq!(
        pointer(
            &schema,
            "/$defs/proposal/properties/overcoil_schedule/const"
        )
        .unwrap(),
        &Value::from(SCHEDULE_VERSION)
    );
    let states = spec_json("scheduling/states.json").unwrap();
    let listed: Vec<Value> = states["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|state| state["state"].clone())
        .collect();
    enum_matches(
        &variant_strings(ScheduleState::ALL).unwrap(),
        &Value::Array(listed),
    )
    .unwrap();
    let reasons = spec_json("scheduling/reasons.json").unwrap();
    let listed: Vec<Value> = reasons["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|outcome| outcome["outcome"].clone())
        .collect();
    enum_matches(
        &variant_strings(OccurrenceOutcome::ALL).unwrap(),
        &Value::Array(listed),
    )
    .unwrap();
}

#[test]
fn presence_shapes_have_exactly_the_schema_members() {
    // presence.json describes decisions, not assertion objects, so the shapes are checked against
    // the schema's member lists.
    let schema = spec_json("policy/presence.schema.json").unwrap();
    let assertion = PresenceAssertion {
        presence_assertion: PRESENCE_ASSERTION_VERSION,
        challenge: "fake".to_owned(),
        decision_fingerprint: "0".repeat(64),
        method: PresenceMethod::Biometry,
        authenticated_at: "2026-01-01T00:00:00Z".to_owned(),
    };
    enum_matches(
        &member_names(&assertion).unwrap(),
        pointer(&schema, "/$defs/presence_assertion/required").unwrap(),
    )
    .unwrap();
    let challenge = PresenceChallenge {
        presence_assertion: PRESENCE_ASSERTION_VERSION,
        challenge: "fake".to_owned(),
        decision_fingerprint: "0".repeat(64),
        issued_at: "2026-01-01T00:00:00Z".to_owned(),
        expires_at: "2026-01-01T00:02:00Z".to_owned(),
    };
    enum_matches(
        &member_names(&challenge).unwrap(),
        pointer(&schema, "/$defs/presence_challenge/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(PresenceMethod::ALL).unwrap(),
        pointer(&schema, "/$defs/presence_assertion/properties/method/enum").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(
            &schema,
            "/$defs/presence_assertion/properties/presence_assertion/const"
        )
        .unwrap(),
        &Value::from(PRESENCE_ASSERTION_VERSION)
    );
}

/// `decision.set_schedule_timing`'s parameters for a daily timing, naming `reacknowledge`.
#[expect(clippy::unwrap_used, reason = "a test helper over a literal timing")]
fn timing_params(
    command_id: &str,
    reacknowledge: Vec<Reacknowledgment>,
) -> DecisionSetScheduleTimingParams {
    DecisionSetScheduleTimingParams {
        command_id: command_id.to_owned(),
        schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
        timing: serde_json::from_value(
            serde_json::json!({"kind": "daily", "times": ["09:00"], "time_zone": "UTC"}),
        )
        .unwrap(),
        expected_revision: "0".repeat(64),
        reacknowledge,
        presence: None,
    }
}

/// `decision.set_schedule_timing`'s result, with no schedule and the admissions `appended`.
fn timing_result(
    command_id: &str,
    appended: Option<Vec<Readmitted>>,
) -> DecisionSetScheduleTimingResult {
    DecisionSetScheduleTimingResult {
        command_id: command_id.to_owned(),
        schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
        full_file_revision: "0".repeat(64),
        seq: 4,
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        generation: 2,
        decision_fingerprint: "0".repeat(64),
        appended,
        schedule: None,
    }
}

#[test]
fn decision_shapes_have_exactly_the_schema_members() {
    // The decisions schema has no example cases; each type is checked against the member lists
    // its operation's schema gives.
    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let operations: Vec<Value> = pointer(&schema, "/$defs/operations")
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .map(|key| Value::String(key.clone()))
        .collect();
    // Remove with the approval endpoint operations. Keep every schema and surface check.
    const ELIGIBILITY_DECISIONS: [&str; 2] = ["decision.eligibility", "eligibility.list"];
    let mut names: Vec<String> = APPROVAL_ONLY.iter().map(|op| (*op).to_owned()).collect();
    for op in ELIGIBILITY_DECISIONS {
        assert!(!APPROVAL_ONLY.contains(&op), "{op} is implemented");
        assert!(operations.iter().any(|value| value == op), "{op}");
        names.push(op.to_owned());
    }
    // The app-only writers must remove these exceptions as soon as they exist.
    const PENDING_OUTPUT_DECISIONS: [&str; 2] = [
        "decision.register_output_folder",
        "decision.remove_output_folder",
    ];
    for name in PENDING_OUTPUT_DECISIONS {
        assert!(!APPROVAL_ONLY.contains(&name));
        names.push(name.to_owned());
    }
    enum_matches(&names, &Value::Array(operations)).unwrap();

    let required = |path: &str| {
        pointer(&schema, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let command_id = "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b".to_owned();
    let admission = AdmissionDecision {
        command_id: command_id.clone(),
        executable_digest: "0".repeat(64),
        schema_digest: "0".repeat(64),
        policy: ops::RunPolicy::Confirm,
        scope: None,
        target: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
        examples_override: false,
        children: None,
        step_grants: None,
        approve_children: Vec::new(),
        reacknowledge: Vec::new(),
    };
    let save = ProfileSaveDecision {
        name: "tools".to_owned(),
        base_revision: None,
        profile: serde_json::Map::new(),
    };
    let delete = ProfileDeleteDecision {
        name: "tools".to_owned(),
        revision: 1,
    };
    let recovery = RecoveryDecision {
        resolution: RecoveryResolution::Retrust,
    };
    let result = DecisionProfileResult {
        seq: 1,
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        name: "tools".to_owned(),
        revision: 1,
        decision_fingerprint: "0".repeat(64),
        needs_acknowledgment: Vec::new(),
    };
    let pending = PendingRun {
        run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned(),
        command: ops::CommandSummary {
            id: admission.command_id.clone(),
            root: "work".to_owned(),
            name: "weekly-report".to_owned(),
            title: Some("Weekly report".to_owned()),
        },
        requested_by: PendingRequester::Principal(Requester {
            principal_id: "prn_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            name: "cli".to_owned(),
        }),
        requested_at: "2026-01-01T00:00:00Z".to_owned(),
        expires_at: "2026-01-01T00:05:00Z".to_owned(),
        policy: ConfirmationPolicy::Confirm,
        run_setting: overcoil_format::RunSetting::TouchId,
        inputs: ops::Inputs::new(),
        invocation: PendingDispatch::Process(PendingInvocation {
            runner: overcoil_format::Runner::Argv,
            executable: "/usr/bin/printf".to_owned(),
            argv: Vec::new(),
            cwd: "/Users/example".to_owned(),
            environment: Vec::new(),
            profiles: Vec::new(),
            timeout_seconds: 60,
        }),
        target: None,
        invocation_fingerprint: "0".repeat(64),
    };
    let step_requester = PendingRequester::Step(StepRequester {
        flow_run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k9".to_owned(),
        step: "publish".to_owned(),
        items: Vec::new(),
    });
    let flow_invocation = PendingDispatch::Flow(PendingFlowInvocation {
        runner: FlowRunner::Flow,
        children: vec![PinnedChild {
            command_id: admission.command_id.clone(),
            executable_digest: "0".repeat(64),
            generation: 1,
        }],
        timeout_seconds: 3600,
    });
    let enrollment = EnrollmentDecision {
        enrollment_id: "enr_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
        name: "claude-code".to_owned(),
        capabilities: vec![ops::Capability::CatalogueRead],
        writable_roots: Vec::new(),
        grants: Vec::new(),
    };
    let principal = ops::Principal {
        principal_id: "prn_01j8x3p0a2b4c6d8e0f2g4h6j8".to_owned(),
        name: "claude-code".to_owned(),
        kind: ops::ClientKind::Mcp,
        display_name: "Claude Code".to_owned(),
        capabilities: vec![ops::Capability::CatalogueRead],
        writable_roots: Vec::new(),
    };
    let capability = CapabilityDecision {
        principal_id: principal.principal_id.clone(),
        capability: ops::Capability::RunsObserveScheduled,
    };
    let pending_enrollment = PendingEnrollment {
        enrollment_id: enrollment.enrollment_id.clone(),
        principal_id: principal.principal_id.clone(),
        name: "claude-code".to_owned(),
        kind: ops::ClientKind::Mcp,
        display_name: "Claude Code".to_owned(),
        client_version: "0.1.0".to_owned(),
        claimed_info: serde_json::Map::new(),
        pairing_code: "K7F3-QX9M".to_owned(),
        proposed_capabilities: vec![ops::Capability::CatalogueRead],
        begun_at: "2026-01-01T00:00:00Z".to_owned(),
        expires_at: "2026-01-01T00:10:00Z".to_owned(),
    };
    let checks: Vec<(Vec<String>, &str)> = vec![
        (
            member_names(&admission).unwrap(),
            "/$defs/admission_decision",
        ),
        (member_names(&save).unwrap(), "/$defs/profile_save_decision"),
        (
            member_names(&delete).unwrap(),
            "/$defs/profile_delete_decision",
        ),
        (member_names(&result).unwrap(), "/$defs/profile_result"),
        (
            member_names(&DecisionAdmitParams {
                decision: admission.clone(),
                readmit: Vec::new(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.admit/params",
        ),
        (
            member_names(&DecisionAdmitResult {
                seq: 1,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                generation: 1,
                decision_fingerprint: "0".repeat(64),
                readmitted: None,
                appended: None,
            })
            .unwrap(),
            "/$defs/operations/decision.admit/result",
        ),
        (
            member_names(&DecisionRejectParams {
                command_id: command_id.clone(),
                note: "no".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.reject/params",
        ),
        (
            member_names(&DecisionRejectResult {
                command_id: command_id.clone(),
                full_file_revision: "0".repeat(64),
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.reject/result",
        ),
        (
            member_names(&DecisionProfileSaveParams {
                request_id: None,
                decision: save.clone(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.profile_save/params",
        ),
        (
            member_names(&DecisionProfileDeleteParams {
                request_id: None,
                decision: delete.clone(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.profile_delete/params",
        ),
        (
            member_names(&DecisionConfirmRunParams {
                run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned(),
                answer: RunAnswer::Confirm,
                invocation_fingerprint: "0".repeat(64),
                target: None,
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.confirm_run/params",
        ),
        (
            member_names(&DecisionConfirmRunResult {
                run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned(),
                answer: RunAnswer::Decline,
                state: ops::RunState::Rejected,
                answered_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.confirm_run/result",
        ),
        (member_names(&pending).unwrap(), "/$defs/pending_run"),
        (
            member_names(&pending.requested_by).unwrap(),
            "/$defs/pending_run/properties/requested_by/oneOf/0",
        ),
        (
            member_names(&step_requester).unwrap(),
            "/$defs/pending_run/properties/requested_by/oneOf/1",
        ),
        (
            member_names(&pending.invocation).unwrap(),
            "/$defs/pending_process",
        ),
        (
            member_names(&flow_invocation).unwrap(),
            "/$defs/pending_flow",
        ),
        (
            member_names(&RunPendingResult {
                runs: vec![pending.clone()],
            })
            .unwrap(),
            "/$defs/operations/run.pending/result",
        ),
        (
            member_names(&DecisionChallengeParams::admission(admission)).unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/0",
        ),
        (
            member_names(&DecisionChallengeParams::profile_save(save)).unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/1",
        ),
        (
            member_names(&DecisionChallengeParams::profile_delete(delete)).unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/2",
        ),
        (
            member_names(&DecisionChallengeParams::recover(recovery)).unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/3",
        ),
        (member_names(&recovery).unwrap(), "/$defs/recovery_decision"),
        (
            member_names(&DecisionRecoverParams {
                decision: recovery,
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.recover/params",
        ),
        (
            member_names(&DecisionRecoverResult {
                resolution: RecoveryResolution::Reset,
                seq: 1,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                carried: 0,
                decision_fingerprint: "0".repeat(64),
            })
            .unwrap(),
            "/$defs/operations/decision.recover/result",
        ),
        (
            member_names(&enrollment).unwrap(),
            "/$defs/enrollment_decision",
        ),
        (
            member_names(&DecisionChallengeParams::enroll_client(enrollment.clone())).unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/4",
        ),
        (
            member_names(&DecisionEnrollClientParams {
                decision: enrollment.clone(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.enroll_client/params",
        ),
        (
            member_names(&DecisionEnrollClientResult {
                seq: 1,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                principal: principal.clone(),
                decision_fingerprint: "0".repeat(64),
            })
            .unwrap(),
            "/$defs/operations/decision.enroll_client/result",
        ),
        (
            member_names(&DecisionRejectClientParams {
                enrollment_id: enrollment.enrollment_id.clone(),
                note: None,
            })
            .unwrap(),
            "/$defs/operations/decision.reject_client/params",
        ),
        (
            member_names(&DecisionRejectClientResult {
                enrollment_id: enrollment.enrollment_id.clone(),
                state: RejectedState::Rejected,
                decided_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.reject_client/result",
        ),
        (
            member_names(&DecisionRevokeClientParams {
                principal_id: principal.principal_id.clone(),
                running_flows: None,
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.revoke_client/params",
        ),
        (
            member_names(&DecisionRevokeClientResult {
                seq: 2,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                principal_id: principal.principal_id.clone(),
            })
            .unwrap(),
            "/$defs/operations/decision.revoke_client/result",
        ),
        (
            member_names(&capability).unwrap(),
            "/$defs/capability_decision",
        ),
        (
            member_names(&DecisionChallengeParams::grant_capability(
                capability.clone(),
            ))
            .unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/7",
        ),
        (
            member_names(&DecisionGrantCapabilityParams {
                request_id: None,
                decision: capability.clone(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.grant_capability/params",
        ),
        (
            member_names(&DecisionGrantCapabilityResult {
                seq: 3,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                principal: principal.clone(),
                decision_fingerprint: "0".repeat(64),
            })
            .unwrap(),
            "/$defs/operations/decision.grant_capability/result",
        ),
        (
            member_names(&DecisionWithdrawCapabilityParams {
                principal_id: principal.principal_id.clone(),
                capability: ops::Capability::RunsObserveScheduled,
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.withdraw_capability/params",
        ),
        (
            member_names(&DecisionWithdrawCapabilityResult {
                seq: 4,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                principal: principal.clone(),
            })
            .unwrap(),
            "/$defs/operations/decision.withdraw_capability/result",
        ),
        (
            member_names(&DecisionDisableCommandParams {
                command_id: command_id.clone(),
                disabled: true,
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.disable_command/params",
        ),
        (
            member_names(&DecisionDisableCommandResult {
                seq: 3,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                command_id: command_id.clone(),
                disabled: true,
            })
            .unwrap(),
            "/$defs/operations/decision.disable_command/result",
        ),
        (
            member_names(&DecisionCommandSettingsParams {
                command_id: command_id.clone(),
                allow_parallel_runs: true,
            })
            .unwrap(),
            "/$defs/operations/decision.command_settings/params",
        ),
        (
            member_names(&DecisionCommandSettingsResult {
                seq: 3,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                command_id: command_id.clone(),
                allow_parallel_runs: true,
            })
            .unwrap(),
            "/$defs/operations/decision.command_settings/result",
        ),
        (
            member_names(&DecisionRevokeAdmissionParams {
                command_id: command_id.clone(),
            })
            .unwrap(),
            "/$defs/operations/decision.revoke_admission/params",
        ),
        (
            member_names(&DecisionRevokeAdmissionResult {
                seq: 4,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                command_id: command_id.clone(),
                generation: 1,
            })
            .unwrap(),
            "/$defs/operations/decision.revoke_admission/result",
        ),
        (
            member_names(&DecisionArchiveCommandParams {
                command_id: command_id.clone(),
                full_file_revision: "0".repeat(64),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.archive_command/params",
        ),
        (
            member_names(&DecisionArchiveCommandResult {
                command_id: command_id.clone(),
                full_file_revision: "0".repeat(64),
                archived_at: "2026-01-01T00:00:00Z".to_owned(),
                seq: None,
                review_state: ops::ReviewState::Archived,
            })
            .unwrap(),
            "/$defs/operations/decision.archive_command/result",
        ),
        (
            member_names(&DecisionRestoreCommandParams {
                command_id: command_id.clone(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.restore_command/params",
        ),
        (
            member_names(&DecisionSetButtonsParams {
                command_id: command_id.clone(),
                buttons: vec![overcoil_format::Button::Raycast],
                expected_revision: "0".repeat(64),
                reacknowledge: Vec::new(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.set_buttons/params",
        ),
        (
            member_names(&DecisionSetButtonsResult {
                command_id: command_id.clone(),
                full_file_revision: "0".repeat(64),
                buttons: vec![overcoil_format::Button::Raycast],
                seq: None,
            })
            .unwrap(),
            "/$defs/operations/decision.set_buttons/result",
        ),
        (
            member_names(&timing_params(&command_id, Vec::new())).unwrap(),
            "/$defs/operations/decision.set_schedule_timing/params",
        ),
        (
            member_names(&timing_result(&command_id, None)).unwrap(),
            "/$defs/operations/decision.set_schedule_timing/result",
        ),
        (
            member_names(&timing_params(&command_id, Vec::new()).decision()).unwrap(),
            "/$defs/set_schedule_timing_decision",
        ),
        (
            member_names(&DisableCommandDecision {
                command_id: command_id.clone(),
                disabled: false,
            })
            .unwrap(),
            "/$defs/disable_command_decision",
        ),
        (
            member_names(&RestoreCommandDecision {
                command_id: command_id.clone(),
            })
            .unwrap(),
            "/$defs/restore_command_decision",
        ),
        (
            member_names(&SetButtonsDecision {
                command_id: command_id.clone(),
                buttons: Vec::new(),
                expected_revision: "0".repeat(64),
                reacknowledge: Vec::new(),
            })
            .unwrap(),
            "/$defs/set_buttons_decision",
        ),
        (
            member_names(&DecisionRestoreCommandResult {
                command_id: command_id.clone(),
                source: ops::Source {
                    root: "home".to_owned(),
                    path: "a.md".to_owned(),
                },
                full_file_revision: "0".repeat(64),
                restored_at: "2026-01-01T00:00:00Z".to_owned(),
                review_state: ops::ReviewState::Proposed,
            })
            .unwrap(),
            "/$defs/operations/decision.restore_command/result",
        ),
        (
            member_names(&DecisionSecretSetParams {
                slot: "fake_slot".to_owned(),
                value: "fake-value".to_owned(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.secret_set/params",
        ),
        (
            member_names(&DecisionSecretSetResult {
                slot: "fake_slot".to_owned(),
                replaced: false,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                rotated_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.secret_set/result",
        ),
        (
            member_names(&DecisionSecretRemoveParams {
                slot: "fake_slot".to_owned(),
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.secret_remove/params",
        ),
        (
            member_names(&DecisionSecretRemoveResult {
                slot: "fake_slot".to_owned(),
                removed_at: "2026-01-01T00:00:00Z".to_owned(),
                grants: Vec::new(),
            })
            .unwrap(),
            "/$defs/operations/decision.secret_remove/result",
        ),
        (
            member_names(&DecisionShareRepairPackageParams {
                repair_package_id: "rpk_01j8x6a0b2c4d6e8f0g2h4j6k8".to_owned(),
                principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.share_repair_package/params",
        ),
        (
            member_names(&DecisionShareRepairPackageResult {
                repair_package_id: "rpk_01j8x6a0b2c4d6e8f0g2h4j6k8".to_owned(),
                shared_with: vec!["prn_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned()],
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.share_repair_package/result",
        ),
        (
            member_names(&DecisionWriteRepairFileParams {
                repair_package_id: "rpk_01j8x6a0b2c4d6e8f0g2h4j6k8".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.write_repair_file/params",
        ),
        (
            member_names(&DecisionWriteRepairFileResult {
                repair_package_id: "rpk_01j8x6a0b2c4d6e8f0g2h4j6k8".to_owned(),
                run_id: "run_01j8x6a0b2c4d6e8f0g2h4j6k8".to_owned(),
                path: "/s/fixes/run_01j8x6a0b2c4d6e8f0g2h4j6k8.json".to_owned(),
                written_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            "/$defs/operations/decision.write_repair_file/result",
        ),
        (
            member_names(&pending_enrollment).unwrap(),
            "/$defs/pending_enrollment",
        ),
        (
            member_names(&ClientPendingResult {
                enrollments: vec![pending_enrollment.clone()],
            })
            .unwrap(),
            "/$defs/operations/client.pending/result",
        ),
    ];
    for (members, path) in checks {
        enum_matches(&members, &required(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    // A timing decision that re-acknowledges a flow writes every member its schema has.
    let flows = vec![Reacknowledgment {
        command_id: command_id.clone(),
    }];
    let readmitted = Readmitted {
        command_id: command_id.clone(),
        seq: 9,
        generation: 2,
    };
    for (members, path) in [
        (
            member_names(&timing_params(&command_id, flows.clone())).unwrap(),
            "/$defs/operations/decision.set_schedule_timing/params",
        ),
        (
            member_names(&timing_params(&command_id, flows.clone()).decision()).unwrap(),
            "/$defs/set_schedule_timing_decision",
        ),
        (
            member_names(&timing_result(&command_id, Some(vec![readmitted]))).unwrap(),
            "/$defs/operations/decision.set_schedule_timing/result",
        ),
    ] {
        enum_matches(
            &members,
            &Value::Array(
                pointer(&schema, &format!("{path}/properties"))
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(|key| Value::String(key.clone()))
                    .collect(),
            ),
        )
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    // The optional choice for a withdrawn principal's running flows and the assertion the
    // settings file may ask for, present, are the members the schema adds to the required ones.
    let revoke = "/$defs/operations/decision.revoke_client/params/properties";
    enum_matches(
        &member_names(&DecisionRevokeClientParams {
            principal_id: principal.principal_id.clone(),
            running_flows: Some(RunningFlows::Finish),
            presence: Some(overcoil_protocol::presence::PresenceAssertion {
                presence_assertion: overcoil_protocol::presence::PRESENCE_ASSERTION_VERSION,
                challenge: "fake".to_owned(),
                decision_fingerprint: "0".repeat(64),
                method: overcoil_protocol::presence::PresenceMethod::Biometry,
                authenticated_at: "2026-01-01T00:00:00Z".to_owned(),
            }),
        })
        .unwrap(),
        &Value::Array(
            pointer(&schema, revoke)
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .map(Value::from)
                .collect(),
        ),
    )
    .unwrap();
    // No surface but the approval endpoint names a human decision: the protocol endpoint's
    // operations and the MCP tools list none of them.
    let protocol_ops = pointer(
        &spec_json("protocol/operations.schema.json").unwrap(),
        "/$defs/operations",
    )
    .unwrap()
    .clone();
    let surface = spec_json("mcp/surface.json").unwrap();
    for op in APPROVAL_ONLY
        .iter()
        .chain(&ELIGIBILITY_DECISIONS)
        .chain(&PENDING_OUTPUT_DECISIONS)
    {
        assert!(protocol_ops.get(op).is_none(), "{op}");
        assert!(
            variant_strings(OperationName::ALL)
                .unwrap()
                .iter()
                .all(|name| name != op),
            "{op}"
        );
        assert!(!surface.to_string().contains(&format!("\"{op}\"")), "{op}");
    }
    // The code enums the new shapes carry are the schema's lists.
    enum_matches(
        &variant_strings(RunAnswer::ALL).unwrap(),
        pointer(
            &schema,
            "/$defs/operations/decision.confirm_run/params/properties/answer/enum",
        )
        .unwrap(),
    )
    .unwrap();
    // The recovery's resolution and the lockdown's cause are the record schema's lists.
    let record = spec_json("policy/record.schema.json").unwrap();
    enum_matches(
        &variant_strings(RecoveryResolution::ALL).unwrap(),
        pointer(&record, "/$defs/recovery_resolution/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ops::LockdownCause::ALL).unwrap(),
        pointer(&record, "/$defs/lockdown_cause/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ConfirmationPolicy::ALL).unwrap(),
        pointer(&schema, "/$defs/pending_run/properties/policy/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(RejectedState::ALL).unwrap(),
        &Value::Array(vec![
            pointer(
                &schema,
                "/$defs/operations/decision.reject_client/result/properties/state/const",
            )
            .unwrap()
            .clone(),
        ]),
    )
    .unwrap();
    // A pending enrollment's kind is the kind a client may enroll as, the kinds the capability
    // registry proposes a set for.
    let protocol = spec_json("protocol/operations.schema.json").unwrap();
    let begin_kinds = pointer(
        &protocol,
        "/$defs/operations/client.enroll.begin/params/properties/kind/enum",
    )
    .unwrap()
    .clone();
    let registry = spec_json("protocol/capabilities.json").unwrap();
    let registry_kinds: Vec<String> = registry["proposed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|set| set["kind"].as_str().unwrap().to_owned())
        .collect();
    enum_matches(&registry_kinds, &begin_kinds).unwrap();
    for kind in &registry_kinds {
        let kind = ops::ClientKind::ALL
            .iter()
            .copied()
            .find(|k| k.as_str() == kind)
            .unwrap();
        assert!(capabilities::proposed(kind).is_ok(), "{kind:?}");
    }
    for op in ["decision.profile_save", "decision.profile_delete"] {
        assert_eq!(
            pointer(&schema, &format!("/$defs/operations/{op}/result/$ref")).unwrap(),
            "#/$defs/profile_result"
        );
    }
}

#[test]
fn schedule_decision_shapes_have_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{
        DecisionScheduleParams, DecisionScheduleResult, ScheduleChoice, ScheduleDecision,
    };

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let required = |path: &str| {
        pointer(&schema, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    // One variant per member of the schema's oneOf, in its order, each tagged with its `const`.
    let variants = [
        ScheduleDecision::Pause {
            running_flows: None,
        },
        ScheduleDecision::Resume {
            generation: Some(2),
        },
    ];
    let branches = pointer(&schema, "/$defs/schedule_decision/oneOf")
        .unwrap()
        .as_array()
        .unwrap()
        .len();
    assert_eq!(variants.len(), branches);
    for (index, variant) in variants.iter().enumerate() {
        let path = format!("/$defs/schedule_decision/oneOf/{index}");
        enum_matches(&member_names(variant).unwrap(), &required(&path))
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(
            serde_json::to_value(variant).unwrap()["kind"],
            *pointer(&schema, &format!("{path}/properties/kind/const")).unwrap(),
            "{path}"
        );
    }
    let choice = ScheduleChoice {
        schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
        decision: ScheduleDecision::Pause {
            running_flows: None,
        },
    };
    let result = DecisionScheduleResult {
        schedule_id: choice.schedule_id.clone(),
        seq: None,
        recorded_at: None,
        decision_fingerprint: None,
        schedule: None,
    };
    let checks: Vec<(Vec<String>, &str)> = vec![
        (member_names(&choice).unwrap(), "/$defs/schedule_choice"),
        (
            member_names(&DecisionChallengeParams::schedule(choice.clone())).unwrap(),
            "/$defs/operations/decision.challenge/params/oneOf/5",
        ),
        (
            member_names(&DecisionScheduleParams {
                schedule_id: choice.schedule_id.clone(),
                decision: ScheduleDecision::Pause {
                    running_flows: None,
                },
                presence: None,
            })
            .unwrap(),
            "/$defs/operations/decision.schedule/params",
        ),
        (
            member_names(&result).unwrap(),
            "/$defs/operations/decision.schedule/result",
        ),
    ];
    for (members, path) in checks {
        enum_matches(&members, &required(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    // The optional members, present, are every member the schema names.
    let properties = |path: &str| -> Value {
        pointer(&schema, &format!("{path}/properties"))
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .map(Value::from)
            .collect()
    };
    let full: Vec<(Vec<String>, &str)> = vec![
        (
            member_names(&ScheduleDecision::Pause {
                running_flows: Some(RunningFlows::Finish),
            })
            .unwrap(),
            "/$defs/schedule_decision/oneOf/0",
        ),
        (
            member_names(&DecisionScheduleResult {
                seq: Some(8),
                ..result
            })
            .unwrap(),
            "/$defs/operations/decision.schedule/result",
        ),
    ];
    for (members, path) in full {
        enum_matches(&members, &properties(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    enum_matches(
        &variant_strings(RunningFlows::ALL).unwrap(),
        pointer(&schema, "/$defs/running_flows/enum").unwrap(),
    )
    .unwrap();
}

#[test]
fn the_readmission_shapes_have_exactly_the_schema_members() {
    // Every member is written here, the optional ones included, so each type is compared with
    // the whole of its schema object: a command's prior approval, and `decision.admit` and
    // `decision.challenge` re-approving several commands together.
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let decisions = spec_json("policy/decisions.schema.json").unwrap();
    let properties = |document: &Value, path: &str| -> Value {
        Value::Array(
            pointer(document, &format!("{path}/properties"))
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .map(|key| Value::String(key.clone()))
                .collect(),
        )
    };
    let payload = || {
        let mut payload = serde_json::Map::new();
        payload.insert("kind".to_owned(), Value::from("admission"));
        payload
    };
    let prior = ops::PriorApproval {
        generation: 2,
        recorded_at: "2026-09-12T08:00:00Z".to_owned(),
        policy: ops::RunPolicy::AllowScoped,
        target: None,
        scope: Some(serde_json::Map::new()),
        profiles: vec![ops::ProfileUse {
            name: "local-bin".to_owned(),
            revision: 1,
        }],
        secret_grants: vec![ops::SecretGrant {
            slot: "report-token".to_owned(),
            variable: "REPORT_TOKEN".to_owned(),
        }],
    };
    for listed in [
        properties(&operations, "/$defs/prior_approval"),
        pointer(&operations, "/$defs/prior_approval/required")
            .unwrap()
            .clone(),
    ] {
        enum_matches(&member_names(&prior).unwrap(), &listed).unwrap();
    }
    enum_matches(
        &member_names(&prior.secret_grants[0]).unwrap(),
        pointer(
            &spec_json("policy/record.schema.json").unwrap(),
            "/$defs/secret_grant/required",
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(
            &operations,
            "/$defs/command_core/properties/prior_approval/$ref"
        )
        .unwrap(),
        "#/$defs/prior_approval"
    );

    let admission = AdmissionDecision {
        command_id: "00000000-0000-4000-8000-000000000001".to_owned(),
        executable_digest: "1".repeat(64),
        schema_digest: "2".repeat(64),
        policy: ops::RunPolicy::Confirm,
        scope: None,
        target: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
        examples_override: false,
        children: None,
        step_grants: None,
        approve_children: Vec::new(),
        reacknowledge: Vec::new(),
    };
    let further = AdmissionDecision {
        command_id: "00000000-0000-4000-8000-000000000002".to_owned(),
        ..admission.clone()
    };
    enum_matches(
        &member_names(&DecisionAdmitParams {
            decision: admission.clone(),
            readmit: vec![further.clone()],
            presence: None,
        })
        .unwrap(),
        &properties(&decisions, "/$defs/operations/decision.admit/params"),
    )
    .unwrap();
    enum_matches(
        &member_names(&DecisionChallengeParams::readmission(
            admission,
            vec![further],
        ))
        .unwrap(),
        &properties(
            &decisions,
            "/$defs/operations/decision.challenge/params/oneOf/0",
        ),
    )
    .unwrap();
    let readmission = Readmission { payload: payload() };
    enum_matches(
        &member_names(&readmission).unwrap(),
        &properties(&decisions, "/$defs/admission_payloads"),
    )
    .unwrap();
    let mut challenge = member_names(&DecisionChallengeResult {
        challenge: overcoil_protocol::presence::PresenceChallenge {
            presence_assertion: 1,
            challenge: "c".to_owned(),
            decision_fingerprint: "0".repeat(64),
            issued_at: "2026-01-01T00:00:00Z".to_owned(),
            expires_at: "2026-01-01T00:02:00Z".to_owned(),
        },
        payload: Some(payload()),
        readmissions: Some(vec![readmission.clone()]),
        child_admissions: Some(vec![readmission.clone()]),
        reacknowledgments: Some(vec![readmission]),
        setting_changes: Some(vec![payload()]),
    })
    .unwrap();
    // A constructor with the output review must replace the pending member.
    const PENDING_OUTPUT_REVIEW: [&str; 1] = ["output_folder"];
    for name in PENDING_OUTPUT_REVIEW {
        assert!(!challenge.iter().any(|member| member == name));
        challenge.push(name.to_owned());
    }
    // Remove once the challenge carries the reviewer grants authorized during enrollment.
    const REVIEWER_CHALLENGE_RESULT: [&str; 1] = ["reviewer_grants"];
    let listed = properties(&decisions, "/$defs/operations/decision.challenge/result");
    for member in REVIEWER_CHALLENGE_RESULT {
        assert!(
            !challenge.iter().any(|name| name == member),
            "{member} is implemented"
        );
        assert!(
            listed
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == member)
        );
        challenge.push(member.to_owned());
    }
    enum_matches(&challenge, &listed).unwrap();
    let readmitted = Readmitted {
        command_id: "00000000-0000-4000-8000-000000000002".to_owned(),
        seq: 9,
        generation: 1,
    };
    enum_matches(
        &member_names(&readmitted).unwrap(),
        pointer(
            &decisions,
            "/$defs/operations/decision.admit/result/properties/readmitted/items/required",
        )
        .unwrap(),
    )
    .unwrap();
    enum_matches(
        &member_names(&DecisionAdmitResult {
            seq: 8,
            recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            generation: 1,
            decision_fingerprint: "0".repeat(64),
            readmitted: Some(vec![readmitted.clone()]),
            appended: Some(vec![readmitted]),
        })
        .unwrap(),
        &properties(&decisions, "/$defs/operations/decision.admit/result"),
    )
    .unwrap();
}

#[test]
fn the_flow_approval_shapes_have_exactly_the_schema_members() {
    // Every member the schema has is written here, the optional ones included, so each type is
    // compared with the whole of its schema object: an admission decision of a flow that
    // re-acknowledges flows, and `admission.forecast`'s parameters and result.
    use overcoil_protocol::decisions::{ChildApproval, ChildApprovalForecast};
    let decisions = spec_json("policy/decisions.schema.json").unwrap();
    let properties = |path: &str| -> Value {
        Value::Array(
            pointer(&decisions, &format!("{path}/properties"))
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .map(|key| Value::String(key.clone()))
                .collect(),
        )
    };
    let object = || serde_json::Map::new();
    let reacknowledgment = Reacknowledgment {
        command_id: "00000000-0000-4000-8000-0000000000f2".to_owned(),
    };
    let approved = ChildApproval {
        command_id: "00000000-0000-4000-8000-0000000000c1".to_owned(),
        executable_digest: "3".repeat(64),
        schema_digest: "4".repeat(64),
    };
    let flow = AdmissionDecision {
        command_id: "00000000-0000-4000-8000-0000000000f1".to_owned(),
        executable_digest: "1".repeat(64),
        schema_digest: "2".repeat(64),
        policy: ops::RunPolicy::AllowScoped,
        scope: Some(object()),
        target: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
        examples_override: true,
        children: Some(vec![object()]),
        step_grants: Some(vec![object()]),
        approve_children: vec![approved.clone()],
        reacknowledge: vec![reacknowledgment.clone()],
    };
    enum_matches(
        &member_names(&approved).unwrap(),
        &properties("/$defs/child_approval"),
    )
    .unwrap();
    enum_matches(
        &member_names(&flow).unwrap(),
        &properties("/$defs/admission_decision"),
    )
    .unwrap();
    enum_matches(
        &member_names(&reacknowledgment).unwrap(),
        &properties("/$defs/reacknowledgment"),
    )
    .unwrap();
    let forecast = AdmissionForecastParams {
        command_id: flow.command_id.clone(),
        executable_digest: flow.executable_digest.clone(),
        schema_digest: flow.schema_digest.clone(),
        policy: ops::RunPolicy::Confirm,
        scope: None,
        target: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
    };
    enum_matches(
        &member_names(&forecast).unwrap(),
        &properties("/$defs/operations/admission.forecast/params"),
    )
    .unwrap();
    let step = GrantForecast {
        step: "list".to_owned(),
        command_id: "00000000-0000-4000-8000-0000000000c1".to_owned(),
        scope: object(),
        grant: Some(object()),
        exceeds: Some(GrantExcess::Scope),
    };
    enum_matches(
        &member_names(&step).unwrap(),
        &properties("/$defs/grant_forecast"),
    )
    .unwrap();
    // The reasons a derived grant can fail are the ones `step_grant_exceeds_child` names.
    let errors = spec_json("policy/errors.json").unwrap();
    let reasons = errors["codes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|code| code["code"] == "step_grant_exceeds_child")
        .unwrap()["details"]["properties"]["reason"]["enum"]
        .clone();
    let mut named: Vec<Value> = [GrantExcess::Policy, GrantExcess::Scope, GrantExcess::Target]
        .iter()
        .map(|reason| serde_json::to_value(reason).unwrap())
        .collect();
    assert_eq!(Value::Array(named.clone()), reasons);
    named.push(Value::Null);
    assert_eq!(
        Value::Array(named),
        *pointer(&decisions, "/$defs/grant_forecast/properties/exceeds/enum").unwrap()
    );
    let entry = ReacknowledgmentForecast {
        command_id: reacknowledgment.command_id.clone(),
        pins_flows: Vec::new(),
        code: None,
        details: None,
        before: object(),
        after: None,
    };
    enum_matches(
        &member_names(&entry).unwrap(),
        &properties("/$defs/reacknowledgment_forecast"),
    )
    .unwrap();
    let result_path = "/$defs/operations/admission.forecast/result";
    let child_forecast = ChildApprovalForecast {
        command_id: approved.command_id.clone(),
        executable_digest: approved.executable_digest.clone(),
        schema_digest: approved.schema_digest.clone(),
        generation: 1,
        examples: Some(overcoil_protocol::ops::ExamplesStatus::Failed),
    };
    enum_matches(
        &member_names(&child_forecast).unwrap(),
        &properties("/$defs/child_approval_forecast"),
    )
    .unwrap();
    let flow_forecast = FlowForecast {
        steps: vec![step],
        approve_children: vec![child_forecast],
        verdict: object(),
    };
    enum_matches(
        &member_names(&flow_forecast).unwrap(),
        &properties(&format!("{result_path}/properties/flow/oneOf/0")),
    )
    .unwrap();
    enum_matches(
        &member_names(&AdmissionForecastResult {
            command_id: flow.command_id.clone(),
            flow: Some(flow_forecast),
            reacknowledgments: vec![entry],
        })
        .unwrap(),
        &properties(result_path),
    )
    .unwrap();
}

#[test]
fn the_lockdown_member_has_exactly_the_schema_members() {
    // Every example reports a verified chain, so the lockdown's own shape is checked here.
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let lockdown = ops::LockdownStatus {
        cause: ops::LockdownCause::HeadBehind,
        since: "2026-01-01T00:00:00Z".to_owned(),
    };
    enum_matches(
        &member_names(&lockdown).unwrap(),
        pointer(&schema, "/$defs/lockdown/oneOf/0/required").unwrap(),
    )
    .unwrap();
    for path in [
        "/$defs/operations/runtime.status/result/properties/lockdown/$ref",
        "/$defs/events/runtime.changed/properties/lockdown/$ref",
    ] {
        assert_eq!(
            pointer(&schema, path).unwrap(),
            "#/$defs/lockdown",
            "{path}"
        );
    }
    let value = serde_json::to_value(&lockdown).unwrap();
    assert_eq!(value["cause"], "head_behind");
    round_trip::<ops::LockdownStatus>(&value).unwrap();
}

/// A command summary has exactly its schema's members, every one required: its title may be null,
/// for a run recorded before runs recorded titles, but never absent.
#[test]
fn a_command_summary_has_exactly_the_schema_members() {
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let summary = ops::CommandSummary {
        id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
        root: "work".to_owned(),
        name: "weekly-report".to_owned(),
        title: None,
    };
    enum_matches(
        &member_names(&summary).unwrap(),
        pointer(&schema, "/$defs/command_summary/required").unwrap(),
    )
    .unwrap();
    let value = serde_json::to_value(&summary).unwrap();
    assert_eq!(value["title"], Value::Null, "a null title is written");
    round_trip::<ops::CommandSummary>(&value).unwrap();
    let titled = serde_json::json!({
        "id": summary.id,
        "root": "work",
        "name": "weekly-report",
        "title": "Weekly report",
    });
    assert_eq!(
        serde_json::from_value::<ops::CommandSummary>(titled)
            .unwrap()
            .title
            .as_deref(),
        Some("Weekly report")
    );
    let mut absent = value;
    absent.as_object_mut().unwrap().remove("title");
    assert!(
        serde_json::from_value::<ops::CommandSummary>(absent).is_err(),
        "an absent title is refused rather than read as null"
    );
}

#[test]
fn the_doctor_result_has_the_schema_members() {
    let schema = spec_json("protocol/cli-output.schema.json").unwrap();
    let definition = pointer(&schema, "/$defs/doctor_result").unwrap();
    let result = DoctorResult {
        generated_at: "2026-09-15T09:10:00.000Z".to_owned(),
        findings: Vec::new(),
        probes_available: Vec::new(),
        probes: Some(Vec::new()),
    };
    let mut properties: Vec<String> = definition["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    properties.sort_unstable();
    let mut members = member_names(&result).unwrap();
    members.sort_unstable();
    assert_eq!(members, properties);
    enum_matches(
        &member_names(&DoctorResult {
            probes: None,
            ..result
        })
        .unwrap(),
        pointer(definition, "/required").unwrap(),
    )
    .unwrap();
    // The fixture's doctor document is a doctor result.
    let manifest = Manifest::load("protocol", "exit-codes").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "doctor-error-finding")
        .unwrap();
    round_trip::<DoctorResult>(&case.input().unwrap()["json"]["result"]).unwrap();
}

#[test]
fn the_show_result_combines_the_three_catalogue_results() {
    let schema = spec_json("protocol/cli-output.schema.json").unwrap();
    let definition = pointer(&schema, "/$defs/show_result").unwrap();
    assert_eq!(
        pointer(
            &schema,
            "/$defs/result_document/allOf/6/then/properties/result/$ref"
        )
        .unwrap(),
        "#/$defs/show_result"
    );
    // Each member is the result of the operation it names, in operations.schema.json.
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let prefix = "urn:overcoil:spec:protocol:operations:1#";
    for (member, path, op) in [
        ("command", "/$ref", "command.show"),
        ("source", "/oneOf/0/$ref", "command.source"),
        ("revisions", "/oneOf/0/$ref", "command.revisions"),
    ] {
        let reference = pointer(definition, &format!("/properties/{member}{path}"))
            .unwrap()
            .as_str()
            .unwrap();
        let target = reference.strip_prefix(prefix).unwrap();
        assert_eq!(target, format!("/$defs/operations/{op}/result"));
        pointer(&operations, target).unwrap();
    }
    // Every example result round-trips inside the combined result, and so do the nulls: the
    // graph and dependents from flows.json.
    let manifest = Manifest::load("protocol", "examples").unwrap();
    let flows = Manifest::load("protocol", "flows").unwrap();
    let result = |name: &str| {
        let case = manifest
            .cases
            .iter()
            .chain(&flows.cases)
            .find(|case| case.name == name)
            .unwrap();
        case.expected().unwrap()["response"]["result"].clone()
    };
    let full = serde_json::json!({
        "command": result("command-show"),
        "source": result("command-source"),
        "revisions": result("command-revisions"),
        "graph": result("command-graph"),
        "dependents": result("command-dependents"),
    });
    let shown = round_trip::<ShowResult>(&full).unwrap();
    let mut members = member_names(&shown).unwrap();
    members.sort_unstable();
    let mut properties: Vec<String> = definition["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    properties.sort_unstable();
    assert_eq!(members, properties);
    enum_matches(&members, pointer(definition, "/required").unwrap()).unwrap();
    let bare = serde_json::json!({
        "command": result("command-show"),
        "source": null,
        "revisions": null,
        "graph": null,
        "dependents": null,
    });
    let bare = round_trip::<ShowResult>(&bare).unwrap();
    assert!(bare.source.is_none() && bare.revisions.is_none() && bare.graph.is_none());
}

#[test]
fn retention_decision_shapes_have_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{
        ArtifactAction, DecisionArtifactParams, DecisionArtifactResult, DecisionChallengeParams,
        DecisionRetentionParams, DecisionRetentionResult, DecisionStateResetParams,
        DecisionStateResetResult, RetentionChoice,
    };
    use overcoil_protocol::ops::{ArtifactEntry, RetentionShowResult, RoutineState};

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let record = spec_json("policy/record.schema.json").unwrap();
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let required = |document: &Value, path: &str| {
        pointer(document, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let choice = RetentionChoice {
        artifact_budget_bytes: None,
        artifact_max_age_ms: Some(1),
        command_id: Some("3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b".to_owned()),
        metadata_only: true,
        run_max_age_ms: None,
        run_max_count: Some(3),
        run_max_output_bytes: None,
    };
    let entry = ArtifactEntry {
        name: "report.md".to_owned(),
        size: 1,
        media_type: None,
        created_at: "2026-01-01T00:00:00Z".to_owned(),
        expires_at: None,
        removed_at: None,
        removal_reason: None,
    };
    let checks: Vec<(Vec<String>, Value)> = vec![
        (
            member_names(&choice).unwrap(),
            required(&schema, "/$defs/retention_choice"),
        ),
        (
            member_names(&DecisionChallengeParams::retention(choice.clone())).unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/8",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::secret_set("fake_slot")).unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/10",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::secret_remove("fake_slot")).unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/11",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::secret_import(
                "req_01j8x7r0a2b4c6d8e0f2g4h6j8",
                overcoil_protocol::decisions::SecretImportDecision {
                    file: "~/fake/keys.env".to_owned(),
                    entries: vec![overcoil_protocol::decisions::SecretImportEntry::key(
                        "fake_slot",
                        "FAKE_KEY",
                    )],
                },
            ))
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/15",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::set_schedule_timing(
                timing_params("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", Vec::new()).decision(),
            ))
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/17",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::secret_add(
                "req_01j8x7r0a2b4c6d8e0f2g4h6j8",
                "fake_slot",
            ))
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/16",
            ),
        ),
        (
            member_names(&overcoil_protocol::decisions::SecretDecision {
                slot: "fake_slot".to_owned(),
            })
            .unwrap(),
            required(&schema, "/$defs/secret_decision"),
        ),
        (
            member_names(&DecisionChallengeParams::disable_command(
                DisableCommandDecision {
                    command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
                    disabled: false,
                },
            ))
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/12",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::restore_command(
                RestoreCommandDecision {
                    command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
                },
            ))
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/13",
            ),
        ),
        (
            member_names(&DecisionChallengeParams::set_buttons(SetButtonsDecision {
                command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
                buttons: Vec::new(),
                expected_revision: "0".repeat(64),
                reacknowledge: Vec::new(),
            }))
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.challenge/params/oneOf/14",
            ),
        ),
        (
            member_names(&DecisionRetentionParams {
                decision: choice.clone(),
                presence: None,
                request_id: None,
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.retention/params"),
        ),
        (
            member_names(&DecisionRetentionResult {
                seq: 1,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                settings: choice.clone(),
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.retention/result"),
        ),
        (
            member_names(&DecisionArtifactParams {
                request_id: None,
                run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                name: "report.md".to_owned(),
                action: ArtifactAction::Delete,
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.artifact/params"),
        ),
        (
            member_names(&DecisionArtifactResult {
                run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                artifact: entry.clone(),
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.artifact/result"),
        ),
        (
            member_names(&DecisionStateResetParams {
                request_id: None,
                command_id: "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b".to_owned(),
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.state_reset/params"),
        ),
        (
            member_names(&DecisionStateResetResult {
                command_id: "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b".to_owned(),
                reset_at: "2026-01-01T00:00:00Z".to_owned(),
                backed_up: false,
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.state_reset/result"),
        ),
        (
            member_names(&entry).unwrap(),
            required(&operations, "/$defs/artifact_entry"),
        ),
        (
            member_names(&RoutineState {
                size_bytes: 1,
                files: 1,
                over_limit: false,
                measured_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            required(&operations, "/$defs/routine_state/oneOf/0"),
        ),
        (
            member_names(&RetentionShowResult {
                global: choice.clone(),
                command: None,
                usage: None,
                preview: None,
            })
            .unwrap(),
            required(&operations, "/$defs/operations/retention.show/result"),
        ),
    ];
    for (members, expected) in checks {
        enum_matches(&members, &expected).unwrap();
    }
    // The record carries the choice's members and its kind, and nothing else.
    let mut with_kind = member_names(&choice).unwrap();
    with_kind.push("kind".to_owned());
    enum_matches(&with_kind, &required(&record, "/$defs/retention_settings")).unwrap();
    let actions: Vec<String> = ArtifactAction::ALL
        .iter()
        .map(|action| action.as_str().to_owned())
        .collect();
    enum_matches(
        &actions,
        pointer(
            &schema,
            "/$defs/operations/decision.artifact/params/properties/action/enum",
        )
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn the_drain_has_no_parameters_and_answers_the_schema_members() {
    use overcoil_protocol::decisions::{DecisionDrainParams, DecisionDrainResult};

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let result = DecisionDrainResult {
        draining_since: "2026-01-01T00:00:00Z".to_owned(),
        running: 1,
        queued: 0,
    };
    enum_matches(
        &member_names(&result).unwrap(),
        &pointer(&schema, "/$defs/operations/decision.drain/result/required")
            .unwrap()
            .clone(),
    )
    .unwrap();
    assert!(member_names(&DecisionDrainParams {}).unwrap().is_empty());
    assert!(serde_json::from_value::<DecisionDrainParams>(serde_json::json!({})).is_ok());
    assert!(
        serde_json::from_value::<DecisionDrainParams>(serde_json::json!({"timeout": 5})).is_err()
    );
}

#[test]
fn the_undrain_has_no_parameters_and_answers_the_schema_members() {
    use overcoil_protocol::decisions::{DecisionUndrainParams, DecisionUndrainResult};

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    enum_matches(
        &member_names(&DecisionUndrainResult { draining: true }).unwrap(),
        &pointer(
            &schema,
            "/$defs/operations/decision.undrain/result/required",
        )
        .unwrap()
        .clone(),
    )
    .unwrap();
    assert!(member_names(&DecisionUndrainParams {}).unwrap().is_empty());
    assert!(
        serde_json::from_value::<DecisionUndrainParams>(serde_json::json!({"wait": 1})).is_err()
    );
}

#[test]
fn the_check_for_update_takes_the_schema_parameters_and_answers_the_schema_members() {
    use overcoil_protocol::decisions::{
        CheckRefusal, DecisionCheckForUpdateParams, DecisionCheckForUpdateResult,
    };

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let at = "/$defs/operations/decision.check_for_update/result";
    enum_matches(
        &member_names(&DecisionCheckForUpdateResult {
            started: false,
            refused: Some(CheckRefusal::AutoUpdateOff),
        })
        .unwrap(),
        &pointer(&schema, &format!("{at}/required")).unwrap().clone(),
    )
    .unwrap();
    let refusals: Vec<String> = CheckRefusal::ALL
        .iter()
        .map(|refusal| refusal.as_str().to_owned())
        .collect();
    enum_matches(
        &refusals,
        pointer(&schema, &format!("{at}/properties/refused/oneOf/1/enum")).unwrap(),
    )
    .unwrap();
    // The person's check sends no member, so a runtime that knows no `opened` still serves it.
    assert!(
        member_names(&DecisionCheckForUpdateParams::default())
            .unwrap()
            .is_empty()
    );
    enum_matches(
        &member_names(&DecisionCheckForUpdateParams { opened: true }).unwrap(),
        &serde_json::Value::Array(
            pointer(
                &schema,
                "/$defs/operations/decision.check_for_update/params/properties",
            )
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .map(|key| serde_json::Value::String(key.clone()))
            .collect(),
        ),
    )
    .unwrap();
    assert!(
        serde_json::from_value::<DecisionCheckForUpdateParams>(serde_json::json!({"wait": 1}))
            .is_err()
    );
}

#[test]
fn the_update_status_has_exactly_the_schema_members_and_outcomes() {
    use overcoil_protocol::decisions::{
        StagedRelease, UpdateCheck, UpdateFailure, UpdateOutcome, UpdateStatusParams,
        UpdateStatusResult,
    };

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let at = "/$defs/operations/update.status/result";
    let result = UpdateStatusResult {
        auto_update: true,
        staged: Some(StagedRelease {
            version: "1.2.3".to_owned(),
            app: "/Users/someone/Library/Caches/Overcoil/staged/1.2.3/Overcoil.app".to_owned(),
        }),
        last_check: Some(UpdateCheck {
            at: "2026-01-01T03:00:00Z".to_owned(),
            outcome: UpdateOutcome::Staged,
        }),
        failure: Some(UpdateFailure {
            reason: UpdateOutcome::HashMismatch,
            version: Some("1.2.5".to_owned()),
            at: "2026-01-01T03:00:00Z".to_owned(),
        }),
        next_check_at: None,
    };
    enum_matches(
        &member_names(&result).unwrap(),
        &pointer(&schema, &format!("{at}/required")).unwrap().clone(),
    )
    .unwrap();
    let staged = pointer(&schema, &format!("{at}/properties/staged/oneOf/1/required")).unwrap();
    enum_matches(
        &member_names(result.staged.as_ref().unwrap()).unwrap(),
        staged,
    )
    .unwrap();
    let check = pointer(
        &schema,
        &format!("{at}/properties/last_check/oneOf/1/required"),
    )
    .unwrap();
    enum_matches(
        &member_names(result.last_check.as_ref().unwrap()).unwrap(),
        check,
    )
    .unwrap();
    let failure = pointer(
        &schema,
        &format!("{at}/properties/failure/oneOf/1/required"),
    )
    .unwrap();
    enum_matches(
        &member_names(result.failure.as_ref().unwrap()).unwrap(),
        failure,
    )
    .unwrap();
    let outcomes: Vec<String> = UpdateOutcome::ALL
        .iter()
        .map(|outcome| outcome.as_str().to_owned())
        .collect();
    enum_matches(
        &outcomes,
        pointer(&schema, "/$defs/update_outcome/enum").unwrap(),
    )
    .unwrap();
    assert!(!UpdateOutcome::UpToDate.is_failure());
    assert!(!UpdateOutcome::Staged.is_failure());
    assert!(UpdateOutcome::InstallRolledBack.is_failure());
    assert!(member_names(&UpdateStatusParams {}).unwrap().is_empty());
}

#[test]
fn root_and_notification_decisions_have_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{
        DecisionChallengeParams, DecisionRegisterRootParams, DecisionRegisterRootResult,
        DecisionRemoveRootParams, DecisionRemoveRootResult, DecisionRequestNotificationsParams,
        DecisionRequestNotificationsResult, RootDecision,
    };
    use overcoil_protocol::ops::{Notifications, RootEntry, RootState};

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let required = |document: &Value, path: &str| {
        pointer(document, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let root = RootDecision {
        name: "commands".to_owned(),
        path: "/Users/fake/Overcoil".to_owned(),
        create: true,
    };
    let entry = RootEntry {
        root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        name: "commands".to_owned(),
        path: "/Users/fake/Overcoil".to_owned(),
        state: RootState::Available,
        registered_at: "2026-01-01T00:00:00Z".to_owned(),
        writable: false,
    };
    // Every member the parameters may carry, `settings_file` among them, though only the
    // others are required.
    let properties = |document: &Value, path: &str| {
        Value::from(
            pointer(document, &format!("{path}/properties"))
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
        )
    };
    let checks = [
        (
            member_names(&root).unwrap(),
            required(&schema, "/$defs/root_decision"),
        ),
        (
            member_names(&DecisionRegisterRootParams {
                root_id: entry.root_id.clone(),
                decision: root.clone(),
                example: true,
                settings_file: true,
                presence: None,
                request_id: Some("req_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned()),
            })
            .unwrap(),
            properties(&schema, "/$defs/operations/decision.register_root/params"),
        ),
        (
            member_names(&DecisionRegisterRootResult {
                seq: 2,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                root: entry.clone(),
                created: true,
                example: None,
                settings_file: None,
                decision_fingerprint: "0".repeat(64),
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.register_root/result"),
        ),
        (
            member_names(&DecisionRemoveRootParams {
                root_id: entry.root_id.clone(),
                presence: None,
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.remove_root/params"),
        ),
        (
            member_names(&DecisionRemoveRootResult {
                seq: 3,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                root_id: entry.root_id.clone(),
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.remove_root/result"),
        ),
        (
            member_names(&DecisionRequestNotificationsResult {
                notifications: Notifications::NotAsked,
            })
            .unwrap(),
            required(
                &schema,
                "/$defs/operations/decision.request_notifications/result",
            ),
        ),
        (
            member_names(&entry).unwrap(),
            required(&operations, "/$defs/root_entry"),
        ),
    ];
    for (members, expected) in checks {
        enum_matches(&members, &expected).unwrap();
    }
    assert!(
        member_names(&DecisionRequestNotificationsParams {})
            .unwrap()
            .is_empty()
    );
    // A challenge names the registration alone.
    let challenge = DecisionChallengeParams::register_root(root.clone());
    assert_eq!(
        member_names(&challenge).unwrap(),
        vec!["register_root".to_owned()]
    );

    // First-run setup's decision: the registration and the enrollments, its parameters with
    // every member they may carry, its result, and its challenge naming it alone.
    use overcoil_protocol::decisions::{DecisionSetupParams, DecisionSetupResult, SetupDecision};
    let setup = SetupDecision {
        ask_for_access: false,
        root_id: entry.root_id.clone(),
        register_root: root,
        enrollments: Vec::new(),
    };
    // The choice to be asked is true or absent, as the schema's one value for it says.
    let asked = SetupDecision {
        ask_for_access: true,
        ..setup.clone()
    };
    let mut json = serde_json::to_value(&asked).unwrap();
    assert_eq!(json["ask_for_access"], true);
    assert_eq!(
        serde_json::from_value::<SetupDecision>(json.clone()).unwrap(),
        asked
    );
    json["ask_for_access"] = false.into();
    assert!(serde_json::from_value::<SetupDecision>(json).is_err());
    let checks = [
        (
            member_names(&setup).unwrap(),
            required(&schema, "/$defs/setup_decision"),
        ),
        (
            member_names(&DecisionSetupParams {
                decision: setup.clone(),
                example: true,
                settings_file: true,
                presence: None,
            })
            .unwrap(),
            properties(&schema, "/$defs/operations/decision.setup/params"),
        ),
        (
            member_names(&DecisionSetupResult {
                seq: 2,
                recorded_at: "2026-01-01T00:00:00Z".to_owned(),
                root: entry,
                created: true,
                example: None,
                settings_file: None,
                principals: Vec::new(),
                decision_fingerprint: "0".repeat(64),
            })
            .unwrap(),
            required(&schema, "/$defs/operations/decision.setup/result"),
        ),
    ];
    for (members, expected) in checks {
        enum_matches(&members, &expected).unwrap();
    }
    assert_eq!(
        member_names(&DecisionChallengeParams::setup(setup)).unwrap(),
        vec!["setup".to_owned()]
    );
}

/// The clean-up skip's decision has exactly its schema's members, its `cancel` is the outcome
/// `run.cancel` answers and its `skipped` lists step IDs, each the one definition.
#[test]
fn the_clean_up_skip_decision_has_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{DecisionSkipCleanupParams, DecisionSkipCleanupResult};
    use overcoil_protocol::ops::CancelOutcome;

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let base = "/$defs/operations/decision.skip_cleanup";
    let required = |path: &str| {
        pointer(&schema, &format!("{base}/{path}/required"))
            .unwrap()
            .clone()
    };
    let params = DecisionSkipCleanupParams {
        run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        presence: None,
    };
    let result = DecisionSkipCleanupResult {
        run_id: params.run_id.clone(),
        cancel: CancelOutcome::Requested,
        skipped: vec!["tidy".to_owned()],
        decided_at: "2026-03-02T09:04:00Z".to_owned(),
    };
    enum_matches(&member_names(&params).unwrap(), &required("params")).unwrap();
    enum_matches(&member_names(&result).unwrap(), &required("result")).unwrap();
    assert_eq!(
        pointer(
            &schema,
            &format!("{base}/result/properties/cancel/allOf/0/$ref")
        )
        .unwrap(),
        "urn:overcoil:spec:protocol:operations:1#/$defs/cancel_outcome"
    );
    assert_eq!(
        pointer(
            &schema,
            &format!("{base}/result/properties/skipped/items/$ref")
        )
        .unwrap(),
        "urn:overcoil:spec:format:flow:2#/$defs/step_id"
    );
}

/// The person-step decisions have exactly their schemas' members, and `offer.list` lists items
/// with exactly the members of the schema's `pending_person`, an offer's and a waiting step's
/// alike, with the schema's kinds and offer reasons.
#[test]
fn the_person_step_decisions_and_offer_list_have_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{
        DecisionAnswerWaitParams, DecisionAnswerWaitResult, DecisionDismissOfferParams,
        DecisionDismissOfferResult, DecisionTakeOfferParams, DecisionTakeOfferResult, WaitAnswer,
    };
    use overcoil_protocol::ops::{
        CommandSummary, OfferReason, PendingPerson, PendingPersonKind, RunState,
    };

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let required = |op: &str, part: &str| {
        pointer(&schema, &format!("/$defs/operations/{op}/{part}/required"))
            .unwrap()
            .clone()
    };
    let run_id = "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned();
    let offer_id = "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned();
    let answer = DecisionAnswerWaitParams {
        run_id: run_id.clone(),
        step: "deploy".to_owned(),
        item: None,
        scope_item: None,
        answer: WaitAnswer::Open,
        presence: None,
    };
    let answered = DecisionAnswerWaitResult {
        run_id: run_id.clone(),
        step: "deploy".to_owned(),
        item: Some(2),
        scope_item: None,
        answer: WaitAnswer::Skip,
        step_run_id: None,
        answered_at: "2026-03-02T09:04:00Z".to_owned(),
    };
    let take = DecisionTakeOfferParams {
        offer_id: offer_id.clone(),
        sensitive_inputs: std::collections::BTreeMap::new(),
        presence: None,
    };
    let taken = DecisionTakeOfferResult {
        offer_id: offer_id.clone(),
        run_id: run_id.clone(),
        state: RunState::Queued,
        taken_at: "2026-03-02T09:04:00Z".to_owned(),
    };
    let dismiss = DecisionDismissOfferParams {
        offer_id: offer_id.clone(),
    };
    let dismissed = DecisionDismissOfferResult {
        offer_id: offer_id.clone(),
        dismissed_at: "2026-03-02T09:04:00Z".to_owned(),
    };
    for (op, params, result) in [
        (
            "decision.answer_wait",
            member_names(&answer).unwrap(),
            member_names(&answered).unwrap(),
        ),
        (
            "decision.take_offer",
            member_names(&take).unwrap(),
            member_names(&taken).unwrap(),
        ),
        (
            "decision.dismiss_offer",
            member_names(&dismiss).unwrap(),
            member_names(&dismissed).unwrap(),
        ),
    ] {
        enum_matches(&params, &required(op, "params")).unwrap();
        enum_matches(&result, &required(op, "result")).unwrap();
    }
    // `item` is required, and null for a step that doesn't fan out.
    let mut absent = serde_json::to_value(&answer).unwrap();
    absent.as_object_mut().unwrap().remove("item");
    assert!(serde_json::from_value::<DecisionAnswerWaitParams>(absent).is_err());
    assert_eq!(
        serde_json::from_value::<DecisionAnswerWaitParams>(serde_json::to_value(&answer).unwrap())
            .unwrap(),
        answer
    );
    // `scope_item` is the one optional member of each, present once named, beside the
    // assertion the settings file may ask of the parameters.
    for part in ["params", "result"] {
        let required = required("decision.answer_wait", part);
        let optional: Vec<&String> = pointer(
            &schema,
            &format!("/$defs/operations/decision.answer_wait/{part}/properties"),
        )
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .filter(|name| {
            !required
                .as_array()
                .unwrap()
                .contains(&Value::from(name.as_str()))
        })
        .collect();
        let expected: &[&str] = if part == "params" {
            &["presence", "scope_item"]
        } else {
            &["scope_item"]
        };
        assert_eq!(optional, expected, "{part}");
    }
    let two_levels = DecisionAnswerWaitParams {
        scope_item: Some(1),
        item: Some(0),
        ..answer.clone()
    };
    let mut listed = required("decision.answer_wait", "params");
    listed
        .as_array_mut()
        .unwrap()
        .push(Value::from("scope_item"));
    enum_matches(&member_names(&two_levels).unwrap(), &listed).unwrap();
    assert_eq!(
        serde_json::from_value::<DecisionAnswerWaitParams>(
            serde_json::to_value(&two_levels).unwrap()
        )
        .unwrap(),
        two_levels
    );
    enum_matches(
        &variant_strings(WaitAnswer::ALL).unwrap(),
        pointer(
            &schema,
            "/$defs/operations/decision.answer_wait/params/properties/answer/enum",
        )
        .unwrap(),
    )
    .unwrap();

    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let summary = || CommandSummary {
        id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
        root: "fixtures".to_owned(),
        name: "flow".to_owned(),
        title: None,
    };
    let waiting = PendingPerson {
        kind: PendingPersonKind::WaitingStep,
        offer_id: None,
        run_id,
        flow: summary(),
        step: "deploy".to_owned(),
        items: Vec::new(),
        item_label: None,
        child: summary(),
        inputs: None,
        reason: None,
        made_at: "2026-03-02T09:04:00Z".to_owned(),
        expires_at: "2026-03-02T10:04:00Z".to_owned(),
    };
    enum_matches(
        &member_names(&waiting).unwrap(),
        pointer(&operations, "/$defs/pending_person/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(PendingPersonKind::ALL).unwrap(),
        pointer(&operations, "/$defs/pending_person/properties/kind/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(OfferReason::ALL).unwrap(),
        pointer(&operations, "/$defs/offer_reason/enum").unwrap(),
    )
    .unwrap();
}

/// `runtime.status`'s `settings` has exactly its schema's members, each list of values is the
/// settings file's own, in its order, every default is the settings file schema's, and the
/// running cap's bounds are the one range both the file and the run counts name, with the
/// default inside it.
#[test]
fn the_settings_status_is_the_settings_files_members_and_values() {
    use overcoil_protocol::ops::{
        AgentName, AgentOpenIn, AgentSettings, AgentTerminal, Appearance, FixFailedRuns,
        MenuBarSettings, NotificationSettings, RUNNING_LIMIT_DEFAULT, RUNNING_LIMIT_MAX,
        RUNNING_LIMIT_MIN, RunCounts, SettingsProblem, SettingsProblemReason, SettingsRead,
        SettingsStatus, WhenARunFinishes,
    };

    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let file = spec_json("storage/settings-file.schema.json").unwrap();
    let required = |path: &str| {
        pointer(&operations, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let read = SettingsRead {
        number: 1,
        at: "2026-09-15T08:01:40.512Z".to_owned(),
    };
    let status = SettingsStatus {
        problems: vec![SettingsProblem {
            member: None,
            line: None,
            reason: SettingsProblemReason::Unreadable,
            nearest: None,
            other: None,
        }],
        read: Some(read.clone()),
        ..SettingsStatus::default()
    };
    let checks = [
        (member_names(&status).unwrap(), "/$defs/settings_status"),
        (
            member_names(&status.notifications).unwrap(),
            "/$defs/settings_status/properties/notifications",
        ),
        (
            member_names(&status.menu_bar).unwrap(),
            "/$defs/settings_status/properties/menu_bar",
        ),
        (
            member_names(&status.app).unwrap(),
            "/$defs/settings_status/properties/app",
        ),
        (
            member_names(&status.agent).unwrap(),
            "/$defs/settings_status/properties/agent",
        ),
        (
            member_names(&status.fix_failed_runs).unwrap(),
            "/$defs/settings_status/properties/fix_failed_runs",
        ),
        (
            member_names(&status.connections).unwrap(),
            "/$defs/settings_status/properties/connections",
        ),
        (
            member_names(&status.problems[0]).unwrap(),
            "/$defs/settings_problem",
        ),
        (member_names(&read).unwrap(), "/$defs/settings_read"),
    ];
    for (members, path) in checks {
        enum_matches(&members, &required(path)).unwrap();
    }
    enum_matches(
        &variant_strings(SettingsProblemReason::ALL).unwrap(),
        pointer(
            &operations,
            "/$defs/settings_problem/properties/reason/enum",
        )
        .unwrap(),
    )
    .unwrap();
    // Each value list and default is the settings file's, which the status refers to: each key's
    // definition, under its dotted name, is where the file's own member points.
    let member = |path: &str| pointer(&file, &format!("/properties/{path}")).unwrap();
    let definition = |key: &str| &file["$defs"][key];
    let lists = [
        (
            variant_strings(WhenARunFinishes::ALL).unwrap(),
            "notifications/properties/when_a_run_finishes",
        ),
        (variant_strings(Appearance::ALL).unwrap(), "appearance"),
        (
            variant_strings(AgentName::ALL).unwrap(),
            "agent/properties/use",
        ),
        (
            variant_strings(AgentOpenIn::ALL).unwrap(),
            "agent/properties/open_in",
        ),
        (
            variant_strings(AgentTerminal::ALL).unwrap(),
            "agent/properties/terminal",
        ),
    ];
    for (variants, path) in lists {
        let reference = member(path)["$ref"].as_str().unwrap().to_owned();
        let name = reference.strip_prefix("#/$defs/").unwrap();
        enum_matches(&variants, &definition(name)["enum"]).unwrap();
        // The status refers to the same definition.
        assert!(
            operations.to_string().contains(&format!(
                "urn:overcoil:spec:storage:settings-file:1#/$defs/{name}\""
            )),
            "{name}"
        );
    }
    let defaults = serde_json::to_value(SettingsStatus::default()).unwrap();
    for (status_path, key) in [
        (
            "/notifications/when_a_run_finishes",
            "notifications.when_a_run_finishes",
        ),
        (
            "/notifications/when_something_needs_you",
            "notifications.when_something_needs_you",
        ),
        ("/menu_bar/show", "menu_bar.show"),
        ("/menu_bar/open_at_login", "menu_bar.open_at_login"),
        ("/menu_bar/shortcut", "menu_bar.shortcut"),
        (
            "/app/decision_window_opens_itself",
            "app.decision_window_opens_itself",
        ),
        ("/appearance", "appearance"),
        ("/agent/open_in", "agent.open_in"),
        ("/agent/terminal", "agent.terminal"),
        (
            "/fix_failed_runs/ask_each_time",
            "fix_failed_runs.ask_each_time",
        ),
    ] {
        assert_eq!(
            pointer(&defaults, status_path).unwrap(),
            &definition(key)["default"],
            "{status_path}"
        );
    }
    // The agent has no default: absent, a hand-off asks.
    assert!(definition("agent.use").get("default").is_none());
    assert_eq!(defaults["agent"]["use"], Value::Null);
    assert_eq!(
        (
            NotificationSettings::default(),
            MenuBarSettings::default(),
            AgentSettings::default(),
            FixFailedRuns::default()
        ),
        (
            status.notifications,
            status.menu_bar,
            status.agent,
            status.fix_failed_runs
        )
    );
    // The running cap the file sets and the one the run counts report are one range.
    let at_once = definition("runs.at_the_same_time");
    let limit = pointer(&operations, "/$defs/running_limit").unwrap();
    for bound in ["minimum", "maximum"] {
        assert_eq!(at_once[bound], limit[bound], "{bound}");
    }
    assert_eq!(limit["minimum"], RUNNING_LIMIT_MIN);
    assert_eq!(limit["maximum"], RUNNING_LIMIT_MAX);
    assert_eq!(at_once["default"], RUNNING_LIMIT_DEFAULT);
    assert!(
        definition("runs.keep_mac_awake")["default"] == Value::Bool(false),
        "keeping the Mac awake is off by default"
    );
    let runs = RunCounts {
        running: 2,
        serving: 1,
        queued: 1,
        running_limit: 6,
        queue_limit: 64,
    };
    enum_matches(
        &member_names(&runs).unwrap(),
        &required("/$defs/run_counts"),
    )
    .unwrap();
    assert_eq!(
        pointer(
            &operations,
            "/$defs/run_counts/properties/running_limit/$ref"
        )
        .unwrap(),
        "#/$defs/running_limit"
    );
}

/// The advisory kinds the protocol carries are the ones the format area's registry defines, in
/// its order.
#[test]
fn advisory_kinds_are_the_registrys() {
    let registry = spec_json("format/advisories.json").unwrap();
    assert_eq!(
        registry["kinds"],
        serde_json::to_value(variant_strings(ops::AdvisoryKind::ALL).unwrap()).unwrap()
    );
}

/// The approval, provenance, schedule and secret facts (`spec/protocol/operations.md`, approval
/// and provenance): each shape has exactly the members its definition requires, an approval's
/// grants, profiles and examples have the record schema's members, an exact scope carries a
/// sensitive input as a mask, and a label target carries no text.
#[test]
fn screen_facts_have_exactly_the_schema_members() {
    use overcoil_protocol::ops::{
        Approval, ApprovalScope, ApprovalTarget, BoundInputs, BoundValue, CommandRevisionsResult,
        CommandShowResult, CurrentRevision, EnableRefusal, ExamplesBasis, ExamplesStatus, Masked,
        ProfileUse, RevisionOrigin, ScheduleShowResult, SecretGrant, SecretListResult,
    };
    use serde_json::json;

    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let record = spec_json("policy/record.schema.json").unwrap();
    let required = |document: &Value, path: &str| {
        pointer(document, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let mut inputs = BoundInputs::new();
    inputs.insert("folder".to_owned(), BoundValue::Text("reports".to_owned()));
    inputs.insert(
        "token".to_owned(),
        BoundValue::Masked(Masked {
            masked: true,
            param: Some("token".to_owned()),
        }),
    );
    let grant = SecretGrant {
        slot: "service_token".to_owned(),
        variable: "SERVICE_TOKEN".to_owned(),
    };
    let profile = ProfileUse {
        name: "network".to_owned(),
        revision: 2,
    };
    let basis = ExamplesBasis {
        examples_revision: "sha256:00".to_owned(),
        status: ExamplesStatus::Passed,
        verification_id: None,
        overridden: false,
    };
    let approval = Approval {
        generation: 2,
        recorded_at: "2026-01-01T00:00:00Z".to_owned(),
        full_file_revision: "sha256:01".to_owned(),
        executable_digest: "sha256:02".to_owned(),
        scope: Some(ApprovalScope::Exact { inputs }),
        target: Some(ApprovalTarget::Label),
        secret_grants: vec![grant.clone()],
        profiles: vec![profile.clone()],
        examples: Some(basis.clone()),
        flow: None,
    };
    let current = CurrentRevision {
        origin: RevisionOrigin::Adoption,
        principal_id: None,
        observed_at: "2026-01-01T00:00:00Z".to_owned(),
    };
    let manifest = Manifest::load("protocol", "examples").unwrap();
    let result = |name: &str| {
        manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap()
            .expected()
            .unwrap()["response"]["result"]
            .clone()
    };
    let shown: CommandShowResult = round_trip(&result("command-show")).unwrap();
    let revisions: CommandRevisionsResult = round_trip(&result("command-revisions")).unwrap();
    let schedule: ScheduleShowResult = round_trip(&result("schedule-show")).unwrap();
    let secrets: SecretListResult = round_trip(&result("secret-list")).unwrap();
    let approval_def = "/$defs/approval/oneOf/0";
    let checks = [
        (
            member_names(&approval).unwrap(),
            required(&operations, approval_def),
        ),
        (
            member_names(&grant).unwrap(),
            required(&record, "/$defs/secret_grant"),
        ),
        (
            member_names(&profile).unwrap(),
            required(&record, "/$defs/profile_use"),
        ),
        (
            member_names(&basis).unwrap(),
            required(&record, "/$defs/examples_basis"),
        ),
        (
            member_names(&current).unwrap(),
            required(
                &operations,
                "/$defs/command_core/properties/current_revision/oneOf/0",
            ),
        ),
        (
            member_names(&revisions.items[0]).unwrap(),
            required(
                &operations,
                "/$defs/operations/command.revisions/result/properties/items/items",
            ),
        ),
        (
            member_names(&schedule.core).unwrap(),
            required(&operations, "/$defs/schedule_core"),
        ),
        (
            member_names(&secrets.items[0].referenced_by[0]).unwrap(),
            required(&operations, "/$defs/secret_reference_use"),
        ),
        (
            member_names(&secrets.items[0]).unwrap(),
            required(
                &operations,
                "/$defs/operations/secret.list/result/properties/items/items",
            ),
        ),
    ];
    for (members, expected) in checks {
        enum_matches(&members, &expected).unwrap();
    }
    assert!(
        shown.core.approval.is_some(),
        "the example shows an approval"
    );

    // The scope and target variants are the schema's, and neither carries more.
    let exact = serde_json::to_value(&approval.scope).unwrap();
    assert_eq!(exact["kind"], "exact");
    assert_eq!(
        exact["inputs"]["token"],
        json!({"masked": true, "param": "token"})
    );
    let scopes = format!("{approval_def}/properties/scope/oneOf");
    enum_matches(
        &member_names(&ApprovalScope::AnyValid).unwrap(),
        &required(&operations, &format!("{scopes}/0")),
    )
    .unwrap();
    enum_matches(
        &member_names(&approval.scope).unwrap(),
        &required(&operations, &format!("{scopes}/1")),
    )
    .unwrap();
    let targets = "/$defs/approval_target/oneOf";
    enum_matches(
        &member_names(&ApprovalTarget::Inputs {
            params: vec!["folder".to_owned()],
        })
        .unwrap(),
        &required(&operations, &format!("{targets}/0")),
    )
    .unwrap();
    enum_matches(
        &member_names(&ApprovalTarget::Label).unwrap(),
        &required(&operations, &format!("{targets}/1")),
    )
    .unwrap();
    let read: ApprovalTarget =
        serde_json::from_value(json!({"kind": "label", "text": "prod"})).unwrap();
    assert_eq!(
        serde_json::to_value(read).unwrap(),
        json!({"kind": "label"}),
        "a label's text has nowhere to go"
    );
    round_trip::<Approval>(&serde_json::to_value(&approval).unwrap()).unwrap();

    let refusals = variant_strings(EnableRefusal::ALL).unwrap();
    let path = "/$defs/operations/schedule.show/result/properties/enable_refusal/oneOf/0/enum";
    enum_matches(&refusals, pointer(&operations, path).unwrap()).unwrap();
    enum_matches(
        &variant_strings(ExamplesStatus::ALL).unwrap(),
        pointer(&record, "/$defs/examples_basis/properties/status/enum").unwrap(),
    )
    .unwrap();
}

/// The export and retention facts (`spec/protocol/operations.md`): a command entry has exactly
/// the core's required members with its refusal and retention values, an export row its
/// `generated_at`, and `retention.show`'s usage and preview exactly their definitions' members,
/// each present only when the request asks for it.
#[test]
fn export_and_retention_facts_have_exactly_the_schema_members() {
    use overcoil_protocol::ops::{
        CommandShowResult, ExportStatusResult, KeyRefusal, KeyRefusalReason, RaycastRefusal,
        RaycastRefusalReason, RetentionShowParams, RetentionShowResult,
    };

    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let required = |path: &str| {
        pointer(&operations, &format!("{path}/required"))
            .unwrap()
            .clone()
    };
    let manifest = Manifest::load("protocol", "examples").unwrap();
    let case = |name: &str| {
        manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("examples.json has {name}"))
    };
    let result = |name: &str| case(name).expected().unwrap()["response"]["result"].clone();
    let shown: CommandShowResult = round_trip(&result("command-show")).unwrap();
    let status: ExportStatusResult = round_trip(&result("export-status")).unwrap();
    let measured: RetentionShowResult =
        round_trip(&result("retention-show-usage-and-preview")).unwrap();
    let bare: RetentionShowResult = round_trip(&result("retention-show")).unwrap();
    let refusal = RaycastRefusal {
        reason: RaycastRefusalReason::Inputs,
        parameters: vec!["token".to_owned()],
    };
    let checks = [
        (
            member_names(&shown.core).unwrap(),
            required("/$defs/command_core"),
        ),
        (
            member_names(&refusal).unwrap(),
            required("/$defs/command_core/properties/raycast_refusal/oneOf/0"),
        ),
        (
            member_names(&status.items[0]).unwrap(),
            required("/$defs/operations/export.status/result/properties/items/items"),
        ),
        (
            member_names(&measured.usage.unwrap()).unwrap(),
            required("/$defs/retention_usage"),
        ),
        (
            member_names(&measured.preview.unwrap()).unwrap(),
            required("/$defs/retention_preview"),
        ),
    ];
    for (members, expected) in checks {
        enum_matches(&members, &expected).unwrap();
    }
    let reasons = variant_strings(RaycastRefusalReason::ALL).unwrap();
    let path = "/$defs/command_core/properties/raycast_refusal/oneOf/0/properties/reason/enum";
    enum_matches(&reasons, pointer(&operations, path).unwrap()).unwrap();
    let key = KeyRefusal {
        reason: KeyRefusalReason::Inputs,
        parameters: vec!["token".to_owned()],
    };
    enum_matches(
        &member_names(&key).unwrap(),
        &required("/$defs/command_core/properties/key_refusal/oneOf/0"),
    )
    .unwrap();
    let reasons = variant_strings(KeyRefusalReason::ALL).unwrap();
    let path = "/$defs/command_core/properties/key_refusal/oneOf/0/properties/reason/enum";
    enum_matches(&reasons, pointer(&operations, path).unwrap()).unwrap();
    // The two members are optional: a result without them is the earlier shape, and a request
    // that asks for neither leaves both out.
    assert!(bare.usage.is_none() && bare.preview.is_none());
    let names = member_names(&bare).unwrap();
    assert!(!names.contains(&"usage".to_owned()) && !names.contains(&"preview".to_owned()));
    assert!(
        member_names(&RetentionShowParams::default())
            .unwrap()
            .is_empty()
    );
}

/// Each operation `operations.md` documents, with the capabilities its `Capability` line names.
#[expect(
    clippy::unwrap_used,
    reason = "a test helper: a document that doesn't load fails the test"
)]
fn documented_capabilities() -> Vec<(String, Vec<String>)> {
    let text = spec_text("protocol/operations.md").unwrap();
    let mut documented: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(heading) = line.strip_prefix("### `") {
            let op = heading.split('`').next().unwrap_or_default();
            documented.push((op.to_owned(), Vec::new()));
        } else if let Some(names) = line.strip_prefix("- **Capability:** ") {
            let (_, capabilities) = documented.last_mut().unwrap();
            capabilities.extend(
                names
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .map(|name| name.to_owned()),
            );
        }
    }
    documented
}

/// `capabilities.json`'s `granted_by_decision`: each capability is one the schema lists, in no
/// set an enrollment proposes, and held only by kinds a client can enroll as. What it `requires`
/// is in every listed kind's proposed set, and every operation `operations.md` lets the
/// capability call also allows one of those, so a grant never adds an operation to a session;
/// one no operation names is a gate condition `approval.md` states.
#[test]
fn capabilities_granted_apart_are_outside_every_proposed_set() {
    let registry = spec_json("protocol/capabilities.json").unwrap();
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let listed = pointer(&schema, "/$defs/capability/enum").unwrap();
    let apart = registry["granted_by_decision"].as_array().unwrap();
    let names: Vec<&str> = apart
        .iter()
        .map(|entry| entry["capability"].as_str().unwrap())
        .collect();
    assert!(!names.is_empty());
    for name in names {
        let capability: ops::Capability = serde_json::from_value(Value::from(name)).unwrap();
        assert!(
            capabilities::granted_apart(capability).unwrap().is_some(),
            "{name} reads as granted apart"
        );
    }
    let proposed = registry["proposed"].as_array().unwrap();
    for entry in apart {
        let capability = &entry["capability"];
        assert!(listed.as_array().unwrap().contains(capability));
        for set in proposed {
            assert!(
                !set["capabilities"].as_array().unwrap().contains(capability),
                "{capability} is proposed for {}",
                set["kind"]
            );
        }
        let kinds = entry["kinds"].as_array().unwrap();
        assert!(!kinds.is_empty());
        let requires = entry["requires"].as_array().unwrap();
        assert!(!requires.is_empty(), "{capability} requires a capability");
        for kind in kinds {
            let set = proposed
                .iter()
                .find(|set| &set["kind"] == kind)
                .unwrap_or_else(|| panic!("{kind} can't enroll"));
            for required in requires {
                assert!(
                    set["capabilities"].as_array().unwrap().contains(required),
                    "{kind}'s set can't hold {required}"
                );
            }
        }
        let allowing: Vec<(String, Vec<String>)> = documented_capabilities()
            .into_iter()
            .filter(|(_, names)| names.iter().any(|name| capability == name.as_str()))
            .collect();
        // A capability that allows no operation widens what a gate lets through instead, which
        // the approval document states (`runs.without_approval`, condition 8).
        if allowing.is_empty() {
            let gate = spec_text("policy/approval.md").unwrap();
            assert!(
                gate.contains(&format!("`{}`", capability.as_str().unwrap())),
                "no operation allows {capability} and no gate reads it"
            );
        }
        for (op, names) in allowing {
            assert!(
                requires
                    .iter()
                    .any(|required| names.iter().any(|name| required == name.as_str())),
                "{op} allows {capability} and none of {requires:?}"
            );
        }
    }
}

/// The codes the two registries a client can receive list.
#[expect(
    clippy::unwrap_used,
    reason = "a test helper: a registry that doesn't load fails the test"
)]
fn registered_codes() -> Vec<Value> {
    ["protocol/errors.json", "policy/errors.json"]
        .iter()
        .flat_map(|path| {
            spec_json(path).unwrap()["codes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["code"].clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// `observation.json` names operations, capabilities and codes that exist. Which runs an
/// operation serves is the runtime's to show, so this checks what the cases name.
#[test]
fn observation_cases_name_what_the_schemas_define() {
    let manifest = Manifest::load("protocol", "observation").unwrap();
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let capabilities = pointer(&schema, "/$defs/capability/enum")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let operations = pointer(&schema, "/$defs/operations")
        .unwrap()
        .as_object()
        .unwrap()
        .clone();
    let codes = registered_codes();
    let runs = ["own", "scheduled", "other", "verification"];
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no json")?;
        let expected = case.expected().ok_or("no expected")?;
        for capability in input["capabilities"].as_array().ok_or("no capabilities")? {
            if !capabilities.contains(capability) {
                return Err(format!("{capability} isn't a capability"));
            }
        }
        let op = input["operation"].as_str().ok_or("no operation")?;
        if !operations.contains_key(op) {
            return Err(format!("{op} isn't an operation"));
        }
        if op == "history.list" {
            let listed = expected["listed"].as_array().ok_or("no listed")?;
            return match listed.iter().find(|kind| {
                !runs.contains(&kind.as_str().unwrap_or("")) && *kind != "schedule_occurrence"
            }) {
                Some(kind) => Err(format!("{kind} isn't a run or an occurrence")),
                None => Ok(()),
            };
        }
        if !runs.contains(&input["run"].as_str().unwrap_or("")) {
            return Err(format!("{} isn't a run", input["run"]));
        }
        let served = expected["served"].as_bool().ok_or("no served")?;
        if served != expected["code"].is_null() {
            return Err("a served case has no code, and a refused one has one".to_owned());
        }
        if !served && !codes.contains(&expected["code"]) {
            return Err(format!("{} isn't a registered code", expected["code"]));
        }
        let denied = expected["code"] == "capability_denied";
        if denied != !expected["capability"].is_null()
            || (denied && !capabilities.contains(&expected["capability"]))
        {
            return Err("capability_denied names a capability, and nothing else does".to_owned());
        }
        if (op == "run.watch" && served) != expected["output_events"].is_boolean() {
            return Err("output_events is for a served run.watch only".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

/// `capability-grants.json` names the two decisions, the manifest's principals, capabilities,
/// codes, resources and payload kinds the schemas and registries define.
#[test]
fn capability_grant_cases_name_what_the_schemas_define() {
    let manifest = Manifest::load("policy", "capability-grants").unwrap();
    let principals = manifest.document["principals"].as_object().unwrap().clone();
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let capabilities = pointer(&schema, "/$defs/capability/enum")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    for (name, principal) in &principals {
        if let Some(granted) = principal.get("capabilities") {
            for capability in granted.as_array().unwrap() {
                assert!(
                    capabilities.contains(capability),
                    "{name}: {capability} isn't a capability"
                );
            }
        }
    }
    let codes = registered_codes();
    let errors = spec_json("protocol/errors.json").unwrap();
    let resources = errors["codes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["code"] == "not_found")
        .and_then(|entry| entry.pointer("/details/properties/resource/enum"))
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let kinds: Vec<Value> = spec_json("policy/records.json").unwrap()["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["kind"].clone())
        .collect();
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no json")?;
        let expected = case.expected().ok_or("no expected")?;
        let op = input["operation"].as_str().ok_or("no operation")?;
        if !GRANTED_APART_DECISIONS.contains(&op) {
            return Err(format!("{op} isn't a grant or a withdrawal"));
        }
        let principal = input["principal"].as_str().ok_or("no principal")?;
        if principal != "unknown" && !principals.contains_key(principal) {
            return Err(format!("{principal} isn't a principal of the manifest"));
        }
        if !capabilities.contains(&input["capability"]) {
            return Err(format!("{} isn't a capability", input["capability"]));
        }
        for record in input["records"].as_array().ok_or("no records")? {
            if !kinds.contains(record) {
                return Err(format!("{record} isn't a payload kind"));
            }
        }
        if expected["code"].is_null() == expected["appends"].is_null() {
            return Err("a case either appends or is refused".to_owned());
        }
        if !expected["code"].is_null() && !codes.contains(&expected["code"]) {
            return Err(format!("{} isn't a registered code", expected["code"]));
        }
        if !expected["resource"].is_null() && !resources.contains(&expected["resource"]) {
            return Err(format!("{} isn't a resource", expected["resource"]));
        }
        if !expected["appends"].is_null() && !kinds.contains(&expected["appends"]) {
            return Err(format!("{} isn't a payload kind", expected["appends"]));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_confirm_run_challenge_has_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{ConfirmRunChoice, DecisionChallengeParams};
    use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let choice = ConfirmRunChoice {
        run_id: "run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned(),
        invocation_fingerprint: "0".repeat(64),
    };
    enum_matches(
        &member_names(&choice).unwrap(),
        pointer(&schema, "/$defs/confirm_run_choice/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &member_names(&DecisionChallengeParams::confirm_run(choice.clone())).unwrap(),
        pointer(
            &schema,
            "/$defs/operations/decision.challenge/params/oneOf/9/required",
        )
        .unwrap(),
    )
    .unwrap();
    // A confirm_run challenge appends nothing, so it answers no payload: only the members the
    // result requires.
    let answered = DecisionChallengeResult {
        challenge: PresenceChallenge {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: "fake".to_owned(),
            decision_fingerprint: "0".repeat(64),
            issued_at: "2026-01-01T00:00:00Z".to_owned(),
            expires_at: "2026-01-01T00:02:00Z".to_owned(),
        },
        payload: None,
        readmissions: None,
        child_admissions: None,
        reacknowledgments: None,
        setting_changes: None,
    };
    enum_matches(
        &member_names(&answered).unwrap(),
        pointer(
            &schema,
            "/$defs/operations/decision.challenge/result/required",
        )
        .unwrap(),
    )
    .unwrap();
    // A target response is never valid: the schema takes null alone.
    assert_eq!(
        pointer(
            &schema,
            "/$defs/operations/decision.confirm_run/params/properties/target/type",
        )
        .unwrap(),
        &Value::from("null")
    );
}

/// The clients' requests (`spec/protocol/operations.md`, `request.create`;
/// `spec/policy/decisions.md`, requests): each type has exactly its schema object's members, the
/// optional ones present, the kinds and states are the schema's lists, the decision a request
/// holds reads as its kind's decision, and a decision's `request_id` is the one optional member
/// the five answering decisions add.
#[test]
fn the_request_shapes_have_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{
        ArtifactAction, ArtifactDecision, DecisionArtifactParams, DecisionDeclineRequestParams,
        DecisionDeclineRequestResult, DecisionSecretImportParams, DecisionSecretImportResult,
        DecisionStateResetParams, DeclinedState, PendingRequest, RequestPendingResult,
        SecretImportChallenge, SecretImportDecision, SecretImportEntry, StateResetDecision,
    };
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let decisions = spec_json("policy/decisions.schema.json").unwrap();
    let keys = |schema: &Value, path: &str| -> Value {
        Value::Array(
            pointer(schema, &format!("{path}/properties"))
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .map(Value::from)
                .collect(),
        )
    };
    enum_matches(
        &variant_strings(ops::ClientRequestKind::ALL).unwrap(),
        pointer(&operations, "/$defs/client_request_kind/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ops::ClientRequestState::ALL).unwrap(),
        pointer(&operations, "/$defs/client_request_state/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(overcoil_protocol::decisions::SecretImportReason::ALL).unwrap(),
        pointer(
            &decisions,
            "/$defs/secret_import_failure/properties/reason/enum",
        )
        .unwrap(),
    )
    .unwrap();
    let request_id = "req_01j8x7r0a2b4c6d8e0f2g4h6j8".to_owned();
    let command_id = "3f2a1c44-5b6d-4e7f-8a9b-0c1d2e3f4a5b".to_owned();
    let run_id = "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned();
    let requester = Requester {
        principal_id: "prn_01j8x3p0a2b4c6d8e0f2g4h6j8".to_owned(),
        name: "claude-code".to_owned(),
    };
    let save = ProfileSaveDecision {
        name: "tools".to_owned(),
        base_revision: Some(1),
        profile: serde_json::Map::new(),
    };
    let capability = CapabilityDecision {
        principal_id: requester.principal_id.clone(),
        capability: ops::Capability::RunsObserveScheduled,
    };
    let import = SecretImportDecision {
        file: "~/fake/keys.env".to_owned(),
        entries: vec![
            SecretImportEntry::key("fake_slot", "FAKE_KEY"),
            SecretImportEntry::whole_file("fake_whole"),
        ],
    };
    let checks: Vec<(Vec<String>, &Value, &str)> = vec![
        (
            member_names(&ops::RequestCreateParams {
                kind: ops::ClientRequestKind::StateReset,
                decision: serde_json::Map::new(),
            })
            .unwrap(),
            &operations,
            "/$defs/operations/request.create/params",
        ),
        (
            member_names(&ops::RequestCreateResult {
                request_id: request_id.clone(),
                state: ops::ClientRequestState::Pending,
            })
            .unwrap(),
            &operations,
            "/$defs/client_request_created",
        ),
        (
            member_names(&ops::RequestStatusParams {
                request_id: request_id.clone(),
            })
            .unwrap(),
            &operations,
            "/$defs/operations/request.status/params",
        ),
        (
            member_names(&ops::ClientRequest {
                request_id: request_id.clone(),
                kind: ops::ClientRequestKind::StateReset,
                decision: serde_json::Map::new(),
                state: ops::ClientRequestState::Declined,
                created_at: "2026-01-01T00:00:00Z".to_owned(),
                expires_at: "2026-01-08T00:00:00Z".to_owned(),
                ended_at: Some("2026-01-02T00:00:00Z".to_owned()),
                note: Some("no".to_owned()),
                failures: Some(Vec::new()),
            })
            .unwrap(),
            &operations,
            "/$defs/client_request",
        ),
        (
            member_names(&ops::StateListParams {
                command: "keeper".to_owned(),
                page: Some(ops::Page {
                    limit: Some(1),
                    cursor: None,
                }),
            })
            .unwrap(),
            &operations,
            "/$defs/operations/state.list/params",
        ),
        (
            member_names(&ops::StateListResult {
                command_id: command_id.clone(),
                items: Vec::new(),
                next_cursor: None,
                routine_state: None,
            })
            .unwrap(),
            &operations,
            "/$defs/operations/state.list/result",
        ),
        (
            member_names(&ops::StateFile {
                path: "seen".to_owned(),
                size: 1,
            })
            .unwrap(),
            &operations,
            "/$defs/operations/state.list/result/properties/items/items",
        ),
        (
            member_names(&ops::StateReadParams {
                command: "keeper".to_owned(),
                path: "seen".to_owned(),
                offset: Some(0),
                length: Some(1),
            })
            .unwrap(),
            &operations,
            "/$defs/operations/state.read/params",
        ),
        (
            member_names(&save).unwrap(),
            &operations,
            "/$defs/profile_change",
        ),
        (
            member_names(&PendingRequest {
                request_id: request_id.clone(),
                requester: requester.clone(),
                kind: ops::ClientRequestKind::GrantCapability,
                decision: serde_json::Map::new(),
                created_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            &decisions,
            "/$defs/pending_request",
        ),
        (
            member_names(&requester).unwrap(),
            &decisions,
            "/$defs/pending_request/properties/requester",
        ),
        (
            member_names(&RequestPendingResult {
                requests: Vec::new(),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/request.pending/result",
        ),
        (
            member_names(&DecisionDeclineRequestParams {
                request_id: request_id.clone(),
                note: Some("no".to_owned()),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.decline_request/params",
        ),
        (
            member_names(&DecisionDeclineRequestResult {
                request_id: request_id.clone(),
                state: DeclinedState::Declined,
                decided_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.decline_request/result",
        ),
        (
            member_names(&ArtifactDecision {
                run_id: run_id.clone(),
                name: "report.md".to_owned(),
                action: ArtifactAction::Protect,
            })
            .unwrap(),
            &decisions,
            "/$defs/artifact_decision",
        ),
        (
            member_names(&StateResetDecision {
                command_id: command_id.clone(),
            })
            .unwrap(),
            &decisions,
            "/$defs/state_reset_decision",
        ),
        (
            member_names(&import).unwrap(),
            &decisions,
            "/$defs/secret_import_decision",
        ),
        (
            // An entry names a key or the whole file, never both, so the two entries together
            // write every member of the schema's entry.
            {
                let mut members = member_names(&import.entries[0]).unwrap();
                members.extend(member_names(&import.entries[1]).unwrap());
                members.sort();
                members.dedup();
                members
            },
            &decisions,
            "/$defs/secret_import_entry",
        ),
        (
            member_names(&overcoil_protocol::decisions::SecretImportFailure {
                entry: 0,
                slot: "fake_slot".to_owned(),
                reason: overcoil_protocol::decisions::SecretImportReason::KeyNotFound,
            })
            .unwrap(),
            &decisions,
            "/$defs/secret_import_failure",
        ),
        (
            member_names(&SecretImportChallenge {
                request_id: request_id.clone(),
                decision: import.clone(),
            })
            .unwrap(),
            &decisions,
            "/$defs/secret_import_challenge",
        ),
        (
            member_names(&ops::SecretAddParams {
                slot: "fake_slot".to_owned(),
                value: "fake-value".to_owned(),
            })
            .unwrap(),
            &operations,
            "/$defs/operations/secret.add/params",
        ),
        (
            member_names(&overcoil_protocol::decisions::SecretAddChallenge {
                request_id: request_id.clone(),
                decision: overcoil_protocol::decisions::SecretDecision {
                    slot: "fake_slot".to_owned(),
                },
            })
            .unwrap(),
            &decisions,
            "/$defs/secret_add_challenge",
        ),
        (
            member_names(&overcoil_protocol::decisions::DecisionSecretAddParams {
                request_id: request_id.clone(),
                decision: overcoil_protocol::decisions::SecretDecision {
                    slot: "fake_slot".to_owned(),
                },
                presence: None,
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.secret_add/params",
        ),
        (
            member_names(&overcoil_protocol::decisions::DecisionSecretAddResult {
                request_id: request_id.clone(),
                saved: overcoil_protocol::decisions::DecisionSecretSetResult {
                    slot: "fake_slot".to_owned(),
                    replaced: false,
                    created_at: "2026-01-01T00:00:00Z".to_owned(),
                    rotated_at: "2026-01-01T00:00:00Z".to_owned(),
                },
                decided_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.secret_add/result",
        ),
        (
            member_names(&DecisionSecretImportParams {
                request_id: request_id.clone(),
                decision: import.clone(),
                presence: None,
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.secret_import/params",
        ),
        (
            member_names(&DecisionSecretImportResult {
                request_id: request_id.clone(),
                slots: Vec::new(),
                failures: Vec::new(),
                decided_at: "2026-01-01T00:00:00Z".to_owned(),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.secret_import/result",
        ),
        (
            member_names(&DecisionProfileSaveParams {
                decision: save.clone(),
                presence: None,
                request_id: Some(request_id.clone()),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.profile_save/params",
        ),
        (
            member_names(&DecisionProfileDeleteParams {
                decision: ProfileDeleteDecision {
                    name: "tools".to_owned(),
                    revision: 1,
                },
                presence: None,
                request_id: Some(request_id.clone()),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.profile_delete/params",
        ),
        (
            member_names(&DecisionGrantCapabilityParams {
                decision: capability.clone(),
                presence: None,
                request_id: Some(request_id.clone()),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.grant_capability/params",
        ),
        (
            member_names(&DecisionArtifactParams {
                run_id: run_id.clone(),
                name: "report.md".to_owned(),
                action: ArtifactAction::Delete,
                request_id: Some(request_id.clone()),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.artifact/params",
        ),
        (
            member_names(&DecisionStateResetParams {
                command_id: command_id.clone(),
                request_id: Some(request_id.clone()),
            })
            .unwrap(),
            &decisions,
            "/$defs/operations/decision.state_reset/params",
        ),
    ];
    for (members, schema, path) in checks {
        enum_matches(&members, &keys(schema, path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    // Each kind's decision is the shape its `then` names, and nothing reads as another's.
    let decision_of = |kind: &str| -> String {
        let branches = pointer(&operations, "/$defs/client_request_decision/allOf")
            .unwrap()
            .as_array()
            .unwrap();
        let branch = branches
            .iter()
            .find(|branch| branch["if"]["properties"]["kind"]["const"] == kind)
            .unwrap_or_else(|| panic!("no branch for {kind}"));
        branch["then"]["properties"]["decision"]["$ref"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for kind in ops::ClientRequestKind::ALL {
        assert!(!decision_of(kind.as_str()).is_empty(), "{kind:?}");
    }
    assert!(decision_of("grant_capability").ends_with("/capability_decision"));
    assert!(decision_of("artifact").ends_with("/artifact_decision"));
    assert!(decision_of("state_reset").ends_with("/state_reset_decision"));
    assert!(decision_of("profile_save").ends_with("/profile_change"));
    assert!(decision_of("profile_delete").ends_with("/profile_delete_decision"));
    // The request's own ID is not the envelope's, which deduplicates its submission.
    let envelope = spec_json("protocol/envelope.schema.json").unwrap();
    assert_ne!(
        pointer(&operations, "/$defs/client_request_id/pattern").unwrap(),
        pointer(&envelope, "/$defs/request_id/pattern").unwrap()
    );
    let deduplicated = pointer(&envelope, "/$defs/deduplicated_operation/enum").unwrap();
    for op in ["request.create", "profile.save", "profile.delete"] {
        assert!(
            deduplicated.as_array().unwrap().contains(&Value::from(op)),
            "{op}"
        );
    }
}

/// `settings.set`'s one line names exactly the members the schema's `setting_change` pairs, each
/// with the settings file schema's definition of its value.
#[test]
fn a_settings_line_names_the_schemas_members() {
    use overcoil_protocol::decisions::SettingChange;
    use overcoil_protocol::ops::{AgentName, AgentOpenIn, Appearance};
    use serde_json::json;
    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let pairs = pointer(&schema, "/$defs/setting_change/oneOf")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let listed: Vec<(String, Value)> = pairs
        .iter()
        .map(|pair| {
            (
                pair["properties"]["member"]["const"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                pair["properties"]["value"].clone(),
            )
        })
        .collect();
    let one_of_each = [
        SettingChange::Appearance(Appearance::Dark),
        SettingChange::AgentUse(AgentName::Codex),
        SettingChange::AgentOpenIn(AgentOpenIn::App),
        SettingChange::AskEachTime(true),
        SettingChange::AutoUpdate(false),
        SettingChange::AskForAccess(true),
    ];
    let members: Vec<String> = one_of_each
        .iter()
        .map(|change| {
            let wire = serde_json::to_value(change).unwrap();
            assert_eq!(wire["member"], change.member());
            assert_eq!(
                wire["value"].to_string().trim_matches('"'),
                change.value_text()
            );
            change.member().to_owned()
        })
        .collect();
    // The folder editor adds these variants with the scoped writer. A variant that
    // starts accepting its valid request must join the round trip above immediately.
    const PENDING_FOLDER_WRITES: [&str; 2] = ["git.morning_sync.enabled", "git.morning_sync.time"];
    let settings = spec_json("storage/settings-file.schema.json").unwrap();
    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let root = &operations["$defs"]["root_entry"];
    let sync = &root["properties"]["morning_sync"];
    assert_eq!(sync["required"], json!(["enabled", "time", "read"]));
    let mut expected = members;
    for member in PENDING_FOLDER_WRITES {
        let pair = pairs
            .iter()
            .find(|pair| pair["properties"]["member"]["const"] == member)
            .unwrap();
        assert_eq!(
            pair["required"],
            json!(["member", "value", "root_id", "read"])
        );
        let key = member.strip_prefix("git.morning_sync.").unwrap();
        assert_eq!(sync["properties"][key], pair["properties"]["value"]);
        for (field, definition) in [("root_id", "root_id"), ("read", "settings_read")] {
            let reference = format!("#/$defs/{definition}");
            assert_eq!(
                pair["properties"][field]["$ref"],
                format!("{}{reference}", operations["$id"].as_str().unwrap())
            );
            let source = if field == "root_id" { root } else { sync };
            assert_eq!(source["properties"][field]["$ref"], reference);
        }
        let request = json!({
            "member": member,
            "value": settings["$defs"][member]["default"],
            "root_id": "root_01j8x3m0a2b4c6d8e0f2g4h6j8",
            "read": {"number": 1, "at": "2026-01-02T03:04:05Z"}
        });
        assert!(
            serde_json::from_value::<SettingChange>(request).is_err(),
            "{member}"
        );
        expected.push(member.to_owned());
    }
    assert_eq!(
        listed
            .iter()
            .map(|(member, _)| member.clone())
            .collect::<Vec<_>>(),
        expected
    );
    for (member, value) in &listed {
        let in_file = member
            .split('.')
            .fold(&settings, |at, key| &at["properties"][key]);
        match value.get("$ref").and_then(Value::as_str) {
            Some(reference) => assert_eq!(
                in_file["$ref"]
                    .as_str()
                    .map(|own| own.trim_start_matches('#')),
                reference.split_once('#').map(|(_, at)| at),
                "{member}"
            ),
            None => assert_eq!(in_file["type"], value["type"], "{member}"),
        }
    }
    // Both operations read the one definition.
    for end in ["params", "result"] {
        assert_eq!(
            pointer(
                &schema,
                &format!("/$defs/operations/settings.set/{end}/$ref")
            )
            .unwrap(),
            "#/$defs/setting_change"
        );
    }
}

/// The settings file's safety values on the approval endpoint have exactly their schema members:
/// a page and its changes, `decision.settings`' parameters and result, the challenge's
/// `settings` member, and the scope and direction words the record schema and the change name.
#[test]
fn the_settings_page_shapes_have_exactly_the_schema_members() {
    use overcoil_protocol::decisions::{
        DecisionSettingsParams, DecisionSettingsResult, PendingSetting, SettingDirection,
        SettingScope, SettingsAnswer, SettingsDecided, SettingsPage, SettingsPageChoice,
        SettingsPendingResult,
    };
    let decisions = spec_json("policy/decisions.schema.json").unwrap();
    let record = spec_json("policy/record.schema.json").unwrap();
    let properties = |document: &Value, path: &str| -> Value {
        Value::Array(
            pointer(document, &format!("{path}/properties"))
                .unwrap()
                .as_object()
                .unwrap()
                .keys()
                .map(|key| Value::String(key.clone()))
                .collect(),
        )
    };
    let change = PendingSetting {
        key: "confirmations.lifetime_seconds".to_owned(),
        scope: SettingScope::Command {
            name: "00000000-0000-4000-8000-000000000002".to_owned(),
        },
        in_force: Value::from(300),
        asked: Value::from(600),
        direction: SettingDirection::Looser,
        reaches_new_commands: false,
    };
    enum_matches(
        &member_names(&change).unwrap(),
        &properties(&decisions, "/$defs/pending_setting"),
    )
    .unwrap();
    let page = SettingsPage {
        page_id: "set_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        read: 2,
        read_at: "2026-09-15T08:00:00Z".to_owned(),
        changes: vec![change],
    };
    enum_matches(
        &member_names(&page).unwrap(),
        &properties(&decisions, "/$defs/settings_page"),
    )
    .unwrap();
    let pending = SettingsPendingResult { pages: vec![page] };
    enum_matches(
        &member_names(&pending).unwrap(),
        &properties(&decisions, "/$defs/operations/settings.pending/result"),
    )
    .unwrap();
    let params = DecisionSettingsParams {
        page_id: "set_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        answer: SettingsAnswer::Decline,
        note: Some("not now".to_owned()),
        presence: None,
    };
    enum_matches(
        &member_names(&params).unwrap(),
        &properties(&decisions, "/$defs/operations/decision.settings/params"),
    )
    .unwrap();
    let result = DecisionSettingsResult {
        page_id: "set_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        state: SettingsDecided::Declined,
        decided_at: "2026-09-15T08:00:00Z".to_owned(),
        seqs: Vec::new(),
    };
    enum_matches(
        &member_names(&result).unwrap(),
        &properties(&decisions, "/$defs/operations/decision.settings/result"),
    )
    .unwrap();
    let choice = SettingsPageChoice {
        page_id: "set_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
    };
    let named = pointer(
        &decisions,
        "/$defs/operations/decision.challenge/params/oneOf",
    )
    .unwrap()
    .as_array()
    .unwrap()
    .iter()
    .find(|branch| branch["required"] == serde_json::json!(["settings"]))
    .unwrap()
    .clone();
    enum_matches(
        &member_names(&choice).unwrap(),
        &properties(&named, "/properties/settings"),
    )
    .unwrap();
    enum_matches(
        &variant_strings(SettingDirection::ALL).unwrap(),
        pointer(
            &decisions,
            "/$defs/pending_setting/properties/direction/enum",
        )
        .unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(SettingsAnswer::ALL).unwrap(),
        pointer(
            &decisions,
            "/$defs/operations/decision.settings/params/properties/answer/enum",
        )
        .unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(SettingsDecided::ALL).unwrap(),
        pointer(
            &decisions,
            "/$defs/operations/decision.settings/result/properties/state/enum",
        )
        .unwrap(),
    )
    .unwrap();
    // A scope's kinds are the record schema's, global with no name.
    let kinds = pointer(&record, "/$defs/setting_scope/oneOf/1/properties/kind/enum").unwrap();
    // Output proposals use this scope when the settings writer supports them.
    const PENDING_OUTPUT_SCOPES: [&str; 1] = ["output_folder"];
    for kind in PENDING_OUTPUT_SCOPES {
        assert!(kinds.as_array().unwrap().contains(&Value::from(kind)));
        let value = serde_json::json!({"kind":kind,"name":"Reports"});
        assert!(serde_json::from_value::<SettingScope>(value).is_err());
    }
    for (scope, kind) in [
        (
            SettingScope::Command {
                name: "x".to_owned(),
            },
            "command",
        ),
        (
            SettingScope::Folder {
                name: "x".to_owned(),
            },
            "folder",
        ),
        (
            SettingScope::Client {
                name: "x".to_owned(),
            },
            "client",
        ),
        (
            SettingScope::Schedule {
                name: "x".to_owned(),
            },
            "schedule",
        ),
    ] {
        assert_eq!(serde_json::to_value(&scope).unwrap()["kind"], kind);
        assert!(kinds.as_array().unwrap().contains(&Value::from(kind)));
    }
    assert_eq!(
        serde_json::to_value(SettingScope::Global).unwrap(),
        serde_json::json!({"kind": "global"})
    );
}

/// A problem has exactly the schema's members, each optional one present once written, and so do
/// its flow step, occurrence, decision and failure; `problem.list` and `problem.show` take
/// exactly their parameters; and the kinds, states, stages and resolutions are the schema's lists.
#[test]
fn the_problem_shapes_have_exactly_the_schema_members() {
    use overcoil_protocol::envelope::NextStep;
    use overcoil_protocol::ops::{
        CommandSummary, Page, Problem, ProblemDecision, ProblemFailure, ProblemFlowStep,
        ProblemKind, ProblemListParams, ProblemOccurrence, ProblemResolution, ProblemShowParams,
        ProblemStage, ProblemState,
    };

    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let at = |path: &str| pointer(&schema, path).unwrap().clone();
    let problem = Problem {
        problem_id: "prb_01j8x4c0b2c4d6e8f0g2h4j6k8".to_owned(),
        kind: ProblemKind::RunFailed,
        recorded_at: "2026-09-15T08:40:00.000Z".to_owned(),
        command: Some(CommandSummary {
            id: "8730cfc7-f70a-4e48-b37f-bff7d321c5e0".to_owned(),
            root: "personal".to_owned(),
            name: "print-message".to_owned(),
            title: None,
        }),
        run_id: Some("run_01j8x4b0c2d4e6f8g0h2j4k6m8".to_owned()),
        flow_step: Some(ProblemFlowStep {
            flow_run_id: "run_01j8x4b0c2d4e6f8g0h2j4k6m9".to_owned(),
            step: "fetch".to_owned(),
        }),
        occurrence: Some(ProblemOccurrence {
            schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
            revision: 1,
            due_at: "2026-09-15T08:30:00.000Z".to_owned(),
        }),
        decision: Some(ProblemDecision {
            operation: "decision.admit".to_owned(),
            stage: ProblemStage::Challenge,
        }),
        code: Some("not_approved".to_owned()),
        reason: Some("failed".to_owned()),
        message: "Run of print-message failed with exit code 2.".to_owned(),
        field: Some("/params".to_owned()),
        details: Some(serde_json::Map::new()),
        next_step: Some(NextStep {
            action: "fix_file".to_owned(),
            text: "Fix the command file.".to_owned(),
            command: None,
        }),
        failure: Some(ProblemFailure {
            exit_code: Some(2),
            signal: None,
            spawn_error: None,
        }),
        resolved_at: Some("2026-09-15T09:20:00.000Z".to_owned()),
        resolved_by: Some(ProblemResolution::LaterSuccess),
    };
    let checks = [
        (member_names(&problem).unwrap(), "/$defs/problem/required"),
        (
            member_names(problem.flow_step.as_ref().unwrap()).unwrap(),
            "/$defs/problem/properties/flow_step/oneOf/0/required",
        ),
        (
            member_names(problem.occurrence.as_ref().unwrap()).unwrap(),
            "/$defs/problem/properties/occurrence/oneOf/0/required",
        ),
        (
            member_names(problem.decision.as_ref().unwrap()).unwrap(),
            "/$defs/problem/properties/decision/oneOf/0/required",
        ),
        (
            member_names(problem.failure.as_ref().unwrap()).unwrap(),
            "/$defs/problem/properties/failure/oneOf/0/required",
        ),
    ];
    for (members, path) in checks {
        enum_matches(&members, &at(path)).unwrap();
    }
    let params = ProblemListParams {
        kinds: Some(vec![ProblemKind::DecisionRefused]),
        command: Some(None),
        state: Some(ProblemState::All),
        page: Some(Page {
            limit: Some(20),
            cursor: Some(None),
        }),
    };
    let listed: Vec<Value> = at("/$defs/operations/problem.list/params/properties")
        .as_object()
        .unwrap()
        .keys()
        .map(|key| Value::String(key.clone()))
        .collect();
    enum_matches(&member_names(&params).unwrap(), &Value::Array(listed)).unwrap();
    let show = ProblemShowParams {
        problem_id: problem.problem_id.clone(),
    };
    enum_matches(
        &member_names(&show).unwrap(),
        &at("/$defs/operations/problem.show/params/required"),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ProblemKind::ALL).unwrap(),
        &at("/$defs/problem_kind/enum"),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ProblemState::ALL).unwrap(),
        &at("/$defs/problem_state/enum"),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ProblemStage::ALL).unwrap(),
        &at("/$defs/problem/properties/decision/oneOf/0/properties/stage/enum"),
    )
    .unwrap();
    let resolutions: Vec<Value> = at("/$defs/problem/properties/resolved_by/enum")
        .as_array()
        .unwrap()
        .iter()
        .filter(|value| !value.is_null())
        .cloned()
        .collect();
    enum_matches(
        &variant_strings(ProblemResolution::ALL).unwrap(),
        &Value::Array(resolutions),
    )
    .unwrap();
}

/// `runtime.status`'s `settings.presence` is the schema's, its decisions are the catalogue's: the
/// eight a `presence` key names, then each `presence.also_ask_for` may list, and its default is
/// what the catalogue's defaults ask.
#[test]
fn the_presence_in_force_names_the_catalogues_decisions() {
    use overcoil_protocol::presence::{PresenceDecision, PresenceSettings};

    let operations = spec_json("protocol/operations.schema.json").unwrap();
    let catalogue = spec_json("storage/settings.json").unwrap();
    let presence = PresenceSettings::default();
    enum_matches(
        &member_names(&presence).unwrap(),
        pointer(
            &operations,
            "/$defs/settings_status/properties/presence/required",
        )
        .unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(PresenceDecision::ALL).unwrap(),
        pointer(&operations, "/$defs/presence_decision/enum").unwrap(),
    )
    .unwrap();
    let key = |name: &str| {
        catalogue["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|key| key["key"] == name)
            .unwrap_or_else(|| panic!("{name}"))
            .clone()
    };
    let also = key("presence.also_ask_for");
    let added: Vec<&str> = also["type"]["values"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    for decision in PresenceDecision::ALL.iter().copied() {
        match decision.key() {
            Some(name) => {
                let entry = key(&name);
                assert_eq!(entry["type"]["type"], "boolean", "{name}");
                assert_eq!(entry["strict"], "true", "{name}");
                assert_eq!(entry["default"], true, "{name}");
                assert!(!added.contains(&decision.as_str()), "{name}");
                assert!(presence.asks(decision), "{name}");
            }
            None => {
                assert!(added.contains(&decision.as_str()), "{}", decision.as_str());
                assert!(!presence.asks(decision), "{}", decision.as_str());
            }
        }
    }
    assert_eq!(added.len(), 9);
    assert_eq!(also["default"], serde_json::json!([]));
    assert_eq!(
        serde_json::json!(presence.allow_password),
        key("presence.allow_password")["default"]
    );
}

/// Each decision `presence.also_ask_for` may add has a challenge member whose definition is the
/// shape the protocol sends, and an offer's names no sensitive input.
#[test]
fn every_decision_the_settings_file_may_ask_presence_for_can_be_challenged() {
    use overcoil_protocol::decisions::{
        AnswerWaitDecision, ArchiveCommandDecision, CapabilityDecision, DecisionChallengeParams,
        RemoveRootDecision, RevokeClientDecision, SkipCleanupDecision, TakeOfferChoice, WaitAnswer,
    };

    let schema = spec_json("policy/decisions.schema.json").unwrap();
    let alternatives = pointer(&schema, "/$defs/operations/decision.challenge/params/oneOf")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let challenge = DecisionChallengeParams {
        archive_command: Some(ArchiveCommandDecision {
            command_id: "3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35".to_owned(),
            full_file_revision: "0".repeat(64),
        }),
        revoke_client: Some(RevokeClientDecision {
            principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            running_flows: None,
        }),
        withdraw_capability: Some(CapabilityDecision {
            principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            capability: ops::Capability::RunsObserveScheduled,
        }),
        remove_root: Some(RemoveRootDecision {
            root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        }),
        skip_cleanup: Some(SkipCleanupDecision {
            run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        }),
        answer_wait: Some(AnswerWaitDecision {
            run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            step: "deploy".to_owned(),
            item: None,
            scope_item: None,
            answer: WaitAnswer::Open,
        }),
        take_offer: Some(TakeOfferChoice {
            offer_id: "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        }),
        ..DecisionChallengeParams::default()
    };
    let value = serde_json::to_value(&challenge).unwrap();
    for (member, named) in value.as_object().unwrap() {
        let alternative = alternatives
            .iter()
            .find(|alternative| alternative["required"] == serde_json::json!([member]))
            .unwrap_or_else(|| panic!("{member}"));
        let reference = alternative["properties"][member]["$ref"].as_str().unwrap();
        let definition = pointer(&schema, reference.strip_prefix('#').unwrap()).unwrap();
        let names: Vec<String> = named.as_object().unwrap().keys().cloned().collect();
        enum_matches(&names, &definition["required"]).unwrap_or_else(|e| panic!("{member}: {e}"));
    }
    assert_eq!(value.as_object().unwrap().len(), 7);
    assert_eq!(
        value["take_offer"],
        serde_json::json!({"offer_id": "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9"})
    );
}

/// A runtime log entry has exactly the schema's members, its IDs too, `log.read` takes exactly
/// its parameters, and the levels and events are the schema's lists.
#[test]
fn the_log_shapes_have_exactly_the_schema_members() {
    use overcoil_protocol::ops::{LogEntry, LogEvent, LogIds, LogLevel, LogReadParams};

    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let at = |path: &str| pointer(&schema, path).unwrap().clone();
    let entry = LogEntry {
        at: "2026-09-15T08:40:00.000Z".to_owned(),
        level: LogLevel::Warning,
        event: LogEvent::ProblemRecorded,
        message: "A run_rejected problem was recorded.".to_owned(),
        code: Some("not_approved".to_owned()),
        ids: LogIds {
            problem_id: Some("prb_01j8x4c0b2c4d6e8f0g2h4j6k8".to_owned()),
            schedule_id: Some("sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned()),
        },
    };
    enum_matches(
        &member_names(&entry).unwrap(),
        &at("/$defs/log_entry/required"),
    )
    .unwrap();
    let keys = |path: &str| -> Value {
        Value::Array(
            at(path)
                .as_object()
                .unwrap()
                .keys()
                .map(|key| Value::String(key.clone()))
                .collect(),
        )
    };
    enum_matches(
        &member_names(&entry.ids).unwrap(),
        &keys("/$defs/log_entry/properties/ids/properties"),
    )
    .unwrap();
    let params = LogReadParams {
        lines: Some(10),
        min_level: Some(LogLevel::Error),
        events: Some(vec![LogEvent::Panic]),
        since: Some(None),
    };
    enum_matches(
        &member_names(&params).unwrap(),
        &keys("/$defs/operations/log.read/params/properties"),
    )
    .unwrap();
    enum_matches(
        &variant_strings(LogLevel::ALL).unwrap(),
        &at("/$defs/log_level/enum"),
    )
    .unwrap();
    enum_matches(
        &variant_strings(LogEvent::ALL).unwrap(),
        &at("/$defs/log_event/enum"),
    )
    .unwrap();
    // An entry with no IDs writes an empty object, which the schema requires.
    let bare = LogEntry {
        ids: LogIds::default(),
        ..entry
    };
    assert_eq!(
        serde_json::to_value(&bare).unwrap()["ids"],
        serde_json::json!({})
    );
    assert!(LogLevel::Error.at_least(LogLevel::Warning));
    assert!(LogLevel::Warning.at_least(LogLevel::Warning));
    assert!(!LogLevel::Info.at_least(LogLevel::Warning));
}

// These fragments cannot enter the live registries until the runtime serves them.
// Replace this check with the ordinary typed examples on activation.
#[test]
fn output_folder_fragments_round_trip_the_shared_types() {
    const PENDING_OUTPUT_CLIENTS: (&str, &str) = ("output_folder.list", "register_output_folder");
    let (operation, kind) = PENDING_OUTPUT_CLIENTS;
    let fragment = spec_json("protocol/output-folders.schema.json").unwrap();
    let definitions = &fragment["$defs"];
    let active = spec_json("protocol/operations.schema.json").unwrap();
    let state = &active["$defs"]["root_entry"]["properties"]["state"]["$ref"];
    assert_eq!(state, "#/$defs/folder_state");
    assert_eq!(
        definitions["output_folder_entry"]["properties"]["state"]["$ref"],
        format!(
            "{}{}",
            active["$id"].as_str().unwrap(),
            state.as_str().unwrap()
        )
    );
    let registered = &definitions["operations"];
    assert_eq!(registered.as_object().unwrap().len(), 1);
    assert!(registered.get(operation).is_some());
    assert!(operation_name(operation).is_err());
    let pair = &definitions["client_request"];
    assert_eq!(pair["properties"]["kind"]["const"], kind);
    assert!(serde_json::from_value::<ops::ClientRequestKind>(Value::from(kind)).is_err());

    let surface = spec_json("mcp/surface.json").unwrap();
    let supplement = spec_json("mcp/output-folders.json").unwrap();
    assert_eq!(surface["tool_surface"], supplement["tool_surface"]);
    let tools = supplement["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    let tool = &tools[0];
    assert_eq!(tool["op"], operation);
    assert_eq!(tool["tool"], operation.replace('.', "_"));
    assert_eq!(tool["schema"], "protocol");
    assert!(
        surface["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|active| active["tool"] != tool["tool"] && active["op"] != tool["op"])
    );
    let tool_schema = spec_json("mcp/surface.schema.json").unwrap();
    enum_matches(
        &member_names(tool).unwrap(),
        &tool_schema["$defs"]["tool"]["required"],
    )
    .unwrap();

    let manifest = Manifest::load("protocol", "output-folders").unwrap();
    let mut seen = Vec::new();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("missing request")?["json"];
        let request = round_trip::<Request>(input)?;
        let response =
            round_trip::<Response>(&case.expected().ok_or("missing answer")?["response"])?;
        assert_eq!(request.protocol, PROTOCOL_VERSION);
        assert_eq!(response.protocol, request.protocol);
        assert_eq!(response.id.as_ref(), Some(&request.id));
        assert_eq!(response.request_id, request.request_id);
        assert!(response.ok);
        let params = &input["params"];
        let result = Value::Object(response.result.ok_or("missing result")?);
        if request.op == operation {
            round_trip::<ops::PageParams>(params)?;
            enum_matches(
                &member_names(&result)?,
                &registered[operation]["result"]["required"],
            )?;
            let items = result["items"].as_array().ok_or("missing entries")?;
            assert!(!items.is_empty());
            for item in items {
                enum_matches(
                    &member_names(item)?,
                    &definitions["output_folder_entry"]["required"],
                )?;
                round_trip::<ops::RootState>(&item["state"])?;
            }
        } else {
            assert_eq!(request.op, "request.create");
            enum_matches(&member_names(params)?, &pair["required"])?;
            assert_eq!(params["kind"], kind);
            round_trip::<overcoil_protocol::decisions::RootDecision>(&params["decision"])?;
            let result = round_trip::<ops::RequestCreateResult>(&result)?;
            assert_eq!(result.state, ops::ClientRequestState::Pending);
        }
        seen.push(request.op);
        Ok(())
    })
    .unwrap();
    enum_matches(&seen, &serde_json::json!([operation, "request.create"])).unwrap();
}

#[test]
fn output_settings_reuse_only_the_two_existing_safety_keys() {
    let fragment = spec_json("storage/output-folder-settings.schema.json").unwrap();
    let active = spec_json("storage/settings-file.schema.json").unwrap();
    assert!(active["properties"].get("output_folders").is_none());
    let scope = &fragment["additionalProperties"];
    assert_eq!(scope["additionalProperties"], false);
    let keys = scope["properties"].as_object().unwrap();
    assert_eq!(keys.len(), 2);
    for key in ["path", "registered"] {
        assert!(active["$defs"].get(key).is_some());
        assert_eq!(
            keys[key]["$ref"],
            format!("{}#/$defs/{key}", active["$id"].as_str().unwrap())
        );
    }
}
