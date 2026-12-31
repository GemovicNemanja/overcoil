//! What the core knows, as the runtime told it: the facts every view is derived from.

use std::collections::{BTreeMap, BTreeSet};

use overcoil_protocol::decisions::{
    AdmissionDecision, PendingEnrollment, PendingRun, RecoveryResolution,
};
use overcoil_protocol::envelope::Chunk;
use overcoil_protocol::ops::{
    CatalogueState, ClientEntry, CommandEntry, CommandGraphResult, CommandShowResult,
    CommandSourceResult, CommandSummary, HistoryEntry, PendingPerson, ProfileShowResult,
    ResultGetResult, ReviewState, RevisionOrigin, RootEntry, RootState, Run, RunPolicy,
    RunPreviewResult, RuntimeStatusResult, ScheduleCore, ScheduleShowResult,
};
use overcoil_protocol::presence::{PresenceAssertion, PresenceChallenge, PresenceSettings};

use crate::client::ClientError;

use super::channel::EnrollClient;
use super::state::{
    AppWindow, ApprovalStage, BackgroundStatus, Effect, Notice, RecoveryStage, ScopeChoice,
};

/// Pausing schedules one at a time, each with its own Touch ID, since a challenge binds one
/// schedule's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PauseModel {
    /// The schedules still to pause, the first the one a challenge binds while it asks.
    pub left: Vec<String>,
    /// The person's choice for the flows the schedules started that are running.
    pub choice: Option<overcoil_protocol::decisions::RunningFlows>,
    pub challenge: Option<PresenceChallenge>,
    pub stage: ApprovalStage,
}

/// A secret's save waiting for the field's value, which only `set_secret` carries, with the
/// assertion it goes with when the person's presence was asked for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValueWait {
    pub assertion: Option<PresenceAssertion>,
}

#[derive(Debug, Default)]
pub(crate) struct Model {
    /// The instant, in milliseconds by the core's clock, the snapshot is derived at: a running
    /// run's time so far is counted to it.
    pub now: i64,
    /// The login user's home folder, which a surface writes as `~` at the start of a folder's
    /// path; none when the support directory lies elsewhere.
    pub home: Option<String>,
    /// The support directory, where a run's artifact directory lies
    /// (`spec/results/run-directories.md`) and Raycast's folder (`Model::raycast_folder`).
    pub support: std::path::PathBuf,
    pub runtime: Option<RuntimeStatusResult>,
    /// What `update.status` last said; none while the runtime doesn't serve it.
    pub update: Option<overcoil_protocol::decisions::UpdateStatusResult>,
    /// Whether this app started the update of a staged release, which it starts once.
    pub update_started: bool,
    /// The staged release whose update the app couldn’t start, as the updater’s
    /// `install_failed` failure, kept until the app opens again, which is when it tries again.
    pub update_not_started: Option<overcoil_protocol::decisions::UpdateFailure>,
    /// When the check whose failure the person dismissed with its page's Done ran: that failure
    /// and any earlier one show no more, and a later check's failure shows again. Kept in memory
    /// only, so the app shows the failure again once it opens again.
    pub update_dismissed: Option<overcoil_protocol::Time>,
    /// The Schedules window's Pause or Pause all while the settings file asks presence for
    /// pausing: the schedules still to pause, one Touch ID each.
    pub pausing: Option<PauseModel>,
    /// What the safety values in force ask of presence, as `runtime.status` last said: kept
    /// while the runtime is away, so a press then asks for what it asked before, and today's
    /// defaults until the first read.
    pub presence: PresenceSettings,
    /// Why the runtime couldn't be reached, when it couldn't.
    pub runtime_error: Option<ClientError>,
    /// Where this copy of the app runs from, from the core's configuration.
    pub placement: super::placement::Placement,
    /// The question whether to move this copy to the Applications folder, from the launch until
    /// the app quits (`super::moving`).
    pub moving: Option<super::moving::MoveStage>,
    /// The runtime helper's background item, as the platform last read it.
    pub background: Option<BackgroundStatus>,
    /// The steps on the background item asked for since the runtime was last reached.
    pub background_steps: BackgroundSteps,
    pub roots: Vec<RootEntry>,
    pub commands: Vec<CommandEntry>,
    pub schedules: Vec<ScheduleCore>,
    /// The parameters with no default each command's file declares, as `command.show` read them
    /// for the full-file revision beside them, by command ID, so the Commands window turns Run
    /// off for a command a run from it can not give inputs to. Read while the window is open,
    /// and again only for a file that changed.
    pub inputs_without_default: BTreeMap<String, (String, Vec<String>)>,
    /// The run setting the file of each command that needs no approval sets, as its served source
    /// said for the full-file revision beside it, by command ID: no approval records one, and a
    /// `touch_id` file still asks on every run, which the Commands window's line and Run say. Read
    /// while the window is open, and again only for a file that changed.
    pub run_settings: BTreeMap<String, (String, overcoil_format::RunSetting)>,
    /// The name each enrolled client goes by (`labels::client_label`), by principal ID, as
    /// `client.list` last said, so a command's writer and a schedule's proposer are named.
    pub principals: BTreeMap<String, String>,
    /// The principals `client.list` was asked for and didn't name, so it isn't asked again for
    /// them.
    pub principals_unnamed: BTreeSet<String>,
    /// What `schedule.show` said of each listed schedule, by schedule ID; none for a schedule
    /// it didn't answer, and none at all when the runtime doesn't serve it.
    pub schedule_details: BTreeMap<String, ScheduleShowResult>,
    /// Whether the runtime lists schedules at all, once a listing was read.
    pub schedules_served: Option<bool>,
    /// Whether the runtime accepted the subscription to `schedule.changed`, which the
    /// connection keeps across reconnections; none until it was asked, false when the runtime
    /// doesn't serve it, and then it is not asked again.
    pub watching_schedules: Option<bool>,
    /// The repeated failure each command's latest runs share, by command ID, as `history.list`
    /// last said: only for a command whose latest run failed.
    pub failures: BTreeMap<String, FailureGroup>,
    pub review: Option<ReviewModel>,
    pub clients: Option<ClientsModel>,
    /// The requests waiting for the person, as the last refresh read them from `client.pending`,
    /// or none when the runtime doesn't serve it.
    pub enrollment_requests: Option<Vec<PendingEnrollment>>,
    /// The agent hosts on this Mac, as the shell last detected them, or none before it has.
    pub agents_found: Option<Vec<super::state::AgentHost>>,
    /// Each host's connection under way or ended without connecting, from its card's press.
    pub agent_connects: Vec<AgentConnectModel>,
    /// Every enrollment a host card's press began in this session, as its own
    /// `client.enroll.begin` returned it, kept after the press ends: none is a client's request,
    /// so none is ever a Needs you page, not even one a withdrawal that didn't reach the runtime
    /// leaves waiting until it expires.
    pub hosts_began: BTreeSet<String>,
    pub recovery: Option<RecoveryModel>,
    /// The page for approving unchanged commands again, while it is read.
    pub reapproval: Option<ReapprovalModel>,
    /// The runs waiting for the person, oldest request first, as `run.pending` last said.
    pub pending: Vec<PendingRun>,
    /// The latest run of each command whose process finished while its routine reports its task
    /// unfinished or failed, by command ID, as `history.list` last said.
    pub task_problems: BTreeMap<String, TaskProblem>,
    pub notice: Option<Notice>,
    /// The app's own login item, as the platform last read it (decision 0015). None until it
    /// was read.
    pub app_login_item: Option<BackgroundStatus>,
    /// Whether the platform refused the last registration of the app's login item.
    pub app_login_item_refused: bool,
    /// Whether the app's login item was asked for since the app opened.
    pub app_login_item_asked: bool,
    /// The settings file's `menu_bar.open_at_login` the core last asked the shell to bring the
    /// login item in step with, so a step the platform refused isn't asked for again until the
    /// file says otherwise.
    pub app_login_item_wanted: Option<bool>,
    /// What flows left for the person, and what names it.
    pub person: PersonModel,
    /// The offer the person is taking, while its page is open.
    pub offer: Option<OfferSheetModel>,
    /// Whether the panel to drag Overcoil into System Settings' Full Disk Access list is up:
    /// from opening that pane while the grant isn't on until a status read finds it on or the
    /// person closes the panel.
    pub disk_access_helper: bool,
    /// The decision window: whether it is open, the page shown, and what its pages read.
    pub decision: DecisionModel,
    /// The setup window, while it is open.
    pub setup: Option<SetupModel>,
    /// Whether the setup window opened by itself this session, which it does once, while the
    /// runtime lists no registered folder.
    pub setup_offered: bool,
    /// The agent hand-off targets installed and the default terminal, as the shell last found
    /// them; none before it has.
    pub fix_targets: Option<FoundTargets>,
    /// Raycast's enrollment setup's Connect began, with the credential file it wrote, until the
    /// request is decided or expires.
    pub setup_raycast: Option<BegunEnrollment>,
    /// The Stream Deck plugin's enrollment setup's Connect began, with the credential file it
    /// wrote, until the request is decided or expires.
    pub setup_stream_deck: Option<BegunEnrollment>,
    /// What Stream Deck holds, as the shell last read it: whether its app is installed and the
    /// installed plugin's version; none before it has.
    pub stream_deck: Option<super::state::StreamDeckFound>,
    /// Whether the app opened the plugin's installer and Stream Deck hasn't since held the
    /// bundle's plugin: while it is, what Stream Deck holds is read again with each refresh that
    /// a surface showing it is open for, since the installer says nothing when it is done.
    pub stream_deck_installer_opened: bool,
    /// Whether the person turned off setup's switch to let the agent hosts run low-risk commands,
    /// which an agent host's Connect reads. Every such switch starts on (decision 0067).
    pub setup_agent_runs_off: bool,
    /// The pending agent requests whose Connect page the person turned that switch off on.
    pub connect_agent_runs_off: std::collections::BTreeSet<String>,
    /// The agent hosts whose switch the person turned off in the Connections window.
    pub connections_agent_runs_off: std::collections::BTreeSet<super::state::AgentHost>,
    /// The menu, a run's result window and the Secrets, Commands and Connections windows.
    pub windows: WindowsModel,
    /// Match the shell's answer to the latest press even if two presses share a clock tick.
    pub copy_request: u64,
    pub copying: Option<super::copied::CopiedControl>,
    /// The copy control that last put text on the pasteboard, which says "Copied" for a moment
    /// after its press (`super::copied`).
    pub copied: Option<super::copied::Copied>,
    /// When the person last asked for the helper's notifications, in milliseconds by the core's
    /// clock, while "Asking" may still show for it (`super::asking`).
    pub notifications_asked_at: Option<i64>,
    pub effects: Vec<Effect>,
}

/// The setup window: the page it shows, the folder step's choices and where its registration
/// stands, and the example's run from the last step.
#[derive(Debug)]
pub(crate) struct SetupModel {
    pub page: super::state::SetupPage,
    /// The folder's absolute path, `~/Overcoil` until the person chooses another.
    pub path: String,
    /// The login home, for writing paths under it from `~`.
    pub home: Option<String>,
    pub example: bool,
    pub stage: super::state::FolderStage,
    pub message: Option<String>,
    /// The example's run Try it requested.
    pub example_run: Option<String>,
    pub example_message: Option<String>,
    /// The tools the person chose on the connect step while no folder is registered, which Set
    /// up connects.
    pub chosen: BTreeSet<super::state::SetupTool>,
    /// "Keep Overcoil up to date" as the person left it while no folder is registered; none
    /// while they haven't changed it, which leaves the value in force.
    pub auto_update: Option<bool>,
    /// "Run low-risk commands without asking" as the person left it while no folder is
    /// registered; none while they haven't changed it, which leaves the value in force.
    pub low_risk: Option<bool>,
    /// The target picked from "Your agent" while no folder is registered, which Set up writes.
    pub agent_pick: Option<super::state::FixTarget>,
    /// Set up, while it is under way.
    pub apply: Option<SetupApply>,
}

/// Set up under way (`spec/policy/decisions.md`, `decision.setup`): the agent hosts whose
/// configuration the shell still edits, then the enrollments begun for the tools chosen, the
/// decision built from them and the challenge that binds it while the person is asked for Touch
/// ID.
#[derive(Debug, Default)]
pub(crate) struct SetupApply {
    /// The hosts the shell was asked to configure and hasn't answered for.
    pub configuring: Vec<super::state::AgentHost>,
    /// The first chosen tool that couldn't be made ready, and why.
    pub failed: Option<(super::state::SetupTool, String)>,
    /// The enrollments begun for the chosen tools, each with the tool it connects.
    pub begun: Vec<(super::state::SetupTool, BegunEnrollment)>,
    pub decision: Option<overcoil_protocol::decisions::SetupDecision>,
    pub challenge: Option<overcoil_protocol::presence::PresenceChallenge>,
}

/// The agent hand-off targets the shell found installed, and the default terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FoundTargets {
    pub targets: Vec<super::state::FixTarget>,
    pub terminal: Option<super::state::TerminalApp>,
}

/// The decision window (`spec/design/core-screens.md`, the decision window).
#[derive(Debug)]
pub(crate) struct DecisionModel {
    pub open: bool,
    /// The page shown, while the window is open.
    pub at: Option<super::state::DecisionPage>,
    /// Every page some listing has named this session, so only a new one opens the window.
    pub known: BTreeSet<super::state::DecisionPage>,
    /// The clients' requests waiting, as `request.pending` last said; none when the runtime
    /// doesn't serve it.
    pub requests: Vec<overcoil_protocol::decisions::PendingRequest>,
    /// The pages of safety values the settings file asks for, as `settings.pending` last said;
    /// none when the runtime doesn't serve it.
    pub settings: Vec<overcoil_protocol::decisions::SettingsPage>,
    /// The secret names `secret.list` lists, each of which has a value; none before it was read.
    pub slots: Option<BTreeSet<String>>,
    /// What each waiting command's current file names, by command ID, read once per full-file
    /// revision.
    pub files: BTreeMap<String, CommandFile>,
    /// The secret names the person said Not now to this session: their page waits no more,
    /// and the review says each isn't saved yet.
    pub not_now: BTreeSet<String>,
    /// The command page's review as the runtime reported it, for the page shown.
    pub review: Option<Box<ReviewModel>>,
    /// The declarations of the run page's command, which say which inputs are sensitive.
    pub shown: Option<CommandShowResult>,
    /// The waiting step page's flow run's steps, as `run.steps` reported them.
    pub steps: Option<Vec<overcoil_protocol::ops::StepRow>>,
    /// The routine's summary of each settled step's run on the waiting step page, by run ID;
    /// none when it reported none.
    pub step_summaries: BTreeMap<String, Option<String>>,
    /// The decision the page's button pressed, while it asks for Touch ID or is on its way.
    pub pressed: Option<super::channel::Decision>,
    pub challenge: Option<overcoil_protocol::presence::PresenceChallenge>,
    /// A secret's save that waits for the shell to send the field's value, with the assertion
    /// it carries when the settings file asks presence for secrets.
    pub value_wait: Option<ValueWait>,
    pub stage: ApprovalStage,
    /// The runtime's refusal of the approval the page shown pressed, which its box says until the
    /// page is shown again or pressed again.
    pub refused: Option<Box<overcoil_protocol::envelope::ProtocolError>>,
    /// The run ahead that kept the offer page shown from being taken, as the runtime named it,
    /// until it ended.
    pub offer_behind: Option<String>,
    /// Whether the offer pressed is taken by Run both, which first allows its command several runs.
    pub run_both: bool,
    /// The decline's note, while the person writes it.
    pub note: Option<String>,
    /// Whether the page shown shows its Run block's code; hidden each time a page is shown.
    pub code_shown: bool,
    /// A run page whose confirmation ended, as it waited, with why.
    pub ended: Option<(overcoil_protocol::decisions::PendingRun, String)>,
    /// An import the person saved that left entries unsaved: its request as it waited, and each
    /// entry that gave no value, which its page shows until the person's Done.
    pub saved_import: Option<(
        overcoil_protocol::decisions::PendingRequest,
        Vec<overcoil_protocol::decisions::SecretImportFailure>,
    )>,
    /// What Fix with's last press on the settings file's problems did, in the words the page
    /// says it in.
    pub settings_fix_done: Option<String>,
    /// A Fix with press on the settings file's problems handed to the platform, until it reports
    /// what it started.
    pub settings_fix_handing: Option<FixHanding>,
}

impl Default for DecisionModel {
    fn default() -> Self {
        Self {
            open: false,
            at: None,
            known: BTreeSet::new(),
            requests: Vec::new(),
            settings: Vec::new(),
            slots: None,
            files: BTreeMap::new(),
            not_now: BTreeSet::new(),
            review: None,
            shown: None,
            steps: None,
            step_summaries: BTreeMap::new(),
            pressed: None,
            challenge: None,
            value_wait: None,
            stage: ApprovalStage::Deciding,
            refused: None,
            note: None,
            offer_behind: None,
            run_both: false,
            code_shown: false,
            ended: None,
            saved_import: None,
            settings_fix_done: None,
            settings_fix_handing: None,
        }
    }
}

/// The menu, a run's result window and the app's windows (`spec/design/core-screens.md`).
#[derive(Debug)]
pub(crate) struct WindowsModel {
    /// Whether the core has read what the menu shows.
    pub menu_read: bool,
    /// Whether `overcoil://menu` arrived before the core read whether there is a menu, as when
    /// the link started the app: the menu opens with the snapshot that first holds it.
    pub menu_asked: bool,
    /// Whether the menu is on the screen, as the shell last said.
    pub menu_on_screen: bool,
    /// Until when the timer reads the helper's notification settings again after the person
    /// pressed the menu row's button, in milliseconds since the epoch.
    pub notifications_followed_until: Option<i64>,
    /// The latest runs `history.list` reported, newest first.
    pub runs: Vec<overcoil_protocol::ops::HistoryEntry>,
    /// The records of the listed runs and of the flows that handed a listed run off, by run ID;
    /// none for a run the runtime refuses to report.
    pub records: BTreeMap<String, Option<Run>>,
    /// Each running flow's place among its top-level steps, and how many there are.
    pub flow_steps: BTreeMap<String, (usize, usize)>,
    /// What the core read of each running flow's run beside its record: its graph, its step
    /// rows and its step runs' results, which a stopped flow's clean-up page shows.
    pub flows: BTreeMap<String, super::flow_run::FlowRunModel>,
    /// How far the output of each running flow's step runs had come, by run ID.
    pub output_seen: BTreeMap<String, super::flow_run::OutputSeen>,
    /// The saved secrets, as `secret.list` last said; none when the runtime doesn't serve it.
    pub secrets: Option<Vec<overcoil_protocol::ops::SecretEntry>>,
    /// Every client `client.list` last listed; none when the runtime doesn't serve it.
    pub clients: Option<Vec<ClientEntry>>,
    pub result: Option<ResultWindowModel>,
    pub secrets_open: bool,
    pub schedules_open: bool,
    pub commands_open: bool,
    pub connections_open: bool,
    /// The secret whose Replace field is open.
    pub replacing: Option<String>,
    /// The secret whose deletion the question asks about.
    pub deleting: Option<String>,
    /// The add row's name as typed; the row is always there, so it starts empty.
    pub adding: String,
    /// Whether the add row's secure field holds anything, as the shell says; never its value.
    pub adding_value: bool,
    /// Whether the save on its way is the add row's, which empties the row once it is saved.
    pub adding_saving: bool,
    /// The root whose removal the Commands window's question asks about.
    pub removing_root: Option<String>,
    /// The window whose button made the decision on its way.
    pub at: WindowKind,
    /// The decision a window's button pressed, while it asks for Touch ID or is on its way.
    pub pressed: Option<WindowPress>,
    pub challenge: Option<overcoil_protocol::presence::PresenceChallenge>,
    /// The root ID a folder's challenge drew, which its registration carries back.
    pub root_id: Option<String>,
    /// The Replace field's or the add row's save that waits for the shell to send the value,
    /// with the assertion it carries when the settings file asks presence for secrets.
    pub value_wait: Option<ValueWait>,
    pub stage: ApprovalStage,
    /// The runtime's words for the last decision it refused, in the window that made it.
    pub refusal: Option<(WindowKind, String)>,
    /// The question whether running flows stop or finish, while it asks.
    pub stop: Option<StopModel>,
    /// The commands whose Run was pressed in the Commands window and not answered yet, by ID.
    pub starting: BTreeSet<String>,
    /// The listed runs the Commands window has seen ended since it opened, by run ID, each with
    /// the instant its row began to say how it ended; none for one that says nothing, as one
    /// that ended before the window opened.
    pub ends_seen: BTreeMap<String, Option<i64>>,
    /// The question whether to stop a run, while it asks, and where.
    pub stop_run: Option<StopRunAsk>,
    /// Whether the folder panel answers Add folder rather than setup's folder step.
    pub adding_folder: bool,
    /// The Schedules window's edit panel, under the one row it edits.
    pub editing: Option<super::schedule_edit::TimingEditModel>,
}

impl Default for WindowsModel {
    fn default() -> Self {
        Self {
            menu_read: false,
            menu_asked: false,
            menu_on_screen: false,
            notifications_followed_until: None,
            runs: Vec::new(),
            records: BTreeMap::new(),
            flow_steps: BTreeMap::new(),
            flows: BTreeMap::new(),
            output_seen: BTreeMap::new(),
            secrets: None,
            clients: None,
            result: None,
            secrets_open: false,
            schedules_open: false,
            commands_open: false,
            connections_open: false,
            replacing: None,
            deleting: None,
            adding: String::new(),
            adding_value: false,
            adding_saving: false,
            removing_root: None,
            at: WindowKind::Commands,
            pressed: None,
            challenge: None,
            root_id: None,
            value_wait: None,
            stage: ApprovalStage::Deciding,
            refusal: None,
            stop: None,
            starting: BTreeSet::new(),
            ends_seen: BTreeMap::new(),
            stop_run: None,
            adding_folder: false,
            editing: None,
        }
    }
}

/// The question whether to stop a run: the run it names and the surface it asks in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StopRunAsk {
    pub run_id: String,
    pub at: StopRunPlace,
}

/// Where the question whether to stop a run asks: under the run's row in the menu's Running,
/// under its command's row in the Commands window, or above the footer of its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopRunPlace {
    Menu,
    Commands,
    Result,
}

/// Which window a decision or a refusal belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowKind {
    Result,
    Secrets,
    Schedules,
    Commands,
    Connections,
}

impl WindowKind {
    /// The window as an effect names it.
    pub(crate) fn window(self) -> AppWindow {
        match self {
            Self::Result => AppWindow::Result,
            Self::Secrets => AppWindow::Secrets,
            Self::Schedules => AppWindow::Schedules,
            Self::Commands => AppWindow::Commands,
            Self::Connections => AppWindow::Connections,
        }
    }
}

/// What a window's button pressed: a decision, or a folder's registration, whose challenge
/// draws its root ID.
#[derive(Debug, Clone)]
pub(crate) enum WindowPress {
    Decision(Box<super::channel::Decision>),
    Root(overcoil_protocol::decisions::RootDecision),
}

/// A run's result window: the run as `read_run` read it, whether the whole log shows, and Fix
/// with's note.
#[derive(Debug)]
pub(crate) struct ResultWindowModel {
    pub run: RunModel,
    pub whole: bool,
    pub note: String,
    /// What Fix with's last press did, in the words the box says it in.
    pub fix_done: Option<String>,
    /// A Fix with press handed to the platform, until it reports what it started.
    pub fix_handing: Option<FixHanding>,
    /// The run Run again asked for while it waits for the person's confirmation: once confirmed
    /// the window shows it, and declined or expired the window keeps this run.
    pub follows: Option<String>,
    /// The instant, by the core's clock, until which Run again takes no press: a second after the
    /// window saw the run it shows end, so a second press meant for Stop, which Run again
    /// replaces, starts nothing. None for a window opened on a run that had already ended.
    pub again_from: Option<i64>,
    /// The flows' results the person came through to this step's, the nearest last; empty for a
    /// result opened any other way.
    pub came_from: Vec<CameFrom>,
    /// The texts shown whole though they are long, by the path their Open opens.
    pub unfolded: BTreeSet<String>,
}

/// A flow's result the back row shows again: its run and its title.
#[derive(Debug, Clone)]
pub(crate) struct CameFrom {
    pub run_id: String,
    pub title: String,
    /// What was unfolded in it, which it shows again.
    pub unfolded: BTreeSet<String>,
}

/// A Fix with press the platform is performing: its target and the fix prompt, which a fallback
/// copies.
#[derive(Debug, Clone)]
pub(crate) struct FixHanding {
    pub target: super::state::FixTarget,
    pub prompt: String,
}

/// The question whether running flows stop or finish: the decision it holds, and how many
/// flows were found running, none when it asks because a run that could be one went unread.
#[derive(Debug, Clone)]
pub(crate) struct StopModel {
    pub kind: StopKind,
    pub flows: usize,
}

#[derive(Debug, Clone)]
pub(crate) enum StopKind {
    /// Pausing these schedules.
    Pause(Vec<String>),
    /// Disconnecting a client, by the name it goes by.
    Disconnect { principal_id: String, name: String },
}

/// What a waiting command's current file names: the secret names in the order of the variables
/// they fill, as `command.show` reported them for its full-file revision, and for a flow the
/// command ID of each command it runs, as `command.graph` reported them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandFile {
    pub full_file_revision: String,
    pub secrets: Vec<String>,
    /// The commands a flow runs, its sub-flows' included, each once; empty for any other
    /// command, and for a flow whose graph the runtime didn't serve or refused. A step names its
    /// child by ID, so they change only with the flow's file or one of `flows`.
    pub children: Vec<String>,
    /// The full-file revision of each sub-flow's file `children` was read from, by command ID.
    pub flows: BTreeMap<String, String>,
}

/// What flows left for the person, as `offer.list` last said, and the facts that name it: the
/// flow runs it and the waiting step runs name, with the runs up to the one that started each,
/// as `run.status` gave them, and each such flow's graph, read once and again with each full
/// refresh.
#[derive(Debug, Default)]
pub(crate) struct PersonModel {
    /// The open offers and the waiting steps parked on the person, newest first; empty when the
    /// runtime doesn't serve `offer.list` or refuses it.
    pub listed: Vec<PendingPerson>,
    /// Flow runs by run ID.
    pub runs: BTreeMap<String, Run>,
    /// Each flow's graph by command ID; none when the runtime describes none.
    pub graphs: BTreeMap<String, Option<CommandGraphResult>>,
}

/// An offer being taken: the offer as `offer.list` listed it, its command as `command.show` and, for a
/// flow, `command.graph` described it, the preview for its inputs, each sensitive input the
/// person entered again, which never leaves this model but for the decision's frame, how the
/// offer closed when the runtime said so, and the runtime's refusal of the last attempt.
#[derive(Debug)]
pub(crate) struct OfferSheetModel {
    pub offer: PendingPerson,
    pub child: Option<CommandShowResult>,
    pub preview: Option<RunPreviewResult>,
    pub entered: BTreeMap<String, super::channel::SecretInput>,
    pub problem: Option<String>,
}

/// The steps on the background item the core asked a shell for while the runtime was away,
/// each at most once until the runtime is reached again.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackgroundSteps {
    pub registration: bool,
    pub restart: bool,
}

/// A command's latest runs that ended the same way, which Needs you shows as one item
/// (`ARCHITECTURE.md` section 9.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailureGroup {
    /// The latest of them.
    pub run_id: String,
    /// How many ended that way, newest first without a run between them that ended otherwise.
    pub count: u64,
    /// The summary they share, which names the state and why.
    pub summary: String,
    /// When the earliest of them was requested.
    pub since: String,
    /// Why they ended that way, in words, from the latest one's record: its exit code or signal,
    /// running out of time, or an interruption; none when its record couldn't be read or says no
    /// more than the summary does.
    pub cause: Option<String>,
}

/// A command's latest run, whose process finished while its routine reports the task unfinished
/// or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TaskProblem {
    pub run_id: String,
    /// The routine reports its task failed, rather than unfinished.
    pub failed: bool,
    /// A schedule asked for the run; only such a run is a problem in Needs you.
    pub scheduled: bool,
    /// When the run was recorded.
    pub at: String,
    /// The command's latest runs as `history.list` gave them, newest first, this one first: the
    /// problem's recent history.
    pub recent: Vec<HistoryEntry>,
}

/// One flow a withdrawn requester started that is running, as the dialog lists it: its run, its
/// title, the title of the flow that handed it off when one did, and the titles of the steps it
/// is running now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningFlowModel {
    pub run_id: String,
    pub title: String,
    pub handed_off_by: Option<String>,
    pub started: bool,
    pub steps: Vec<String>,
}

/// One agent host's connection from its card (`spec/protocol/principals.md`, connecting an agent
/// host in the app). The key is never here: it lives only between being drawn and the credential
/// file being written.
#[derive(Debug)]
pub(crate) struct AgentConnectModel {
    pub host: super::state::AgentHost,
    pub stage: AgentStage,
    /// Whether the press was setup's rather than the Connections window's.
    pub in_setup: bool,
    /// Whether the switch beside the press was on when the person pressed it, so its enrollment
    /// lets the host run low-risk commands without approval.
    pub runs: bool,
    /// The enrollment this connection began, the only one it ever approves, while it may still
    /// wait.
    pub begun: Option<BegunEnrollment>,
    /// The decision fixed when the enrollment began, which the challenge binds and the assertion
    /// goes with.
    pub decision: Option<EnrollClient>,
    pub challenge: Option<PresenceChallenge>,
}

/// Where a host's connection stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentStage {
    /// The official installer runs.
    Installing { phase: super::state::InstallPhase },
    /// The installer failed, or the host still wasn't found after it.
    InstallFailed {
        failure: super::state::InstallFailure,
    },
    /// The shell adds Overcoil's server to the host's configuration.
    Configuring,
    /// The Touch ID dialog is up for the enrollment it began.
    Authenticating,
    /// The decision is on its way.
    Sending,
    /// Connecting failed, with the sentence the card says.
    Failed { message: String },
}

impl AgentStage {
    /// Whether a press is under way, so the card offers nothing to press.
    pub fn in_progress(&self) -> bool {
        matches!(
            self,
            Self::Installing { .. } | Self::Configuring | Self::Authenticating | Self::Sending
        )
    }
}

/// The IDs the app's own `client.enroll.begin` returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BegunEnrollment {
    pub enrollment_id: String,
    pub principal_id: String,
}

/// The clients as the runtime reported them, which setup's connect step and the Connections
/// window read, and the approval of a request once the person pressed Connect. The requests waiting for the person
/// are `Model::enrollment_requests`.
#[derive(Debug, Default)]
pub(crate) struct ClientsModel {
    /// The enrolled and revoked clients, or none when the runtime doesn't serve `client.list`.
    pub clients: Option<Vec<ClientEntry>>,
    pub approval: Option<EnrollmentApprovalModel>,
}

/// The approval of one request: the decision fixed when the person pressed Approve, which the
/// challenge binds and which is sent unchanged with the assertion, and the challenge once one was
/// issued.
#[derive(Debug)]
pub(crate) struct EnrollmentApprovalModel {
    pub decision: EnrollClient,
}

/// Approving unchanged commands again after a re-trust: what the person unchecked, the step the
/// challenge was issued for, which is the step sent once they authenticate, and the stage.
#[derive(Debug)]
pub(crate) struct ReapprovalModel {
    pub unchecked: BTreeSet<String>,
    pub step: Vec<AdmissionDecision>,
    pub challenge: Option<PresenceChallenge>,
    pub stage: ApprovalStage,
}

/// The recovery from integrity lockdown while it is open: the clients the store holds, the
/// resolution the person selected and the challenge issued for it, once they pressed Recover.
#[derive(Debug)]
pub(crate) struct RecoveryModel {
    /// The enrolled and revoked clients `client.list` named when the recovery opened.
    pub clients: Vec<ClientEntry>,
    /// None until the person selects one: the page preselects nothing.
    pub selected: Option<RecoveryResolution>,
    pub challenge: Option<PresenceChallenge>,
    pub stage: RecoveryStage,
}

#[derive(Debug)]
pub(crate) struct ReviewModel {
    pub show: CommandShowResult,
    /// The file's source, or none when the runtime didn't serve `command.source`.
    pub source: Option<CommandSourceResult>,
    /// What `profile.show` answered for each profile the file lists, in its order, when the
    /// page was read. The approval names each at the revision read here, so it names the
    /// revisions in force when the person read the page, and the runtime refuses it with
    /// `revision_conflict` if one changed since (`spec/policy/decisions.md`, `decision.admit`).
    pub profiles: Vec<(String, ProfileLookup)>,
    /// The policy the approval records: the file's run setting's.
    pub policy: RunPolicy,
    pub grants: Vec<GrantChoice>,
    /// The engine's status for the command's current version and examples revision, as
    /// `example.list` reports it; none without saved examples or when the runtime lists none.
    pub examples: Option<overcoil_protocol::ops::ExampleVerification>,
    /// Which inputs Run on its own allows.
    pub scope: ScopeChoice,
    /// The inputs an `exact` scope in force allowed, when none of them is masked, so a
    /// re-approval can allow exactly them again.
    pub inputs_in_force: Option<overcoil_protocol::ops::BoundInputs>,
    /// How many saved cases `example.list` lists for the command.
    pub example_cases: usize,
    /// The slots `secret.list` lists, each of which has a value; none when it wasn't served.
    pub valued_slots: Option<std::collections::BTreeSet<String>>,
    /// The revision an approval last covered, when it isn't the one under review.
    pub approved: ApprovedSource,
    /// What a flow's review read of its graph, children and sub-flows; none for any other
    /// command.
    pub flow: Option<super::flow_review::FlowReviewModel>,
    /// How many flows use the command, or none when the runtime didn't list them.
    pub used_by: Option<usize>,
    /// What `admission.forecast` read for the choices as they stand.
    pub forecast: super::flow_approval::ForecastRead,
}

/// The revision an approval last covered, which the review compares the code with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ApprovedSource {
    /// No approval covered an earlier revision of the command.
    None,
    /// The runtime served that revision's file.
    Kept(CommandSourceResult),
    /// The store no longer keeps that revision's bytes, or the runtime didn't serve them.
    Unkept,
}

/// What `profile.show` answered for one name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ProfileLookup {
    /// A stored profile, or a shipped preset nobody has granted.
    Shown(ProfileShowResult),
    /// `not_found`: neither stored nor shipped.
    NotFound,
    /// The runtime doesn't serve `profile.show`.
    Unserved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GrantChoice {
    pub slot: String,
    pub variable: String,
    pub granted: bool,
}

#[derive(Debug)]
pub(crate) struct RunModel {
    pub run: Run,
    pub title: String,
    pub chunks: Vec<Chunk>,
    /// The result, or none when the runtime didn't serve `result.get`.
    pub result: Option<ResultGetResult>,
    /// The title of the flow that handed the run off, for a detached run whose flow's run the
    /// runtime gives; none for any other run.
    pub handed_off_by: Option<String>,
    /// For a flow's run that ended with a step that failed, the first that did and why; none for
    /// any other run.
    pub failed_step: Option<String>,
    /// The files the window shows, and the links and rows of a flow's steps.
    pub shown: ShownFiles,
    /// What the core read of a flow's run: its steps; none for any other run.
    pub flow: Option<super::flow_run::FlowRunModel>,
}

/// What a result shows of the files its run, or a flow's steps, named.
#[derive(Debug, Default)]
pub(crate) struct ShownFiles {
    /// Each file with its whole text, escaped, or none for one that keeps its card.
    pub files: Vec<(super::result::Deliverable, Option<String>)>,
    /// The reports of a flow's steps whose files and links it shows; empty for any other run,
    /// whose own report holds its links.
    pub reports: Vec<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug)]
pub(crate) struct SheetModel {
    pub show: CommandShowResult,
    pub values: BTreeMap<String, String>,
}

impl Model {
    /// `<support>/exports/raycast`, the folder the person adds to Raycast.
    pub fn raycast_folder(&self) -> String {
        crate::client::Paths::new(&self.support)
            .raycast_exports()
            .to_string_lossy()
            .into_owned()
    }

    /// A path with the login home at its start written as `~`, as a person reads it; the path
    /// as it is when it lies elsewhere or the home is unknown.
    pub(crate) fn under_home<'a>(&self, path: &'a str) -> std::borrow::Cow<'a, str> {
        let rest = self
            .home
            .as_deref()
            .filter(|home| !home.is_empty() && *home != "/")
            .and_then(|home| path.strip_prefix(home));
        match rest {
            Some("") => "~".into(),
            Some(rest) if rest.starts_with('/') => format!("~{rest}").into(),
            _ => path.into(),
        }
    }

    /// The entry a row reference names.
    pub fn command(&self, reference: &str) -> Option<&CommandEntry> {
        self.commands
            .iter()
            .find(|entry| reference_of(entry) == reference)
    }

    /// The client that wrote the command's current version, by the name it goes by:
    /// only for a version a client wrote through Overcoil and a client `client.list` names.
    pub fn writer(&self, entry: &CommandEntry) -> Option<&str> {
        let revision = entry.core.current_revision.as_ref()?;
        if revision.origin != RevisionOrigin::ManagedWrite {
            return None;
        }
        let principal = revision.principal_id.as_deref()?;
        self.principals.get(principal).map(String::as_str)
    }

    /// The principals the command list names that `client.list` hasn't been asked for yet: the
    /// writers of commands and the proposers of schedules.
    pub fn principals_to_name(&self) -> Vec<String> {
        let writers = self
            .commands
            .iter()
            .filter_map(|entry| entry.core.current_revision.as_ref())
            .filter(|revision| revision.origin == RevisionOrigin::ManagedWrite)
            .filter_map(|revision| revision.principal_id.as_deref());
        let proposers = self
            .schedules
            .iter()
            .filter_map(|schedule| schedule.proposed_by.as_deref());
        writers
            .chain(proposers)
            .filter(|principal| {
                !self.principals.contains_key(*principal)
                    && !self.principals_unnamed.contains(*principal)
            })
            .map(str::to_owned)
            .collect()
    }

    /// The title of the command with this ID, else the name the runtime gave for it.
    pub fn title_for(&self, command_id: &str, name: &str) -> String {
        self.commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(command_id))
            .map(title_of)
            .unwrap_or_else(|| name.to_owned())
    }

    /// The title of the command a summary names: the catalogue's while the command is in it;
    /// otherwise the title the summary carries, which for a run is the one it was requested
    /// under, so a run of a command removed since keeps its title; then its name; then its ID.
    pub fn summary_title(&self, command: &CommandSummary) -> String {
        let fallback = [command.title.as_deref(), Some(command.name.as_str())]
            .into_iter()
            .flatten()
            .find(|text| !text.is_empty())
            .unwrap_or(command.id.as_str());
        self.title_for(&command.id, fallback)
    }

    /// Whether the command's file is gone from a folder Overcoil can read: its entry is
    /// `missing`, not archived, and `root.list` reports its folder `available`. Such a command
    /// has no row in the Commands window and counts nowhere (`spec/design/core-screens.md`, the
    /// Commands window); an archived one is listed apart, and one in a folder that can't be read
    /// keeps its row, so a folder briefly out of reach hides nothing.
    pub fn file_gone(&self, entry: &CommandEntry) -> bool {
        entry.core.catalogue_state == CatalogueState::Missing
            && entry.core.review_state != Some(ReviewState::Archived)
            && self
                .roots
                .iter()
                .any(|root| root.name == entry.core.root && root.state == RootState::Available)
    }

    /// Whether the command has a row under its folder's header in the Commands window: it has an
    /// ID, isn't archived and its file isn't gone. The menu's Commands counts exactly these.
    pub fn has_row(&self, entry: &CommandEntry) -> bool {
        entry.core.id.is_some()
            && entry.core.review_state != Some(ReviewState::Archived)
            && !self.file_gone(entry)
    }

    /// Whether the schedule shows in the Schedules window and its counts: every one but a
    /// schedule whose command's file is gone ([`Self::file_gone`]), which runs nothing while it
    /// is, and shows again once the file is back. A command listed at several paths is gone only
    /// when every one of them is.
    pub fn schedule_shown(&self, schedule: &ScheduleCore) -> bool {
        let mut entries = self
            .commands
            .iter()
            .filter(|entry| entry.core.id.as_deref() == Some(schedule.command_id.as_str()))
            .peekable();
        entries.peek().is_none() || !entries.all(|entry| self.file_gone(entry))
    }

    /// Where the command's file is on this Mac: its root's folder joined with its path, while
    /// the file is in its folder and the folder can be reached.
    pub fn file_path(&self, entry: &CommandEntry) -> Option<String> {
        if matches!(
            entry.core.catalogue_state,
            CatalogueState::Unavailable | CatalogueState::Missing
        ) {
            return None;
        }
        let root = self
            .roots
            .iter()
            .find(|root| root.name == entry.core.source.root)
            .filter(|root| root.state == RootState::Available)?;
        Some(format!(
            "{}/{}",
            root.path.trim_end_matches('/'),
            entry.core.source.path
        ))
    }

    /// The command's schedules.
    pub fn schedules_of(&self, command_id: &str) -> Vec<&ScheduleCore> {
        self.schedules
            .iter()
            .filter(|schedule| schedule.command_id == command_id)
            .collect()
    }
}

/// The reference a row carries: the command ID, or `root/path` for a file without one.
pub(crate) fn reference_of(entry: &CommandEntry) -> String {
    match &entry.core.id {
        Some(id) => id.clone(),
        None => format!("{}/{}", entry.core.source.root, entry.core.source.path),
    }
}

/// A command's title as the author wrote it, else its name, else its file.
pub(crate) fn title_of(entry: &CommandEntry) -> String {
    entry
        .authored
        .as_ref()
        .map(|authored| authored.title.clone())
        .or_else(|| entry.core.name.clone())
        .unwrap_or_else(|| file_name(&entry.core.source.path))
}

/// The last segment of a path inside a root.
pub(crate) fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}
