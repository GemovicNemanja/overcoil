//! The typed calls the core makes, one function per operation it uses. Each one serializes the
//! protocol crate's parameter type, sends it through a [`ProtocolClient`] and reads the result
//! type back, so the core never touches a JSON member by name.

use overcoil_protocol::decisions::RetentionChoice;
use overcoil_protocol::ops::{
    ArtifactListParams, ArtifactListResult, ArtifactReadParams, ArtifactReadResult,
    ClientListParams, ClientListResult, CommandDependentsParams, CommandDependentsResult,
    CommandGraphResult, CommandListParams, CommandListResult, CommandParams,
    CommandRevisionsParams, CommandRevisionsResult, CommandShowResult, CommandSourceParams,
    CommandSourceResult, Dependent, EventsWatchParams, EventsWatchResult, ExampleListParams,
    ExampleListResult, ExportRaycastParams, ExportRaycastResult, ExportStatusParams,
    ExportStatusResult, HistoryListParams, HistoryListResult, InvocationParams, NotificationsRead,
    OfferListParams, OfferListResult, OperationName, Page, PageParams, PendingPerson,
    ProblemListParams, ProblemListResult, ProfileListResult, ProfileShowParams, ProfileShowResult,
    RepairBuildParams, RepairBuildResult, ResultGetResult, RetentionShowParams,
    RetentionShowResult, RootListResult, RunCancelResult, RunOutputParams, RunOutputResult,
    RunParams, RunPreviewResult, RunRequestResult, RunStatusResult, RunStepsParams, RunStepsResult,
    RunWatchParams, RunWatchResult, RuntimeStatusParams, RuntimeStatusResult, ScheduleListParams,
    ScheduleListResult, ScheduleShowParams, ScheduleShowResult, SecretListResult, StepRow,
    SubscriptionCancelParams, SubscriptionCancelResult, VerifyRequestParams, VerifyRequestResult,
    VerifyStatusParams, VerifyStatusResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::session::to_params;
use super::{ClientError, ProtocolClient};

fn call<P: Serialize, R: DeserializeOwned>(
    client: &mut dyn ProtocolClient,
    op: OperationName,
    params: &P,
    request_id: Option<String>,
) -> Result<R, ClientError> {
    let params = to_params(op, params)?;
    let result = client.call(op, params, request_id)?;
    serde_json::from_value(Value::Object(result)).map_err(|error| ClientError::Malformed {
        op: op.as_str().to_owned(),
        reason: error.to_string(),
    })
}

/// Turns `unknown_operation` into `None`, for the operations the design needs that a runtime
/// may not serve. Every other outcome passes through.
pub fn served<R>(result: Result<R, ClientError>) -> Result<Option<R>, ClientError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.is_refusal("unknown_operation") => Ok(None),
        Err(error) => Err(error),
    }
}

/// `runtime.status`, with the helper's notification settings read again or as last read.
pub fn runtime_status(
    client: &mut dyn ProtocolClient,
    notifications: NotificationsRead,
) -> Result<RuntimeStatusResult, ClientError> {
    call(
        client,
        OperationName::RuntimeStatus,
        &RuntimeStatusParams {
            notifications: Some(notifications),
        },
        None,
    )
}

pub fn client_list(
    client: &mut dyn ProtocolClient,
    params: &ClientListParams,
) -> Result<ClientListResult, ClientError> {
    call(client, OperationName::ClientList, params, None)
}

pub fn command_list(
    client: &mut dyn ProtocolClient,
    params: &CommandListParams,
) -> Result<CommandListResult, ClientError> {
    call(client, OperationName::CommandList, params, None)
}

pub fn command_show(
    client: &mut dyn ProtocolClient,
    command: &str,
) -> Result<CommandShowResult, ClientError> {
    let params = CommandParams {
        command: command.to_owned(),
    };
    call(client, OperationName::CommandShow, &params, None)
}

pub fn command_source(
    client: &mut dyn ProtocolClient,
    command: &str,
) -> Result<CommandSourceResult, ClientError> {
    let params = CommandSourceParams {
        command: command.to_owned(),
        revision: None,
    };
    call(client, OperationName::CommandSource, &params, None)
}

/// A command file's bytes at an earlier retained revision.
pub fn command_source_at(
    client: &mut dyn ProtocolClient,
    command: &str,
    revision: &str,
) -> Result<CommandSourceResult, ClientError> {
    let params = CommandSourceParams {
        command: command.to_owned(),
        revision: Some(Some(revision.to_owned())),
    };
    call(client, OperationName::CommandSource, &params, None)
}

pub fn command_revisions(
    client: &mut dyn ProtocolClient,
    command: &str,
) -> Result<CommandRevisionsResult, ClientError> {
    let params = CommandRevisionsParams {
        command: command.to_owned(),
        page: None,
    };
    call(client, OperationName::CommandRevisions, &params, None)
}

pub fn run_preview(
    client: &mut dyn ProtocolClient,
    params: &InvocationParams,
) -> Result<RunPreviewResult, ClientError> {
    call(client, OperationName::RunPreview, params, None)
}

pub fn run_request(
    client: &mut dyn ProtocolClient,
    params: &InvocationParams,
    request_id: String,
) -> Result<RunRequestResult, ClientError> {
    call(client, OperationName::RunRequest, params, Some(request_id))
}

pub fn run_status(
    client: &mut dyn ProtocolClient,
    run_id: &str,
) -> Result<RunStatusResult, ClientError> {
    let params = RunParams {
        run_id: run_id.to_owned(),
    };
    call(client, OperationName::RunStatus, &params, None)
}

/// `command.graph`: a flow's graph from its current file and the catalogue.
pub fn command_graph(
    client: &mut dyn ProtocolClient,
    command: &str,
) -> Result<CommandGraphResult, ClientError> {
    let params = CommandParams {
        command: command.to_owned(),
    };
    call(client, OperationName::CommandGraph, &params, None)
}

/// `command.dependents`: every flow that uses the command, read page by page until the cursor
/// ends, up to `MAX_STEP_PAGES`.
pub fn command_dependents(
    client: &mut dyn ProtocolClient,
    command: &str,
) -> Result<Vec<Dependent>, ClientError> {
    let mut items = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_STEP_PAGES {
        let params = CommandDependentsParams {
            command: command.to_owned(),
            page: cursor.take().map(|next| Page {
                limit: None,
                cursor: Some(Some(next)),
            }),
        };
        let page: CommandDependentsResult =
            call(client, OperationName::CommandDependents, &params, None)?;
        items.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(items)
}

/// `run.steps`: every step row of a flow's run, read page by page until the cursor ends, up to
/// `MAX_STEP_PAGES`.
pub fn run_steps(
    client: &mut dyn ProtocolClient,
    run_id: &str,
) -> Result<Vec<StepRow>, ClientError> {
    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_STEP_PAGES {
        let params = RunStepsParams {
            run_id: run_id.to_owned(),
            page: cursor.take().map(|next| Page {
                limit: None,
                cursor: Some(Some(next)),
            }),
        };
        let page: RunStepsResult = call(client, OperationName::RunSteps, &params, None)?;
        rows.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(rows)
}

/// `offer.list`: every open offer and every waiting step parked on the person, of the flow run
/// named or of every flow run with none, newest first, read page by page until the cursor ends,
/// up to `MAX_STEP_PAGES`.
pub fn offer_list(
    client: &mut dyn ProtocolClient,
    run_id: Option<&str>,
) -> Result<Vec<PendingPerson>, ClientError> {
    let mut items = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_STEP_PAGES {
        let params = OfferListParams {
            run_id: run_id.map(|run_id| Some(run_id.to_owned())),
            page: cursor.take().map(|next| Page {
                limit: None,
                cursor: Some(Some(next)),
            }),
        };
        let page: OfferListResult = call(client, OperationName::OfferList, &params, None)?;
        items.extend(page.items);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(items)
}

/// How many pages of a flow's step rows `run_steps` reads at most.
pub const MAX_STEP_PAGES: usize = 64;

pub fn run_output(
    client: &mut dyn ProtocolClient,
    params: &RunOutputParams,
) -> Result<RunOutputResult, ClientError> {
    call(client, OperationName::RunOutput, params, None)
}

pub fn run_cancel(
    client: &mut dyn ProtocolClient,
    run_id: &str,
) -> Result<RunCancelResult, ClientError> {
    let params = RunParams {
        run_id: run_id.to_owned(),
    };
    call(client, OperationName::RunCancel, &params, None)
}

pub fn result_get(
    client: &mut dyn ProtocolClient,
    run_id: &str,
) -> Result<ResultGetResult, ClientError> {
    let params = RunParams {
        run_id: run_id.to_owned(),
    };
    call(client, OperationName::ResultGet, &params, None)
}

pub fn artifact_list(
    client: &mut dyn ProtocolClient,
    run_id: &str,
    cursor: Option<String>,
) -> Result<ArtifactListResult, ClientError> {
    let params = ArtifactListParams {
        run_id: run_id.to_owned(),
        page: cursor.map(|cursor| Page {
            limit: None,
            cursor: Some(Some(cursor)),
        }),
    };
    call(client, OperationName::ArtifactList, &params, None)
}

/// `artifact.read` of the artifact's first `length` bytes: the runtime re-checks the file it
/// admitted, so a file swapped for a link, or content retention removed, is refused.
pub fn artifact_read(
    client: &mut dyn ProtocolClient,
    run_id: &str,
    name: &str,
    length: u64,
) -> Result<ArtifactReadResult, ClientError> {
    let params = ArtifactReadParams {
        run_id: run_id.to_owned(),
        name: name.to_owned(),
        offset: None,
        length: Some(length),
    };
    call(client, OperationName::ArtifactRead, &params, None)
}

pub fn history_list(
    client: &mut dyn ProtocolClient,
    params: &HistoryListParams,
) -> Result<HistoryListResult, ClientError> {
    call(client, OperationName::HistoryList, params, None)
}

pub fn problem_list(
    client: &mut dyn ProtocolClient,
    params: &ProblemListParams,
) -> Result<ProblemListResult, ClientError> {
    call(client, OperationName::ProblemList, params, None)
}

pub fn repair_build(
    client: &mut dyn ProtocolClient,
    params: &RepairBuildParams,
    request_id: String,
) -> Result<RepairBuildResult, ClientError> {
    call(client, OperationName::RepairBuild, params, Some(request_id))
}

pub fn schedule_list(
    client: &mut dyn ProtocolClient,
    params: &ScheduleListParams,
) -> Result<ScheduleListResult, ClientError> {
    call(client, OperationName::ScheduleList, params, None)
}

pub fn schedule_show(
    client: &mut dyn ProtocolClient,
    schedule_id: &str,
) -> Result<ScheduleShowResult, ClientError> {
    let params = ScheduleShowParams {
        schedule_id: schedule_id.to_owned(),
    };
    call(client, OperationName::ScheduleShow, &params, None)
}

pub fn root_list(client: &mut dyn ProtocolClient) -> Result<RootListResult, ClientError> {
    call(
        client,
        OperationName::RootList,
        &PageParams::default(),
        None,
    )
}

/// One page of `secret.list`: slot names and grants, never a value.
pub fn secret_list(
    client: &mut dyn ProtocolClient,
    params: &PageParams,
) -> Result<SecretListResult, ClientError> {
    call(client, OperationName::SecretList, params, None)
}

/// One page of `profile.list`: the stored profiles, by name, with how many approved commands use
/// each.
pub fn profile_list(
    client: &mut dyn ProtocolClient,
    params: &PageParams,
) -> Result<ProfileListResult, ClientError> {
    call(client, OperationName::ProfileList, params, None)
}

pub fn profile_show(
    client: &mut dyn ProtocolClient,
    name: &str,
) -> Result<ProfileShowResult, ClientError> {
    let params = ProfileShowParams {
        name: name.to_owned(),
    };
    call(client, OperationName::ProfileShow, &params, None)
}

pub fn example_list(
    client: &mut dyn ProtocolClient,
    command: &str,
    include_content: bool,
) -> Result<ExampleListResult, ClientError> {
    let params = ExampleListParams {
        command: command.to_owned(),
        include_content: Some(include_content),
    };
    call(client, OperationName::ExampleList, &params, None)
}

pub fn verify_request(
    client: &mut dyn ProtocolClient,
    params: &VerifyRequestParams,
    request_id: String,
) -> Result<VerifyRequestResult, ClientError> {
    call(
        client,
        OperationName::VerifyRequest,
        params,
        Some(request_id),
    )
}

pub fn verify_status(
    client: &mut dyn ProtocolClient,
    verification_id: &str,
) -> Result<VerifyStatusResult, ClientError> {
    let params = VerifyStatusParams {
        verification_id: verification_id.to_owned(),
    };
    call(client, OperationName::VerifyStatus, &params, None)
}

/// `events.watch`: subscribes the session to the topics' change events.
pub fn events_watch(
    client: &mut dyn ProtocolClient,
    params: &EventsWatchParams,
) -> Result<EventsWatchResult, ClientError> {
    call(client, OperationName::EventsWatch, params, None)
}

/// `run.watch` with no output: subscribes the session to the run's changes, a flow's run's
/// `run.step` events among them.
pub fn run_watch(
    client: &mut dyn ProtocolClient,
    run_id: &str,
) -> Result<RunWatchResult, ClientError> {
    let params = RunWatchParams {
        run_id: run_id.to_owned(),
        after_seq: None,
        include_output: Some(false),
    };
    call(client, OperationName::RunWatch, &params, None)
}

/// `subscription.cancel`: ends a subscription the session opened.
pub fn subscription_cancel(
    client: &mut dyn ProtocolClient,
    subscription_id: &str,
) -> Result<SubscriptionCancelResult, ClientError> {
    let params = SubscriptionCancelParams {
        subscription_id: subscription_id.to_owned(),
    };
    call(client, OperationName::SubscriptionCancel, &params, None)
}

/// `retention.show`: the global limits in force, and the command's own when one is named.
pub fn retention_show(
    client: &mut dyn ProtocolClient,
    command_id: Option<&str>,
) -> Result<RetentionShowResult, ClientError> {
    let params = RetentionShowParams {
        command: command_id.map(|id| Some(id.to_owned())),
        ..RetentionShowParams::default()
    };
    call(client, OperationName::RetentionShow, &params, None)
}

/// `retention.show` with what the scope keeps now, and, with `preview`, what the retention job
/// would remove at once under those limits. The runtime removes and records nothing for it.
pub fn retention_measure(
    client: &mut dyn ProtocolClient,
    command_id: Option<&str>,
    preview: Option<RetentionChoice>,
) -> Result<RetentionShowResult, ClientError> {
    let params = RetentionShowParams {
        command: command_id.map(|id| Some(id.to_owned())),
        usage: Some(true),
        preview: preview.map(Some),
    };
    call(client, OperationName::RetentionShow, &params, None)
}

pub fn export_status(
    client: &mut dyn ProtocolClient,
    params: &ExportStatusParams,
) -> Result<ExportStatusResult, ClientError> {
    call(client, OperationName::ExportStatus, params, None)
}

pub fn export_raycast(
    client: &mut dyn ProtocolClient,
    params: &ExportRaycastParams,
    request_id: String,
) -> Result<ExportRaycastResult, ClientError> {
    call(
        client,
        OperationName::ExportRaycast,
        params,
        Some(request_id),
    )
}
