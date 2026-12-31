//! Every user-visible string. Shells hold none; a shell adds only the operating system's own idiom
//! such as window controls and menu titles. A footer's note or a notice of more than one sentence
//! carries a line feed between its sentences, so the shell sets each on a line of its own
//! (`spec/design/visual-system.md`, Type).

// Navigation.
/// The wordmark at the top of the sidebar.
pub const WORDMARK: &str = "Overcoil";
pub const NEEDS_YOU: &str = "Needs you";

// Settings (`spec/design/core-screens.md`, Settings).
pub const DONE: &str = "Done";
pub const TAB_RAYCAST: &str = "Raycast";

// Settings, General.
pub const CLIENT_CONNECTED: &str = "Connected";
pub const CLIENT_DISCONNECTED: &str = "Disconnected";
pub const CLIENT_NOT_CONNECTED: &str = "Not connected";
// General's permission rows name the permission; setup's steps name what to do about it.

/// A permission's state, in General's chip and setup's rail.
pub const PERMISSION_ON: &str = "On";

/// A client's request to connect, as General's request pane and its Needs you item title it:
/// "Claude Code wants to connect".
pub fn request_title(name: &str) -> String {
    format!("{name} wants to connect")
}

pub const ALLOW: &str = "Allow";

// Settings, Raycast (`spec/design/core-screens.md`, Raycast).
/// A command row's line while the runtime would refuse to export it, by why.
pub const EXPORT_ROW_UNAVAILABLE: &str = "File not valid now \u{b7} can\u{2019}t export";
pub const EXPORT_ROW_SERVICE: &str = "Runs only inside a flow \u{b7} can\u{2019}t export";

/// A command row's line while it can't be exported because Raycast can't pass its inputs: one
/// past the three a script takes, without a default, among them (`inputs`).
pub fn export_cannot_pass(parameters: &[String]) -> String {
    if parameters.len() == 1 {
        "Input Raycast can\u{2019}t pass \u{b7} can\u{2019}t export".to_owned()
    } else {
        "Inputs Raycast can\u{2019}t pass \u{b7} can\u{2019}t export".to_owned()
    }
}

/// A command row's line while it can't be exported because its inputs without a default are
/// all sensitive, which Raycast never passes (`sensitive`).
pub fn export_sensitive(parameters: &[String]) -> String {
    if parameters.len() == 1 {
        "Sensitive input \u{b7} can\u{2019}t export".to_owned()
    } else {
        "Sensitive inputs \u{b7} can\u{2019}t export".to_owned()
    }
}

// The switch that lets an agent host run low-risk commands without approval
// (`spec/design/core-screens.md`, step 2 of 4, Connect and the Connections window).
pub const AGENT_RUNS_TITLE: &str = "Let agents run low-risk commands";
pub const AGENT_RUNS_DETAIL: &str = "Lets Claude Code and Codex run your low-risk commands without asking you, including ones that use your saved secrets or protected folders. They run outside the agent\u{2019}s own sandbox.";
/// What it lets them do while the person asks for approval of low-risk work that uses a secret or
/// a protected folder (`approval.needed_when.access`).
pub const AGENT_RUNS_DETAIL_ASKING: &str = "Lets Claude Code and Codex run your low-risk commands without asking you, except ones that use your saved secrets or protected folders. They run outside the agent\u{2019}s own sandbox.";
/// What it lets them do while another stricter approval setting is in force.
pub const AGENT_RUNS_DETAIL_CHOSEN: &str = "Lets Claude Code and Codex run your low-risk commands without asking you, except where you chose to be asked. They run outside the agent\u{2019}s own sandbox.";
/// The switch under one agent host in the Connections window: "Let Codex run low-risk commands".
pub fn agent_runs_title_for(agent: &str) -> String {
    format!("Let {agent} run low-risk commands")
}
/// What the switch lets the one agent it speaks for do.
pub fn agent_runs_detail_for(agent: &str) -> String {
    format!(
        "Lets {agent} run your low-risk commands without asking you, including ones that use your saved secrets or protected folders. They run outside its own sandbox."
    )
}
/// The same while the person asks for approval of low-risk work that uses a secret or a protected
/// folder.
pub fn agent_runs_detail_for_asking(agent: &str) -> String {
    format!(
        "Lets {agent} run your low-risk commands without asking you, except ones that use your saved secrets or protected folders. They run outside its own sandbox."
    )
}
/// The same while another stricter approval setting is in force.
pub fn agent_runs_detail_for_chosen(agent: &str) -> String {
    format!(
        "Lets {agent} run your low-risk commands without asking you, except where you chose to be asked. They run outside its own sandbox."
    )
}

// The Raycast connection (`spec/protocol/principals.md`, connecting Raycast in the app).
pub const CONNECT: &str = "Connect";

// What a client could do, one sentence per capability, wherever a request to connect or a
// connection reads its set, Raycast's included (`spec/design/core-screens.md`, capabilities).
pub const CAPABILITY_CATALOGUE_READ: &str =
    "See your commands, schedules and settings, never a secret\u{2019}s value";
pub const CAPABILITY_PROPOSALS_WRITE: &str =
    "Add and change command files in your folders. High-risk changes wait for your review";
pub const CAPABILITY_RUNS_REQUEST: &str = "Ask to run commands. Each run passes every check, and asks you first when the command needs it";
/// `runs.request` for Raycast and Stream Deck, which reach only the commands on their button.
pub const CAPABILITY_RUNS_REQUEST_BUTTON: &str = "Run the commands whose file lists its button. Each run passes every check, and asks you first when its approval says so";
/// `runs.without_approval`, granted apart to an agent host.
pub const CAPABILITY_RUNS_WITHOUT_APPROVAL: &str =
    "Run commands that need no approval without asking you";
/// `repair.read_own`, the command-line tool's.
pub const CAPABILITY_REPAIR_READ_OWN: &str = "Read the repair packages of the runs it can read";
pub const CAPABILITY_RUNS_OBSERVE_OWN: &str = "Read the runs it asked for and their results";
pub const CAPABILITY_RUNS_OBSERVE_ALL: &str = "Read every run, scheduled ones included";
pub const CAPABILITY_RUNS_OBSERVE_SCHEDULED: &str =
    "Read the runs your schedules started, and their results";
pub const CAPABILITY_RUNS_CANCEL_OWN: &str = "Stop the runs it asked for";
pub const CAPABILITY_RUNS_CANCEL_ALL: &str = "Stop any run";
/// A retired capability, which allows no operation: an enrollment recorded before it retired
/// still holds it.
pub const CAPABILITY_SCHEDULES_PROPOSE: &str = "Nothing: a schedule is part of its command file";
pub const CAPABILITY_REPAIR_BUILD: &str = "Gather a run\u{2019}s evidence into a repair package";
pub const CAPABILITY_REPAIR_READ_SHARED: &str = "Read the repair packages you share with it";
pub const CAPABILITY_REPAIR_READ_ALL: &str = "Read every repair package";
pub const CAPABILITY_DIAGNOSTICS_READ: &str = "Read Overcoil\u{2019}s diagnostics";
pub const CAPABILITY_DIAGNOSTICS_PROBE: &str = "Run Overcoil\u{2019}s diagnostic checks";
pub const CAPABILITY_EXPORTS_WRITE: &str = "Write Raycast scripts for your commands";
pub const CAPABILITY_APP_OPEN: &str = "Bring Overcoil forward to show you something";
pub const CAPABILITY_KEYS_RECORD: &str = "Record which commands its keys name";

// Settings, Secrets. A slot's value appears in none of these, or anywhere in the app, and nor
// does anything derived from one.
pub const CANCEL: &str = "Cancel";

// Settings, Profiles (`spec/design/core-screens.md`, Profiles). A profile never holds a secret,
// so every value here is one the person typed as a literal.

// The sidebar footer.
pub const RUNTIME_STARTING: &str = "Starting";

// The library's title, and the words of a run's state in the runs list and the run sheet.
pub const SCHEDULE_PAUSED: &str = "Paused";
pub const SOURCE_SEPARATOR: &str = " \u{b7} ";
/// The marks a radio choice's label starts with: the chosen one's filled, another's open.
pub const CHOICE_CHOSEN: &str = "\u{25cf}";
pub const CHOICE_OPEN: &str = "\u{25cb}";

/// The mark a screen's More menu shows in its toolbar, three bullets in the accent.
pub const MORE_MARK: &str = "\u{2022}\u{2022}\u{2022}";
/// The inspector's quieter More mark, three middle dots, and its close mark.
pub const MORE_MARK_QUIET: &str = "\u{b7}\u{b7}\u{b7}";
pub const CLOSE_MARK: &str = "\u{d7}";

/// A radio choice's label as one line, its mark a space before it: "\u{25cf} Ask me first".
pub fn choice_label(label: &str, chosen: bool) -> String {
    let mark = if chosen { CHOICE_CHOSEN } else { CHOICE_OPEN };
    format!("{mark} {label}")
}

// State chips.
pub const STATE_PROPOSED: &str = "Proposed";
pub const STATE_APPROVED: &str = "Approved";
pub const STATE_NEEDS_REVIEW: &str = "Needs review";
pub const STATE_INVALID: &str = "Invalid";
pub const STATE_CONFLICT: &str = "Conflict";
pub const STATE_UNAVAILABLE: &str = "Unavailable";

// Run policies.
// The run policies in the review's words (`spec/design/core-screens.md`, run policies).
pub const POLICY_WORDS_CONFIRM: &str = "Asks you before each run";
pub const POLICY_WORDS_CONFIRM_TARGET: &str = "Asks you to type its target";
pub const POLICY_WORDS_ALLOW_SCOPED: &str = "Runs on its own";

// Attention.
// Integrity lockdown: the banner atop the lists, and the sheet that recovers from it.
pub const LOCKDOWN_BANNER_TITLE: &str = "No new runs can start";
pub const LOCKDOWN_RUNS_OFF: &str = "Nothing new starts while Overcoil is stopped.";
pub const DISMISS: &str = "Dismiss";
pub const RECOVERY_TITLE: &str = "Overcoil\u{2019}s records don\u{2019}t check out";
/// The recovery sheet's line: why Overcoil stopped, by the cause the runtime reports.
pub fn recovery_intro(cause: &str) -> String {
    format!("Overcoil stopped because {cause}")
}
pub const RECOVERY_BECAUSE_RECORD_ALTERED: &str =
    "one of its records was changed after it wrote it.";
pub const RECOVERY_BECAUSE_CHAIN_BROKEN: &str = "some of its records are missing or out of order.";
pub const RECOVERY_BECAUSE_HEAD_BEHIND: &str =
    "the approval record didn\u{2019}t match the check in your keychain.";
pub const RECOVERY_BECAUSE_KEY_MISSING: &str =
    "the key it checks its records with is missing from your keychain.";
pub const RECOVERY_BECAUSE_KEY_UNREADABLE: &str =
    "the key it checks its records with can\u{2019}t be read from your keychain.";
/// Under the sheet's head: that nothing new starts, and what can cause it.
pub const RECOVERY_STOPPED_LINE: &str =
    "A restore, manual file changes, or something editing Overcoil\u{2019}s files can cause this.";
pub const RECOVERY_CAUSE_NOTE: &str = "This is the first failed check; nothing after it is listed.";
pub const RECOVERY_SINCE: &str = "Observed";
/// What Overcoil found, around when it observed it: "The records don't match the check in your
/// keychain. Observed " and ". The records end somewhere other than where Overcoil last wrote.
/// This is the first failed check; nothing after it is listed."
pub fn recovery_found_cause(cause: &str) -> String {
    format!("{cause}. {RECOVERY_SINCE} ")
}
pub fn recovery_found_detail(detail: &str) -> String {
    format!(". {detail} {RECOVERY_CAUSE_NOTE}")
}
/// What the store holds, collapsed: its label's summary.
pub const RECOVERY_STORE_SUMMARY: &str = "folders, clients, commands, schedules";
/// Under the choices while neither is selected.
pub const RECOVERY_NONE_SELECTED: &str = "Neither option is selected.\nChoosing one doesn\u{2019}t recover anything until you confirm it.";
/// Under Recover: what pressing it asks, before and after a choice.
pub const RECOVERY_SELECT_FIRST: &str =
    "Select an option to recover with Touch ID or your password.";
pub const RECOVERY_ASKS: &str = "Recover asks for Touch ID or your password.";
/// The same while the settings file lets only Touch ID count (`presence.allow_password`).
pub const RECOVERY_SELECT_FIRST_TOUCH_ID: &str = "Select an option to recover with Touch ID.";
pub const RECOVERY_ASKS_TOUCH_ID: &str = "Recover asks for Touch ID.";
// The library while Overcoil is stopped.
pub const RECOVERY_CAUSE_LABEL: &str = "What Overcoil found";
pub const RECOVERY_STORE: &str = "What it holds now";
pub const RECOVERY_FOLDERS: &str = "Folders";
pub const RECOVERY_CLIENTS: &str = "Connected agents and apps";
pub const RECOVERY_COMMANDS: &str = "Commands";
pub const RECOVERY_SCHEDULES: &str = "Schedules";
pub const RECOVERY_NONE: &str = "None";
pub const RECOVERY_CHOICES: &str = "How do you want to go on?";
pub const RECOVERY_CAUSE_RECORD_ALTERED: &str = "A record was changed";
pub const RECOVERY_DETAIL_RECORD_ALTERED: &str = "A record no longer matches what Overcoil signed, or isn\u{2019}t one Overcoil would write. Something other than Overcoil edited its files, or the key it signs with was replaced.";
pub const RECOVERY_CAUSE_CHAIN_BROKEN: &str = "Records are missing or out of order";
pub const RECOVERY_DETAIL_CHAIN_BROKEN: &str =
    "The records no longer follow one another: one was deleted, inserted or moved.";
pub const RECOVERY_CAUSE_HEAD_BEHIND: &str =
    "The records don\u{2019}t match the check in your keychain";
pub const RECOVERY_DETAIL_HEAD_BEHIND: &str =
    "The records end somewhere other than where Overcoil last wrote.";
pub const RECOVERY_CAUSE_KEY_MISSING: &str = "The key is missing";
pub const RECOVERY_DETAIL_KEY_MISSING: &str =
    "Your keychain no longer holds the key Overcoil signs its records with.";
pub const RECOVERY_CAUSE_KEY_UNREADABLE: &str = "The key can\u{2019}t be read";
pub const RECOVERY_DETAIL_KEY_UNREADABLE: &str = "Your keychain holds the key or its entry, but it couldn\u{2019}t be read without asking you, or it is damaged.";
pub const RECOVERY_RETRUST: &str = "Keep these records and review everything again";
pub const RECOVERY_RETRUST_DETAIL: &str = "Keeps folders, agents, profiles and disabled commands. Withdraws every approval; schedules need reconnecting.";
pub const RECOVERY_RESET: &str = "Start over";
pub const RECOVERY_RESET_DETAIL: &str =
    "Withdraws approvals, connected agents, folders and profiles.";
/// Marks the resolution to pick when unsure. It says when to pick it, never that it is safer:
/// both resolutions withdraw every approval.
pub const RECOVERY_UNSURE: &str = "Best if unsure";

/// A resolution's line: when to pick it, when it has such a mark, then what it keeps and
/// withdraws.
pub fn recovery_choice_detail(mark: Option<&str>, detail: &str) -> String {
    match mark {
        Some(mark) => format!("{mark}. {detail}"),
        None => detail.to_owned(),
    }
}
pub const RECOVERY_RECOVER: &str = "Recover";
pub const NOT_NOW: &str = "Not now";
/// The presence dialog's reason for each resolution, so the dialog names the one chosen.
pub const RECOVERY_RETRUST_REASON: &str =
    "keep Overcoil\u{2019}s records and review every approval again";
pub const RECOVERY_RESET_REASON: &str = "start Overcoil\u{2019}s records over";

// Approving unchanged commands again after a re-trust.
pub const REAPPROVAL_TITLE: &str = "Approve unchanged commands again";
pub const REAPPROVAL_SUBTITLE: &str = "Choose what to restore after keeping your records.";
pub const REAPPROVAL_INTRO: &str = "Overcoil checked these prior approvals and found the command files unchanged. A later revocation, narrower approval or pause could still have been lost.";
pub const REAPPROVAL_APPROVALS: &str = "Review the exact approvals";
pub const REAPPROVAL_CONFIRM: &str = "Confirm every run";
pub const REAPPROVAL_GRANTS: &str = "Its grants";
pub const REAPPROVAL_NO_SECRETS: &str = "no secrets";
pub const REAPPROVAL_CHANGE: &str = "To change a policy";
pub const REAPPROVAL_CHANGE_HOW: &str = "Untick and review separately";
pub const REAPPROVAL_SENSITIVE_VALUE: &str = "a sensitive value, kept only as a commitment";
pub const REAPPROVAL_NOTE: &str = "Approving doesn\u{2019}t test, sandbox or verify the code.\nEach schedule has its own checkbox; leaving one unchecked keeps it off.";
pub const REAPPROVAL_PRESENCE: &str = "One Touch ID covers the commands selected.";
pub const REAPPROVAL_REVIEW: &str = "Review one by one instead";
/// How a command runs under the approval repeated, after where its file is.
pub const REAPPROVAL_RUNS_SAVED: &str = "runs on its own with saved inputs";
pub const REAPPROVAL_RUNS_ANY: &str = "runs on its own with any inputs its file accepts";
pub const REAPPROVAL_ASKS: &str = "asks before each run";
pub const REAPPROVAL_ASKS_TARGET: &str = "asks you to type its target before each run";
/// "\u{2611} Summarize support inbox", or the empty box while unchecked.
pub fn checked_label(label: &str, checked: bool) -> String {
    let mark = if checked { "\u{2611}" } else { "\u{2610}" };
    format!("{mark} {label}")
}

/// Approve, naming how many commands are checked, before the Touch ID dialog.
pub fn reapproval_approve(count: usize) -> String {
    match count {
        1 => "Approve 1 command".to_owned(),
        n => format!("Approve {n} commands"),
    }
}

pub fn reapproval_presence_reason(count: usize) -> String {
    match count {
        1 => "approve 1 command again".to_owned(),
        n => format!("approve {n} commands again"),
    }
}

/// A profile with its revision, as the sheet lists it: "homebrew revision 1".
pub fn reapproval_profile(name: &str, revision: u64) -> String {
    format!("{name} revision {revision}")
}

/// A `confirm_target` policy's target: the inputs typed to confirm, or the label.
pub fn reapproval_target_inputs(params: &[String]) -> String {
    format!("Type {} to confirm", params.join(", "))
}

pub fn reapproval_target_label(text: &str) -> String {
    format!("Type \u{201c}{text}\u{201d} to confirm")
}

/// A refusal of the step, naming the command it is about.
pub fn reapproval_refused(title: &str, reason: Option<&str>, message: &str) -> String {
    match reason {
        Some("no_prior_approval") => format!(
            "{title} no longer matches an approval from before the lockdown.\nNothing was approved; review it on its own."
        ),
        Some("differs_from_prior_approval") => format!(
            "{title} would not be approved exactly as before the lockdown.\nNothing was approved; review it on its own."
        ),
        _ => format!("{title}: {message}"),
    }
}

pub const ITEM_RUNTIME_DETAIL: &str =
    "Runs and schedules wait until Overcoil\u{2019}s background item is turned back on.";
pub const ITEM_RUNTIME_NOT_REGISTERED_DETAIL: &str = "Overcoil couldn\u{2019}t add its background item, so the runtime can\u{2019}t start. Runs and schedules wait until it is added.";
pub const ITEM_RUNTIME_NOT_RUNNING_DETAIL: &str =
    "Overcoil asked macOS to start it. Runs and schedules wait until it answers.";
pub const ITEM_RUNTIME_UNREACHABLE_DETAIL: &str = "Runs and schedules wait until it answers.";
/// The menu's note in a copy run from outside the installed locations (`core::placement`). It
/// names no path: the installed copy may be in either Applications folder, or nowhere yet.
pub fn stray_copy_note() -> String {
    "This copy of Overcoil isn\u{2019}t in the Applications folder, so it leaves the background item alone.".to_owned()
}

// The question a copy opened outside the Applications folders asks once a launch
// (`core::moving`).
pub const MOVE_QUESTION_TITLE: &str = "Move Overcoil to Applications?";
pub const MOVE_QUESTION_MESSAGE: &str = "Overcoil runs from your Applications folder, where it starts at login and keeps itself up to date.";
pub const MOVE_QUESTION_QUIT: &str = "Quit";
pub const MOVE_QUESTION_MOVE: &str = "Move to Applications";

/// Why the last move to the Applications folder didn't happen, under the question's message.
pub fn move_failure(failure: super::MoveFailure) -> &'static str {
    use super::MoveFailure;
    match failure {
        MoveFailure::NoFolder => {
            "Overcoil can\u{2019}t write to /Applications or ~/Applications. Drag it to your Applications folder in the Finder."
        }
        MoveFailure::InstalledOpen => {
            "The Overcoil in your Applications folder is open. Quit it, then try again."
        }
        MoveFailure::CopyFailed => {
            "Overcoil couldn\u{2019}t be copied to your Applications folder. Drag it there in the Finder."
        }
        MoveFailure::ReplaceFailed => {
            "The Overcoil already in your Applications folder couldn\u{2019}t be replaced. Drag this one there in the Finder."
        }
        MoveFailure::OpenFailed => {
            "Overcoil is in your Applications folder now, but couldn\u{2019}t be opened from there. Quit, then open it from your Applications folder."
        }
        MoveFailure::Unsupported => {
            "This copy of Overcoil can\u{2019}t move itself. Drag it to your Applications folder in the Finder."
        }
    }
}

/// The move's line on standard error when a step didn't go as planned.
pub fn move_step_failed(path: &std::path::Path, reason: &str) -> String {
    format!("moving to Applications: {}: {reason}", path.display())
}

/// The move's line when the Applications folder already holds a newer Overcoil, which opens.
pub fn move_newer_installed(path: &std::path::Path) -> String {
    format!(
        "moving to Applications: {} is newer than this copy, so it opens and this copy stays",
        path.display()
    )
}

/// The move's line when Gatekeeper doesn't accept the copy, so its quarantine attribute stays.
pub fn move_quarantine_kept(path: &std::path::Path) -> String {
    format!(
        "moving to Applications: Gatekeeper didn\u{2019}t accept {}, so it keeps its quarantine attribute and macOS decides when it opens",
        path.display()
    )
}

// The uninstall step the app's executable runs with `--unregister-background`.
pub const UNREGISTERED_BACKGROUND: &str = "Overcoil\u{2019}s background item is unregistered.";
pub const BACKGROUND_WAS_NOT_REGISTERED: &str =
    "Overcoil\u{2019}s background item was not registered.";
pub const UNREGISTER_BACKGROUND_FAILED: &str =
    "Overcoil\u{2019}s background item could not be unregistered:";
pub const UNREGISTERED_APP_LOGIN_ITEM: &str =
    "Overcoil no longer opens at login: its own login item is unregistered.";
pub const UNREGISTER_APP_LOGIN_ITEM_FAILED: &str =
    "Overcoil\u{2019}s own login item could not be unregistered, so nothing else was:";
pub const DRAIN_NO_RUNTIME: &str = "No runtime is serving, so no run is running.";
/// The drain's line once the runtime takes no runs and none is running, for the uninstall and
/// the update alike.
pub const DRAINED: &str = "The runtime takes no new runs, and none is running.";
pub const DRAIN_FAILED: &str =
    "The runtime could not be asked to stop taking runs, so nothing was unregistered:";
pub const KEYCHAIN_ITEMS_REMOVED: &str =
    "The keychain items Overcoil\u{2019}s runtime created are removed.";
pub const KEYCHAIN_REMOVAL_FAILED: &str =
    "The keychain items Overcoil\u{2019}s runtime created could not all be removed:";
pub const LAUNCH_USAGE: &str =
    "usage: Overcoil --unregister-background [--remove-keychain-items] [--wait <seconds, 0 to 3600>]
       Overcoil --drain-for-update [--wait <seconds, 0 to 3600>]
       Overcoil --await-runtime-stop [--wait <seconds, 0 to 3600>]
       Overcoil --await-runtime [--any-version] [--wait <seconds, 0 to 3600>]
       Overcoil --claim-background
       Overcoil --undrain
       Overcoil --check-for-update";

// The update's steps (`scripts/update.sh`).
pub const DRAIN_FOR_UPDATE_FAILED: &str =
    "The runtime could not be asked to stop taking runs, so nothing was updated:";
pub const RUNTIME_STOPPED: &str = "The runtime stopped.";
pub const UNDRAINED: &str = "The runtime takes runs again.";
pub const NOT_DRAINED: &str = "The runtime was not draining, so nothing changed.";
pub const UNDRAIN_FAILED: &str = "The runtime could not be asked to take runs again:";
pub const RUNTIME_REFUSED_THE_APP: &str = "The runtime answered but refused this app:";

/// The update's line when runs outlast the drain's bound.
pub fn drain_for_update_timed_out(running: u64) -> String {
    let runs = match running {
        1 => "1 run is".to_owned(),
        n => format!("{n} runs are"),
    };
    format!(
        "{runs} still running, so nothing was updated. Cancel them with `overcoil run cancel <run id>`, or wait and run the update again. The runtime takes no new runs until it stops."
    )
}

/// The update's claim when the platform can't read the background item.
pub const BACKGROUND_CLAIM_UNREAD: &str = "Overcoil\u{2019}s background item could not be read, so it may still name another copy of Overcoil.";

/// The update's claim once the installed copy read the background item, with what macOS reports.
pub fn background_claimed(status: super::BackgroundStatus) -> String {
    use super::BackgroundStatus;
    let reported = match status {
        BackgroundStatus::Enabled => "enabled",
        BackgroundStatus::RequiresApproval => "switched off in System Settings",
        BackgroundStatus::NotRegistered => "not registered",
        BackgroundStatus::NotFound => "not found",
        BackgroundStatus::Unknown => "unknown",
    };
    format!("The installed copy read Overcoil\u{2019}s background item: {reported}.")
}

/// The refusal of a step on the background item from a copy outside the installed locations.
pub fn stray_copy_refused(bundle: &str) -> String {
    format!(
        "This copy of Overcoil runs from {bundle}, not from ~/Applications or /Applications, so it leaves the background item alone."
    )
}

// A second copy, in the other Applications folder from the installed copy (`crate::copies`).

/// The launch's line when it gives way to the copy at `app`, which is open or installed.
pub fn handed_over(app: &std::path::Path) -> String {
    format!(
        "Overcoil at {} is the copy in use, so this copy opens it and quits.",
        app.display()
    )
}

/// The launch's line when the copy at `app` could not be opened.
pub fn hand_over_failed(app: &std::path::Path, reason: &str) -> String {
    format!(
        "Overcoil at {app} is the copy in use, but it couldn\u{2019}t be opened ({reason}), so this copy quits without touching it. Open {app} instead.",
        app = app.display()
    )
}

/// The uninstall's step from a second copy: it leaves both items to the installed copy at
/// `installed`, which still uses them.
pub fn second_copy_leaves_items(installed: &std::path::Path) -> String {
    format!(
        "Overcoil at {} is the installed copy, so this copy left the background item and the login item to it.",
        installed.display()
    )
}

/// The uninstall's step from a second copy asked to delete the keychain items, which the
/// installed copy's runtime still uses.
pub fn second_copy_keeps_data(installed: &std::path::Path) -> String {
    format!(
        "Overcoil at {installed} is the installed copy and its runtime uses the keychain items, so nothing was removed. Uninstall that copy too, or this one without --remove-data.",
        installed = installed.display()
    )
}

/// The update's claim from a second copy, which leaves the background item where it is.
pub fn second_copy_claims_nothing(installed: &std::path::Path) -> String {
    format!(
        "Overcoil at {} is the installed copy, so this copy leaves the background item to it.",
        installed.display()
    )
}

// The launch's installation steps (`crate::installation`), each one line on standard error.

/// The link step's line once it made the link.
pub fn cli_link_made(link: &std::path::Path) -> String {
    format!(
        "{} now links to this copy\u{2019}s command-line tool.",
        link.display()
    )
}

/// The link step's line once it made again a link into the other installed location.
pub fn cli_link_remade(link: &std::path::Path) -> String {
    format!(
        "{} linked to a copy of Overcoil that is gone, so it now links to this copy\u{2019}s command-line tool.",
        link.display()
    )
}

/// The link step's line when the link is already this copy's.
pub fn cli_link_present(link: &std::path::Path) -> String {
    format!(
        "{} links to this copy\u{2019}s command-line tool.",
        link.display()
    )
}

/// The link step's line when something else is at the path.
pub fn cli_link_left(link: &std::path::Path) -> String {
    format!(
        "{} is not a link to this copy\u{2019}s command-line tool, so it was left as it is.",
        link.display()
    )
}

/// The link step's line when the link could not be made.
pub fn cli_link_failed(link: &std::path::Path, reason: &str) -> String {
    format!("{} could not be made: {reason}", link.display())
}

/// The registration's line once Launch Services registered the bundle and its helper.
pub fn registered_with_launch_services(bundle: &std::path::Path) -> String {
    format!(
        "Launch Services registered {} and its runtime helper.",
        bundle.display()
    )
}

/// The registration's line when it failed, so the Dock, Finder and notifications may show an
/// earlier icon.
pub fn not_registered_with_launch_services(bundle: &std::path::Path, reason: &str) -> String {
    format!(
        "Launch Services did not register {}, so the Dock, Finder and notifications may show an earlier icon: {reason}",
        bundle.display()
    )
}

/// The registration's reason when `lsregister` did not start.
pub fn registration_did_not_start(reason: &str) -> String {
    format!("lsregister did not start: {reason}")
}

/// The registration's reason when `lsregister` failed.
pub fn registration_refused(reason: &str) -> String {
    format!("lsregister ended with {reason}")
}

/// The registration's reason when `lsregister` ran past its bound and was killed.
pub fn registration_timed_out(seconds: u64) -> String {
    format!("lsregister did not finish within {seconds} s")
}

/// The update's line when the stopped runtime still answers at the bound.
pub fn runtime_still_answers(wait_seconds: u64) -> String {
    format!("The runtime still answers after {wait_seconds} s.")
}

/// The update's line when the started runtime answers.
pub fn runtime_answers(version: &str) -> String {
    format!("Overcoil {version}\u{2019}s runtime answers.")
}

/// The update's line when a runtime of another version answered until the bound.
pub fn runtime_version_differs(seen: &str, expected: &str) -> String {
    format!("A runtime of Overcoil {seen} answers, not {expected}.")
}

/// The update's line when no runtime answered within the bound.
pub fn runtime_did_not_answer(wait_seconds: u64) -> String {
    format!("No runtime answered within {wait_seconds} s.")
}

/// The drain's line once the runtime takes no runs while `running` of them, one or more, still
/// run, for the uninstall and the update alike.
pub fn drain_waiting(running: u64, wait_seconds: u64) -> String {
    match running {
        1 => format!(
            "The runtime takes no new runs; waiting up to {wait_seconds} s for the one running."
        ),
        n => format!(
            "The runtime takes no new runs; waiting up to {wait_seconds} s for the {n} running."
        ),
    }
}

/// The uninstall step's line for the keychain items of one kind it removed.
pub fn keychain_items_removed(kind: crate::background::KeychainItemKind, count: usize) -> String {
    let what = match kind {
        crate::background::KeychainItemKind::SecretSlots => "secret slot",
        crate::background::KeychainItemKind::Chain => "policy chain",
    };
    let items = if count == 1 { "item" } else { "items" };
    format!("Removed {count} {what} {items} from the login keychain.")
}

/// The uninstall step's line for the commands' bundles whose privacy records it removed.
pub fn privacy_records_removed(count: usize) -> String {
    match count {
        1 => "Removed the privacy records macOS kept for 1 command\u{2019}s bundle.".to_owned(),
        n => format!("Removed the privacy records macOS kept for {n} commands\u{2019} bundles."),
    }
}

/// The uninstall step's line for a command's bundle whose privacy records stay.
pub fn privacy_records_kept(bundle: &str, reason: &str) -> String {
    format!(
        "The privacy records macOS keeps for {bundle} couldn\u{2019}t be removed ({reason}); remove them in System Settings, Privacy & Security."
    )
}

/// The uninstall step's line when a runtime still answers after the item was unregistered.
pub fn keychain_kept_while_runtime_answers(wait_seconds: u64) -> String {
    format!(
        "A runtime still answers after {wait_seconds} s, so no keychain item was removed. Quit it, then run the uninstall again."
    )
}

/// The uninstall step's line when runs are still running at the bound; nothing is unregistered.
pub fn drain_timed_out(running: u64) -> String {
    let runs = match running {
        1 => "1 run is".to_owned(),
        n => format!("{n} runs are"),
    };
    format!(
        "{runs} still running, so nothing was unregistered. Cancel them with `overcoil run cancel <run id>`, or wait and run the uninstall again. The runtime takes no new runs until it stops."
    )
}

// The review (`spec/design/core-screens.md`, review).

/// Where a note sits, as a line of the whole file, the numbering the code shows.
pub fn advisory_location(line: u64) -> String {
    format!("line {line}")
}

// How Overcoil will run it.

// The banner over the review.

// The review's screen.

// The decision pane.

// Details.

// Lifecycle changes, in the review's menu and on a row.

// Send back with a note.

// Add the value (`spec/design/core-screens.md`, add the value).

// What an approval covers (`spec/design/core-screens.md`, the decision pane's Stays the same).
/// Under a decision that asks for presence.
pub const PRESENCE_FOOTNOTE: &str =
    "macOS asks for Touch ID or your password.\nCancelling makes no decision.";
/// The same while the settings file lets only Touch ID count (`presence.allow_password`).
pub const PRESENCE_FOOTNOTE_TOUCH_ID: &str =
    "macOS asks for Touch ID.\nCancelling makes no decision.";

// Profiles.

/// What a decision that asked for presence shows when the dialog failed. A cancelled dialog
/// shows nothing.
pub const PRESENCE_FAILED: &str =
    "Overcoil couldn\u{2019}t confirm it was you, so nothing was sent.";
/// What a decision shows when it waited for Touch ID, or for a secret's value after it, longer
/// than the dialog stays open, and the core stopped waiting (`spec/design/core-screens.md`,
/// refused decisions).
pub const WAIT_ENDED: &str =
    "Overcoil stopped waiting for this answer, so nothing was sent.\nTry again.";
/// What a decision that was under way shows after the app recovered from an internal fault:
/// whether it reached the runtime isn't known.
pub const WAIT_INTERRUPTED: &str = "Something went wrong in Overcoil while this was under way.\nCheck whether it took effect, then try again.";
/// What a secret's save shows when Touch ID answered but no value came from its field.
pub const SECRET_VALUE_MISSING: &str =
    "Overcoil didn\u{2019}t get a value, so nothing was saved.\nType it, then save again.";
/// What a sheet's Touch ID area says while the system's dialog is up
/// (`spec/design/visual-system.md`, the Touch ID area).
pub const PRESENCE_WAITING: &str = "Waiting for Touch ID";
pub const PRESENCE_WAITING_DETAIL: &str = "Use Touch ID or your password in the macOS dialog.";
/// The same while the settings file lets only Touch ID count (`presence.allow_password`).
pub const PRESENCE_WAITING_DETAIL_TOUCH_ID: &str = "Use Touch ID in the macOS dialog.";

/// What a decision says when the runtime refused it with `presence_required`, by the refusal's
/// `details.reason` (`spec/policy/presence.md`, the assertion). A reason not named here keeps the
/// runtime's own sentence.
pub fn presence_refused(reason: &str) -> Option<&'static str> {
    match reason {
        "missing" => Some("Your Touch ID didn\u{2019}t reach Overcoil.\nTry again."),
        "expired" => Some("Your Touch ID came too late to count.\nTry again."),
        "used" => Some("That Touch ID was already used for an answer.\nTry again."),
        "unknown_challenge" => Some("Overcoil restarted while you answered.\nTry again."),
        "decision_mismatch" => Some("This changed after you looked.\nCheck it again, then answer."),
        "password_not_allowed" => {
            Some("Only Touch ID counts for this now.\nTry again with your finger.")
        }
        _ => None,
    }
}

// Toasts (`spec/design/visual-system.md`, toasts), each confirming a lifecycle change the person
// just made (`spec/design/core-screens.md`, lifecycle changes).

// Clients.

// The run sheet.
pub const CLOSE: &str = "Close";

// The run confirmation sheet.

// A flow's own run's confirmation.

// The run result.

pub const SCOPE_ANY_VALID: &str = "Any valid inputs";
// Ask your agent to fix it (`spec/design/core-screens.md`, ask your agent to fix it).

/// After the day of a grouped failure's earliest run, the cause its runs share: " \u{b7} same
/// cause: exit code 3"; for a single failure, the cause alone.
pub fn failure_cause(count: u64, cause: &str) -> String {
    match count {
        1 => format!("{SOURCE_SEPARATOR}{cause}"),
        _ => format!("{SOURCE_SEPARATOR}same cause: {cause}"),
    }
}

/// A failed run's cause, in a grouped failure's line.
pub fn cause_exit_code(code: i64) -> String {
    format!("exit code {code}")
}

/// A run its process's signal ended, in a grouped failure's line.
pub fn cause_signal(signal: &str) -> String {
    format!("ended by signal {signal}")
}

pub const CAUSE_NO_PROCESS: &str = "no process started";
pub const CAUSE_TIMED_OUT: &str = "it ran out of time";
pub const CAUSE_INTERRUPTED: &str = "it was interrupted";

pub fn requested_by(name: &str) -> String {
    format!("Requested by {name}")
}

/// "<seconds> s", a prepared invocation's timeout.
pub fn seconds(seconds: u64) -> String {
    format!("{seconds} s")
}

/// A byte count as a person reads it.
pub fn byte_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = KB * 1024;
    if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{} KB", bytes.div_ceil(KB))
    } else {
        format!("{bytes} B")
    }
}

/// A span in whole seconds in the short form a line holds: "2 h 12 min", "1 min 42 s", "8 s";
/// a part that is zero is left out, as are the seconds of a span of hours.
pub fn duration_short(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let rest = seconds % 60;
    match (hours, minutes, rest) {
        (0, 0, rest) => format!("{rest} s"),
        (0, minutes, 0) => format!("{minutes} min"),
        (0, minutes, rest) => format!("{minutes} min {rest} s"),
        (hours, 0, _) => format!("{hours} h"),
        (hours, minutes, _) => format!("{hours} h {minutes} min"),
    }
}

/// An identifier shortened to its first eight characters and an ellipsis.
pub fn short_id(id: &str) -> String {
    let head: String = id.chars().take(8).collect();
    if id.chars().count() > 8 {
        format!("{head}\u{2026}")
    } else {
        head
    }
}

// Schedules.
pub const TIMING_DAILY: &str = "Every day";
pub const MONDAY: &str = "Monday";
pub const TUESDAY: &str = "Tuesday";
pub const WEDNESDAY: &str = "Wednesday";
pub const THURSDAY: &str = "Thursday";
pub const FRIDAY: &str = "Friday";
pub const SATURDAY: &str = "Saturday";
pub const SUNDAY: &str = "Sunday";

// The runs list.

// The schedules screen (`spec/design/core-screens.md`, schedules).

pub const SCHEDULE_ON: &str = "On";
pub const SCHEDULE_NEEDS_REVIEW: &str = "Needs review";

// The schedule detail.

// A flow's schedule (`spec/design/flow-screens.md`, a flow's schedule).

// Timing words.
pub const TIMING_WEEKDAYS: &str = "Weekdays";
pub const TIMING_WEEKENDS: &str = "Weekends";
pub const TIMING_AT: &str = " at ";
pub const TIMING_AND: &str = " and ";

/// "Every 2 hours", "Every 30 minutes", "Every hour": an interval timing.
pub fn timing_every(seconds: u64) -> String {
    match span_words(seconds).strip_prefix("1 ") {
        // "Every hour", not "Every 1 hour".
        Some(unit) => format!("Every {unit}"),
        None => format!("Every {}", span_words(seconds)),
    }
}

/// A span of time in words: whole hours, else whole minutes, else seconds.
pub fn span_words(seconds: u64) -> String {
    let (count, unit) = if seconds >= 3600 && seconds.is_multiple_of(3600) {
        (seconds / 3600, "hour")
    } else if seconds >= 60 && seconds.is_multiple_of(60) {
        (seconds / 60, "minute")
    } else {
        (seconds, "second")
    };
    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}

/// "Once on 2026-10-04 at 10:00": a once timing, its local date and time as the proposal gave
/// them.
pub fn timing_once(date: &str, time: &str) -> String {
    format!("Once on {date} at {time}")
}

/// An input as `name = value`: a schedule's saved input, a chip, an exact scope's input.
pub fn input_value(name: &str, value: &str) -> String {
    format!("{name} = {value}")
}

// Pausing or removing a schedule while flows it started are running (`spec/design/core-screens.md`,
// schedules; `spec/policy/flows.md`, a withdrawn requester).

// The flows a withdrawn requester started that are running, in the dialog that asks whether they
// stop or finish (`spec/policy/flows.md`, a withdrawn requester).

// The sheet that turns a schedule on, reconnects or resumes it.

// Allow and turn on: one decision that lets a command run on its own with exactly a proposed
// schedule's saved inputs and turns the schedule on (`spec/design/core-screens.md`, turning a
// schedule on).
// Before the first run's day: ", first on Thursday, Oct 2", and ", first today" or ", first
// tomorrow" when the system names the day, which `ALLOWING_FIRST_ON_DATE` alone precedes.

// The toast after a schedule is turned on.

// The retention screen.
// Settings, Retention, and the Keep less sheet (`spec/design/core-screens.md`, Retention).

// The run result's artifacts.

// The examples screen.

// An assertion's check and why it didn't hold, in words.

// The review's saved examples panel and its reconnection panel.

// What stays the same in a re-approval (`spec/design/core-screens.md`, the decision pane).

// The choice of inputs under Run on its own.

// The before-and-after comparison on the examples screen.

// A routine's task, as a comparison cell says it.

// Onboarding: the welcome and setup sheets (`spec/design/core-screens.md`, onboarding).
pub const SETUP_BACK: &str = "Back";
pub const SETUP_CONTINUE: &str = "Continue";
pub const STEP_DONE: &str = "Done";
pub const FOLDER_DEFAULT_LEAF: &str = "Overcoil";
pub const AGENT_CLAUDE_CODE: &str = "Claude Code";
pub const AGENT_CODEX: &str = "Codex";
/// The command-line tool's default client (`labels::CLI_NAME`): where the person meets it, and
/// the command they type.
pub const CLIENT_CLI: &str = "Terminal (overcoil command)";
/// `overcoil mcp`'s default client (`labels::MCP_NAME`), which an agent host runs when its
/// configuration names no client.
pub const CLIENT_MCP: &str = "MCP client (overcoil mcp)";
/// A host card while its server is added and its enrollment begun, before Touch ID asks.
pub const AGENT_CONNECTING: &str = "Connecting";
pub const TRY_AGAIN: &str = "Try again";
/// A host card's button that rejects a request of its name begun outside the app.
pub const AGENT_REJECT_REQUEST: &str = "Reject request";
pub const AGENT_NOT_STORED: &str = "Overcoil couldn\u{2019}t save the connection\u{2019}s key, so it withdrew the request. Nothing was connected.";
/// Why connecting failed when the runtime couldn't be reached.
pub const AGENT_RUNTIME_UNREACHABLE: &str =
    "Overcoil couldn\u{2019}t reach its runtime, so nothing was connected. Try again in a moment.";
/// Why connecting failed for any other reason, which no sentence of its own names.
pub const AGENT_CONNECT_STOPPED: &str =
    "Connecting stopped before the request could be approved. Nothing was connected.";
pub const AGENT_REQUEST_GONE: &str =
    "The request ended before it could be approved. Nothing was connected.";
pub const INSTALL_NOT_STARTED: &str = "The installer couldn\u{2019}t be started on this Mac.";
pub const INSTALL_TIMED_OUT: &str =
    "The installer was still running after 10 minutes, so Overcoil stopped it.";
pub const INSTALL_UNSUPPORTED: &str = "Overcoil can\u{2019}t run the installer on this platform.";
pub const OPEN_SYSTEM_SETTINGS: &str = "Open System Settings";
/// The panel beside System Settings, whose icon is dragged into the Full Disk Access list.
pub const DISK_ACCESS_HELPER_TITLE: &str = "Drag Overcoil into the list";
/// Right whether or not System Settings already lists Overcoil, switched off, as it can once the
/// app has opened.
pub const DISK_ACCESS_HELPER_LINE: &str = "or switch it on if it\u{2019}s listed";

pub const OUTCOME_DECLINED: &str = "You declined it";

/// The name of the agent host a person picks.
pub fn agent_host_label(host: super::state::AgentHost) -> &'static str {
    match host {
        super::state::AgentHost::ClaudeCode => AGENT_CLAUDE_CODE,
        super::state::AgentHost::Codex => AGENT_CODEX,
    }
}

/// A host card for a host that isn't on this Mac: "Claude Code isn’t on this Mac yet.".
pub fn agent_not_found(host: &str) -> String {
    format!("{host} isn\u{2019}t on this Mac yet.")
}

/// The button that runs the host's official installer: "Install Claude Code".
pub fn agent_install(host: &str) -> String {
    format!("Install {host}")
}

/// Beneath a missing host's card while the settings file keeps Connect from installing it.
pub fn agent_install_off(host: &str) -> String {
    format!(
        "Your settings file keeps Overcoil from installing agents. Install {host} yourself, then connect it here."
    )
}

/// A host card while its installer runs: "Installing Claude Code".
pub fn agent_installing(host: &str) -> String {
    format!("Installing {host}")
}

/// A host card when its installer failed: "Couldn’t install Claude Code".
pub fn agent_install_failed(host: &str) -> String {
    format!("Couldn\u{2019}t install {host}")
}

/// Why installing failed when the installer couldn't be downloaded.
pub const INSTALL_DOWNLOAD_FAILED: &str =
    "The installer couldn\u{2019}t be downloaded. Check the internet connection and try again.";
/// Why installing failed when the installer ended without finishing.
pub const INSTALL_SCRIPT_FAILED: &str = "The installer stopped before it finished.";

/// Why the host still isn't there after its installer finished.
pub fn install_not_found(host: &str) -> String {
    format!("The installer finished, but {host} still isn\u{2019}t where Overcoil looks for it.")
}

/// A host card when connecting failed: "Couldn’t connect Claude Code".
pub fn agent_connect_failed(host: &str) -> String {
    format!("Couldn\u{2019}t connect {host}")
}

/// What the Touch ID dialog says it is for: "connect Claude Code to Overcoil".
pub fn agent_presence_reason(host: &str) -> String {
    format!("connect {host} to Overcoil")
}

/// A host card while a request of its name begun outside the app waits, and why Connect waits.
pub fn agent_request_elsewhere(host: &str) -> String {
    format!("Another {host} request is waiting")
}

/// What that request means: Connect can begin only once it is decided.
pub fn agent_request_elsewhere_detail(host: &str) -> String {
    format!(
        "It began outside this app, so Overcoil never approves it here. Reject it to connect {host} in one press, or approve it in Settings, General by its pairing code."
    )
}

/// Why connecting failed when the host's configuration file couldn't be edited safely:
/// "Overcoil couldn’t add itself to ~/.claude.json safely, so it left the file as it was.".
pub fn agent_file_unchanged(file: &str) -> String {
    format!("Overcoil couldn\u{2019}t add itself to {file} safely, so it left the file as it was.")
}

// What Overcoil saw, in the words of `spec/design/core-screens.md` (run outcomes): the row word
// and the outcome card's.

// What the routine reports, as its card and as a row say it.

// The run result's headline, one fixed sentence for the pair, and the line under it.

// Who asked for a run, after when.

// The run result's cards and sections.
pub const SAW_LABEL: &str = "Overcoil saw";
pub const REPORTS_LABEL: &str = "Routine reports";
pub const RUN_AGAIN: &str = "Run again";

/// "Exit code 0 \u{b7} accepted by this command", or the code and the codes it accepts.
pub fn exit_code_text(code: i64, accepted: bool, codes: Option<&[u8]>) -> String {
    if accepted {
        return format!("Exit code {code}{SOURCE_SEPARATOR}accepted by this command");
    }
    match codes.filter(|codes| !codes.is_empty()) {
        Some(codes) => {
            let listed: Vec<String> = codes.iter().map(u8::to_string).collect();
            format!(
                "Exit code {code}{SOURCE_SEPARATOR}this command accepts {}",
                listed.join(", ")
            )
        }
        None => format!("Exit code {code}{SOURCE_SEPARATOR}not accepted by this command"),
    }
}

/// "Ended by signal <name>".
pub fn signal_text(signal: &str) -> String {
    format!("Ended by signal {signal}")
}

/// "It didn't start: <why>".
pub fn spawn_text(error: &str) -> String {
    format!("It didn\u{2019}t start: {error}")
}

/// Words in curly quotes.
pub fn quoted(words: &str) -> String {
    format!("\u{201c}{words}\u{201d}")
}

/// The bytes a capture lost, in place of them.
pub fn gap_text(bytes: u64) -> String {
    format!("\u{2026} {} not kept", byte_size(bytes))
}

// A run that hasn't ended.

/// "handed off by Turn Slack feedback into PRs": a detached run, where who started it shows.
pub fn handed_off_by(flow: &str) -> String {
    format!("handed off by {flow}")
}

/// An instant less than a minute past, beside who asked: "Terminal asked · just now".
pub const JUST_NOW: &str = "just now";

// The output sheet.

/// What a screen reader says before a line on standard error.
pub const STDERR_MARK: &str = "standard error";

// The runs list beside its run.

// Needs you.

/// A span from now as the design writes it beside an instant: "in 4 min", "2 h ago", and "just
/// now" for an instant less than a minute past.
pub fn relative_words(seconds: i64) -> String {
    if (-59..=0).contains(&seconds) {
        return JUST_NOW.to_owned();
    }
    let span = |seconds: u64| match seconds {
        seconds if seconds < 60 => format!("{seconds} s"),
        seconds if seconds < 3600 => format!("{} min", seconds / 60),
        seconds if seconds < 86_400 => format!("{} h", seconds / 3600),
        seconds => format!("{} d", seconds / 86_400),
    };
    if seconds >= 0 {
        format!("in {}", span(seconds.unsigned_abs()))
    } else {
        format!("{} ago", span(seconds.unsigned_abs()))
    }
}

/// What is left until an instant, as a waiting step says it: "12 more min", "2 more h".
pub fn time_left(seconds: i64) -> String {
    let seconds = seconds.max(0).unsigned_abs();
    if seconds < 3600 {
        format!("{} more min", seconds.div_ceil(60))
    } else {
        format!("{} more h", seconds / 3600)
    }
}

// A problem in the detail pane.

// The confirmation, in Needs you or the run sheet.

// The run sheet.

// A flow's run sheet (`spec/design/flow-screens.md`, a flow's run sheet): what its preview
// reports of each step, in the outline's words where the preview reports what they say.

/// Where a `json` field's text stops being JSON, by the parser's line and column.
pub fn json_syntax(line: usize, column: usize, ends_early: bool) -> String {
    if ends_early {
        format!("The JSON ends before it is complete, at line {line}, column {column}.")
    } else {
        format!("This isn\u{2019}t valid JSON at line {line}, column {column}.")
    }
}

/// Where a `json` field's value breaks the parameter's schema, with the keyword it breaks in
/// parentheses as the schema writes it.
pub fn json_problem(problem: &overcoil_format::v2::ValueProblem) -> String {
    use overcoil_format::v2::Broken;
    let part = if problem.at.is_empty() {
        "The value".to_owned()
    } else {
        format!("The value at {}", problem.at)
    };
    let count = |count: u64, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let (rule, keyword) = match &problem.broken {
        Broken::Type(kind) => (
            format!(
                "must be {}",
                match *kind {
                    "integer" => "an integer",
                    "boolean" => "true or false",
                    "array" => "an array",
                    "object" => "an object",
                    _ => "a string",
                }
            ),
            "type",
        ),
        Broken::Enum(values) => (
            format!(
                "must be one of {}",
                values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "enum",
        ),
        Broken::MinLength(n) => (
            format!(
                "must be at least {} long",
                count(*n, "character", "characters")
            ),
            "minLength",
        ),
        Broken::MaxLength(n) => (
            format!(
                "must be at most {} long",
                count(*n, "character", "characters")
            ),
            "maxLength",
        ),
        Broken::Pattern(pattern) => (format!("must match {pattern}"), "pattern"),
        Broken::Minimum(bound) => (format!("must be at least {bound}"), "minimum"),
        Broken::Maximum(bound) => (format!("must be at most {bound}"), "maximum"),
        Broken::MinItems(n) => (
            format!("must hold at least {}", count(*n, "item", "items")),
            "minItems",
        ),
        Broken::MaxItems(n) => (
            format!("must hold at most {}", count(*n, "item", "items")),
            "maxItems",
        ),
        Broken::Required(name) => (format!("must have the member \"{name}\""), "required"),
    };
    format!("{part} {rule} ({keyword}).")
}

/// A `json` value holding a number that isn't a whole number in the range every number takes.
pub const JSON_NOT_WHOLE_NUMBERS: &str = "Every number in a json value must be a whole number from -9007199254740991 to 9007199254740991.";
/// A `json` value that is a string holding U+0000 (`spec/format/parameters.md`, values).
pub const JSON_STRING_HOLDS_NUL: &str =
    "A value that is a string can\u{2019}t hold the character U+0000.";

/// A `json` value whose compact form is past the bound a `json` value may have.
pub fn json_too_long(bytes: usize) -> String {
    format!(
        "Written compactly it is {bytes} bytes, above the {} a json value may have.",
        overcoil_format::v2::MAX_JSON_VALUE_BYTES
    )
}

// The library, Needs you and the inspector (`spec/design/core-screens.md`, library).

// The words a row and the inspector say a command's state in.
pub const WORDS_NEW: &str = "New";
pub const WORDS_APPROVED: &str = "Approved";
pub const WORDS_NEEDS_REVIEW: &str = "Needs review";
pub const WORDS_HAS_ERRORS: &str = "Has errors";
pub const WORDS_DUPLICATE: &str = "Duplicate";
pub const WORDS_FILE_MISSING: &str = "File missing";
pub const WORDS_TURNED_OFF: &str = "Turned off";
pub const WORDS_ARCHIVED: &str = "Archived";

/// The words of a command whose folder can't be reached.
pub fn folder_offline(folder: &str) -> String {
    format!("{folder} is offline")
}

// A row's status line.

// A row's action and the row menu.
pub const RUN: &str = "Run";

// The shortcut bar.

// Needs you.

// The inspector.

// The Manage sheet.

// The inspector head's line, before the folder: who decided or wrote the current version and
// when, each time in its own part.

// The archive sheet (`spec/design/core-screens.md`, lifecycle changes).

// Run outcomes in words (`spec/design/core-screens.md`, run outcomes): a row's word and the
// outcome card's for what Overcoil saw, and the card's and a row's for what the routine reports.
pub const OUTCOME_WAITING_TO_START: &str = "Waiting to start";
pub const OUTCOME_WAITING_FOR_YOU: &str = "Waiting for you";
pub const OUTCOME_RUNNING: &str = "Running";
pub const OUTCOME_FINISHED: &str = "Finished";
pub const OUTCOME_FAILED: &str = "Failed";
pub const OUTCOME_CANCELLED: &str = "Cancelled";
pub const OUTCOME_TIMED_OUT: &str = "Timed out";
pub const OUTCOME_INTERRUPTED: &str = "Interrupted";
pub const OUTCOME_DIDNT_START: &str = "Didn\u{2019}t start";
pub const TASK_CARD_DONE: &str = "Done";
pub const TASK_CARD_INCOMPLETE: &str = "Incomplete";
pub const TASK_CARD_FAILED: &str = "Failed";
pub const TASK_CARD_NO_REPORT: &str = "No report";
pub const TASK_CARD_UNREADABLE: &str = "Report unreadable";
pub const TASK_ROW_DONE: &str = "reports done";
pub const TASK_ROW_INCOMPLETE: &str = "reports incomplete";
pub const TASK_ROW_FAILED: &str = "reports failed";
pub const TASK_ROW_NO_REPORT: &str = "no report";
pub const TASK_ROW_UNREADABLE: &str = "report unreadable";

// Run policies as said outside the review (`spec/design/core-screens.md`, run policies).

// The menu bar extra and its setting (`spec/design/core-screens.md`, the menu bar extra and
// General; decision 0015).
pub const MENU_BAR_TITLE: &str = "Overcoil";

/// What a screen reader hears for the status item: "Overcoil", then "2 need you", "1 running"
/// and "1 serving" while they hold.
pub fn status_item_label(needs_you: u64, running: u64, serving: u64) -> String {
    let mut parts = vec![MENU_BAR_TITLE.to_owned()];
    if needs_you > 0 {
        parts.push(format!("{needs_you} need you"));
    }
    if running > 0 {
        parts.push(format!("{running} running"));
    }
    if serving > 0 {
        parts.push(format!("{serving} serving"));
    }
    parts.join(", ")
}

// A result's links (`spec/design/core-screens.md`, run result; `spec/results/result-file.md`,
// showing and opening links).

pub const COPY_LINK: &str = "Copy link";

/// "Pull request 100, opens code.example.com": the label, then where the link goes.
pub fn link_accessibility(label: &str, host: &str) -> String {
    format!("{label}, opens {host}")
}

// A flow's run (`spec/design/flow-screens.md`, a flow's run, the run outline and the timeline).

// A flow's outcome: the row word where it differs from any run's, and the outcome card.

// How a step settled.

// The run outline's lines (`spec/design/flow-screens.md`, the run outline).

// A flow's run nested under its row in Runs.

// What became of an offer an offered step made; nothing while it is open.

// Where a live step stands.

// The outline's line for each step, in the file's terms (`spec/design/flow-screens.md`, steps
// and their bounds).

// A condition in words.

// While a flow stops (`spec/design/flow-screens.md`, while a flow stops): the first sentence,
// around the instant of the first stop, then a clause for what still runs.

// The timeline.

/// "issue 2", an item's lane, by the name its fan-out gives an item, counted from 1.
pub fn item_label(name: Option<&str>, index: u16) -> String {
    format!("{} {}", name.unwrap_or("item"), u32::from(index) + 1)
}

// A flow's review (`spec/design/flow-screens.md`, review of a flow, a changed flow, the decision
// pane for a flow), a command's detected calls, Used by and a flow in the inspector.

/// "an item of issues", the input a fan-out's item fills.
pub fn decided_by_item(each: &str) -> String {
    format!("an item of {each}")
}

/// "the readiness of server", the input a service's readiness value fills.
pub fn decided_by_ready(service: &str) -> String {
    format!("the readiness of {service}")
}

/// "a lease of port", the number a scope's item leased.
pub fn decided_by_lease(lease: &str) -> String {
    format!("a lease of {lease}")
}

/// "What changed · lines 17–19", over the lines a change adds or removes, each run of lines
/// as its first and last.
pub fn what_changed(runs: &[(u64, u64)]) -> String {
    let lines = match runs {
        [(first, last)] if first == last => advisory_location(*first),
        _ => format!(
            "lines {}",
            runs.iter()
                .map(|(first, last)| if first == last {
                    first.to_string()
                } else {
                    format!("{first}\u{2013}{last}")
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    format!("What changed{SOURCE_SEPARATOR}{lines}")
}

/// "old_files (integer)", one output the file declares.
pub fn output_text(name: &str, kind: &str) -> String {
    format!("{name} ({kind})")
}

// Approving a flow (`spec/design/flow-screens.md`, the decision pane for a flow, the approval
// sheet for a flow, re-acknowledging the flows, a command's detected calls, a flow in the
// inspector).

/// "archive.files ← scan /files", an input an earlier step's output decides.
pub fn edge_from_step(step: &str, input: &str, producer: &str, pointer: &str) -> String {
    format!("{step}.{input} \u{2190} {producer} {pointer}")
}

/// "scan.folder ← folder", an input the flow's own input, or anything else decided at run time,
/// decides.
pub fn edge_from(step: &str, input: &str, by: &str) -> String {
    format!("{step}.{input} \u{2190} {by}")
}

// Why a flow can't be re-acknowledged (`spec/policy/errors.json`, `reacknowledgment_refused`
// and `examples_failing`), as a clause after "goes back to review:".

// Stopping a flow (`spec/design/flow-screens.md`, stopping a flow, while a flow stops).

// What a flow leaves for the person (`spec/design/flow-screens.md`, Needs you: waiting steps and
// offers, a waiting step, running an offer, the menu bar).

/// A flow whose run the app couldn't read, where its title would be.
pub const A_FLOW: &str = "a flow";

/// "Step 1 of Deploy harbor-core", or "A step of Deploy harbor-core" when its graph gives the
/// step no number.
pub fn step_of_flow(number: &str, flow: &str) -> String {
    if number.is_empty() {
        format!("A step of {flow}")
    } else {
        format!("Step {number} of {flow}")
    }
}

/// Why an offer waits for the person: "Over its daily limit of 6", "Over its limit of 3 at
/// once", or "Its flow offers this step"; a limit the flow's graph doesn't give is left out.
pub fn offer_reason(reason: &str, limit: Option<u64>) -> String {
    match (reason, limit) {
        ("daily_cap", Some(limit)) => format!("Over its daily limit of {limit}"),
        ("daily_cap", None) => "Over its daily limit".to_owned(),
        ("live_cap", Some(limit)) => format!("Over its limit of {limit} at once"),
        ("live_cap", None) => "Over its limit at once".to_owned(),
        _ => "Its flow offers this step".to_owned(),
    }
}

/// What is left of a wait: "12 minutes left", "1 hour left".
pub fn remaining_words(seconds: i64) -> String {
    let seconds = seconds.max(0).unsigned_abs();
    match seconds {
        0..60 => "Less than a minute left".to_owned(),
        60..3600 => match seconds.div_ceil(60) {
            1 => "1 minute left".to_owned(),
            minutes => format!("{minutes} minutes left"),
        },
        _ => match seconds / 3600 {
            1 => "1 hour left".to_owned(),
            hours => format!("{hours} hours left"),
        },
    }
}

// The decision window (`spec/design/core-screens.md`, the decision window).

/// The pager in the window's title bar: "1 of 3".
pub fn decision_position(at: usize, of: usize) -> String {
    format!("{at} of {of}")
}

/// What a screen reader says as a page opens: "1 of 3, Fetch Slack feedback".
pub fn decision_announcement(position: Option<&str>, title: &str) -> String {
    match position {
        Some(position) => format!("{position}, {title}"),
        None => title.to_owned(),
    }
}

pub const DECISION_PREVIOUS: &str = "Previous";
pub const DECISION_NEXT: &str = "Next";
pub const WAITING_FOR_TOUCH_ID: &str = "Waiting for Touch ID";
/// What a screen reader adds to a button that asks for Touch ID.
pub const ASKS_FOR_TOUCH_ID: &str = "Asks for Touch ID";
pub const DECLINE: &str = "Decline";
pub const APPROVE: &str = "Approve";
pub const APPROVE_ANYWAY: &str = "Approve anyway";
pub const SAVE: &str = "Save";
pub const BACK: &str = "Back";
/// The field for the note a decline sends the agent.
pub const DECLINE_NOTE_PROMPT: &str = "Add a note for the agent (optional)";
/// The note a decline sends when the person wrote none: the runtime takes no empty note.
pub const DECLINE_NOTE_DEFAULT: &str = "Declined in Overcoil, with no note.";

/// "Claude Code proposed a new command", before " · " and when.
pub fn proposed_new_command(client: Option<&str>) -> String {
    match client {
        Some(client) => format!("{client} proposed a new command"),
        None => "A new command was added to your folder".to_owned(),
    }
}

/// "Codex changed this command", before " · " and when.
pub fn changed_this_command(client: Option<&str>) -> String {
    match client {
        Some(client) => format!("{client} changed this command"),
        None => "This command\u{2019}s file changed".to_owned(),
    }
}

// A review page's facts.
/// The facts' panel's heading.
pub const DETAILS: &str = "Details";
pub const FACT_RUNS: &str = "Runs";
/// The review page's first fact row for a version that runs `automatic` with a `risk` other than
/// `low`, said as the author's statement, never as the engine's verdict.
pub const FACT_RISK: &str = "Risk";
/// The Risk row of a version its file marks high risk: the author’s statement.
pub const RISK_HIGH_REVIEW: &str = "High, as its file says";
pub const FACT_USES_SECRET: &str = "Uses secret";
pub const FACT_USES_PROFILE: &str = "Uses profile";
pub const FACT_FOLDER: &str = "Folder";
pub const FACT_SCHEDULE: &str = "Schedule";
pub const FACT_BUTTONS: &str = "Buttons";
pub const FACT_EXAMPLES: &str = "Examples";
pub const FACT_FILE: &str = "File";
pub const SECRET_SAVED: &str = "Saved";
pub const SECRET_NOT_SAVED: &str = "Not saved yet";
pub const SCHEDULE_NONE: &str = "None";
pub const BUTTON_RAYCAST: &str = "Raycast";
pub const BUTTON_STREAM_DECK: &str = "Stream Deck";
pub const EXAMPLES_PASSED: &str = "Passed";
pub const EXAMPLES_FAILED: &str = "Failed";
pub const EXAMPLES_NOT_VERIFIED: &str = "Not verified";
/// That the examples passed, with the cases that passed of all of them: "Passed · 2 of 2".
pub fn examples_passed_of(passed: usize, of: usize) -> String {
    format!("{EXAMPLES_PASSED} \u{b7} {passed} of {of}")
}
/// A path parameter's `within`, beside the working folder: "files within ~/Feedback".
pub fn folder_within(param: &str, within: &str) -> String {
    format!("{param} within {within}")
}
/// What a missed run does, after a schedule's timing.
pub const MISSED_SKIP: &str = "a missed run is skipped";
pub const MISSED_RUN_ONCE: &str = "a missed run runs once when Overcoil is back";
/// Before a schedule's next due instant: "next ".
pub const SCHEDULE_NEXT: &str = "next ";
/// The Run block's head: "Run · bash".
pub fn run_block_head(runner: &str) -> String {
    format!("Run \u{b7} {runner}")
}
pub const OPEN_FILE: &str = "Open file";
/// The Run block's toggle while its code is hidden: "Show code · 5 lines", "Show code · 1 line".
pub fn show_code(lines: usize) -> String {
    let unit = if lines == 1 { "line" } else { "lines" };
    format!("Show code \u{b7} {lines} {unit}")
}
/// The Run block's toggle while its code shows.
pub const HIDE_CODE: &str = "Hide code";
pub const APPROVE_FOOTER: &str = "Approves this exact version.\nChanging the file asks again.";
/// A changed command's footer: "Approves version 4. Changing the file asks again.".
pub fn approve_version_footer(version: u64) -> String {
    format!("Approves version {version}.\nChanging the file asks again.")
}
/// In place of Approve, for a file that schedules a command that asks on every run.
pub const TOUCH_ID_SCHEDULED: &str =
    "It asks for Touch ID on every run, so it can\u{2019}t run on a schedule";
/// In place of Approve, for a file that names a profile that is neither saved nor shipped with
/// Overcoil: "It uses the profile node-tools, which Overcoil doesn’t have, so it can’t be
/// approved".
pub fn profile_missing(name: &str) -> String {
    format!(
        "It uses the profile {name}, which Overcoil doesn\u{2019}t have, so it can\u{2019}t be approved"
    )
}
/// In place of Approve, when the runtime didn't say which revisions of the profiles the file
/// names are in force.
pub const PROFILES_UNREAD: &str =
    "Overcoil couldn\u{2019}t read the profiles it uses, so it can\u{2019}t be approved";
/// In place of Approve, for a flow that runs a command with no approval in force that its tap
/// can't approve with it, named by its title: "“Clear developer caches” isn’t approved yet, so
/// this flow can’t be approved until it is".
pub fn flow_child_not_approved(title: &str) -> String {
    format!(
        "\u{201c}{title}\u{201d} isn\u{2019}t approved yet, so this flow can\u{2019}t be approved until it is"
    )
}
/// In place of Approve, for a flow that runs a sub-flow with no approval in force: "“Weekly
/// digest” is a flow that isn’t approved yet, so this flow can’t be approved until it is".
pub fn flow_sub_flow_not_approved(title: &str) -> String {
    format!(
        "\u{201c}{title}\u{201d} is a flow that isn\u{2019}t approved yet, so this flow can\u{2019}t be approved until it is"
    )
}
/// In place of Approve, for a flow whose sub-flow runs a command that needs approval of its own
/// and has none: "“Delete old branches” needs your approval first, then you can approve this
/// flow.".
pub fn flow_inner_command_not_approved(title: &str) -> String {
    format!("\u{201c}{title}\u{201d} needs your approval first, then you can approve this flow.")
}
/// In place of Approve, for a flow whose tap would approve a command with it whose saved
/// examples failed on its file: "“Prune worktrees” failed its saved examples, so this flow can’t
/// be approved until they pass".
pub fn flow_child_examples_failed(title: &str) -> String {
    format!(
        "\u{201c}{title}\u{201d} failed its saved examples, so this flow can\u{2019}t be approved until they pass"
    )
}
/// In place of Approve, for a flow whose steps `command.graph` didn't answer.
pub const FLOW_STEPS_UNREAD: &str =
    "Overcoil couldn\u{2019}t read this flow\u{2019}s steps, so nothing was asked";
/// In place of Approve, for a flow whose `admission.forecast` the runtime didn't answer.
pub const FLOW_FORECAST_UNREAD: &str =
    "Overcoil couldn\u{2019}t read how this flow\u{2019}s steps would run, so nothing was asked";
/// In place of Approve, for a flow the forecast derived no grant for a step of: "Overcoil
/// couldn’t tell how “Clear developer caches” would run in this flow, so nothing was asked".
pub fn flow_step_grant_missing(title: &str) -> String {
    format!(
        "Overcoil couldn\u{2019}t tell how \u{201c}{title}\u{201d} would run in this flow, so nothing was asked"
    )
}
/// "1 step" or "2 steps".
fn steps_count(steps: usize) -> String {
    match steps {
        1 => "1 step".to_owned(),
        n => format!("{n} steps"),
    }
}
/// A new flow's footer when its tap approves children with it: "Approves this flow and 2 steps
/// with it. Changing the flow asks again.".
pub fn approve_flow_with_steps_footer(steps: usize) -> String {
    format!(
        "Approves this flow and {} with it.\nChanging the flow asks again.",
        steps_count(steps)
    )
}
/// A changed flow's footer when its tap approves children with it: "Approves version 4 and 1
/// step with it. Changing the flow asks again.".
pub fn approve_version_with_steps_footer(version: u64, steps: usize) -> String {
    format!(
        "Approves version {version} and {} with it.\nChanging the flow asks again.",
        steps_count(steps)
    )
}
/// "1 command" or "3 commands".
fn commands_count(commands: usize) -> String {
    match commands {
        1 => "1 command".to_owned(),
        n => format!("{n} commands"),
    }
}
/// A new flow's footer when its tap approves a sub-flow with it: "Approves this flow and 3
/// commands with it. Changing the flow asks again.".
pub fn approve_flow_with_commands_footer(commands: usize) -> String {
    format!(
        "Approves this flow and {} with it.\nChanging the flow asks again.",
        commands_count(commands)
    )
}
/// A changed flow's footer when its tap approves a sub-flow with it: "Approves version 4 and 3
/// commands with it. Changing the flow asks again.".
pub fn approve_version_with_commands_footer(version: u64, commands: usize) -> String {
    format!(
        "Approves version {version} and {} with it.\nChanging the flow asks again.",
        commands_count(commands)
    )
}
/// What a command inside a sub-flow uses, its saved secrets then its profiles: "uses
/// slack_token, node-tools".
pub fn inner_command_uses(names: &[String]) -> String {
    format!("uses {}", names.join(", "))
}
/// After a press, when the runtime couldn't be reached to answer it.
pub const RUNTIME_NOT_REACHED: &str =
    "Overcoil couldn\u{2019}t reach its runtime.\nTry again in a moment.";
/// In place of Approve, and after a press, when the page lacks a fact its decision records.
pub const DECISION_INCOMPLETE: &str =
    "Overcoil couldn\u{2019}t read everything this decision records, so nothing was asked";
/// A flow's steps, each with its child and how it runs.
pub const FLOW_STEPS: &str = "Steps";
pub const STEP_RUNS_AUTOMATICALLY: &str = "runs automatically";
pub const STEP_ASKS: &str = "asks for Touch ID";
pub const STEP_NOT_APPROVED: &str = "not approved yet";
/// A step whose child needs no approval, which the flow's tap approves with it.
pub const STEP_APPROVED_WITH_FLOW: &str = "approved with this flow";
/// The flows the same tap re-acknowledges.
pub const FLOW_REACKNOWLEDGES: &str = "Also approves again";
/// A flow's dynamic edges, each an input a step binds to a value decided at run time, which the
/// person accepts by approving the flow (`spec/policy/flows.md`, step grants).
pub const FLOW_EDGES: &str = "Decided at run time";
/// Beside a dynamic edge an agent's output decides.
pub const EDGE_FROM_AGENT: &str = "from an agent";

// A changed command.
/// "You approved version 3 on ", before the date.
pub fn approved_version_on(version: u64) -> String {
    format!("You approved version {version} on ")
}
/// After the date: ". Until you approve version 4, it won’t run.".
pub fn until_approved(version: u64) -> String {
    format!(". Until you approve version {version}, it won\u{2019}t run.")
}
/// A changed command whose approval is gone, or that never had one in force.
pub fn not_approved_until(version: u64) -> String {
    format!("Until you approve version {version}, it won\u{2019}t run.")
}
pub const WHAT_CHANGED: &str = "What changed";
/// What a screen reader says before a removed line of a changed command's diff.
pub const DIFF_REMOVED: &str = "Removed";
/// What a screen reader says before an added line of a changed command's diff.
pub const DIFF_ADDED: &str = "Added";
/// The row between two hunks of a changed command's diff, where kept lines are left out.
pub const DIFF_GAP: &str = "\u{22ef}";
/// What a screen reader says for that row.
pub const DIFF_GAP_LABEL: &str = "Unchanged lines left out";
/// "Run block · 3 lines".
pub fn run_block_changed(lines: usize) -> String {
    if lines == 1 {
        "Run block \u{b7} 1 line".to_owned()
    } else {
        format!("Run block \u{b7} {lines} lines")
    }
}
/// "Now uses ga_api_key".
pub fn now_uses_secret(name: &str) -> String {
    format!("Now uses {name}")
}
pub const SCHEDULE_ADDED: &str = "A schedule added";
pub const SCHEDULE_CHANGED: &str = "Schedule changed";
pub const SCHEDULE_REMOVED: &str = "Schedule removed";
/// "Raycast button added".
pub fn button_added(button: &str) -> String {
    format!("{button} button added")
}
pub const RUN_SETTING_CHANGED: &str = "Run setting changed";
/// The Run block's runner changed while its lines stayed as they were.
pub const RUN_BLOCK_RUNNER_CHANGED: &str = "Run block changed";
/// A parameter declaration changed, was added, removed or moved: its default included.
pub const INPUTS_CHANGED: &str = "Inputs changed";
/// The variables the command runs with changed beyond a secret it now uses.
pub const ENVIRONMENT_CHANGED: &str = "Environment changed";
pub const PROFILES_CHANGED: &str = "Profiles changed";
/// Its working folder, `cwd`, changed.
pub const FOLDER_CHANGED: &str = "Folder changed";
/// Its `timeout_seconds` changed.
pub const TIME_LIMIT_CHANGED: &str = "Time limit changed";
pub const OUTPUTS_CHANGED: &str = "Outputs changed";
/// Any other member of what an approval covers changed (`spec/format/digests.md`), such as its
/// risk, its exit codes or its effects.
pub const SETTINGS_CHANGED: &str = "Settings changed";
pub const DESCRIPTION_CHANGED: &str = "Description changed";
/// The file the approval in force covered isn't kept, so the page shows the whole file as it
/// reads now, with nothing to compare it with.
pub const EARLIER_VERSION_NOT_KEPT: &str = "Earlier version not kept";
/// A flow back to review because a command it runs changed, its own file the one approved: the
/// page's line before " · " and when.
pub const STEP_OF_FLOW_CHANGED: &str = "A step of this flow changed";
/// What changed on such a flow's page, one chip per changed command: "“Prune worktrees” changed".
pub fn command_changed(title: &str) -> String {
    format!("\u{201c}{title}\u{201d} changed")
}
/// The heading of the panel that shows a command a changed flow runs that changed too, which the
/// flow's tap approves with it again.
pub fn also_approves(title: &str) -> String {
    format!("Also approves \u{201c}{title}\u{201d}")
}
/// The tag beside that heading.
pub const CHILD_CHANGED_TAG: &str = "changed";
/// The note when a change makes a command need approval that didn't before.
pub const NOW_READS_SECRET: &str = "It now reads a secret, so it needs your Touch ID.";
pub const NOW_SCHEDULED: &str = "It now has a schedule, so it needs your Touch ID.";
pub const NOW_ON_BUTTON: &str = "It\u{2019}s now on a button, so it needs your Touch ID.";
/// The same while the settings file approves a version with no Touch ID
/// (`presence.approve_version`).
pub const NOW_READS_SECRET_APPROVAL: &str = "It now reads a secret, so it needs your approval.";
pub const NOW_SCHEDULED_APPROVAL: &str = "It now has a schedule, so it needs your approval.";
pub const NOW_ON_BUTTON_APPROVAL: &str = "It\u{2019}s now on a button, so it needs your approval.";

// Run with Touch ID.
pub const RUN_ASKS_EVERY_TIME: &str = "This command asks for Touch ID on every run.";
/// A waiting run whose run setting in force is `automatic`, such as an opened waiting step's
/// run inside its step's grant: its Run takes no Touch ID.
pub const RUNS_AUTOMATICALLY: &str = "Runs automatically";
pub const RUN_PRESSED_ON_STREAM_DECK: &str = "You pressed it on Stream Deck";
pub const RUN_YOU_ASKED: &str = "You asked to run it";
/// "Raycast asked to run it".
pub fn run_asked_by(client: &str) -> String {
    format!("{client} asked to run it")
}
/// A flow's step run: "Step 3 of Weekly report".
pub fn run_step_of(step: &str, flow: &str) -> String {
    format!("Step {step} of {flow}")
}
pub const RUN_WHAT_WILL_RUN: &str = "What will run";
/// The inputs' panel's heading.
pub const RUN_INPUTS: &str = "Inputs";
pub const RUN_ONCE_KEY: &str = "Runs once.\nThe key shows its progress.";
pub const RUN_ONCE_MENU: &str = "Runs once.\nThe menu bar shows its progress.";
/// A masked input's value.
pub const MASKED: &str = "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";
pub const RUN_DECLINED: &str = "You declined it, so it won\u{2019}t run.";
pub const RUN_EXPIRED: &str = "It waited too long, so it won\u{2019}t run.\nAsk for it again.";
pub const RUN_ENDED: &str = "It no longer waits for you.";

// Save a secret.
/// "Save a secret named slack_token".
pub fn save_secret_named(name: &str) -> String {
    format!("Save a secret named {name}")
}
/// "Fetch Slack feedback uses it. Nothing is saved under this name yet.".
pub fn secret_used_by(command: &str) -> String {
    format!("{command} uses it. Nothing is saved under this name yet.")
}
pub const SECRET_FIELD_LABEL: &str = "Secret value";
/// Over Save a secret's field.
pub const SECRET_VALUE_LABEL: &str = "Value";
/// "Kept in your Keychain. Commands that name slack_token get it while they run."
pub fn secret_note(name: &str) -> String {
    format!("Kept in your Keychain.\nCommands that name {name} get it while they run.")
}
pub const SECRET_FOOTER: &str =
    "Low-risk commands that name it can use it right away.\nOthers wait for your approval.";
/// The footer while another stricter approval setting is in force.
pub const SECRET_FOOTER_CHOSEN: &str = "Low-risk commands that name it can use it right away, except where you chose to be asked.\nOthers wait for your approval.";
/// The note while every command that uses a secret needs approval.
pub fn secret_note_asking(name: &str) -> String {
    format!(
        "Kept in your Keychain.\nOnly approved commands that name {name} get it, while they run."
    )
}
/// The footer while every command that uses a secret needs approval.
pub const SECRET_FOOTER_ASKING: &str = "Commands that name it can use it once you approve them.";

// Scheduled runs access, and a client's other requests.
/// "Let Claude Code see scheduled runs?".
pub fn access_title(client: &str) -> String {
    format!("Let {client} see scheduled runs?")
}
/// "Claude Code can see the runs it started. It’s asking to also see the runs your schedules
/// start.".
pub fn access_line(client: &str) -> String {
    format!(
        "{client} can see the runs it started. It\u{2019}s asking to also see the runs your schedules start."
    )
}
pub const ACCESS_CAN: &str = "See each scheduled run and its outcome";
pub const ACCESS_CANNOT: [&str; 3] = [
    "Can\u{2019}t start, change or stop them",
    "Can\u{2019}t read their output",
    "Can\u{2019}t see secrets",
];
/// A command-line client's request for access to every run (`spec/design/core-screens.md`,
/// every run access).
pub const EVERY_RUN_ACCESS_TITLE: &str = "Let the command line see every run?";
pub const EVERY_RUN_ACCESS_LINE: &str = "The command line can see the runs it started. It\u{2019}s asking to also see every other run, including the ones you, your schedules and other tools start.";
pub const EVERY_RUN_ACCESS_CAN: [&str; 2] = [
    "See every run and its outcome",
    "Read their output and the packages Fix with hands an agent",
];
pub const EVERY_RUN_ACCESS_CANNOT: [&str; 2] = [
    "Doesn\u{2019}t change which commands it can run",
    "Can\u{2019}t see secrets",
];
pub const ACCESS_FOOTER: &str = "Withdraw it any time in Connections.";
/// Who asked, on a request's page: "Claude Code asked", before " · " and when.
pub fn request_asked(client: &str) -> String {
    format!("{client} asked")
}
/// "Change the profile local-bin?".
pub fn request_profile_save_title(name: &str) -> String {
    format!("Change the profile {name}?")
}
/// "Delete the profile local-bin?".
pub fn request_profile_delete_title(name: &str) -> String {
    format!("Delete the profile {name}?")
}
pub const REQUEST_PROFILE_PATHS: &str = "Adds to PATH";
pub const REQUEST_PROFILE_PASSES: &str = "Passes from your environment";
pub const REQUEST_PROFILE_SETS: &str = "Sets";
pub const REQUEST_PROFILE_USED_BY: &str = "Used by";
pub const REQUEST_PROFILE_FOOTER: &str =
    "The commands that use it ask for your Touch ID again before their next run.";
/// The same while the settings file approves a version with no Touch ID
/// (`presence.approve_version`).
pub const REQUEST_PROFILE_FOOTER_APPROVAL: &str =
    "The commands that use it ask for your approval again before their next run.";
/// "Delete report.md?".
pub fn request_artifact_delete_title(name: &str) -> String {
    format!("Delete {name}?")
}
/// "Keep report.md past its expiry?".
pub fn request_artifact_protect_title(name: &str) -> String {
    format!("Keep {name} past its expiry?")
}
/// The run an artifact came from: "From the run of Weekly report started ", before the day.
pub fn artifact_from_run(command: &str) -> String {
    format!("From the run of {command} started ")
}
pub const ARTIFACT_DELETE_FOOTER: &str = "Deleting it can\u{2019}t be undone.";
pub const ARTIFACT_PROTECT_FOOTER: &str = "It stays until you delete it.";
pub const DELETE: &str = "Delete";
pub const KEEP: &str = "Keep";
/// "Empty the saved state of Weekly report?".
pub fn request_state_reset_title(command: &str) -> String {
    format!("Empty the saved state of {command}?")
}
pub const STATE_RESET_LINE: &str =
    "Its next run starts from nothing. Overcoil keeps one backup of what it saved.";
pub const STATE_RESET_FOOTER: &str = "Empties its state once.";
pub const EMPTY_STATE: &str = "Empty it";

// Connect.
/// "Connect Claude Code".
pub fn connect_title(client: &str) -> String {
    format!("Connect {client}")
}
/// Who asked, and what connecting gives: "Claude Code asked to connect.".
pub fn connect_asked(client: &str) -> String {
    format!("{client} asked to connect")
}
pub const CONNECT_GIVES_AGENT: &str = "Once connected, it can write commands and ask to run them.";
pub const CONNECT_GIVES_RAYCAST: &str =
    "Once connected and its folder added in Raycast, commands with a Raycast button appear there.";
pub const CONNECT_GIVES_STREAM_DECK: &str =
    "Once connected, commands with a Stream Deck button can be put on keys in the Stream Deck app.";
/// Stream Deck's connect page for the plugin's own request: what asked, then what connecting gives.
pub const CONNECT_STREAM_DECK_ASKED: &str = "The Overcoil plugin asked to connect a moment ago. Once connected, commands with a Stream Deck button can be put on keys in the Stream Deck app.";
/// What Stream Deck's connect page says its connection can do: its own words for the `stream_deck`
/// set (`spec/design/core-screens.md`, Connect).
pub const CONNECT_CAN_STREAM_DECK: [&str; 3] = [
    "List and run the commands that have a Stream Deck button",
    "Show each run on its key: running, done or failed",
    CAPABILITY_KEYS_RECORD,
];
pub const CONNECT_CANNOT_STREAM_DECK: [&str; 2] = [
    "Can\u{2019}t approve, change or schedule commands",
    "Can\u{2019}t see secrets, or runs it didn\u{2019}t start",
];
/// The pairing-code box of a request the client began: "Check that Raycast shows this code.".
pub fn connect_check_code(client: &str) -> String {
    format!("Check that {client} shows this code.")
}
pub const CONNECT_CANNOT: [&str; 2] = [
    "Can\u{2019}t approve anything: high-risk commands wait for you",
    "Can\u{2019}t see secrets",
];
pub const CONNECT_FOOTER: &str = "Disconnect it any time in Connections.";

// A waiting step and an offer.
/// After the instant: " · waiting ", before how long.
/// Before when a waiting step's flow started: "started 9:02".
pub const STEP_STARTED: &str = "started ";
/// How long a step has waited for the person: "waiting 4 min", in whole minutes past a minute.
pub fn step_waiting_for(seconds: u64) -> String {
    let shown = if seconds >= 60 {
        seconds - seconds % 60
    } else {
        seconds
    };
    format!("waiting {}", duration_short(shown))
}
pub const STEP_WAITING: &str = "Waiting";
/// A step that is done, with its duration: "done in 12 s".
/// "Stopping skips step 5 and runs the clean-up.".
pub fn skipping_step(step: &str, cleanup: bool) -> String {
    if cleanup {
        format!("Skipping step {step} runs the clean-up.")
    } else {
        format!("Skips step {step}.")
    }
}
pub const SKIP_STEP: &str = "Skip step";
pub const OPEN_STEP: &str = "Run step";
/// An offer's line: "Weekly report offers it", before " · " and when.
pub fn offer_asked(flow: &str) -> String {
    format!("{flow} offers it")
}
/// The Needs you line of an offer named by its item: "Fix issue · Weekly triage offers it".
pub fn item_offer_asked(child: &str, flow: &str) -> String {
    format!("{child} \u{b7} {}", offer_asked(flow))
}
/// The Needs you row for the rest of a flow's offers: "5 more".
pub fn offers_left(count: usize) -> String {
    format!("{count} more")
}
/// The line of a flow's remaining offers: "Weekly triage offers them".
pub fn offers_left_asked(flow: &str) -> String {
    format!("{flow} offers them")
}
/// After the command's title, in an offer's footer while a run of its command is active and the
/// command runs one at a time, and the footer's second line.
pub const OFFER_ALREADY_RUNNING: &str = " is already running.";
pub const OFFER_RUN_BOTH: &str = "Run both to allow several at once.";
pub const LATER: &str = "Later";
pub const RUN_BOTH: &str = "Run both";
pub const OFFER_FOOTER: &str = "Runs once, as you.\nDismissing it runs nothing.";

// A stopped flow's clean-up (`spec/design/core-screens.md`, Skip clean-up).
/// The window's title while it shows a flow that is cleaning up, and a stopping flow's word in
/// place of "Running".
pub const STOPPING: &str = "Stopping";
/// Before when the person stopped a flow: "you stopped it 1 min ago".
pub const STOPPED_BY_YOU: &str = "you stopped it ";
/// Before when a client stopped a flow: "Codex stopped it 1 min ago".
pub fn stopped_by(client: &str) -> String {
    format!("{client} stopped it ")
}
/// Before when a flow was stopped, when nothing says who stopped it: "stopped 1 min ago".
pub const STOPPED_BY_NOBODY_KNOWN: &str = "stopped ";
/// "Release is cleaning up".
pub fn cleaning_up(flow: &str) -> String {
    format!("{flow} is cleaning up")
}
/// The label over a stopped flow's clean-up steps.
pub const CLEANUP_LABEL: &str = "Clean-up";
/// A step the stop kept from finishing.
pub const STEP_STOPPED: &str = "Stopped";
/// A step that never ran for any other reason.
pub const STEP_SKIPPED: &str = "Skipped";
/// A clean-up step that runs, with how long it has run: "Running · 12s".
pub fn step_running_for(seconds: u64) -> String {
    format!(
        "{OUTCOME_RUNNING}{SOURCE_SEPARATOR}{}",
        short_duration(seconds)
    )
}
/// "Skipping stops the clean-up and ends Release now.".
pub fn skipping_cleanup(flow: &str) -> String {
    format!("Skipping stops the clean-up and ends {flow} now.")
}
pub const SKIP_CLEANUP: &str = "Skip clean-up";
pub const LET_IT_CLEAN_UP: &str = "Let it clean up";

// Lockdown recovery and approving unchanged commands again.
pub const RECOVERY_PAGE_TITLE: &str = "Overcoil stopped running commands";
pub const REAPPROVAL_PAGE_TITLE: &str = "Approve unchanged commands again";
pub const DECISION_PRESENCE_REASON: &str = "make this decision";
/// What the Touch ID dialog says confirming a waiting run is for, naming its command: "run
/// “Print a message”", which macOS puts after the app's name.
pub fn run_presence_reason(title: &str) -> String {
    format!("run \u{201c}{title}\u{201d}")
}
/// A command's words in the menu's Needs you, for a version that waits for its tap: "Proposed
/// by Codex", or "Added to your folder" when no client wrote the file.
pub fn item_proposed_by(writer: &str) -> String {
    format!("Proposed by {writer}")
}
pub const ITEM_ADDED_TO_FOLDER: &str = "Added to your folder";
/// "Changed by Codex", or "Changed in your folder" when no client wrote the file.
pub fn item_changed_by(writer: &str) -> String {
    format!("Changed by {writer}")
}
pub const ITEM_CHANGED_IN_FOLDER: &str = "Changed in your folder";
/// A flow back to review because a command it runs changed, its own file the one approved.
pub const ITEM_STEP_CHANGED: &str = "A step changed";
/// "Needs secret slack_token".
pub fn item_needs_secret(name: &str) -> String {
    format!("Needs secret {name}")
}
pub const STEP_FAILED: &str = "Failed";

// A folder request (`spec/design/core-screens.md`, Other pages).
/// "Add ~/Projects/scripts as a command folder?".
pub fn folder_request_title(path: &str) -> String {
    format!("Add {path} as a command folder?")
}
pub const FOLDER_REQUEST_LINE: &str = "Overcoil reads command files from it. Low-risk commands in it run without asking you, and high-risk ones wait for your approval.";
/// The line while any stricter approval setting is in force.
pub const FOLDER_REQUEST_LINE_CHOSEN: &str = "Overcoil reads command files from it. Low-risk commands in it run without asking you, except where you chose to be asked, and high-risk ones wait for your approval.";
pub const FACT_NAME: &str = "Name";
pub const FOLDER_CREATES_IT: &str = "Overcoil creates it";
pub const FOLDER_REQUEST_FOOTER: &str = "Adds this folder only.";
pub const ADD_FOLDER_DECIDE: &str = "Add folder";

// Saving secrets a client asked for (`spec/design/core-screens.md`, Saving secrets).
/// "Save 3 secrets from secrets.yaml?", or "Save 1 secret from secrets.yaml?".
pub fn secret_import_title(count: usize, file: &str) -> String {
    if count == 1 {
        format!("Save 1 secret from {file}?")
    } else {
        format!("Save {count} secrets from {file}?")
    }
}
/// What an import does, naming who asked.
pub fn secret_import_line(client: &str, count: usize) -> String {
    if count == 1 {
        format!(
            "Overcoil copies the value into your Keychain and doesn\u{2019}t show it to {client}. Low-risk commands can use it without asking you."
        )
    } else {
        format!(
            "Overcoil copies each value into your Keychain and doesn\u{2019}t show them to {client}. Low-risk commands can use them without asking you."
        )
    }
}
/// The same while another stricter approval setting is in force.
pub fn secret_import_line_chosen(client: &str, count: usize) -> String {
    if count == 1 {
        format!(
            "Overcoil copies the value into your Keychain and doesn\u{2019}t show it to {client}. Low-risk commands can use it without asking you, except where you chose to be asked."
        )
    } else {
        format!(
            "Overcoil copies each value into your Keychain and doesn\u{2019}t show them to {client}. Low-risk commands can use them without asking you, except where you chose to be asked."
        )
    }
}
/// The same while every command that uses a secret needs approval.
pub fn secret_import_line_asking(client: &str, count: usize) -> String {
    if count == 1 {
        format!(
            "Overcoil copies the value into your Keychain. {client} never sees it, and a command still needs your approval to use it."
        )
    } else {
        format!(
            "Overcoil copies each value into your Keychain. {client} never sees them, and a command still needs your approval to use one."
        )
    }
}
pub const SECRET_TYPED_TITLE: &str = "Save 1 secret from the command line?";
pub const SECRET_TYPED_LINE: &str = "Overcoil saves the value into your Keychain. Nothing else keeps it. Low-risk commands can use it without asking you.";
/// The same while another stricter approval setting is in force.
pub const SECRET_TYPED_LINE_CHOSEN: &str = "Overcoil saves the value into your Keychain. Nothing else keeps it. Low-risk commands can use it without asking you, except where you chose to be asked.";
/// The same while every command that uses a secret needs approval.
pub const SECRET_TYPED_LINE_ASKING: &str = "Overcoil saves the value into your Keychain. Nothing else keeps it, and a command still needs your approval to use it.";
pub const SECRETS_FROM: &str = "From";
pub const SECRET_TYPED_FROM: &str = "Entered on the command line";
pub const SECRETS_SAVED_AS: &str = "Saved as";
pub const SECRETS_COPIED_FROM: &str = "Copied from";
/// An entry that saves the file's whole content, where a key would be.
pub const SECRETS_WHOLE_FILE: &str = "whole file";
pub const SECRETS_REPLACES: &str = "Replaces the saved value";
pub const SECRETS_FOOTER: &str = "Values are never shown.\nReplace or delete each one in Secrets.";
pub const SECRET_SAVE_FOOTER: &str = "The value is never shown.\nReplace or delete it in Secrets.";
pub const SAVE_SECRETS: &str = "Save secrets";
pub const SAVE_SECRET: &str = "Save secret";
/// The command-line tool, as the line naming who asked says it: "Terminal asked".
pub const CLIENT_CLI_ASKER: &str = "Terminal";
/// "Saved 2 of 3 secrets from secrets.yaml", after an import that left entries unsaved.
pub fn secret_import_saved_title(saved: usize, total: usize, file: &str) -> String {
    format!("Saved {saved} of {total} secrets from {file}")
}
/// What is left after an import that left entries unsaved: "One couldn’t be saved. Fix the file
/// and ask again to add it; the other two are ready for your commands."
pub fn secret_import_saved_line(failed: usize, saved: usize) -> String {
    let failed_words = count_word(failed);
    let mut first = failed_words.chars();
    let failed_words = match first.next() {
        Some(letter) => letter.to_uppercase().chain(first).collect::<String>(),
        None => failed_words,
    };
    let them = if failed == 1 { "it" } else { "them" };
    let others = if saved == 1 {
        "the other one is".to_owned()
    } else {
        format!("the other {} are", count_word(saved))
    };
    format!(
        "{failed_words} couldn\u{2019}t be saved. Fix the file and ask again to add {them}; {others} ready for your commands."
    )
}
/// A count in words up to ten, then in digits.
fn count_word(count: usize) -> String {
    const WORDS: [&str; 11] = [
        "none", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    WORDS
        .get(count)
        .map_or_else(|| count.to_string(), |word| (*word).to_owned())
}
/// "Not saved: the key isn’t in the file", under an entry an import couldn't save.
pub fn secret_not_saved(reason: overcoil_protocol::decisions::SecretImportReason) -> String {
    use overcoil_protocol::decisions::SecretImportReason as Reason;
    let why = match reason {
        Reason::FileMissing => "the file isn\u{2019}t there",
        Reason::FileUnreadable => "Overcoil can\u{2019}t read the file",
        Reason::FileTooLarge => "the file is larger than 1 MB",
        Reason::FormatUnparseable => "the file\u{2019}s format can\u{2019}t be read",
        Reason::KeyNotFound => "the key isn\u{2019}t in the file",
        Reason::ValueNotScalar => "the key holds a list or a group, not a value",
        Reason::ValueEmpty => "the value is empty",
        Reason::ValueNotText => "the value isn\u{2019}t text",
        Reason::ValueTooLarge => "the value is longer than 16 KB",
    };
    format!("Not saved: {why}")
}

// A retention request (`spec/design/core-screens.md`, Other pages).
pub const RETENTION_REQUEST_TITLE: &str = "Keep less run history?";
/// "Keep less run history for Weekly report?".
pub fn retention_request_title_for(command: &str) -> String {
    format!("Keep less run history for {command}?")
}
pub const RETENTION_REQUEST_LINE: &str =
    "Overcoil removes what the new limits no longer cover as soon as you allow it.";
/// The heading of a retention request's limits.
pub const RETENTION_NEW_LIMITS: &str = "New limits";
pub const RETENTION_RUNS_KEPT: &str = "Runs kept";
pub const RETENTION_KEPT_FOR: &str = "Kept for";
pub const RETENTION_OUTPUT: &str = "Output per run";
pub const RETENTION_FILES_FOR: &str = "Files kept for";
pub const RETENTION_FILES_SPACE: &str = "Space for files";
pub const RETENTION_DETAILS_ONLY: &str = "Details only";
pub const RETENTION_DETAILS_ONLY_LINE: &str = "Keeps only when each run happened and how it ended";
pub const RETENTION_REQUEST_FOOTER: &str = "Removed history can\u{2019}t be brought back.";

// The settings file's lines that aren't applied (`spec/design/core-screens.md`, the settings
// file's problems): the Needs you row, its page and what Fix with hands the agent.

/// The Needs you row's title and the page's heading: "2 settings lines aren’t applied", "1
/// settings line isn’t applied", or, for a problem of the whole file, that the file isn't.
pub fn settings_problems_title(lines: usize, whole_file: bool) -> String {
    match (whole_file, lines) {
        (true, _) => "The settings file isn\u{2019}t applied".to_owned(),
        (false, 1) => "1 settings line isn\u{2019}t applied".to_owned(),
        (false, lines) => format!("{lines} settings lines aren\u{2019}t applied"),
    }
}
/// Before when the file was read, after its path: "~/Overcoil/overcoil.yaml · read today at
/// 17:41".
pub const SETTINGS_PROBLEMS_READ: &str = "read ";
pub const SETTINGS_PROBLEMS_LINE: &str =
    "Overcoil skips these lines and keeps what\u{2019}s in force until they change.";
pub const SETTINGS_PROBLEMS_LINE_WHOLE: &str =
    "Overcoil keeps what\u{2019}s in force until the file changes.";
pub const SETTINGS_PROBLEMS_NOTE: &str = "Your agent gets these lines and why each was skipped. It can correct the file; anything that widens what Overcoil allows still waits for your Touch ID.";
pub const SETTINGS_PROBLEMS_NOTE_WHOLE: &str = "Your agent gets the file\u{2019}s path and why it was skipped. It can correct the file; anything that widens what Overcoil allows still waits for your Touch ID.";
/// Where a problem is in the file: "Line 745".
pub fn settings_problem_line(line: u64) -> String {
    format!("Line {line}")
}
/// The settings file's problems page's footer button that opens the file.
pub const SETTINGS_PROBLEMS_OPEN_FILE: &str = "Open file";

/// Why one line isn't applied, as the page's row says it and the hand-off hands it over, and its
/// short form, which the Needs you row says of the first one.
pub(crate) fn settings_problem_words(why: &super::settings_problems::Why<'_>) -> (String, String) {
    use super::settings_problems::{Entry, Why};
    match why {
        Why::Unreadable => (
            "Overcoil can\u{2019}t read this file: it has to be a regular file your account owns.".to_owned(),
            "Overcoil can\u{2019}t read the file".to_owned(),
        ),
        Why::TooLarge => (
            "The file is larger than 256 KiB, so Overcoil doesn\u{2019}t read it.".to_owned(),
            "The file is larger than 256 KiB".to_owned(),
        ),
        Why::NotYaml => (
            "This isn\u{2019}t YAML Overcoil can read, so the file isn\u{2019}t applied.".to_owned(),
            "The file isn\u{2019}t YAML Overcoil can read".to_owned(),
        ),
        Why::NotAMapping { whole_file: true } => (
            "The file\u{2019}s top level isn\u{2019}t keys with values, so the file isn\u{2019}t applied.".to_owned(),
            "The file isn\u{2019}t keys with values".to_owned(),
        ),
        Why::NotAMapping { whole_file: false } => (
            "This has to hold keys with their values under it, so what it holds isn\u{2019}t applied.".to_owned(),
            "A section doesn\u{2019}t hold keys with values".to_owned(),
        ),
        Why::InvalidValue => (
            "This value isn\u{2019}t one the setting takes, so the line isn\u{2019}t applied.".to_owned(),
            "A value isn\u{2019}t one its setting takes".to_owned(),
        ),
        Why::UnknownMember { nearest } => (
            match nearest {
                Some(nearest) => format!(
                    "Overcoil has no setting by this name, so it ignores the line. The nearest one is {nearest}."
                ),
                None => "Overcoil has no setting by this name, so it ignores the line.".to_owned(),
            },
            "A line names no setting Overcoil has".to_owned(),
        ),
        Why::OutOfScope => (
            "This setting can\u{2019}t be set in this section, so the line isn\u{2019}t applied.".to_owned(),
            "A setting is in a section that can\u{2019}t take it".to_owned(),
        ),
        Why::UnknownEntry { entry } => (
            match entry {
                Some(entry) => {
                    let what = match entry {
                        Entry::Command => "command",
                        Entry::Folder => "folder",
                        Entry::Client => "client",
                        Entry::Schedule => "schedule",
                    };
                    format!(
                        "Overcoil doesn\u{2019}t know the {what} this entry names, so its lines aren\u{2019}t applied."
                    )
                }
                None => "Overcoil doesn\u{2019}t know what this entry names, so its lines aren\u{2019}t applied.".to_owned(),
            },
            "An entry names something Overcoil doesn\u{2019}t know".to_owned(),
        ),
        Why::TooManyEntries => (
            "This section holds more than 256 entries, so those after the 256th are ignored.".to_owned(),
            "A section holds more than 256 entries".to_owned(),
        ),
        Why::LooserThanGlobal => (
            "This is looser than the value in force at the top level, and an entry here can only make it stricter.".to_owned(),
            "A line is looser than the top-level value".to_owned(),
        ),
        Why::NoEffect => (
            "This cap is above the top-level value, so it changes nothing.".to_owned(),
            "A cap is above the top-level value".to_owned(),
        ),
        Why::BreaksRule { other: Some(other) } => (
            format!("This value has to agree with {other}, so the setting keeps the value it had."),
            format!("A value disagrees with {other}"),
        ),
        Why::BreaksRule { other: None } => (
            "This value breaks a rule between settings, so the setting keeps the value it had.".to_owned(),
            "A value breaks a rule between settings".to_owned(),
        ),
        Why::FolderPath => (
            "Only the app can move a registered folder. Put its path back, or remove the folder and add the new one in Commands.".to_owned(),
            "Only the app can move a folder".to_owned(),
        ),
        Why::ClientConnected { client, in_connections } => (
            if *in_connections {
                format!("Only the app can connect {client}. Connect it in Connections, or set this line back to false.")
            } else {
                format!("Only the app can connect {client}. Set this line back to false.")
            },
            "Only the app can connect a client".to_owned(),
        ),
        Why::RunsWithoutAsking { client, in_connections } => (
            if *in_connections {
                format!("Only the app can let {client} run commands without asking. Allow it in Connections, or take runs.without_approval out of this line.")
            } else {
                format!("Only the app can let {client} run commands without asking. Take runs.without_approval out of this line.")
            },
            "Only the app can allow runs without asking".to_owned(),
        ),
        Why::Capability { client, capability } => (
            format!("Only the app can change whether {client} has {capability}, so this line isn\u{2019}t applied. Take that change out of it."),
            format!("Only the app can change what {client} may do"),
        ),
        Why::NotConnected { client } => (
            format!("{client} isn\u{2019}t connected, so this line can\u{2019}t change what it may do. Take the line out."),
            format!("{client} isn\u{2019}t connected"),
        ),
        Why::OnlyTheApp => (
            "Only the app can make this change, so the line isn\u{2019}t applied.".to_owned(),
            "Only the app can make this change".to_owned(),
        ),
        Why::NotWrittenBack => (
            "Overcoil couldn\u{2019}t write a decision you made in the app into this line, so it may differ from what\u{2019}s in force. The decision holds, and Overcoil writes the line once it can.".to_owned(),
            "A decision couldn\u{2019}t be written into the file".to_owned(),
        ),
    }
}

/// The prompt Fix with hands the person\u{2019}s agent for the settings file\u{2019}s problems
/// (`spec/policy/fix-handoff.md`, the settings file\u{2019}s problems): fixed words with the
/// file\u{2019}s path and, for each problem, its line, its member, its reason\u{2019}s code and
/// the page\u{2019}s sentence, and nothing of the file\u{2019}s contents. While a problem is one
/// only the app can put right, the prompt says that only the person can, in the window that does
/// it, and that the agent may only offer to take the line out.
pub fn settings_fix_prompt(file: &str, lines: &[super::state::SettingsFixLine]) -> String {
    let whole_file = lines.iter().any(|line| line.member.is_none());
    let mut prompt = if whole_file {
        format!("Overcoil didn\u{2019}t apply its settings file {file}.")
    } else if lines.len() == 1 {
        format!("Overcoil didn\u{2019}t apply 1 line of its settings file {file}.")
    } else {
        format!(
            "Overcoil didn\u{2019}t apply {} lines of its settings file {file}.",
            lines.len()
        )
    };
    for line in lines {
        let place = match (line.line, line.member.as_deref()) {
            (Some(number), Some(member)) => format!("Line {number}, {member}"),
            (None, Some(member)) => member.to_owned(),
            (Some(number), None) => format!("Line {number}, the whole file"),
            (None, None) => "The whole file".to_owned(),
        };
        prompt.push_str(&format!(" {place} ({}): {}", line.reason, line.sentence));
    }
    prompt.push_str(
        " Correct the file so Overcoil can apply it, and keep every other line and comment as it is.",
    );
    let only_the_app = |prefix: &str| {
        lines.iter().any(|line| {
            line.reason == "needs_the_app"
                && line
                    .member
                    .as_deref()
                    .is_some_and(|member| member.starts_with(prefix))
        })
    };
    let window = match (only_the_app("clients."), only_the_app("folders.")) {
        (true, true) => Some("Overcoil\u{2019}s Connections or Commands window"),
        (true, false) => Some("Overcoil\u{2019}s Connections window"),
        (false, true) => Some("Overcoil\u{2019}s Commands window"),
        (false, false) => lines
            .iter()
            .any(|line| line.reason == "needs_the_app")
            .then_some("the Overcoil app"),
    };
    if let Some(window) = window {
        prompt.push_str(&format!(
            " A needs_the_app line asks for what only the person can grant, in {window}. Never try to grant it any other way: you may only offer to take that line out."
        ));
    }
    prompt
}

// A page of safety values the settings file asks for (`spec/design/core-screens.md`, other
// pages).

/// Who asked for a settings page, before when.
pub const SETTINGS_ASKED: &str = "Your settings file asked";
/// A settings page's title, for how many changes it lists.
pub fn settings_title(count: usize) -> String {
    if count == 1 {
        "Change a safety setting?".to_owned()
    } else {
        format!("Change {count} safety settings?")
    }
}
pub const SETTINGS_LINE: &str =
    "Your settings file asks for these values. What is in force stays until you allow them.";
/// The heading of a settings page's changes.
pub const SETTINGS_CHANGES: &str = "Changes";
/// A change that applies at the file's top level.
pub const SETTINGS_EVERYWHERE: &str = "Everywhere";
/// A change for one command, by its title, or one client, by its name.
pub fn settings_for(name: &str) -> String {
    format!("For {name}")
}
/// A change for one folder, by its name.
pub fn settings_for_folder(name: &str) -> String {
    format!("For the folder {name}")
}
/// A change for one schedule, by its ID.
pub fn settings_for_schedule(id: &str) -> String {
    format!("For the schedule {id}")
}
/// "From 300 to 600": the value in force, then the value asked for.
pub fn settings_from_to(from: &str, to: &str) -> String {
    format!("From {from} to {to}")
}
/// What separates the items of a list value.
pub const LIST_SEPARATOR: &str = ", ";
/// A list value with no item.
pub const SETTINGS_NONE: &str = "none";
pub const SETTINGS_LOOSER: &str = "Looser";
pub const SETTINGS_STRICTER: &str = "Stricter";
/// Beside a looser value of a key that decides what needs approval or presence.
pub const SETTINGS_REACHES_NEW: &str = "Reaches commands not yet written too";
/// Beside a stricter value that deletes kept data or cuts off access.
pub const SETTINGS_REMOVES: &str = "Removes what can\u{2019}t be brought back";
pub const SETTINGS_FOOTER: &str =
    "Nothing changes until you allow it.\nOne Touch ID covers every change on this page.";
/// A settings page's button, for how many changes it lists.
pub fn settings_decide(count: usize) -> String {
    if count == 1 {
        "Change setting".to_owned()
    } else {
        "Change settings".to_owned()
    }
}
pub const KEEP_LESS_DECIDE: &str = "Keep less";
/// "the last 50 runs".
pub fn last_runs(count: u64) -> String {
    if count == 1 {
        "the last run".to_owned()
    } else {
        format!("the last {count} runs")
    }
}
/// A retention duration in days, or in hours under a day: "30 days", "12 hours".
pub fn kept_duration(ms: u64) -> String {
    const HOUR: u64 = 3_600_000;
    const DAY: u64 = 24 * HOUR;
    let (count, unit) = if ms >= DAY {
        (ms / DAY, "day")
    } else {
        ((ms / HOUR).max(1), "hour")
    };
    if count == 1 {
        format!("1 {unit}")
    } else {
        format!("{count} {unit}s")
    }
}

// Run settings (`spec/design/core-screens.md`, run settings).
pub const RUN_SETTING_AUTOMATIC_REVIEW: &str = "Automatically, without asking";
/// The notice on the page of a version its file marks high risk and that runs `automatic`, saying
/// that its schedules run it unasked too when its file holds any.
pub fn automatic_risk_notice(scheduled: bool) -> &'static str {
    if scheduled {
        "Its file marks it high risk.\nOnce you approve it, it runs without asking you, on its schedule too."
    } else {
        "Its file marks it high risk.\nOnce you approve it, it runs without asking you."
    }
}
pub const RUN_SETTING_TOUCH_ID_REVIEW: &str = "Asks for Touch ID on every run";
/// The name a Stream Deck client goes by.
pub const CLIENT_STREAM_DECK: &str = "Stream Deck";

// Setup's window (`spec/design/core-screens.md`, onboarding), and the agent hand-off targets
// its connect step and Fix with name (`spec/policy/fix-handoff.md`).

pub const ONBOARD_WELCOME_TITLE: &str = "Welcome to Overcoil";
/// The words before the brand's lockup in the welcome's heading, which together read
/// `ONBOARD_WELCOME_TITLE`.
pub const ONBOARD_WELCOME_LEAD: &str = "Welcome to";
pub const ONBOARD_WELCOME_LINE: &str = "Overcoil runs the commands your agent writes, right here on your Mac. You stay in control: high-risk ones never run without your approval, and you see every run.";
/// The welcome's numbered steps, in order.
pub const ONBOARD_WELCOME_STEPS: [&str; 4] = [
    "Do a task once, yourself or with your agent.",
    "Ask your agent to save it as a command. Low-risk ones run right away, and high-risk ones wait for your Touch ID.",
    "Run it whenever you need it: ask your agent, or press it in Raycast or on a Stream Deck key.",
    "Put it on a schedule, and it runs on its own.",
];
/// The second step while every command needs approval (`approval.needed_when.always`).
pub const ONBOARD_WELCOME_SAVE_ASKING: &str =
    "Ask your agent to save it as a command, and approve it with Touch ID.";
pub const ONBOARD_GET_STARTED: &str = "Get started";
pub const ONBOARD_STEPS: u64 = 4;
pub const ONBOARD_FOLDER_TITLE: &str = "Where should commands live?";
pub const ONBOARD_FOLDER_LINE: &str = "One Markdown file per command. Your agent writes here, and you can read or edit any file yourself.";
/// Beside the folder's path while nothing is there, so registering creates it.
pub const ONBOARD_FOLDER_NEW: &str = "\u{b7} new folder";
pub const ONBOARD_FOLDER_CHANGE: &str = "Change";
pub const ONBOARD_EXAMPLE_TITLE: &str = "Add an example command";
pub const ONBOARD_EXAMPLE_LINE: &str =
    "\u{201c}Print a message\u{201d}, so you can try a run at the end.";
/// The person's one choice about low-risk commands (`spec/policy/eligibility.md`, the setting and
/// setup).
pub const ONBOARD_LOW_RISK_TITLE: &str = "Run low-risk commands without asking";
pub const ONBOARD_LOW_RISK_LINE: &str = "The default for everyone, even when a command uses your saved secrets or protected folders. High-risk commands always ask. Whoever writes a command sets its risk, and Overcoil doesn\u{2019}t check it.";
/// Why a person might turn it off, under what it does.
pub const ONBOARD_LOW_RISK_OFF: &str = "Turn it off if other people can edit this folder. They could add a command that uses your secrets, and Overcoil wouldn\u{2019}t ask you.";
pub const ONBOARD_CONNECT_TITLE: &str = "Connect your tools";
pub const ONBOARD_CONNECT_LINE: &str =
    "Each one connects in one press with Touch ID. Overcoil installs what\u{2019}s missing.";
/// The same while the settings file connects a client with no Touch ID
/// (`presence.connect_client`).
pub const ONBOARD_CONNECT_LINE_NO_TOUCH_ID: &str =
    "Each one connects in one press. Overcoil installs what\u{2019}s missing.";
/// Claude Code's card once connected: the Claude app's Code tab and the `claude` program share
/// one configuration.
pub const ONBOARD_CLAUDE_CONNECTED: &str = "Connected \u{b7} Claude app and Terminal";
/// Codex's card once connected: the ChatGPT app and the `codex` program share one configuration.
pub const ONBOARD_CODEX_CONNECTED: &str = "Connected \u{b7} ChatGPT app and Terminal";
pub const ONBOARD_NOT_ON_MAC: &str = "Not on this Mac";
pub const ONBOARD_INSTALL: &str = "Install";
pub const ONBOARD_RAYCAST: &str = "Raycast";
pub const ONBOARD_YOUR_AGENT: &str = "Your agent";
/// The agent menu's button while no default target is set.
pub const ONBOARD_AGENT_CHOOSE: &str = "Choose";
pub const ONBOARD_AGENT_NONE_LINE: &str = "Pick the agent a failed run is handed to.";
pub const ONBOARD_PERMISSIONS_TITLE: &str = "Two macOS permissions";
pub const ONBOARD_PERMISSIONS_LINE: &str =
    "Both are optional. If a run ever needs one, Overcoil shows it in the menu bar.";
pub const ONBOARD_FDA_TITLE: &str = "Full Disk Access";
pub const ONBOARD_FDA_LINE: &str = "Lets commands reach Documents, Desktop, Downloads and iCloud Drive, including low-risk ones that run without asking you.";
/// The same while a low-risk command that uses a protected folder needs approval.
pub const ONBOARD_FDA_LINE_ASKING: &str = "Lets approved commands reach Documents, Desktop, Downloads and iCloud Drive. Commands that need no approval never get it.";
pub const ONBOARD_NOTIFICATIONS_TITLE: &str = "Notifications";
pub const ONBOARD_NOTIFICATIONS_LINE: &str =
    "How Overcoil tells you a run finished or something needs you.";
/// The same once macOS answered the request with an error and asked nobody.
pub const ONBOARD_NOTIFICATIONS_LINE_REFUSED: &str =
    "macOS refused the request. Try again now, or later from the menu bar.";
pub const ONBOARD_ALLOW: &str = "Allow";
pub const ONBOARD_ASKING: &str = "Asking";
pub const ONBOARD_OFF: &str = "Off";
pub const ONBOARD_READY_TITLE: &str = "You\u{2019}re set";
pub const ONBOARD_READY_LINE: &str = "Overcoil now lives in your menu bar. Try the example, then ask your agent for your first real command.";
pub const ONBOARD_EXAMPLE_CARD_LINE: &str = "Runs as soon as you press it. It needs no approval.";
pub const ONBOARD_TRY_IT: &str = "Try it";
pub const ONBOARD_THEN: &str = "Then";
pub const ONBOARD_IDEA_RAYCAST: &str = "Open Raycast to run commands that have a Raycast button.";
pub const ONBOARD_IDEA_STREAM_DECK: &str = "Put a command on a key in the Stream Deck app.";
pub const ONBOARD_FINISH: &str = "Finish";
/// The connect step's line while no folder is registered, so every choice waits for Set up and
/// its one Touch ID.
pub const ONBOARD_CHOOSE_LINE: &str =
    "Choose what to connect. One Touch ID at the end connects them all.";
/// The same while the settings file asks no Touch ID of anything Set up decides.
pub const ONBOARD_CHOOSE_LINE_NO_TOUCH_ID: &str =
    "Choose what to connect. They all connect when you finish.";
/// A chosen tool's card, until Set up connects it.
pub const ONBOARD_CONNECTS_LATER: &str = "Connects when you finish";
/// The name and tooltip of a chosen card's check, which takes the choice back.
pub const ONBOARD_UNCHOOSE: &str = "Don\u{2019}t connect";
pub const ONBOARD_REVIEW_TITLE: &str = "Ready to set up";
pub const ONBOARD_REVIEW_LINE: &str = "One Touch ID sets up everything you chose.";
/// The review's line while the settings file asks no Touch ID of anything Set up decides.
pub const ONBOARD_REVIEW_LINE_NO_TOUCH_ID: &str = "Set up sets up everything you chose.";
/// The review's forward button.
pub const ONBOARD_SET_UP: &str = "Set up";
pub const ONBOARD_REVIEW_FOLDER: &str = "Command folder";
pub const ONBOARD_REVIEW_EXAMPLE: &str = "Example command";
/// The example's title, as the review names it before it is written.
pub const ONBOARD_REVIEW_EXAMPLE_TITLE: &str = "Print a message";
pub const ONBOARD_REVIEW_UPDATES: &str = "Updates";
pub const ONBOARD_REVIEW_CONNECT: &str = "Connect";
pub const ONBOARD_REVIEW_LOW_RISK: &str = "Low-risk commands";
pub const ONBOARD_REVIEW_LOW_RISK_RUN: &str = "Run without asking";
/// The same row while the person chose to be asked.
pub const ONBOARD_REVIEW_LOW_RISK_ASK: &str = "Ask before using secrets or protected folders";
pub const ONBOARD_REVIEW_AGENTS: &str = "Agents can start them";
pub const ONBOARD_REVIEW_YES: &str = "Yes";
pub const ONBOARD_REVIEW_NO: &str = "No";
/// The reason the Touch ID dialog gives for Set up.
pub const SETUP_PRESENCE_REASON: &str = "set up Overcoil with what you chose";

/// Why Set up set nothing up because one chosen tool couldn't be made ready: "Claude Code
/// couldn’t be connected: <why> Nothing was set up. Try again, or go back and leave it out."
pub fn setup_tool_failed(tool: &str, why: &str) -> String {
    format!(
        "{tool} couldn\u{2019}t be connected: {why} Nothing was set up. Try again, or go back and leave it out."
    )
}

/// Why Set up set nothing up when the runtime refused it or the dialog failed: "<why> Nothing
/// was set up."
pub fn setup_not_set_up(why: &str) -> String {
    format!("{why} Nothing was set up.")
}

/// "Step 1 of 4".
pub fn onboard_step(step: u64) -> String {
    format!("Step {step} of {ONBOARD_STEPS}")
}

/// The note under a connected agent's card: "Restart open Claude Code sessions and the Claude
/// app to use it."
pub fn onboard_restart_note(host: super::state::AgentHost) -> String {
    format!(
        "Restart open {} sessions and the {} to use it.",
        agent_host_label(host),
        agent_app_label(host)
    )
}

/// A next step for a connected agent: "Tell Claude Code: “Save what we just did as an Overcoil
/// command.”"
pub fn onboard_idea_agent(host: super::state::AgentHost) -> String {
    format!(
        "Tell {}: \u{201c}Save what we just did as an Overcoil command.\u{201d}",
        agent_host_label(host)
    )
}

/// An agent host's desktop app: "Claude app", or "ChatGPT app" for Codex's, the app that
/// takes the `codex` link scheme (`com.openai.codex`).
pub fn agent_app_label(host: super::state::AgentHost) -> &'static str {
    match host {
        super::state::AgentHost::ClaudeCode => "Claude app",
        super::state::AgentHost::Codex => "ChatGPT app",
    }
}

/// A terminal's name as macOS shows it.
pub fn terminal_label(terminal: super::state::TerminalApp) -> &'static str {
    match terminal {
        super::state::TerminalApp::Terminal => "Terminal",
        super::state::TerminalApp::Iterm => "iTerm",
        super::state::TerminalApp::Ghostty => "Ghostty",
        super::state::TerminalApp::Kitty => "kitty",
        super::state::TerminalApp::Warp => "Warp",
    }
}

/// A target's name: "Claude Code in iTerm", or "Claude app".
pub fn fix_target_label(
    target: super::state::FixTarget,
    terminal: super::state::TerminalApp,
) -> String {
    match target.open_in {
        super::state::OpenIn::Terminal => format!(
            "{} in {}",
            agent_host_label(target.host),
            terminal_label(terminal)
        ),
        super::state::OpenIn::App => agent_app_label(target.host).to_owned(),
    }
}

/// "Your agent"'s line once a target is chosen: where fixes go, and where the target opens.
/// A terminal target names its terminal, "your default terminal" while the settings file names
/// none (`picked` false): "Fixes and anything Overcoil hands an agent go here. It starts in
/// iTerm, your default terminal."; an app target names its app: "… It opens in the Claude app."
pub fn agent_choice_line(
    target: super::state::FixTarget,
    terminal: super::state::TerminalApp,
    picked: bool,
) -> String {
    let lead = "Fixes and anything Overcoil hands an agent go here.";
    match target.open_in {
        super::state::OpenIn::Terminal if picked => {
            format!("{lead} It starts in {}.", terminal_label(terminal))
        }
        super::state::OpenIn::Terminal => format!(
            "{lead} It starts in {}, your default terminal.",
            terminal_label(terminal)
        ),
        super::state::OpenIn::App => {
            format!("{lead} It opens in the {}.", agent_app_label(target.host))
        }
    }
}
// The menu (`spec/design/core-screens.md`, the menu).

pub const ENGINE_MENU_TITLE: &str = "Overcoil";
/// The wordmark's two parts, which the menu's head sets as one word: "Over" in the bold face, then
/// "coil" in the regular one (`spec/design/visual-system.md`, the brand).
pub const ENGINE_MENU_WORDMARK_STRONG: &str = "Over";
pub const ENGINE_MENU_WORDMARK_REST: &str = "coil";
/// The runtime's chip while the helper isn't running.
pub const ENGINE_MENU_STOPPED: &str = "Stopped";
/// The runtime's chip while the helper runs but doesn't answer.
pub const ENGINE_MENU_NOT_RESPONDING: &str = "Not responding";

/// "Needs you · 2".
pub fn engine_menu_needs_you(count: usize) -> String {
    format!("Needs you \u{b7} {count}")
}
/// The menu's row while macOS lets the helper post nothing.
pub const MENU_NOTIFICATIONS_TITLE: &str = "Notifications are off";
/// Its line while nobody has answered the helper's request.
pub const MENU_NOTIFICATIONS_NOT_ASKED: &str = "You won\u{2019}t hear when a run fails";
/// Its line while macOS answered the request with an error and asked nobody.
pub const MENU_NOTIFICATIONS_REFUSED: &str = "macOS refused the request";
/// Its line while the person has them off in System Settings.
pub const MENU_NOTIFICATIONS_OFF: &str = "Turned off in macOS";
/// What a screen reader calls the row's buttons.
pub const MENU_NOTIFICATIONS_ALLOW_LABEL: &str = "Allow notifications";
pub const MENU_NOTIFICATIONS_TRY_AGAIN_LABEL: &str = "Try again to allow notifications";
pub const MENU_NOTIFICATIONS_SETTINGS_LABEL: &str = "Open System Settings for notifications";
pub const ENGINE_MENU_RUNNING_SECTION: &str = "Running";
pub const ENGINE_MENU_RECENT: &str = "Recent";
pub const ENGINE_MENU_COMMANDS: &str = "Commands";
pub const ENGINE_MENU_SECRETS: &str = "Secrets";
pub const ENGINE_MENU_CONNECTIONS: &str = "Connections";
/// A refused run's word in the menu's Recent, after when it was refused: "16:10 · didn't start".
/// Only a refused run says how it ended there, since it shares the red cross
/// with a failed one.
pub const RECENT_DIDNT_START: &str = "didn\u{2019}t start";
pub const ENGINE_MENU_SCHEDULES: &str = "Schedules";
/// The count beside Schedules: "2 active · 1 paused", each part only when above zero, and none
/// while no schedule is on or paused.
pub fn engine_menu_schedules(active: usize, paused: usize) -> Option<String> {
    match (active, paused) {
        (0, 0) => None,
        (active, 0) => Some(format!("{active} active")),
        (0, paused) => Some(format!("{paused} paused")),
        (active, paused) => Some(format!("{active} active{SOURCE_SEPARATOR}{paused} paused")),
    }
}
pub const ENGINE_MENU_APPEARANCE: &str = "Appearance";
pub const ENGINE_MENU_APPEARANCE_SYSTEM: &str = "System";
pub const ENGINE_MENU_APPEARANCE_LIGHT: &str = "Light";
pub const ENGINE_MENU_APPEARANCE_DARK: &str = "Dark";
/// The row that opens the settings file in the person's editor.
pub const ENGINE_MENU_SETTINGS: &str = "Settings";
/// The shortcut beside Settings.
pub const ENGINE_MENU_SETTINGS_KEY: &str = "\u{2318},";
pub const ENGINE_MENU_QUIT: &str = "Quit Overcoil";
/// The shortcut beside Quit Overcoil.
pub const ENGINE_MENU_QUIT_KEY: &str = "\u{2318}Q";
/// A running flow's place among its top-level steps: "Step 2 of 5".
pub fn engine_menu_step_of(at: usize, of: usize) -> String {
    format!("Step {at} of {of}")
}

/// The line under a running run's title in the menu: "Step 2 of 5 · 1m 12s" for a flow, "1m 12s"
/// for any other run, and its first part "Stopping" for a run a stop reached; none before there is
/// anything to say.
pub fn engine_menu_running_line(first: Option<String>, elapsed: Option<u64>) -> Option<String> {
    let parts: Vec<String> = first
        .into_iter()
        .chain(elapsed.map(short_duration))
        .collect();
    (!parts.is_empty()).then(|| parts.join(SOURCE_SEPARATOR))
}

/// What follows the command's title in the line of a run titled by its item:
/// " · Step 1 of 4 · 48s".
pub fn after_command(line: &str) -> String {
    format!("{SOURCE_SEPARATOR}{line}")
}

/// A run's whole name: its command's title, after the label of the item it was made for when it
/// has one, "Invoice emails arrive too late · Resolve one issue".
pub fn run_name(label: Option<&str>, command: &str) -> String {
    match label {
        Some(label) => format!("{label}{SOURCE_SEPARATOR}{command}"),
        None => command.to_owned(),
    }
}

/// A row as a screen reader says it: its name, then its line.
pub fn spoken_row(name: &str, line: Option<&str>) -> String {
    match line {
        Some(line) => format!("{name}, {line}"),
        None => name.to_owned(),
    }
}

/// A short duration, as the menu and a result say it: "14s", "1m 12s", "2h 5m".
pub fn short_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let rest = seconds % 60;
    if hours > 0 {
        if minutes > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h")
        }
    } else if minutes > 0 {
        if rest > 0 {
            format!("{minutes}m {rest}s")
        } else {
            format!("{minutes}m")
        }
    } else {
        format!("{rest}s")
    }
}

// Who started a run (`spec/design/core-screens.md`, who started a run).

/// The person's own run, asked for through the app, an offer they took included.
pub const WHO_LINE_MANUALLY: &str = "manually";
pub const WHO_LINE_RAYCAST: &str = "Raycast";
pub const WHO_LINE_STREAM_DECK: &str = "Stream Deck";
pub const WHO_LINE_SCHEDULED: &str = "scheduled";
/// "handed off by Weekly release".
pub fn who_line_handed_off_by(flow: &str) -> String {
    format!("handed off by {flow}")
}

// The stop question (`spec/design/core-screens.md`, the menu and the Connections window).

pub const STOP_QUESTION_TITLE: &str = "Stop the running flows too?";
/// The question while pausing schedules: "Pausing schedules started 2 flows that are still
/// running."
pub fn stop_question_pausing(flows: usize) -> String {
    if flows == 1 {
        "Pausing schedules started 1 flow that is still running.".to_owned()
    } else {
        format!("Pausing schedules started {flows} flows that are still running.")
    }
}
/// The question while disconnecting a client: "Codex started 1 flow that is still running."
pub fn stop_question_disconnecting(client: &str, flows: usize) -> String {
    if flows == 1 {
        format!("{client} started 1 flow that is still running.")
    } else {
        format!("{client} started {flows} flows that are still running.")
    }
}
/// The question while pausing schedules, when not every run that could be such a flow was read.
pub const STOP_QUESTION_PAUSING_UNREAD: &str =
    "The schedules may have started flows that are still running.";
/// The question while disconnecting a client, when not every run that could be such a flow was
/// read: "Codex may have started flows that are still running."
pub fn stop_question_disconnecting_unread(client: &str) -> String {
    format!("{client} may have started flows that are still running.")
}
pub const STOP_QUESTION_FINISH: &str = "Let them finish";
pub const STOP_QUESTION_STOP: &str = "Stop them";

// Stopping a run (`spec/design/core-screens.md`, stopping a run).

/// A running row's Stop in the menu, its tooltip and what a screen reader says, a result's Stop
/// and the question's decision.
pub const STOP_RUN: &str = "Stop";
/// The question's title: "Stop Deploy staging?".
pub fn stop_run_title(title: &str) -> String {
    format!("Stop {title}?")
}
pub const STOP_RUN_MESSAGE: &str = "Overcoil stops it now. What it already did stays done.";

// The windows (`spec/design/core-screens.md`, the Secrets, Schedules, Commands and Connections
// windows).

/// The Touch ID dialog\u{2019}s reason for a decision a window\u{2019}s button made.
pub const WINDOW_PRESENCE_REASON: &str = "confirm what you chose in Overcoil";

/// A window\u{2019}s note on Touch ID: the actions in `ask`, which ask for it, then those in
/// `dont`, which don\u{2019}t; none while no action asks. "Connecting and allowing ask for Touch
/// ID. Disconnecting and withdrawing don\u{2019}t."
pub fn touch_id_note(ask: &[&str], dont: &[&str]) -> Option<String> {
    if ask.is_empty() {
        return None;
    }
    let verb = if ask.len() == 1 { "asks" } else { "ask" };
    let mut note = format!("{} {verb} for Touch ID.", sentence_start(&joined(ask)));
    if !dont.is_empty() {
        let verb = if dont.len() == 1 {
            "doesn\u{2019}t"
        } else {
            "don\u{2019}t"
        };
        note.push_str(&format!("\n{} {verb}.", sentence_start(&joined(dont))));
    }
    Some(note)
}

/// "a", "a and b", "a, b and c".
pub(crate) fn joined(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [init @ .., last] => format!("{}{TIMING_AND}{last}", init.join(", ")),
    }
}

/// `text` with its first letter capitalized, to start a sentence.
fn sentence_start(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub const SECRETS_WINDOW_TITLE: &str = "Secrets";
pub const SECRETS_WINDOW_SUBTITLE: &str = "Kept in your Keychain. Low-risk commands can use one by its name without asking you. Values are never shown.";
/// The same while another stricter approval setting is in force.
pub const SECRETS_WINDOW_SUBTITLE_CHOSEN: &str = "Kept in your Keychain. Low-risk commands can use one by its name without asking you, except where you chose to be asked. Values are never shown.";
/// The same while every command that uses a secret needs approval.
pub const SECRETS_WINDOW_SUBTITLE_ASKING: &str =
    "Kept in your Keychain. A command you approve can use one by its name. Values are never shown.";
/// "Used by Fetch Slack feedback, Mark Slack messages as read".
pub fn secrets_window_used_by(titles: &[String]) -> String {
    format!("Used by {}", titles.join(", "))
}
pub const SECRETS_WINDOW_UNUSED: &str = "Not used by any command";
/// Before the day a secret was saved: "saved Nov 18".
pub const SECRETS_WINDOW_SAVED: &str = "saved ";
/// A secret row's icon button, which opens the field for a new value.
pub const SECRETS_WINDOW_REPLACE: &str = "Replace value";
pub const SECRETS_WINDOW_DELETE: &str = "Delete";
/// What the Secrets window\u{2019}s note says asks for Touch ID, while the settings file asks it
/// for secrets (`presence.secrets`).
pub const SECRETS_WINDOW_NOTE_ACTIONS: [&str; 3] = ["saving", "replacing", "deleting a secret"];
/// What a screen reader says of the add row\u{2019}s name field.
pub const SECRETS_WINDOW_NAME_LABEL: &str = "Secret name";
/// The add row\u{2019}s name field\u{2019}s placeholder, in the monospaced face.
pub const SECRETS_WINDOW_NAME_PLACEHOLDER: &str = "secret_name";
/// The add row\u{2019}s hint while its name is empty or new.
pub const SECRETS_WINDOW_NAME_HINT: &str =
    "A name of lowercase letters, digits and underscores, as a command file names it.";
/// The hint while the name is one a secret is saved under already, which Save replaces.
pub const SECRETS_WINDOW_NAME_SAVED: &str =
    "A secret is saved under this name already. Save replaces its value.";
/// The hint while the name doesn\u{2019}t start with a lowercase letter.
pub const SECRETS_WINDOW_NAME_FIRST: &str = "A name starts with a lowercase letter.";
/// The hint while the name holds a character a command file can\u{2019}t name.
pub const SECRETS_WINDOW_NAME_CHARACTERS: &str =
    "A name holds only lowercase letters, digits and underscores.";
/// The hint while the name is longer than a command file can name.
pub fn secrets_window_name_too_long(most: usize) -> String {
    format!("A name is at most {most} characters long.")
}
/// The question Delete asks once: "Delete slack_token?".
pub fn secrets_window_delete_title(name: &str) -> String {
    format!("Delete {name}?")
}
pub const SECRETS_WINDOW_DELETE_MESSAGE: &str =
    "The commands that use it stop until you save it again.";
pub const SECRETS_WINDOW_EMPTY: &str = "No secrets saved yet.";

pub const SCHEDULES_WINDOW_TITLE: &str = "Schedules";
pub const SCHEDULES_WINDOW_SUBTITLE: &str =
    "Every schedule in your commands. Pausing one stops it until you resume it.";
/// The actions the Schedules window\u{2019}s notice names, in this order: those the settings file
/// asks Touch ID for, then those it doesn\u{2019}t. Saving a changed timing asks while approving a
/// version does, and resuming never asks.
pub const SCHEDULES_WINDOW_NOTE_SAVE: &str = "saving a changed timing";
pub const SCHEDULES_WINDOW_NOTE_PAUSE: &str = "pausing";
pub const SCHEDULES_WINDOW_NOTE_RESUME: &str = "resuming";
/// What the window says while no command's file holds a schedule.
pub const SCHEDULES_WINDOW_EMPTY: &str = "None of your commands has a schedule.";
/// Before an enabled schedule's next due instant: "next tomorrow at 9:00".
pub const SCHEDULES_WINDOW_NEXT: &str = "next ";
/// A paused schedule's state, in the attention ink.
pub const SCHEDULES_WINDOW_PAUSED: &str = "Paused";
/// A schedule under review's state, in the attention ink: it runs nothing until its command's
/// version is approved.
pub const SCHEDULES_WINDOW_WAITING: &str = "Waiting for your approval";
pub const SCHEDULES_WINDOW_PAUSE: &str = "Pause";
pub const SCHEDULES_WINDOW_RESUME: &str = "Resume";
/// The footer's button that pauses every schedule that is on.
pub const SCHEDULES_WINDOW_PAUSE_ALL: &str = "Pause all";
/// The footer's button while no schedule is on and some are paused.
pub const SCHEDULES_WINDOW_RESUME_ALL: &str = "Resume all";
/// A row's button that opens the panel under it.
pub const SCHEDULES_WINDOW_EDIT: &str = "Edit timing";

// The Schedules window's edit panel (`spec/design/core-screens.md`, the Schedules window).

/// Before the repeat kind's select.
pub const SCHEDULE_EDIT_REPEAT: &str = "Repeat";
pub const SCHEDULE_EDIT_WEEKLY: &str = "Weekly";
pub const SCHEDULE_EDIT_DAILY: &str = "Daily";
pub const SCHEDULE_EDIT_INTERVAL: &str = "Interval";
pub const SCHEDULE_EDIT_ONCE: &str = "Once";
/// The day chips' letters, Monday first.
pub const SCHEDULE_EDIT_DAY_LETTERS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
/// Before the time fields.
pub const SCHEDULE_EDIT_AT: &str = "at";
/// What a screen reader calls a time field.
pub const SCHEDULE_EDIT_TIME: &str = "Time";
/// Before an interval's number.
pub const SCHEDULE_EDIT_EVERY: &str = "every";
/// What a screen reader calls an interval's number field.
pub const SCHEDULE_EDIT_EVERY_FIELD: &str = "How many";
pub const SCHEDULE_EDIT_MINUTES: &str = "minutes";
pub const SCHEDULE_EDIT_HOURS: &str = "hours";
/// A once timing's date field: its placeholder, and what a screen reader calls it.
pub const SCHEDULE_EDIT_DATE: &str = "YYYY-MM-DD";
pub const SCHEDULE_EDIT_HINT: &str = "Saving writes it into the command file and approves it.";
/// After a refusal whose way forward is approving the version in the decision window.
pub const SCHEDULE_EDIT_REVIEW: &str = "Review";
/// `file_changed`: the file isn't the version the approval in force covers.
pub const SCHEDULE_EDIT_FILE_CHANGED: &str = "This command changed since you approved it.\nApprove its new version in Needs you, then change the timing.";
/// `approval_differs`: the approval in force isn't what the file's run setting records.
pub const SCHEDULE_EDIT_APPROVAL_DIFFERS: &str = "This command\u{2019}s approval isn\u{2019}t the one its run setting asks for, so only approving a new version can change it.\nAsk your agent to change the timing, then approve it in Needs you.";
/// `examples_failing`: the saved examples failed on the version the edit writes.
pub const SCHEDULE_EDIT_EXAMPLES_FAILING: &str = "This command\u{2019}s saved examples fail, so the new timing wasn\u{2019}t saved.\nApprove a version in Needs you to decide it.";
/// `revision_conflict`: the file changed after the window read it.
pub const SCHEDULE_EDIT_REVISION_CONFLICT: &str =
    "The command file changed while you edited it.\nCheck the timing and save again.";
/// `generation_not_current`: the command has no approval in force.
pub const SCHEDULE_EDIT_NOT_APPROVED: &str =
    "This command has no approval in force.\nApprove it in Needs you first.";
/// `policy_not_allow_scoped`: a command that asks for Touch ID at each run.
pub const SCHEDULE_EDIT_TOUCH_ID_RUNS: &str =
    "This command asks for Touch ID each time it runs, so it can\u{2019}t run on a schedule.";
/// `scope_does_not_cover`: the approval doesn't cover a schedule's saved inputs.
pub const SCHEDULE_EDIT_SCOPE: &str =
    "Its approval doesn\u{2019}t cover the saved inputs of every schedule in its file.";
/// `state_mismatch` and `revision_stale`: the schedule changed after the window read it.
pub const SCHEDULE_EDIT_SCHEDULE_CHANGED: &str =
    "The schedule changed while you edited it.\nCheck the timing and save again.";
/// `flow_waits_for_person` and `flow_not_unattended`: a flow that can't run on its own.
pub const SCHEDULE_EDIT_FLOW_ATTENDED: &str =
    "This flow needs you while it runs, so it can\u{2019}t run on a schedule.";
/// `reacknowledgment_refused`: a flow that uses the command can't move to the new version;
/// the runtime's sentence follows.
pub const SCHEDULE_EDIT_FLOW_NOT_CARRIED: &str =
    "A flow that uses this command can\u{2019}t move to the new version: ";

pub const COMMANDS_WINDOW_TITLE: &str = "Commands";
pub const COMMANDS_WINDOW_SUBTITLE: &str =
    "Every command in your folders, folder by folder. Disabling or archiving one stops it at once.";
pub const COMMANDS_WINDOW_COLUMN: &str = "Command";
pub const COMMANDS_WINDOW_RAYCAST: &str = "Raycast";
pub const COMMANDS_WINDOW_DECK: &str = "Deck";
/// "Archived · 1".
pub fn commands_window_archived(count: usize) -> String {
    format!("Archived \u{b7} {count}")
}
/// The actions the note above the Commands window\u{2019}s list names, each while the settings
/// file asks Touch ID for it, in this order.
pub const COMMANDS_WINDOW_NOTE_BUTTON_ON: &str =
    "turning on Raycast or Deck for an approved command";
pub const COMMANDS_WINDOW_NOTE_ENABLE: &str = "enabling";
pub const COMMANDS_WINDOW_NOTE_RESTORE: &str = "restoring";
pub const COMMANDS_WINDOW_NOTE_DISABLE: &str = "disabling";
pub const COMMANDS_WINDOW_NOTE_ARCHIVE: &str = "archiving";
pub const COMMANDS_WINDOW_NOTE_ADD_FOLDER: &str = "adding a folder";
pub const COMMANDS_WINDOW_NOTE_REMOVE_FOLDER: &str = "removing a folder";
pub const COMMANDS_WINDOW_ADD_FOLDER: &str = "Add folder";
/// A Commands or Schedules row's button for a version waiting for approval, which opens its page
/// in the decision window.
pub const REVIEW: &str = "Review";
/// A command row's Run button: its tooltip and the name a screen reader says.
pub const COMMANDS_WINDOW_RUN: &str = "Run now";
/// The button that lets a command run several times at once, while it is off and while it is on.
pub const COMMANDS_WINDOW_ALLOW_SEVERAL: &str = "Allow several runs at once";
pub const COMMANDS_WINDOW_ONE_AT_A_TIME: &str = "Run one at a time";
/// The end of the line about the runs under way of a command the person allows several: "2 running ·
/// several at once".
pub fn commands_window_several(line: &str) -> String {
    format!("{line}{SOURCE_SEPARATOR}several at once")
}
/// How many runs of such a command run: "2 running".
pub fn commands_window_running(count: usize) -> String {
    format!("{count} running")
}
/// A command row's line while a run of it is under way: "Running · 12s", "Running · step 1 of 4 ·
/// 48s" for a flow, and `word` "Stopping" once a stop reached it.
pub fn commands_window_under_way(
    word: &str,
    step: Option<(usize, usize)>,
    elapsed: Option<u64>,
) -> String {
    let mut line = word.to_owned();
    if let Some((at, of)) = step {
        line.push_str(&format!("{SOURCE_SEPARATOR}step {at} of {of}"));
    }
    if let Some(seconds) = elapsed {
        line.push_str(SOURCE_SEPARATOR);
        line.push_str(&short_duration(seconds));
    }
    line
}
/// Run's tooltip while an input has no default, which a run from the window can not give, and
/// Raycast can: a Stream Deck key gives no input either, so it isn't named.
pub const COMMANDS_WINDOW_NEEDS_INPUTS: &str = "Needs inputs: run it from your agent or Raycast";
/// Run's tooltip while an input has no default and Raycast can't take the command either.
pub const COMMANDS_WINDOW_NEEDS_INPUTS_AGENT: &str = "Needs inputs: run it from your agent";
pub const COMMANDS_WINDOW_DISABLE: &str = "Disable";
pub const COMMANDS_WINDOW_ENABLE: &str = "Enable \u{b7} asks for Touch ID";
/// Enable\u{2019}s name while the settings file enables a command with no Touch ID
/// (`presence.enable_or_restore`).
pub const COMMANDS_WINDOW_ENABLE_NO_TOUCH_ID: &str = "Enable";
pub const COMMANDS_WINDOW_ARCHIVE: &str = "Archive";
pub const COMMANDS_WINDOW_RESTORE: &str = "Restore";
pub const COMMANDS_WINDOW_TURNED_OFF: &str = "Turned off";
/// "Waiting for your approval · version 4".
pub fn commands_window_waiting(version: u64) -> String {
    format!("Waiting for your approval \u{b7} version {version}")
}
pub const COMMANDS_WINDOW_WITHOUT_APPROVAL: &str = "Runs without approval";
pub const COMMANDS_WINDOW_AUTOMATIC: &str = "Runs automatically";
/// "Runs automatically · weekdays at 9:00".
pub fn commands_window_automatic_at(timing: &str) -> String {
    format!("Runs automatically \u{b7} {timing}")
}
pub const COMMANDS_WINDOW_TOUCH_ID: &str = "Touch ID on every run";
/// Before the day a command was archived: "Archived Nov 2".
pub const COMMANDS_WINDOW_ARCHIVED_ON: &str = "Archived ";
/// After the day an archived command was archived: " · from Commands".
pub fn commands_window_archived_from(folder: &str) -> String {
    format!(" \u{b7} from {folder}")
}
/// A folder header\u{2019}s count: "· 3 commands", "· 1 command" or "· No commands".
pub fn commands_window_folder_count(count: usize) -> String {
    match count {
        0 => "\u{b7} No commands".to_owned(),
        1 => "\u{b7} 1 command".to_owned(),
        _ => format!("\u{b7} {count} commands"),
    }
}
/// A folder header\u{2019}s button, which opens the folder in Finder.
pub const COMMANDS_WINDOW_SHOW_IN_FINDER: &str = "Show in Finder";
/// A folder header\u{2019}s button, which opens the question.
pub const COMMANDS_WINDOW_REMOVE_FOLDER: &str = "Remove";
/// The question\u{2019}s button, which removes the folder, with Touch ID only when the settings
/// file asks it.
pub const COMMANDS_WINDOW_REMOVE: &str = "Remove";
/// The question Remove asks: "Remove the folder Work?".
pub fn commands_window_remove_title(name: &str) -> String {
    format!("Remove the folder {name}?")
}
/// What removing a folder does, with its path and how many of its commands stop.
pub fn commands_window_remove_message(path: &str, count: usize) -> String {
    let commands = match count {
        0 => String::new(),
        1 => ", and its 1 command stops and leaves this list".to_owned(),
        _ => format!(", and its {count} commands stop and leave this list"),
    };
    format!(
        "Overcoil stops reading {path}{commands}. The folder and its files stay where they are."
    )
}

pub const CONNECTIONS_WINDOW_TITLE: &str = "Connections";
pub const CONNECTIONS_WINDOW_SUBTITLE: &str =
    "The tools that can reach Overcoil, and what each can do.";
pub const CONNECTIONS_WINDOW_CONNECTED: &str = "Connected";
pub const CONNECTIONS_WINDOW_RAYCAST_LINE: &str = "Runs commands with a Raycast button";
pub const CONNECTIONS_WINDOW_STREAM_DECK_LINE: &str = "Runs commands with a Stream Deck button";
/// Raycast's line while it isn't connected, beside its Connect.
pub const CONNECTIONS_WINDOW_RAYCAST_OFFER: &str = "Puts commands with a Raycast button in Raycast";
/// Stream Deck's line while it isn't connected, beside its Connect.
pub const CONNECTIONS_WINDOW_STREAM_DECK_OFFER: &str =
    "Puts commands with a Stream Deck button on its keys";

// Raycast's folder, on setup's card and the Connections window's row while Raycast is connected
// (`spec/design/core-screens.md`, step 2 of 4 and the Connections window). Raycast reads only the
// folders added in its own settings, so the person adds this one there once.

/// Where in Raycast the folder is added, then what to choose, one sentence per line.
pub const RAYCAST_FOLDER_STEP: &str = "One step in Raycast: Settings, Extensions, the + button, Add Script Directory.\nThen choose this folder.";
/// How to reach a folder inside Library from Raycast's folder panel.
pub const RAYCAST_FOLDER_HINT: &str =
    "In the folder panel, press \u{21e7}\u{2318}G and paste the path.";
/// The copy control's name and tooltip.
pub const RAYCAST_FOLDER_COPY: &str = "Copy path";

// Stream Deck's plugin, on setup's card and the Connections window's row
// (`spec/design/core-screens.md`, step 2 of 4 and the Connections window).
pub const STREAM_DECK_CARD_NOT_INSTALLED: &str = "Connected \u{b7} no plugin";
pub const STREAM_DECK_CARD_OUT_OF_DATE: &str = "Connected \u{b7} old plugin";
pub const STREAM_DECK_PLUGIN_NOT_INSTALLED: &str =
    "The plugin isn\u{2019}t installed in Stream Deck";
pub const STREAM_DECK_PLUGIN_OUT_OF_DATE: &str = "The plugin in Stream Deck is out of date";
pub const STREAM_DECK_INSTALL_PLUGIN: &str = "Install plugin";
pub const STREAM_DECK_UPDATE_PLUGIN: &str = "Update plugin";
/// Under Stream Deck's card while the plugin's own request holds the name.
pub const STREAM_DECK_ALREADY_ASKED: &str = "Stream Deck already asked to connect. Approve that request by its code, or decline it to connect here in one press.";
pub const CONNECTIONS_WINDOW_AGENT_LINE: &str = "Runs commands and reads its own runs";
pub const CONNECTIONS_WINDOW_SEES_SCHEDULED: &str = "Sees scheduled runs";
pub const CONNECTIONS_WINDOW_WITHDRAW: &str = "Withdraw";
pub const CONNECTIONS_WINDOW_DISCONNECT: &str = "Disconnect";
/// The actions the Connections window\u{2019}s note names, in this order: those the settings
/// file asks Touch ID for, then those it doesn\u{2019}t. Allowing always asks.
pub const CONNECTIONS_WINDOW_NOTE_CONNECT: &str = "connecting";
pub const CONNECTIONS_WINDOW_NOTE_ALLOW: &str = "allowing";
pub const CONNECTIONS_WINDOW_NOTE_DISCONNECT: &str = "disconnecting";
pub const CONNECTIONS_WINDOW_NOTE_WITHDRAW: &str = "withdrawing";
/// A command-line client's line while it holds access to every run, with Withdraw.
pub const CONNECTIONS_WINDOW_SEES_EVERY_RUN: &str = "Sees every run";
/// An agent host's line while it may run commands without approval, with Withdraw.
pub const CONNECTIONS_WINDOW_RUNS_WITHOUT_APPROVAL: &str = "Runs commands without approval";
/// An agent host's line while it may not, with Allow.
pub const CONNECTIONS_WINDOW_RUNS_ONLY_APPROVED: &str = "Runs only commands you approved";

// Run result (`spec/design/core-screens.md`, run result).

pub const RESULT_WINDOW_TITLE: &str = "Result";
/// After when a run that succeeded started: "took 14s".
pub fn result_took(seconds: u64) -> String {
    format!("took {}", short_duration(seconds))
}
/// After when a run that didn\u{2019}t succeed started: "stopped after 31s".
pub fn result_stopped_after(seconds: u64) -> String {
    format!("stopped after {}", short_duration(seconds))
}
/// The checks panel's heading.
pub const RESULT_CHECKS: &str = "Checks";
/// The checks panel's caption: "2 of 2 passed".
pub fn result_checks_passed(passed: usize, of: usize) -> String {
    format!("{passed} of {of} passed")
}
pub const RESULT_LAST_LINES: &str = "Last lines of output";
pub const RESULT_OUTPUT: &str = "Output";
/// "18 lines", the size of the whole log.
pub fn result_lines(count: u64) -> String {
    if count == 1 {
        "1 line".to_owned()
    } else {
        format!("{count} lines")
    }
}
/// The panel of a flow's steps, and how each settled (`spec/design/core-screens.md`, run result).
pub const RESULT_STEPS: &str = "Steps";
pub const RESULT_STEP_FINISHED: &str = "Finished";
pub const RESULT_STEP_OFFERED: &str = "Offered to you";
pub const RESULT_STEP_HANDED_OFF: &str = "Started as a run of its own";
pub const RESULT_STEP_DIDNT_RUN: &str = "Didn\u{2019}t run";
/// How a step of a flow under way stands, beside the run outcomes' words.
pub const RESULT_STEP_NOT_STARTED: &str = "Not started";
pub const RESULT_STEP_TRYING_AGAIN: &str = "Trying again";
/// How a poll stands between two checks: "Checks every minute", "Checks every 30 seconds".
pub fn checks_every(seconds: u64) -> String {
    match seconds {
        3600 => "Checks every hour".to_owned(),
        60 => "Checks every minute".to_owned(),
        _ if seconds.is_multiple_of(60) => format!("Checks every {} minutes", seconds / 60),
        _ => format!("Checks every {seconds} seconds"),
    }
}
/// How long ago a running step wrote its latest line: "3 min ago", "2 hours ago".
pub fn minutes_ago(minutes: u64) -> String {
    match minutes / 60 {
        0 => format!("{minutes} min ago"),
        1 => "1 hour ago".to_owned(),
        hours => format!("{hours} hours ago"),
    }
}
/// "1 of 4 done", the steps panel's caption while the flow is under way.
pub fn result_steps_done(settled: usize, of: usize) -> String {
    format!("{settled} of {of} done")
}
/// "3 of 8", how far a step that runs once for each item is.
pub fn result_items_done(done: usize, of: usize) -> String {
    format!("{done} of {of}")
}
/// Why a step was skipped, by its reason (`spec/protocol/operations.md`, step reasons).
pub fn result_step_skipped(reason: Option<&str>) -> &'static str {
    match reason {
        Some("condition") => "Skipped, nothing to do",
        Some("input_unavailable") => "Skipped, nothing to work on",
        Some("stopped_by_failure") => "Skipped after a failure",
        Some("flow_stopped") => RESULT_STEP_DIDNT_RUN,
        Some("flow_deadline") => "Skipped, the flow ran out of time",
        Some("flow_interrupted") => "Skipped, the flow was interrupted",
        Some("wait_expired") => "Skipped, the wait for you ended",
        Some("person_skipped") => "Skipped by you",
        Some("unattended") => "Skipped, the flow ran unattended",
        Some("deduplicated") => "Skipped, already handed off",
        Some("service_not_ready") => "Skipped, its service wasn\u{2019}t ready",
        _ => STEP_SKIPPED,
    }
}
pub const RESULT_PRINTED_NOTHING: &str = "It printed nothing.";
/// The back row to a screen reader: "Back to Daily morning cleanup".
pub fn result_back(flow: &str) -> String {
    format!("Back to {flow}")
}
/// The row under a long text or output while it is folded, with the text's own lines.
pub fn result_show_all(lines: usize) -> String {
    match lines {
        1 => "Show the whole line".to_owned(),
        _ => format!("Show all {lines} lines"),
    }
}
pub const RESULT_SHOW_LESS: &str = "Show less";
pub const RESULT_FOLD_COLLAPSED: &str = "Collapsed";
pub const RESULT_FOLD_EXPANDED: &str = "Expanded";

// Copy details (`spec/design/core-screens.md`, what Copy details carries).

/// "Run run_01...".
pub fn details_run(run_id: &str) -> String {
    format!("Run {run_id}")
}
/// A check in Copy details, which has no mark: "Passed: tests".
pub fn details_check(name: &str, ok: bool) -> String {
    format!("{}: {name}", if ok { "Passed" } else { "Failed" })
}
pub const DETAILS_FILES: &str = "Files";
pub const DETAILS_LINKS: &str = "Links";
/// Output that is the text of a file above it.
pub fn details_output_repeats(file: &str) -> String {
    format!("The same as {file} above.")
}
/// In place of the lines a bound left out, before the last lines or after the first.
pub fn details_lines_left_out(lines: usize, earlier: bool) -> String {
    let earlier = if earlier { "earlier " } else { "" };
    let noun = if lines == 1 { "line" } else { "lines" };
    format!("[{lines} {earlier}{noun} left out]")
}
/// The failed items a step has past the ones listed.
pub fn details_more_failed(more: usize) -> String {
    format!("[{more} more failed]")
}
/// The text of the zone when the Mac's isn't known.
pub const DETAILS_UTC: &str = "UTC";
/// Why a run didn't start when its record holds no refusal to quote.
pub const RESULT_DIDNT_START: &str = "Overcoil refused this run before it started.";
pub const RESULT_OPEN: &str = "Open";
pub const STEP_TIMEOUT: &str = "the run timed out.";
pub const STEP_CANCELLED: &str = "the run was cancelled.";
pub const STEP_INTERRUPTED: &str = "the run was interrupted and its outcome is unknown.";
pub const STEP_OUTPUTS_MISSING: &str = "the required outputs were unavailable.";
pub const STEP_TASK_FAILED: &str = "the task failed.";

/// Shared by the result window and Copy details: "“Clear old caches” failed: ...". `number` is
/// its row's, when another row has its title. A missing reason leaves just the step, its outcome
/// and the item number when it ran as part of a fan-out.
pub fn result_step_failed(
    title: &str,
    number: Option<usize>,
    item: Option<&str>,
    started: bool,
    reason: Option<&str>,
) -> String {
    let how = if started {
        "failed"
    } else {
        "didn\u{2019}t start"
    };
    let on = item.map(|item| format!(" on {item}")).unwrap_or_default();
    let number = number.map(|number| format!(" (step {number})"));
    let step = format!("{}{}", quoted(title), number.unwrap_or_default());
    match reason.map(str::trim).filter(|reason| !reason.is_empty()) {
        Some(reason) => format!("{step} {how}{on}: {reason}"),
        None => format!("{step} {how}{on}."),
    }
}
/// Why a step was refused before it requested a run, by its reason
/// (`spec/protocol/operations.md`, step reasons); none for any other reason.
pub fn step_refused_reason(reason: &str) -> Option<&'static str> {
    match reason {
        "invalid_binding" => Some("the command rejected an input value."),
        "too_many_items" => Some("the list exceeded the step\u{2019}s item limit."),
        _ => None,
    }
}
pub const RESULT_COPY_DETAILS: &str = "Copy details";
/// What a copy control says for a moment after its press: a text button's and a menu row's
/// label, and an icon button's tooltip.
pub const COPIED: &str = "Copied";
/// Fix with\u{2019}s box: what the person\u{2019}s agent gets.
pub const FIX_WITH_BOX: &str = "Your agent gets this run\u{2019}s output and the command. If its fix needs approval, it comes back to you for one Touch ID.";
/// The same while the settings file approves a version with no Touch ID
/// (`presence.approve_version`).
pub const FIX_WITH_BOX_APPROVAL: &str = "Your agent gets this run\u{2019}s output and the command. If its fix needs approval, it comes back to you.";
pub const FIX_WITH_NOTE: &str = "Add a note (optional)";
/// The split button\u{2019}s main part for the default target: "Fix with Claude Code".
pub fn fix_with_agent(agent: &str) -> String {
    format!("Fix with {agent}")
}
/// The split button\u{2019}s main part while nothing is the default: it opens the menu.
pub const FIX_WITH_ASK: &str = "Fix with";
/// The main part\u{2019}s help for a terminal target: "Opens a new iTerm window with Claude Code
/// already working on it".
pub fn fix_with_terminal_help(terminal: &str, agent: &str) -> String {
    format!("Opens a new {terminal} window with {agent} already working on it")
}
/// The main part\u{2019}s help for a desktop target: "Opens the Claude app with the fix ready to
/// send".
pub fn fix_with_app_help(app: &str) -> String {
    format!("Opens the {app} with the fix ready to send")
}
pub const FIX_WITH_TERMINALS: &str = "Starts working right away";
pub const FIX_WITH_APPS: &str = "Opens with the fix ready to send";
pub const FIX_WITH_DEFAULT: &str = "Default";
pub const FIX_WITH_COPY_PROMPT: &str = "Copy fix prompt";
/// The fix prompt Fix with hands the person\u{2019}s agent (`spec/policy/fix-handoff.md`, what is
/// handed over): fixed words with the repair package file\u{2019}s path, the command\u{2019}s title
/// and its file\u{2019}s path, and, when the run has a problem in the problem log, its ID and the
/// command line that reads it, and nothing of the run itself.
pub fn fix_prompt(package: &str, title: &str, file: &str, problem: Option<&str>) -> String {
    let problem = problem.map_or_else(String::new, |problem| {
        format!(" Overcoil logged the failure as problem {problem}: read it with `overcoil problems show {problem}`.")
    });
    format!(
        "The Overcoil command \u{201c}{title}\u{201d} failed.{problem} Read its repair package at {package} and propose a fix to the command file {file}."
    )
}
pub const FIX_WITH_ASK_EACH_TIME: &str = "Ask me each time";
/// After a terminal target's press: "Asked Claude Code in iTerm".
pub fn fix_with_asked(target: &str) -> String {
    format!("Asked {target}")
}
/// After a desktop target's press: "Opened in Claude. Review the request and press Send there."
pub fn fix_with_opened(app: &str) -> String {
    format!("Opened in {app}. Review the request and press Send there.")
}
/// The desktop apps as the after-the-press words name them.
pub const FIX_WITH_CLAUDE: &str = "Claude";
pub const FIX_WITH_CODEX: &str = "Codex";
/// After a press that put something on the pasteboard: "Copied. Paste it in Warp."
pub fn fix_with_paste_in(app: &str) -> String {
    format!("Copied. Paste it in {app}.")
}
/// After "Copy fix prompt".
pub const FIX_WITH_COPIED: &str = "Copied. Paste it in your agent.";
/// Why a press fell back to copying the prompt, before the words that say it was copied.
pub fn fix_with_not_found(target: &str) -> String {
    format!("{target} isn\u{2019}t on this Mac any more.")
}
pub const FIX_WITH_CONTROL_CHARACTER: &str =
    "A path holds a character a terminal or a link can\u{2019}t take.";
pub fn fix_with_link_too_long(app: &str) -> String {
    format!("The command\u{2019}s folder path is too long for {app}\u{2019}s link.")
}
pub fn fix_with_not_opened(app: &str) -> String {
    format!("{app} didn\u{2019}t open.")
}
/// Fix with when the command's file can't be found where its folder is.
pub const FIX_WITH_NO_FILE: &str = "Overcoil can\u{2019}t find this command\u{2019}s file, so there\u{2019}s no folder to open the agent in.";

// A refused approval (`spec/design/core-screens.md`, a refused approval): the box's title, the
// words for each refusal, each saying what happened, why and what to do, and its next step.

/// The box's title for a refused approval.
pub const REFUSED_APPROVAL_TITLE: &str = "It can\u{2019}t be approved yet";
/// The command, when the page can't name it.
pub const THIS_COMMAND: &str = "This command";
/// The next step that reads the page again.
pub const REFUSED_READ_AGAIN: &str = "Read it again";
/// The next step that opens the page of the command a step runs.
pub const REFUSED_REVIEW: &str = "Review";
/// The next step that opens the Commands window.
pub const REFUSED_SHOW_IN_COMMANDS: &str = "Show in Commands";

/// `generation_not_current`.
pub const REFUSED_NOT_CURRENT: &str = "The approval its schedule would count on isn\u{2019}t the one in force any more, so the schedule can\u{2019}t be turned on. Read the page again and approve the version that\u{2019}s there now.";
/// `service_only`.
pub fn refused_service(command: &str) -> String {
    format!(
        "{command} is a service, which runs only inside a flow, so its file can\u{2019}t hold a schedule. Remove the schedule from the file."
    )
}
/// `policy_not_allow_scoped`.
pub const REFUSED_ASKS_EVERY_RUN: &str = "It asks for Touch ID on every run, so it can\u{2019}t run on a schedule. Remove the schedule from the file, or set the command to run automatically.";
/// `scope_does_not_cover`, naming the entry by its place in the file when the refusal does.
pub fn refused_inputs(command: &str, entry: Option<u64>) -> String {
    let schedule = entry.map_or_else(
        || "Its schedule".to_owned(),
        |entry| format!("Schedule {entry} of the file"),
    );
    format!(
        "{schedule} saves inputs that {command} doesn\u{2019}t allow, so it can\u{2019}t run with nobody there. Change the schedule\u{2019}s inputs in the file."
    )
}
/// `revision_stale`.
pub const REFUSED_SCHEDULE_STALE: &str = "The schedule changed while this page was open, so this approval was for an older version of it. Read the page again, then approve what\u{2019}s there now.";
/// `state_mismatch`.
pub const REFUSED_SCHEDULE_MOVED: &str = "Something else changed the schedule while this page was open, so this approval no longer fits it. Read the page again, then approve what\u{2019}s there now.";
/// `allow_scoped_in_force`.
pub const REFUSED_ALREADY_ALLOWED: &str = "Its schedule\u{2019}s inputs are already allowed, so there\u{2019}s nothing for this approval to allow. Read the page again to see where it stands.";
/// `risk_forbids_allow_scoped`.
pub fn refused_risk(command: &str) -> String {
    format!(
        "{command} is marked to ask before it runs, so it asks for Touch ID on every run and can\u{2019}t run on a schedule. Remove the schedule from the file."
    )
}
/// `flow_waits_for_person`, naming the waiting step when the refusal does.
pub fn refused_waits(step: Option<&str>) -> String {
    let step = step.map_or_else(
        || "one of its steps".to_owned(),
        |step| format!("the step {step}"),
    );
    format!(
        "Its schedule runs it with nobody there, but {step} waits for you to answer, so it can only be started by hand. Remove the schedule or the waiting step from the file."
    )
}
/// `flow_not_unattended` for `step_grant`.
pub fn refused_step_grant(step: &str) -> String {
    format!(
        "Its schedule runs it with nobody there, but the step {step} isn\u{2019}t approved to run on its own. Set {step} to run automatically and approve it, then approve this flow."
    )
}
/// `flow_not_unattended` for `sensitive_parameter`.
pub fn refused_sensitive(step: &str) -> String {
    format!(
        "Its schedule runs it with nobody there, but the step {step} takes a sensitive input, which only a person can give. Remove the schedule from the file, or stop passing {step} a sensitive input."
    )
}
/// `flow_not_unattended` for `sub_flow`.
pub fn refused_sub_flow(step: &str) -> String {
    format!(
        "Its schedule runs it with nobody there, but the step {step} is a flow that can\u{2019}t run with nobody there itself. Let {step} run on its own and approve it, then approve this flow."
    )
}
/// `flow_not_unattended` for `child_changed`.
pub fn refused_step_changed(step: &str) -> String {
    format!(
        "Its schedule runs it with nobody there, but the step {step} changed and isn\u{2019}t approved yet. Approve {step} first, then this flow."
    )
}
/// `flow_not_unattended` when the refusal names no step.
pub const REFUSED_NOT_UNATTENDED: &str = "Its schedule runs it with nobody there, but not every step can run that way yet. Open the Commands window to see which step needs approval.";
/// `file_changed`, and `revision_conflict` for the command itself.
pub fn refused_file_changed(command: &str) -> String {
    format!(
        "The file of {command} changed after this page was read, so this approval was for an older version. Read the page again to see what changed."
    )
}
/// `approval_differs`.
pub fn refused_approval_differs(command: &str) -> String {
    format!(
        "The approval in force for {command} isn\u{2019}t the one its file\u{2019}s run setting records, so this change needs the version\u{2019}s own review. Read the page again and review it."
    )
}
/// A `schedule_refused` reason this version of the app doesn't know.
pub const REFUSED_SCHEDULE_OTHER: &str =
    "Its schedule can\u{2019}t be turned on as the file has it. Change the schedule in the file.";
/// `examples_failing` for the command itself.
pub fn refused_examples(command: &str) -> String {
    format!(
        "{command} failed its saved examples on this version, so it can\u{2019}t be approved as it is. Read the page again to see the result, then approve it anyway or fix the command."
    )
}
/// `examples_failing` at a child approved with the flow.
pub fn refused_child_examples(step: &str) -> String {
    format!(
        "The step {step} failed its saved examples, and a flow\u{2019}s approval never overrides a step\u{2019}s examples. Fix {step} so they pass, then approve this flow."
    )
}
/// `revision_conflict` at one of a flow's children.
pub fn refused_child_changed_file(step: &str) -> String {
    format!(
        "The file of the step {step} changed while this page was open, so this approval was for an older version of it. Read the page again to see what changed."
    )
}
/// `command_invalid`.
pub fn refused_invalid(command: &str) -> String {
    format!(
        "The file of {command} has an error, so it can\u{2019}t be approved. Fix the file, then approve it."
    )
}
/// `not_approved` at one of a flow's children.
pub fn refused_child_not_approved(step: &str) -> String {
    format!(
        "The step {step} isn\u{2019}t approved yet, so this flow can\u{2019}t be approved until it is. Approve {step} first, then this flow."
    )
}
/// `not_approved` for the command itself.
pub fn refused_not_approved(command: &str) -> String {
    format!(
        "Something {command} relies on isn\u{2019}t approved any more, so it can\u{2019}t be approved as it is. Read the page again to see where it stands."
    )
}
/// `step_grant_exceeds_child`.
pub fn refused_grant_exceeds(step: &str) -> String {
    format!(
        "The step {step} would run with more than its own approval allows, so this flow can\u{2019}t be approved. Change the flow or {step} so they match, then approve it."
    )
}
/// `reacknowledgment_refused`.
pub const REFUSED_REACKNOWLEDGMENT: &str = "A flow this approval would carry along needs its own review, so nothing was approved. Read the page again, then approve it without that flow.";
/// `invalid_params` at the decision, whose message names a schedule entry the runtime can't
/// run.
pub fn refused_schedule_entry(message: &str) -> String {
    format!("{message} Change the schedule in the file.")
}
/// Any other refusal: the runtime's own sentence.
pub fn refused_other(message: &str) -> String {
    message.to_owned()
}

// The updater (`spec/design/core-screens.md`, updates).
pub const SETUP_AUTO_UPDATE_TITLE: &str = "Keep Overcoil up to date";
pub const SETUP_AUTO_UPDATE_LINE: &str =
    "Each night it installs the newest signed release, once nothing is running.";
pub const UPDATE_FOOTER: &str = "Turn updates off with auto_update in Settings.";
pub const UPDATE_INSTALLED: &str = "Installed";
pub const UPDATE_NEWEST: &str = "Newest release";
pub const UPDATE_FAILED_TITLE: &str = "Overcoil couldn\u{2019}t update";
pub const UPDATE_TRIES_AGAIN: &str = "Overcoil tries again tomorrow.";
pub const UPDATE_DISK_FULL: &str =
    "There isn\u{2019}t enough free space to download the update. Free some space on this Mac.";
pub const UPDATE_NETWORK: &str = "GitHub didn\u{2019}t answer.";
pub const UPDATE_RELEASE_KEY_MISSING: &str = "This copy of Overcoil carries no release key, so it can\u{2019}t trust any release. Install the newest release from github.com/GemovicNemanja/overcoil.";
pub const UPDATE_SCRIPT_FAILED: &str =
    "The update check couldn\u{2019}t run. Run overcoil doctor to see why.";
pub const UPDATE_NOT_STARTED: &str =
    "The staged update didn\u{2019}t start, so Overcoil stays as it is until it opens again.";
/// The platform log's line when the update check the app's opening asks for can't be asked
/// for, followed by the reason.
pub const UPDATE_OPEN_CHECK_FAILED: &str =
    "Overcoil couldn\u{2019}t ask for an update check as it opened:";

/// The line of a failure about a release, naming its version.
pub fn update_failed_for(
    reason: overcoil_protocol::decisions::UpdateOutcome,
    version: &str,
) -> String {
    use overcoil_protocol::decisions::UpdateOutcome;
    match reason {
        UpdateOutcome::TagNotSigned => format!(
            "Overcoil {version} isn\u{2019}t signed by Overcoil\u{2019}s release key, so it wasn\u{2019}t downloaded."
        ),
        UpdateOutcome::TagInconsistent => format!(
            "Overcoil {version}\u{2019}s release doesn\u{2019}t match its tag, so it wasn\u{2019}t installed."
        ),
        UpdateOutcome::TagMissingHash => format!(
            "Overcoil {version}\u{2019}s signed tag names no checksum for its download, so it wasn\u{2019}t downloaded."
        ),
        UpdateOutcome::DownloadFailed => {
            format!("Overcoil {version} couldn\u{2019}t be downloaded from its release.")
        }
        UpdateOutcome::HashMismatch => format!(
            "The download of Overcoil {version} doesn\u{2019}t match its checksum, so it wasn\u{2019}t installed."
        ),
        UpdateOutcome::StageFailed => {
            format!("Overcoil {version} was downloaded but couldn\u{2019}t be unpacked.")
        }
        UpdateOutcome::VerificationFailed => format!(
            "Overcoil {version} isn\u{2019}t signed and notarized as this copy is, so it wasn\u{2019}t installed."
        ),
        UpdateOutcome::TimedOut => {
            format!("Downloading Overcoil {version} took more than an hour, so it was stopped.")
        }
        UpdateOutcome::InstallFailed => format!(
            "Overcoil {version} is downloaded but wasn\u{2019}t installed. It installs once nothing is running."
        ),
        _ => format!(
            "Overcoil {version} didn\u{2019}t start, so the earlier version is back. Overcoil waits for a newer release."
        ),
    }
}

// The person's check for an update now, from Terminal (`Overcoil --check-for-update`).
pub const UPDATE_CHECK_STARTED: &str =
    "Overcoil is checking for an update. If it finds one, it installs it once nothing is running.";
pub const UPDATE_CHECK_OFF: &str =
    "Overcoil doesn\u{2019}t update itself: auto_update is off in the settings file.";
pub const UPDATE_CHECK_NOT_INSTALLED: &str =
    "Only Overcoil in ~/Applications or /Applications checks for updates.";
pub const UPDATE_CHECK_DRAINING: &str =
    "Overcoil is stopping for an update or an uninstall, so it checks for nothing now.";
pub const UPDATE_CHECK_CHECKING: &str = "Overcoil is already checking for an update.";
pub const UPDATE_CHECK_NO_RUNTIME: &str = "Overcoil\u{2019}s runtime isn\u{2019}t running, so nothing was checked. Open Overcoil and try again.";
pub const UPDATE_CHECK_FAILED: &str = "Overcoil could not be asked to check for an update:";

/// A failure's short form, the detail of its Needs you row (`spec/design/core-screens.md`,
/// updates).
pub fn update_failed_short(reason: overcoil_protocol::decisions::UpdateOutcome) -> &'static str {
    use overcoil_protocol::decisions::UpdateOutcome;
    match reason {
        UpdateOutcome::DiskFull => "Not enough free space",
        UpdateOutcome::NetworkUnreachable => "GitHub didn\u{2019}t answer",
        UpdateOutcome::ReleaseKeyMissing => "No release key in this copy",
        UpdateOutcome::TagNotSigned => "Not signed by the release key",
        UpdateOutcome::TagInconsistent => "Release doesn\u{2019}t match its tag",
        UpdateOutcome::TagMissingHash => "Tag names no checksum",
        UpdateOutcome::DownloadFailed => "Download failed",
        UpdateOutcome::HashMismatch => "Download doesn\u{2019}t match its checksum",
        UpdateOutcome::StageFailed => "Download couldn\u{2019}t be unpacked",
        UpdateOutcome::VerificationFailed => "Not signed and notarized as this copy",
        UpdateOutcome::TimedOut => "Download took too long",
        UpdateOutcome::InstallFailed => "Downloaded, not installed yet",
        UpdateOutcome::InstallRolledBack => "The new version didn\u{2019}t start",
        UpdateOutcome::ScriptFailed
        | UpdateOutcome::NotStarted
        | UpdateOutcome::UpToDate
        | UpdateOutcome::Staged => "The check couldn\u{2019}t run",
    }
}
