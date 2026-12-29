//! The decision window (`spec/design/core-screens.md`, the decision window; `flows.md`): one
//! window titled "Needs you" that pages through everything waiting for the person, each page
//! that blocks another before it and otherwise oldest first. Each page names who asked and
//! when, the title, the facts the runtime reports, and a footer with one sentence of what the
//! decision covers, the button that dismisses it and the decision's own, which carries the
//! Touch ID mark when the decision takes Touch ID (`spec/policy/approval.md`, what takes
//! Touch ID). Closing the window decides nothing.
//!
//! The pages: a new or changed version, whose one tap approves it with its run setting, its
//! schedules, its buttons and the saved secrets it names (`spec/policy/decisions.md`,
//! `decision.admit`); a secret name nothing is saved under, before the review that needs it; a
//! run waiting for its confirmation; a flow's waiting step and an offer; a client asking to
//! connect; a client's request (`spec/policy/decisions.md`, requests); and the recovery from
//! integrity lockdown with the re-approval of unchanged commands after it.

use std::collections::{BTreeMap, BTreeSet};

use overcoil_format::{Button, RunSetting};
use overcoil_protocol::decisions::{
    AnswerWaitDecision, ConfirmRunChoice, DecisionConfirmRunParams, PendingRequest,
    PendingRequester, PendingRun, PendingSetting, RunAnswer, SecretImportDecision,
    SecretImportFailure, SettingDirection, SettingScope, SettingsAnswer, SkipCleanupDecision,
    TakeOfferChoice, WaitAnswer,
};
use overcoil_protocol::ops::{
    ClientKind, ClientRequestKind, CommandShowResult, CommandSourceResult, CommandSummary, EnvKind,
    InputValue, PendingPerson, PendingPersonKind, ProfileUse, ReviewState, RunPolicy, StepLane,
    StepRow, VerificationStatus,
};
use overcoil_protocol::presence::{
    PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceDecision,
};
use overcoil_protocol::scheduling::{Missed, Timing};
use serde_json::{Map, Value as Json};

use super::channel::{
    Admission, ChannelError, Decision, RequestAnswer, RequestDecline, SecretGrant, SecretInput,
    SecretSlot, SettingsDecision,
};
use super::low_risk::Asks;
use super::model::{CommandFile, Model, ProfileLookup, ReviewModel, ValueWait, title_of};
use super::state::{
    AgentRunsSwitchView, AlreadyRunningView, AppWindow, ApprovalStage, ChangedChildView,
    ChangedPageView, CodeLine, ConnectIcon, ConnectPageView, DecisionBody, DecisionButton,
    DecisionPage, DecisionPageView, DecisionStepLineView, DecisionWindowView, DeclineNoteView,
    Effect, FactIcon, FactRowView, FactValueView, FailureCause, FlowDecisionStepLineView,
    FlowEdgeLineView, FlowInnerCommandView, LineMark, OfferPageView, PairingCodeView,
    PresenceResult, RequestPageView, ReviewPageView, RowTone, RunBlockView, RunPageView,
    SecretPageView, SecretsPageView, SecretsRowView, SettingRowView, SettingsPageView, StatusPart,
    StepLineMark, StepPageView, TimeStyle, WaitingIcon, WaitingPageView,
};
use super::status::{time, words};
use super::{Action, ActionError, AppCore, ApprovalChannel, ProtocolClient, labels, strings};
use crate::client::{ClientError, ops};
use overcoil_protocol::ops::CommandEntry;

/// The enrollment name of the app principal, the person.
const APP_NAME: &str = "app";

// What waits.

/// Whether a command's version waits for its one tap: its current file is present and valid,
/// it needs approval, and the person hasn't approved, declined or archived this version.
pub(crate) fn command_waits(entry: &CommandEntry) -> bool {
    entry.core.id.is_some()
        && entry.core.catalogue_state == overcoil_protocol::ops::CatalogueState::Valid
        && entry.core.needs_approval == Some(true)
        && matches!(
            entry.core.review_state,
            Some(ReviewState::Proposed | ReviewState::NeedsReview)
        )
}

/// Whether a waiting command is a flow back to review only because a command it runs changed
/// (`spec/policy/flows.md`, child revisions): its approval in force still names its own file.
pub(crate) fn only_a_step_changed(entry: &CommandEntry) -> bool {
    entry.core.review_state == Some(ReviewState::NeedsReview)
        && entry.core.approval.as_ref().is_some_and(|approval| {
            approval.flow.is_some()
                && entry.core.executable_digest.as_ref() == Some(&approval.executable_digest)
                && entry.core.full_file_revision.as_ref() == Some(&approval.full_file_revision)
        })
}

/// The secret names a waiting command's file uses that nothing is saved under, in the order of
/// the variables they fill, each once; none until both the file and the saved names are read.
pub(crate) fn missing_secrets<'m>(model: &'m Model, command_id: &str) -> Vec<&'m str> {
    let (Some(file), Some(slots)) = (
        model.decision.files.get(command_id),
        model.decision.slots.as_ref(),
    ) else {
        return Vec::new();
    };
    let mut seen = BTreeSet::new();
    file.secrets
        .iter()
        .filter(|name| !slots.contains(name.as_str()) && seen.insert(name.as_str()))
        .map(String::as_str)
        .collect()
}

/// The instant a page waits from, in milliseconds, for the window's order.
fn since(at: &str) -> i64 {
    overcoil_protocol::time::parse_time(at).unwrap_or(0)
}

/// Every page waiting, each page that blocks another before it and otherwise oldest first
/// (`spec/design/core-screens.md`, the order of what waits). In lockdown nothing but the
/// recovery can be decided, so it is the only page. A secret a waiting command names with
/// nothing saved under it is one page, until the person says Not now to it, asked for before
/// the version's tap (`spec/policy/approval.md`, saved secrets), so it blocks every waiting
/// command that names it; and a command a waiting flow names as a step or service blocks that
/// flow, which can't be approved until it is (`spec/policy/flows.md`, children approved with
/// the flow).
pub(crate) fn pages(model: &Model) -> Vec<DecisionPage> {
    if super::status::stopped(model) {
        return if model
            .runtime
            .as_ref()
            .is_some_and(|runtime| runtime.lockdown.is_some())
        {
            vec![DecisionPage::Recovery]
        } else {
            Vec::new()
        };
    }
    // Each page with its instant and its rank among pages of one instant: a secret before the
    // command that needs it.
    let mut timed: Vec<(i64, u8, DecisionPage)> = Vec::new();
    if !super::reapproval::offered(model).is_empty() {
        timed.push((i64::MIN, 0, DecisionPage::Reapproval));
    }
    let mut secrets_placed = BTreeSet::new();
    for entry in model.commands.iter().filter(|entry| command_waits(entry)) {
        let Some(id) = entry.core.id.clone() else {
            continue;
        };
        let at = entry
            .core
            .current_revision
            .as_ref()
            .map_or(0, |revision| since(&revision.observed_at));
        for name in missing_secrets(model, &id) {
            if !model.decision.not_now.contains(name) && secrets_placed.insert(name.to_owned()) {
                timed.push((
                    at,
                    0,
                    DecisionPage::Secret {
                        name: name.to_owned(),
                    },
                ));
            }
        }
        timed.push((at, 1, DecisionPage::Command { command_id: id }));
    }
    // A run whose confirmation ended stays while it is the page shown, to say why.
    if let Some((run, _)) = &model.decision.ended
        && !model
            .pending
            .iter()
            .any(|pending| pending.run_id == run.run_id)
    {
        timed.push((
            since(&run.requested_at),
            1,
            DecisionPage::Run {
                run_id: run.run_id.clone(),
            },
        ));
    }
    for run in &model.pending {
        timed.push((
            since(&run.requested_at),
            1,
            DecisionPage::Run {
                run_id: run.run_id.clone(),
            },
        ));
    }
    for listed in &model.person.listed {
        let page = match (listed.kind, &listed.offer_id) {
            (PendingPersonKind::Offer, Some(offer_id)) => DecisionPage::Offer {
                offer_id: offer_id.clone(),
            },
            (PendingPersonKind::Offer, None) => continue,
            _ => DecisionPage::Step {
                run_id: listed.run_id.clone(),
                step: listed.step.clone(),
                items: listed.items.clone(),
            },
        };
        timed.push((since(&listed.made_at), 1, page));
    }
    // An agent host's enrollment a host card's Connect began is the app's own: the press and its
    // Touch ID are the whole flow, so it is no client's request and has no page. Raycast's and
    // Stream Deck's that setup or the Connections window began are approved on their page.
    for enrollment in super::clients::requests(model) {
        timed.push((
            since(&enrollment.begun_at),
            1,
            DecisionPage::Connect {
                enrollment_id: enrollment.enrollment_id.clone(),
            },
        ));
    }
    // An import that left entries unsaved stays while it is the page shown, to say which.
    if let Some((saved, _)) = &model.decision.saved_import
        && request(model, &saved.request_id).is_none()
    {
        timed.push((
            since(&saved.created_at),
            1,
            DecisionPage::Request {
                request_id: saved.request_id.clone(),
            },
        ));
    }
    for request in &model.decision.requests {
        timed.push((
            since(&request.created_at),
            1,
            DecisionPage::Request {
                request_id: request.request_id.clone(),
            },
        ));
    }
    for page in &model.decision.settings {
        timed.push((
            since(&page.read_at),
            1,
            DecisionPage::Settings {
                page_id: page.page_id.clone(),
            },
        ));
    }
    if let Some(failure) = super::updates::failure(model) {
        timed.push((since(&failure.at), 1, DecisionPage::Update));
    }
    if !super::settings_problems::problems(model).is_empty() {
        let at = super::settings_problems::read_at(model).map_or(0, since);
        timed.push((at, 1, DecisionPage::SettingsProblems));
    }
    // A stable sort keeps the runtime's own order among pages of one instant.
    timed.sort_by_key(|(at, rank, _)| (*at, *rank));
    blockers_first(
        timed.into_iter().map(|(_, _, page)| page).collect(),
        |page| blockers(model, page),
    )
}

/// The pages that must be decided before `page` can be: for a command, each secret name its
/// file uses with nothing saved, and for a flow, each command its file names as a step or
/// service, and each its sub-flows run. Whether such a page waits is the order's to find.
fn blockers(model: &Model, page: &DecisionPage) -> Vec<DecisionPage> {
    let DecisionPage::Command { command_id } = page else {
        return Vec::new();
    };
    let secrets = missing_secrets(model, command_id)
        .into_iter()
        .map(|name| DecisionPage::Secret {
            name: name.to_owned(),
        });
    let children = model
        .decision
        .files
        .get(command_id)
        .into_iter()
        .flat_map(|file| file.children.iter())
        .map(|child| DecisionPage::Command {
            command_id: child.clone(),
        });
    secrets.chain(children).collect()
}

/// `pages`, oldest first, with every page that blocks another brought up to just before the
/// first page it blocks, its own blockers before it in turn, so a page never comes before one
/// that blocks it and pages that block nothing keep their order. Each page's blockers are taken
/// in the order the pages hold them; one that waits nowhere is no page and is passed over. A
/// cycle, which only a flow with a composition error could make and which no decision could
/// clear, is cut at the page reached again, so the order stays whole and the same each time.
fn blockers_first(
    pages: Vec<DecisionPage>,
    blockers: impl Fn(&DecisionPage) -> Vec<DecisionPage>,
) -> Vec<DecisionPage> {
    let blocked_by: Vec<Vec<usize>> = pages
        .iter()
        .map(|page| {
            let mut before: Vec<usize> = blockers(page)
                .iter()
                .filter_map(|blocker| pages.iter().position(|page| page == blocker))
                .collect();
            before.sort_unstable();
            before.dedup();
            before
        })
        .collect();
    // Each page is placed once its blockers are, walking them depth first from the oldest page,
    // with an explicit stack so a long chain needs no deep recursion.
    let mut placed = vec![false; pages.len()];
    let mut entered = vec![false; pages.len()];
    let mut order = Vec::with_capacity(pages.len());
    for start in 0..pages.len() {
        let mut stack = vec![(start, 0_usize)];
        while let Some((index, next)) = stack.pop() {
            if placed[index] {
                continue;
            }
            entered[index] = true;
            let pending = blocked_by[index]
                .iter()
                .enumerate()
                .skip(next)
                .find(|(_, blocker)| !placed[**blocker] && !entered[**blocker]);
            match pending {
                Some((at, blocker)) => {
                    stack.push((index, at + 1));
                    stack.push((*blocker, 0));
                }
                None => {
                    placed[index] = true;
                    order.push(index);
                }
            }
        }
    }
    let mut pages: Vec<Option<DecisionPage>> = pages.into_iter().map(Some).collect();
    order
        .into_iter()
        .filter_map(|index| pages.get_mut(index).and_then(Option::take))
        .collect()
}

// The window.

/// The window, while it is open at a page it can show. It is never empty: once nothing waits it
/// closes (`AppCore::close_emptied_decisions`), and a page whose facts aren't read yet shows
/// nothing new, so the shell keeps what the window last showed.
pub(crate) fn derive(model: &Model) -> Option<DecisionWindowView> {
    let decision = &model.decision;
    if !decision.open {
        return None;
    }
    // A flow's clean-up is no page of Needs you: the window shows it alone, titled "Stopping",
    // with no pager.
    if let Some(at @ DecisionPage::Cleanup { .. }) = &decision.at {
        let page = page_view(model, at, None)?;
        return Some(DecisionWindowView {
            title: strings::STOPPING.to_owned(),
            previous_label: strings::DECISION_PREVIOUS.to_owned(),
            previous: None,
            next_label: strings::DECISION_NEXT.to_owned(),
            next: None,
            position: None,
            page,
            close: Action::CloseDecisions,
        });
    }
    let pages = pages(model);
    let index = decision
        .at
        .as_ref()
        .and_then(|at| pages.iter().position(|page| page == at));
    let neighbor = |offset: isize| {
        let index = index?.checked_add_signed(offset)?;
        pages
            .get(index)
            .map(|page| Action::ShowDecision { page: page.clone() })
    };
    // The pager shows only while more than one page waits.
    let position = index
        .filter(|_| pages.len() > 1)
        .map(|index| strings::decision_position(index + 1, pages.len()));
    let page = page_view(model, pages.get(index?)?, position.as_deref())?;
    Some(DecisionWindowView {
        title: strings::NEEDS_YOU.to_owned(),
        previous_label: strings::DECISION_PREVIOUS.to_owned(),
        previous: neighbor(-1),
        next_label: strings::DECISION_NEXT.to_owned(),
        next: neighbor(1),
        position,
        page,
        close: Action::CloseDecisions,
    })
}

/// The most rows the menu's Needs you gives one flow's offers, besides the row for the rest.
const OFFER_ROWS_MOST: usize = 3;

/// The menu's Needs you: what waits, in rows and in number.
pub(crate) struct WaitingRows {
    /// In the window's order: one row per page waiting, each with its title and its words, opening
    /// the window at its page, except a flow's offers past its first three.
    pub(crate) rows: Vec<WaitingPageView>,
    /// How many pages wait, each offer among them.
    pub(crate) count: usize,
}

/// The menu's Needs you (`spec/design/core-screens.md`, the menu). A flow's offers past its first
/// [`OFFER_ROWS_MOST`] are one row in the place of the next one, whose page it opens; a single
/// one left over keeps its own row.
pub(crate) fn waiting_rows(model: &Model) -> WaitingRows {
    let mut rows: Vec<WaitingPageView> = pages(model)
        .into_iter()
        .filter_map(|page| {
            let (title, words) = row_words(model, &page)?;
            Some(WaitingPageView {
                open: Action::OpenDecisions {
                    page: Some(page.clone()),
                },
                icon: waiting_icon(model, &page),
                page,
                title,
                words,
            })
        })
        .collect();
    let count = rows.len();
    let mut offered: BTreeMap<&str, usize> = BTreeMap::new();
    for flow in rows
        .iter()
        .filter_map(|row| offering_flow(model, &row.page))
    {
        *offered.entry(&flow.id).or_default() += 1;
    }
    let mut listed: BTreeMap<&str, usize> = BTreeMap::new();
    rows.retain_mut(|row| {
        let Some(flow) = offering_flow(model, &row.page) else {
            return true;
        };
        let place = listed.entry(&flow.id).or_default();
        *place += 1;
        let left = offered
            .get(flow.id.as_str())
            .map_or(0, |all| all.saturating_sub(OFFER_ROWS_MOST));
        if *place <= OFFER_ROWS_MOST || left <= 1 {
            return true;
        }
        row.title = strings::offers_left(left);
        row.words = strings::offers_left_asked(&model.summary_title(flow));
        *place == OFFER_ROWS_MOST + 1
    });
    WaitingRows { rows, count }
}

/// The flow that made the offer `page` shows; none for any other page.
fn offering_flow<'m>(model: &'m Model, page: &DecisionPage) -> Option<&'m CommandSummary> {
    match page {
        DecisionPage::Offer { offer_id } => {
            listed_offer(model, offer_id).map(|listed| &listed.flow)
        }
        _ => None,
    }
}

/// What a page asks for, which its Needs you row's tile shows.
fn waiting_icon(model: &Model, page: &DecisionPage) -> WaitingIcon {
    match page {
        DecisionPage::Recovery
        | DecisionPage::Reapproval
        | DecisionPage::Request { .. }
        | DecisionPage::Settings { .. } => WaitingIcon::Request,
        DecisionPage::Update => WaitingIcon::Warning,
        DecisionPage::SettingsProblems => WaitingIcon::Settings,
        DecisionPage::Command { command_id } => {
            let changed = model
                .command(command_id)
                .is_some_and(|entry| entry.core.review_state == Some(ReviewState::NeedsReview));
            if changed {
                WaitingIcon::Changed
            } else {
                WaitingIcon::New
            }
        }
        DecisionPage::Secret { .. } => WaitingIcon::Secret,
        DecisionPage::Run { .. } | DecisionPage::Step { .. } | DecisionPage::Cleanup { .. } => {
            WaitingIcon::Run
        }
        DecisionPage::Offer { .. } => WaitingIcon::Offer,
        DecisionPage::Connect { .. } => WaitingIcon::Connect,
    }
}

/// A Needs you row's title and words (`spec/design/core-screens.md`, command states).
fn row_words(model: &Model, page: &DecisionPage) -> Option<(String, String)> {
    Some(match page {
        DecisionPage::Recovery => (
            strings::RECOVERY_PAGE_TITLE.to_owned(),
            strings::LOCKDOWN_RUNS_OFF.to_owned(),
        ),
        DecisionPage::Reapproval => (strings::REAPPROVAL_PAGE_TITLE.to_owned(), String::new()),
        DecisionPage::Command { command_id } => {
            let entry = model.command(command_id)?;
            if only_a_step_changed(entry) {
                return Some((title_of(entry), strings::ITEM_STEP_CHANGED.to_owned()));
            }
            let changed = entry.core.review_state == Some(ReviewState::NeedsReview);
            let writer = model.writer(entry);
            (title_of(entry), state_words(writer, changed))
        }
        DecisionPage::Secret { name } => {
            let first = first_needing(model, name)?;
            (title_of(first), strings::item_needs_secret(name))
        }
        DecisionPage::Run { run_id } => {
            let run = model.pending.iter().find(|run| &run.run_id == run_id)?;
            (
                model.summary_title(&run.command),
                strings::WAITING_FOR_TOUCH_ID.to_owned(),
            )
        }
        DecisionPage::Step {
            run_id,
            step,
            items,
        } => {
            let listed = listed_step(model, run_id, step, items)?;
            (
                model.summary_title(&listed.child),
                strings::STEP_WAITING.to_owned(),
            )
        }
        DecisionPage::Offer { offer_id } => {
            let listed = listed_offer(model, offer_id)?;
            let child = model.summary_title(&listed.child);
            let flow = model.summary_title(&listed.flow);
            // An offer made for a fan-out's item is named by the item, whose text a step wrote.
            match &listed.item_label {
                Some(label) => (
                    crate::document::output::escaped_text(label),
                    strings::item_offer_asked(&child, &flow),
                ),
                None => (child, strings::offer_asked(&flow)),
            }
        }
        DecisionPage::Connect { enrollment_id } => {
            let request = enrollment(model, enrollment_id)?;
            let name = labels::client_label(&request.name);
            (strings::connect_title(&name), strings::connect_asked(&name))
        }
        DecisionPage::Request { request_id } => {
            let request = request(model, request_id)?;
            (
                request_title(model, request),
                strings::request_asked(&labels::asker_label(&request.requester.name)),
            )
        }
        DecisionPage::Settings { page_id } => {
            let page = settings_page(model, page_id)?;
            (
                strings::settings_title(page.changes.len()),
                strings::SETTINGS_ASKED.to_owned(),
            )
        }
        DecisionPage::Update => {
            let failure = super::updates::failure_view(model)?;
            (failure.title, failure.detail)
        }
        DecisionPage::SettingsProblems => super::settings_problems::row_words(model)?,
        // A flow's clean-up waits for nothing, so Needs you has no row for it.
        DecisionPage::Cleanup { .. } => return None,
    })
}

/// A command's words in Needs you: "Changed by Codex", "Proposed by Codex", or the folder's.
fn state_words(writer: Option<&str>, changed: bool) -> String {
    match (changed, writer) {
        (true, Some(writer)) => strings::item_changed_by(writer),
        (true, None) => strings::ITEM_CHANGED_IN_FOLDER.to_owned(),
        (false, Some(writer)) => strings::item_proposed_by(writer),
        (false, None) => strings::ITEM_ADDED_TO_FOLDER.to_owned(),
    }
}

/// The first waiting command whose file names the secret.
fn first_needing<'m>(model: &'m Model, name: &str) -> Option<&'m CommandEntry> {
    model.commands.iter().find(|entry| {
        command_waits(entry)
            && entry.core.id.as_deref().is_some_and(|id| {
                model
                    .decision
                    .files
                    .get(id)
                    .is_some_and(|file| file.secrets.iter().any(|secret| secret == name))
            })
    })
}

fn listed_step<'m>(
    model: &'m Model,
    run_id: &str,
    step: &str,
    items: &[u16],
) -> Option<&'m PendingPerson> {
    model.person.listed.iter().find(|listed| {
        listed.kind != PendingPersonKind::Offer
            && listed.run_id == run_id
            && listed.step == step
            && listed.items == items
    })
}

/// Whether the offer holds a sensitive input, which the person types again before it is taken.
fn offer_sensitive(model: &Model, offer_id: &str) -> bool {
    listed_offer(model, offer_id).is_some_and(|listed| {
        listed
            .inputs
            .iter()
            .flatten()
            .any(|(_, value)| value.string_form().is_none())
    })
}

/// A waiting step's answer as `decision.answer_wait` names it, its instance read from its items
/// path.
fn step_answer(run_id: &str, step: &str, items: &[u16], answer: WaitAnswer) -> AnswerWaitDecision {
    let (scope_item, item) = super::person::wait_items(items);
    AnswerWaitDecision {
        run_id: run_id.to_owned(),
        step: step.to_owned(),
        item,
        scope_item,
        answer,
    }
}

fn listed_offer<'m>(model: &'m Model, offer_id: &str) -> Option<&'m PendingPerson> {
    model
        .person
        .listed
        .iter()
        .find(|listed| listed.offer_id.as_deref() == Some(offer_id))
}

fn enrollment<'m>(
    model: &'m Model,
    enrollment_id: &str,
) -> Option<&'m overcoil_protocol::decisions::PendingEnrollment> {
    model
        .enrollment_requests
        .iter()
        .flatten()
        .find(|request| request.enrollment_id == enrollment_id)
}

/// Whether the decision window has a page that says what a request decides. A grant request has
/// one for `runs.observe_scheduled` and for the command line's `runs.observe_all`, each saying
/// what that grant reads and doesn't; any other capability waits, unanswered, rather than be
/// shown on a page that says less than it allows.
pub(crate) fn has_page(request: &PendingRequest) -> bool {
    request.kind != ClientRequestKind::GrantCapability
        || matches!(
            text_of(&request.decision, "capability"),
            Some("runs.observe_scheduled" | "runs.observe_all")
        )
}

/// Whether a request asks for access to every run, the command line's `runs.observe_all`.
fn every_run(request: &PendingRequest) -> bool {
    text_of(&request.decision, "capability") == Some("runs.observe_all")
}

fn request<'m>(model: &'m Model, request_id: &str) -> Option<&'m PendingRequest> {
    model
        .decision
        .requests
        .iter()
        .find(|request| request.request_id == request_id)
}

// A page.

/// A button that decides, with the Touch ID mark when `touch_id`, off while the decision is on
/// its way or the dialog is up.
fn button(label: &str, action: Action, touch_id: bool, stage: &ApprovalStage) -> DecisionButton {
    DecisionButton {
        label: label.to_owned(),
        action,
        touch_id,
        touch_id_label: touch_id.then(|| strings::ASKS_FOR_TOUCH_ID.to_owned()),
        enabled: !matches!(
            stage,
            ApprovalStage::Authenticating | ApprovalStage::Sending
        ),
    }
}

/// The parts every page shares around its body.
pub(super) struct Parts {
    pub(super) asked: Vec<StatusPart>,
    pub(super) title: String,
    pub(super) body: DecisionBody,
    pub(super) footer: String,
    pub(super) dismiss: &'static str,
    pub(super) decide: Option<(String, bool)>,
    pub(super) refusal: Option<String>,
    /// Whether Decline asks for the note it sends.
    pub(super) noted: bool,
}

/// "Claude Code proposed a new command · 2 min ago".
fn asked(text: String, at: Option<&str>) -> Vec<StatusPart> {
    let mut parts = vec![words(text)];
    if let Some(at) = at {
        parts.push(words(strings::SOURCE_SEPARATOR));
        parts.push(time(at, TimeStyle::Relative));
    }
    parts
}

fn page_view(
    model: &Model,
    page: &DecisionPage,
    position: Option<&str>,
) -> Option<DecisionPageView> {
    let parts = match page {
        DecisionPage::Recovery => recovery_parts(model)?,
        DecisionPage::Reapproval => reapproval_parts(model)?,
        DecisionPage::Command { command_id } => command_parts(model, command_id)?,
        DecisionPage::Secret { name } => secret_parts(model, name)?,
        DecisionPage::Run { run_id } => run_parts(model, run_id)?,
        DecisionPage::Step {
            run_id,
            step,
            items,
        } => step_parts(model, run_id, step, items)?,
        DecisionPage::Offer { offer_id } => offer_parts(model, offer_id)?,
        DecisionPage::Connect { enrollment_id } => connect_parts(model, enrollment_id)?,
        DecisionPage::Request { request_id } => request_parts(model, request_id)?,
        DecisionPage::Settings { page_id } => settings_parts(model, page_id)?,
        DecisionPage::Cleanup { run_id } => super::cleanup::parts(model, run_id)?,
        DecisionPage::Update => update_parts(model)?,
        DecisionPage::SettingsProblems => settings_problems_parts(model)?,
    };
    // An offer whose command is already running is put off or run beside it, each by an action of
    // its own, so a press answers the footer the person read even when the run ended meanwhile.
    let behind =
        matches!(&parts.body, DecisionBody::Offer { offer } if offer.already_running.is_some());
    let (dismiss, decide) = if behind {
        (Action::CloseDecisions, Action::RunOfferBoth)
    } else {
        (Action::DismissDecision, Action::Decide)
    };
    let decision = &model.decision;
    let stage = decision.stage.clone();
    let note = decision
        .note
        .as_ref()
        .filter(|_| parts.noted)
        .map(|text| DeclineNoteView {
            prompt: strings::DECLINE_NOTE_PROMPT.to_owned(),
            text: text.clone(),
            send_label: strings::DECLINE.to_owned(),
            send: Action::SendDecline,
            back_label: strings::BACK.to_owned(),
            back: Action::CancelDecline,
        });
    Some(DecisionPageView {
        key: page.clone(),
        announcement: strings::decision_announcement(position, &parts.title),
        asked: parts.asked,
        title: parts.title,
        body: parts.body,
        footer: parts.footer,
        dismiss: button(parts.dismiss, dismiss, false, &stage),
        decide: parts
            .decide
            .map(|(label, touch_id)| button(&label, decide, touch_id, &stage)),
        refusal: parts.refusal,
        refused: refused_box(model, page),
        waiting: (stage == ApprovalStage::Authenticating)
            .then(|| strings::WAITING_FOR_TOUCH_ID.to_owned()),
        stage,
        note,
    })
}

/// The box for the runtime's refusal of the approval the command page shown pressed.
fn refused_box(model: &Model, page: &DecisionPage) -> Option<super::state::RefusalBoxView> {
    let DecisionPage::Command { .. } = page else {
        return None;
    };
    let refused = model.decision.refused.as_deref()?;
    let review = model.decision.review.as_deref()?;
    Some(super::refusals::refusal_box(model, page, review, refused))
}

fn recovery_parts(model: &Model) -> Option<Parts> {
    let recovery = super::recovery::derive(model)?;
    Some(Parts {
        asked: Vec::new(),
        title: strings::RECOVERY_PAGE_TITLE.to_owned(),
        footer: String::new(),
        body: DecisionBody::Recovery { recovery },
        dismiss: strings::NOT_NOW,
        decide: None,
        refusal: None,
        noted: false,
    })
}

fn reapproval_parts(model: &Model) -> Option<Parts> {
    let reapproval = super::reapproval::derive(model)?;
    Some(Parts {
        asked: Vec::new(),
        title: strings::REAPPROVAL_PAGE_TITLE.to_owned(),
        footer: String::new(),
        body: DecisionBody::Reapproval { reapproval },
        dismiss: strings::NOT_NOW,
        decide: None,
        refusal: None,
        noted: false,
    })
}

// A new or changed version.

/// What a waiting command's served file says: the document, when it parses.
fn document(review: &ReviewModel) -> Option<overcoil_format::Document> {
    let source = review.source.as_ref()?;
    overcoil_format::parse_document(source.content.as_bytes()).document
}

/// The schedule entries a document's frontmatter holds, in written order.
fn schedule_entries(
    document: &overcoil_format::Document,
) -> Vec<overcoil_format::schedule::ScheduleEntry> {
    let entries = match document {
        overcoil_format::Document::V1(command) => command.frontmatter.schedule.clone(),
        overcoil_format::Document::V2(command) => command.frontmatter.schedule.clone(),
    };
    entries.unwrap_or_default()
}

/// The secret names a file's `env` references, in the order of the variables they fill, with
/// the variable each fills.
fn secret_references(show: &CommandShowResult) -> Vec<(String, String)> {
    show.authored
        .iter()
        .flat_map(|authored| authored.env.iter())
        .filter(|variable| variable.kind == EnvKind::Secret)
        .filter_map(|variable| Some((variable.slot.clone()?, variable.name.clone())))
        .collect()
}

/// The run setting in force of a waiting command's file, from its served source; for a file
/// the app can't parse, the strictest one.
fn run_setting(review: &ReviewModel) -> RunSetting {
    document(review).map_or(RunSetting::TouchId, |document| document.run_setting())
}

/// A document's `risk`, as its author wrote it.
fn risk(document: &overcoil_format::Document) -> overcoil_format::Risk {
    match document {
        overcoil_format::Document::V1(command) => command.frontmatter.risk,
        overcoil_format::Document::V2(command) => command.frontmatter.risk,
    }
}

/// Whether a waiting version runs `automatic` though its file marks it high risk
/// (`spec/design/core-screens.md`, review): its page then has the Risk row and the notice, which
/// every other version has neither of.
fn automatic_high_risk(document: &overcoil_format::Document) -> bool {
    document.run_setting() == RunSetting::Automatic && labels::high_risk(risk(document))
}

/// The notice such a version's page shows under its summary, naming its schedules when its file
/// holds any.
fn automatic_risk_notice(review: &ReviewModel) -> Option<String> {
    let document = document(review).filter(automatic_high_risk)?;
    Some(strings::automatic_risk_notice(!schedule_entries(&document).is_empty()).to_owned())
}

/// The policy and scope `spec/policy/policies.json`'s `run_settings` records for a run
/// setting, which `decision.admit` must carry.
fn recorded(setting: RunSetting) -> Result<(RunPolicy, bool), ActionError> {
    super::policy::run_setting_policy(setting).map_err(ActionError::Registry)
}

pub(crate) fn fact(text: impl Into<String>) -> FactValueView {
    FactValueView {
        text: text.into(),
        note: None,
        next_line: Vec::new(),
        note_tone: None,
        marked: false,
        chip: false,
        code: false,
        tone: None,
        action: None,
    }
}

pub(crate) fn code(text: impl Into<String>) -> FactValueView {
    FactValueView {
        code: true,
        ..fact(text)
    }
}

pub(crate) fn row(label: &str, values: Vec<FactValueView>) -> FactRowView {
    FactRowView {
        label: label.to_owned(),
        values,
        icon: None,
    }
}

/// A fact row led by the glyph of what it is about.
fn marked(icon: FactIcon, label: &str, values: Vec<FactValueView>) -> FactRowView {
    FactRowView {
        icon: Some(icon),
        ..row(label, values)
    }
}

/// A schedule entry as its timing, its missed-run policy, and the next due instant of the
/// schedule the runtime lists with that timing, when it lists one.
fn schedule_value(
    model: &Model,
    command_id: &str,
    timing: &Timing,
    missed: &Missed,
) -> FactValueView {
    let missed = match missed {
        Missed::Skip => strings::MISSED_SKIP,
        Missed::RunLatest { .. } => strings::MISSED_RUN_ONCE,
    };
    let mut value = fact(super::schedules::timing_words(timing));
    value.note = Some(missed.to_owned());
    let next = model
        .schedules_of(command_id)
        .into_iter()
        .filter(|core| {
            model
                .schedule_details
                .get(&core.schedule_id)
                .is_some_and(|detail| &detail.schedule.timing == timing)
        })
        .find_map(|core| core.next_due_at.clone().or(core.due_if_enabled_at.clone()));
    if let Some(next) = next {
        value.next_line = vec![
            words(strings::SCHEDULE_NEXT),
            time(&next, TimeStyle::DayAndClock),
        ];
    }
    value
}

/// The facts of a review page, in the design's order (`spec/design/core-screens.md`, Review).
fn facts(model: &Model, review: &ReviewModel) -> Vec<FactRowView> {
    let show = &review.show;
    let command_id = show.core.id.clone().unwrap_or_default();
    let document = document(review);
    let mut rows = Vec::new();
    // The author's statement, never the engine's verdict, first when nothing asks before a run.
    if document.as_ref().is_some_and(automatic_high_risk) {
        rows.push(row(
            strings::FACT_RISK,
            vec![fact(strings::RISK_HIGH_REVIEW)],
        ));
    }
    let setting = run_setting(review);
    rows.push(marked(
        FactIcon::Runs,
        strings::FACT_RUNS,
        vec![FactValueView {
            chip: true,
            ..fact(labels::run_setting_review_words(setting))
        }],
    ));
    let mut folder = Vec::new();
    if let Some(cwd) = show
        .authored
        .as_ref()
        .and_then(|authored| authored.cwd.as_ref())
    {
        folder.push(code(folder_text(model, cwd)));
    }
    for param in show
        .authored
        .iter()
        .flat_map(|authored| authored.params.iter())
    {
        if let overcoil_format::v2::Parameter::Path {
            name,
            within: Some(within),
            ..
        } = param
        {
            for root in within {
                folder.push(code(strings::folder_within(
                    name,
                    &folder_text(model, root),
                )));
            }
        }
    }
    if !folder.is_empty() {
        rows.push(marked(FactIcon::Folder, strings::FACT_FOLDER, folder));
    }
    let schedules: Vec<FactValueView> = document
        .as_ref()
        .map(schedule_entries)
        .unwrap_or_default()
        .iter()
        .map(|entry| schedule_value(model, &command_id, &entry.timing, &entry.missed_in_force()))
        .collect();
    rows.push(marked(
        FactIcon::Schedule,
        strings::FACT_SCHEDULE,
        if schedules.is_empty() {
            vec![fact(strings::SCHEDULE_NONE)]
        } else {
            schedules
        },
    ));
    let buttons = document
        .as_ref()
        .map(overcoil_format::Document::buttons)
        .unwrap_or_default();
    if !buttons.is_empty() {
        rows.push(marked(
            FactIcon::Buttons,
            strings::FACT_BUTTONS,
            buttons
                .iter()
                .map(|button| fact(button_words(*button)))
                .collect(),
        ));
    }
    let secrets = secret_references(show);
    if !secrets.is_empty() {
        let mut seen = BTreeSet::new();
        rows.push(marked(
            FactIcon::Secret,
            strings::FACT_USES_SECRET,
            secrets
                .iter()
                .filter(|(slot, _)| seen.insert(slot.clone()))
                .map(|(slot, _)| {
                    let saved = model
                        .decision
                        .slots
                        .as_ref()
                        .is_some_and(|slots| slots.contains(slot));
                    FactValueView {
                        note: Some(
                            if saved {
                                strings::SECRET_SAVED
                            } else {
                                strings::SECRET_NOT_SAVED
                            }
                            .to_owned(),
                        ),
                        note_tone: Some(if saved {
                            RowTone::Done
                        } else {
                            RowTone::Attention
                        }),
                        ..code(slot.clone())
                    }
                })
                .collect(),
        ));
    }
    // A profile changes what the run starts with, so the approval names each one the file lists
    // and the page shows them, as the file writes them.
    let mut seen = BTreeSet::new();
    let profiles: Vec<FactValueView> = show
        .authored
        .iter()
        .flat_map(|authored| authored.profiles.iter())
        .filter(|name| seen.insert(name.as_str()))
        .map(|name| code(name.clone()))
        .collect();
    if !profiles.is_empty() {
        rows.push(marked(
            FactIcon::Profile,
            strings::FACT_USES_PROFILE,
            profiles,
        ));
    }
    if let Some(examples) = &review.examples {
        let mut value = match examples.status {
            VerificationStatus::Passed => FactValueView {
                tone: Some(RowTone::Done),
                marked: true,
                ..fact(if review.example_cases > 0 {
                    strings::examples_passed_of(review.example_cases, review.example_cases)
                } else {
                    strings::EXAMPLES_PASSED.to_owned()
                })
            },
            VerificationStatus::Failed => FactValueView {
                tone: Some(RowTone::Failing),
                marked: true,
                ..fact(strings::EXAMPLES_FAILED)
            },
            VerificationStatus::Unverified => fact(strings::EXAMPLES_NOT_VERIFIED),
        };
        value.chip = false;
        rows.push(marked(
            FactIcon::Examples,
            strings::FACT_EXAMPLES,
            vec![value],
        ));
    }
    if let Some(path) = model
        .command(&command_id)
        .and_then(|entry| model.file_path(entry))
    {
        rows.push(marked(
            FactIcon::File,
            strings::FACT_FILE,
            vec![FactValueView {
                action: Some(Action::OpenDecisionFile),
                ..code(model.under_home(&path).into_owned())
            }],
        ));
    }
    rows
}

/// A folder as a path, `~` for home: the built-in `home` workspace's folder joined with the
/// path in it ("~", "~/Overcoil"), an absolute path with the home folder written `~`, and any
/// other workspace, which the engine refuses, as the file writes it.
fn folder_text(model: &Model, cwd: &overcoil_format::Cwd) -> String {
    match cwd {
        overcoil_format::Cwd::Workspace { workspace, path } if workspace == "home" => {
            let path = path.trim_start_matches("./").trim_end_matches('/');
            if path.is_empty() || path == "." {
                "~".to_owned()
            } else {
                format!("~/{path}")
            }
        }
        overcoil_format::Cwd::Absolute(path) => model.under_home(path).into_owned(),
        other => super::review::cwd_text(other),
    }
}

/// A button's name as a person reads it.
fn button_words(button: Button) -> &'static str {
    match button {
        Button::Raycast => strings::BUTTON_RAYCAST,
        Button::StreamDeck => strings::BUTTON_STREAM_DECK,
    }
}

/// The Run block in the code treatment, its lines numbered from 1 at the block's first line,
/// one number for each line of its source.
fn run_block(review: &ReviewModel, shown: bool) -> Option<RunBlockView> {
    let source = review.source.as_ref()?;
    let split = super::review::split_source(source.content.as_bytes());
    let (runner, _) = split.run.as_ref()?;
    let lines = split
        .lines()
        .iter()
        .zip(1..)
        .map(|(text, number)| CodeLine {
            number,
            mark: LineMark::Same,
            text: (*text).to_owned(),
            noted: false,
        })
        .collect();
    let count = split.lines().len();
    Some(RunBlockView {
        head: strings::run_block_head(runner.as_str()),
        lines,
        shown,
        toggle_label: if shown {
            strings::HIDE_CODE.to_owned()
        } else {
            strings::show_code(count)
        },
        toggle: Action::ToggleRunCode,
        open_label: strings::OPEN_FILE.to_owned(),
        open: Action::OpenDecisionFile,
    })
}

/// A flow's steps, each with its child and how it runs, or that the same tap approves its child
/// with the flow, and the flows the same tap re-acknowledges; both empty for any other command.
fn flow_lines(model: &Model, review: &ReviewModel) -> (Vec<FlowDecisionStepLineView>, Vec<String>) {
    let mut steps = Vec::new();
    if let Some(graph) = review
        .flow
        .as_ref()
        .and_then(|flow| super::flow_review::graph_of(&flow.graph))
    {
        for (index, step) in graph
            .steps
            .iter()
            .filter(|step| step.child.is_some())
            .enumerate()
        {
            let child = step.child.as_deref().and_then(|id| model.command(id));
            let mut inner = Vec::new();
            let runs = match child {
                Some(entry) if entry.core.review_state == Some(ReviewState::Approved) => {
                    match entry.core.effective_policy {
                        Some(RunPolicy::AllowScoped) => strings::STEP_RUNS_AUTOMATICALLY,
                        _ => strings::STEP_ASKS,
                    }
                }
                _ if step
                    .child
                    .as_deref()
                    .is_some_and(|id| super::flow_approval::is_approved_with_flow(review, id)) =>
                {
                    inner = inner_lines(model, review, step.child.as_deref().unwrap_or_default());
                    strings::STEP_APPROVED_WITH_FLOW
                }
                _ => strings::STEP_NOT_APPROVED,
            };
            steps.push(FlowDecisionStepLineView {
                number: (index + 1).to_string(),
                child: child.map_or_else(|| step.step.clone(), title_of),
                runs: runs.to_owned(),
                inner,
            });
        }
    }
    let reacknowledges = if super::flow_approval::reacknowledge_offered(review) {
        super::flow_approval::own_reacknowledgments(review)
            .iter()
            .filter_map(|flow| model.command(&flow.command_id).map(title_of))
            .collect()
    } else {
        Vec::new()
    };
    (steps, reacknowledges)
}

/// The commands inside the sub-flow `id` that the flow's tap approves with it, each by its title
/// with the saved secrets and the profiles its file names.
fn inner_lines(model: &Model, review: &ReviewModel, id: &str) -> Vec<FlowInnerCommandView> {
    super::flow_approval::approved_inside(review, id)
        .into_iter()
        .map(|inner| {
            let mut uses: Vec<String> = Vec::new();
            let show = review
                .flow
                .as_ref()
                .and_then(|flow| flow.children.get(inner))
                .map(|facts| &facts.show);
            let secrets = show
                .into_iter()
                .flat_map(secret_references)
                .map(|(slot, _)| slot);
            let profiles = show
                .and_then(|show| show.authored.as_ref())
                .into_iter()
                .flat_map(|authored| authored.profiles.iter().cloned());
            for name in secrets.chain(profiles) {
                if !uses.contains(&name) {
                    uses.push(name);
                }
            }
            FlowInnerCommandView {
                title: model
                    .command(inner)
                    .map_or_else(|| inner.to_owned(), title_of),
                uses: (!uses.is_empty()).then(|| strings::inner_command_uses(&uses)),
            }
        })
        .collect()
}

/// A flow's dynamic edges, each an input a step binds to a value decided at run time, in the
/// order of the grants the decision carries: the page lists every one, and approving the flow
/// accepts them all (`spec/policy/flows.md`, step grants).
fn edge_lines(review: &ReviewModel) -> Vec<FlowEdgeLineView> {
    super::flow_approval::edges(review)
        .into_iter()
        .map(|edge| FlowEdgeLineView {
            text: edge.text,
            note: edge.agent.then(|| strings::EDGE_FROM_AGENT.to_owned()),
        })
        .collect()
}

/// The admission generation the tap would record: the one after the command's latest.
fn next_version(show: &CommandShowResult) -> u64 {
    show.core
        .approval
        .as_ref()
        .map_or(1, |approval| approval.generation + 1)
}

/// Why the tap can't be made: the file schedules a command that asks on every run, or a
/// profile it names has no revision the approval could name.
fn refusal(review: &ReviewModel) -> Option<String> {
    let scheduled = document(review).is_some_and(|document| {
        document.run_setting() == RunSetting::TouchId && !schedule_entries(&document).is_empty()
    });
    if scheduled {
        return Some(strings::TOUCH_ID_SCHEDULED.to_owned());
    }
    admission_profiles(review).err()
}

/// The profiles the approval names: each one the file lists, in its order, at the revision
/// `profile.show` answered when the page was read, which is a stored profile's current
/// revision, or for a preset the store doesn't hold, the revision its first grant stores, as
/// `decision.admit` takes them (`spec/policy/decisions.md`). They never come from the preview,
/// which binds inputs: the review binds none, so the runtime refuses the preview of a command
/// whose required parameter has no default. A name neither stored nor shipped, or a lookup the
/// runtime didn't serve, has no revision to approve, and the sentence says why.
pub(super) fn admission_profiles(review: &ReviewModel) -> Result<Vec<ProfileUse>, String> {
    let listed = review
        .show
        .authored
        .as_ref()
        .map_or(&[][..], |authored| authored.profiles.as_slice());
    if listed.len() != review.profiles.len() {
        return Err(strings::PROFILES_UNREAD.to_owned());
    }
    listed
        .iter()
        .zip(&review.profiles)
        .map(|(name, (read, lookup))| match lookup {
            ProfileLookup::Shown(shown) if read == name && &shown.name == name => Ok(ProfileUse {
                name: name.clone(),
                revision: shown.revision,
            }),
            ProfileLookup::NotFound if read == name => Err(strings::profile_missing(name)),
            _ => Err(strings::PROFILES_UNREAD.to_owned()),
        })
        .collect()
}

/// Why the command page's tap can't be made, in the sentence the page shows in place of
/// Approve, or none when the admission can be built from what the page read.
fn undecidable(model: &Model, review: &ReviewModel) -> Option<String> {
    if let Some(refused) = refusal(review) {
        return Some(refused);
    }
    match admission(model, review) {
        Ok(_) => None,
        Err(ActionError::ChildNotApproved(id)) => Some(child_not_approved(model, review, &id)),
        Err(ActionError::ChildExamplesFailing(id)) => Some(strings::flow_child_examples_failed(
            &model.command(&id).map_or_else(|| id.clone(), title_of),
        )),
        Err(ActionError::FlowStepsUnread) => Some(strings::FLOW_STEPS_UNREAD.to_owned()),
        Err(ActionError::ForecastUnread) => Some(strings::FLOW_FORECAST_UNREAD.to_owned()),
        Err(ActionError::StepGrantMissing(step)) => Some(strings::flow_step_grant_missing(
            &step_title(model, review, &step),
        )),
        Err(_) => Some(strings::DECISION_INCOMPLETE.to_owned()),
    }
}

/// A flow's step by its child's title, or its own name when the graph names no child for it.
fn step_title(model: &Model, review: &ReviewModel, step: &str) -> String {
    review
        .flow
        .as_ref()
        .and_then(|flow| super::flow_review::graph_of(&flow.graph))
        .and_then(|graph| graph.steps.iter().find(|entry| entry.step == step))
        .and_then(|entry| entry.child.as_deref())
        .and_then(|id| model.command(id))
        .map_or_else(|| step.to_owned(), title_of)
}

/// Why a flow can't be approved yet, naming the child that isn't approved by its title, saying
/// so when it is a flow, and naming a command inside a sub-flow as the one to approve first.
fn child_not_approved(model: &Model, review: &ReviewModel, command_id: &str) -> String {
    let title = model
        .command(command_id)
        .map_or_else(|| command_id.to_owned(), title_of);
    let named = review
        .flow
        .as_ref()
        .and_then(|flow| super::flow_review::graph_of(&flow.graph))
        .is_none_or(|graph| {
            graph
                .children
                .iter()
                .any(|child| child.command_id == command_id)
        });
    if !named {
        return strings::flow_inner_command_not_approved(&title);
    }
    let sub_flow = review
        .flow
        .as_ref()
        .and_then(|flow| flow.children.get(command_id))
        .is_some_and(|child| super::flow_review::is_flow(&child.show));
    if sub_flow {
        strings::flow_sub_flow_not_approved(&title)
    } else {
        strings::flow_child_not_approved(&title)
    }
}

/// The number of steps whose child the flow's tap approves with it, which its footer counts.
fn steps_approved_with_flow(review: &ReviewModel) -> usize {
    review
        .flow
        .as_ref()
        .and_then(|flow| super::flow_review::graph_of(&flow.graph))
        .map_or(0, |graph| {
            graph
                .steps
                .iter()
                .filter_map(|step| step.child.as_deref())
                .filter(|id| super::flow_approval::is_approved_with_flow(review, id))
                .count()
        })
}

/// A flow's footer when its tap approves something with it: how many commands, once a sub-flow
/// is among them, and otherwise how many of the steps it lists. None when it approves only the
/// flow.
fn with_flow_footer(
    review: &ReviewModel,
    steps: impl Fn(usize) -> String,
    commands: impl Fn(usize) -> String,
) -> Option<String> {
    if let Some(count) = super::flow_approval::commands_with_sub_flows(review) {
        return Some(commands(count));
    }
    match steps_approved_with_flow(review) {
        0 => None,
        count => Some(steps(count)),
    }
}

/// The admission the command page's tap records: the file's current digests, the policy and
/// scope its run setting records, every secret name its file references, the profiles it names
/// at the revisions the page read, its examples' override when they failed, and, for a flow,
/// its pins and grants, with the flows the tap re-acknowledges.
fn admission(model: &Model, review: &ReviewModel) -> Result<Admission, ActionError> {
    if let Some(refused) = refusal(review) {
        return Err(ActionError::DecisionIncomplete(refused));
    }
    let show = &review.show;
    let incomplete = |what: &str| ActionError::DecisionIncomplete(what.to_owned());
    let (policy, scoped) = recorded(run_setting(review))?;
    let profiles = admission_profiles(review).map_err(ActionError::DecisionIncomplete)?;
    let reacknowledge = if super::flow_approval::reacknowledge_offered(review) {
        super::flow_approval::own_reacknowledgments(review)
    } else {
        Vec::new()
    };
    Ok(Admission {
        command_id: show
            .core
            .id
            .clone()
            .ok_or_else(|| incomplete("command ID"))?,
        source: show.core.source.clone(),
        full_file_revision: show
            .core
            .full_file_revision
            .clone()
            .ok_or_else(|| incomplete("full-file revision"))?,
        executable_digest: show
            .core
            .executable_digest
            .clone()
            .ok_or_else(|| incomplete("executable digest"))?,
        schema_digest: show
            .core
            .schema_digest
            .clone()
            .ok_or_else(|| incomplete("schema digest"))?,
        policy,
        scope: scoped.then_some(super::channel::Scope::AnyValid),
        profiles,
        secret_grants: secret_references(show)
            .into_iter()
            .map(|(slot, variable)| SecretGrant { slot, variable })
            .collect(),
        root_id: model
            .roots
            .iter()
            .find(|root| root.name == show.core.source.root)
            .map(|root| root.root_id.clone()),
        examples_override: super::review::examples_failed(review),
        flow: super::flow_approval::flow_decision(review)?.map(Box::new),
        reacknowledge,
    })
}

fn command_parts(model: &Model, command_id: &str) -> Option<Parts> {
    let entry = model.command(command_id)?;
    let review = model
        .decision
        .review
        .as_deref()
        .filter(|review| review.show.core.id.as_deref() == Some(command_id));
    let title = title_of(entry);
    let changed = entry.core.review_state == Some(ReviewState::NeedsReview);
    let writer = model.writer(entry);
    let at = entry
        .core
        .current_revision
        .as_ref()
        .map(|revision| revision.observed_at.as_str());
    let examples_failed = review.is_some_and(super::review::examples_failed);
    let approve = if examples_failed {
        strings::APPROVE_ANYWAY
    } else {
        strings::APPROVE
    };
    let refused = review.and_then(|review| undecidable(model, review));
    let decide = (review.is_some() && refused.is_none()).then(|| {
        (
            approve.to_owned(),
            model.presence.asks(PresenceDecision::ApproveVersion),
        )
    });
    let step_changed = only_a_step_changed(entry);
    let Some(review) = review else {
        // The page shows who asked until its facts are read.
        return Some(Parts {
            asked: if step_changed {
                asked(strings::STEP_OF_FLOW_CHANGED.to_owned(), None)
            } else {
                asked(
                    if changed {
                        strings::changed_this_command(writer)
                    } else {
                        strings::proposed_new_command(writer)
                    },
                    at,
                )
            },
            title,
            body: DecisionBody::Review {
                review: ReviewPageView {
                    description: None,
                    notice: None,
                    facts_label: strings::DETAILS.to_owned(),
                    facts: Vec::new(),
                    run_block: None,
                    steps_label: strings::FLOW_STEPS.to_owned(),
                    steps: Vec::new(),
                    edges_label: strings::FLOW_EDGES.to_owned(),
                    edges: Vec::new(),
                    reacknowledges_label: strings::FLOW_REACKNOWLEDGES.to_owned(),
                    reacknowledges: Vec::new(),
                },
            },
            footer: strings::APPROVE_FOOTER.to_owned(),
            dismiss: strings::DECLINE,
            decide: None,
            refusal: None,
            noted: true,
        });
    };
    let (steps, reacknowledges) = flow_lines(model, review);
    let facts = facts(model, review);
    if changed {
        let version = next_version(&review.show);
        let line = match review.show.core.approval.as_ref() {
            Some(approval) => vec![
                words(strings::approved_version_on(approval.generation)),
                time(&approval.recorded_at, TimeStyle::Date),
                words(strings::until_approved(version)),
            ],
            None => vec![words(strings::not_approved_until(version))],
        };
        let (mut changes, diff, attention) = what_changed(
            review,
            model.presence.asks(PresenceDecision::ApproveVersion),
            super::low_risk::gains(model),
        );
        let file_name = model
            .file_path(entry)
            .map(|path| super::model::file_name(&path))
            .unwrap_or_default();
        // Each command the flow runs that changed is named beside the flow's own changes, first
        // when the flow's own file is the one approved.
        let (chips, latest) = changed_children(model, review);
        let asked_line = if step_changed {
            changes.splice(0..0, chips);
            asked(strings::STEP_OF_FLOW_CHANGED.to_owned(), latest)
        } else {
            changes.extend(chips);
            asked(strings::changed_this_command(writer), at)
        };
        return Some(Parts {
            asked: asked_line,
            title,
            body: DecisionBody::Changed {
                changed: ChangedPageView {
                    line,
                    notice: automatic_risk_notice(review),
                    changes_label: strings::WHAT_CHANGED.to_owned(),
                    changes,
                    diff,
                    removed_label: strings::DIFF_REMOVED.to_owned(),
                    added_label: strings::DIFF_ADDED.to_owned(),
                    gap_label: strings::DIFF_GAP_LABEL.to_owned(),
                    file_name,
                    open_label: strings::OPEN_FILE.to_owned(),
                    open: Action::OpenDecisionFile,
                    attention,
                    children: changed_child_views(model, review),
                    steps_label: strings::FLOW_STEPS.to_owned(),
                    steps,
                    edges_label: strings::FLOW_EDGES.to_owned(),
                    edges: edge_lines(review),
                    reacknowledges_label: strings::FLOW_REACKNOWLEDGES.to_owned(),
                    reacknowledges,
                },
            },
            footer: with_flow_footer(
                review,
                |steps| strings::approve_version_with_steps_footer(version, steps),
                |commands| strings::approve_version_with_commands_footer(version, commands),
            )
            .unwrap_or_else(|| strings::approve_version_footer(version)),
            dismiss: strings::DECLINE,
            decide,
            refusal: refused,
            noted: true,
        });
    }
    let description = review
        .show
        .authored
        .as_ref()
        .and_then(|authored| authored.description.clone());
    let footer = with_flow_footer(
        review,
        strings::approve_flow_with_steps_footer,
        strings::approve_flow_with_commands_footer,
    )
    .unwrap_or_else(|| strings::APPROVE_FOOTER.to_owned());
    Some(Parts {
        asked: asked(strings::proposed_new_command(writer), at),
        title,
        body: DecisionBody::Review {
            review: ReviewPageView {
                description,
                notice: automatic_risk_notice(review),
                facts_label: strings::DETAILS.to_owned(),
                facts,
                run_block: run_block(review, model.decision.code_shown),
                steps_label: strings::FLOW_STEPS.to_owned(),
                steps,
                edges_label: strings::FLOW_EDGES.to_owned(),
                edges: edge_lines(review),
                reacknowledges_label: strings::FLOW_REACKNOWLEDGES.to_owned(),
                reacknowledges,
            },
        },
        footer,
        dismiss: strings::DECLINE,
        decide,
        refusal: refused,
        noted: true,
    })
}

/// The commands a flow runs whose pin no longer holds, those inside a sub-flow its tap may approve
/// included, as What changed chips in written order of the steps, each once, and the latest instant one of their current files was observed.
fn changed_children<'r>(
    model: &Model,
    review: &'r ReviewModel,
) -> (Vec<FactValueView>, Option<&'r str>) {
    let Some(flow) = review.flow.as_ref() else {
        return (Vec::new(), None);
    };
    let mut chips = Vec::new();
    let mut latest: Option<&str> = None;
    for id in flow.changed() {
        let title = model.command(id).map_or_else(|| id.to_owned(), title_of);
        chips.push(FactValueView {
            chip: true,
            ..fact(strings::command_changed(&title))
        });
        let observed = flow
            .children
            .get(id)
            .and_then(|child| child.show.core.current_revision.as_ref())
            .map(|revision| revision.observed_at.as_str());
        if let Some(observed) = observed
            && latest.is_none_or(|seen| since(observed) > since(seen))
        {
            latest = Some(observed);
        }
    }
    (chips, latest)
}

/// Each command the flow's tap approves with it again whose pin no longer holds, at any depth, in
/// written order of the steps, with the diff of its file against the file its approval covered
/// (`spec/policy/flows.md`, child revisions), so the one Touch ID covers no change the page
/// didn't show.
fn changed_child_views(model: &Model, review: &ReviewModel) -> Vec<ChangedChildView> {
    let Some(flow) = review.flow.as_ref() else {
        return Vec::new();
    };
    let mut views = Vec::new();
    for id in flow.changed() {
        let Some(changed) = flow
            .children
            .get(id)
            .and_then(|child| child.changed.as_ref())
        else {
            continue;
        };
        if !super::flow_approval::is_approved_with_flow(review, id) {
            continue;
        }
        let title = model.command(id).map_or_else(|| id.to_owned(), title_of);
        let diff = file_diff(changed.source.as_ref(), &changed.approved, false);
        views.push(ChangedChildView {
            command_id: id.to_owned(),
            label: strings::also_approves(&title),
            tag: strings::CHILD_CHANGED_TAG.to_owned(),
            diff,
        });
    }
    views
}

/// How many lines of the Run block changed against the file an approval covered, none without
/// that file's bytes.
fn run_block_changed_lines(
    source: Option<&CommandSourceResult>,
    approved: &super::model::ApprovedSource,
) -> Option<usize> {
    let super::model::ApprovedSource::Kept(kept) = approved else {
        return None;
    };
    let current = source.map(|source| super::review::split_source(source.content.as_bytes()));
    let now_lines = current
        .as_ref()
        .map(super::review::SplitSource::lines)
        .unwrap_or_default();
    let before = super::review::split_source(kept.content.as_bytes());
    let changed = super::diff::lines(&before.lines(), &now_lines)
        .iter()
        .filter(|line| line.change != super::diff::Change::Same)
        .count();
    Some(changed)
}

/// A file's lines as it reads, without the newline that ends the last.
fn file_lines(content: &str) -> Vec<&str> {
    content
        .strip_suffix('\n')
        .unwrap_or(content)
        .split('\n')
        .collect()
}

/// A line as the page shows it: a CRLF file's carriage return isn't drawn.
fn shown_text(line: &str) -> String {
    line.strip_suffix('\r').unwrap_or(line).to_owned()
}

/// Lines in the code treatment, every one unchanged, numbered from `first`.
fn unchanged_lines(lines: &[&str], first: u64) -> Vec<CodeLine> {
    lines
        .iter()
        .enumerate()
        .map(|(index, text)| CodeLine {
            number: first + index as u64,
            mark: LineMark::Same,
            text: shown_text(text),
            noted: false,
        })
        .collect()
}

/// A changed file's diff against the file an approval covered, as the page shows it: the whole
/// file compared, frontmatter and body alike, so every line that changed is there, in hunks of
/// the changed lines with [`super::diff::CONTEXT`] kept lines around each and a gap row between
/// two (`spec/design/core-screens.md`, approve changed). Lines carry the file's line numbers.
/// Without the approved file's bytes, the whole current file shows unchanged, except that a file
/// which is itself the one approved, as a flow back to review for a step's change, shows its Run
/// block unchanged, as does a file whose lines all match the approved one's.
fn file_diff(
    source: Option<&CommandSourceResult>,
    approved: &super::model::ApprovedSource,
    file_is_approved: bool,
) -> Vec<CodeLine> {
    let Some(source) = source else {
        return Vec::new();
    };
    let now = file_lines(&source.content);
    let run_block = || {
        let split = super::review::split_source(source.content.as_bytes());
        unchanged_lines(&split.lines(), split.first_line)
    };
    let kept = match approved {
        super::model::ApprovedSource::Kept(kept) => kept,
        _ if file_is_approved => return run_block(),
        _ => return unchanged_lines(&now, 1),
    };
    let then = file_lines(&kept.content);
    let rows = super::diff::hunks(&super::diff::lines(&then, &now), super::diff::CONTEXT);
    if rows.is_empty() {
        return run_block();
    }
    rows.into_iter()
        .map(|row| match row {
            super::diff::HunkRow::Gap(index) => CodeLine {
                number: index as u64 + 1,
                mark: LineMark::Gap,
                text: strings::DIFF_GAP.to_owned(),
                noted: false,
            },
            super::diff::HunkRow::Line(line) => {
                let (mark, text) = match line.change {
                    super::diff::Change::Same => (LineMark::Same, now[line.index]),
                    super::diff::Change::Removed => (LineMark::Removed, then[line.index]),
                    super::diff::Change::Added => (LineMark::Added, now[line.index]),
                };
                CodeLine {
                    number: line.index as u64 + 1,
                    mark,
                    text: shown_text(text),
                    noted: false,
                }
            }
        })
        .collect()
}

/// Whether the file a review page serves is the very file the approval in force covered.
fn file_is_approved(review: &ReviewModel) -> bool {
    let current = review.show.core.full_file_revision.as_deref();
    review
        .show
        .core
        .approval
        .as_ref()
        .is_some_and(|approval| Some(approval.full_file_revision.as_str()) == current)
}

/// A digest member's kind of change, for the chips What changed shows beyond those it names
/// itself (`spec/format/digests.md`, executable digest), in the order the chips take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MemberChange {
    Inputs,
    Environment,
    Profiles,
    Folder,
    TimeLimit,
    Outputs,
    Settings,
}

impl MemberChange {
    /// The kind of change a member of the canonical form makes. `run`, `schedule` and
    /// `run_setting` have chips of their own and make none here.
    pub(crate) fn of(member: &str) -> Option<Self> {
        Some(match member {
            "run" | "schedule" | "run_setting" => return None,
            "params" => Self::Inputs,
            "env" => Self::Environment,
            "profiles" => Self::Profiles,
            "cwd" => Self::Folder,
            "timeout_seconds" => Self::TimeLimit,
            "outputs" => Self::Outputs,
            _ => Self::Settings,
        })
    }

    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Inputs => strings::INPUTS_CHANGED,
            Self::Environment => strings::ENVIRONMENT_CHANGED,
            Self::Profiles => strings::PROFILES_CHANGED,
            Self::Folder => strings::FOLDER_CHANGED,
            Self::TimeLimit => strings::TIME_LIMIT_CHANGED,
            Self::Outputs => strings::OUTPUTS_CHANGED,
            Self::Settings => strings::SETTINGS_CHANGED,
        }
    }
}

/// A document's canonical form as JSON members: what its executable digest covers.
fn canonical_members(document: &overcoil_format::Document) -> Map<String, Json> {
    match serde_json::from_slice(&document.canonical_bytes()) {
        Ok(Json::Object(members)) => members,
        _ => Map::new(),
    }
}

/// The canonical members that differ between two documents, besides `env` entries that only
/// name a secret the later one newly uses, which their own chip names.
pub(crate) fn changed_members(
    before: &overcoil_format::Document,
    now: &overcoil_format::Document,
) -> BTreeSet<String> {
    let then = canonical_members(before);
    let mut later = canonical_members(now);
    let before_secrets = document_secrets(before);
    if let (Some(Json::Object(then_env)), Some(Json::Object(now_env))) =
        (then.get("env"), later.get_mut("env"))
    {
        now_env.retain(|variable, value| {
            let new_secret = value
                .get("secret")
                .and_then(Json::as_str)
                .is_some_and(|slot| !before_secrets.iter().any(|name| name == slot));
            then_env.contains_key(variable) || !new_secret
        });
    }
    then.keys()
        .chain(later.keys())
        .filter(|member| then.get(*member) != later.get(*member))
        .cloned()
        .collect()
}

/// A document's description as written.
fn description(document: &overcoil_format::Document) -> Option<&str> {
    match document {
        overcoil_format::Document::V1(command) => command.frontmatter.description.as_deref(),
        overcoil_format::Document::V2(command) => command.frontmatter.description.as_deref(),
    }
}

/// What changed since the approved file, as chips, the file's diff, and the note when the
/// change makes the command need approval it didn't before, naming Touch ID only while
/// `touch_id` says approving a version asks for it. A high-risk command needed approval
/// anyway, so nothing added is why; for any other, `gains` says what the approval settings can
/// make why. Every member of what an approval covers
/// that changed makes a chip, so a change outside the Run block is named too. Without the
/// approved file's bytes a chip says so and the diff is the whole current file.
fn what_changed(
    review: &ReviewModel,
    touch_id: bool,
    gains: super::low_risk::Gains,
) -> (Vec<FactValueView>, Vec<CodeLine>, Option<String>) {
    let needs = |with_touch_id: &str, approval: &str| {
        Some(if touch_id { with_touch_id } else { approval }.to_owned())
    };
    let approved_bytes = match &review.approved {
        super::model::ApprovedSource::Kept(source) => Some(source.content.as_bytes().to_vec()),
        _ => None,
    };
    let chip = |text: &str| FactValueView {
        chip: true,
        ..fact(text)
    };
    let mut chips = Vec::new();
    let in_force = file_is_approved(review);
    let diff = file_diff(review.source.as_ref(), &review.approved, in_force);
    if approved_bytes.is_none() && !in_force {
        chips.push(chip(strings::EARLIER_VERSION_NOT_KEPT));
    }
    let run_lines = run_block_changed_lines(review.source.as_ref(), &review.approved);
    if let Some(count) = run_lines.filter(|count| *count > 0) {
        chips.push(chip(&strings::run_block_changed(count)));
    }
    let before_document = approved_bytes
        .as_deref()
        .and_then(|bytes| overcoil_format::parse_document(bytes).document);
    let now_document = document(review);
    let mut attention = None;
    if let (Some(before), Some(now)) = (&before_document, &now_document) {
        let members = changed_members(before, now);
        let high = labels::high_risk(risk(now));
        if members.contains("run") && run_lines.unwrap_or(0) == 0 {
            chips.push(chip(strings::RUN_BLOCK_RUNNER_CHANGED));
        }
        let before_secrets = document_secrets(before);
        for name in document_secrets(now) {
            if !before_secrets.contains(&name) {
                if before_secrets.is_empty() && attention.is_none() && gains.secret && !high {
                    attention = needs(
                        strings::NOW_READS_SECRET,
                        strings::NOW_READS_SECRET_APPROVAL,
                    );
                }
                chips.push(FactValueView {
                    chip: true,
                    tone: Some(RowTone::Attention),
                    ..fact(strings::now_uses_secret(&name))
                });
            }
        }
        let (then, now_entries) = (schedule_entries(before), schedule_entries(now));
        let schedule_chip = match (then.is_empty(), now_entries.is_empty()) {
            (true, false) => Some(strings::SCHEDULE_ADDED),
            (false, true) => Some(strings::SCHEDULE_REMOVED),
            (false, false) if then != now_entries || members.contains("schedule") => {
                Some(strings::SCHEDULE_CHANGED)
            }
            _ => None,
        };
        if let Some(words) = schedule_chip {
            if then.is_empty() && attention.is_none() && gains.other && !high {
                attention = needs(strings::NOW_SCHEDULED, strings::NOW_SCHEDULED_APPROVAL);
            }
            chips.push(chip(words));
        }
        let then_buttons = before.buttons();
        for button in now.buttons() {
            if !then_buttons.contains(&button) {
                if then_buttons.is_empty() && attention.is_none() && gains.other && !high {
                    attention = needs(strings::NOW_ON_BUTTON, strings::NOW_ON_BUTTON_APPROVAL);
                }
                chips.push(chip(&strings::button_added(button_words(button))));
            }
        }
        if before.run_setting() != now.run_setting() || members.contains("run_setting") {
            chips.push(chip(strings::RUN_SETTING_CHANGED));
        }
        let kinds: BTreeSet<MemberChange> = members
            .iter()
            .filter_map(|member| MemberChange::of(member))
            .collect();
        chips.extend(kinds.into_iter().map(|kind| chip(kind.words())));
        if description(before) != description(now) {
            chips.push(chip(strings::DESCRIPTION_CHANGED));
        }
    }
    (chips, diff, attention)
}

/// The secret names a document's `env` references.
fn document_secrets(document: &overcoil_format::Document) -> Vec<String> {
    let env = match document {
        overcoil_format::Document::V1(command) => command.frontmatter.env.clone(),
        overcoil_format::Document::V2(command) => command.frontmatter.env.clone(),
    };
    env.unwrap_or_default()
        .into_values()
        .filter_map(|value| match value {
            overcoil_format::EnvValue::Secret(reference) => Some(reference.secret),
            _ => None,
        })
        .collect()
}

// Save a secret.

fn secret_parts(model: &Model, name: &str) -> Option<Parts> {
    let first = first_needing(model, name)?;
    let (note, footer) = match super::low_risk::for_secrets(model) {
        Asks::Nothing => (strings::secret_note(name), strings::SECRET_FOOTER),
        Asks::Access => (
            strings::secret_note_asking(name),
            strings::SECRET_FOOTER_ASKING,
        ),
        Asks::Chosen => (strings::secret_note(name), strings::SECRET_FOOTER_CHOSEN),
    };
    Some(Parts {
        asked: Vec::new(),
        title: strings::save_secret_named(name),
        body: DecisionBody::Secret {
            secret: SecretPageView {
                name: name.to_owned(),
                line: strings::secret_used_by(&title_of(first)),
                value_label: strings::SECRET_VALUE_LABEL.to_owned(),
                field_label: strings::SECRET_FIELD_LABEL.to_owned(),
                note,
            },
        },
        footer: footer.to_owned(),
        dismiss: strings::NOT_NOW,
        decide: Some((
            strings::SAVE.to_owned(),
            model.presence.asks(PresenceDecision::Secrets),
        )),
        refusal: None,
        noted: false,
    })
}

// Run with Touch ID.

/// Who asked for a waiting run, and whether a Stream Deck key did.
fn run_asked(model: &Model, run: &PendingRun) -> (String, bool) {
    match &run.requested_by {
        PendingRequester::Principal(requester) if requester.name == APP_NAME => {
            (strings::RUN_YOU_ASKED.to_owned(), false)
        }
        PendingRequester::Principal(requester) if requester.name == labels::STREAM_DECK_NAME => {
            (strings::RUN_PRESSED_ON_STREAM_DECK.to_owned(), true)
        }
        PendingRequester::Principal(requester) => (
            strings::run_asked_by(&labels::client_label(&requester.name)),
            false,
        ),
        PendingRequester::Step(step) => {
            let flow = model.person.runs.get(&step.flow_run_id).map_or_else(
                || strings::A_FLOW.to_owned(),
                |flow| model.summary_title(&flow.command),
            );
            (
                strings::run_step_of(
                    &super::person::step_of(model, &step.flow_run_id, &step.step),
                    &flow,
                ),
                false,
            )
        }
    }
}

/// The declared sensitive parameters of the shown run's command, as `command.show` reported
/// them; every input counts as sensitive until they are read.
fn sensitive(model: &Model, name: &str) -> bool {
    match &model.decision.shown {
        Some(show) => show
            .authored
            .iter()
            .flat_map(|authored| authored.params.iter())
            .any(|param| param.name() == name && super::run_sheet::is_sensitive(param)),
        None => true,
    }
}

fn run_parts(model: &Model, run_id: &str) -> Option<Parts> {
    let ended = model
        .decision
        .ended
        .as_ref()
        .filter(|(ended, _)| ended.run_id == run_id);
    let run = match ended {
        Some((run, _)) => run,
        None => model.pending.iter().find(|run| run.run_id == run_id)?,
    };
    let ended = ended.map(|(_, why)| why.clone());
    let (who, key) = run_asked(model, run);
    let secret_values: Vec<String> = run
        .inputs
        .iter()
        .filter(|(name, _)| sensitive(model, name))
        .map(|(_, value)| value.string_form())
        .collect();
    let shown_value = |value: &InputValue, name: &str| {
        if sensitive(model, name) {
            strings::MASKED.to_owned()
        } else {
            crate::document::output::escaped_text(&value.string_form())
        }
    };
    let inputs = run
        .inputs
        .iter()
        .map(|(name, value)| row(name, vec![code(shown_value(value, name))]))
        .collect();
    let target = super::confirmation::target_keys(run)
        .into_iter()
        .filter_map(|name| {
            let value = run.inputs.get(&name)?;
            Some(row(&name, vec![code(shown_value(value, &name))]))
        })
        .collect();
    let token = |text: &str| {
        if secret_values
            .iter()
            .any(|secret| !secret.is_empty() && secret == text)
        {
            strings::MASKED.to_owned()
        } else {
            crate::document::output::escaped_text(text)
        }
    };
    // The argument list begins with the program as the file names it, so the program shows
    // once, as the executable found for it, and then its arguments.
    let will_run = match run.invocation.process() {
        Some(invocation) => {
            let mut tokens = vec![token(&invocation.executable)];
            tokens.extend(
                invocation
                    .argv
                    .iter()
                    .skip(1)
                    .map(|argument| token(argument)),
            );
            tokens.join(" ")
        }
        None => String::new(),
    };
    Some(Parts {
        asked: asked(who, Some(&run.requested_at)),
        title: model.summary_title(&run.command),
        body: DecisionBody::Run {
            run: RunPageView {
                line: if asks_touch_id(run) {
                    strings::RUN_ASKS_EVERY_TIME
                } else {
                    strings::RUNS_AUTOMATICALLY
                }
                .to_owned(),
                target,
                inputs_label: strings::RUN_INPUTS.to_owned(),
                inputs,
                will_run_label: strings::RUN_WHAT_WILL_RUN.to_owned(),
                will_run,
                ended: ended.clone(),
            },
        },
        footer: if key {
            strings::RUN_ONCE_KEY
        } else {
            strings::RUN_ONCE_MENU
        }
        .to_owned(),
        dismiss: if ended.is_some() {
            strings::DONE
        } else {
            strings::CANCEL
        },
        decide: ended
            .is_none()
            .then(|| (strings::RUN.to_owned(), asks_touch_id(run))),
        refusal: None,
        noted: false,
    })
}

/// Whether the run's confirmation takes Touch ID: the run setting `run.pending` reports it is
/// answered under, so an opened waiting step's run inside its step's grant takes none.
fn asks_touch_id(run: &PendingRun) -> bool {
    run.run_setting == overcoil_format::RunSetting::TouchId
}

// A waiting step and an offer.

fn step_parts(model: &Model, run_id: &str, step: &str, items: &[u16]) -> Option<Parts> {
    let listed = listed_step(model, run_id, step, items)?;
    let flow = model.summary_title(&listed.flow);
    let started = model
        .person
        .runs
        .get(run_id)
        .and_then(|run| run.started_at.clone());
    // "Release · started 9:02 · waiting 4 min".
    let mut line = vec![words(flow)];
    if let Some(started) = &started {
        line.push(words(strings::SOURCE_SEPARATOR));
        line.push(words(strings::STEP_STARTED));
        line.push(time(started, TimeStyle::Clock));
    }
    if let Some(waited) = super::result::elapsed_seconds(&listed.made_at, model.now) {
        line.push(words(strings::SOURCE_SEPARATOR));
        line.push(words(strings::step_waiting_for(waited)));
    }
    let rows: &[StepRow] = model.decision.steps.as_deref().unwrap_or_default();
    let steps = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let waiting = row.step == listed.step && row.items == listed.items;
            // A step done says its routine's summary, or how long it took; one that failed says
            // so; the open one waits; one not reached says nothing.
            let (state, mark) = if waiting {
                (strings::STEP_WAITING.to_owned(), StepLineMark::Waiting)
            } else if row.lane == StepLane::Settled {
                if row.failed == Some(true) {
                    (strings::STEP_FAILED.to_owned(), StepLineMark::Failed)
                } else {
                    let summary = row
                        .run_id
                        .as_ref()
                        .and_then(|run| model.decision.step_summaries.get(run))
                        .cloned()
                        .flatten();
                    let took = row.began_at.as_deref().and_then(|began| {
                        let settled = row.settled_at.as_deref()?;
                        let settled = overcoil_protocol::time::parse_time(settled)?;
                        super::result::elapsed_seconds(began, settled)
                    });
                    let state = summary
                        .or_else(|| took.map(strings::short_duration))
                        .unwrap_or_else(|| strings::STEP_DONE.to_owned());
                    (state, StepLineMark::Done)
                }
            } else {
                (String::new(), StepLineMark::Ahead)
            };
            DecisionStepLineView {
                number: (index + 1).to_string(),
                title: step_child_title(model, &listed.flow.id, &row.step),
                state,
                waiting,
                mark,
            }
        })
        .collect();
    // Clean-up steps are the graph's `always` steps; one that settled already runs no more.
    let cleanup = model
        .person
        .graphs
        .get(&listed.flow.id)
        .and_then(Option::as_ref)
        .is_some_and(|graph| {
            graph.steps.iter().any(|step| {
                step.always
                    && !rows
                        .iter()
                        .any(|row| row.step == step.step && row.lane == StepLane::Settled)
            })
        });
    let number = rows
        .iter()
        .position(|row| row.step == listed.step)
        .map_or_else(|| listed.step.clone(), |index| (index + 1).to_string());
    let title = if model.command(&listed.child.id).is_some() {
        model.summary_title(&listed.child)
    } else {
        graph_child_title(model, &listed.flow.id, &listed.step)
            .unwrap_or_else(|| listed.child.name.clone())
    };
    Some(Parts {
        asked: line,
        title,
        body: DecisionBody::Step {
            step: StepPageView { steps },
        },
        footer: strings::skipping_step(&number, cleanup),
        dismiss: strings::SKIP_STEP,
        decide: Some((
            strings::OPEN_STEP.to_owned(),
            model.presence.asks(PresenceDecision::OpenWaitingStep),
        )),
        refusal: None,
        noted: false,
    })
}

/// A flow's step as its child's title: the command list's for a listed command, else the title the
/// flow's graph read from the child's file; none when the graph isn't read.
fn graph_child_title(model: &Model, flow_id: &str, step: &str) -> Option<String> {
    let graph = model.person.graphs.get(flow_id).and_then(Option::as_ref)?;
    child_title_in(model, graph, step)
}

/// A flow's step as its child's title in `graph`: the command list's for a listed command, else
/// the title the graph read from the child's file.
pub(super) fn child_title_in(
    model: &Model,
    graph: &overcoil_protocol::ops::CommandGraphResult,
    step: &str,
) -> Option<String> {
    let child = graph
        .steps
        .iter()
        .find(|entry| entry.step == step)?
        .child
        .as_ref()?;
    let child = graph
        .children
        .iter()
        .find(|entry| &entry.command_id == child)?;
    if model.command(&child.command_id).is_some() {
        return Some(model.title_for(&child.command_id, &child.command_id));
    }
    child.title.clone().or_else(|| child.name.clone())
}

/// A step's row title on the waiting step page: its child's title, or the step's own name.
fn step_child_title(model: &Model, flow_id: &str, step: &str) -> String {
    graph_child_title(model, flow_id, step).unwrap_or_else(|| step.to_owned())
}

/// Whether the offer's page says its command is already running: the command runs one at a time,
/// and either the runtime kept the offer page shown from being taken for a run ahead or a run of
/// the command the app reads is under way. An offer that holds a sensitive input has no Run both.
fn child_runs(model: &Model, listed: &PendingPerson) -> bool {
    let child = &listed.child.id;
    let sensitive = listed
        .offer_id
        .as_deref()
        .is_some_and(|offer_id| offer_sensitive(model, offer_id));
    if sensitive || super::command_runs::several(model, child) {
        return false;
    }
    let shown = matches!(&model.decision.at, Some(DecisionPage::Offer { offer_id })
        if listed.offer_id.as_ref() == Some(offer_id));
    (shown && model.decision.offer_behind.is_some())
        || model
            .windows
            .records
            .values()
            .flatten()
            .any(|run| run.command.id == *child && super::command_runs::under_way(run))
}

fn offer_parts(model: &Model, offer_id: &str) -> Option<Parts> {
    let listed = listed_offer(model, offer_id)?;
    let flow = model.summary_title(&listed.flow);
    let inputs = listed
        .inputs
        .iter()
        .flatten()
        .map(|(name, value)| {
            let text = match value.string_form() {
                Some(text) => crate::document::output::escaped_text(&text),
                None => strings::MASKED.to_owned(),
            };
            row(name, vec![code(text)])
        })
        .collect();
    let child = model.summary_title(&listed.child);
    let running = child_runs(model, listed).then(|| AlreadyRunningView {
        command: child.clone(),
        runs: strings::OFFER_ALREADY_RUNNING.to_owned(),
        both: strings::OFFER_RUN_BOTH.to_owned(),
    });
    let already_running = running.is_some();
    let footer = running.as_ref().map_or_else(
        || strings::OFFER_FOOTER.to_owned(),
        |said| format!("{}{}\n{}", said.command, said.runs, said.both),
    );
    // Named as its Needs you row names it: by its item, whose text a step wrote, when it has one.
    let (title, line) = match &listed.item_label {
        Some(label) => (
            crate::document::output::escaped_text(label),
            strings::item_offer_asked(&child, &flow),
        ),
        None => (child, strings::offer_asked(&flow)),
    };
    Some(Parts {
        asked: asked(line, Some(&listed.made_at)),
        title,
        body: DecisionBody::Offer {
            offer: OfferPageView {
                already_running: running,
                reason: listed
                    .reason
                    .map(|reason| strings::offer_reason(reason.as_str(), None)),
                inputs,
            },
        },
        footer,
        dismiss: if already_running {
            strings::LATER
        } else {
            strings::DISMISS
        },
        decide: Some((
            if already_running {
                strings::RUN_BOTH
            } else {
                strings::RUN
            }
            .to_owned(),
            model.presence.asks(PresenceDecision::TakeOffer),
        )),
        refusal: None,
        noted: false,
    })
}

// Connect.

fn connect_parts(model: &Model, enrollment_id: &str) -> Option<Parts> {
    let request = enrollment(model, enrollment_id)?;
    let name = labels::client_label(&request.name);
    let decision = super::clients::decision(model, request).ok()?;
    let buttoned = matches!(request.kind, ClientKind::Raycast | ClientKind::StreamDeck);
    let (icon, gives) = match request.kind {
        ClientKind::Raycast => (ConnectIcon::Raycast, strings::CONNECT_GIVES_RAYCAST),
        ClientKind::StreamDeck => (ConnectIcon::StreamDeck, strings::CONNECT_GIVES_STREAM_DECK),
        _ => (
            match super::clients::host_of(&request.name) {
                Some(super::state::AgentHost::ClaudeCode) => ConnectIcon::ClaudeCode,
                Some(super::state::AgentHost::Codex) => ConnectIcon::Codex,
                None => ConnectIcon::Other,
            },
            strings::CONNECT_GIVES_AGENT,
        ),
    };
    let app_began = app_began(model, enrollment_id);
    // Stream Deck's page has its own words for the set its kind is proposed; any other set reads
    // in the capability sentences every connect page uses, so the rows never say more or less than
    // the decision grants.
    let deck_words = request.kind == ClientKind::StreamDeck
        && overcoil_protocol::capabilities::proposed(ClientKind::StreamDeck)
            .is_ok_and(|set| set == decision.capabilities);
    let line = if request.kind == ClientKind::StreamDeck && !app_began {
        strings::CONNECT_STREAM_DECK_ASKED
    } else {
        gives
    };
    let (can, cannot): (Vec<String>, Vec<String>) = if deck_words {
        (
            strings::CONNECT_CAN_STREAM_DECK
                .iter()
                .map(|line| (*line).to_owned())
                .collect(),
            strings::CONNECT_CANNOT_STREAM_DECK
                .iter()
                .map(|line| (*line).to_owned())
                .collect(),
        )
    } else {
        (
            decision
                .capabilities
                .iter()
                .map(|capability| labels::capability_sentence_for(*capability, buttoned).to_owned())
                .collect(),
            strings::CONNECT_CANNOT
                .iter()
                .map(|line| (*line).to_owned())
                .collect(),
        )
    };
    Some(Parts {
        asked: asked(strings::connect_asked(&name), Some(&request.begun_at)),
        title: strings::connect_title(&name),
        body: DecisionBody::Connect {
            connect: ConnectPageView {
                icon,
                line: line.to_owned(),
                code: (!app_began).then(|| PairingCodeView {
                    line: strings::connect_check_code(&name),
                    code: request.pairing_code.clone(),
                }),
                can,
                cannot,
                agent_runs: super::clients::may_allow_runs(request).then(|| {
                    let on = super::clients::allows_runs(model, request);
                    AgentRunsSwitchView {
                        title: strings::AGENT_RUNS_TITLE.to_owned(),
                        detail: super::low_risk::agent_runs_detail(model, &name),
                        on,
                        enabled: true,
                        toggle: Action::SetConnectAgentRuns {
                            enrollment_id: request.enrollment_id.clone(),
                            on: !on,
                        },
                    }
                }),
            },
        },
        footer: strings::CONNECT_FOOTER.to_owned(),
        dismiss: strings::DECLINE,
        decide: Some((
            strings::CONNECT.to_owned(),
            super::clients::decision(model, request).map_or(true, |enroll| {
                Decision::EnrollClient(enroll).asks_presence(&model.presence)
            }),
        )),
        refusal: None,
        noted: false,
    })
}

/// Whether the app began this enrollment from a Connect press, so nothing else shows its pairing
/// code (`spec/design/core-screens.md`, Connect).
fn app_began(model: &Model, enrollment_id: &str) -> bool {
    [&model.setup_raycast, &model.setup_stream_deck]
        .into_iter()
        .flatten()
        .any(|begun| begun.enrollment_id == enrollment_id)
}

// A client's request.

fn text_of<'j>(decision: &'j Map<String, Json>, key: &str) -> Option<&'j str> {
    decision.get(key).and_then(Json::as_str)
}

/// The import a `secret_import` request holds, when it reads as one.
fn import_of(decision: &Map<String, Json>) -> Option<SecretImportDecision> {
    serde_json::from_value(Json::Object(decision.clone())).ok()
}

/// The last part of an import's file, which its title names.
fn file_name(import: &SecretImportDecision) -> &str {
    import.file.rsplit('/').next().unwrap_or(&import.file)
}

/// "Replaces the saved value", for a slot the store already holds.
fn replaces(model: &Model, slot: &str) -> Option<String> {
    model
        .decision
        .slots
        .as_ref()
        .filter(|slots| slots.iter().any(|saved| saved == slot))
        .map(|_| strings::SECRETS_REPLACES.to_owned())
}

/// An import's secrets: the file, then each entry by the name it is saved under, with the key it
/// comes from and its note: why it wasn't saved when `failures` names it, else whether it
/// replaces a saved value, before the person decides.
fn import_view(
    model: &Model,
    import: &SecretImportDecision,
    line: String,
    failures: &[SecretImportFailure],
) -> SecretsPageView {
    let done = !failures.is_empty();
    let rows = import
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let failed_entry = failures
                .iter()
                .find(|failure| failure.entry == index as u64);
            let failed = failed_entry.map(|failure| strings::secret_not_saved(failure.reason));
            let (note, tone) = match failed {
                Some(why) => (Some(why), Some(RowTone::Failing)),
                None if done => (None, None),
                None => {
                    let note = replaces(model, &entry.slot);
                    let tone = note.as_ref().map(|_| RowTone::Attention);
                    (note, tone)
                }
            };
            SecretsRowView {
                slot: entry.slot.clone(),
                key: Some(
                    entry
                        .key
                        .clone()
                        .unwrap_or_else(|| strings::SECRETS_WHOLE_FILE.to_owned()),
                ),
                key_code: entry.key.is_some(),
                note,
                note_tone: tone,
                saved: done.then_some(failed_entry.is_none()),
            }
        })
        .collect();
    SecretsPageView {
        line,
        from_label: strings::SECRETS_FROM.to_owned(),
        from: model.under_home(&import.file).into_owned(),
        from_code: true,
        saved_as_label: strings::SECRETS_SAVED_AS.to_owned(),
        copied_from_label: Some(strings::SECRETS_COPIED_FROM.to_owned()),
        rows,
        done,
    }
}

/// An import the person saved that left entries unsaved: what was saved, which weren't and
/// why, and one button that closes the page.
fn saved_import_parts(
    model: &Model,
    request: &PendingRequest,
    failures: &[SecretImportFailure],
) -> Option<Parts> {
    let import = import_of(&request.decision)?;
    let total = import.entries.len();
    let saved = total.saturating_sub(failures.len());
    let asker = labels::asker_label(&request.requester.name);
    Some(Parts {
        asked: asked(strings::request_asked(&asker), Some(&request.created_at)),
        title: strings::secret_import_saved_title(saved, total, file_name(&import)),
        body: DecisionBody::Secrets {
            secrets: import_view(
                model,
                &import,
                strings::secret_import_saved_line(failures.len(), saved),
                failures,
            ),
        },
        footer: strings::SECRETS_FOOTER.to_owned(),
        dismiss: strings::DONE,
        decide: None,
        refusal: None,
        noted: false,
    })
}

/// A request's title, from the decision it holds.
fn request_title(model: &Model, request: &PendingRequest) -> String {
    let decision = &request.decision;
    match request.kind {
        ClientRequestKind::GrantCapability if every_run(request) => {
            strings::EVERY_RUN_ACCESS_TITLE.to_owned()
        }
        ClientRequestKind::GrantCapability => {
            strings::access_title(&labels::client_label(&request.requester.name))
        }
        ClientRequestKind::ProfileSave => {
            strings::request_profile_save_title(text_of(decision, "name").unwrap_or_default())
        }
        ClientRequestKind::ProfileDelete => {
            strings::request_profile_delete_title(text_of(decision, "name").unwrap_or_default())
        }
        ClientRequestKind::Artifact => {
            let name = text_of(decision, "name").unwrap_or_default();
            if text_of(decision, "action") == Some("protect") {
                strings::request_artifact_protect_title(name)
            } else {
                strings::request_artifact_delete_title(name)
            }
        }
        ClientRequestKind::StateReset => {
            let command = text_of(decision, "command_id").unwrap_or_default();
            strings::request_state_reset_title(&model.title_for(command, command))
        }
        ClientRequestKind::RegisterRoot => strings::folder_request_title(
            &model.under_home(text_of(decision, "path").unwrap_or_default()),
        ),
        ClientRequestKind::Retention => match text_of(decision, "command_id") {
            Some(command) => {
                strings::retention_request_title_for(&model.title_for(command, command))
            }
            None => strings::RETENTION_REQUEST_TITLE.to_owned(),
        },
        ClientRequestKind::SecretImport => match import_of(decision) {
            Some(import) => strings::secret_import_title(import.entries.len(), file_name(&import)),
            None => String::new(),
        },
        ClientRequestKind::SecretAdd => strings::SECRET_TYPED_TITLE.to_owned(),
    }
}

/// The values a profile request holds: what it adds to `PATH`, passes and sets.
fn profile_facts(decision: &Map<String, Json>) -> Vec<FactRowView> {
    let profile = decision.get("profile").and_then(Json::as_object);
    let list = |key: &str| -> Vec<FactValueView> {
        profile
            .and_then(|profile| profile.get(key))
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .map(code)
            .collect()
    };
    let mut rows = Vec::new();
    let paths = list("path_prepend");
    if !paths.is_empty() {
        rows.push(row(strings::REQUEST_PROFILE_PATHS, paths));
    }
    let passes = list("pass");
    if !passes.is_empty() {
        rows.push(row(strings::REQUEST_PROFILE_PASSES, passes));
    }
    let sets: Vec<FactValueView> = profile
        .and_then(|profile| profile.get("set"))
        .and_then(Json::as_object)
        .into_iter()
        .flatten()
        .map(|(name, value)| code(format!("{name}={}", value.as_str().unwrap_or_default())))
        .collect();
    if !sets.is_empty() {
        rows.push(row(strings::REQUEST_PROFILE_SETS, sets));
    }
    rows
}

/// A retention request's limits, each it sets.
fn retention_facts(decision: &Map<String, Json>) -> Vec<FactRowView> {
    let number = |key: &str| decision.get(key).and_then(Json::as_u64);
    let mut rows = Vec::new();
    if let Some(count) = number("run_max_count") {
        rows.push(row(
            strings::RETENTION_RUNS_KEPT,
            vec![fact(strings::last_runs(count))],
        ));
    }
    if let Some(ms) = number("run_max_age_ms") {
        rows.push(row(
            strings::RETENTION_KEPT_FOR,
            vec![fact(strings::kept_duration(ms))],
        ));
    }
    if let Some(bytes) = number("run_max_output_bytes") {
        rows.push(row(
            strings::RETENTION_OUTPUT,
            vec![fact(strings::byte_size(bytes))],
        ));
    }
    if let Some(ms) = number("artifact_max_age_ms") {
        rows.push(row(
            strings::RETENTION_FILES_FOR,
            vec![fact(strings::kept_duration(ms))],
        ));
    }
    if let Some(bytes) = number("artifact_budget_bytes") {
        rows.push(row(
            strings::RETENTION_FILES_SPACE,
            vec![fact(strings::byte_size(bytes))],
        ));
    }
    if decision.get("metadata_only").and_then(Json::as_bool) == Some(true) {
        rows.push(row(
            strings::RETENTION_DETAILS_ONLY,
            vec![fact(strings::RETENTION_DETAILS_ONLY_LINE)],
        ));
    }
    rows
}

fn settings_page<'m>(
    model: &'m Model,
    page_id: &str,
) -> Option<&'m overcoil_protocol::decisions::SettingsPage> {
    model
        .decision
        .settings
        .iter()
        .find(|page| page.page_id == page_id)
}

/// A safety value as the settings file writes it: a list as its items joined by commas, or
/// "none" when it holds none, as a folder not yet added has no path.
fn setting_words(value: &Json) -> String {
    match value {
        Json::Null => strings::SETTINGS_NONE.to_owned(),
        Json::String(text) => text.clone(),
        Json::Array(items) if items.is_empty() => strings::SETTINGS_NONE.to_owned(),
        Json::Array(items) => items
            .iter()
            .map(setting_words)
            .collect::<Vec<_>>()
            .join(strings::LIST_SEPARATOR),
        other => other.to_string(),
    }
}

/// Where a change applies, in words: everywhere, or for one command by its title, one folder,
/// client or schedule.
fn setting_scope_words(model: &Model, scope: &SettingScope) -> String {
    match scope {
        SettingScope::Global => strings::SETTINGS_EVERYWHERE.to_owned(),
        SettingScope::Command { name } => {
            strings::settings_for(&model.command(name).map_or_else(|| name.clone(), title_of))
        }
        SettingScope::Folder { name } => strings::settings_for_folder(name),
        SettingScope::Client { name } => strings::settings_for(&labels::client_label(name)),
        SettingScope::Schedule { name } => strings::settings_for_schedule(name),
    }
}

/// One change of a settings page: its scope and badge, the key, the values in force and asked
/// for, what the key does, and what a looser value of an approval or presence key, or a stricter
/// one that deletes or cuts off, reaches beyond it.
fn setting_row(model: &Model, change: &PendingSetting) -> SettingRowView {
    let key = overcoil_protocol::settings::catalogue().key(&change.key);
    let looser = change.direction == SettingDirection::Looser;
    let warning = if change.reaches_new_commands {
        Some(strings::SETTINGS_REACHES_NEW)
    } else if !looser && key.is_some_and(|key| key.tighten_needs_presence) {
        Some(strings::SETTINGS_REMOVES)
    } else {
        None
    };
    SettingRowView {
        scope: setting_scope_words(model, &change.scope),
        badge: if looser {
            strings::SETTINGS_LOOSER
        } else {
            strings::SETTINGS_STRICTER
        }
        .to_owned(),
        looser,
        key: change.key.clone(),
        from_to: strings::settings_from_to(
            &setting_words(&change.in_force),
            &setting_words(&change.asked),
        ),
        what: key.map(|key| key.comment.what.clone()),
        warning: warning.map(str::to_owned),
    }
}

/// The updater's failure page (`spec/design/core-screens.md`, updates): when the check ran, the
/// heading, the reason's whole line, the installed version and the release it tried, and Done.
fn update_parts(model: &Model) -> Option<Parts> {
    let failure = super::updates::failure(model)?;
    let view = super::updates::failure_view(model)?;
    let versions = super::updates::versions(model)
        .into_iter()
        .map(|(label, value)| FactRowView {
            label,
            values: vec![fact(value)],
            icon: None,
        })
        .collect();
    Some(Parts {
        asked: vec![time(&failure.at, TimeStyle::DayAndClock)],
        title: view.title,
        body: DecisionBody::Update {
            update: super::state::UpdatePageView {
                line: view.line,
                versions,
            },
        },
        footer: strings::UPDATE_FOOTER.to_owned(),
        dismiss: strings::DONE,
        decide: None,
        refusal: None,
        noted: false,
    })
}

/// The settings file's problems page (`spec/design/core-screens.md`, the settings file's
/// problems): the file and when it was read, the heading, a row for each problem, and Done,
/// which decides nothing. Its footer holds Open file and Fix with, which the body carries.
fn settings_problems_parts(model: &Model) -> Option<Parts> {
    let (title, problems) = super::settings_problems::page(model)?;
    Some(Parts {
        asked: super::settings_problems::asked(model),
        title,
        body: DecisionBody::SettingsProblems { problems },
        footer: String::new(),
        dismiss: strings::DONE,
        decide: None,
        refusal: None,
        noted: false,
    })
}

/// A page of safety values the settings file asks for (`spec/design/core-screens.md`, safety
/// settings): its heading, the panel of changes, and the footer every page has.
fn settings_parts(model: &Model, page_id: &str) -> Option<Parts> {
    let page = settings_page(model, page_id)?;
    let count = page.changes.len();
    Some(Parts {
        asked: asked(strings::SETTINGS_ASKED.to_owned(), Some(&page.read_at)),
        title: strings::settings_title(count),
        body: DecisionBody::Settings {
            settings: SettingsPageView {
                line: strings::SETTINGS_LINE.to_owned(),
                changes_label: strings::SETTINGS_CHANGES.to_owned(),
                rows: page
                    .changes
                    .iter()
                    .map(|change| setting_row(model, change))
                    .collect(),
            },
        },
        footer: strings::SETTINGS_FOOTER.to_owned(),
        dismiss: strings::DECLINE,
        decide: Some((strings::settings_decide(count), true)),
        refusal: None,
        noted: false,
    })
}

fn request_parts(model: &Model, request_id: &str) -> Option<Parts> {
    if let Some((saved, failures)) = model
        .decision
        .saved_import
        .as_ref()
        .filter(|(saved, _)| saved.request_id == request_id)
    {
        return saved_import_parts(model, saved, failures);
    }
    let request = request(model, request_id)?;
    let client = labels::client_label(&request.requester.name);
    let decision = &request.decision;
    let title = request_title(model, request);
    let asker = labels::asker_label(&request.requester.name);
    let asked = asked(strings::request_asked(&asker), Some(&request.created_at));
    let touch_id = RequestAnswer {
        request_id: request.request_id.clone(),
        kind: request.kind,
        decision: decision.clone(),
        root_id: None,
    }
    .asks_presence(&model.presence);
    let (body, footer, decide) = match request.kind {
        ClientRequestKind::SecretImport => {
            let import = import_of(decision)?;
            let one = import.entries.len() == 1;
            (
                DecisionBody::Secrets {
                    secrets: import_view(
                        model,
                        &import,
                        match super::low_risk::for_secrets(model) {
                            Asks::Nothing => {
                                strings::secret_import_line(&asker, import.entries.len())
                            }
                            Asks::Access => {
                                strings::secret_import_line_asking(&asker, import.entries.len())
                            }
                            Asks::Chosen => {
                                strings::secret_import_line_chosen(&asker, import.entries.len())
                            }
                        },
                        &[],
                    ),
                },
                if one {
                    strings::SECRET_SAVE_FOOTER
                } else {
                    strings::SECRETS_FOOTER
                },
                if one {
                    strings::SAVE_SECRET
                } else {
                    strings::SAVE_SECRETS
                },
            )
        }
        ClientRequestKind::SecretAdd => {
            let slot = text_of(decision, "slot")?;
            (
                DecisionBody::Secrets {
                    secrets: SecretsPageView {
                        line: match super::low_risk::for_secrets(model) {
                            Asks::Nothing => strings::SECRET_TYPED_LINE,
                            Asks::Access => strings::SECRET_TYPED_LINE_ASKING,
                            Asks::Chosen => strings::SECRET_TYPED_LINE_CHOSEN,
                        }
                        .to_owned(),
                        from_label: strings::SECRETS_FROM.to_owned(),
                        from: strings::SECRET_TYPED_FROM.to_owned(),
                        from_code: false,
                        saved_as_label: strings::SECRETS_SAVED_AS.to_owned(),
                        copied_from_label: None,
                        rows: vec![SecretsRowView {
                            slot: slot.to_owned(),
                            key: None,
                            key_code: false,
                            note: replaces(model, slot),
                            note_tone: replaces(model, slot).map(|_| RowTone::Attention),
                            saved: None,
                        }],
                        done: false,
                    },
                },
                strings::SECRET_SAVE_FOOTER,
                strings::SAVE_SECRET,
            )
        }
        ClientRequestKind::GrantCapability if every_run(request) => (
            DecisionBody::Access {
                access: super::state::CanCannotView {
                    line: Some(strings::EVERY_RUN_ACCESS_LINE.to_owned()),
                    can: strings::EVERY_RUN_ACCESS_CAN
                        .iter()
                        .map(|line| (*line).to_owned())
                        .collect(),
                    cannot: strings::EVERY_RUN_ACCESS_CANNOT
                        .iter()
                        .map(|line| (*line).to_owned())
                        .collect(),
                },
            },
            strings::ACCESS_FOOTER,
            strings::ALLOW,
        ),
        ClientRequestKind::GrantCapability => (
            DecisionBody::Access {
                access: super::state::CanCannotView {
                    line: Some(strings::access_line(&client)),
                    can: vec![strings::ACCESS_CAN.to_owned()],
                    cannot: strings::ACCESS_CANNOT
                        .iter()
                        .map(|line| (*line).to_owned())
                        .collect(),
                },
            },
            strings::ACCESS_FOOTER,
            strings::ALLOW,
        ),
        ClientRequestKind::ProfileSave | ClientRequestKind::ProfileDelete => {
            let name = text_of(decision, "name").unwrap_or_default();
            let mut facts = if request.kind == ClientRequestKind::ProfileSave {
                profile_facts(decision)
            } else {
                Vec::new()
            };
            let users: Vec<FactValueView> = model
                .commands
                .iter()
                .filter(|entry| {
                    entry.core.approval.as_ref().is_some_and(|approval| {
                        approval.profiles.iter().any(|profile| profile.name == name)
                    })
                })
                .map(|entry| fact(title_of(entry)))
                .collect();
            if !users.is_empty() {
                facts.push(row(strings::REQUEST_PROFILE_USED_BY, users));
            }
            (
                DecisionBody::Request {
                    request: RequestPageView {
                        line: None,
                        facts_label: None,
                        facts,
                    },
                },
                if model.presence.asks(PresenceDecision::ApproveVersion) {
                    strings::REQUEST_PROFILE_FOOTER
                } else {
                    strings::REQUEST_PROFILE_FOOTER_APPROVAL
                },
                if request.kind == ClientRequestKind::ProfileSave {
                    strings::SAVE
                } else {
                    strings::DELETE
                },
            )
        }
        ClientRequestKind::Artifact => {
            let run_id = text_of(decision, "run_id").unwrap_or_default();
            let protect = text_of(decision, "action") == Some("protect");
            let run = model
                .person
                .runs
                .get(run_id)
                .map(|run| (model.summary_title(&run.command), run.started_at.clone()));
            let line = run.map(|(command, started)| {
                let mut parts = vec![words(strings::artifact_from_run(&command))];
                if let Some(started) = started {
                    parts.push(time(&started, TimeStyle::DayAndClock));
                }
                parts
            });
            (
                DecisionBody::Request {
                    request: RequestPageView {
                        facts_label: None,
                        line,
                        facts: Vec::new(),
                    },
                },
                if protect {
                    strings::ARTIFACT_PROTECT_FOOTER
                } else {
                    strings::ARTIFACT_DELETE_FOOTER
                },
                if protect {
                    strings::KEEP
                } else {
                    strings::DELETE
                },
            )
        }
        ClientRequestKind::StateReset => (
            DecisionBody::Request {
                request: RequestPageView {
                    facts_label: None,
                    line: Some(vec![words(strings::STATE_RESET_LINE)]),
                    facts: Vec::new(),
                },
            },
            strings::STATE_RESET_FOOTER,
            strings::EMPTY_STATE,
        ),
        ClientRequestKind::RegisterRoot => {
            let path = model
                .under_home(text_of(decision, "path").unwrap_or_default())
                .into_owned();
            let line = if super::low_risk::any_ask(model) {
                strings::FOLDER_REQUEST_LINE_CHOSEN
            } else {
                strings::FOLDER_REQUEST_LINE
            };
            let mut folder = code(path);
            if decision.get("create").and_then(Json::as_bool) == Some(true) {
                folder.note = Some(strings::FOLDER_CREATES_IT.to_owned());
                folder.note_tone = Some(RowTone::Neutral);
            }
            (
                DecisionBody::Request {
                    request: RequestPageView {
                        facts_label: None,
                        line: Some(vec![words(line)]),
                        facts: vec![
                            marked(FactIcon::Folder, strings::FACT_FOLDER, vec![folder]),
                            marked(
                                FactIcon::Name,
                                strings::FACT_NAME,
                                vec![fact(text_of(decision, "name").unwrap_or_default())],
                            ),
                        ],
                    },
                },
                strings::FOLDER_REQUEST_FOOTER,
                strings::ADD_FOLDER_DECIDE,
            )
        }
        ClientRequestKind::Retention => (
            DecisionBody::Request {
                request: RequestPageView {
                    facts_label: Some(strings::RETENTION_NEW_LIMITS.to_owned()),
                    line: Some(vec![words(strings::RETENTION_REQUEST_LINE)]),
                    facts: retention_facts(decision),
                },
            },
            strings::RETENTION_REQUEST_FOOTER,
            strings::KEEP_LESS_DECIDE,
        ),
    };
    Some(Parts {
        asked,
        title,
        body,
        footer: footer.to_owned(),
        dismiss: strings::DECLINE,
        decide: Some((decide.to_owned(), touch_id)),
        refusal: None,
        noted: true,
    })
}

/// Whether something new waiting opens the window without the person's click: the settings
/// file's `app.decision_window_opens_itself`, or always while `menu_bar.show` is false, since
/// nothing else would show that something waits (`spec/storage/settings-file.md`). Before the
/// first read of the runtime's status, the defaults: it doesn't.
fn opens_itself(model: &Model) -> bool {
    let (app, menu_bar) = model
        .runtime
        .as_ref()
        .map(|runtime| (runtime.settings.app, runtime.settings.menu_bar))
        .unwrap_or_default();
    app.decision_window_opens_itself || !menu_bar.show
}

// The actions.

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Reads what the window's pages need beyond the command list: the clients' requests, the saved
    /// secret names and what each waiting command's file names, a flow's children among it; then
    /// opens the window at the first new page in the window's order, when one joined, the
    /// settings file lets the window open by itself and the person isn't in the middle of
    /// another.
    pub(super) fn read_decisions(&mut self) -> Result<(), ActionError> {
        self.model.decision.requests = match self.channel.pending_requests() {
            Ok(requests) => requests.into_iter().filter(has_page).collect(),
            Err(ChannelError::Refused(error)) if error.code == "unknown_operation" => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        self.model.decision.settings = match self.channel.pending_settings() {
            Ok(pages) => pages,
            Err(ChannelError::Refused(error)) if error.code == "unknown_operation" => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let waiting: Vec<(String, String)> = self
            .model
            .commands
            .iter()
            .filter(|entry| command_waits(entry))
            .filter_map(|entry| {
                Some((
                    entry.core.id.clone()?,
                    entry.core.full_file_revision.clone()?,
                ))
            })
            .collect();
        // A secret a client asked to save says when it replaces a saved one.
        let saving = self.model.decision.requests.iter().any(|request| {
            matches!(
                request.kind,
                ClientRequestKind::SecretImport | ClientRequestKind::SecretAdd
            )
        });
        if !waiting.is_empty() || saving || self.model.decision.slots.is_some() {
            self.model.decision.slots = self
                .list_secret_slots()?
                .map(|entries| entries.into_iter().map(|entry| entry.slot).collect());
        }
        let mut files = BTreeMap::new();
        for (id, revision) in waiting {
            let known = self
                .model
                .decision
                .files
                .get(&id)
                .filter(|file| {
                    file.full_file_revision == revision
                        && file
                            .flows
                            .iter()
                            .all(|(flow, read)| self.file_revision(flow).as_ref() == Some(read))
                })
                .cloned();
            let file = match known {
                Some(file) => file,
                None => match ops::command_show(&mut self.client, &id) {
                    Ok(show) => {
                        let (children, flows) = self.read_flow_children(&show)?;
                        CommandFile {
                            full_file_revision: revision,
                            secrets: secret_references(&show)
                                .into_iter()
                                .map(|(slot, _)| slot)
                                .collect(),
                            children,
                            flows,
                        }
                    }
                    Err(ClientError::Refused(_)) => continue,
                    Err(error) => return Err(error.into()),
                },
            };
            files.insert(id, file);
        }
        self.model.decision.files = files;
        self.notice_new_pages()?;
        self.follow_page()
    }

    /// Opens the window at the first page, in the window's order, no listing named before, when
    /// the settings file lets it open by itself (`opens_itself`), unless the person is in the
    /// middle of a page: its dialog up, its decision on its way or its note being written. Every
    /// page listed counts as seen either way, so turning the setting on later opens nothing that
    /// already waited.
    fn notice_new_pages(&mut self) -> Result<(), ActionError> {
        let pages = pages(&self.model);
        let fresh = pages
            .iter()
            .find(|page| !self.model.decision.known.contains(*page))
            .cloned();
        self.model.decision.known.extend(pages);
        let Some(fresh) = fresh else {
            return Ok(());
        };
        // An open window shows its pages whatever the setting says; only opening it waits for
        // the person.
        if !self.model.decision.open && !opens_itself(&self.model) {
            return Ok(());
        }
        let decision = &self.model.decision;
        let busy = decision.open
            && (decision.note.is_some()
                || matches!(
                    decision.stage,
                    ApprovalStage::Authenticating | ApprovalStage::Sending
                ));
        if busy {
            return Ok(());
        }
        if !decision.open || decision.at.is_none() {
            self.model.decision.open = true;
            self.show_page(fresh)?;
        }
        Ok(())
    }

    /// Keeps the page shown in step with what waits: a page that no longer waits gives way to
    /// the next one, or closes the window when it was the last, and the command page's facts are
    /// read again when its file changed.
    fn follow_page(&mut self) -> Result<(), ActionError> {
        if !self.model.decision.open {
            return Ok(());
        }
        let pages = pages(&self.model);
        let at = self.model.decision.at.clone();
        match at {
            // A flow's clean-up stays while a clean-up step is left, which `read_windows`
            // follows once it has read the flow's run again.
            Some(DecisionPage::Cleanup { .. }) => Ok(()),
            Some(at) if pages.contains(&at) => {
                if let DecisionPage::Command { command_id } = &at {
                    let stale = self.model.decision.review.as_ref().is_none_or(|review| {
                        review.show.core.full_file_revision
                            != self
                                .model
                                .command(command_id)
                                .and_then(|entry| entry.core.full_file_revision.clone())
                    });
                    if stale && self.model.decision.pressed.is_none() {
                        self.load_page()?;
                    }
                }
                Ok(())
            }
            // A run page that ended stays to say why until the person moves on, and so does an
            // import that left entries unsaved.
            Some(DecisionPage::Run { run_id })
                if self
                    .model
                    .decision
                    .ended
                    .as_ref()
                    .is_some_and(|(ended, _)| ended.run_id == run_id) =>
            {
                Ok(())
            }
            Some(DecisionPage::Request { request_id })
                if self
                    .model
                    .decision
                    .saved_import
                    .as_ref()
                    .is_some_and(|(saved, _)| saved.request_id == request_id) =>
            {
                Ok(())
            }
            _ => match pages.first().cloned() {
                Some(next) => self.show_page(next),
                None => {
                    self.model.decision.at = None;
                    self.clear_page();
                    self.close_emptied_decisions();
                    Ok(())
                }
            },
        }
    }

    /// Forgets what the last page pressed and read.
    fn clear_page(&mut self) {
        let decision = &mut self.model.decision;
        decision.review = None;
        decision.shown = None;
        decision.steps = None;
        decision.step_summaries.clear();
        decision.pressed = None;
        decision.challenge = None;
        decision.value_wait = None;
        decision.stage = ApprovalStage::Deciding;
        decision.refused = None;
        decision.offer_behind = None;
        decision.run_both = false;
        decision.note = None;
        decision.code_shown = false;
    }

    /// Shows a page and reads what it needs.
    fn show_page(&mut self, page: DecisionPage) -> Result<(), ActionError> {
        self.clear_page();
        self.model.decision.ended = None;
        self.model.decision.saved_import = None;
        self.model.decision.at = Some(page);
        self.load_page()
    }

    /// Reads what the page shown needs: a command's review, a run's command's declarations, a
    /// waiting step's flow's rows, or the recovery's and re-approval's sheets.
    fn load_page(&mut self) -> Result<(), ActionError> {
        let Some(at) = self.model.decision.at.clone() else {
            return Ok(());
        };
        match at {
            DecisionPage::Command { command_id } => {
                let mut review = self.load_review(&command_id)?;
                let setting = run_setting(&review);
                let (policy, _) = recorded(setting)?;
                review.policy = policy;
                review.scope = super::state::ScopeChoice::AnyInputs;
                for grant in &mut review.grants {
                    grant.granted = true;
                }
                // The review reads the forecast of the flows the tap could re-acknowledge, over the
                // page's own review.
                let mut slot = Some(review);
                std::mem::swap(&mut self.model.review, &mut slot);
                let forecast = self.read_forecast();
                std::mem::swap(&mut self.model.review, &mut slot);
                self.model.decision.review = slot.map(Box::new);
                forecast
            }
            DecisionPage::Run { run_id } => {
                let command = self
                    .model
                    .pending
                    .iter()
                    .find(|run| run.run_id == run_id)
                    .map(|run| run.command.id.clone());
                if let Some(command) = command {
                    self.model.decision.shown =
                        ops::served(ops::command_show(&mut self.client, &command)).or_else(
                            |error| match error {
                                ClientError::Refused(_) => Ok(None),
                                other => Err(other),
                            },
                        )?;
                }
                Ok(())
            }
            DecisionPage::Step { run_id, .. } => {
                self.model.decision.steps = ops::served(ops::run_steps(&mut self.client, &run_id))
                    .or_else(|error| match error {
                        ClientError::Refused(_) => Ok(None),
                        other => Err(other),
                    })?;
                // Each settled step whose routine reported says its summary on its row.
                let reported: Vec<String> = self
                    .model
                    .decision
                    .steps
                    .iter()
                    .flatten()
                    .filter(|row| row.lane == StepLane::Settled && row.task_status.is_some())
                    .filter_map(|row| row.run_id.clone())
                    .collect();
                let mut summaries = BTreeMap::new();
                for run_id in reported {
                    let summary = match ops::served(ops::result_get(&mut self.client, &run_id)) {
                        Ok(served) => served
                            .and_then(|got| got.result)
                            .and_then(|result| super::result::summary(&result)),
                        Err(ClientError::Refused(_)) => None,
                        Err(error) => return Err(error.into()),
                    };
                    summaries.insert(run_id, summary);
                }
                self.model.decision.step_summaries = summaries;
                Ok(())
            }
            DecisionPage::Recovery => {
                if self.model.recovery.is_none() {
                    self.perform(Action::OpenRecovery)?;
                }
                Ok(())
            }
            DecisionPage::Reapproval => {
                if self.model.reapproval.is_none() {
                    self.perform(Action::OpenReapproval)?;
                }
                Ok(())
            }
            // A flow's clean-up reads what the menu read of the flow's run.
            DecisionPage::Secret { .. }
            | DecisionPage::Offer { .. }
            | DecisionPage::Connect { .. }
            | DecisionPage::Request { .. }
            | DecisionPage::Settings { .. }
            | DecisionPage::Update
            | DecisionPage::SettingsProblems
            | DecisionPage::Cleanup { .. } => Ok(()),
        }
    }

    /// Opens the window, at the page given or the first one waiting. With nothing waiting it
    /// stays closed, and an open one closes, since the window never shows nothing.
    pub(super) fn open_decisions(&mut self, page: Option<DecisionPage>) -> Result<(), ActionError> {
        if let Some(DecisionPage::Cleanup { run_id }) = &page {
            return self.open_cleanup(run_id);
        }
        let pages = pages(&self.model);
        let page = match page {
            Some(page) if pages.contains(&page) => Some(page),
            Some(page) => return Err(ActionError::UnknownDecision(format!("{page:?}"))),
            None => self
                .model
                .decision
                .at
                .clone()
                .filter(|at| pages.contains(at))
                .or_else(|| pages.first().cloned()),
        };
        let Some(page) = page else {
            self.close_emptied_decisions();
            return Ok(());
        };
        self.model.decision.open = true;
        self.model.decision.known.extend(pages);
        if self.model.decision.at.as_ref() == Some(&page) {
            return Ok(());
        }
        self.show_page(page)
    }

    /// Opens the window at a waiting run the person opened themselves, from its Needs you row or
    /// a link to it, and presses its Run at once when Run takes Touch ID: the dialog comes up
    /// over the page, which stays to answer a cancel or a failure. A window the core opens by
    /// itself, the pager and a run that runs automatically ask for nothing until Run is pressed.
    /// No dialog is raised while another decision's is up, so that dialog's answer can only
    /// reach its own decision.
    pub(super) fn open_run_page(&mut self, page: DecisionPage) -> Result<(), ActionError> {
        let busy = self.presence_waiting()
            || (self.model.decision.open
                && matches!(
                    self.model.decision.stage,
                    ApprovalStage::Authenticating | ApprovalStage::Sending
                ));
        self.open_decisions(Some(page.clone()))?;
        let DecisionPage::Run { run_id } = &page else {
            return Ok(());
        };
        let decision = &self.model.decision;
        let asks = decision.at.as_ref() == Some(&page)
            && decision.stage != ApprovalStage::Authenticating
            && decision.stage != ApprovalStage::Sending
            && self
                .model
                .pending
                .iter()
                .any(|run| &run.run_id == run_id && asks_touch_id(run));
        if busy || !asks {
            return Ok(());
        }
        self.decide()
    }

    /// Closes the window; every page stays waiting.
    pub(super) fn close_decisions(&mut self) -> Result<(), ActionError> {
        // A secret's save that waits for the field's value is dropped with its assertion; a
        // decision already on its way is not.
        if self.model.decision.stage == ApprovalStage::Sending
            && self.model.decision.value_wait.is_none()
        {
            return Err(ActionError::ApprovalInProgress);
        }
        self.model.decision.open = false;
        self.model.decision.at = None;
        self.model.decision.ended = None;
        self.model.decision.saved_import = None;
        self.clear_page();
        // Only this closes the window in the shell, even when it was closed already, so a window
        // the shell still shows always closes with its close button.
        self.model.effects.push(Effect::CloseWindow {
            window: AppWindow::Decisions,
        });
        Ok(())
    }

    /// Closes the window once nothing waits in it (`spec/design/visual-system.md`, the windows):
    /// the one window that closes without the person, whichever way its last page went, decided
    /// in it or elsewhere, by Touch ID, or resolved or expired by the runtime. A flow's clean-up
    /// is no page of Needs you and leaves through `follow_cleanup`, and a decision on its way
    /// finishes first. Every action's snapshot passes through here, so no path leaves the window
    /// open with nothing in it.
    pub(super) fn close_emptied_decisions(&mut self) {
        let decision = &self.model.decision;
        if !decision.open
            || matches!(decision.at, Some(DecisionPage::Cleanup { .. }))
            || (decision.stage == ApprovalStage::Sending && decision.value_wait.is_none())
            || !pages(&self.model).is_empty()
        {
            return;
        }
        self.model.decision.open = false;
        self.model.decision.at = None;
        self.model.decision.ended = None;
        self.model.decision.saved_import = None;
        self.clear_page();
        self.model.effects.push(Effect::CloseWindow {
            window: AppWindow::Decisions,
        });
    }

    /// Leaves the page shown for the next page waiting, or closes the window when none waits.
    fn leave_page(&mut self) -> Result<(), ActionError> {
        self.model.decision.at = None;
        self.model.decision.ended = None;
        self.model.decision.saved_import = None;
        self.clear_page();
        self.follow_page()
    }

    /// Shows another page, from the pager.
    pub(super) fn show_decision(&mut self, page: DecisionPage) -> Result<(), ActionError> {
        self.page_idle()?;
        if !pages(&self.model).contains(&page) {
            return Err(ActionError::UnknownDecision(format!("{page:?}")));
        }
        self.show_page(page)
    }

    /// The page shown, while the person can act on it.
    fn page_idle(&self) -> Result<DecisionPage, ActionError> {
        let decision = &self.model.decision;
        if !decision.open {
            return Err(ActionError::NoDecisionOpen);
        }
        if matches!(
            decision.stage,
            ApprovalStage::Authenticating | ApprovalStage::Sending
        ) {
            return Err(ActionError::ApprovalInProgress);
        }
        decision.at.clone().ok_or(ActionError::NoDecisionOpen)
    }

    /// The page's decision, as its button presses it. A decision the page can't build asks for
    /// no Touch ID and leaves the page refused, with the sentence that says why, so the press
    /// never passes unanswered.
    pub(super) fn decide(&mut self) -> Result<(), ActionError> {
        self.model.decision.run_both = false;
        self.press_page()
    }

    /// Run both on an offer whose command is already running: the offer is pressed as Run presses
    /// it, and taken once its command is allowed several runs ([`Self::take_page_offer`]), so a
    /// Touch ID the person cancels changes nothing.
    pub(super) fn run_offer_both(&mut self) -> Result<(), ActionError> {
        if !matches!(self.page_idle()?, DecisionPage::Offer { .. }) {
            return Err(ActionError::NoDecisionOpen);
        }
        self.model.decision.run_both = true;
        self.press_page()
    }

    fn press_page(&mut self) -> Result<(), ActionError> {
        let page = self.page_idle()?;
        let flow_decision = match &page {
            DecisionPage::Step {
                run_id,
                step,
                items,
            } => Some(Decision::AnswerWait(step_answer(
                run_id,
                step,
                items,
                WaitAnswer::Open,
            ))),
            DecisionPage::Offer { offer_id } => {
                if offer_sensitive(&self.model, offer_id) {
                    return self.open_offer(offer_id);
                }
                Some(Decision::TakeOffer(TakeOfferChoice {
                    offer_id: offer_id.clone(),
                }))
            }
            DecisionPage::Cleanup { run_id } => Some(Decision::SkipCleanup(SkipCleanupDecision {
                run_id: run_id.clone(),
            })),
            DecisionPage::Recovery | DecisionPage::Reapproval => {
                return Err(ActionError::NoDecisionOpen);
            }
            _ => None,
        };
        // A flow's decisions take presence only when the settings file asks it; without it they
        // go at once, as they always did.
        if let Some(decision) = flow_decision {
            if !decision.asks_presence(&self.model.presence) {
                return self.send_flow_decision(decision, None);
            }
            self.model.decision.pressed = Some(decision.clone());
            return self.challenge_page(&decision, strings::DECISION_PRESENCE_REASON.to_owned());
        }
        let decision = match self.page_decision(&page) {
            Ok(decision) => decision,
            Err(error) => {
                let message = match (&page, self.model.decision.review.as_deref()) {
                    (DecisionPage::Command { .. }, Some(review)) => {
                        undecidable(&self.model, review)
                    }
                    _ => None,
                }
                .unwrap_or_else(|| strings::DECISION_INCOMPLETE.to_owned());
                self.model.decision.pressed = None;
                self.model.decision.stage = ApprovalStage::Failed {
                    cause: FailureCause::NoChallenge,
                    message,
                };
                return Err(error);
            }
        };
        let touch_id = match (&decision, &page) {
            (Decision::ConfirmRun(_), DecisionPage::Run { run_id }) => self
                .model
                .pending
                .iter()
                .find(|run| &run.run_id == run_id)
                .is_none_or(asks_touch_id),
            _ => decision.asks_presence(&self.model.presence),
        };
        self.model.decision.refused = None;
        self.model.decision.pressed = Some(decision.clone());
        if !touch_id {
            return self.send_page(None);
        }
        // A run's dialog names its command, so the person sees which run their touch confirms.
        let reason = match &decision {
            Decision::ConfirmRun(choice) => self
                .model
                .pending
                .iter()
                .find(|run| run.run_id == choice.run_id)
                .map(|run| strings::run_presence_reason(&self.model.summary_title(&run.command))),
            _ => None,
        }
        .unwrap_or_else(|| strings::DECISION_PRESENCE_REASON.to_owned());
        self.challenge_page(&decision, reason)
    }

    /// Asks for the challenge that binds the page's pressed decision and then the person's
    /// presence, with `reason` in the dialog. A refused challenge leaves the page refused.
    fn challenge_page(&mut self, decision: &Decision, reason: String) -> Result<(), ActionError> {
        match self.channel.challenge(decision) {
            Ok(challenge) => {
                // A folder's registration carries back the root ID its challenge drew.
                if let Some(Decision::AnswerRequest(answer)) = self.model.decision.pressed.as_mut()
                {
                    answer.root_id = challenge
                        .payload
                        .as_ref()
                        .and_then(|payload| payload.get("root_id"))
                        .and_then(Json::as_str)
                        .map(str::to_owned);
                }
                let seconds =
                    super::presence::dialog_seconds(&challenge.challenge, self.config.clock.now());
                self.model.decision.challenge = Some(challenge.challenge);
                self.model.decision.stage = ApprovalStage::Authenticating;
                self.ask_presence(super::waits::PresenceAsker::Decision, reason, seconds);
                Ok(())
            }
            Err(error) => {
                self.model.decision.pressed = None;
                self.model.decision.stage =
                    self.refused_stage(decision, &error, FailureCause::NoChallenge);
                Err(error.into())
            }
        }
    }

    /// What a refusal of a pressed decision leaves the page saying: the box for the runtime's
    /// refusal of a version's approval, which takes the footer's failure line's place, and the
    /// footer's sentence for anything else, a presence refusal included.
    fn refused_stage(
        &mut self,
        decision: &Decision,
        error: &ChannelError,
        cause: FailureCause,
    ) -> ApprovalStage {
        if let (Decision::Admission(_), ChannelError::Refused(refusal)) = (decision, error)
            && !super::refusals::said_by_presence(refusal)
        {
            self.model.decision.refused = Some(refusal.clone());
            return ApprovalStage::Deciding;
        }
        ApprovalStage::Failed {
            cause,
            message: super::error::refusal_text(error),
        }
    }

    /// The decision a page that sends one presses: a version's approval, a secret's save, a
    /// run's confirmation, a connection or a request's answer.
    fn page_decision(&self, page: &DecisionPage) -> Result<Decision, ActionError> {
        Ok(match page {
            DecisionPage::Command { .. } => {
                let review = self
                    .model
                    .decision
                    .review
                    .as_deref()
                    .ok_or(ActionError::NoDecisionOpen)?;
                Decision::Admission(admission(&self.model, review)?)
            }
            DecisionPage::Secret { name } => Decision::SecretSet(SecretSlot { slot: name.clone() }),
            DecisionPage::Run { run_id } => {
                let run = self
                    .model
                    .pending
                    .iter()
                    .find(|run| &run.run_id == run_id)
                    .ok_or(ActionError::NoDecisionOpen)?;
                Decision::ConfirmRun(ConfirmRunChoice {
                    run_id: run.run_id.clone(),
                    invocation_fingerprint: run.invocation_fingerprint.clone(),
                })
            }
            DecisionPage::Connect { enrollment_id } => {
                let request =
                    enrollment(&self.model, enrollment_id).ok_or(ActionError::NoDecisionOpen)?;
                Decision::EnrollClient(super::clients::decision(&self.model, request)?)
            }
            DecisionPage::Request { request_id } => {
                let request =
                    request(&self.model, request_id).ok_or(ActionError::NoDecisionOpen)?;
                Decision::AnswerRequest(RequestAnswer {
                    request_id: request.request_id.clone(),
                    kind: request.kind,
                    decision: request.decision.clone(),
                    root_id: None,
                })
            }
            DecisionPage::Settings { page_id } => {
                let page =
                    settings_page(&self.model, page_id).ok_or(ActionError::NoDecisionOpen)?;
                Decision::Settings(SettingsDecision {
                    page_id: page.page_id.clone(),
                    answer: SettingsAnswer::Approve,
                })
            }
            DecisionPage::Step { .. }
            | DecisionPage::Offer { .. }
            | DecisionPage::Cleanup { .. }
            | DecisionPage::Update
            | DecisionPage::SettingsProblems
            | DecisionPage::Recovery
            | DecisionPage::Reapproval => return Err(ActionError::NoDecisionOpen),
        })
    }

    /// Whether the window waits for the presence the shell reports.
    pub(super) fn decision_asks_presence(&self) -> bool {
        let decision = &self.model.decision;
        decision.challenge.is_some() && decision.stage == ApprovalStage::Authenticating
    }

    /// The person authenticated: the decision goes with the assertion. A secret's save waits
    /// for the shell to send the field's value, which only `set_secret` carries.
    pub(super) fn confirm_decision(&mut self, presence: PresenceResult) -> Result<(), ActionError> {
        let challenge = self
            .model
            .decision
            .challenge
            .take()
            .ok_or(ActionError::PresenceRequired)?;
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        self.send_page(Some(assertion))
    }

    /// A secret's save waits for the shell to send the field's value, with the assertion when
    /// the person's presence was asked for it.
    fn await_page_value(
        &mut self,
        assertion: Option<PresenceAssertion>,
    ) -> Result<(), ActionError> {
        self.model.decision.value_wait = Some(ValueWait { assertion });
        self.model.decision.stage = ApprovalStage::Sending;
        self.model.effects.push(Effect::SendSecretValue);
        Ok(())
    }

    /// The dialog was cancelled or failed: nothing is sent, and the page waits again.
    pub(super) fn end_decision_presence(
        &mut self,
        failure: Option<&str>,
    ) -> Result<(), ActionError> {
        let decision = &mut self.model.decision;
        decision.challenge = None;
        decision.pressed = None;
        decision.value_wait = None;
        decision.stage = match failure {
            Some(message) => ApprovalStage::Failed {
                cause: FailureCause::PresenceFailed,
                message: message.to_owned(),
            },
            None => ApprovalStage::Deciding,
        };
        Ok(())
    }

    /// Whether the window waits for the secret field's value.
    pub(super) fn decision_awaits_secret(&self) -> bool {
        self.model.decision.value_wait.is_some()
    }

    /// Saves the secret the page names with the field's value and the assertion the person gave
    /// for it. The value goes to the approval channel and nowhere else. An empty value, which
    /// the shell sends when no field holds one, saves nothing and leaves the page saying so.
    pub(super) fn save_page_secret(&mut self, value: &SecretInput) -> Result<(), ActionError> {
        let wait = self.model.decision.value_wait.take();
        let pressed = self.model.decision.pressed.take();
        let (Some(wait), Some(Decision::SecretSet(slot))) = (wait, pressed) else {
            self.model.decision.stage = ApprovalStage::Failed {
                cause: FailureCause::NoChallenge,
                message: strings::DECISION_INCOMPLETE.to_owned(),
            };
            return Err(ActionError::NoDecisionOpen);
        };
        if value.is_empty() {
            self.model.decision.stage = ApprovalStage::Failed {
                cause: FailureCause::NoChallenge,
                message: strings::SECRET_VALUE_MISSING.to_owned(),
            };
            return Err(ActionError::SecretIncomplete);
        }
        match self
            .channel
            .set_secret(&slot.slot, value, wait.assertion.as_ref())
        {
            Ok(()) => {
                self.model.decision.stage = ApprovalStage::Deciding;
                self.after_page()
            }
            Err(error) => {
                self.model.decision.stage = ApprovalStage::Failed {
                    cause: FailureCause::Refused,
                    message: super::error::refusal_text(&error),
                };
                Err(error.into())
            }
        }
    }

    /// Sends the pressed decision with the assertion it needs.
    fn send_page(&mut self, assertion: Option<PresenceAssertion>) -> Result<(), ActionError> {
        let decision = self
            .model
            .decision
            .pressed
            .clone()
            .ok_or(ActionError::NoDecisionOpen)?;
        match decision {
            // A secret's value travels only in `set_secret`, which the shell's answer calls.
            Decision::SecretSet(_) => return self.await_page_value(assertion),
            Decision::AnswerWait(_) | Decision::TakeOffer(_) | Decision::SkipCleanup(_) => {
                self.model.decision.pressed = None;
                return self.send_flow_decision(decision, assertion);
            }
            _ => {}
        }
        self.model.decision.stage = ApprovalStage::Sending;
        let sent = match &decision {
            Decision::ConfirmRun(choice) => {
                let params = DecisionConfirmRunParams {
                    run_id: choice.run_id.clone(),
                    answer: RunAnswer::Confirm,
                    invocation_fingerprint: choice.invocation_fingerprint.clone(),
                    target: None,
                    presence: assertion,
                };
                self.channel.answer_run(&params).map(|_| Vec::new())
            }
            other => self
                .channel
                .send(other, assertion.as_ref())
                .map(|outcome| outcome.failures),
        };
        self.model.decision.pressed = None;
        match sent {
            Ok(failures) => {
                self.model.decision.stage = ApprovalStage::Deciding;
                // An import that left entries unsaved keeps its page, to say which.
                if let Decision::AnswerRequest(answer) = &decision
                    && !failures.is_empty()
                    && let Some(request) = request(&self.model, &answer.request_id).cloned()
                {
                    self.model.decision.saved_import = Some((request, failures));
                }
                // A run Run again asked for shows in its result window once confirmed.
                if let Decision::ConfirmRun(choice) = &decision {
                    self.follow_confirmed(&choice.run_id)?;
                }
                self.after_page()
            }
            Err(ChannelError::Refused(error))
                if matches!(&decision, Decision::ConfirmRun(_))
                    && matches!(
                        error.code.as_str(),
                        "confirmation_declined" | "confirmation_expired" | "run_not_found"
                    ) =>
            {
                self.model.decision.stage = ApprovalStage::Deciding;
                self.end_run_page(&error.code)
            }
            Err(error) => {
                self.model.decision.stage =
                    self.refused_stage(&decision, &error, FailureCause::Refused);
                Err(error.into())
            }
        }
    }

    /// A run page whose confirmation ended stays, saying why.
    fn end_run_page(&mut self, code: &str) -> Result<(), ActionError> {
        let Some(DecisionPage::Run { run_id }) = self.model.decision.at.clone() else {
            return self.after_page();
        };
        let Some(run) = self
            .model
            .pending
            .iter()
            .find(|run| run.run_id == run_id)
            .cloned()
        else {
            return self.after_page();
        };
        let why = match code {
            "confirmation_declined" => strings::RUN_DECLINED,
            "confirmation_expired" => strings::RUN_EXPIRED,
            _ => strings::RUN_ENDED,
        };
        self.model.decision.ended = Some((run, why.to_owned()));
        self.load_pending()?;
        Ok(())
    }

    /// After the person's Cancel on a waiting run: the page leaves for the next one waiting, or
    /// the window closes when none waits, whether or not the run had already ended, while a
    /// result window showing the run stays open. Nothing says the run was declined; its history
    /// keeps it.
    fn leave_declined(&mut self) -> Result<(), ActionError> {
        self.model.decision.at = None;
        self.model.decision.ended = None;
        self.clear_page();
        self.after_page()
    }

    /// After a page's decision or dismissal: what waits is read again and the next page shows.
    fn after_page(&mut self) -> Result<(), ActionError> {
        self.load_pending()?;
        self.read_person()?;
        self.refresh_enrollments()?;
        self.read_commands()?;
        self.read_decisions()?;
        self.follow_page()
    }

    /// The page's dismissing button: Decline opens the note it sends; Cancel declines the run;
    /// Not now sets the secret aside for this session; Dismiss and Skip act at once.
    pub(super) fn dismiss_decision(&mut self) -> Result<(), ActionError> {
        let page = self.page_idle()?;
        match page {
            DecisionPage::Request { request_id }
                if self
                    .model
                    .decision
                    .saved_import
                    .as_ref()
                    .is_some_and(|(saved, _)| saved.request_id == request_id) =>
            {
                self.model.decision.saved_import = None;
                self.follow_page()
            }
            DecisionPage::Command { .. } | DecisionPage::Request { .. } => {
                self.model.decision.note = Some(String::new());
                Ok(())
            }
            DecisionPage::Connect { enrollment_id } => {
                self.channel.send(
                    &Decision::RejectClient(super::channel::RejectClient {
                        enrollment_id,
                        note: None,
                    }),
                    None,
                )?;
                self.after_page()
            }
            DecisionPage::Secret { name } => {
                self.model.decision.not_now.insert(name);
                self.follow_page()
            }
            DecisionPage::Run { run_id }
                if self
                    .model
                    .decision
                    .ended
                    .as_ref()
                    .is_some_and(|(ended, _)| ended.run_id == run_id) =>
            {
                self.model.decision.ended = None;
                self.follow_page()
            }
            DecisionPage::Run { run_id } => {
                let fingerprint = self
                    .model
                    .pending
                    .iter()
                    .find(|run| run.run_id == run_id)
                    .map(|run| run.invocation_fingerprint.clone())
                    .ok_or(ActionError::NoDecisionOpen)?;
                let params = DecisionConfirmRunParams {
                    run_id: run_id.clone(),
                    answer: RunAnswer::Decline,
                    invocation_fingerprint: fingerprint,
                    target: None,
                    presence: None,
                };
                match self.channel.answer_run(&params) {
                    // A run that ended before the decline reached it won't run either.
                    Ok(_) => {}
                    Err(ChannelError::Refused(error))
                        if matches!(
                            error.code.as_str(),
                            "confirmation_declined" | "confirmation_expired" | "run_not_found"
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
                self.leave_declined()
            }
            DecisionPage::Step {
                run_id,
                step,
                items,
            } => self.answer_page_step(step_answer(&run_id, &step, &items, WaitAnswer::Skip), None),
            DecisionPage::Offer { offer_id } => {
                self.channel.dismiss_offer(&offer_id)?;
                self.after_page()
            }
            // Declining a settings page asks for no note and leaves the file as it is.
            DecisionPage::Settings { page_id } => {
                self.channel.send(
                    &Decision::Settings(SettingsDecision {
                        page_id,
                        answer: SettingsAnswer::Decline,
                    }),
                    None,
                )?;
                self.after_page()
            }
            // Done on the updater's failure dismisses it until a later check fails again.
            DecisionPage::Update => self.dismiss_update_failure(),
            // Let it clean up decides nothing: the clean-up steps run. Done on the settings
            // file's problems decides nothing either: the row stays while a read reports them.
            DecisionPage::Recovery
            | DecisionPage::Reapproval
            | DecisionPage::Cleanup { .. }
            | DecisionPage::SettingsProblems => self.close_decisions(),
        }
    }

    /// The decline's note as the person types it.
    pub(super) fn edit_decline_note(&mut self, text: String) -> Result<(), ActionError> {
        let note = self
            .model
            .decision
            .note
            .as_mut()
            .ok_or(ActionError::NoDecisionOpen)?;
        *note = text;
        Ok(())
    }

    /// Leaves the note without declining.
    pub(super) fn cancel_decline(&mut self) -> Result<(), ActionError> {
        self.model
            .decision
            .note
            .take()
            .ok_or(ActionError::NoDecisionOpen)?;
        Ok(())
    }

    /// Sends the decline with its note: a proposal's rejection, whose note the runtime requires,
    /// so an empty one says the person left none; or a request's decline.
    pub(super) fn send_decline(&mut self) -> Result<(), ActionError> {
        let page = self.page_idle()?;
        let note = self
            .model
            .decision
            .note
            .clone()
            .ok_or(ActionError::NoDecisionOpen)?;
        let written = Some(note.trim().to_owned()).filter(|note| !note.is_empty());
        let decision = match page {
            DecisionPage::Command { command_id } => {
                let entry = self
                    .model
                    .command(&command_id)
                    .ok_or_else(|| ActionError::UnknownCommand(command_id.clone()))?;
                Decision::Rejection(super::channel::Rejection {
                    full_file_revision: entry.core.full_file_revision.clone().ok_or_else(|| {
                        ActionError::DecisionIncomplete("full-file revision".to_owned())
                    })?,
                    command_id,
                    note: written.unwrap_or_else(|| strings::DECLINE_NOTE_DEFAULT.to_owned()),
                })
            }
            DecisionPage::Request { request_id } => Decision::DeclineRequest(RequestDecline {
                request_id,
                note: written,
            }),
            _ => return Err(ActionError::NoDecisionOpen),
        };
        self.model.decision.stage = ApprovalStage::Sending;
        match self.channel.send(&decision, None) {
            Ok(_) => {
                self.model.decision.stage = ApprovalStage::Deciding;
                self.model.decision.note = None;
                self.after_page()
            }
            Err(error) => {
                self.model.decision.stage = ApprovalStage::Failed {
                    cause: FailureCause::Refused,
                    message: super::error::refusal_text(&error),
                };
                Err(error.into())
            }
        }
    }

    /// A press of the page's buttons that did nothing leaves the page refused with the sentence
    /// that says why, unless the page already says it, in its footer or its refusal's box, or
    /// its decision is under way. A press
    /// with no page open has nowhere to say it.
    pub(super) fn leave_page_refused(&mut self, error: &ActionError) {
        let decision = &mut self.model.decision;
        if decision.at.is_none()
            || decision.stage != ApprovalStage::Deciding
            || decision.refused.is_some()
            || matches!(error, ActionError::NoDecisionOpen)
        {
            return;
        }
        decision.stage = ApprovalStage::Failed {
            cause: match error {
                ActionError::Channel(_) | ActionError::Client(_) => FailureCause::Refused,
                _ => FailureCause::NoChallenge,
            },
            message: super::error::press_sentence(error),
        };
    }

    /// A decision the channel didn't take leaves the page refused in the refusal's words.
    fn page_refused(&mut self, error: ChannelError) -> ActionError {
        self.model.decision.stage = ApprovalStage::Failed {
            cause: FailureCause::Refused,
            message: super::error::refusal_text(&error),
        };
        error.into()
    }

    /// Sends a flow's decision a page pressed, with the assertion when the settings file asks
    /// presence for it.
    fn send_flow_decision(
        &mut self,
        decision: Decision,
        presence: Option<PresenceAssertion>,
    ) -> Result<(), ActionError> {
        match decision {
            Decision::AnswerWait(answer) => self.answer_page_step(answer, presence),
            Decision::TakeOffer(offer) => self.take_page_offer(offer.offer_id, presence),
            Decision::SkipCleanup(cleanup) => self.skip_page_cleanup(cleanup.run_id, presence),
            _ => Err(ActionError::NoDecisionOpen),
        }
    }

    /// Opens or skips the waiting step the page shows; an opened step's run that waits for the
    /// person is the page shown next.
    fn answer_page_step(
        &mut self,
        answer: AnswerWaitDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<(), ActionError> {
        let params = overcoil_protocol::decisions::DecisionAnswerWaitParams {
            run_id: answer.run_id,
            step: answer.step,
            item: answer.item,
            scope_item: answer.scope_item,
            answer: answer.answer,
            presence,
        };
        let answered = match self.channel.answer_wait(&params) {
            Ok(answered) => answered,
            Err(error) => return Err(self.page_refused(error)),
        };
        self.model.decision.stage = ApprovalStage::Deciding;
        self.after_page()?;
        if let Some(step_run) = answered.step_run_id {
            let page = DecisionPage::Run { run_id: step_run };
            if pages(&self.model).contains(&page) {
                self.show_page(page)?;
            }
        }
        Ok(())
    }

    /// Forgets the run ahead that kept the offer page shown from being taken once it ended, so the
    /// page has its ordinary footer again; read with the runs the windows read.
    pub(super) fn settle_offer_behind(&mut self) -> Result<(), ActionError> {
        let Some(run_id) = self.model.decision.offer_behind.clone() else {
            return Ok(());
        };
        let run = match self.model.windows.records.get(&run_id) {
            Some(record) => record.clone(),
            None => self.windows_record(&run_id)?,
        };
        if run.is_none_or(|run| super::result::ended(run.state)) {
            self.model.decision.offer_behind = None;
        }
        Ok(())
    }

    /// Runs the offer the page shows, which holds no sensitive input; its run, when it waits for
    /// the person, is the page shown next. Run both first allows its command several runs. While
    /// a run of the command is ahead the runtime leaves the offer open, and the page stays and
    /// says so, unless Run both asked, whose refusal is said as any other.
    fn take_page_offer(
        &mut self,
        offer_id: String,
        presence: Option<PresenceAssertion>,
    ) -> Result<(), ActionError> {
        let both = std::mem::take(&mut self.model.decision.run_both);
        if both {
            let command_id = listed_offer(&self.model, &offer_id)
                .map(|listed| listed.child.id.clone())
                .ok_or_else(|| ActionError::UnknownOffer(offer_id.clone()))?;
            let allow = Decision::Lifecycle(super::channel::LifecycleDecision::Settings {
                command_id,
                allow_parallel_runs: true,
            });
            if let Err(error) = self.channel.send(&allow, None) {
                return Err(self.page_refused(error));
            }
            self.model.decision.offer_behind = None;
            self.read_commands()?;
        }
        let taken = match self
            .channel
            .take_offer(&offer_id, &BTreeMap::new(), presence.as_ref())
        {
            Ok(taken) => taken,
            Err(ChannelError::Refused(error)) if !both && error.code == "already_running" => {
                self.model.decision.stage = ApprovalStage::Deciding;
                self.model.decision.offer_behind = error
                    .details
                    .get("active_run_id")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                return self.read_windows();
            }
            Err(error) => return Err(self.page_refused(error)),
        };
        self.model.decision.stage = ApprovalStage::Deciding;
        self.after_page()?;
        let page = DecisionPage::Run {
            run_id: taken.run_id,
        };
        if pages(&self.model).contains(&page) {
            self.show_page(page)?;
        }
        Ok(())
    }

    /// Opens the window at a stopped flow's clean-up, from the flow's row in the menu's Running,
    /// while a clean-up step is left. It waits for nothing, so it joins no pager.
    fn open_cleanup(&mut self, run_id: &str) -> Result<(), ActionError> {
        if !super::cleanup::offered(&self.model, run_id) {
            return Err(ActionError::UnknownDecision(run_id.to_owned()));
        }
        let page = DecisionPage::Cleanup {
            run_id: run_id.to_owned(),
        };
        self.model.decision.open = true;
        self.model.decision.known.extend(pages(&self.model));
        if self.model.decision.at.as_ref() != Some(&page) {
            self.show_page(page)?;
        }
        Ok(())
    }

    /// Leaves a flow's clean-up once no clean-up step is left: the flow ends by itself, and the
    /// page has nothing left to decide, so the window moves on to what waits, or closes.
    pub(super) fn follow_cleanup(&mut self) -> Result<(), ActionError> {
        let left = match &self.model.decision.at {
            Some(DecisionPage::Cleanup { run_id }) => super::cleanup::offered(&self.model, run_id),
            _ => return Ok(()),
        };
        if !left && self.model.decision.stage != ApprovalStage::Sending {
            self.leave_page()?;
        }
        Ok(())
    }

    /// Skip clean-up: stops the flow and skips its clean-up steps in one decision
    /// (`decision.skip_cleanup`), with presence only when the settings file asks it. Once the
    /// runtime took it the window moves on to what waits, or closes; a refusal stays on the
    /// page in the runtime's words.
    fn skip_page_cleanup(
        &mut self,
        run_id: String,
        presence: Option<PresenceAssertion>,
    ) -> Result<(), ActionError> {
        self.model.decision.stage = ApprovalStage::Sending;
        match self.channel.skip_cleanup(&run_id, presence.as_ref()) {
            Ok(_) => {
                self.model.decision.stage = ApprovalStage::Deciding;
                self.leave_page()?;
                self.read_windows()
            }
            Err(error) => {
                self.model.decision.stage = ApprovalStage::Failed {
                    cause: FailureCause::Refused,
                    message: super::error::refusal_text(&error),
                };
                Err(error.into())
            }
        }
    }

    /// Shows the Run block's code on the page shown, or hides it again. Only a command's page
    /// has a Run block; it decides nothing.
    pub(super) fn toggle_run_code(&mut self) -> Result<(), ActionError> {
        if !self.model.decision.open
            || !matches!(self.model.decision.at, Some(DecisionPage::Command { .. }))
        {
            return Err(ActionError::NoDecisionOpen);
        }
        self.model.decision.code_shown = !self.model.decision.code_shown;
        Ok(())
    }

    /// Opens the shown command's file in the person's editor.
    pub(super) fn open_decision_file(&mut self) -> Result<(), ActionError> {
        let Some(DecisionPage::Command { command_id }) = self.model.decision.at.clone() else {
            return Err(ActionError::NoDecisionOpen);
        };
        let path = self
            .model
            .command(&command_id)
            .and_then(|entry| self.model.file_path(entry))
            .ok_or_else(|| ActionError::UnknownCommand(command_id.clone()))?;
        self.model.effects.push(Effect::OpenPath { path });
        Ok(())
    }
}
