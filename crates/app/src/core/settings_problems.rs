//! The settings file's lines that aren't applied (`spec/design/core-screens.md`, the settings
//! file's problems; `spec/policy/fix-handoff.md`, the settings file's problems): one Needs you
//! row while `runtime.status` reports a problem, its page with a row and a plain sentence for
//! each problem, and Fix with, which hands the agent the file's path and each problem's member,
//! line, reason and sentence, and nothing of what the file holds.
//!
//! The page decides nothing. Done closes the window, and the row stays until a read of the file
//! finds no problem.

use overcoil_protocol::ops::{SettingsProblem, SettingsProblemReason};

use crate::client::ProtocolClient;

use super::channel::ApprovalChannel;
use super::copied::CopiedControl;
use super::error::ActionError;
use super::fix::{FixSurface, outcome_words, terminal_named, view_on};
use super::model::{FixHanding, Model};
use super::state::{
    Effect, FixOutcome, FixTarget, SettingsFixHandoff, SettingsFixLine, SettingsProblemRowView,
    SettingsProblemsPageView, StatusPart, TimeStyle, WindowButtonView,
};
use super::status::{time, words};
use super::{Action, AppCore, WindowAction, clients, labels, raycast, setup, strings};

/// The settings file, below the login home.
const SETTINGS_FILE: &str = "Overcoil/overcoil.yaml";

/// What a scope's entry names, for an entry Overcoil doesn't know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Entry {
    Command,
    Folder,
    Client,
    Schedule,
}

/// Why a line isn't applied, as precisely as the problem and the app's own knowledge say: the
/// reason, and for a line only the app can put right, which change it asks for and of which
/// client, by the name it goes by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Why<'a> {
    Unreadable,
    TooLarge,
    NotYaml,
    NotAMapping {
        whole_file: bool,
    },
    InvalidValue,
    UnknownMember {
        nearest: Option<&'a str>,
    },
    OutOfScope,
    UnknownEntry {
        entry: Option<Entry>,
    },
    TooManyEntries,
    LooserThanGlobal,
    NoEffect,
    BreaksRule {
        other: Option<&'a str>,
    },
    /// Another path for a registered folder.
    FolderPath,
    /// `connected: true` for a client not connected; `in_connections` while the Connections
    /// window offers to connect it.
    ClientConnected {
        client: String,
        in_connections: bool,
    },
    /// `runs.without_approval` added to a client's capabilities; `in_connections` while the
    /// Connections window offers to allow it, as it does for an agent host.
    RunsWithoutAsking {
        client: String,
        in_connections: bool,
    },
    /// Another capability added or removed that no decision of the client's own changes.
    Capability {
        client: String,
        capability: &'a str,
    },
    /// A client's capabilities while it isn't connected.
    NotConnected {
        client: String,
    },
    /// Any other line only the app can put right.
    OnlyTheApp,
    NotWrittenBack,
}

/// The capability that lets a client run commands without approval.
const RUNS_WITHOUT_APPROVAL: &str = "runs.without_approval";

/// The problems the latest read found; none while the runtime reports none, or doesn't answer.
pub(crate) fn problems(model: &Model) -> &[SettingsProblem] {
    model
        .runtime
        .as_ref()
        .map_or(&[], |runtime| runtime.settings.problems.as_slice())
}

/// When the read that found them was made, as the runtime reported it.
pub(crate) fn read_at(model: &Model) -> Option<&str> {
    model
        .runtime
        .as_ref()
        .and_then(|runtime| runtime.settings.read.as_ref())
        .map(|read| read.at.as_str())
}

/// Whether the read found the whole file broken, which then is its one problem.
fn whole_file(problems: &[SettingsProblem]) -> bool {
    problems.iter().any(|problem| problem.member.is_none())
}

/// The row's title and the page's heading.
fn title(problems: &[SettingsProblem]) -> String {
    strings::settings_problems_title(problems.len(), whole_file(problems))
}

/// The client a member's entry names, `clients.<name>.<key>`, with `key` the member's last part.
fn client_of<'a>(member: &'a str, key: &str) -> Option<&'a str> {
    member
        .strip_prefix("clients.")?
        .strip_suffix(key)?
        .strip_suffix('.')
        .filter(|name| !name.is_empty())
}

/// Whether the Connections window lists the client by that enrollment name, offering to connect
/// it: an agent host, Raycast or Stream Deck.
fn connections_lists(name: &str) -> bool {
    clients::host_of(name).is_some()
        || name == raycast::RAYCAST_NAME
        || name == labels::STREAM_DECK_NAME
}

/// Why `problem` isn't applied.
pub(crate) fn why(problem: &SettingsProblem) -> Why<'_> {
    let member = problem.member.as_deref();
    match problem.reason {
        SettingsProblemReason::Unreadable => Why::Unreadable,
        SettingsProblemReason::TooLarge => Why::TooLarge,
        SettingsProblemReason::NotYaml => Why::NotYaml,
        SettingsProblemReason::NotAMapping => Why::NotAMapping {
            whole_file: member.is_none(),
        },
        SettingsProblemReason::InvalidValue => Why::InvalidValue,
        SettingsProblemReason::UnknownMember => Why::UnknownMember {
            nearest: problem.nearest.as_deref(),
        },
        SettingsProblemReason::OutOfScope => Why::OutOfScope,
        SettingsProblemReason::UnknownEntry => Why::UnknownEntry {
            entry: member.and_then(|member| {
                let (section, _) = member.split_once('.')?;
                match section {
                    "commands" => Some(Entry::Command),
                    "folders" => Some(Entry::Folder),
                    "clients" => Some(Entry::Client),
                    "schedules" => Some(Entry::Schedule),
                    _ => None,
                }
            }),
        },
        SettingsProblemReason::TooManyEntries => Why::TooManyEntries,
        SettingsProblemReason::LooserThanGlobal => Why::LooserThanGlobal,
        SettingsProblemReason::NoEffect => Why::NoEffect,
        SettingsProblemReason::BreaksRule => Why::BreaksRule {
            other: problem.other.as_deref(),
        },
        SettingsProblemReason::NeedsTheApp => needs_the_app(member, problem.other.as_deref()),
        SettingsProblemReason::NotWrittenBack => Why::NotWrittenBack,
    }
}

/// What a line only the app can put right asks for: by its member, a folder's `path`, a client's
/// `connected` or `capabilities`, and for the capabilities the one the runtime names.
fn needs_the_app<'a>(member: Option<&'a str>, other: Option<&'a str>) -> Why<'a> {
    let Some(member) = member else {
        return Why::OnlyTheApp;
    };
    let folder_path = member
        .strip_prefix("folders.")
        .and_then(|rest| rest.strip_suffix(".path"))
        .is_some_and(|name| !name.is_empty());
    if folder_path {
        return Why::FolderPath;
    }
    if let Some(name) = client_of(member, "connected") {
        return Why::ClientConnected {
            client: labels::client_label(name),
            in_connections: connections_lists(name),
        };
    }
    if let Some(name) = client_of(member, "capabilities") {
        let client = labels::client_label(name);
        return match other {
            Some(RUNS_WITHOUT_APPROVAL) => Why::RunsWithoutAsking {
                client,
                in_connections: clients::host_of(name).is_some(),
            },
            Some(capability) => Why::Capability { client, capability },
            None => Why::NotConnected { client },
        };
    }
    Why::OnlyTheApp
}

/// The Needs you row's title and its detail, the first problem's short form; none while the
/// runtime reports no problem.
pub(crate) fn row_words(model: &Model) -> Option<(String, String)> {
    let problems = problems(model);
    let first = problems.first()?;
    let (_, short) = strings::settings_problem_words(&why(first));
    Some((title(problems), short))
}

/// The settings file's path; none while the login home is unknown.
pub(crate) fn file_path(model: &Model) -> Option<String> {
    let home = model.home.as_deref()?;
    Some(format!("{}/{SETTINGS_FILE}", home.trim_end_matches('/')))
}

/// The settings file's name, which a problem of the whole file is listed under.
fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// The page's line over its heading: the file's path as the person reads it and when it was
/// read, "~/Overcoil/overcoil.yaml · read today at 17:41".
pub(crate) fn asked(model: &Model) -> Vec<StatusPart> {
    let path = file_path(model).unwrap_or_else(|| format!("~/{SETTINGS_FILE}"));
    let mut parts = vec![words(model.under_home(&path).into_owned())];
    if let Some(at) = read_at(model) {
        parts.push(words(strings::SOURCE_SEPARATOR));
        parts.push(words(strings::SETTINGS_PROBLEMS_READ));
        parts.push(time(at, TimeStyle::DayAndClock));
    }
    parts
}

/// The page's heading and its body; none while the runtime reports no problem.
pub(crate) fn page(model: &Model) -> Option<(String, SettingsProblemsPageView)> {
    let problems = problems(model);
    if problems.is_empty() {
        return None;
    }
    let whole = whole_file(problems);
    let path = file_path(model).unwrap_or_else(|| SETTINGS_FILE.to_owned());
    let rows = problems
        .iter()
        .map(|problem| SettingsProblemRowView {
            member: problem
                .member
                .clone()
                .unwrap_or_else(|| file_name(&path).to_owned()),
            line: problem.line.map(strings::settings_problem_line),
            reason: strings::settings_problem_words(&why(problem)).0,
        })
        .collect();
    let (line, note) = if whole {
        (
            strings::SETTINGS_PROBLEMS_LINE_WHOLE,
            strings::SETTINGS_PROBLEMS_NOTE_WHOLE,
        )
    } else {
        (
            strings::SETTINGS_PROBLEMS_LINE,
            strings::SETTINGS_PROBLEMS_NOTE,
        )
    };
    let decision = &model.decision;
    Some((
        title(problems),
        SettingsProblemsPageView {
            line: line.to_owned(),
            rows,
            note: note.to_owned(),
            open_file: WindowButtonView {
                label: strings::SETTINGS_PROBLEMS_OPEN_FILE.to_owned(),
                action: Action::from(WindowAction::OpenSettingsFile),
                touch_id: false,
                touch_id_label: None,
                off: model.home.is_none(),
            },
            fix_with: view_on(
                model,
                FixSurface::Settings,
                note,
                "",
                decision.settings_fix_done.clone(),
                decision.settings_fix_handing.is_some(),
                super::copied::shows(model, &CopiedControl::SettingsFixPrompt),
            ),
        },
    ))
}

/// What the hand-off names of each problem: its member, line, reason code and sentence.
pub(crate) fn fix_lines(model: &Model) -> Vec<SettingsFixLine> {
    problems(model)
        .iter()
        .map(|problem| SettingsFixLine {
            member: problem.member.clone(),
            line: problem.line,
            reason: problem.reason.as_str().to_owned(),
            sentence: strings::settings_problem_words(&why(problem)).0,
        })
        .collect()
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// A press of Fix with on the settings file's problems: the default target's, or a target
    /// picked from the menu, which also becomes the default.
    pub(super) fn fix_settings_with(
        &mut self,
        target: Option<FixTarget>,
    ) -> Result<(), ActionError> {
        if self.model.decision.settings_fix_handing.is_some() {
            return Ok(());
        }
        let Some((file, lines)) = self.settings_fix_subject()? else {
            return Ok(());
        };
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
        let prompt = strings::settings_fix_prompt(&file, &lines);
        let folder = match file.rsplit_once('/') {
            Some(("", _)) => "/".to_owned(),
            Some((folder, _)) => folder.to_owned(),
            None => file.clone(),
        };
        let terminal = terminal_named(&self.model);
        self.model.decision.settings_fix_done = None;
        self.model.decision.settings_fix_handing = Some(FixHanding { target, prompt });
        self.model.effects.push(Effect::HandOffSettingsFix {
            handoff: SettingsFixHandoff {
                target,
                folder,
                file,
                lines,
                terminal,
            },
        });
        Ok(())
    }

    /// "Copy fix prompt" on the settings file's problems: the prompt on the pasteboard.
    pub(super) fn copy_settings_fix_prompt(&mut self) -> Result<(), ActionError> {
        if self.model.decision.settings_fix_handing.is_some() {
            return Ok(());
        }
        let Some((file, lines)) = self.settings_fix_subject()? else {
            return Ok(());
        };
        let text = strings::settings_fix_prompt(&file, &lines);
        self.copy_from(CopiedControl::SettingsFixPrompt, text);
        self.model.decision.settings_fix_done = None;
        Ok(())
    }

    /// What the platform started for the settings press it was handed: the page's words, and
    /// the pasteboard for what the person pastes.
    pub(super) fn settings_fix_handed_off(
        &mut self,
        outcome: FixOutcome,
    ) -> Result<(), ActionError> {
        let Some(handing) = self.model.decision.settings_fix_handing.take() else {
            return Ok(());
        };
        let (done, copy) = outcome_words(&self.model, handing, outcome);
        self.model.decision.settings_fix_done = Some(done);
        if let Some(text) = copy {
            self.model.effects.push(Effect::CopyText {
                text,
                request: None,
            });
        }
        Ok(())
    }

    /// The settings file's path and what the hand-off names of each problem; none while the
    /// runtime reports no problem.
    fn settings_fix_subject(&self) -> Result<Option<(String, Vec<SettingsFixLine>)>, ActionError> {
        let file = file_path(&self.model).ok_or(ActionError::NoSettingsFile)?;
        let lines = fix_lines(&self.model);
        Ok((!lines.is_empty()).then_some((file, lines)))
    }
}
