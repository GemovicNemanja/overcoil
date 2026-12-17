//! Approving unchanged commands again after a re-trust (`spec/design/core-screens.md`, approving
//! unchanged commands again; `spec/policy/decisions.md`, re-approving unchanged commands
//! together).
//!
//! The commands offered are the ones the runtime reports a `prior_approval` for, which it
//! reports to the app alone. The page shows everything each approval repeats, and the step sent
//! is built from those same prior approvals: a command is either repeated exactly or left out,
//! and a schedule is reconnected only when it is listed and still checked. Nothing on the page
//! is editable, so the step can't hold anything the person did not see.

use serde_json::{Map, Value as Json};

use overcoil_protocol::decisions::AdmissionDecision;
use overcoil_protocol::ops::{CommandEntry, PriorApproval, RunPolicy};
use overcoil_protocol::presence::PresenceDecision;

use super::labels;
use super::model::{Model, ReapprovalModel, title_of};
use super::presence;
use super::state::{AboutRowView, ApprovalStage, ReapprovalRow, ReapprovalView, StatusPart};
use super::strings;

/// Every command the runtime offers for approval again, in `command.list`'s order, with its prior
/// approval. A command without an ID or digests can't be repeated, so it is not offered.
pub(crate) fn offered(model: &Model) -> Vec<(&CommandEntry, &PriorApproval)> {
    model
        .commands
        .iter()
        .filter(|entry| {
            entry.core.id.is_some()
                && entry.core.executable_digest.is_some()
                && entry.core.schema_digest.is_some()
        })
        .filter_map(|entry| Some((entry, entry.core.prior_approval.as_ref()?)))
        .collect()
}

fn objects<T: serde::Serialize>(items: &[T]) -> Vec<Map<String, Json>> {
    items
        .iter()
        .filter_map(|item| match serde_json::to_value(item) {
            Ok(Json::Object(object)) => Some(object),
            _ => None,
        })
        .collect()
}

/// The decision that repeats one command's prior approval.
fn repeating(entry: &CommandEntry, prior: &PriorApproval) -> Option<AdmissionDecision> {
    Some(AdmissionDecision {
        command_id: entry.core.id.clone()?,
        executable_digest: entry.core.executable_digest.clone()?,
        schema_digest: entry.core.schema_digest.clone()?,
        policy: prior.policy,
        scope: prior.scope.clone(),
        target: prior.target.clone(),
        profiles: objects(&prior.profiles),
        secret_grants: objects(&prior.secret_grants),
        examples_override: false,
        children: None,
        step_grants: None,
        approve_children: Vec::new(),
        reacknowledge: Vec::new(),
    })
}

/// The step the checked commands make, in the order the page lists them.
pub(crate) fn step(model: &Model, reapproval: &ReapprovalModel) -> Vec<AdmissionDecision> {
    offered(model)
        .into_iter()
        .filter(|(entry, _)| {
            entry
                .core
                .id
                .as_ref()
                .is_some_and(|id| !reapproval.unchecked.contains(id))
        })
        .filter_map(|(entry, prior)| repeating(entry, prior))
        .collect()
}

/// An exact scope's input value as the person reads it: the text, the number or the boolean,
/// and for a sensitive input, which the scope keeps only as a commitment, the line saying so.
fn input_text(value: &Json) -> String {
    match value {
        Json::String(text) => text.clone(),
        Json::Number(number) => number.to_string(),
        Json::Bool(flag) => flag.to_string(),
        _ => strings::REAPPROVAL_SENSITIVE_VALUE.to_owned(),
    }
}

/// What an `allow_scoped` approval covers: each exact input, "folder = reports", or any valid
/// inputs.
fn scope_words(prior: &PriorApproval) -> Option<String> {
    let scope = prior.scope.as_ref()?;
    Some(match scope.get("kind").and_then(Json::as_str) {
        Some("exact") => scope
            .get("inputs")
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
            .map(|(name, value)| strings::input_value(name, &input_text(value)))
            .collect::<Vec<_>>()
            .join(strings::SOURCE_SEPARATOR),
        _ => strings::SCOPE_ANY_VALID.to_owned(),
    })
}

fn target_words(prior: &PriorApproval) -> Option<String> {
    let target = prior.target.as_ref()?;
    Some(match target.get("kind").and_then(Json::as_str) {
        Some("label") => {
            strings::reapproval_target_label(target.get("text").and_then(Json::as_str)?)
        }
        _ => {
            let params: Vec<String> = target
                .get("params")
                .and_then(Json::as_array)
                .into_iter()
                .flatten()
                .filter_map(Json::as_str)
                .map(str::to_owned)
                .collect();
            strings::reapproval_target_inputs(&params)
        }
    })
}

/// How the command runs under the approval repeated, as its row says it.
fn runs_words(prior: &PriorApproval) -> &'static str {
    match prior.policy {
        RunPolicy::AllowScoped => match prior
            .scope
            .as_ref()
            .and_then(|scope| scope.get("kind"))
            .and_then(Json::as_str)
        {
            Some("exact") => strings::REAPPROVAL_RUNS_SAVED,
            _ => strings::REAPPROVAL_RUNS_ANY,
        },
        RunPolicy::Confirm => strings::REAPPROVAL_ASKS,
        RunPolicy::ConfirmTarget => strings::REAPPROVAL_ASKS_TARGET,
    }
}

/// What the approval gives the command beside its policy: each secret grant's slot, and each
/// profile.
fn grants_words(prior: &PriorApproval) -> Vec<String> {
    prior
        .secret_grants
        .iter()
        .map(|grant| grant.slot.clone())
        .chain(
            prior
                .profiles
                .iter()
                .map(|profile| strings::reapproval_profile(&profile.name, profile.revision)),
        )
        .collect()
}

fn row(entry: &CommandEntry, prior: &PriorApproval, reapproval: &ReapprovalModel) -> ReapprovalRow {
    let command_id = entry.core.id.clone().unwrap_or_default();
    let title = title_of(entry);
    let checked = !reapproval.unchecked.contains(&command_id);
    ReapprovalRow {
        announcement: format!("{title}, {}", labels::policy_words(prior.policy)),
        title: strings::checked_label(&title, checked),
        detail: [
            entry.core.root.as_str(),
            entry.core.source.path.as_str(),
            runs_words(prior),
        ]
        .join(strings::SOURCE_SEPARATOR),
        checked,
        command_id,
    }
}

/// What each approval repeats, as facts: the command's scope, target or policy, and its grants
/// when it has any; then how to change a policy.
fn approvals(offered: &[(&CommandEntry, &PriorApproval)]) -> Vec<AboutRowView> {
    let fact = |label: String, text: String| AboutRowView {
        label,
        value: vec![StatusPart::Words { text, tone: None }],
    };
    let mut rows = Vec::new();
    for (entry, prior) in offered {
        let grants = grants_words(prior);
        let mut policy = scope_words(prior)
            .or_else(|| target_words(prior))
            .unwrap_or_else(|| strings::REAPPROVAL_CONFIRM.to_owned());
        if grants.is_empty() {
            policy = format!(
                "{policy}{}{}",
                strings::SOURCE_SEPARATOR,
                strings::REAPPROVAL_NO_SECRETS
            );
        }
        rows.push(fact(title_of(entry), policy));
        if !grants.is_empty() {
            rows.push(fact(
                strings::REAPPROVAL_GRANTS.to_owned(),
                grants.join(strings::SOURCE_SEPARATOR),
            ));
        }
    }
    rows.push(fact(
        strings::REAPPROVAL_CHANGE.to_owned(),
        strings::REAPPROVAL_CHANGE_HOW.to_owned(),
    ));
    rows
}

pub(crate) fn derive(model: &Model) -> Option<ReapprovalView> {
    let reapproval = model.reapproval.as_ref()?;
    let offered = offered(model);
    let commands: Vec<ReapprovalRow> = offered
        .iter()
        .map(|(entry, prior)| row(entry, prior, reapproval))
        .collect();
    let checked = commands.iter().filter(|row| row.checked).count();
    // Approving versions again asks for Touch ID only while approving a version does.
    let asks = model.presence.asks(PresenceDecision::ApproveVersion);
    let waiting = matches!(
        reapproval.stage,
        ApprovalStage::Authenticating | ApprovalStage::Sending
    );
    Some(ReapprovalView {
        title: strings::REAPPROVAL_TITLE.to_owned(),
        subtitle: strings::REAPPROVAL_SUBTITLE.to_owned(),
        intro: strings::REAPPROVAL_INTRO.to_owned(),
        commands,
        approvals_label: strings::REAPPROVAL_APPROVALS.to_owned(),
        approvals: approvals(&offered),
        note: strings::REAPPROVAL_NOTE.to_owned(),
        presence_reason: asks.then(|| strings::REAPPROVAL_PRESENCE.to_owned()),
        presence_footnote: asks
            .then(|| presence::footnote(model.presence.allow_password).to_owned()),
        cancel_label: strings::CANCEL.to_owned(),
        approve_label: strings::reapproval_approve(checked),
        can_approve: checked > 0 && !waiting,
        review_label: strings::REAPPROVAL_REVIEW.to_owned(),
        stage: reapproval.stage.clone(),
        presence_area: presence::approval_area(&reapproval.stage, model.presence.allow_password),
    })
}
