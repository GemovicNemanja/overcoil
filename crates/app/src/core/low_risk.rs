//! Which words on low-risk commands are true (`spec/design/core-screens.md`, low-risk commands;
//! `spec/policy/approval.md`, the approval settings). The default lets a low-risk command run
//! without asking, whatever it uses; a stricter setting the person chose brings approval back
//! for some of them, and a surface then says which: the ones that use a saved secret or a
//! protected folder, or, by any other value, those the person chose to be asked of ([`Asks`]).

use overcoil_protocol::decisions::{SettingChange, SettingScope};
use overcoil_protocol::ops::{ApprovalSettings, NotificationsRead};

use crate::client::ProtocolClient;

use super::error::ActionError;
use super::model::{Model, SetupModel};
use super::state::{AppWindow, DecisionPage, SetupCheckView, SetupPage};
use super::{Action, AppCore, ApprovalChannel, strings};

/// The key setup's box is about: the person's one choice about the rule.
const KEY: &str = "approval.needed_when.access";

/// What the values in force ask approval of; the defaults before the runtime's first answer.
fn in_force(model: &Model) -> ApprovalSettings {
    model
        .runtime
        .as_ref()
        .map(|runtime| runtime.settings.approval)
        .unwrap_or_default()
}

/// The same with setup's choice made, while Set up hasn't recorded it.
fn in_setup(model: &Model, setup: &SetupModel) -> ApprovalSettings {
    let mut settings = in_force(model);
    if super::setup::deciding_at_once(model)
        && let Some(without_asking) = setup.low_risk
    {
        settings.access = !without_asking;
    }
    settings
}

/// Which low-risk commands ask for approval, as a surface's words name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asks {
    /// None: the default.
    Nothing,
    /// The ones that use a saved secret, a profile or a protected folder, the person's one choice.
    Access,
    /// Some by another stricter value, for which the words say only that the person chose it.
    Chosen,
}

/// What a switch that lets an agent run low-risk commands says, by `settings`.
fn for_runs(settings: ApprovalSettings) -> Asks {
    match settings {
        ApprovalSettings { always: true, .. }
        | ApprovalSettings { other: true, .. }
        | ApprovalSettings {
            access: false,
            secret: true,
            ..
        } => Asks::Chosen,
        ApprovalSettings { access: true, .. } => Asks::Access,
        _ => Asks::Nothing,
    }
}

/// What the switch for the one agent named `agent` lets it do.
pub(crate) fn agent_runs_detail(model: &Model, agent: &str) -> String {
    match for_runs(in_force(model)) {
        Asks::Nothing => strings::agent_runs_detail_for(agent),
        Asks::Access => strings::agent_runs_detail_for_asking(agent),
        Asks::Chosen => strings::agent_runs_detail_for_chosen(agent),
    }
}

/// What setup's switch lets the agents do, by the values in force and setup's own choice.
pub(crate) fn setup_runs_detail(model: &Model, setup: &SetupModel) -> &'static str {
    match for_runs(in_setup(model, setup)) {
        Asks::Nothing => strings::AGENT_RUNS_DETAIL,
        Asks::Access => strings::AGENT_RUNS_DETAIL_ASKING,
        Asks::Chosen => strings::AGENT_RUNS_DETAIL_CHOSEN,
    }
}

/// Which low-risk commands that use a saved secret ask: every one while the person's one choice
/// does, whatever else is in force.
pub(crate) fn for_secrets(model: &Model) -> Asks {
    let settings = in_force(model);
    if settings.access {
        Asks::Access
    } else if settings.always || settings.secret || settings.other {
        Asks::Chosen
    } else {
        Asks::Nothing
    }
}

/// Whether any stricter value is in force.
pub(crate) fn any_ask(model: &Model) -> bool {
    in_force(model) != ApprovalSettings::default()
}

/// Whether every version needs approval.
pub(crate) fn all_ask(model: &Model) -> bool {
    in_force(model).always
}

/// What a low-risk version can gain that makes it need approval, by the values in force. Nothing
/// is while every version needs it, since the one before did too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Gains {
    /// A saved secret.
    pub secret: bool,
    /// A schedule or a button, whose settings `other` reports.
    pub other: bool,
}

/// [`Gains`] by the values in force.
pub(crate) fn gains(model: &Model) -> Gains {
    let settings = in_force(model);
    Gains {
        secret: !settings.always && (settings.access || settings.secret),
        other: !settings.always && settings.other,
    }
}

/// Whether, by what setup shows, every version that uses a saved secret, a profile or a
/// protected folder needs approval.
pub(crate) fn access_asks(model: &Model, setup: &SetupModel) -> bool {
    let settings = in_setup(model, setup);
    settings.always || settings.access
}

/// "Run low-risk commands without asking" on setup's folder step: the choice made while no
/// folder is registered, otherwise the value in force. None before the runtime reports it, and
/// while every version needs approval anyway, when the choice changes nothing.
pub(crate) fn setup_box(model: &Model, setup: &SetupModel) -> Option<SetupCheckView> {
    model.runtime.as_ref()?;
    let settings = in_setup(model, setup);
    (!settings.always).then(|| SetupCheckView {
        title: strings::ONBOARD_LOW_RISK_TITLE.to_owned(),
        line: strings::ONBOARD_LOW_RISK_LINE.to_owned(),
        note: Some(strings::ONBOARD_LOW_RISK_OFF.to_owned()),
        checked: !settings.access,
        toggle: Action::ToggleSetupLowRisk,
    })
}

/// Whether Set up's decision records that the person asked for approval back: they turned the
/// box off, and it isn't in force already.
pub(crate) fn set_up_records(model: &Model, setup: &SetupModel) -> bool {
    setup.low_risk == Some(false) && !in_force(model).access
}

/// Whether the person ticked the box again over a value in force that asks, which `decision.setup`
/// can't loosen.
pub(crate) fn set_up_loosens(model: &Model, choice: Option<bool>) -> bool {
    choice == Some(true) && in_force(model).access
}

/// The page on which the looser value waits for the person's Touch ID, when one does.
fn waiting_page(model: &Model) -> Option<DecisionPage> {
    model
        .decision
        .settings
        .iter()
        .find(|page| {
            page.changes
                .iter()
                .any(|change| change.key == KEY && change.scope == SettingScope::Global)
        })
        .map(|page| DecisionPage::Settings {
            page_id: page.page_id.clone(),
        })
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// The box on the folder step: recorded for Set up while no folder is registered, otherwise
    /// written to the settings file. Asking again applies at once; not asking waits for Touch ID
    /// on its page, which opens.
    pub(crate) fn toggle_setup_low_risk(&mut self) -> Result<(), ActionError> {
        let checked = self
            .model
            .setup
            .as_ref()
            .filter(|setup| setup.page == SetupPage::Folder)
            .and_then(|setup| setup_box(&self.model, setup))
            .ok_or(ActionError::NoSetupOpen)?
            .checked;
        if super::setup::deciding_at_once(&self.model) {
            if let Some(setup) = self.model.setup.as_mut() {
                setup.low_risk = Some(!checked);
            }
            return Ok(());
        }
        self.write_low_risk(!checked)
    }

    /// Writes the choice to the settings file and reads what came of it. A looser value waits on
    /// its page, which comes forward so the press leads somewhere.
    pub(crate) fn write_low_risk(&mut self, without_asking: bool) -> Result<(), ActionError> {
        self.channel
            .set_setting(SettingChange::AskForAccess(!without_asking))?;
        self.refresh_status(NotificationsRead::LastRead)?;
        self.read_decisions()?;
        match waiting_page(&self.model).filter(|_| without_asking) {
            Some(page) => {
                self.asked = Some(AppWindow::Decisions);
                self.open_decisions(Some(page))
            }
            None => Ok(()),
        }
    }
}
