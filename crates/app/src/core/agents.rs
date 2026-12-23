//! Connecting an agent host in one press (`spec/protocol/principals.md`, connecting an agent host
//! in the app; decision 0023): each host card on setup's connect step says where its host stands
//! and offers the one press that moves it on. Connect adds
//! Overcoil's server to the host's configuration through the shell, then begins the server's
//! enrollment on the approval endpoint, writes the host's credential file as any client writes its
//! own, and approves exactly that enrollment with the person's presence through
//! `decision.enroll_client`. A host that isn't on this Mac is installed first with its vendor's
//! official installer, which the shell runs through `crate::installer`, and the same press goes
//! straight on to connect it.
//!
//! The rules this module keeps, Raycast's (`super::raycast`) for another kind and name:
//!
//! - **Only the enrollment it began.** The decision names the enrollment ID this connection's own
//!   `client.enroll.begin` returned, never one read from `client.pending` or sent by a shell. A
//!   request of the host's name begun anywhere else holds the name, so the app's begin is refused
//!   with `already_exists`; the card offers to reject that request and never approves it.
//! - **The key goes to the runtime once and to the file once.** [`ClientKey`] is drawn, sent and
//!   written within one call and dropped there; no model, state, notice or error holds it.
//! - **Nothing granted stays half done.** When the person cancels, the dialog fails or the
//!   decision is refused, the app rejects the request it began while it still waits and deletes
//!   the credential file it wrote.
//! - **The decision is fixed when the enrollment begins:** the whole `mcp` set, every folder
//!   registered then as a writable root, and the name the host's server selects. The challenge
//!   binds it and the same decision goes with the assertion.

use overcoil_protocol::capabilities;
use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::ops::{Capability, ClientEnrollBeginParams, ClientKind};
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion};
use serde_json::Map;

use crate::client::session::CLIENT_VERSION;
use crate::client::{ClientKey, remove_credential, write_credential};

use super::channel::{EnrollClient, RejectClient};
use super::clients::{client_name, enrolled};
use super::model::{AgentConnectModel, AgentStage, BegunEnrollment, Model};
use super::state::{
    AgentConfiguration, AgentHost, AgentRunsSwitchView, Effect, HostButtonView, HostOfferView,
    InstallFailure, InstallOutcome, InstallPhase, PresenceResult, Tone,
};
use super::{
    Action, ActionError, AppCore, ApprovalChannel, ChannelError, Decision, ProtocolClient, strings,
};

/// How far the bar stands while the installer script downloads.
const DOWNLOADING_PERCENT: u32 = 15;
/// Where it stands once the script runs and before it prints anything.
const INSTALLING_PERCENT: u32 = 45;
/// How far each line the script prints moves it, up to [`INSTALLING_CEILING`].
const PERCENT_PER_LINE: u32 = 5;
const INSTALLING_CEILING: u32 = 85;
/// Where it stands while Overcoil looks for the host again.
const CHECKING_PERCENT: u32 = 90;

/// How far the installer has come, in percent, from the phase it reported.
pub(crate) fn install_percent(phase: InstallPhase) -> u32 {
    match phase {
        InstallPhase::Downloading => DOWNLOADING_PERCENT,
        InstallPhase::Installing { lines } => INSTALLING_PERCENT
            .saturating_add(lines.saturating_mul(PERCENT_PER_LINE))
            .min(INSTALLING_CEILING),
        InstallPhase::Checking => CHECKING_PERCENT,
    }
}

/// Why installing failed, in one sentence a person reads: never an exit status, a tool's name or
/// what the installer printed, which stay in the failure the shell reported.
pub(crate) fn install_failure_text(host: AgentHost, failure: InstallFailure) -> String {
    match failure {
        InstallFailure::NotStarted => strings::INSTALL_NOT_STARTED.to_owned(),
        InstallFailure::Download { .. } => strings::INSTALL_DOWNLOAD_FAILED.to_owned(),
        InstallFailure::Installer { .. } => strings::INSTALL_SCRIPT_FAILED.to_owned(),
        InstallFailure::TimedOut => strings::INSTALL_TIMED_OUT.to_owned(),
        InstallFailure::NotFound => strings::install_not_found(strings::agent_host_label(host)),
        InstallFailure::Unsupported => strings::INSTALL_UNSUPPORTED.to_owned(),
    }
}

/// Why connecting failed, in one sentence a person reads: the runtime's own sentence for a
/// refusal, and otherwise the core's, never a transport's or the platform's text.
pub(crate) fn connect_failure_text(error: &ActionError) -> String {
    match error {
        ActionError::Channel(ChannelError::Refused(refusal)) => {
            super::error::refusal_sentence(refusal)
        }
        ActionError::Channel(ChannelError::Unavailable(_)) => {
            strings::AGENT_RUNTIME_UNREACHABLE.to_owned()
        }
        ActionError::AgentRequestGone => strings::AGENT_REQUEST_GONE.to_owned(),
        ActionError::CredentialNotWritten(_) | ActionError::NoKey(_) => {
            strings::AGENT_NOT_STORED.to_owned()
        }
        _ => strings::AGENT_CONNECT_STOPPED.to_owned(),
    }
}

/// A path under the login home written from it, "~/.claude.json"; any other path as it is.
pub(crate) fn home_relative(path: &str, home: Option<&std::path::Path>) -> String {
    home.and_then(|home| std::path::Path::new(path).strip_prefix(home).ok())
        .map_or_else(|| path.to_owned(), |rest| format!("~/{}", rest.display()))
}

/// The host's connection from its card, while one is under way or ended without connecting.
pub(crate) fn connect_of(model: &Model, host: AgentHost) -> Option<&AgentConnectModel> {
    model
        .agent_connects
        .iter()
        .find(|connect| connect.host == host)
}

/// The enrollments the hosts' connections began and may still approve, which no request pane
/// lists.
pub(crate) fn begun_enrollments(model: &Model) -> impl Iterator<Item = &str> {
    model
        .agent_connects
        .iter()
        .filter_map(|connect| connect.begun.as_ref())
        .map(|begun| begun.enrollment_id.as_str())
        .chain(super::setup::set_up_began(model))
}

/// Whether a host card's press began this enrollment in this session, so the request is the
/// app's own and never a Needs you page (`spec/protocol/principals.md`, connecting an agent host
/// in the app): the press is the whole flow, and its Touch ID approves exactly it.
pub(crate) fn host_began(model: &Model, enrollment_id: &str) -> bool {
    model.hosts_began.contains(enrollment_id)
        || begun_enrollments(model).any(|begun| begun == enrollment_id)
}

/// Whether the host is on this Mac, as the shell last detected it; unknown before it has, which
/// counts as found so Connect stays offered.
/// Whether Connect may install a host that isn't found: `connections.install_missing_hosts` as
/// the runtime last reported it in force, false before any report, so nothing is installed on a
/// value the chain didn't give.
pub(crate) fn install_allowed(model: &Model) -> bool {
    model
        .runtime
        .as_ref()
        .is_some_and(|runtime| runtime.settings.connections.install_missing_hosts)
}

pub(crate) fn found(model: &Model, host: AgentHost) -> bool {
    model
        .agents_found
        .as_ref()
        .is_none_or(|found| found.contains(&host))
}

/// A waiting request of the host's name that no connection of the app began.
fn request_elsewhere(model: &Model, host: AgentHost) -> Option<&str> {
    let begun: Vec<&str> = begun_enrollments(model).collect();
    model
        .enrollment_requests
        .iter()
        .flatten()
        .find(|request| {
            request.name == client_name(host) && !begun.contains(&request.enrollment_id.as_str())
        })
        .map(|request| request.enrollment_id.as_str())
}

fn button(label: String, action: Action) -> Option<HostButtonView> {
    Some(HostButtonView { label, action })
}

/// A host's card: connected, waiting for Touch ID, installing, failed, a request begun
/// elsewhere, not on this Mac, or found and not connected.
pub(crate) fn host_card(model: &Model, host: AgentHost) -> HostOfferView {
    let name = strings::agent_host_label(host);
    let card = |status: String, tone: Tone| HostOfferView {
        host,
        name: name.to_owned(),
        status,
        tone,
        detail: None,
        progress: None,
        button: None,
        connected: false,
    };
    if enrolled(model, host) {
        return HostOfferView {
            connected: true,
            ..card(strings::CLIENT_CONNECTED.to_owned(), Tone::Success)
        };
    }
    if let Some(connect) = connect_of(model, host) {
        match &connect.stage {
            AgentStage::Installing { phase } => {
                return HostOfferView {
                    progress: Some(install_percent(*phase)),
                    ..card(strings::agent_installing(name), Tone::Neutral)
                };
            }
            AgentStage::InstallFailed { failure } => {
                return HostOfferView {
                    detail: Some(install_failure_text(host, *failure)),
                    button: button(strings::TRY_AGAIN.to_owned(), Action::InstallAgent { host })
                        .filter(|_| install_allowed(model)),
                    ..card(strings::agent_install_failed(name), Tone::Failure)
                };
            }
            AgentStage::Configuring | AgentStage::Sending => {
                return card(strings::AGENT_CONNECTING.to_owned(), Tone::Neutral);
            }
            AgentStage::Authenticating => {
                return card(strings::PRESENCE_WAITING.to_owned(), Tone::Neutral);
            }
            AgentStage::Failed { .. } => {}
        }
    }
    if let Some(enrollment_id) = request_elsewhere(model, host) {
        return HostOfferView {
            detail: Some(strings::agent_request_elsewhere_detail(name)),
            button: button(
                strings::AGENT_REJECT_REQUEST.to_owned(),
                Action::RejectEnrollment {
                    enrollment_id: enrollment_id.to_owned(),
                },
            ),
            ..card(strings::agent_request_elsewhere(name), Tone::Neutral)
        };
    }
    if let Some(AgentStage::Failed { message }) = connect_of(model, host).map(|c| &c.stage) {
        return HostOfferView {
            detail: Some(message.clone()),
            button: button(strings::TRY_AGAIN.to_owned(), Action::ConnectAgent { host }),
            ..card(strings::agent_connect_failed(name), Tone::Failure)
        };
    }
    if !found(model, host) && !install_allowed(model) {
        return HostOfferView {
            detail: Some(strings::agent_install_off(name)),
            ..card(strings::agent_not_found(name), Tone::Neutral)
        };
    }
    if !found(model, host) {
        return HostOfferView {
            button: button(strings::agent_install(name), Action::InstallAgent { host }),
            ..card(strings::agent_not_found(name), Tone::Neutral)
        };
    }
    HostOfferView {
        button: button(strings::CONNECT.to_owned(), Action::ConnectAgent { host }),
        ..card(strings::CLIENT_NOT_CONNECTED.to_owned(), Tone::Neutral)
    }
}

/// Whether the Connections window's switch under `host` is on: as its press read it while that
/// press is under way, otherwise on until the person turns it off.
pub(crate) fn connections_runs(model: &Model, host: AgentHost) -> bool {
    connect_of(model, host)
        .filter(|connect| connect.stage.in_progress())
        .map_or_else(
            || !model.connections_agent_runs_off.contains(&host),
            |connect| connect.runs,
        )
}

/// The switch inside the Connections window's row of an agent host that isn't connected
/// (`spec/design/core-screens.md`, the Connections window), while the row offers a press that
/// connects it or one is under way: a row that offers only to reject a request begun elsewhere,
/// or nothing, has no press to read it.
pub(crate) fn connections_switch(model: &Model, host: AgentHost) -> Option<AgentRunsSwitchView> {
    if enrolled(model, host) {
        return None;
    }
    let under_way = connect_of(model, host).is_some_and(|connect| connect.stage.in_progress());
    let offered = host_card(model, host).button.is_some_and(|button| {
        matches!(
            button.action,
            Action::ConnectAgent { .. } | Action::InstallAgent { .. }
        )
    });
    if !under_way && !offered {
        return None;
    }
    let name = strings::agent_host_label(host);
    let on = connections_runs(model, host);
    Some(AgentRunsSwitchView {
        title: strings::agent_runs_title_for(name),
        detail: super::low_risk::agent_runs_detail(model, name),
        on,
        enabled: !under_way,
        toggle: Action::from(super::WindowAction::ConnectionsSetAgentRuns { host, on: !on }),
    })
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// The Connections window's switch under an agent host, which its press reads; it can't be
    /// turned while that press is under way.
    pub(crate) fn connections_set_agent_runs(
        &mut self,
        host: AgentHost,
        on: bool,
    ) -> Result<(), ActionError> {
        if !self.model.windows.connections_open
            || !connections_switch(&self.model, host).is_some_and(|switch| switch.enabled)
        {
            return Err(ActionError::AgentConnectionNotOffered);
        }
        if on {
            self.model.connections_agent_runs_off.remove(&host);
        } else {
            self.model.connections_agent_runs_off.insert(host);
        }
        Ok(())
    }

    fn agent_connect_mut(&mut self, host: AgentHost) -> Option<&mut AgentConnectModel> {
        self.model
            .agent_connects
            .iter_mut()
            .find(|connect| connect.host == host)
    }

    /// Starts a press on a host's card with `stage`, replacing what an earlier press left. A
    /// press is refused while another of the host's is under way or once the host is connected.
    /// `in_setup` says whether it was setup's card or the Connections window's row.
    fn start_agent_press(
        &mut self,
        host: AgentHost,
        stage: AgentStage,
        in_setup: bool,
    ) -> Result<(), ActionError> {
        if in_setup {
            self.agents_open()?;
        } else if !self.model.windows.connections_open {
            return Err(ActionError::AgentConnectionNotOffered);
        }
        if enrolled(&self.model, host)
            || connect_of(&self.model, host).is_some_and(|connect| connect.stage.in_progress())
        {
            return Err(ActionError::AgentConnectionNotOffered);
        }
        let runs = if in_setup {
            !self.model.setup_agent_runs_off
        } else {
            connections_runs(&self.model, host)
        };
        self.model
            .agent_connects
            .retain(|connect| connect.host != host);
        self.model.agent_connects.push(AgentConnectModel {
            host,
            stage,
            in_setup,
            runs,
            begun: None,
            decision: None,
            challenge: None,
        });
        Ok(())
    }

    /// Connect: the shell adds Overcoil's server to the host's configuration first. Setup's card
    /// and the Connections window's row press the same Connect; `in_setup` says which.
    pub(crate) fn connect_agent(
        &mut self,
        host: AgentHost,
        in_setup: bool,
    ) -> Result<(), ActionError> {
        // While setup decides everything at once, its cards choose instead (`ChooseSetupTool`).
        if request_elsewhere(&self.model, host).is_some()
            || (in_setup && super::setup::deciding_at_once(&self.model))
        {
            return Err(ActionError::AgentConnectionNotOffered);
        }
        self.start_agent_press(host, AgentStage::Configuring, in_setup)?;
        self.model.effects.push(Effect::ConfigureAgent { host });
        Ok(())
    }

    /// Install: the shell runs the host's official installer, then the press goes on to connect.
    pub(crate) fn install_agent(
        &mut self,
        host: AgentHost,
        in_setup: bool,
    ) -> Result<(), ActionError> {
        // The decision point: no card offers it then, and a press that arrives anyway installs
        // nothing.
        if !install_allowed(&self.model) {
            return Err(ActionError::AgentConnectionNotOffered);
        }
        self.start_agent_press(
            host,
            AgentStage::Installing {
                phase: InstallPhase::Downloading,
            },
            in_setup,
        )?;
        self.model.effects.push(Effect::InstallAgent { host });
        Ok(())
    }

    /// How far the installer has come, while it still runs.
    pub(crate) fn agent_install_progress(&mut self, host: AgentHost, phase: InstallPhase) {
        if let Some(connect) = self.agent_connect_mut(host)
            && matches!(connect.stage, AgentStage::Installing { .. })
        {
            connect.stage = AgentStage::Installing { phase };
        }
    }

    /// The installer ended: the host found goes straight on to Configure, and anything else is
    /// the card's failure with its reason. An answer no running installer waits for changes
    /// nothing.
    pub(crate) fn agent_installed(&mut self, host: AgentHost, outcome: InstallOutcome) {
        // While setup decides everything at once, a host it installed is chosen, and Set up
        // connects it with the rest.
        let at_once = super::setup::deciding_at_once(&self.model);
        let Some(connect) = self.agent_connect_mut(host) else {
            return;
        };
        if !matches!(connect.stage, AgentStage::Installing { .. }) {
            return;
        }
        let choose = connect.in_setup && at_once;
        match outcome {
            InstallOutcome::Installed if choose => {
                self.model
                    .agent_connects
                    .retain(|connect| connect.host != host);
                let found = self.model.agents_found.get_or_insert_with(Vec::new);
                if !found.contains(&host) {
                    found.push(host);
                }
                if let Some(setup) = self.model.setup.as_mut() {
                    setup.chosen.insert(super::state::SetupTool::of_host(host));
                }
            }
            InstallOutcome::Installed => {
                connect.stage = AgentStage::Configuring;
                let found = self.model.agents_found.get_or_insert_with(Vec::new);
                if !found.contains(&host) {
                    found.push(host);
                }
                self.model.effects.push(Effect::ConfigureAgent { host });
            }
            InstallOutcome::Failed { failure } => {
                connect.stage = AgentStage::InstallFailed { failure };
            }
        }
    }

    /// The server is in the host's configuration, or the file couldn't be edited: a press under
    /// way begins the enrollment and asks for Touch ID, or ends with the reason.
    pub(crate) fn agent_configured(&mut self, host: AgentHost, configuration: &AgentConfiguration) {
        if self.set_up_configures(host) {
            self.set_up_configured(host, configuration);
            return;
        }
        let configuring = connect_of(&self.model, host)
            .is_some_and(|connect| connect.stage == AgentStage::Configuring);
        if !configuring {
            return;
        }
        if let AgentConfiguration::Failed { file, .. } = configuration {
            // The edit's own reason can quote a parser or the file system; the card names the
            // file and says it was left alone.
            let file = home_relative(file, self.config.paths.login_home());
            if let Some(connect) = self.agent_connect_mut(host) {
                connect.stage = AgentStage::Failed {
                    message: strings::agent_file_unchanged(&file),
                };
            }
            return;
        }
        if let Err(error) = self.begin_agent_and_ask(host) {
            let taken = matches!(
                &error,
                ActionError::Channel(ChannelError::Refused(refusal)) if refusal.code == "already_exists"
            );
            let message = connect_failure_text(&error);
            // Whatever failed, nothing this press began is left waiting.
            self.abandon_agent(host);
            let _ = self.read_clients();
            if taken {
                // The card says why from the request that holds the name, and offers to reject
                // it; nothing of this press remains.
                self.model
                    .agent_connects
                    .retain(|connect| connect.host != host);
            } else if let Some(connect) = self.agent_connect_mut(host) {
                connect.stage = AgentStage::Failed { message };
            }
        }
    }

    fn begin_agent_and_ask(&mut self, host: AgentHost) -> Result<(), ActionError> {
        let decision = EnrollClient {
            enrollment_id: String::new(),
            name: client_name(host).to_owned(),
            capabilities: capabilities::proposed(ClientKind::Mcp)
                .map_err(|error| ActionError::Registry(error.to_string()))?,
            writable_roots: self
                .model
                .roots
                .iter()
                .map(|root| root.root_id.clone())
                .collect(),
            // The switch beside the press, as it was when the person pressed, and the same Touch
            // ID decides it (`spec/policy/approval.md`, agents the person allows).
            grants: if connect_of(&self.model, host).is_some_and(|connect| connect.runs) {
                vec![Capability::RunsWithoutApproval]
            } else {
                Vec::new()
            },
        };
        let begun = self.begin_agent(host)?;
        let decision = EnrollClient {
            enrollment_id: begun.enrollment_id.clone(),
            ..decision
        };
        if let Some(connect) = self.agent_connect_mut(host) {
            connect.begun = Some(begun.clone());
            connect.decision = Some(decision.clone());
        }
        // The request must be waiting, as the host's, before the person is asked to approve it.
        let pending = self.channel.pending_enrollments()?;
        let waiting = pending.iter().any(|request| {
            request.enrollment_id == begun.enrollment_id
                && request.kind == ClientKind::Mcp
                && request.name == client_name(host)
        });
        self.model.enrollment_requests = Some(pending);
        if !waiting {
            return Err(ActionError::AgentRequestGone);
        }
        let decision = Decision::EnrollClient(decision);
        // Connecting goes at once when the settings file turned its presence off and the press
        // grants nothing that keeps it.
        if !decision.asks_presence(&self.model.presence) {
            if let Some(connect) = self.agent_connect_mut(host) {
                connect.stage = AgentStage::Sending;
            }
            return self.send_agent(host, None);
        }
        let challenge = self.channel.challenge(&decision)?;
        let seconds =
            super::presence::dialog_seconds(&challenge.challenge, self.config.clock.now());
        if let Some(connect) = self.agent_connect_mut(host) {
            connect.challenge = Some(challenge.challenge);
            connect.stage = AgentStage::Authenticating;
        }
        self.ask_presence(
            super::waits::PresenceAsker::Agent(host),
            strings::agent_presence_reason(strings::agent_host_label(host)),
            seconds,
        );
        Ok(())
    }

    /// Draws the key, sends `client.enroll.begin` on the approval endpoint and writes the
    /// credential file. The key is dropped before this returns; when the file can't be written,
    /// the request is rejected at once.
    pub(crate) fn begin_agent(&mut self, host: AgentHost) -> Result<BegunEnrollment, ActionError> {
        let name = client_name(host);
        let key = ClientKey::draw().map_err(|error| ActionError::NoKey(error.to_string()))?;
        let params = ClientEnrollBeginParams {
            name: name.to_owned(),
            kind: ClientKind::Mcp,
            display_name: strings::agent_host_label(host).to_owned(),
            client_version: CLIENT_VERSION.to_owned(),
            claimed_info: Map::new(),
            key: key.encoded(),
        };
        let begun = self.channel.begin_enrollment(&params)?;
        drop(params);
        self.model.hosts_began.insert(begun.enrollment_id.clone());
        let credential = Credential {
            overcoil_credential: CREDENTIAL_VERSION,
            principal_id: begun.principal_id.clone(),
            name: name.to_owned(),
            key: key.encoded(),
            enrollment_id: begun.enrollment_id.clone(),
            created_at: crate::bindings::now(),
        };
        drop(key);
        let written = write_credential(&self.config.paths.clients(), &credential);
        drop(credential);
        let begun = BegunEnrollment {
            enrollment_id: begun.enrollment_id,
            principal_id: begun.principal_id,
        };
        if let Err(error) = written {
            let _ = self.channel.send(
                &Decision::RejectClient(RejectClient {
                    enrollment_id: begun.enrollment_id.clone(),
                    note: None,
                }),
                None,
            );
            remove_credential(&self.config.paths.clients(), name, &begun.principal_id);
            return Err(ActionError::CredentialNotWritten(error.to_string()));
        }
        Ok(begun)
    }

    /// Rejects the enrollment the host's press began, when it still waits, and deletes the
    /// credential file that names it. A refusal (the request expired or was decided) leaves only
    /// the file to delete, and an unreachable runtime lets the request expire unapproved.
    fn abandon_agent(&mut self, host: AgentHost) {
        let Some(begun) = self.agent_connect_mut(host).and_then(|connect| {
            connect.challenge = None;
            connect.decision = None;
            connect.begun.take()
        }) else {
            return;
        };
        let _ = self.channel.send(
            &Decision::RejectClient(RejectClient {
                enrollment_id: begun.enrollment_id.clone(),
                note: None,
            }),
            None,
        );
        remove_credential(
            &self.config.paths.clients(),
            client_name(host),
            &begun.principal_id,
        );
    }

    /// Whether the host's press waits for the presence the shell reports.
    pub(crate) fn agent_asks_presence(&self, host: AgentHost) -> bool {
        self.model.agent_connects.iter().any(|connect| {
            connect.host == host
                && connect.stage == AgentStage::Authenticating
                && connect.begun.is_some()
                && connect.challenge.is_some()
                && connect.decision.is_some()
        })
    }

    /// The person authenticated: approve the enrollment the host's press began, with the
    /// assertion, then read the clients, which list the host connected.
    pub(crate) fn confirm_agent(
        &mut self,
        host: AgentHost,
        presence: PresenceResult,
    ) -> Result<(), ActionError> {
        let connect = self
            .agent_connect_mut(host)
            .ok_or(ActionError::NoPresenceAsked)?;
        let challenge = connect
            .challenge
            .take()
            .ok_or(ActionError::PresenceRequired)?;
        connect.stage = AgentStage::Sending;
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: presence.method,
            authenticated_at: presence.authenticated_at,
        };
        self.send_agent(host, Some(assertion))
    }

    /// Approves the enrollment the host's press began, with the assertion when its presence
    /// was asked, then reads the clients, which list the host connected.
    fn send_agent(
        &mut self,
        host: AgentHost,
        assertion: Option<PresenceAssertion>,
    ) -> Result<(), ActionError> {
        let decision = self
            .agent_connect_mut(host)
            .and_then(|connect| connect.decision.clone())
            .ok_or(ActionError::PresenceRequired)?;
        match self
            .channel
            .send(&Decision::EnrollClient(decision), assertion.as_ref())
        {
            Ok(_) => {
                self.model
                    .agent_connects
                    .retain(|connect| connect.host != host);
                self.first_agent_connected(host);
                self.read_clients()
            }
            Err(error) => {
                let message = connect_failure_text(&ActionError::Channel(error.clone()));
                self.abandon_agent(host);
                let _ = self.read_clients();
                if let Some(connect) = self.agent_connect_mut(host) {
                    connect.stage = AgentStage::Failed { message };
                }
                Err(error.into())
            }
        }
    }

    /// The dialog was cancelled or failed: nothing is approved, and what the press began is
    /// withdrawn. A cancel puts the card back as it was before the press; a failure says why.
    pub(crate) fn end_agent_presence(&mut self, host: AgentHost, failure: Option<&str>) {
        self.abandon_agent(host);
        let _ = self.read_clients();
        match failure {
            Some(message) => {
                if let Some(connect) = self.agent_connect_mut(host) {
                    connect.stage = AgentStage::Failed {
                        message: message.to_owned(),
                    };
                }
            }
            None => self
                .model
                .agent_connects
                .retain(|connect| connect.host != host),
        }
    }
}
