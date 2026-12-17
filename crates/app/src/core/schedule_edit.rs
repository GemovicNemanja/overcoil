//! The Schedules window's edit panel (`spec/design/core-screens.md`, the Schedules window; the
//! canvas's "Schedules Edit"): Edit on a row opens it under the row, one row at a time, its
//! controls start from the schedule's timing, and Save sends `decision.set_schedule_timing`
//! with the timing they make, the full-file revision the window read, the zone kept and the
//! flows that pin the command, re-acknowledged with the same Touch ID (decision 0036).

use std::collections::{BTreeMap, BTreeSet};

use overcoil_protocol::decisions::{Reacknowledgment, SetScheduleTimingDecision};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::ReviewState;
use overcoil_protocol::presence::PresenceDecision;
use overcoil_protocol::scheduling::{ScheduleState, Timing, Weekday};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::{ApprovalChannel, Decision};
use super::error::ActionError;
use super::model::{Model, WindowKind, WindowPress};
use super::schedules::{WEEK, weekday_name};
use super::state::{
    ApprovalStage, DecisionPage, ScheduleDayView, ScheduleEditKind, ScheduleEditOptionView,
    ScheduleEditView, ScheduleIntervalUnit, WindowButtonView,
};
use super::{Action, AppCore, WindowAction, strings};

/// The longest interval the schedule schema allows, 366 days.
const MOST_SECONDS: u64 = 31_622_400;
/// An interval must be longer than this, the grace period.
const LEAST_SECONDS: u64 = 60;
/// The most commands the flows the new version carries are read for.
const MOST_DEPENDENTS_READ: usize = 64;
/// The time a time field starts with when the schedule's timing named none.
const FIRST_TIME: &str = "09:00";

/// The panel's controls, as the person left them, and what Save sends them against.
#[derive(Debug, Clone)]
pub(crate) struct TimingEditModel {
    pub schedule_id: String,
    pub command_id: String,
    /// The full-file revision the window read when Edit opened the panel.
    pub expected_revision: String,
    /// The schedule's timing then, which Cancel leaves and an unchanged Save refuses.
    pub original: Timing,
    pub kind: ScheduleEditKind,
    /// Monday first.
    pub days: [bool; 7],
    /// The time fields' text as typed; a once timing reads the first.
    pub times: Vec<String>,
    pub every: String,
    pub unit: ScheduleIntervalUnit,
    /// An interval of the schedule's own that minutes don't count whole, kept while the person
    /// leaves its number and unit alone.
    pub kept_seconds: Option<u64>,
    /// An interval's anchor: the schedule's own, or the instant the person chose the kind.
    pub anchor: Option<String>,
    pub date: String,
    /// A once timing's seconds, the schedule's own or "00".
    pub seconds: String,
    /// The zone the timing keeps: the schedule's own, or the Mac's for an interval made into a
    /// kind that names one.
    pub time_zone: Option<String>,
    /// Whether the decision on its way is this panel's Save.
    pub saving: bool,
    /// Why the runtime refused the last save.
    pub refusal: Option<String>,
    /// Whether that refusal's way forward is the version's own approval in the decision window.
    pub review: bool,
}

impl TimingEditModel {
    fn new(
        schedule_id: &str,
        command_id: &str,
        expected_revision: String,
        timing: &Timing,
        mac_zone: Option<&str>,
    ) -> Self {
        let mut edit = Self {
            schedule_id: schedule_id.to_owned(),
            command_id: command_id.to_owned(),
            expected_revision,
            original: timing.clone(),
            kind: ScheduleEditKind::Weekly,
            days: [false; 7],
            times: Vec::new(),
            every: String::new(),
            unit: ScheduleIntervalUnit::Hours,
            kept_seconds: None,
            anchor: None,
            date: String::new(),
            seconds: "00".to_owned(),
            time_zone: None,
            saving: false,
            refusal: None,
            review: false,
        };
        match timing {
            Timing::Weekly {
                days,
                times,
                time_zone,
            } => {
                edit.kind = ScheduleEditKind::Weekly;
                for (index, day) in WEEK.iter().enumerate() {
                    edit.days[index] = days.contains(day);
                }
                edit.times.clone_from(times);
                edit.time_zone = Some(time_zone.clone());
            }
            Timing::Daily { times, time_zone } => {
                edit.kind = ScheduleEditKind::Daily;
                edit.times.clone_from(times);
                edit.time_zone = Some(time_zone.clone());
            }
            Timing::Interval {
                anchor,
                every_seconds,
            } => {
                edit.kind = ScheduleEditKind::Interval;
                let seconds = *every_seconds;
                if seconds % 3600 == 0 {
                    edit.unit = ScheduleIntervalUnit::Hours;
                    edit.every = (seconds / 3600).to_string();
                } else {
                    edit.unit = ScheduleIntervalUnit::Minutes;
                    edit.every = (seconds / 60).to_string();
                    if seconds % 60 != 0 {
                        edit.kept_seconds = Some(seconds);
                    }
                }
                edit.anchor = Some(anchor.clone());
                edit.time_zone = mac_zone.map(str::to_owned);
            }
            Timing::Once { local, time_zone } => {
                edit.kind = ScheduleEditKind::Once;
                let (date, rest) = local.split_once('T').unwrap_or((local.as_str(), ""));
                edit.date = date.to_owned();
                edit.times = vec![rest.get(..5).unwrap_or(rest).to_owned()];
                if let Some(seconds) = rest.get(6..8) {
                    edit.seconds = seconds.to_owned();
                }
                edit.time_zone = Some(time_zone.clone());
            }
        }
        if edit.every.is_empty() {
            edit.every = "1".to_owned();
        }
        edit
    }

    /// The timing the controls make, or none while they make none the schedule schema allows.
    pub(crate) fn timing(&self) -> Option<Timing> {
        match self.kind {
            ScheduleEditKind::Weekly => {
                let days: Vec<Weekday> = WEEK
                    .iter()
                    .zip(self.days)
                    .filter(|(_, on)| *on)
                    .map(|(day, _)| *day)
                    .collect();
                if days.is_empty() {
                    return None;
                }
                Some(Timing::Weekly {
                    days,
                    times: clock_times(&self.times)?,
                    time_zone: self.time_zone.clone()?,
                })
            }
            ScheduleEditKind::Daily => Some(Timing::Daily {
                times: clock_times(&self.times)?,
                time_zone: self.time_zone.clone()?,
            }),
            ScheduleEditKind::Interval => {
                let every_seconds = match self.kept_seconds {
                    Some(seconds) => seconds,
                    None => {
                        let count: u64 = self.every.trim().parse().ok()?;
                        let unit = match self.unit {
                            ScheduleIntervalUnit::Minutes => 60,
                            ScheduleIntervalUnit::Hours => 3600,
                        };
                        count.checked_mul(unit)?
                    }
                };
                if every_seconds <= LEAST_SECONDS || every_seconds > MOST_SECONDS {
                    return None;
                }
                Some(Timing::Interval {
                    anchor: self.anchor.clone()?,
                    every_seconds,
                })
            }
            ScheduleEditKind::Once => {
                let time = clock_time(self.times.first()?)?;
                let date = calendar_date(&self.date)?;
                Some(Timing::Once {
                    local: format!("{date}T{time}:{}", self.seconds),
                    time_zone: self.time_zone.clone()?,
                })
            }
        }
    }

    /// Whether the controls make the schedule's own timing, the same days and times in any
    /// order.
    pub(crate) fn unchanged(&self, timing: &Timing) -> bool {
        same_timing(timing, &self.original)
    }
}

/// A time of day as a person types it, "9:00" or "09:00", in the schema's form "09:00".
fn clock_time(text: &str) -> Option<String> {
    let (hours, minutes) = text.trim().split_once(':')?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(hours) || hours.len() > 2 || minutes.len() != 2 || !digits(minutes) {
        return None;
    }
    let (hours, minutes): (u8, u8) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours < 24 && minutes < 60).then(|| format!("{hours:02}:{minutes:02}"))
}

/// Every time field's time, none twice, at least one and at most the schema's 24.
fn clock_times(texts: &[String]) -> Option<Vec<String>> {
    let times: Vec<String> = texts
        .iter()
        .map(|text| clock_time(text))
        .collect::<Option<_>>()?;
    let unique: BTreeSet<&String> = times.iter().collect();
    (!times.is_empty() && times.len() <= 24 && unique.len() == times.len()).then_some(times)
}

/// A date as "YYYY-MM-DD", a day its month has.
fn calendar_date(text: &str) -> Option<String> {
    let text = text.trim();
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || year.len() != 4
        || month.len() != 2
        || day.len() != 2
        || ![year, month, day]
            .iter()
            .all(|part| part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let (year, month, day): (u32, u32, u32) =
        (year.parse().ok()?, month.parse().ok()?, day.parse().ok()?);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (1..=days).contains(&day).then(|| text.to_owned())
}

/// Two timings that say the same: the same kind, zone, anchor and interval, and the same days
/// and times whatever their order.
fn same_timing(a: &Timing, b: &Timing) -> bool {
    let set = |items: &[String]| items.iter().cloned().collect::<BTreeSet<String>>();
    match (a, b) {
        (
            Timing::Weekly {
                days,
                times,
                time_zone,
            },
            Timing::Weekly {
                days: other_days,
                times: other_times,
                time_zone: other_zone,
            },
        ) => {
            let week = |days: &[Weekday]| WEEK.map(|day| days.contains(&day));
            week(days) == week(other_days)
                && set(times) == set(other_times)
                && time_zone == other_zone
        }
        (
            Timing::Daily { times, time_zone },
            Timing::Daily {
                times: other_times,
                time_zone: other_zone,
            },
        ) => set(times) == set(other_times) && time_zone == other_zone,
        _ => a == b,
    }
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// One of the edit panel's interactions.
    pub(super) fn schedule_edit_action(&mut self, act: WindowAction) -> Result<(), ActionError> {
        if let WindowAction::SchedulesEdit { schedule_id } = &act {
            return self.open_schedule_edit(schedule_id);
        }
        self.window_idle()?;
        if matches!(act, WindowAction::SchedulesEditSave) {
            return self.save_schedule_edit();
        }
        let now = self.config.clock.now();
        let edit = self
            .model
            .windows
            .editing
            .as_mut()
            .ok_or(ActionError::NoScheduleEdit)?;
        match act {
            WindowAction::SchedulesEditCancel => self.model.windows.editing = None,
            WindowAction::SchedulesEditKind { kind } => {
                edit.kind = kind;
                if edit.times.is_empty() {
                    edit.times.push(FIRST_TIME.to_owned());
                }
                // An interval counts from the instant the person chose it, on a whole second.
                if kind == ScheduleEditKind::Interval && edit.anchor.is_none() {
                    edit.anchor =
                        Some(overcoil_protocol::time::to_time(now - now.rem_euclid(1000)));
                }
            }
            WindowAction::SchedulesEditDay { day } => {
                let slot = edit
                    .days
                    .get_mut(usize::from(day))
                    .ok_or(ActionError::NoScheduleEdit)?;
                *slot = !*slot;
            }
            WindowAction::SchedulesEditTime { index, text } => {
                let slot = usize::try_from(index)
                    .ok()
                    .and_then(|index| edit.times.get_mut(index))
                    .ok_or(ActionError::NoScheduleEdit)?;
                *slot = text;
            }
            WindowAction::SchedulesEditEvery { text } => {
                edit.every = text;
                edit.kept_seconds = None;
            }
            WindowAction::SchedulesEditUnit { unit } => {
                edit.unit = unit;
                edit.kept_seconds = None;
            }
            WindowAction::SchedulesEditDate { text } => edit.date = text,
            _ => return Err(ActionError::NoScheduleEdit),
        }
        Ok(())
    }

    /// Edit: the panel under the row, its controls from the schedule's timing and the
    /// revision the window read, in place of any other row's.
    fn open_schedule_edit(&mut self, schedule_id: &str) -> Result<(), ActionError> {
        self.window_idle()?;
        let not_editable = || ActionError::ScheduleNotEditable(schedule_id.to_owned());
        let schedule = self
            .model
            .schedules
            .iter()
            .find(|schedule| schedule.schedule_id == schedule_id)
            .filter(|schedule| editable(schedule.state))
            .ok_or_else(not_editable)?;
        let timing = &self
            .model
            .schedule_details
            .get(schedule_id)
            .ok_or_else(not_editable)?
            .schedule
            .timing;
        let revision = self
            .model
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(schedule.command_id.as_str()))
            .and_then(|entry| entry.core.full_file_revision.clone())
            .ok_or_else(not_editable)?;
        let edit = TimingEditModel::new(
            schedule_id,
            &schedule.command_id,
            revision,
            timing,
            self.config.time_zone.as_deref(),
        );
        self.model.windows.editing = Some(edit);
        Ok(())
    }

    /// After a `revision_conflict`, the panel saves against the file the window read again,
    /// and the schedule's timing there: its line told the person the file changed.
    pub(super) fn rebase_schedule_edit(&mut self) {
        let Some(edit) = self.model.windows.editing.as_ref() else {
            return;
        };
        let revision = self
            .model
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(edit.command_id.as_str()))
            .and_then(|entry| entry.core.full_file_revision.clone());
        let timing = self
            .model
            .schedule_details
            .get(&edit.schedule_id)
            .map(|detail| detail.schedule.timing.clone());
        if let (Some(edit), Some(revision)) = (self.model.windows.editing.as_mut(), revision) {
            edit.expected_revision = revision;
            if let Some(timing) = timing {
                edit.original = timing;
            }
        }
    }

    /// Save: the timing the controls make, sent with Touch ID with the flows that pin the
    /// command, so the one Touch ID carries them to its new version.
    fn save_schedule_edit(&mut self) -> Result<(), ActionError> {
        let edit = self
            .model
            .windows
            .editing
            .as_ref()
            .ok_or(ActionError::NoScheduleEdit)?;
        // A schedule no longer on or paused has no row to save from.
        if !self
            .model
            .schedules
            .iter()
            .any(|schedule| schedule.schedule_id == edit.schedule_id && editable(schedule.state))
        {
            let id = edit.schedule_id.clone();
            self.model.windows.editing = None;
            return Err(ActionError::ScheduleNotEditable(id));
        }
        let timing = edit.timing().ok_or(ActionError::TimingIncomplete)?;
        if edit.unchanged(&timing) {
            return Err(ActionError::TimingUnchanged);
        }
        let command_id = edit.command_id.clone();
        let decision = SetScheduleTimingDecision {
            command_id: command_id.clone(),
            schedule_id: edit.schedule_id.clone(),
            timing,
            expected_revision: edit.expected_revision.clone(),
            reacknowledge: Vec::new(),
        };
        let reacknowledge = self.flows_to_carry(&command_id)?;
        if let Some(edit) = self.model.windows.editing.as_mut() {
            edit.saving = true;
            edit.refusal = None;
            edit.review = false;
        }
        self.press(
            WindowKind::Schedules,
            WindowPress::Decision(Box::new(Decision::SetScheduleTiming(
                SetScheduleTimingDecision {
                    reacknowledge,
                    ..decision
                },
            ))),
            true,
        )
    }

    /// The flows the new version carries: every approved flow whose pin of the command holds,
    /// then every approved flow whose pin of one of those holds, each after every listed flow it
    /// pins, as `decision.admit` names them (`spec/policy/decisions.md`, re-acknowledging
    /// flows). A runtime that doesn't serve `command.dependents` names none, and those flows go
    /// back to review.
    fn flows_to_carry(&mut self, command_id: &str) -> Result<Vec<Reacknowledgment>, ActionError> {
        // Which listed flows each flow pins, by the flow that pins.
        let mut pins: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        let mut queue = vec![command_id.to_owned()];
        let mut read = BTreeSet::new();
        while let Some(pinned) = queue.pop() {
            if !read.insert(pinned.clone()) || read.len() > MOST_DEPENDENTS_READ {
                continue;
            }
            let dependents = match ops::served(ops::command_dependents(&mut self.client, &pinned)) {
                Ok(dependents) => dependents.unwrap_or_default(),
                Err(ClientError::Refused(_)) => Vec::new(),
                Err(other) => return Err(other.into()),
            };
            for dependent in dependents {
                let holds = dependent.pin.as_ref().is_some_and(|pin| pin.holds);
                let flow = dependent.flow.id.clone();
                if !holds || dependent.review_state != Some(ReviewState::Approved) {
                    continue;
                }
                if flow == command_id {
                    continue;
                }
                if !pins.contains_key(&flow) {
                    order.push(flow.clone());
                    queue.insert(0, flow.clone());
                }
                let entry = pins.entry(flow).or_default();
                if pinned != command_id {
                    entry.insert(pinned.clone());
                }
            }
        }
        // Each flow after every flow it pins, in the order they were found otherwise.
        let mut named: Vec<Reacknowledgment> = Vec::new();
        let mut placed: BTreeSet<String> = BTreeSet::new();
        while placed.len() < order.len() {
            let next = order.iter().find(|flow| {
                !placed.contains(*flow)
                    && pins
                        .get(*flow)
                        .is_none_or(|pinned| pinned.iter().all(|inner| placed.contains(inner)))
            });
            let Some(next) = next.cloned() else {
                // Flows that pin each other in a ring can't be ordered; the rest go back to
                // review.
                break;
            };
            placed.insert(next.clone());
            named.push(Reacknowledgment { command_id: next });
        }
        Ok(named)
    }
}

/// Whether a schedule in this state has Edit: one that is on or paused.
pub(crate) fn editable(state: ScheduleState) -> bool {
    matches!(state, ScheduleState::Enabled | ScheduleState::Paused)
}

/// A refused save's sentence, and whether its way forward is the version's approval in the
/// decision window: the core's words for what the edit can meet, the runtime's for the rest.
pub(crate) fn refusal_words(refusal: &ProtocolError) -> (String, bool) {
    let reason = refusal
        .details
        .get("reason")
        .and_then(|reason| reason.as_str());
    let own = |text: &str| (text.to_owned(), false);
    match (refusal.code.as_str(), reason) {
        ("schedule_refused", Some("file_changed")) => {
            (strings::SCHEDULE_EDIT_FILE_CHANGED.to_owned(), true)
        }
        ("schedule_refused", Some("approval_differs")) => {
            own(strings::SCHEDULE_EDIT_APPROVAL_DIFFERS)
        }
        ("schedule_refused", Some("generation_not_current")) => {
            own(strings::SCHEDULE_EDIT_NOT_APPROVED)
        }
        ("schedule_refused", Some("policy_not_allow_scoped")) => {
            own(strings::SCHEDULE_EDIT_TOUCH_ID_RUNS)
        }
        ("schedule_refused", Some("scope_does_not_cover")) => own(strings::SCHEDULE_EDIT_SCOPE),
        ("schedule_refused", Some("state_mismatch" | "revision_stale")) => {
            own(strings::SCHEDULE_EDIT_SCHEDULE_CHANGED)
        }
        ("schedule_refused", Some("flow_waits_for_person" | "flow_not_unattended")) => {
            own(strings::SCHEDULE_EDIT_FLOW_ATTENDED)
        }
        ("examples_failing", _) => own(strings::SCHEDULE_EDIT_EXAMPLES_FAILING),
        ("revision_conflict", _) => own(strings::SCHEDULE_EDIT_REVISION_CONFLICT),
        ("reacknowledgment_refused", _) => own(&format!(
            "{}{}",
            strings::SCHEDULE_EDIT_FLOW_NOT_CARRIED,
            refusal.message
        )),
        _ => (super::error::refusal_sentence(refusal), false),
    }
}

/// The panel under a row, while it edits that row's schedule.
pub(crate) fn editor(
    model: &Model,
    schedule_id: &str,
    stage: &ApprovalStage,
) -> Option<ScheduleEditView> {
    let edit = model
        .windows
        .editing
        .as_ref()
        .filter(|edit| edit.schedule_id == schedule_id)?;
    let act = |act: WindowAction| Action::from(act);
    let kinds = [
        (ScheduleEditKind::Weekly, strings::SCHEDULE_EDIT_WEEKLY),
        (ScheduleEditKind::Daily, strings::SCHEDULE_EDIT_DAILY),
        (ScheduleEditKind::Interval, strings::SCHEDULE_EDIT_INTERVAL),
        (ScheduleEditKind::Once, strings::SCHEDULE_EDIT_ONCE),
    ];
    let units = [
        (
            ScheduleIntervalUnit::Minutes,
            strings::SCHEDULE_EDIT_MINUTES,
        ),
        (ScheduleIntervalUnit::Hours, strings::SCHEDULE_EDIT_HOURS),
    ];
    let label_of = |kind: ScheduleEditKind| {
        kinds
            .iter()
            .find(|(each, _)| *each == kind)
            .map_or("", |(_, label)| label)
    };
    let days = match edit.kind {
        ScheduleEditKind::Weekly => WEEK
            .iter()
            .enumerate()
            .map(|(index, day)| ScheduleDayView {
                letter: strings::SCHEDULE_EDIT_DAY_LETTERS[index].to_owned(),
                name: weekday_name(*day).to_owned(),
                selected: edit.days[index],
                action: act(WindowAction::SchedulesEditDay {
                    day: u8::try_from(index).unwrap_or_default(),
                }),
            })
            .collect(),
        _ => Vec::new(),
    };
    let times = match edit.kind {
        ScheduleEditKind::Weekly | ScheduleEditKind::Daily => edit.times.clone(),
        ScheduleEditKind::Once => edit.times.iter().take(1).cloned().collect(),
        ScheduleEditKind::Interval => Vec::new(),
    };
    let timing = edit.timing();
    // Saving approves the version it writes, so it carries the Touch ID mark while approving a
    // version asks for Touch ID.
    let mut save = super::windows::button(
        strings::SAVE,
        act(WindowAction::SchedulesEditSave),
        model.presence.asks(PresenceDecision::ApproveVersion),
        stage,
    );
    save.off |= timing.is_none_or(|timing| edit.unchanged(&timing));
    let review = edit.review.then(|| WindowButtonView {
        label: strings::SCHEDULE_EDIT_REVIEW.to_owned(),
        action: Action::OpenDecisions {
            page: Some(DecisionPage::Command {
                command_id: edit.command_id.clone(),
            }),
        },
        touch_id: false,
        touch_id_label: None,
        off: false,
    });
    Some(ScheduleEditView {
        repeat_label: strings::SCHEDULE_EDIT_REPEAT.to_owned(),
        kind: edit.kind,
        kind_value: label_of(edit.kind).to_owned(),
        kinds: kinds
            .iter()
            .map(|(kind, label)| ScheduleEditOptionView {
                label: (*label).to_owned(),
                selected: *kind == edit.kind,
                action: act(WindowAction::SchedulesEditKind { kind: *kind }),
            })
            .collect(),
        days,
        at_label: strings::SCHEDULE_EDIT_AT.to_owned(),
        times,
        time_label: strings::SCHEDULE_EDIT_TIME.to_owned(),
        every_label: strings::SCHEDULE_EDIT_EVERY.to_owned(),
        every: edit.every.clone(),
        every_field_label: strings::SCHEDULE_EDIT_EVERY_FIELD.to_owned(),
        unit_value: units
            .iter()
            .find(|(unit, _)| *unit == edit.unit)
            .map_or("", |(_, label)| label)
            .to_owned(),
        units: units
            .iter()
            .map(|(unit, label)| ScheduleEditOptionView {
                label: (*label).to_owned(),
                selected: *unit == edit.unit,
                action: act(WindowAction::SchedulesEditUnit { unit: *unit }),
            })
            .collect(),
        date: edit.date.clone(),
        date_label: strings::SCHEDULE_EDIT_DATE.to_owned(),
        hint: strings::SCHEDULE_EDIT_HINT.to_owned(),
        refusal: edit.refusal.clone(),
        review,
        cancel: super::windows::button(
            strings::CANCEL,
            act(WindowAction::SchedulesEditCancel),
            false,
            stage,
        ),
        save,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_reads_as_typed_and_writes_in_the_schemas_form() {
        assert_eq!(clock_time("9:00").as_deref(), Some("09:00"));
        assert_eq!(clock_time(" 09:30 ").as_deref(), Some("09:30"));
        assert_eq!(clock_time("23:59").as_deref(), Some("23:59"));
        for wrong in [
            "24:00", "9:60", "9", "9:0", "09:000", "a:00", "", ":00", "-1:00",
        ] {
            assert_eq!(clock_time(wrong), None, "{wrong:?}");
        }
        assert_eq!(clock_times(&["09:00".to_owned(), "9:00".to_owned()]), None);
        assert_eq!(clock_times(&[]), None);
    }

    #[test]
    fn a_date_is_one_its_month_has() {
        assert_eq!(calendar_date("2026-10-01").as_deref(), Some("2026-10-01"));
        assert_eq!(calendar_date("2028-02-29").as_deref(), Some("2028-02-29"));
        for wrong in [
            "2026-02-29",
            "2026-13-01",
            "2026-04-31",
            "2026-1-01",
            "26-10-01",
            "",
        ] {
            assert_eq!(calendar_date(wrong), None, "{wrong:?}");
        }
    }
}
