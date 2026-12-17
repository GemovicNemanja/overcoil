//! A refused approval in the decision window (`spec/design/core-screens.md`, a refused
//! approval): the runtime's refusal of a version's `decision.admit` or its challenge, said in the
//! core's own words as a box at the top of the page, naming the command or the step it is about,
//! with the one next step that helps, in place of the footer's failure line.
//!
//! The words come from the refusal's code and details alone, which the runtime decides; the
//! page's facts only name what the details point at. A presence refusal isn't one of these: the
//! Touch ID area says it, as for every decision.

use overcoil_protocol::envelope::ProtocolError;
use serde_json::Value as Json;

use super::model::{Model, ReviewModel, title_of};
use super::state::{DecisionPage, RefusalActionView, RefusalBoxView};
use super::{Action, WindowAction, strings};

/// The refusals the Touch ID area says, which never get a box.
pub(crate) fn said_by_presence(refusal: &ProtocolError) -> bool {
    refusal.code == "presence_required"
}

/// The next step a refusal offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The command's file, in the person's editor.
    OpenFile,
    /// The page read again, for a refusal that says the page is out of date.
    ReadAgain,
    /// The page of the command a step runs, when it waits in the window, or else the Commands
    /// window, where that command's approval stands.
    Child,
    /// The Commands window.
    Commands,
    /// Nothing on the page helps.
    Nothing,
}

/// The box for a refusal of the version shown on the page `page`.
pub(crate) fn refusal_box(
    model: &Model,
    page: &DecisionPage,
    review: &ReviewModel,
    refusal: &ProtocolError,
) -> RefusalBoxView {
    let command = review
        .show
        .core
        .id
        .as_deref()
        .and_then(|id| model.command(id))
        .map_or_else(|| strings::THIS_COMMAND.to_owned(), title_of);
    let detail = |name: &str| refusal.details.get(name).and_then(Json::as_str);
    let reason = detail("reason");
    let step = detail("step").map(|step| step_title(model, review, step));
    // A flow's refusal at one of its children's entries names that child.
    let child = child_at(review, refusal.field.as_deref());
    let child_title = child
        .as_deref()
        .map(|id| model.command(id).map_or_else(|| id.to_owned(), title_of));
    let (text, next) = match (refusal.code.as_str(), reason) {
        ("schedule_refused", Some(reason)) => schedule_words(
            reason,
            &command,
            refusal.details.get("entry").and_then(Json::as_u64),
            step.as_deref(),
            detail("step_reason"),
        ),
        ("examples_failing", _) => match &child_title {
            Some(title) => (strings::refused_child_examples(title), Next::Child),
            None => (strings::refused_examples(&command), Next::ReadAgain),
        },
        ("revision_conflict", _) => match &child_title {
            Some(title) => (strings::refused_child_changed_file(title), Next::ReadAgain),
            None => (strings::refused_file_changed(&command), Next::ReadAgain),
        },
        ("command_invalid", _) => (strings::refused_invalid(&command), Next::OpenFile),
        ("not_approved", _) => match &child_title {
            Some(title) => (strings::refused_child_not_approved(title), Next::Child),
            None => (strings::refused_not_approved(&command), Next::ReadAgain),
        },
        ("step_grant_exceeds_child", _) => {
            let title = detail("step")
                .map(|step| step_title(model, review, step))
                .unwrap_or_else(|| command.clone());
            (strings::refused_grant_exceeds(&title), Next::OpenFile)
        }
        ("reacknowledgment_refused", _) => (
            strings::REFUSED_REACKNOWLEDGMENT.to_owned(),
            Next::ReadAgain,
        ),
        ("invalid_params", _) if refusal.field.as_deref() == Some("/params/decision") => (
            strings::refused_schedule_entry(&refusal.message),
            Next::OpenFile,
        ),
        _ => (strings::refused_other(&refusal.message), Next::Nothing),
    };
    let target = match next {
        Next::Child => child.clone().or_else(|| {
            detail("step").and_then(|step| child_of_step(review, step).map(str::to_owned))
        }),
        _ => None,
    };
    RefusalBoxView {
        title: strings::REFUSED_APPROVAL_TITLE.to_owned(),
        text,
        action: action(model, page, next, target.as_deref()),
    }
}

/// The words of a `schedule_refused` reason and the step that helps
/// (`spec/scheduling/errors.json`): the entry by its place in the file, and for a flow's reasons
/// the step its verdict names by its child's title.
fn schedule_words(
    reason: &str,
    command: &str,
    entry: Option<u64>,
    step: Option<&str>,
    step_reason: Option<&str>,
) -> (String, Next) {
    match reason {
        "generation_not_current" => (strings::REFUSED_NOT_CURRENT.to_owned(), Next::ReadAgain),
        "service_only" => (strings::refused_service(command), Next::OpenFile),
        "policy_not_allow_scoped" => (strings::REFUSED_ASKS_EVERY_RUN.to_owned(), Next::OpenFile),
        "scope_does_not_cover" => (strings::refused_inputs(command, entry), Next::OpenFile),
        "revision_stale" => (strings::REFUSED_SCHEDULE_STALE.to_owned(), Next::ReadAgain),
        "state_mismatch" => (strings::REFUSED_SCHEDULE_MOVED.to_owned(), Next::ReadAgain),
        "allow_scoped_in_force" => (strings::REFUSED_ALREADY_ALLOWED.to_owned(), Next::ReadAgain),
        "risk_forbids_allow_scoped" => (strings::refused_risk(command), Next::OpenFile),
        "flow_waits_for_person" => (strings::refused_waits(step), Next::OpenFile),
        "flow_not_unattended" => match (step_reason, step) {
            (Some("waiting_step"), _) => (strings::refused_waits(step), Next::OpenFile),
            (Some("step_grant"), Some(step)) => (strings::refused_step_grant(step), Next::Child),
            (Some("sensitive_parameter"), Some(step)) => {
                (strings::refused_sensitive(step), Next::OpenFile)
            }
            (Some("sub_flow"), Some(step)) => (strings::refused_sub_flow(step), Next::Child),
            (Some("child_changed"), Some(step)) => {
                (strings::refused_step_changed(step), Next::Child)
            }
            _ => (strings::REFUSED_NOT_UNATTENDED.to_owned(), Next::Commands),
        },
        "file_changed" => (strings::refused_file_changed(command), Next::ReadAgain),
        "approval_differs" => (strings::refused_approval_differs(command), Next::ReadAgain),
        _ => (strings::REFUSED_SCHEDULE_OTHER.to_owned(), Next::OpenFile),
    }
}

/// The button for the next step, none when nothing helps.
fn action(
    model: &Model,
    page: &DecisionPage,
    next: Next,
    child: Option<&str>,
) -> Option<RefusalActionView> {
    let (label, action) = match next {
        Next::OpenFile => (strings::OPEN_FILE, Action::OpenDecisionFile),
        Next::ReadAgain => (
            strings::REFUSED_READ_AGAIN,
            Action::ShowDecision { page: page.clone() },
        ),
        Next::Child => {
            let waiting = child
                .map(|id| DecisionPage::Command {
                    command_id: id.to_owned(),
                })
                .filter(|child| super::decision::pages(model).contains(child));
            match waiting {
                Some(child) => (
                    strings::REFUSED_REVIEW,
                    Action::ShowDecision { page: child },
                ),
                None => (
                    strings::REFUSED_SHOW_IN_COMMANDS,
                    Action::from(WindowAction::OpenCommandsWindow),
                ),
            }
        }
        Next::Commands => (
            strings::REFUSED_SHOW_IN_COMMANDS,
            Action::from(WindowAction::OpenCommandsWindow),
        ),
        Next::Nothing => return None,
    };
    Some(RefusalActionView {
        label: label.to_owned(),
        action,
    })
}

/// The command a flow's step runs, as `command.graph` names it.
fn child_of_step<'r>(review: &'r ReviewModel, step: &str) -> Option<&'r str> {
    let flow = review.flow.as_ref()?;
    super::flow_review::graph_of(&flow.graph)?
        .steps
        .iter()
        .find(|entry| entry.step == step)?
        .child
        .as_deref()
}

/// A step by its child's title, or its own name when the graph names no child for it.
fn step_title(model: &Model, review: &ReviewModel, step: &str) -> String {
    child_of_step(review, step)
        .and_then(|id| model.command(id))
        .map_or_else(|| step.to_owned(), title_of)
}

/// The child a refusal's pointer names in the flow's decision: an entry of `approve_children`
/// or of `children`, as the page put the decision together.
fn child_at(review: &ReviewModel, field: Option<&str>) -> Option<String> {
    let rest = field?.strip_prefix("/params/decision/")?;
    let (list, rest) = rest.split_once('/')?;
    let index: usize = rest.split('/').next()?.parse().ok()?;
    let decision = super::flow_approval::flow_decision(review).ok()??;
    match list {
        "approve_children" => decision
            .approve_children
            .get(index)
            .map(|child| child.command_id.clone()),
        "children" => decision
            .children
            .get(index)
            .map(|child| child.command_id.clone()),
        _ => None,
    }
}
