//! The snapshot a shell renders: `spec/design/core-screens.md` as data.
//!
//! Every panel and value carries its [`Provenance`], so the shell can set author and routine
//! claims apart from engine facts from the state alone. A value the engine
//! withholds is [`Displayed::Withheld`]; the em dash is the shell's. Every string a person reads is
//! here, from `strings`; a shell adds only the operating system's own idiom.

use serde::{Deserialize, Serialize};

use overcoil_protocol::decisions::RecoveryResolution;
use overcoil_protocol::ops::RunPolicy;
use overcoil_protocol::presence::PresenceMethod;

use super::action::Action;

/// Who is making a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    /// A statement from the command file, repeated and not verified.
    Author,
    /// A statement the routine wrote in its result file, repeated and not verified.
    Routine,
    /// A fact the engine resolved or observed.
    Engine,
}

/// A value that is shown, or that the engine will not repeat. The name keeps clear of the text
/// primitive every native text system has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Displayed {
    Shown { text: String },
    Withheld,
}

impl Displayed {
    pub fn shown(text: impl Into<String>) -> Self {
        Self::Shown { text: text.into() }
    }

    /// Shown when `value` is present, withheld otherwise.
    pub fn from_option(value: Option<impl Into<String>>) -> Self {
        match value {
            Some(text) => Self::shown(text),
            None => Self::Withheld,
        }
    }

    /// The shown text, or none.
    pub fn as_shown(&self) -> Option<&str> {
        match self {
            Self::Shown { text } => Some(text),
            Self::Withheld => None,
        }
    }
}

/// One value with its provenance. `quoted` values are data as it exists and are drawn in the
/// monospaced font; the rest is Overcoil's own voice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Value {
    pub text: Displayed,
    pub provenance: Provenance,
    pub quoted: bool,
}

impl Value {
    pub fn engine(text: impl Into<String>) -> Self {
        Self {
            text: Displayed::shown(text),
            provenance: Provenance::Engine,
            quoted: false,
        }
    }

    pub fn quoted(text: Displayed, provenance: Provenance) -> Self {
        Self {
            text,
            provenance,
            quoted: true,
        }
    }

    pub fn plain(text: Displayed, provenance: Provenance) -> Self {
        Self {
            text,
            provenance,
            quoted: false,
        }
    }
}

/// How a reported status reads, so a shell colors its chip without reading the status's
/// identifier. The label is always shown beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Success,
    Caution,
    Failure,
    Neutral,
}

/// The tone a status line takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum RowTone {
    Proposed,
    Attention,
    Failing,
    Done,
    Neutral,
}

/// A part of a line or a sentence the core composes, the one representation of words around an
/// instant: Overcoil's words, in the line's tone unless they carry their own; data the sentence
/// quotes, in the monospaced font; or an instant the shell formats in one of the forms of
/// `spec/design/core-screens.md` (days and times), with the system's formatters, in the line's
/// tone unless it carries its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StatusPart {
    Words {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<RowTone>,
    },
    Code {
        text: String,
    },
    Time {
        at: Timestamp,
        style: TimeStyle,
        #[uniffi(default = None)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<RowTone>,
        /// The core's words said before the instant only when the system names its day by its
        /// date rather than as today or tomorrow: the "on " of "first on Thursday, Oct 2",
        /// which "first today" leaves out.
        #[uniffi(default = None)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_date: Option<String>,
    },
}

/// A line of the core's words alone.
pub fn plain(text: impl Into<String>) -> Vec<StatusPart> {
    vec![StatusPart::Words {
        text: text.into(),
        tone: None,
    }]
}

/// `before`, the instant in `style`, then `after`, each empty word left out.
pub fn timed(
    before: impl Into<String>,
    at: impl Into<String>,
    style: TimeStyle,
    after: impl Into<String>,
) -> Vec<StatusPart> {
    let (before, after) = (before.into(), after.into());
    let mut parts = Vec::new();
    if !before.is_empty() {
        parts.push(StatusPart::Words {
            text: before,
            tone: None,
        });
    }
    parts.push(StatusPart::Time {
        at: Timestamp(at.into()),
        style,
        tone: None,
        on_date: None,
    });
    if !after.is_empty() {
        parts.push(StatusPart::Words {
            text: after,
            tone: None,
        });
    }
    parts
}

/// How the shell formats an instant, with the system's own formatters: the five forms of
/// `spec/design/core-screens.md` (days and times), and a span of time from now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum TimeStyle {
    /// From now: "in 4 min", "2 hours ago".
    Relative,
    /// Time: "10:31" for an instant of today, the day and time for one before.
    Clock,
    /// Day: "today", "tomorrow", else the weekday and the date, "Saturday, Oct 4".
    Day,
    /// Date: "Sep 18", with the year when it isn't this year's.
    Date,
    /// Day and time: "today at 8:30", "Saturday, Oct 4 at 10:00".
    DayAndClock,
    /// Recent: "9:00" for an instant of today, the short weekday within six days of today,
    /// "Fri", and otherwise the short date, "Sep 8", with the year when it isn't this year's.
    ClockOrShortDay,
    /// What is left until it: "12 more min".
    Left,
    /// What is left of a wait, on its own: "12 minutes left".
    Remaining,
}

/// An instant in RFC 3339 UTC form. The shell formats it with the system's date formatter, which
/// is the operating system's own idiom.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timestamp(pub String);

/// Something the shell performs natively on the person's behalf: the only way rendered content
/// reaches a URL, a file or System Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    OpenPath {
        path: String,
    },
    /// Put the text on the pasteboard, as it is: a run's output, or what a Copy control the
    /// state carries holds.
    CopyText {
        text: String,
        /// Echo this number with the pasteboard result for a control that requested feedback.
        #[serde(default)]
        request: Option<u64>,
    },
    /// Dispatch `CopiedEnded` once `ms` milliseconds have passed: the copy control just pressed
    /// says "Copied" until then, and reads as before once the action has been sent.
    EndCopiedAfter {
        ms: u64,
    },
    /// Dispatch `WindowAction::CommandsSendRun` for the command once this snapshot is drawn: its
    /// pressed Run shows the loader before the runtime is asked.
    SendRun {
        command_id: String,
    },
    /// Dispatch `RunEndShown` once `ms` milliseconds have passed: a command's row says how its
    /// run ended until then, and reads as before once the action has been sent.
    EndRunShownAfter {
        ms: u64,
    },
    /// Dispatch `AskingEnded` once `ms` milliseconds have passed: the row the person asked for
    /// notifications from says "Asking" at least until then.
    EndAskingAfter {
        ms: u64,
    },
    OpenSystemSettings {
        pane: SettingsPane,
    },
    /// Authenticate the person through LocalAuthentication for the decision that asked, closing
    /// the dialog after `seconds`, then dispatch `ConfirmPresence`, `PresenceCancelled` or
    /// `PresenceFailed` with `token`, which names this ask: the core gives the answer only to the
    /// decision that holds it. `password` says whether the account password may stand in for
    /// Touch ID, as the settings file's `presence.allow_password` in force says, since the
    /// runtime refuses an assertion made with it otherwise.
    AuthenticatePresence {
        reason: String,
        token: u64,
        seconds: u64,
        password: bool,
    },
    /// The person authenticated a secret's save: call `set_secret` with the value of the secure
    /// field whose Save was pressed, which only that call carries, or with an empty value when
    /// no field holds one, so the save ends saying so rather than waiting.
    SendSecretValue,
    /// Write `line` to the platform's log: something the core did by itself that no press
    /// answers, such as ending a wait that outlasted the Touch ID dialog. It never holds a
    /// secret's value or anything the person typed.
    Log {
        line: String,
    },
    /// Read the runtime helper's background item, then dispatch what
    /// `bindings::check_background` returns.
    CheckBackground,
    /// Register the background item, then dispatch what `bindings::register_background`
    /// returns.
    RegisterBackground,
    /// Start the helper launchd holds but that is not running, then dispatch what
    /// `bindings::restart_runtime` returns.
    RestartRuntime,
    /// Add Overcoil's server to the host's configuration, then dispatch what
    /// `bindings::configure_agent` returns.
    ConfigureAgent {
        host: AgentHost,
    },
    /// Read which agent hosts are on this Mac, starting nothing, then dispatch what
    /// `bindings::detect_agents` returns.
    DetectAgents,
    /// Read whether the Stream Deck app is on this Mac and the version of the plugin installed in
    /// it, reading two files and starting nothing, then dispatch what
    /// `bindings::check_stream_deck` returns.
    CheckStreamDeck,
    /// Open the plugin's installer in the app's bundle, `Contents/Resources/
    /// Overcoil.streamDeckPlugin`, with the Stream Deck app, which asks the person to install it
    /// (`spec/export/stream-deck.md`, installing).
    OpenStreamDeckInstaller,
    /// Find the agent hand-off targets installed and the person's default terminal, reading
    /// only (`spec/policy/fix-handoff.md`, targets and the terminal), then dispatch
    /// `FixTargetsFound`.
    FindFixTargets,
    /// Start what a Fix with press starts, through `bindings::hand_off_fix`, which finds the
    /// targets again, plans the launch and performs it, then dispatch what it returns.
    HandOffFix {
        handoff: FixHandoff,
    },
    /// Start what Fix with on the settings file's problems starts, through
    /// `bindings::hand_off_settings_fix`, which plans and performs it as a run's press is, then
    /// dispatch what it returns.
    HandOffSettingsFix {
        handoff: SettingsFixHandoff,
    },
    /// Run the host's official installer, dispatching `AgentInstallProgress` for each phase the
    /// installer's listener hears, then dispatch what `bindings::install_agent` returns.
    InstallAgent {
        host: AgentHost,
    },
    /// Ask the person for a folder with the system's folder panel, starting at `path` or where
    /// the nearest folder above it is, then dispatch `OnboardingFolderChosen` with the folder
    /// they chose, which the setup window takes too while it is open. Choosing nothing
    /// dispatches nothing.
    ChooseFolder {
        path: String,
    },
    /// Quit the app, from the menu bar extra's ⋯ menu. The runtime keeps running.
    QuitApp,
    /// Move this copy to the Applications folder through `bindings::move_to_applications`, then
    /// dispatch what it returns (`crate::moving`).
    MoveToApplications,
    /// Start the update of the release the updater staged at `staged_app` through
    /// `bindings::install_update`, then dispatch what it returns; once it started, the core asks
    /// the app to quit (`spec/scheduling/auto-update.md`, the swap).
    InstallUpdate {
        staged_app: String,
    },
    /// Read the app's own login item, then dispatch what `bindings::check_app_login_item`
    /// returns.
    CheckAppLoginItem,
    /// Register the app as its own login item, then dispatch what
    /// `bindings::register_app_login_item` returns.
    RegisterAppLoginItem,
    /// Unregister the app's own login item, then dispatch what
    /// `bindings::unregister_app_login_item` returns.
    UnregisterAppLoginItem,
    /// Hand a link the routine reported to the operating system, which opens it in the person's
    /// default browser. The core checked the address's form first; the shell passes the exact
    /// string and adds nothing.
    OpenUrl {
        url: String,
    },
    /// Bring the window forward with the keyboard: make Overcoil the active app and the window
    /// key. The person's action opened it or asked for it again, from the menu, a link, a press
    /// in another window or the app's launch. A window the core opens by itself, such as the
    /// decision window as a new proposal arrives, comes forward without taking the keyboard
    /// (the release walk's `decision-window-opens-quietly` scenario). Performed once the
    /// snapshot's windows are open.
    RaiseWindow {
        window: AppWindow,
    },
    /// Open the menu bar icon's menu, as a click on the icon does, for an `overcoil://menu` link.
    /// With the menu open, nothing.
    OpenMenu,
    /// Open the menu bar icon's menu, or close it while it shows, as a click on the icon does,
    /// for the menu's shortcut.
    ToggleMenu,
    /// Close the menu bar icon's menu, as a macOS menu closes once a row opens something: the
    /// person's action brought a window forward (`RaiseWindow`, which follows) or opened the
    /// settings file. The Appearance switch, which acts in place, leaves it open. With the menu
    /// closed, nothing.
    CloseMenu,
    /// Close the window: the person closed it, with its Done, its close button or Escape, or
    /// with a decision window's dismissal that decides nothing and leaves nothing to show. Only
    /// the person closes a window (`spec/design/visual-system.md`, the windows), so the shell
    /// closes one only on this, once the snapshot no longer holds its view; a view missing
    /// without it leaves the window showing what it last showed. The stop question, which its
    /// answer ends, closes with its view.
    CloseWindow {
        window: AppWindow,
    },
}

/// The menu's keyboard shortcut (`spec/storage/settings-file.md`, `menu_bar.shortcut`): the key
/// and the modifiers held with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Record)]
pub struct MenuShortcut {
    pub key: MenuShortcutKey,
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

/// The key a [`MenuShortcut`] presses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MenuShortcutKey {
    /// A letter by its place in the alphabet: 0 for A through 25 for Z.
    Letter {
        position: u8,
    },
    /// A digit, 0 to 9.
    Digit {
        digit: u8,
    },
    /// A function key, f1 to f12 as the file writes it.
    Function {
        number: u8,
    },
    Space,
}

impl From<overcoil_protocol::settings::Shortcut> for MenuShortcut {
    fn from(shortcut: overcoil_protocol::settings::Shortcut) -> Self {
        use overcoil_protocol::settings::ShortcutKey;
        let key = match shortcut.key {
            ShortcutKey::Letter(letter) => MenuShortcutKey::Letter {
                position: u8::try_from(u32::from(letter).saturating_sub(u32::from('a')))
                    .unwrap_or(u8::MAX),
            },
            ShortcutKey::Digit(digit) => MenuShortcutKey::Digit { digit },
            ShortcutKey::Function(number) => MenuShortcutKey::Function { number },
            ShortcutKey::Space => MenuShortcutKey::Space,
        };
        Self {
            key,
            control: shortcut.control,
            option: shortcut.option,
            shift: shortcut.shift,
            command: shortcut.command,
        }
    }
}

impl MenuShortcut {
    /// The shortcut as the settings file writes it, `option+command+o`.
    pub fn written(&self) -> String {
        use overcoil_protocol::settings::{Shortcut, ShortcutKey};
        let key = match self.key {
            MenuShortcutKey::Letter { position } => {
                ShortcutKey::Letter(char::from(b'a'.saturating_add(position)))
            }
            MenuShortcutKey::Digit { digit } => ShortcutKey::Digit(digit),
            MenuShortcutKey::Function { number } => ShortcutKey::Function(number),
            MenuShortcutKey::Space => ShortcutKey::Space,
        };
        Shortcut {
            control: self.control,
            option: self.option,
            shift: self.shift,
            command: self.command,
            key,
        }
        .written()
    }
}

/// One of the app's windows, as an effect names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum AppWindow {
    Decisions,
    Setup,
    Result,
    Secrets,
    Schedules,
    Commands,
    Connections,
    StopQuestion,
    MoveQuestion,
}

/// What the shell read of Stream Deck (`spec/export/stream-deck.md`, installing): whether its app
/// is on this Mac, and the `Version` of the Overcoil plugin's `manifest.json` in Stream Deck's
/// plugins folder, none when there is no plugin there or its manifest can't be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct StreamDeckFound {
    pub app_installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
}

/// Where the runtime helper's background item stands, as the platform last read it (decision
/// 0004). Only the app can read it, so only the app names the cause of an unreachable runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundStatus {
    /// Registered once and unregistered since.
    NotRegistered,
    /// launchd holds the helper's job and starts it at login.
    Enabled,
    /// The person switched the item off in System Settings.
    RequiresApproval,
    /// Never registered, or the helper is not in the bundle.
    NotFound,
    /// The platform could not say: no adapter, a process outside the app's bundle, or a status
    /// the platform does not name.
    Unknown,
}

/// The System Settings pane a control opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SettingsPane {
    FullDiskAccess,
    Notifications,
}

/// A readable error or message for the shell to show once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Notice {
    pub code: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
}

/// Where a decision that asks for presence stands, for the Touch ID area at the foot of its page
/// (`spec/design/visual-system.md`, the Touch ID area). macOS draws the dialog itself, with its
/// own password fallback and cancel; the area only says where the decision stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PresenceArea {
    pub status: PresenceStatus,
    /// What the area says while the dialog is up.
    pub waiting_title: String,
    pub waiting_detail: String,
}

/// Why a decision that asks for presence failed, set where the failure is known so nothing reads
/// it back from the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum FailureCause {
    /// The presence dialog failed; nothing was sent.
    PresenceFailed,
    /// The approval channel or the runtime refused the decision.
    Refused,
    /// No challenge could be had for the decision, or the page lacks a fact its decision
    /// records, so no dialog was asked for.
    NoChallenge,
}

/// The states of the Touch ID area. A cancelled dialog is `Ready` again with no message, since
/// nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PresenceStatus {
    /// The page's choices are offered.
    Ready,
    /// The system's dialog is up; every choice in the sheet is off.
    Waiting,
    /// The decision is on its way to the runtime; every choice in the sheet is off.
    Sending,
    /// The dialog failed: the ready state again, with the core's sentence. The platform's own
    /// error text never appears.
    Failed { message: String },
    /// The runtime or the approval channel refused the decision, or no challenge could be had:
    /// the ready state again, with the refusal's sentence. Nothing changed.
    Refused { message: String },
}

/// A surface that shows how long a run has run so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum RunningSurface {
    /// The menu's Running.
    Menu,
    /// The Commands window's rows.
    Commands,
    /// The result of a run under way.
    Result,
}

/// When the running times of one surface next read differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RunningTimeView {
    pub surface: RunningSurface,
    /// In Unix milliseconds: the first of its runs to complete another second, or another minute
    /// once its time is said in hours and minutes.
    pub changes_at: i64,
}

/// The whole snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct State {
    /// When the running times each surface shows next read differently; empty while none shows
    /// one. The shell dispatches `CountRunning` at the earliest instant of a surface that is on
    /// the screen, and never for one that isn't.
    #[uniffi(default = [])]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running_times: Vec<RunningTimeView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Notice>,
    /// Effects the last action asked for, in order. Cleared by the next action.
    pub effects: Vec<Effect>,
    /// The floating panel beside System Settings to drag Overcoil into the Full Disk Access
    /// list, from opening that pane while the grant isn't on until a status read finds it on or
    /// the person closes it.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_access_helper: Option<DiskAccessHelperView>,
    /// The decision window, while it is open (`spec/design/core-screens.md`, the decision
    /// window).
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_window: Option<DecisionWindowView>,
    /// The setup window, while it is open (`spec/design/core-screens.md`, onboarding).
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<SetupWindowView>,
    /// The appearance the windows and the menu draw in, from the settings file's `appearance`;
    /// none while the runtime hasn't said, when they follow the Mac's.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<AppearanceChoice>,
    /// The menu the icon opens, once the core has read what it shows or found the runtime
    /// unreachable, while the settings file's `menu_bar.show` doesn't turn the icon off.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu: Option<MenuView>,
    /// The keyboard shortcut that opens and closes the menu (`menu_bar.shortcut`), which the
    /// shell registers with the platform while the snapshot holds it: while the snapshot holds
    /// the menu and the settings file doesn't turn the shortcut off.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_shortcut: Option<MenuShortcut>,
    /// The question a copy opened outside the Applications folders asks once a launch: whether
    /// to move it there.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub move_question: Option<MoveQuestionView>,
    /// The question pausing schedules or disconnecting a client asks while flows run.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_question: Option<StopQuestionView>,
    /// A run's result in its own window, while it is open.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_window: Option<ResultWindowView>,
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets_window: Option<SecretsWindowView>,
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedules_window: Option<SchedulesWindowView>,
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands_window: Option<CommandsWindowView>,
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connections_window: Option<ConnectionsWindowView>,
}

/// The panel to drag Overcoil into System Settings' Full Disk Access list
/// (`spec/design/core-screens.md`, setup's Full Disk Access step): the app's icon, which the
/// shell makes the outer app bundle's file to drag, the instruction and the close button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DiskAccessHelperView {
    /// What to do with the icon beside it, over what it does.
    pub title: String,
    pub line: String,
    /// What a screen reader calls the icon that is dragged.
    pub item_label: String,
    /// The close button's label, for a screen reader and its help.
    pub close_label: String,
    pub close: Action,
}

// Parts more than one surface shows.

/// The outcome pair (`spec/design/visual-system.md`): what Overcoil saw beside what the routine
/// reports, never merged. A run whose process never started has no routine card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct OutcomePairView {
    pub saw_label: String,
    pub saw: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports: Option<TaskCardView>,
}

/// The routine's card: its label and the task outcome in words, tinted by its tone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TaskCardView {
    pub label: String,
    pub outcome: String,
    pub tone: Tone,
}

/// Whether a line of a diff is in both versions, only the approved one or only this one, or the
/// row between two hunks where kept lines are left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum LineMark {
    Same,
    Removed,
    Added,
    Gap,
}

/// One line of code: its number, counted from one (in the Run block, the block's own line; in a
/// diff, the file's line, in the approved file for a removed line, and for a gap the first line
/// it leaves out), its mark, its text, and whether a note points at it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct CodeLine {
    pub number: u64,
    pub mark: LineMark,
    pub text: String,
    pub noted: bool,
}

/// Which inputs an approval to run on its own allows: any its file accepts (an `any_valid`
/// scope), or exactly the ones the approval in force allowed (an `exact` scope over them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ScopeChoice {
    AnyInputs,
    InputsInForce,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PolicyOption {
    pub policy: RunPolicy,
    pub label: String,
    /// What it does, or why it isn't offered.
    pub description: String,
    pub selectable: bool,
    pub selected: bool,
    /// "Suggested", on the policy the registry proposes for the file's risk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ApprovalStage {
    /// The sheet is open and waits for the person to choose. A decision that requires presence
    /// is back here after the person cancelled the dialog, with no message.
    Deciding,
    /// The person asked for the decision; the shell is asking for Touch ID or the password.
    Authenticating,
    /// The decision is on its way to the runtime.
    Sending,
    /// The decision didn't go through: `cause` says why, and `message` is the sentence the sheet
    /// shows.
    Failed {
        cause: FailureCause,
        message: String,
    },
}

/// A supported agent host Overcoil connects in one press, as `agents::host_card` says where it
/// stands; setup's connect step words its card from this. Each card connects its own host, so
/// both can be connected in the same step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct HostOfferView {
    pub host: AgentHost,
    pub name: String,
    /// Where the host stands: "Connected", "Waiting for Touch ID", "Installing Claude Code",
    /// "Couldn’t install Claude Code", "Claude Code isn’t on this Mac yet." or "Not connected".
    pub status: String,
    /// The status's tone: success once connected, failure when installing or connecting failed.
    pub tone: Tone,
    /// Under the status: the reason in one sentence when installing or connecting failed, or what
    /// a request begun elsewhere means for Connect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// While the installer runs: how far it has come, in percent, from what it reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u32>,
    /// The card's one button, when it offers one: Connect, "Install Claude Code", Try again, or
    /// rejecting a request begun elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<HostButtonView>,
    /// Whether a client of the host is enrolled, which alone marks the card.
    pub connected: bool,
}

/// A host card's button: its label and the action it sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct HostButtonView {
    pub label: String,
    pub action: Action,
}

// Recovery from integrity lockdown.

/// The integrity lockdown and the person's recovery from it, on the decision window's recovery
/// page (`spec/design/core-screens.md`, lockdown): the first mismatch the runtime observed and
/// when, what the store holds, and the two resolutions of `spec/policy/chain.md` as a radio
/// list. Selecting one decides nothing; Recover asks for presence for the selected one, and the
/// core sends the decision when the shell reports the person authenticated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RecoveryView {
    pub title: String,
    pub intro: String,
    /// "No new runs can start" and what can cause the lockdown, under the head.
    pub stopped_title: String,
    pub stopped_line: String,
    pub cause_label: String,
    /// The cause, which a screen reader hears first.
    pub cause: String,
    /// What Overcoil found, as one paragraph: the cause, when it was observed, what it means,
    /// and that nothing after the first failed check is listed.
    pub found: Vec<StatusPart>,
    /// The label of what the store holds, which the sheet shows collapsed, and its summary.
    pub store_label: String,
    pub store_summary: String,
    /// What the store holds for the person to review before choosing: its folders, clients,
    /// commands and schedules, in that order.
    pub store: Vec<RecoveryGroup>,
    pub choices_label: String,
    /// Re-trusting the store, then resetting the chain.
    pub choices: Vec<RecoveryChoice>,
    /// Under the choices while neither is selected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices_note: Option<String>,
    /// Under Recover: what pressing it asks.
    pub footnote: String,
    /// The Touch ID area's primary button.
    pub recover_label: String,
    /// Whether Recover can be pressed: a resolution is selected and nothing waits on the dialog
    /// or the runtime.
    pub can_recover: bool,
    pub cancel_label: String,
    pub stage: RecoveryStage,
    /// Where the decision stands, for the sheet's Touch ID area.
    pub presence_area: PresenceArea,
}

/// One kind of thing the store holds, with each one it lists, or the line for none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RecoveryGroup {
    pub label: String,
    pub entries: Vec<RecoveryEntry>,
    pub empty: String,
}

/// One thing the store holds: its name and a line about it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RecoveryEntry {
    pub name: String,
    pub detail: String,
}

/// One resolution the person can choose, as an option of the radio list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RecoveryChoice {
    pub resolution: RecoveryResolution,
    pub label: String,
    /// When to pick it, for the one to pick when unsure, then what it keeps and what it
    /// withdraws, every approval among it.
    pub detail: String,
    /// Whether this is the resolution the person selected, and Recover asks for.
    pub selected: bool,
}

/// Where the recovery stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum RecoveryStage {
    /// The person has not pressed Recover yet, or cancelled the dialog.
    Choosing,
    /// The person pressed Recover; the shell is asking for Touch ID or the password.
    Authenticating,
    /// The decision is on its way to the runtime.
    Sending,
    /// The decision didn't go through: `cause` says why, and `message` is the sentence the sheet
    /// shows.
    Failed {
        cause: FailureCause,
        message: String,
    },
}

// Approving unchanged commands again.

/// The commands whose files are unchanged since an approval the replaced chain recorded, offered
/// for approval again together after a re-trust (`spec/design/core-screens.md`, approving
/// unchanged commands again). Each row repeats that approval and nothing on it is editable; the
/// standing note says what Overcoil checked and what it can't rule out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ReapprovalView {
    pub title: String,
    pub subtitle: String,
    /// What Overcoil checked and what it can't rule out.
    pub intro: String,
    /// Each command offered, then each schedule its approval would reconnect, as checked rows.
    pub commands: Vec<ReapprovalRow>,
    /// "Review the exact approvals", over what each approval repeats as facts.
    pub approvals_label: String,
    pub approvals: Vec<AboutRowView>,
    /// That approving doesn't test, sandbox or verify the code, and how a schedule stays off.
    pub note: String,
    /// Why presence is asked, over the choices, and what asking does, under them; none while
    /// the settings file approves a version with no Touch ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence_footnote: Option<String>,
    pub cancel_label: String,
    /// Approve, naming how many commands are checked.
    pub approve_label: String,
    /// Whether any command is checked and nothing waits on the dialog or the runtime.
    pub can_approve: bool,
    pub review_label: String,
    pub stage: ApprovalStage,
    /// Where the decision stands, for the sheet's Touch ID area.
    pub presence_area: PresenceArea,
}

/// One command offered for approval again: its checked title, where its file is and how it runs,
/// and the schedules its approval would reconnect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ReapprovalRow {
    pub command_id: String,
    /// "\u{2611} Summarize support inbox", its mark as it is checked.
    pub title: String,
    /// "personal \u{b7} summarize-inbox.md \u{b7} runs on its own with saved inputs".
    pub detail: String,
    pub checked: bool,
    /// The command's title and policy, as a screen reader announces its checkbox.
    pub announcement: String,
}

/// One row of what a run rested on, in words around the instant it names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AboutRowView {
    pub label: String,
    pub value: Vec<StatusPart>,
}

/// One link button: the routine's label as inert text over the host Overcoil read from the
/// address, which is where the link really goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct LinkButtonView {
    /// The routine's label, plain text.
    pub label: String,
    /// The URL's host as written.
    pub host: String,
    /// The whole address, for the tooltip.
    pub url: String,
    /// The label, then "opens" and the host, so the host is heard before the label's claim.
    pub accessibility_label: String,
    /// "Open".
    pub open_label: String,
    /// Opens the link; the core checks its form again first.
    pub open: Action,
    /// "Copy link", the menu row's label, or "Copied" for a moment after the write succeeds.
    pub copy_label: String,
    /// Puts the whole address on the pasteboard.
    pub copy: Action,
    /// Whether Copy link succeeded a moment ago: its row says "Copied", and the button shows
    /// "Copied" as its tooltip, since the menu closes with the press.
    #[uniffi(default = false)]
    #[serde(default)]
    pub copied: bool,
}

/// One entry of captured output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputEntry {
    /// A line, numbered across both streams; `stderr` lines are drawn in standard error's color
    /// and marked in words for a screen reader.
    Line {
        number: u64,
        stderr: bool,
        line: crate::document::Line,
        /// Whether the output sheet's search finds the query in it.
        matched: bool,
    },
    /// Bytes the capture lost, in words.
    Gap { text: String },
}

/// What the shell reports after LocalAuthentication succeeded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PresenceResult {
    pub method: PresenceMethod,
    /// RFC 3339 UTC, from the platform clock at authentication.
    pub authenticated_at: String,
}

/// A coding agent's host that onboarding connects (`spec/mcp/clients.md`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, uniffi::Enum,
)]
#[serde(rename_all = "snake_case")]
pub enum AgentHost {
    ClaudeCode,
    Codex,
}

impl AgentHost {
    pub const ALL: [Self; 2] = [Self::ClaudeCode, Self::Codex];
}

/// What adding Overcoil's server to a host's configuration file did, by the file's path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum AgentConfiguration {
    Added { file: String },
    AlreadyPresent { file: String },
    Failed { file: String, message: String },
}

/// How far a host's official installer has come, as the process running it reports it: its
/// script downloading, the script running with the lines it has printed so far, and Overcoil
/// looking for the host again. The printed lines themselves never leave the process runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum InstallPhase {
    Downloading,
    Installing { lines: u32 },
    Checking,
}

/// Why installing a host failed, which its card says in one sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "failure", rename_all = "snake_case")]
pub enum InstallFailure {
    /// The download or the installer couldn't be started.
    NotStarted,
    /// Downloading the installer script failed, with the downloader's exit status.
    Download { status: i32 },
    /// The installer script ended with a failing exit status, or 128 and the signal that ended
    /// it.
    Installer { status: i32 },
    /// The installer ran past its time bound and was stopped.
    TimedOut,
    /// The installer finished, but the host still isn't where Overcoil looks for it.
    NotFound,
    /// This platform has no installer adapter.
    Unsupported,
}

/// What running a host's installer and looking for the host again came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum InstallOutcome {
    Installed,
    Failed { failure: InstallFailure },
}

/// Where setup's registration stands: the folder step's while a folder is registered alone, and
/// the review's while Set up sets everything up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum FolderStage {
    Editing,
    /// The person is being asked for Touch ID.
    Authenticating,
}

// The decision window (`spec/design/core-screens.md`, the decision window).

/// One thing waiting for the person: the key of a page of the decision window. The window pages
/// through them with each page that blocks another before it, otherwise oldest first; the
/// lockdown recovery, while the runtime reports one, is the only page.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, uniffi::Enum,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionPage {
    /// The recovery from integrity lockdown.
    Recovery,
    /// After a re-trust, approving the unchanged commands again together.
    Reapproval,
    /// A new or changed version waiting for its one tap.
    Command { command_id: String },
    /// A secret name a waiting command uses with nothing saved under it.
    Secret { name: String },
    /// A run waiting for the person's answer.
    Run { run_id: String },
    /// A flow's step parked on the person.
    Step {
        run_id: String,
        step: String,
        items: Vec<u16>,
    },
    /// An open offer a flow made.
    Offer { offer_id: String },
    /// A client asking to connect.
    Connect { enrollment_id: String },
    /// A client's request for a decision only the person makes.
    Request { request_id: String },
    /// The safety values one read of the settings file asks for that wait for the person.
    Settings { page_id: String },
    /// A stopped flow's clean-up steps, which the person may skip. It is opened only from the
    /// flow's row in the menu's Running, never by itself, and waits for nothing.
    Cleanup { run_id: String },
    /// The updater's failure, which stays until a later check ends well or the setting reads
    /// off; Done closes the window and decides nothing.
    Update,
    /// The settings file's lines the latest read didn't apply, or its one problem of the whole
    /// file, which stay while the runtime reports them; Done closes the window and decides
    /// nothing.
    SettingsProblems,
}

/// The window titled "Needs you", while it is open: the pager and the page shown. It has no
/// empty state, since it closes once nothing waits (`spec/design/core-screens.md`, the decision
/// window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DecisionWindowView {
    pub title: String,
    /// "1 of 3", while a page is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    pub previous_label: String,
    /// None on the first page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<Action>,
    pub next_label: String,
    /// None on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Action>,
    pub page: DecisionPageView,
    /// Closing the window or Escape: decides nothing.
    pub close: Action,
}

/// One page: who asked and when, the title, the facts, and a footer with one sentence of what
/// the decision covers, the button that dismisses it and the decision's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DecisionPageView {
    pub key: DecisionPage,
    /// "1 of 3, Fetch Slack feedback", for a screen reader as the page opens.
    pub announcement: String,
    pub asked: Vec<StatusPart>,
    pub title: String,
    pub body: DecisionBody,
    pub footer: String,
    /// Decline, Cancel, Not now or Dismiss; focus starts on it.
    pub dismiss: DecisionButton,
    /// The decision's button; absent when the page says why it can't be made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decide: Option<DecisionButton>,
    /// Why the decision can't be made, in place of its button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    /// The runtime's refusal of the approval the page pressed, as a box at the top of its body,
    /// in place of the footer's failure line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<RefusalBoxView>,
    pub stage: ApprovalStage,
    /// "Waiting for Touch ID", while the system's dialog is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    /// The note a decline sends the agent, while the person writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<DeclineNoteView>,
}

/// A refused approval (`spec/design/core-screens.md`, a refused approval): a box on the danger
/// fill inside the danger edge, its warning mark and title in the danger ink, the words
/// saying what happened, why and what to do, and the one next step that helps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RefusalBoxView {
    /// "It can’t be approved yet".
    pub title: String,
    pub text: String,
    /// The next step, as a small button: Open file, Read it again, Review or Show in Commands;
    /// absent when nothing on the page helps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<RefusalActionView>,
}

/// A refusal's next step: its label and what it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RefusalActionView {
    pub label: String,
    pub action: Action,
}

/// A page's button: its label, what it does, and whether it asks for Touch ID, which a screen
/// reader announces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DecisionButton {
    pub label: String,
    pub action: Action,
    pub touch_id: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_id_label: Option<String>,
    /// False while the decision is on its way or the dialog is up.
    pub enabled: bool,
}

/// The optional note a decline sends, and the decline itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DeclineNoteView {
    pub prompt: String,
    pub text: String,
    pub send_label: String,
    pub send: Action,
    pub back_label: String,
    pub back: Action,
}

/// What a page shows between its title and its footer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "uniffi records cross the boundary by value, so the settings problems page can't box its Fix with view"
)]
pub enum DecisionBody {
    Review { review: ReviewPageView },
    Changed { changed: ChangedPageView },
    Run { run: RunPageView },
    Secret { secret: SecretPageView },
    Access { access: CanCannotView },
    Connect { connect: ConnectPageView },
    Request { request: RequestPageView },
    Settings { settings: SettingsPageView },
    Secrets { secrets: SecretsPageView },
    Step { step: StepPageView },
    Cleanup { cleanup: CleanupPageView },
    Offer { offer: OfferPageView },
    Recovery { recovery: RecoveryView },
    Reapproval { reapproval: ReapprovalView },
    Update { update: UpdatePageView },
    SettingsProblems { problems: SettingsProblemsPageView },
}

/// The settings file's problems page (`spec/design/core-screens.md`, the settings file's
/// problems): the summary, one row per problem, the note on what Fix with hands over and the
/// words of the last press, and the footer's Open file and Fix with. Its heading and the line
/// naming the file and when it was read are the page's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SettingsProblemsPageView {
    pub line: String,
    pub rows: Vec<SettingsProblemRowView>,
    /// What Fix with hands the person's agent.
    pub note: String,
    /// "Open file", opening the settings file in the person's editor.
    pub open_file: WindowButtonView,
    /// Fix with's split button and its menu; `done` says what its last press did.
    pub fix_with: FixWithView,
}

/// One problem: the member's dotted name as the file writes it, or the file's name for a problem
/// of the whole file; "Line 12" when a line is at fault; and why the line isn't applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SettingsProblemRowView {
    pub member: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    pub reason: String,
}

/// The updater's failure page: the reason's whole line, and the installed version and the
/// release it tried, none when it names no release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct UpdatePageView {
    pub line: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<FactRowView>,
}

/// One fact row of a review page: its label and its values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FactRowView {
    pub label: String,
    pub values: Vec<FactValueView>,
    /// The glyph that leads the row, for the facts the design marks with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<FactIcon>,
}

/// What a fact row is about, which the glyph leading it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum FactIcon {
    Runs,
    Secret,
    Profile,
    Folder,
    Schedule,
    Buttons,
    Examples,
    File,
    Name,
}

/// One value of a fact row: its words, a note beside them, whether it is a chip or quoted in
/// the monospaced face, its tone, and what pressing it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FactValueView {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A line of its own under the value and its note, in the note's treatment, as parts the
    /// shell formats: a schedule's next run, "next tomorrow at 9:00". Empty for most values.
    #[uniffi(default = [])]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next_line: Vec<StatusPart>,
    /// The note's tone, when the note is a badge in it ("Saved", "Overcoil creates it"), rather
    /// than words beside the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_tone: Option<RowTone>,
    /// Whether a toned value's badge leads with its tone's mark, as "Passed · 2 of 2" does.
    #[serde(default)]
    pub marked: bool,
    pub chip: bool,
    pub code: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<RowTone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
}

/// The Run block, the page's last panel: its head ("Run · bash") with its two controls, the
/// code's toggle and "Open file", and, while the code is shown, its lines in the code treatment.
/// The code is hidden each time a page is shown (`spec/design/core-screens.md`, the decision
/// window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RunBlockView {
    pub head: String,
    pub lines: Vec<CodeLine>,
    /// Whether the lines are shown below the head.
    pub shown: bool,
    /// "Show code · 5 lines" while the code is hidden, "Hide code" while it shows.
    pub toggle_label: String,
    /// Shows or hides the code.
    pub toggle: Action,
    pub open_label: String,
    pub open: Action,
}

/// One step of a flow under review: its number, its child and how it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FlowDecisionStepLineView {
    pub number: String,
    pub child: String,
    pub runs: String,
    /// For a sub-flow approved with the flow, the commands inside it that the same tap approves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inner: Vec<FlowInnerCommandView>,
}

/// A command inside a sub-flow that the flow's tap approves with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FlowInnerCommandView {
    pub title: String,
    /// "uses slack_token", for one that names a saved secret or a profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses: Option<String>,
}

/// One dynamic edge of a flow under review (`spec/design/core-screens.md`, Review): the input a
/// step binds to a value decided at run time and what decides it, "caches.kinds ←
/// scan /clearable_kinds", which approving the flow accepts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FlowEdgeLineView {
    pub text: String,
    /// "from an agent", when an agent's output decides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A new command's review (`spec/design/core-screens.md`, Review).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ReviewPageView {
    /// The author's description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The notice under the description, led by the warning glyph, when the version runs
    /// `automatic` and its file's `risk` isn't `low`: "Its file marks it destructive, and it runs
    /// without asking you, on its schedule too." Absent for every other version.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// "Details", the facts' panel's heading.
    pub facts_label: String,
    pub facts: Vec<FactRowView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_block: Option<RunBlockView>,
    pub steps_label: String,
    pub steps: Vec<FlowDecisionStepLineView>,
    /// "Decided at run time", the dynamic edges' panel's heading.
    pub edges_label: String,
    pub edges: Vec<FlowEdgeLineView>,
    pub reacknowledges_label: String,
    pub reacknowledges: Vec<String>,
}

/// A changed command (`spec/design/core-screens.md`, Approve changed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ChangedPageView {
    /// The version approved and when, and that nothing runs until this one is approved.
    pub line: Vec<StatusPart>,
    /// The notice under the line, as a review page's ([`ReviewPageView::notice`]).
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    pub changes_label: String,
    pub changes: Vec<FactValueView>,
    /// The whole file's hunks against the file the approval in force covered, lines on
    /// `oc/removed` and `oc/added`; a screen reader says which each is.
    pub diff: Vec<CodeLine>,
    /// "Removed" and "Added", which a screen reader says before such a line.
    pub removed_label: String,
    pub added_label: String,
    /// What a screen reader says for the row between two hunks, in this diff and the children's.
    pub gap_label: String,
    pub file_name: String,
    pub open_label: String,
    pub open: Action,
    /// In the attention treatment, when the change makes the command need approval that didn't
    /// before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<String>,
    /// For a flow, each command it runs that changed and that its tap approves with it again,
    /// with what changed in it.
    pub children: Vec<ChangedChildView>,
    pub steps_label: String,
    pub steps: Vec<FlowDecisionStepLineView>,
    /// "Decided at run time", the dynamic edges' panel's heading.
    pub edges_label: String,
    pub edges: Vec<FlowEdgeLineView>,
    pub reacknowledges_label: String,
    pub reacknowledges: Vec<String>,
}

/// A command a changed flow runs that changed too, which the flow's tap approves with it again
/// (`spec/design/core-screens.md`, approve changed): a panel headed "Also approves “<title>”"
/// with the tag "changed", holding its file's diff against the file its approval covered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ChangedChildView {
    /// Echoed, never compared.
    pub command_id: String,
    pub label: String,
    pub tag: String,
    /// Lines on `oc/removed` and `oc/added`, as the page's own diff.
    pub diff: Vec<CodeLine>,
}

/// A run of a `touch_id` command (`spec/design/core-screens.md`, Run with Touch ID): the bound
/// inputs, sensitive ones masked, a carried-over target, and what will run, with escaped
/// characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RunPageView {
    pub line: String,
    pub target: Vec<FactRowView>,
    /// "Inputs", the inputs' panel's heading.
    pub inputs_label: String,
    pub inputs: Vec<FactRowView>,
    pub will_run_label: String,
    pub will_run: String,
    /// Why the page ended, once it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

/// A secret name with nothing saved under it (`spec/design/core-screens.md`, Save a secret). The
/// secure field is the shell's; its content never reaches the state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretPageView {
    pub name: String,
    pub line: String,
    /// "Value", over the field.
    pub value_label: String,
    /// What a screen reader calls the field.
    pub field_label: String,
    pub note: String,
}

/// What a client can do, each with a check, and what it can't, each with a cross.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct CanCannotView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    pub can: Vec<String>,
    pub cannot: Vec<String>,
}

/// A connection (`spec/design/core-screens.md`, Connect).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ConnectPageView {
    pub icon: ConnectIcon,
    pub line: String,
    /// The pairing code of a request the client began itself, which the person matches with
    /// the one the client shows; none for a request the app began from a Connect press.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<PairingCodeView>,
    pub can: Vec<String>,
    pub cannot: Vec<String>,
    /// For an agent's own request, the switch that lets it run commands without approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_runs: Option<AgentRunsSwitchView>,
}

/// The box a connect page shows a client's pairing code in: "Check that Raycast shows this
/// code." and the code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PairingCodeView {
    pub line: String,
    pub code: String,
}

/// The icon a connect page shows for its client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ConnectIcon {
    ClaudeCode,
    Codex,
    Raycast,
    StreamDeck,
    Other,
}

/// A client's request for a profile change, an artifact's deletion or protection, or a state
/// reset (`spec/design/core-screens.md`, Other pages): what the decision changes, as the
/// request holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RequestPageView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<Vec<StatusPart>>,
    /// The facts' panel's heading, for the requests the design gives one ("New limits").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts_label: Option<String>,
    pub facts: Vec<FactRowView>,
}

/// The safety values one read of the settings file asks for (`spec/design/core-screens.md`,
/// safety settings): the sentence under the title, then the panel headed "Changes" with one row
/// per change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SettingsPageView {
    pub line: String,
    pub changes_label: String,
    pub rows: Vec<SettingRowView>,
}

/// One change of a settings page: its scope and its badge on the top line, the key in the
/// monospaced face, the values in force and asked for, what the key does, and what it reaches
/// beyond it in the warning ink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SettingRowView {
    /// "Everywhere", "For <command>", "For the folder <name>", "For <client>" or "For the
    /// schedule <ID>".
    pub scope: String,
    /// "Looser" or "Stricter".
    pub badge: String,
    /// Whether the change is looser, which its badge draws on the warning fill.
    pub looser: bool,
    pub key: String,
    /// "From 300 to 600".
    pub from_to: String,
    /// What the key does, the catalogue's sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// "Reaches commands not yet written too" or "Removes what can’t be brought back".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// Saving secrets a client asked for, from a file or typed into the command line, and an import
/// that saved some of its entries (`spec/design/core-screens.md`, Saving secrets): where the
/// values come from, then each secret by the name it is saved under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretsPageView {
    /// The sentence under the title.
    pub line: String,
    /// "From", and where the values come from: a file's path, in the monospaced face, or
    /// "Entered on the command line".
    pub from_label: String,
    pub from: String,
    pub from_code: bool,
    /// "Saved as", the column of names.
    pub saved_as_label: String,
    /// "Copied from", the column of keys; absent for a typed value, which has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copied_from_label: Option<String>,
    pub rows: Vec<SecretsRowView>,
    /// Whether the page reports a save that is done, so its one button closes it.
    pub done: bool,
}

/// One secret on a secrets page: the name it is saved under, where in the file it comes from,
/// and a note under that: that it replaces a saved value, or why it wasn't saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretsRowView {
    pub slot: String,
    /// The key path, in the monospaced face, or "whole file"; absent for a typed value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub key_code: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_tone: Option<RowTone>,
    /// After an import that saved some entries, whether this one was saved, which a check or a
    /// cross before its name shows; none before the save.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<bool>,
}

/// A step of a waiting flow, as the waiting step's page lists them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DecisionStepLineView {
    pub number: String,
    pub title: String,
    pub state: String,
    pub waiting: bool,
    /// Where the step stands, which its mark shows beside the words.
    pub mark: StepLineMark,
}

/// Where a flow's step stands: done, failed, the one waiting, not reached, kept from finishing
/// by a stop, or a clean-up step that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum StepLineMark {
    Done,
    Failed,
    Waiting,
    Ahead,
    Stopped,
    Running,
}

/// A flow's waiting step (`spec/design/core-screens.md`, Waiting step).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct StepPageView {
    pub steps: Vec<DecisionStepLineView>,
}

/// A stopped flow's clean-up (`spec/design/core-screens.md`, Skip clean-up): its other steps as
/// the stop left them, then under the label its clean-up steps, numbered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct CleanupPageView {
    pub steps: Vec<DecisionStepLineView>,
    pub cleanup_label: String,
    pub cleanup: Vec<DecisionStepLineView>,
}

/// An offer a flow made: its child, its inputs and why it needs the person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct OfferPageView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub inputs: Vec<FactRowView>,
    /// The footer's parts while the command is already running, beside Later and Run both.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub already_running: Option<AlreadyRunningView>,
}

/// The footer of an offer whose command is already running, in parts, so a long title is cut at
/// its end and each sentence keeps to one line. The page's `footer` is the same words whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AlreadyRunningView {
    pub command: String,
    /// " is already running.", right after the title.
    pub runs: String,
    /// "Run both to allow several at once.", on the second line.
    pub both: String,
}

/// What a page of the decision window asks for, which a Needs you row's tile shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum WaitingIcon {
    /// A new version to approve.
    New,
    /// A changed version to approve.
    Changed,
    /// A secret to save.
    Secret,
    /// A run or a waiting step to answer.
    Run,
    /// A flow's offer, or the rest of its offers, to run or dismiss.
    Offer,
    /// A client asking to connect.
    Connect,
    /// A client's request, the recovery or the re-approval.
    Request,
    /// Something that went wrong and that only the person can put right: the updater's failure.
    Warning,
    /// Lines of the settings file that aren't applied.
    Settings,
}

/// A row of the menu's Needs you: a page waiting in the decision window, with its title, its
/// words and the page it opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct WaitingPageView {
    pub page: DecisionPage,
    /// What waits, which the row's tile shows.
    pub icon: WaitingIcon,
    pub title: String,
    pub words: String,
    pub open: Action,
}

// Setup (`spec/design/core-screens.md`, onboarding) and the settings file lines the app writes.

/// Where the settings file's `agent` opens: its program in a terminal, or its desktop app
/// (`spec/storage/settings-file.md`, `agent.open_in`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum OpenIn {
    Terminal,
    App,
}

/// The settings file's `appearance`, which the menu's Appearance switch writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceChoice {
    System,
    Light,
    Dark,
}

/// A terminal a terminal target opens in (`spec/policy/fix-handoff.md`, the terminal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum TerminalApp {
    Terminal,
    Iterm,
    Ghostty,
    Kitty,
    Warp,
}

impl TerminalApp {
    pub const ALL: [Self; 5] = [
        Self::Terminal,
        Self::Iterm,
        Self::Ghostty,
        Self::Kitty,
        Self::Warp,
    ];
}

/// A target an agent hand-off opens: an agent host and where it opens
/// (`spec/policy/fix-handoff.md`, targets).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Record)]
pub struct FixTarget {
    pub host: AgentHost,
    pub open_in: OpenIn,
}

/// The pages of setup, in order: the welcome, then its four steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SetupPage {
    Welcome,
    Folder,
    Connect,
    Permissions,
    /// Step 4 before anything is set up: what the person chose, and Set up, whose one Touch ID
    /// sets it all up. Shown only while no folder is registered.
    Review,
    Ready,
}

impl SetupPage {
    pub const ALL: [Self; 6] = [
        Self::Welcome,
        Self::Folder,
        Self::Connect,
        Self::Permissions,
        Self::Review,
        Self::Ready,
    ];

    /// The step's number, 1 to 4; none for the welcome. The review and the last page are both
    /// step 4.
    pub fn number(self) -> Option<u64> {
        match self {
            Self::Welcome => None,
            Self::Folder => Some(1),
            Self::Connect => Some(2),
            Self::Permissions => Some(3),
            Self::Review | Self::Ready => Some(4),
        }
    }

    pub fn next(self) -> Option<Self> {
        let at = Self::ALL.iter().position(|page| *page == self)?;
        Self::ALL.get(at + 1).copied()
    }

    pub fn previous(self) -> Option<Self> {
        let at = Self::ALL.iter().position(|page| *page == self)?;
        at.checked_sub(1).and_then(|at| Self::ALL.get(at).copied())
    }
}

/// The setup window, while it is open: the page it shows, and that page's view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupWindowView {
    pub page: SetupPage,
    /// "Step 1 of 4" over the steps; none on the welcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_label: Option<String>,
    /// The stepper's four segments, each filled once its step is reached; none on the welcome.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stepper: Vec<bool>,
    pub body: SetupBody,
    /// Back and the forward button; none on the welcome, whose Get started is its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<SetupNavView>,
    /// Sent each time the window becomes active: on the connect step, finding the agent
    /// hand-off targets and the default terminal again; none on the other pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activated: Option<Action>,
}

/// What a setup page holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "page", rename_all = "snake_case")]
pub enum SetupBody {
    Welcome { welcome: SetupWelcomeView },
    Folder { folder: SetupFolderView },
    Connect { connect: SetupConnectView },
    Permissions { permissions: SetupPermissionsView },
    Review { review: SetupReviewView },
    Ready { ready: SetupReadyView },
}

/// A tool setup's connect step offers, which the person chooses to connect when setup is set up.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, uniffi::Enum,
)]
#[serde(rename_all = "snake_case")]
pub enum SetupTool {
    ClaudeCode,
    Codex,
    Raycast,
    StreamDeck,
}

impl SetupTool {
    /// The tools in the order setup's cards show them and its decision connects them.
    pub const ALL: [Self; 4] = [
        Self::ClaudeCode,
        Self::Codex,
        Self::Raycast,
        Self::StreamDeck,
    ];

    /// The agent host the tool is, when it is one.
    pub fn host(self) -> Option<AgentHost> {
        match self {
            Self::ClaudeCode => Some(AgentHost::ClaudeCode),
            Self::Codex => Some(AgentHost::Codex),
            Self::Raycast | Self::StreamDeck => None,
        }
    }

    /// The tool an agent host is.
    pub fn of_host(host: AgentHost) -> Self {
        match host {
            AgentHost::ClaudeCode => Self::ClaudeCode,
            AgentHost::Codex => Self::Codex,
        }
    }
}

/// Step 4 before anything is set up: "Ready to set up", what the person chose as property
/// rows, and why the last Set up set nothing up when it didn't.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupReviewView {
    pub heading: SetupHeadingView,
    pub rows: Vec<FactRowView>,
    /// Where Set up's Touch ID dialog stands.
    pub stage: FolderStage,
    /// What wasn't set up and why, in the runtime's or the core's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A step's heading: its title over its line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupHeadingView {
    pub title: String,
    pub line: String,
}

/// The welcome: its heading, "Welcome to" before the brand's lockup, what Overcoil is, the four
/// steps of using it, and Get started in its footer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupWelcomeView {
    /// "Welcome to Overcoil": the window's title, and what a screen reader reads for the heading
    /// the lockup draws.
    pub title: String,
    /// "Welcome to", set before the brand's coil and wordmark.
    pub lead: String,
    pub wordmark: WordmarkView,
    pub line: String,
    pub steps: Vec<SetupWelcomeStepView>,
    pub start_label: String,
    pub start: Action,
}

/// One of the welcome's numbered steps: its number on the round badge, and what the person does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupWelcomeStepView {
    pub number: String,
    pub text: String,
}

/// Back, and the forward button with the Touch ID mark when it asks for Touch ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupNavView {
    pub back_label: String,
    pub back: Action,
    pub forward: SetupButtonView,
}

/// A button of setup: its label, whether it asks for Touch ID, whether it can be pressed now,
/// and what it sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupButtonView {
    pub label: String,
    pub touch_id: bool,
    pub enabled: bool,
    pub action: Action,
}

/// Step 1: the command folder, `~/Overcoil` or one the person chooses, and the example.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupFolderView {
    pub heading: SetupHeadingView,
    /// The folder's name, its last path component.
    pub name: String,
    /// Its path, written from the home folder when it is under it ("~/Overcoil").
    pub path: String,
    /// "· new folder" while nothing is at the path, so registering creates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// Change, which opens the system's folder panel; none once a folder is registered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<SetupButtonView>,
    /// The example's checkbox; none once a folder is registered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<SetupCheckView>,
    /// "Keep Overcoil up to date", the settings file's `auto_update` as the runtime holds it;
    /// none while the runtime doesn't report it (`spec/design/core-screens.md`, step 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<SetupCheckView>,
    /// "Run low-risk commands without asking", the person's one choice about them; none while
    /// the runtime doesn't report it, or while every command needs approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_risk: Option<SetupCheckView>,
    /// Where the Touch ID dialog stands while the registration asks for it.
    pub stage: FolderStage,
    /// Why the registration failed, in the runtime's or the core's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The updater's failure, as one Needs you row and its page show it
/// (`spec/design/core-screens.md`, updates).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct UpdateFailureView {
    pub title: String,
    /// The row's short form of the reason.
    pub detail: String,
    /// The page's whole line.
    pub line: String,
}

/// A checkbox: its title, its line, whether it is ticked and what toggles it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupCheckView {
    pub title: String,
    pub line: String,
    /// A second paragraph under the line.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub checked: bool,
    pub toggle: Action,
}

/// Step 2: a card for each tool, the restart notes for connected agents, and "Your agent".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupConnectView {
    pub heading: SetupHeadingView,
    pub cards: Vec<SetupToolCardView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// "Let agents run low-risk commands", which an agent host's Connect reads.
    pub agent_runs: AgentRunsSwitchView,
    /// "Your agent" and its menu, once a target is found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentChoiceView>,
    /// Raycast's folder and the step that adds it in Raycast, below the cards while Raycast is
    /// connected.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raycast_folder: Option<RaycastFolderView>,
}

/// The switch that lets an agent host run low-risk commands without approval, on setup's connect
/// step, on an agent's own Connect page and under an agent host not connected in the Connections
/// window: on until the person turns it off, and decided with the connection's one Touch ID
/// (`spec/policy/approval.md`, agents the person allows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AgentRunsSwitchView {
    pub title: String,
    pub detail: String,
    pub on: bool,
    /// Whether it can be turned; not while the press that read it is under way.
    pub enabled: bool,
    /// What turning it the other way sends.
    pub toggle: Action,
}

/// A tool's card: its name, where it stands, and its one action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupToolCardView {
    pub name: String,
    pub status: String,
    pub tone: Tone,
    pub connected: bool,
    /// How far the installer has come, in percent, while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u32>,
    /// Why the last press failed, or what a request begun elsewhere means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<SetupButtonView>,
    /// While the person chose the tool on setup's connect step, the check that takes the choice
    /// back: its label is its name and tooltip, and it asks for no Touch ID.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unchoose: Option<SetupButtonView>,
}

/// The folder Raycast finds Overcoil's commands in, and the one step the person takes in
/// Raycast to add it, since Raycast reads only the folders added in its own settings
/// (`spec/export/raycast.md`, where Raycast finds the shims).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RaycastFolderView {
    /// Where in Raycast the folder is added, then what to choose: two sentences, a line feed
    /// between them.
    pub step: String,
    /// How to reach a folder inside Library from Raycast's folder panel.
    pub hint: String,
    /// The folder, with `~` for the login home.
    pub path: String,
    /// "Copy path", the copy control's name and tooltip, or "Copied" for a moment after its
    /// press.
    pub copy_label: String,
    /// Puts the folder's whole path on the pasteboard.
    pub copy: Action,
    /// Whether Copy path succeeded a moment ago: it draws a check in place of its copy glyph
    /// and shows its tooltip, "Copied", without waiting for the pointer.
    #[uniffi(default = false)]
    #[serde(default)]
    pub copied: bool,
}

/// "Your agent": the default target in words, what choosing it does, and the menu of the
/// targets found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AgentChoiceView {
    pub title: String,
    pub line: String,
    /// The menu's button: the default target's name, or "Choose" without one.
    pub value: String,
    pub options: Vec<AgentOptionView>,
    /// Sent as the menu opens, so the targets and the terminal are found again.
    pub opened: Action,
}

/// A target in an agent menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AgentOptionView {
    pub target: FixTarget,
    pub label: String,
    pub default: bool,
    pub action: Action,
}

/// Step 3: Full Disk Access and notifications, each optional.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupPermissionsView {
    pub heading: SetupHeadingView,
    pub rows: Vec<SetupPermissionRowView>,
}

/// A permission: what it is for, where it stands once known, and the button that moves it on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupPermissionRowView {
    pub title: String,
    pub detail: String,
    /// "On", "Off" or "Asking", once the runtime reports one of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub tone: Tone,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<SetupButtonView>,
    /// Whether its button opens System Settings, which leaves Overcoil: the canvas ends that
    /// button with the external-link glyph.
    #[serde(default)]
    pub opens_settings: bool,
}

/// Step 4: you're set, the example to try, and the next steps for the tools connected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupReadyView {
    pub heading: SetupHeadingView,
    /// The example's card, while the example is in a folder and needs no approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<SetupExampleView>,
    /// "Then", over the ideas; none without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then_label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ideas: Vec<SetupIdeaView>,
}

/// The example's card: its title, what pressing it does, and Try it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupExampleView {
    pub title: String,
    pub line: String,
    pub try_it: SetupButtonView,
    /// Why the run wasn't started, in the runtime's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// A next step, naming a connected tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SetupIdeaView {
    pub icon: SetupIdeaIcon,
    pub text: String,
}

/// The glyph beside a next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SetupIdeaIcon {
    Agent,
    Raycast,
    StreamDeck,
}

// The menu, the result window and the app's windows (`spec/design/core-screens.md`).

/// The menu the icon opens (`spec/design/core-screens.md`, the menu).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuView {
    /// The icon in the menu bar that opens the menu.
    pub icon: MenuIconView,
    /// "Overcoil", what a screen reader hears for the head.
    pub title: String,
    /// The head's wordmark, the same name in its two faces.
    pub wordmark: WordmarkView,
    /// The runtime's chip, only while it doesn't answer: none while all is well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chip: Option<MenuChipView>,
    /// That this copy runs from outside the installed locations and leaves the background item
    /// alone, naming the installed copy to open instead (`core::placement`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stray_copy: Option<String>,
    /// "Needs you · 2", while anything waits in the decision window or `notifications` shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_you_label: Option<String>,
    /// Needs you's first row while macOS lets the helper post nothing; it has no page in the
    /// decision window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub notifications: Option<MenuNotificationsView>,
    /// One row per page waiting, in the decision window's order, a flow's offers past its first
    /// three as one row.
    pub needs_you: Vec<WaitingPageView>,
    /// "Running", while a run is past its boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_label: Option<String>,
    pub running: Vec<MenuRunView>,
    /// "Recent", while a run has ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent_label: Option<String>,
    pub recent: Vec<MenuRecentView>,
    pub commands: MenuItemRowView,
    pub secrets: MenuItemRowView,
    pub connections: MenuItemRowView,
    /// Schedules, with how many are active and how many paused, opening the Schedules window.
    pub schedules: MenuItemRowView,
    pub appearance: AppearanceSwitchView,
    /// Settings, with its shortcut, opening the settings file.
    pub open_settings: MenuItemRowView,
    pub quit: MenuItemRowView,
}

/// The menu's row for notifications macOS doesn't let the helper post
/// (`spec/design/core-screens.md`, the menu). Its button is all it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuNotificationsView {
    pub title: String,
    pub detail: String,
    /// Allow, Try again or Open System Settings; none while the person's answer is awaited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<MenuNotificationsButtonView>,
    /// "Asking", in the button's place, while macOS waits for the person's answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// The button of the menu's notifications row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuNotificationsButtonView {
    pub label: String,
    /// What a screen reader says, which names what the button is about.
    pub accessibility_label: String,
    pub action: Action,
}

/// The menu head's chip while the runtime doesn't answer (`spec/design/core-screens.md`, the
/// menu): "Stopped" or "Not responding" in its tone, with what to do under the head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuChipView {
    pub word: String,
    pub tone: Tone,
    /// What to do while the runtime is away.
    pub help: String,
}

/// The wordmark (`spec/design/visual-system.md`, the brand): `strong` set in the bold face directly
/// before `rest` in the regular one, in one ink, so together they spell the menu's title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct WordmarkView {
    /// "Over".
    pub strong: String,
    /// "coil".
    pub rest: String,
}

/// The menu bar icon (`spec/design/core-screens.md`, the menu bar icon): the glyph, flowing while
/// any run is past its dispatch boundary, and the attention badge while anything waits in the
/// decision window. Its shapes carry no words or numbers, so `label` is what a screen reader
/// hears, and the number of runs is said there and in the menu's Running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuIconView {
    /// Whether any run is past its boundary.
    pub running: bool,
    pub needs_you: bool,
    /// "Overcoil, 2 need you, 1 running".
    pub label: String,
}

/// A row of the menu that does one thing: its label, what it counts and what it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuItemRowView {
    pub label: String,
    /// What it counts: "5", "3", "2 active · 1 paused".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Its keyboard shortcut, "⌘," or "⌘Q", in the foot rows' shortcut column.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    pub action: Action,
}

/// A run past its boundary in the menu's Running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuRunView {
    pub run_id: String,
    /// Its command's title, or for a run made for one item the item's label.
    pub title: String,
    /// The whole name, shown under the pointer: the title, and after an item's label its
    /// command's.
    #[uniffi(default = "")]
    #[serde(default)]
    pub help: String,
    /// What a screen reader says of the row: the whole name, then the line.
    #[uniffi(default = "")]
    #[serde(default)]
    pub accessibility_label: String,
    /// For a run titled by its item, its command's title, which starts its line and is cut short
    /// before `line` is.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The line under its title: how long it has run, "1m 12s", after a flow's place among its
    /// steps, "Step 2 of 5 · 1m 12s", or after "Stopping" for a run a stop reached; after
    /// `command` it starts with the separator, " · Step 2 of 5 · 1m 12s".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    pub open: Action,
    /// Stop, at the row's end: the square icon button that asks whether to stop the run; none
    /// while it is stopping.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<RowIconButtonView>,
    /// The question Stop asks, under the row, while it asks: "Stop Deploy staging?" with Cancel
    /// and Stop.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_question: Option<WindowQuestionView>,
}

/// A run that ended, in the menu's Recent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MenuRecentView {
    pub run_id: String,
    /// Its command's title, or for a run made for one item the item's label.
    pub title: String,
    /// The whole name, as a running row's `help`.
    #[uniffi(default = "")]
    #[serde(default)]
    pub help: String,
    /// The run's row word: "Finished", "Failed".
    pub word: String,
    /// The mark beside it: a check for `Success`, a cross for `Failure`, and the grey cross of a
    /// run a stop cancelled for `Neutral`.
    pub tone: Tone,
    /// When it ended and who started it, "9:00 · scheduled", "8:52 · Codex", or for a refused run,
    /// whose red cross a failed run shares, "9:00 · didn't start". The mark says how any other run
    /// ended. The routine's summary is the result window's.
    pub line: Vec<StatusPart>,
    pub open: Action,
}

/// The menu's Appearance switch: System, Light and Dark, with the one in force selected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AppearanceSwitchView {
    pub label: String,
    pub options: Vec<AppearanceOptionView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct AppearanceOptionView {
    pub label: String,
    pub selected: bool,
    /// Writes this option to the settings file's `appearance`.
    pub action: Action,
}

/// The question pausing schedules or disconnecting a client asks while flows it started run:
/// whether they stop or finish. Cancel decides nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct StopQuestionView {
    pub title: String,
    pub message: String,
    /// "Let them finish", the default.
    pub finish: WindowButtonView,
    pub stop: WindowButtonView,
    pub cancel: WindowButtonView,
}

/// The question a copy opened outside the Applications folders asks once a launch
/// (`spec/design/core-screens.md`, moving to Applications): Quit, or Move to Applications, the
/// default. Neither asks for Touch ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MoveQuestionView {
    pub title: String,
    pub message: String,
    /// Why the last move didn't happen, in the danger ink under the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// "Quit", which takes Escape.
    pub quit: WindowButtonView,
    /// "Move to Applications", the default; off with Quit while the move is under way.
    pub move_app: WindowButtonView,
}

/// What moving the app to the Applications folder ended with (`crate::moving`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum MoveOutcome {
    /// This copy is now at `app`, which opens once this process quits; the folder it was opened
    /// from went to the Trash.
    Moved { app: String },
    /// A newer Overcoil is already at `app`, which opens once this process quits; this copy
    /// stays where it is.
    NewerInstalled { app: String },
    /// Nothing was moved, or the moved copy couldn't be opened.
    Failed { failure: MoveFailure },
}

/// Why moving the app to the Applications folder didn't happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum MoveFailure {
    /// Neither `/Applications` nor `~/Applications` can be written.
    NoFolder,
    /// The Overcoil already in the Applications folder is open, so it can't be replaced.
    InstalledOpen,
    /// The copy into the Applications folder failed, and nothing was changed.
    CopyFailed,
    /// The Overcoil already in the Applications folder couldn't be put aside, and nothing was
    /// changed.
    ReplaceFailed,
    /// The copy in the Applications folder is in place, but nothing could open it once this one
    /// quits; this copy stays.
    OpenFailed,
    /// This platform has no Applications folder to move to.
    Unsupported,
}

/// A window's button: its label, what it does, the Touch ID mark when it asks for Touch ID,
/// and whether it is off while a decision is on its way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct WindowButtonView {
    pub label: String,
    pub action: Action,
    pub touch_id: bool,
    /// "Asks for Touch ID", which a screen reader says of a button that does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_id_label: Option<String>,
    pub off: bool,
}

/// The Secrets window (`spec/design/core-screens.md`, the Secrets window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretsWindowView {
    pub title: String,
    pub subtitle: String,
    pub rows: Vec<SecretRowView>,
    /// While nothing is saved, under the add row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<String>,
    /// What asks for Touch ID, while the settings file asks it for secrets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The field Replace opens for one name; its value goes only in `set_secret`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacing: Option<SecretFieldView>,
    /// The question Delete asks once, before Touch ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleting: Option<WindowQuestionView>,
    /// The row at the top of the list that saves a secret under a typed name, in every state.
    pub add_row: SecretAddView,
    pub stage: ApprovalStage,
    /// The runtime's words for a decision it refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    pub done: WindowButtonView,
}

/// The Schedules window (`spec/design/core-screens.md`, the Schedules window): every schedule
/// `schedule.list` lists, each paused or resumed at once, with no Touch ID under the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SchedulesWindowView {
    pub title: String,
    pub subtitle: String,
    /// The notice under the summary: the window's actions that ask for Touch ID under the
    /// settings in force, then those that don't; none while none asks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Which glyph leads the notice: the clock, or the Touch ID fingerprint while pausing asks.
    pub note_glyph: SchedulesNoteGlyph,
    /// One row per schedule, in the runtime's order.
    pub rows: Vec<ScheduleRowView>,
    /// While no command's file holds a schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<String>,
    /// "Pause all", or "Resume all" while no schedule is on and some are paused, on the footer's
    /// left; off while there is nothing to pause.
    pub pause_all: WindowButtonView,
    /// Which glyph leads it.
    pub pause_all_glyph: SchedulesFooterGlyph,
    pub stage: ApprovalStage,
    /// The runtime's words for a decision it refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    pub done: WindowButtonView,
}

/// The glyph before the Schedules window's footer button: the Touch ID mark in place of the
/// pause glyph while pausing asks for Touch ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SchedulesFooterGlyph {
    Pause,
    Resume,
    TouchId,
}

/// The glyph that leads the Schedules window's notice: the clock, or the Touch ID fingerprint
/// while pausing asks for Touch ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SchedulesNoteGlyph {
    Clock,
    TouchId,
}

/// A schedule's row: its command's title, its timing and its state in one line, and Edit
/// before Pause or Resume while it is on or paused; a schedule under review has no button.
/// While its timing is being edited, the panel under it and neither button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ScheduleRowView {
    pub schedule_id: String,
    pub title: String,
    /// "Weekdays at 9:00 · next tomorrow at 9:00", "Mondays at 8:30 · Paused".
    pub line: Vec<StatusPart>,
    /// Pause while it is on, Resume while it is paused, as an icon button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<RowIconButtonView>,
    /// Edit timing, which opens the panel under the row, as an icon button.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<RowIconButtonView>,
    /// The panel that changes the schedule's timing, while it is open.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<ScheduleEditView>,
    /// Review, on the action fill, while the schedule is under review and its command's version
    /// waits in the decision window.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WindowButtonView>,
}

/// The repeat kinds the edit panel offers, the schedule schema's timing kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleEditKind {
    Weekly,
    Daily,
    Interval,
    Once,
}

/// The unit an interval is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleIntervalUnit {
    Minutes,
    Hours,
}

/// The panel Edit opens under a schedule's row (`spec/design/core-screens.md`, the Schedules
/// window; the canvas's "Schedules Edit"): its first line the repeat kind and the controls that
/// kind takes, its second the hint, then Cancel and Save, which writes the new timing into the
/// command's file and approves that version with Touch ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ScheduleEditView {
    /// "Repeat", before the select.
    pub repeat_label: String,
    /// Which controls the first line holds.
    pub kind: ScheduleEditKind,
    /// The select's value: "Weekly".
    pub kind_value: String,
    /// The select's options, each choosing its kind.
    pub kinds: Vec<ScheduleEditOptionView>,
    /// A weekly timing's seven days, Monday first; empty for any other kind.
    pub days: Vec<ScheduleDayView>,
    /// "at", before the time fields of a weekly, daily or once timing.
    pub at_label: String,
    /// The time fields' text as typed, "09:00", one per time; empty for an interval.
    pub times: Vec<String>,
    /// What a screen reader calls a time field.
    pub time_label: String,
    /// "every", before an interval's number.
    pub every_label: String,
    /// An interval's number as typed.
    pub every: String,
    /// What a screen reader calls the number field.
    pub every_field_label: String,
    /// The unit select's value: "hours".
    pub unit_value: String,
    /// The unit select's options.
    pub units: Vec<ScheduleEditOptionView>,
    /// A once timing's date as typed, "2026-10-01".
    pub date: String,
    /// The date field's placeholder and what a screen reader calls it.
    pub date_label: String,
    /// "Saving writes it into the command file and approves it."
    pub hint: String,
    /// Why the runtime refused the save, in the core's words or the runtime's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    /// Review, after a refusal whose way forward is the version's own approval in the decision
    /// window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WindowButtonView>,
    pub cancel: WindowButtonView,
    /// Save, with the Touch ID mark; off while the controls make no timing or the schedule's own.
    pub save: WindowButtonView,
}

/// One option of the edit panel's selects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ScheduleEditOptionView {
    pub label: String,
    pub selected: bool,
    pub action: Action,
}

/// One day chip of a weekly timing: its letter, its name for a screen reader, whether it is
/// chosen, and the action that turns it on or off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ScheduleDayView {
    pub letter: String,
    pub name: String,
    pub selected: bool,
    pub action: Action,
}

/// The row that saves a secret under a name the person types: the name as typed, which the core
/// checks, and a secure field whose value goes only in `set_secret`, as Replace's does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretAddView {
    /// The name as the person typed it, which `SecretsEditName` sends.
    pub name: String,
    /// "secret_name", in the monospaced face.
    pub name_placeholder: String,
    /// "Secret name", which a screen reader says of the name field.
    pub name_label: String,
    /// "Secret value".
    pub field_label: String,
    /// Under the line: what a name is, why the typed one can't be one, or that Save replaces
    /// a saved value.
    pub hint: String,
    /// The hint's tone: neutral, caution when Save replaces a saved value, failure when the name
    /// can't be one.
    pub hint_tone: Tone,
    /// Save, with the Touch ID mark; off while either field is empty or the name can't be one.
    pub save: WindowButtonView,
    /// Whether the name field is off: while a press asks for Touch ID or is on its way, since a
    /// pressed Save carries the name.
    pub name_off: bool,
}

/// A saved secret: its name, the commands whose files name it and when it was saved, never its
/// value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretRowView {
    pub name: String,
    /// "Used by Weekly metrics report · saved Nov 24".
    pub line: Vec<StatusPart>,
    pub replace: RowIconButtonView,
    pub delete: RowIconButtonView,
}

/// The field that saves a new value under a name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SecretFieldView {
    pub name: String,
    pub field_label: String,
    pub save: WindowButtonView,
    pub cancel: WindowButtonView,
}

/// A question a window asks once before it decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct WindowQuestionView {
    pub title: String,
    pub message: String,
    pub confirm: WindowButtonView,
    pub cancel: WindowButtonView,
}

/// The Commands window (`spec/design/core-screens.md`, the Commands window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct CommandsWindowView {
    pub title: String,
    pub subtitle: String,
    pub command_column: String,
    pub raycast_column: String,
    pub deck_column: String,
    /// Each registered folder with its commands, in the order `root.list` lists them.
    pub folders: Vec<FolderGroupView>,
    /// "Archived · 1", while a command is archived.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_label: Option<String>,
    pub archived: Vec<ArchivedRowView>,
    /// The window's actions that ask for Touch ID under the settings in force; none while none
    /// does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// "Add folder": a folder panel, then Touch ID registers the folder.
    pub add_folder: WindowButtonView,
    pub stage: ApprovalStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    pub done: WindowButtonView,
}

/// A registered folder in the Commands window: its header, the question Remove asks while it
/// is open, and its commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FolderGroupView {
    /// The root's name: "Work".
    pub name: String,
    /// Its path, with `~` for the home folder; none for a folder `root.list` didn't list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Its full path as `root.list` gives it, which the shortened path shows on hover and says
    /// to a screen reader; none for a folder `root.list` didn't list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_path: Option<String>,
    /// "· 3 commands", "· 1 command" or "· No commands".
    pub count: String,
    /// "Show in Finder", which opens the folder in Finder and decides nothing; none for a folder
    /// `root.list` didn't list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_in_finder: Option<WindowButtonView>,
    /// "Remove", which opens the question; none for a folder `root.list` didn't list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove: Option<WindowButtonView>,
    /// The question Remove asks, under the header, before the folder is removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removing: Option<WindowQuestionView>,
    pub rows: Vec<CommandRowView>,
}

/// A command in the registered folders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct CommandRowView {
    pub command_id: String,
    pub title: String,
    /// Its state, run setting or first schedule: "Runs automatically · weekdays at 9:00".
    pub line: String,
    /// What its newest run under way, or for a few seconds the one that just ended, says in place
    /// of `line`, which keeps its room in the row so nothing moves.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_line: Option<CommandRunLineView>,
    /// Whether the line is drawn in `oc/attention`: a version waiting for approval.
    pub attention: bool,
    /// Whether the title is drawn in the secondary ink: a command turned off.
    pub dimmed: bool,
    pub raycast: ButtonSwitchView,
    pub deck: ButtonSwitchView,
    /// Review, on the action fill, for a version waiting for approval: it opens the decision
    /// window at the command's page, as its Needs you row does. Such a row has no Run and no
    /// Disable, since nothing runs it until it is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WindowButtonView>,
    /// Run now, off with its reason while the command can not run from here; none beside Review.
    /// The loader from its press until the runtime answered, and Stop while a run of the command
    /// is under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<RowIconButtonView>,
    /// Disable, or Enable, which takes Touch ID; none for a command only its file turns on and
    /// beside Review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<RowIconButtonView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<RowIconButtonView>,
    /// The question Stop asks, under the row, while it asks.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_question: Option<WindowQuestionView>,
    /// Allow several runs at once, or Run one at a time while it is on, between Run and Disable;
    /// none beside Review.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub several: Option<RowIconButtonView>,
}

/// A command row's line about a run of the command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct CommandRunLineView {
    pub run_id: String,
    pub mark: CommandRunMark,
    /// "Running · 12s", "Running · step 1 of 4 · 48s", "2 running · several at once", "Waiting to
    /// start", "Finished · took 7s".
    pub words: String,
    /// Opens the run's result, once the run ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Action>,
}

/// The mark that leads a command row's line about a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CommandRunMark {
    /// The loader: the run waits for a free place.
    Waiting,
    /// The loader: the run runs.
    Running,
    /// The loader: a stop reached the run, which hasn't ended yet.
    Stopping,
    /// The check.
    Finished,
    /// The red cross.
    Failed,
    /// The grey cross of a run a stop cancelled.
    Stopped,
}

/// What a row's icon button does, which names its glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum RowIcon {
    /// A Commands row's Run now.
    Run,
    /// A Commands row's Run from its press until the runtime answered: the loader.
    Starting,
    Disable,
    Enable,
    Archive,
    /// A Secrets row's Replace value.
    Replace,
    /// A Secrets row's Delete, which asks once before it takes Touch ID.
    Delete,
    /// A Connections row's Disconnect.
    Disconnect,
    /// A Schedules row's Edit timing.
    Edit,
    /// A Schedules row's Pause.
    Pause,
    /// A Schedules row's Resume.
    Resume,
    /// Stop on a running row of the menu, and on a Commands row while a run of it is under way.
    Stop,
    /// A Commands row's Allow several runs at once, and Run one at a time while it is on.
    Several,
}

/// A row's own action as a square icon button (`spec/design/visual-system.md`, buttons): its name
/// is what a screen reader says, and its help the tooltip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct RowIconButtonView {
    pub icon: RowIcon,
    /// "Run now", "Disable", "Enable · asks for Touch ID", "Archive", "Replace value", "Delete",
    /// "Disconnect", "Edit timing", "Pause", "Resume", "Stop", "Allow several runs at once" or
    /// "Run one at a time".
    pub label: String,
    /// The tooltip: its name, or while it can not be pressed, why.
    pub help: String,
    /// What pressing it does; none while it can not be pressed, for the reason `help` gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    /// Whether pressing it asks for Touch ID.
    pub touch_id: bool,
    /// What a screen reader says after its name: "Asks for Touch ID" for a button that does and
    /// whose name doesn't say so, or why it can not be pressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Off while a decision waits for Touch ID or is being sent, or while its row has nothing
    /// for it to act on, such as a schedule with no approval in force to resume against.
    pub off: bool,
    /// Whether the setting it turns on or off is on, which fills it.
    #[uniffi(default = false)]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub filled: bool,
}

/// A Raycast or Deck switch, showing the file's `buttons`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ButtonSwitchView {
    pub on: bool,
    /// Whether turning it on takes Touch ID: the command's approval covers its file.
    pub touch_id: bool,
    /// "Asks for Touch ID", which a screen reader says of a switch that does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch_id_label: Option<String>,
    /// What flipping it does; none while it can't be turned on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toggle: Option<Action>,
    /// Why it can't be turned on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

/// An archived command: its title, when it was archived and from which folder, and Restore with
/// the Touch ID mark.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ArchivedRowView {
    pub command_id: String,
    pub title: String,
    /// "Archived Nov 2 · from Commands".
    pub line: Vec<StatusPart>,
    /// The full path of the folder it was archived from, which its line shows on hover and says
    /// to a screen reader; none when `root.list` lists no folder of that name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_path: Option<String>,
    pub restore: WindowButtonView,
}

/// The Connections window (`spec/design/core-screens.md`, the Connections window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ConnectionsWindowView {
    pub title: String,
    pub subtitle: String,
    pub rows: Vec<ConnectionRowView>,
    /// The window's actions that ask for Touch ID under the settings in force, then those that
    /// don't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
    pub done: WindowButtonView,
}

/// A client's row: one connected, with the name it goes by, what it can do, the grants made apart
/// and Disconnect; or one of the tools setup connects that isn't connected, with where it stands
/// as setup's card says it and that card's one action, Connect or Install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ConnectionRowView {
    /// What the row stands for while the window shows it, the same at every read: the connected
    /// client's principal, or the tool not connected. A shell keys the row's place in its list by
    /// it, so a row that joins or leaves moves alone.
    pub key: String,
    /// The connected client's principal; none for a tool not connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub principal_id: Option<String>,
    pub name: String,
    /// "Connected", or where a tool not connected stands: "Not connected", "Not on this Mac", or
    /// how far its press has come.
    pub pill: String,
    pub pill_tone: Tone,
    pub line: String,
    /// Why a press failed, or a request of the tool's name begun elsewhere, under the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub grants: Vec<GrantLineView>,
    /// The switch an agent host's Connect or Install reads, inside its row while it isn't
    /// connected.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_runs: Option<AgentRunsSwitchView>,
    /// A tool's Connect, Install, Try again or Reject request; none while its press is under way
    /// and on a connected row, which has Disconnect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<WindowButtonView>,
    /// A connected row's Disconnect, as an icon button.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnect: Option<RowIconButtonView>,
    /// Raycast's folder and the step that adds it in Raycast, on Raycast's connected row.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<RaycastFolderView>,
}

/// A line under a connection with its button: a capability granted apart, with Withdraw, or the
/// Stream Deck plugin that isn't installed or is out of date, with Install plugin or Update
/// plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct GrantLineView {
    pub label: String,
    pub button: WindowButtonView,
}

/// A run's result in its own window (`spec/design/core-screens.md`, run result).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultWindowView {
    /// "Result", the window's title.
    pub window_title: String,
    pub run_id: String,
    /// The back row over the chip, for a step's result opened from its flow's.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<ResultBackView>,
    /// The outcome chip: the run's row word.
    pub chip: String,
    pub chip_tone: Tone,
    /// Whether the run is under way, past its boundary and not ended: the chip leads with the
    /// loader, as the menu's Running row does.
    pub running: bool,
    /// When it started, who started it and how long it ran: "Fri 9:00 · scheduled · stopped
    /// after 31s", or while it runs how long it has run so far: "9:00 · 1m 12s".
    pub line: Vec<StatusPart>,
    pub title: String,
    /// The routine's summary; for a flow's run, the summary the engine
    /// composed from its steps' reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// For a flow's run with a step that failed, below the summary: the first that failed and
    /// why, in its child's words ("\u{201c}Clear old caches\u{201d} failed: \u{2026}").
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<String>,
    /// What Overcoil saw and what the routine reports, when the report says something the run's
    /// state doesn't (`spec/design/core-screens.md`, run result).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<OutcomePairView>,
    /// The checks panel's heading, "Checks", while the routine reported checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_title: Option<String>,
    /// The checks panel's caption, "2 of 2 passed", while the routine reported checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_caption: Option<String>,
    pub checks: Vec<ResultCheckView>,
    /// The output; none for a run that wrote nothing, unless it ended without succeeding, for a flow's run, which runs no process of
    /// its own, and when a file shown in full holds the same text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<ResultOutputView>,
    /// Why a run that never started didn't: the runtime's refusal, under the title where the
    /// output would be ("This version of walk-input hasn't been approved.").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub didnt_start: Option<String>,
    pub files: Vec<ResultFileView>,
    pub links: Vec<LinkButtonView>,
    /// The steps panel's heading, "Steps", for a flow's run.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_title: Option<String>,
    /// How many of them settled, "1 of 4 done", while the flow is under way.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps_progress: Option<String>,
    /// A flow's steps in the order of its file, how each stands.
    #[uniffi(default = [])]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<ResultStepView>,
    /// Run again, with the Touch ID mark when the command asks on every run; none when it can't
    /// be asked for again from here, or when only the person's decision could let it start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_again: Option<WindowButtonView>,
    /// Review, for a run refused because its command's version waits for approval: it opens
    /// that version's page in Needs you.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WindowButtonView>,
    /// Copy details, its label "Copied" for a moment after the write succeeds.
    pub copy_details: WindowButtonView,
    /// Whether Copy details says "Copied", which draws a check in place of its copy glyph.
    #[uniffi(default = false)]
    #[serde(default)]
    pub copy_details_copied: bool,
    pub done: WindowButtonView,
    /// Stop, before Done, for a run under way that isn't stopping; none while its question
    /// asks, which then shows above the footer.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<WindowButtonView>,
    /// The question Stop asks, across the window above the footer, while it asks.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_question: Option<WindowQuestionView>,
    /// Fix with, for a run that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix_with: Option<FixWithView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

/// The back row of a step's result: the flow's title, which shows the flow's result again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultBackView {
    pub label: String,
    /// "Back to" and the flow's title.
    pub accessibility_label: String,
    pub action: Action,
}

/// One step of a flow, in its result's Steps panel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultStepView {
    /// Its name in the flow, which is its row's identity.
    pub step: String,
    pub title: String,
    /// How it settled or what it does, in words: "Finished", "Running \u{b7} 6s", "Not started".
    pub state: String,
    /// `state` without its time or its count, which change by themselves: the words whose change
    /// crossfades.
    pub phase: String,
    /// Done, failed, or stopped for a step that didn't run; running for one under way and ahead
    /// for one that hasn't started.
    pub mark: StepLineMark,
    /// Its routine's summary, when it reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// While it runs, the last line its run wrote, its control sequences gone and its hidden
    /// characters escaped.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// How old that line is, after the separator, " \u{b7} 3 min ago": once it is a minute old and
    /// the app saw it come.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_age: Option<String>,
    /// Opens its run's result; none for a step with no run to open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<Action>,
}

/// A check the routine reported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultCheckView {
    pub name: String,
    pub ok: bool,
}

/// The output: the last lines with how the process ended, or the whole log one press away.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultOutputView {
    /// "Last lines of output", or "Output" while the whole log is shown or folded.
    pub label: String,
    /// The exit code or signal: "exit 1".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<String>,
    /// "18 lines".
    pub size: String,
    /// Whether it starts folded: a run that succeeded shows up to 12 lines open and whole, and
    /// more on a press.
    pub folded: bool,
    pub lines: Vec<OutputEntry>,
    /// The row under output that is long: "Show all 240 lines", or "Show less".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold: Option<ResultFoldView>,
    /// "It printed nothing.", for a run that failed without a word.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<String>,
    pub stderr_label: String,
}

/// The row under a long text or output, which shows it whole or folds it again. Whether a text
/// is long depends on how it wraps, so the shell counts its drawn lines against `whole_lines`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultFoldView {
    pub open: bool,
    /// "Show all 41 lines", the text's own lines, or "Show less".
    pub label: String,
    /// "Collapsed" or "Expanded", which a screen reader says of the row.
    pub state: String,
    pub action: Action,
    /// The most drawn lines that show whole, with no row.
    pub whole_lines: u32,
    /// How many drawn lines a longer text shows while folded.
    pub first_lines: u32,
}

/// A deliverable the routine named, opened through the operating system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ResultFileView {
    /// The file's name, or over its text what the routine calls it when it gave a label.
    pub name: String,
    pub folder: String,
    pub open_label: String,
    pub open: Effect,
    /// The file's whole text, shown in place of its card: untrusted, plain, its line breaks kept
    /// and its control and invisible characters escaped. None for a file that keeps its card.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// How its text folds, with its text.
    #[uniffi(default = None)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fold: Option<ResultFoldView>,
}

/// Fix with's box and split button (`spec/design/core-screens.md`, Fix with). The hand-off
/// itself is the shell's and the fix-with module's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FixWithView {
    /// What is sent.
    pub text: String,
    pub note_placeholder: String,
    pub note: String,
    /// "Fix with Claude Code", or "Fix with" when it opens the menu.
    pub main_label: String,
    /// Whether the main part opens the menu: `ask_each_time`, or no default.
    pub main_opens_menu: bool,
    /// What the main part sends when it hands the run to the default; none when it opens the
    /// menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_action: Option<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_help: Option<String>,
    pub terminals_label: String,
    pub terminals: Vec<FixWithTargetView>,
    pub apps_label: String,
    pub apps: Vec<FixWithTargetView>,
    /// "Copy fix prompt", or "Copied" for a moment after the write succeeds.
    pub copy_prompt: String,
    /// Whether the row says "Copied", which draws a check in place of its copy glyph.
    #[uniffi(default = false)]
    #[serde(default)]
    pub copy_prompt_copied: bool,
    pub copy_prompt_action: Action,
    pub ask_each_time_label: String,
    pub ask_each_time: bool,
    /// The checkbox's press: `ask_each_time` turned the other way.
    pub ask_each_time_action: Action,
    pub default_label: String,
    /// Sent as the menu opens, so the targets and the terminal are found again.
    pub menu_opened: Action,
    /// What the last press did, in the past tense: "Asked Claude Code in iTerm". It never says
    /// the command is fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<String>,
    /// Whether a press is being handed over, while the package is built and written and the
    /// target opens; the button and the menu take no other press meanwhile.
    pub handing: bool,
}

/// A Fix with target in the menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FixWithTargetView {
    pub target: FixTarget,
    pub label: String,
    pub default: bool,
    /// Hands the run to this target and makes it the default.
    pub action: Action,
}

/// What Fix with hands to the platform for one press (`spec/policy/fix-handoff.md`): the target,
/// the command's folder, title and file, the package file's path, the ID of the run's problem in
/// the problem log when it has one, and the terminal the settings file names, none for the
/// default. Nothing of the run itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FixHandoff {
    pub target: FixTarget,
    pub folder: String,
    pub title: String,
    pub file: String,
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalApp>,
}

/// What Fix with on the settings file's problems hands to the platform for one press
/// (`spec/policy/fix-handoff.md`, the settings file's problems): the target, the settings file's
/// folder and path, each problem's member, line, reason and sentence, and the terminal the
/// settings file names, none for the default. Nothing of the file's contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SettingsFixHandoff {
    pub target: FixTarget,
    pub folder: String,
    pub file: String,
    pub lines: Vec<SettingsFixLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<TerminalApp>,
}

/// One problem as the settings hand-off names it: the member's dotted name, none for the whole
/// file, its line, the reason's code as `runtime.status` reports it, and the page's sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct SettingsFixLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub reason: String,
    pub sentence: String,
}

/// What a Fix with press started, as the platform reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FixOutcome {
    /// The terminal opened, already running the agent.
    Started { terminal: TerminalApp },
    /// The desktop app opened with the request typed in, waiting for the person's Send.
    Opened,
    /// Warp opened; the command it can't be told to run goes on the pasteboard to paste.
    Paste { command: String },
    /// Nothing opened; the fix prompt goes on the pasteboard instead.
    Fallback { reason: FixFallback },
}

/// Why a press fell back to copying the fix prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum FixFallback {
    /// The target isn't on this Mac any more.
    NotFound,
    /// A path holds a control character.
    ControlCharacter,
    /// The desktop app's link would be longer than its bound.
    LinkTooLong,
    /// The target didn't open.
    NotOpened,
}
