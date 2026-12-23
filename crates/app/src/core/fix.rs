//! Fix with on a failed run's result (`spec/design/core-screens.md`, Fix with;
//! `spec/policy/fix-handoff.md`): the box and its split button from the settings file's `agent`
//! and `fix_failed_runs` and the targets the platform found, and a press.
//!
//! A press builds the run's repair package with `repair.build` and the note as it stands, has
//! the runtime write it to its owner-only file with `decision.write_repair_file`, and hands the
//! platform a [`FixHandoff`] that names that file, the command's folder, title and file, the
//! run's problem in the problem log when it has one, and nothing of the run. The platform finds the targets again, starts the target and reports what
//! it started; the box then says so in the past tense, and a fallback puts the fix prompt on the
//! pasteboard. "Copy fix prompt" builds and writes the same package and copies the prompt.

use overcoil_protocol::ops::{
    AgentTerminal, Page, ProblemKind, ProblemListParams, ProblemState, RepairBuildParams, Run,
    RunState,
};
use overcoil_protocol::time::parse_time;

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::{ApprovalChannel, ChannelError};
use super::copied::CopiedControl;
use super::error::ActionError;
use super::model::{FixHanding, Model, ResultWindowModel, WindowKind};
use super::state::{
    AgentHost, Effect, FixFallback, FixHandoff, FixOutcome, FixTarget, FixWithTargetView,
    FixWithView, OpenIn, TerminalApp,
};
use super::{Action, AppCore, WindowAction, setup, strings};

/// The facts a press hands over besides the target, once the package file is written.
struct Written {
    folder: String,
    title: String,
    file: String,
    package: String,
    problem: Option<String>,
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// A press of Fix with: the default target's, or a target picked from the menu, which also
    /// becomes the default.
    pub(super) fn fix_with(&mut self, target: Option<FixTarget>) -> Result<(), ActionError> {
        if self.result_open()?.fix_handing.is_some() {
            return Ok(());
        }
        let target = match target {
            Some(target) => {
                // The pick is the person's new default; a refused write leaves the file to them
                // and the press goes on.
                if let Err(error) = self.pick_agent(target) {
                    self.notice_for(&error);
                }
                target
            }
            None => setup::default_target(&self.model).ok_or(ActionError::NoFixDefault)?,
        };
        let Some(written) = self.write_fix_package()? else {
            return Ok(());
        };
        let prompt = strings::fix_prompt(
            &written.package,
            &written.title,
            &written.file,
            written.problem.as_deref(),
        );
        let terminal = terminal_named(&self.model);
        let open = self.result_open()?;
        open.fix_done = None;
        open.fix_handing = Some(FixHanding { target, prompt });
        self.model.effects.push(Effect::HandOffFix {
            handoff: FixHandoff {
                target,
                folder: written.folder,
                title: written.title,
                file: written.file,
                package: written.package,
                problem: written.problem,
                terminal,
            },
        });
        Ok(())
    }

    /// "Copy fix prompt": the package built and written, and the prompt that names its file on
    /// the pasteboard.
    pub(super) fn copy_fix_prompt(&mut self) -> Result<(), ActionError> {
        if self.result_open()?.fix_handing.is_some() {
            return Ok(());
        }
        let Some(written) = self.write_fix_package()? else {
            return Ok(());
        };
        let text = strings::fix_prompt(
            &written.package,
            &written.title,
            &written.file,
            written.problem.as_deref(),
        );
        let open = self.result_open()?;
        open.fix_done = None;
        let run_id = open.run.run.run_id.clone();
        self.copy_from(CopiedControl::FixPrompt { run_id }, text);
        Ok(())
    }

    /// What the platform started for the press it was handed: the box's words, and the
    /// pasteboard for what the person pastes.
    pub(super) fn fix_handed_off(&mut self, outcome: FixOutcome) -> Result<(), ActionError> {
        let Some(handing) = self
            .model
            .windows
            .result
            .as_mut()
            .and_then(|open| open.fix_handing.take())
        else {
            return Ok(());
        };
        let (done, copy) = outcome_words(&self.model, handing, outcome);
        if let Some(open) = self.model.windows.result.as_mut() {
            open.fix_done = Some(done);
        }
        if let Some(text) = copy {
            self.model.effects.push(Effect::CopyText {
                text,
                request: None,
            });
        }
        Ok(())
    }

    fn result_open(&mut self) -> Result<&mut ResultWindowModel, ActionError> {
        self.model
            .windows
            .result
            .as_mut()
            .ok_or(ActionError::NoResultOpen)
    }

    /// Builds the open run's package with the note as it stands and has the runtime write its
    /// file. A refusal shows the runtime's words in the result window and answers none, and so
    /// does a command whose file can't be found.
    fn write_fix_package(&mut self) -> Result<Option<Written>, ActionError> {
        let (run, note) = {
            let open = self.result_open()?;
            (open.run.run.clone(), open.note.clone())
        };
        let (run_id, command_id) = (run.run_id.clone(), run.command.id.clone());
        let entry = self
            .model
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(command_id.as_str()));
        let file = entry.and_then(|entry| self.model.file_path(entry));
        let (Some(entry), Some(file)) = (entry, file) else {
            self.model.windows.refusal =
                Some((WindowKind::Result, strings::FIX_WITH_NO_FILE.to_owned()));
            return Ok(None);
        };
        let title = super::model::title_of(entry);
        let folder = match file.rsplit_once('/') {
            Some(("", _)) => "/".to_owned(),
            Some((folder, _)) => folder.to_owned(),
            None => file.clone(),
        };
        let params = RepairBuildParams {
            run_id,
            note: (!note.trim().is_empty()).then_some(note),
        };
        let request_id = self.next_request_id();
        let built = match ops::repair_build(&mut self.client, &params, request_id) {
            Ok(built) => built,
            Err(ClientError::Refused(error)) => {
                self.model.windows.refusal = Some((WindowKind::Result, error.message.clone()));
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        let written = match self.channel.write_repair_file(&built.repair_package_id) {
            Ok(written) => written,
            Err(ChannelError::Refused(refusal)) => {
                self.model.windows.refusal = Some((WindowKind::Result, refusal.message.clone()));
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        self.model.windows.refusal = None;
        let problem = self.run_problem(&run);
        Ok(Some(Written {
            folder,
            title,
            file,
            package: written.path,
            problem,
        }))
    }

    /// The ID of the run's problem in the problem log (`spec/protocol/operations.md`, problems),
    /// for the prompt to name: only a run that ended `failed`, `timed_out` or
    /// `interrupted_unknown` records one, as `run_failed`. `problem.list` names no run, so the
    /// command's `run_failed` problems are read newest first until the run's turns up or the page
    /// reaches problems recorded before the run was requested, which can't be its own.
    ///
    /// The package is what the agent needs; the problem only points at it. So a lookup the
    /// runtime refuses or can't answer leaves the prompt as it was, never the press undone.
    fn run_problem(&mut self, run: &Run) -> Option<String> {
        if !matches!(
            run.state,
            RunState::Failed | RunState::TimedOut | RunState::InterruptedUnknown
        ) {
            return None;
        }
        let requested = parse_time(&run.requested_at);
        let mut cursor = None;
        loop {
            let params = ProblemListParams {
                kinds: Some(vec![ProblemKind::RunFailed]),
                command: Some(Some(run.command.id.clone())),
                state: Some(ProblemState::All),
                page: cursor.take().map(|cursor| Page {
                    limit: None,
                    cursor: Some(Some(cursor)),
                }),
            };
            let listing = ops::problem_list(&mut self.client, &params).ok()?;
            if let Some(problem) = listing
                .items
                .iter()
                .find(|problem| problem.run_id.as_deref() == Some(run.run_id.as_str()))
            {
                return is_problem_id(&problem.problem_id).then(|| problem.problem_id.clone());
            }
            let older = listing.items.last().is_some_and(|problem| {
                matches!(
                    (parse_time(&problem.recorded_at), requested),
                    (Some(recorded), Some(requested)) if recorded < requested
                )
            });
            if older {
                return None;
            }
            cursor = Some(listing.next_cursor?);
        }
    }
}

/// What a press's outcome says in the past tense, and what goes on the pasteboard: the command
/// Warp can't be told to run, or the fix prompt when nothing opened.
pub(super) fn outcome_words(
    model: &Model,
    handing: FixHanding,
    outcome: FixOutcome,
) -> (String, Option<String>) {
    let terminal = setup::terminal_in_use(model);
    let target = handing.target;
    match outcome {
        FixOutcome::Started { terminal } => (
            strings::fix_with_asked(&strings::fix_target_label(target, terminal)),
            None,
        ),
        FixOutcome::Opened => (strings::fix_with_opened(app_short(target.host)), None),
        FixOutcome::Paste { command } => (
            strings::fix_with_paste_in(strings::terminal_label(TerminalApp::Warp)),
            Some(command),
        ),
        FixOutcome::Fallback { reason } => {
            let app = match target.open_in {
                OpenIn::Terminal => strings::terminal_label(terminal),
                OpenIn::App => app_short(target.host),
            };
            let why = match reason {
                FixFallback::NotFound => {
                    strings::fix_with_not_found(&strings::fix_target_label(target, terminal))
                }
                FixFallback::ControlCharacter => strings::FIX_WITH_CONTROL_CHARACTER.to_owned(),
                FixFallback::LinkTooLong => strings::fix_with_link_too_long(app),
                FixFallback::NotOpened => strings::fix_with_not_opened(app),
            };
            (
                format!("{why} {}", strings::fix_with_paste_in(app)),
                Some(handing.prompt),
            )
        }
    }
}

/// Whether `text` has a problem ID's form, `prb_` and 26 characters of the lowercase Crockford
/// alphabet (`spec/protocol/operations.schema.json`), so nothing else the runtime answered can
/// reach the prompt, a shell word or a link.
fn is_problem_id(text: &str) -> bool {
    text.strip_prefix("prb_").is_some_and(|rest| {
        rest.len() == 26
            && rest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'h' | b'j' | b'k' | b'm' | b'n' | b'p'..=b't' | b'v'..=b'z'))
    })
}

/// The terminal the settings file names, none for the default the platform finds.
pub(super) fn terminal_named(model: &Model) -> Option<TerminalApp> {
    match model.runtime.as_ref()?.settings.agent.terminal {
        AgentTerminal::Default => None,
        AgentTerminal::Terminal => Some(TerminalApp::Terminal),
        AgentTerminal::Iterm => Some(TerminalApp::Iterm),
        AgentTerminal::Ghostty => Some(TerminalApp::Ghostty),
        AgentTerminal::Kitty => Some(TerminalApp::Kitty),
        AgentTerminal::Warp => Some(TerminalApp::Warp),
    }
}

/// A desktop app as the after-the-press words name it.
fn app_short(host: AgentHost) -> &'static str {
    match host {
        AgentHost::ClaudeCode => strings::FIX_WITH_CLAUDE,
        AgentHost::Codex => strings::FIX_WITH_CODEX,
    }
}

/// Where a Fix with press is made: a failed run's result, or the settings file's problems.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FixSurface {
    Result,
    Settings,
}

impl FixSurface {
    fn press(self, target: Option<FixTarget>) -> Action {
        match self {
            Self::Result => Action::from(WindowAction::FixWith { target }),
            Self::Settings => Action::FixSettingsWith { target },
        }
    }

    fn copy(self) -> Action {
        match self {
            Self::Result => Action::from(WindowAction::CopyFixPrompt),
            Self::Settings => Action::CopySettingsFixPrompt,
        }
    }
}

/// Fix with's box and split button on a failed run's result.
pub(super) fn view(model: &Model, open: &ResultWindowModel) -> FixWithView {
    let text = if model
        .presence
        .asks(overcoil_protocol::presence::PresenceDecision::ApproveVersion)
    {
        strings::FIX_WITH_BOX
    } else {
        strings::FIX_WITH_BOX_APPROVAL
    };
    let copied = super::copied::shows(
        model,
        &CopiedControl::FixPrompt {
            run_id: open.run.run.run_id.clone(),
        },
    );
    view_on(
        model,
        FixSurface::Result,
        text,
        &open.note,
        open.fix_done.clone(),
        open.fix_handing.is_some(),
        copied,
    )
}

/// Fix with's split button and its menu on `surface`, from the settings file's `agent` and
/// `fix_failed_runs` and the targets the platform found. Until it answers, the default the file
/// names counts as found and the menu lists no target. `copied` says the menu's "Copy fix
/// prompt" was pressed a moment ago, so it reads "Copied".
pub(super) fn view_on(
    model: &Model,
    surface: FixSurface,
    text: &str,
    note: &str,
    done: Option<String>,
    handing: bool,
    copied: bool,
) -> FixWithView {
    let settings = model
        .runtime
        .as_ref()
        .map(|runtime| runtime.settings.clone())
        .unwrap_or_default();
    let terminal = setup::terminal_in_use(model);
    let found = model.fix_targets.as_ref().map(|found| &found.targets);
    let default = setup::default_target(model)
        .filter(|target| found.is_none_or(|targets| targets.contains(target)));
    let opens_menu = settings.fix_failed_runs.ask_each_time || default.is_none();
    let main = default.filter(|_| !opens_menu);
    let row = |target: &FixTarget| FixWithTargetView {
        target: *target,
        label: strings::fix_target_label(*target, terminal),
        default: Some(*target) == main,
        action: surface.press(Some(*target)),
    };
    let listed = |open_in: OpenIn| -> Vec<FixWithTargetView> {
        found
            .into_iter()
            .flatten()
            .filter(|target| target.open_in == open_in)
            .map(row)
            .collect()
    };
    FixWithView {
        text: text.to_owned(),
        note_placeholder: strings::FIX_WITH_NOTE.to_owned(),
        note: note.to_owned(),
        main_label: main.map_or_else(
            || strings::FIX_WITH_ASK.to_owned(),
            |target| strings::fix_with_agent(strings::agent_host_label(target.host)),
        ),
        main_opens_menu: opens_menu,
        main_action: main.map(|_| surface.press(None)),
        main_help: main.map(|target| match target.open_in {
            OpenIn::Terminal => strings::fix_with_terminal_help(
                strings::terminal_label(terminal),
                strings::agent_host_label(target.host),
            ),
            OpenIn::App => strings::fix_with_app_help(strings::agent_app_label(target.host)),
        }),
        terminals_label: strings::FIX_WITH_TERMINALS.to_owned(),
        terminals: listed(OpenIn::Terminal),
        apps_label: strings::FIX_WITH_APPS.to_owned(),
        apps: listed(OpenIn::App),
        copy_prompt: if copied {
            strings::COPIED
        } else {
            strings::FIX_WITH_COPY_PROMPT
        }
        .to_owned(),
        copy_prompt_copied: copied,
        copy_prompt_action: surface.copy(),
        ask_each_time_label: strings::FIX_WITH_ASK_EACH_TIME.to_owned(),
        ask_each_time: settings.fix_failed_runs.ask_each_time,
        ask_each_time_action: Action::SetAskEachTime {
            on: !settings.fix_failed_runs.ask_each_time,
        },
        default_label: strings::FIX_WITH_DEFAULT.to_owned(),
        menu_opened: Action::RefreshFixTargets,
        done,
        handing,
    }
}
