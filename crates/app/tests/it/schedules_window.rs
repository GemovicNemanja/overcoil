//! The Schedules window and the menu's Schedules row (`spec/design/core-screens.md`, the menu and
//! the Schedules window) against the fake runtime and approval channel: the row counts the
//! schedules active and paused, leaving out one under review, and opens the window; the window
//! lists every schedule with its timing and its state; a row's Pause and Resume, Pause all and
//! Resume all take no Touch ID under the defaults, a pause asks once while a flow it started runs, and a refusal
//! shows in the window.

use crate::support;
use crate::windows::helpers::{act, decisions, refreshed, words_of, world};

use overcoil_app::core::{
    Action, ActionError, AppWindow, Decision, Effect, RowTone, SchedulesFooterGlyph, StatusPart,
    WindowAction, strings, timing_words,
};
use overcoil_protocol::decisions::{RunningFlows, ScheduleDecision};
use overcoil_protocol::ops::{RequesterKind, RunState};
use overcoil_protocol::scheduling::ScheduleState;

#[cfg(test)]
pub(crate) mod helpers {
    use std::cell::RefCell;
    use std::rc::Rc;

    use overcoil_protocol::ops::{ScheduleCore, ScheduleShowResult};
    use overcoil_protocol::scheduling::ScheduleState;
    use serde_json::json;

    use crate::support::{self, World};

    pub const SLACK: &str = "sch_01j8x3k9m2p4q6r8s0t2v4w6a1";
    pub const CACHES: &str = "sch_01j8x3k9m2p4q6r8s0t2v4w6a2";
    pub const METRICS: &str = "sch_01j8x3k9m2p4q6r8s0t2v4w6a3";
    pub const CLEANUP: &str = "sch_01j8x3k9m2p4q6r8s0t2v4w6a4";

    /// One schedule of the canvas: its ID, its command's title, its timing, its state and when
    /// it is next due.
    struct Sample {
        schedule_id: &'static str,
        title: &'static str,
        timing: serde_json::Value,
        state: ScheduleState,
        next_due_at: Option<&'static str>,
    }

    /// Weekly metrics report with no approval in force, by a file that needs one or not.
    pub fn without_admission(world: &Rc<RefCell<World>>, needs_approval: bool) {
        let mut world = world.borrow_mut();
        let detail = world.schedule_details.get_mut(METRICS).unwrap();
        detail.admission_generation = None;
        let command = detail.schedule.command_id.clone();
        world
            .commands
            .iter_mut()
            .find(|entry| entry.core.id.as_deref() == Some(command.as_str()))
            .unwrap()
            .core
            .needs_approval = Some(needs_approval);
    }

    /// The canvas's four schedules, each of its own command, in the runtime's order: Fetch Slack
    /// feedback on weekdays at 9:00 and Clear developer caches every 6 hours, both on; Weekly
    /// metrics report on Mondays at 8:30, paused; and Morning cleanup every day at 7:00, under
    /// review. At the samples' instant, 10:01 in Belgrade on a Tuesday, the first is next due
    /// tomorrow at 9:00 and the second today at 14:00.
    pub fn canvas(world: &Rc<RefCell<World>>) {
        let samples = [
            Sample {
                schedule_id: SLACK,
                title: "Fetch Slack feedback",
                timing: json!({
                    "kind": "weekly",
                    "days": ["monday", "tuesday", "wednesday", "thursday", "friday"],
                    "times": ["09:00"],
                    "time_zone": "Europe/Belgrade"
                }),
                state: ScheduleState::Enabled,
                next_due_at: Some("2026-09-16T07:00:00.000Z"),
            },
            Sample {
                schedule_id: CACHES,
                title: "Clear developer caches",
                timing: json!({
                    "kind": "interval",
                    "anchor": "2026-09-15T00:00:00Z",
                    "every_seconds": 21600
                }),
                state: ScheduleState::Enabled,
                next_due_at: Some("2026-09-15T12:00:00.000Z"),
            },
            Sample {
                schedule_id: METRICS,
                title: "Weekly metrics report",
                timing: json!({
                    "kind": "weekly",
                    "days": ["monday"],
                    "times": ["08:30"],
                    "time_zone": "Europe/Belgrade"
                }),
                state: ScheduleState::Paused,
                next_due_at: None,
            },
            Sample {
                schedule_id: CLEANUP,
                title: "Morning cleanup",
                timing: json!({
                    "kind": "daily",
                    "times": ["07:00"],
                    "time_zone": "Europe/Belgrade"
                }),
                state: ScheduleState::NeedsReview,
                next_due_at: Some("2026-09-16T05:00:00.000Z"),
            },
        ];
        let mut held = world.borrow_mut();
        let template_command = held.commands[0].clone();
        let template_core: ScheduleCore = held.schedules[0].clone();
        let template_detail: ScheduleShowResult = held
            .schedule_details
            .values()
            .next()
            .cloned()
            .expect("the example's schedule detail");
        held.schedules.clear();
        held.schedule_details.clear();
        for (index, sample) in samples.into_iter().enumerate() {
            let command_id = if index == 0 {
                let first = &mut held.commands[0];
                if let Some(authored) = first.authored.as_mut() {
                    authored.title = sample.title.to_owned();
                }
                first.core.id.clone().unwrap()
            } else {
                let id = format!("c1a2b3c4-0000-4000-8000-0000000000b{index}");
                let name = sample.title.to_lowercase().replace(' ', "-");
                let root = template_command.core.root.clone();
                let mut command =
                    support::titled(&template_command, &id, &name, sample.title, &root);
                // A schedule under review is its command's version waiting for approval.
                if sample.state == ScheduleState::NeedsReview {
                    command.core.review_state =
                        Some(overcoil_protocol::ops::ReviewState::NeedsReview);
                    command.core.needs_approval = Some(true);
                    // The decision window reads the waiting version's file.
                    let mut show = held.shows[0].clone();
                    show.core = command.core.clone();
                    held.shows.push(show);
                }
                held.commands.push(command);
                id
            };
            let mut core = template_core.clone();
            core.schedule_id = sample.schedule_id.to_owned();
            core.command_id = command_id.clone();
            core.state = sample.state;
            core.enabled = sample.state == ScheduleState::Enabled;
            core.next_due_at = sample.next_due_at.map(str::to_owned);
            let mut detail = template_detail.clone();
            detail.core = core.clone();
            detail.schedule.schedule_id = sample.schedule_id.to_owned();
            detail.schedule.command_id = command_id;
            detail.schedule.state = sample.state;
            detail.schedule.timing = serde_json::from_value(sample.timing).unwrap();
            detail.schedule.generation = Some(1);
            detail.admission_generation = Some(1);
            detail.recent_occurrences = Vec::new();
            detail.step_forecasts = None;
            held.schedules.push(core);
            held.schedule_details
                .insert(sample.schedule_id.to_owned(), detail);
        }
    }

    /// Sets every listed schedule's state, in the list and its detail.
    pub fn all(world: &Rc<RefCell<World>>, state: ScheduleState) {
        let mut held = world.borrow_mut();
        let ids: Vec<String> = held
            .schedules
            .iter()
            .map(|core| core.schedule_id.clone())
            .collect();
        for id in ids {
            held.set_schedule(&id, state, None, Some(1));
        }
    }
}

use helpers::{CACHES, CLEANUP, METRICS, SLACK, canvas};

#[cfg(test)]
mod reading {
    use super::*;

    pub fn opened(world: &std::rc::Rc<std::cell::RefCell<support::World>>) -> support::Core {
        let mut app = refreshed(world);
        let row = app.state().menu.clone().unwrap().schedules;
        app.dispatch(row.action).unwrap();
        app
    }

    pub fn window(app: &support::Core) -> overcoil_app::core::SchedulesWindowView {
        app.state()
            .schedules_window
            .clone()
            .expect("the Schedules window is open")
    }

    pub fn row(app: &support::Core, schedule_id: &str) -> overcoil_app::core::ScheduleRowView {
        window(app)
            .rows
            .into_iter()
            .find(|row| row.schedule_id == schedule_id)
            .expect("the schedule's row")
    }
}

use reading::{opened, row, window};

/// The tone of the line's last part, its state.
fn state_tone(line: &[StatusPart]) -> Option<RowTone> {
    match line.last() {
        Some(StatusPart::Words { tone, .. } | StatusPart::Time { tone, .. }) => *tone,
        _ => None,
    }
}

/// The menu's Schedules row counts the schedules active and the ones paused, each part only
/// when above zero, and never a schedule under review; with none on or paused it counts nothing.
/// Its label has no ellipsis, and it opens the Schedules window.
#[test]
fn the_menu_counts_active_and_paused_schedules() {
    assert_eq!(
        strings::engine_menu_schedules(2, 1).as_deref(),
        Some("2 active \u{b7} 1 paused")
    );
    assert_eq!(
        strings::engine_menu_schedules(2, 0).as_deref(),
        Some("2 active")
    );
    assert_eq!(
        strings::engine_menu_schedules(0, 1).as_deref(),
        Some("1 paused")
    );
    assert_eq!(strings::engine_menu_schedules(0, 0), None);

    let world = world();
    canvas(&world);
    let row = refreshed(&world).state().menu.clone().unwrap().schedules;
    assert_eq!(row.label, "Schedules");
    assert_eq!(row.detail.as_deref(), Some("2 active \u{b7} 1 paused"));
    assert_eq!(row.shortcut, None);
    assert_eq!(row.action, act(WindowAction::OpenSchedulesWindow));

    for (state, detail) in [
        (ScheduleState::Enabled, Some("4 active")),
        (ScheduleState::Paused, Some("4 paused")),
        (ScheduleState::NeedsReview, None),
    ] {
        helpers::all(&world, state);
        let row = refreshed(&world).state().menu.clone().unwrap().schedules;
        assert_eq!(row.detail.as_deref(), detail, "{state:?}");
    }

    let world = self::world();
    {
        let mut held = world.borrow_mut();
        held.schedules.clear();
        held.schedule_details.clear();
    }
    let row = refreshed(&world).state().menu.clone().unwrap().schedules;
    assert_eq!(row.detail, None, "no schedules, no count");
    assert_eq!(row.action, act(WindowAction::OpenSchedulesWindow));
}

/// A schedule whose command's file is gone from a folder Overcoil can read has no row, counts in
/// neither part of the menu's Schedules and is left out of Pause all, as its command has no row
/// in the Commands window; one whose command is in a folder Overcoil can't read stays; and the
/// schedule shows again once the file is back.
#[test]
fn a_schedule_whose_commands_file_is_gone_leaves_the_window() {
    use overcoil_protocol::ops::{CatalogueState, RootState};
    let world = world();
    canvas(&world);
    {
        let mut held = world.borrow_mut();
        held.roots[0].state = RootState::Available;
        let slack = held.schedules[0].command_id.clone();
        held.commands
            .iter_mut()
            .find(|entry| entry.core.id.as_deref() == Some(slack.as_str()))
            .unwrap()
            .core
            .catalogue_state = CatalogueState::Missing;
    }
    let menu = refreshed(&world).state().menu.clone().unwrap().schedules;
    assert_eq!(menu.detail.as_deref(), Some("1 active \u{b7} 1 paused"));
    let mut app = opened(&world);
    let shown: Vec<String> = window(&app)
        .rows
        .into_iter()
        .map(|row| row.schedule_id)
        .collect();
    assert_eq!(shown, [CACHES, METRICS, CLEANUP]);
    app.dispatch(window(&app).pause_all.action).unwrap();
    let paused: Vec<String> = decisions(&world)
        .into_iter()
        .map(|(decision, _)| match decision {
            Decision::Schedule(choice) => choice.schedule_id,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(paused, [CACHES], "Pause all leaves the hidden schedule");
    assert_eq!(
        app.dispatch(act(WindowAction::SchedulesPause {
            schedule_id: SLACK.to_owned()
        })),
        Err(ActionError::NothingToPause),
        "a schedule with no row has nothing to pause"
    );

    // In a folder Overcoil can't read, the command keeps its row and so does its schedule.
    {
        let mut held = world.borrow_mut();
        held.roots[0].state = RootState::Unavailable;
    }
    app.dispatch(Action::Refresh).unwrap();
    assert!(window(&app).rows.iter().any(|row| row.schedule_id == SLACK));

    // The file comes back: the schedule shows and counts again.
    {
        let mut held = world.borrow_mut();
        held.roots[0].state = RootState::Available;
        held.commands[0].core.catalogue_state = CatalogueState::Valid;
    }
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(window(&app).rows[0].schedule_id, SLACK);
    let menu = app.state().menu.clone().unwrap().schedules;
    assert_eq!(menu.detail.as_deref(), Some("1 active \u{b7} 2 paused"));
}

/// The row opens the window, which comes forward with the keyboard after the menu closes, and
/// Done closes it.
#[test]
fn the_row_opens_the_window_and_done_closes_it() {
    let world = world();
    canvas(&world);
    let app = opened(&world);
    assert_eq!(
        app.state().effects,
        [
            Effect::CloseMenu,
            Effect::RaiseWindow {
                window: AppWindow::Schedules
            }
        ]
    );
    let mut app = app;
    let done = window(&app).done;
    assert_eq!(done.label, strings::DONE);
    app.dispatch(done.action).unwrap();
    assert!(app.state().schedules_window.is_none());
    assert!(
        decisions(&world).is_empty(),
        "opening and closing decide nothing"
    );
}

/// Every schedule has its row, in the runtime's order: its command's title, then its timing in
/// words and its state, "next" and when it is next due while it is on, "Paused" or "Waiting
/// for your approval" in the attention ink; Pause while it is on, Resume while paused, nothing
/// under review, none with the Touch ID mark.
#[test]
fn the_window_lists_every_schedule_with_its_timing_and_state() {
    let world = world();
    canvas(&world);
    let app = opened(&world);
    let window = window(&app);
    assert_eq!(window.title, "Schedules");
    assert_eq!(
        window.subtitle,
        "Every schedule in your commands. Pausing one stops it until you resume it."
    );
    assert_eq!(
        window.note.as_deref(),
        Some("Saving a changed timing asks for Touch ID.\nPausing and resuming don\u{2019}t.")
    );
    assert_eq!(window.empty, None);
    let shown: Vec<(String, String, Option<String>)> = window
        .rows
        .iter()
        .map(|row| {
            (
                row.title.clone(),
                words_of(&row.line),
                row.button.as_ref().map(|button| button.label.clone()),
            )
        })
        .collect();
    let expected = [
        (
            "Fetch Slack feedback",
            "Weekdays at 9:00 \u{b7} next <time>",
            Some("Pause"),
        ),
        (
            "Clear developer caches",
            "Every 6 hours \u{b7} next <time>",
            Some("Pause"),
        ),
        (
            "Weekly metrics report",
            "Mondays at 8:30 \u{b7} Paused",
            Some("Resume"),
        ),
        (
            "Morning cleanup",
            "Every day at 7:00 \u{b7} Waiting for your approval",
            None,
        ),
    ];
    assert_eq!(shown.len(), expected.len());
    for (shown, (title, line, button)) in shown.iter().zip(expected) {
        assert_eq!(shown.0, title);
        assert_eq!(shown.1, line);
        assert_eq!(shown.2.as_deref(), button);
    }
    // The next due instant reads as a day and time, in the line's ink.
    let slack = row(&app, SLACK);
    assert!(matches!(
        slack.line.last(),
        Some(StatusPart::Time { at, style: overcoil_app::core::TimeStyle::DayAndClock, tone: None, .. })
            if at.0 == "2026-09-16T07:00:00.000Z"
    ));
    assert_eq!(
        state_tone(&row(&app, METRICS).line),
        Some(RowTone::Attention)
    );
    assert_eq!(
        state_tone(&row(&app, CLEANUP).line),
        Some(RowTone::Attention)
    );
    assert!(
        window
            .rows
            .iter()
            .filter_map(|row| row.button.as_ref())
            .all(|button| !button.touch_id && !button.off)
    );
    // Each row's own actions are icon buttons named in full; the schedule under review has
    // Review in their place, which opens its command's version as its Needs you row does.
    for row in &window.rows[..3] {
        let edit = row.edit.as_ref().expect("Edit timing");
        assert_eq!(edit.icon, overcoil_app::core::RowIcon::Edit);
        assert_eq!(edit.label, "Edit timing");
        assert!(row.review.is_none());
    }
    let cleanup = row(&app, CLEANUP);
    assert!(cleanup.edit.is_none() && cleanup.button.is_none());
    let review = cleanup.review.expect("Review");
    assert_eq!(review.label, "Review");
    let command_id = world
        .borrow()
        .schedules
        .iter()
        .find(|core| core.schedule_id == CLEANUP)
        .unwrap()
        .command_id
        .clone();
    let page = overcoil_app::core::DecisionPage::Command { command_id };
    assert_eq!(
        review.action,
        Action::OpenDecisions {
            page: Some(page.clone())
        }
    );
    let needs_you = support::waiting(&app)
        .into_iter()
        .find(|row| row.page == page)
        .expect("its Needs you row");
    assert_eq!(review.action, needs_you.open);
    assert_eq!(window.pause_all.label, "Pause all");
    assert_eq!(window.pause_all_glyph, SchedulesFooterGlyph::Pause);
    assert!(!window.pause_all.touch_id && !window.pause_all.off);
    assert_eq!(window.pause_all.action, act(WindowAction::PauseSchedules));
    let state = serde_json::to_value(app.state()).unwrap();
    let mut found = Vec::new();
    support::straight_apostrophes(&state["schedules_window"], &mut found);
    support::straight_apostrophes(&state["menu"], &mut found);
    assert!(found.is_empty(), "{found:?}");
}

/// With no schedule in any command's file the window says so, and Pause all is off.
#[test]
fn a_window_with_no_schedules_says_so() {
    let world = world();
    {
        let mut held = world.borrow_mut();
        held.schedules.clear();
        held.schedule_details.clear();
    }
    let app = opened(&world);
    let window = window(&app);
    assert!(window.rows.is_empty());
    assert_eq!(
        window.empty.as_deref(),
        Some(strings::SCHEDULES_WINDOW_EMPTY)
    );
    assert!(window.pause_all.off);
}

/// A timing reads in the one set of words every screen names it in, for each of its four kinds.
#[test]
fn each_kind_of_timing_reads_in_words() {
    let timing = |value: serde_json::Value| serde_json::from_value(value).unwrap();
    for (value, words) in [
        (
            serde_json::json!({"kind": "weekly", "days": ["monday", "tuesday", "wednesday", "thursday", "friday"], "times": ["09:00"], "time_zone": "Europe/Belgrade"}),
            "Weekdays at 9:00",
        ),
        (
            serde_json::json!({"kind": "weekly", "days": ["monday"], "times": ["08:30"], "time_zone": "Europe/Belgrade"}),
            "Mondays at 8:30",
        ),
        (
            serde_json::json!({"kind": "weekly", "days": ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"], "times": ["07:00"], "time_zone": "Europe/Belgrade"}),
            "Every day at 7:00",
        ),
        (
            serde_json::json!({"kind": "daily", "times": ["07:00", "19:30"], "time_zone": "Europe/Belgrade"}),
            "Every day at 7:00 and 19:30",
        ),
        (
            serde_json::json!({"kind": "interval", "anchor": "2026-09-15T00:00:00Z", "every_seconds": 21600}),
            "Every 6 hours",
        ),
        (
            serde_json::json!({"kind": "interval", "anchor": "2026-09-15T00:00:00Z", "every_seconds": 3600}),
            "Every hour",
        ),
        (
            serde_json::json!({"kind": "once", "local": "2026-10-01T09:00", "time_zone": "Europe/Belgrade"}),
            "Once on 2026-10-01 at 9:00",
        ),
    ] {
        assert_eq!(timing_words(&timing(value)), words);
    }
}

/// A row's Pause pauses that schedule alone at once with no Touch ID, and the row then reads
/// Paused with Resume, which resumes it against the generation its version's tap approved.
#[test]
fn a_rows_pause_and_resume_take_no_touch_id() {
    let world = world();
    canvas(&world);
    let mut app = opened(&world);
    let pause = row(&app, CACHES).button.unwrap();
    assert_eq!(pause.icon, overcoil_app::core::RowIcon::Pause);
    app.dispatch(pause.action.unwrap()).unwrap();
    let sent = decisions(&world);
    assert!(matches!(
        sent.as_slice(),
        [(Decision::Schedule(choice), false)]
            if choice.schedule_id == CACHES
                && choice.decision == ScheduleDecision::Pause { running_flows: None }
    ));
    // The window reads the schedules again and stays open, raising nothing.
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::CloseMenu | Effect::RaiseWindow { .. }))
    );
    let paused = row(&app, CACHES);
    assert_eq!(words_of(&paused.line), "Every 6 hours \u{b7} Paused");
    let resume = paused.button.unwrap();
    assert_eq!(resume.label, "Resume");
    assert_eq!(resume.icon, overcoil_app::core::RowIcon::Resume);
    assert_eq!(
        app.state()
            .menu
            .clone()
            .unwrap()
            .schedules
            .detail
            .as_deref(),
        Some("1 active \u{b7} 2 paused")
    );

    world.borrow_mut().decisions.clear();
    app.dispatch(resume.action.unwrap()).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::Schedule(choice), false)]
            if choice.schedule_id == CACHES
                && choice.decision == ScheduleDecision::Resume { generation: Some(1) }
    ));
    assert_eq!(row(&app, CACHES).button.unwrap().label, "Pause");

    // A row whose schedule isn't on or paused sends nothing.
    world.borrow_mut().decisions.clear();
    assert_eq!(
        app.dispatch(act(WindowAction::SchedulesPause {
            schedule_id: CLEANUP.to_owned()
        })),
        Err(ActionError::NothingToPause)
    );
    assert_eq!(
        app.dispatch(act(WindowAction::SchedulesResume {
            schedule_id: SLACK.to_owned()
        })),
        Err(ActionError::NothingToResume)
    );
    assert!(decisions(&world).is_empty());
}

/// A paused schedule whose command runs without approval is resumed naming no generation.
#[test]
fn a_schedule_without_approval_resumes_naming_no_generation() {
    let world = world();
    canvas(&world);
    helpers::without_admission(&world, false);
    let mut app = opened(&world);
    let resume = row(&app, METRICS).button.unwrap();
    assert_eq!(resume.label, "Resume");
    app.dispatch(resume.action.unwrap()).unwrap();
    assert!(matches!(
        decisions(&world).as_slice(),
        [(Decision::Schedule(choice), false)]
            if choice.schedule_id == METRICS
                && choice.decision == ScheduleDecision::Resume { generation: None }
    ));
}

/// A paused schedule whose command has no approval in force, and doesn't run without one, has no
/// version to resume against, so its Resume is off.
#[test]
fn resume_is_off_with_nothing_to_resume_against() {
    let world = world();
    canvas(&world);
    helpers::without_admission(&world, true);
    let app = opened(&world);
    assert!(row(&app, METRICS).button.unwrap().off);
}

/// Pause all pauses every schedule that is on, and none paused or under review; once none is on
/// and some are paused, it reads Resume all and resumes every paused one. With nothing on or
/// paused it is off.
#[test]
fn pause_all_and_resume_all() {
    let world = world();
    canvas(&world);
    let mut app = opened(&world);
    app.dispatch(window(&app).pause_all.action).unwrap();
    let sent = decisions(&world);
    let paused: Vec<&str> = sent
        .iter()
        .map(|(decision, presence)| {
            assert!(!presence);
            match decision {
                Decision::Schedule(choice) => {
                    assert_eq!(
                        choice.decision,
                        ScheduleDecision::Pause {
                            running_flows: None
                        }
                    );
                    choice.schedule_id.as_str()
                }
                other => panic!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(paused, [SLACK, CACHES]);

    let footer = window(&app);
    assert_eq!(footer.pause_all.label, "Resume all");
    assert_eq!(footer.pause_all_glyph, SchedulesFooterGlyph::Resume);
    assert_eq!(footer.pause_all.action, act(WindowAction::ResumeSchedules));
    world.borrow_mut().decisions.clear();
    app.dispatch(footer.pause_all.action).unwrap();
    let resumed: Vec<String> = decisions(&world)
        .into_iter()
        .map(|(decision, presence)| {
            assert!(!presence);
            match decision {
                Decision::Schedule(choice) => {
                    assert_eq!(
                        choice.decision,
                        ScheduleDecision::Resume {
                            generation: Some(1)
                        }
                    );
                    choice.schedule_id
                }
                other => panic!("{other:?}"),
            }
        })
        .collect();
    assert_eq!(resumed, [SLACK, CACHES, METRICS]);
    assert_eq!(window(&app).pause_all.label, "Pause all");

    // Only a schedule under review: nothing to pause or resume.
    helpers::all(&world, ScheduleState::NeedsReview);
    app.dispatch(Action::Refresh).unwrap();
    let footer = window(&app);
    assert_eq!(footer.pause_all.label, "Pause all");
    assert!(footer.pause_all.off);
    world.borrow_mut().decisions.clear();
    assert_eq!(
        app.dispatch(footer.pause_all.action),
        Err(ActionError::NothingToPause)
    );
    assert!(decisions(&world).is_empty());
}

/// Pausing a schedule that started a flow still running asks once whether the flow stops or
/// finishes, from the row and from Pause all, and the answer goes with the pause.
#[test]
fn a_pause_asks_once_while_a_flow_the_schedule_started_runs() {
    use crate::windows::helpers::FLOW_RUN;
    let world = world();
    canvas(&world);
    {
        let mut held = world.borrow_mut();
        let mut flow = support::flow_runs::flow_run(FLOW_RUN, RunState::Running);
        flow.requested_by.kind = RequesterKind::Schedule;
        flow.requested_by.schedule_id = Some(SLACK.to_owned());
        flow.requested_by.principal_id = None;
        let mut entry = held.run_entry(FLOW_RUN, RunState::Running, "A run.");
        entry.schedule_id = Some(SLACK.to_owned());
        entry.principal_id = None;
        held.history.insert(0, entry);
        held.step_rows.insert(FLOW_RUN.to_owned(), Vec::new());
        held.runs.insert(FLOW_RUN.to_owned(), flow);
        let detail = held.schedule_details.get_mut(SLACK).unwrap();
        detail.step_forecasts = Some(Vec::new());
        detail.recent_occurrences = vec![
            serde_json::from_value(serde_json::json!({
                "schedule_id": SLACK,
                "revision": 1,
                "due_at": "2026-09-15T07:00:00.000Z",
                "through_at": null,
                "count": 1,
                "outcome": "dispatched",
                "reason": null,
                "cause": null,
                "run_id": FLOW_RUN
            }))
            .unwrap(),
        ];
    }
    let mut app = opened(&world);
    app.dispatch(row(&app, SLACK).button.unwrap().action.unwrap())
        .unwrap();
    let question = app
        .state()
        .stop_question
        .clone()
        .expect("the question asks");
    assert_eq!(question.message, strings::stop_question_pausing(1));
    assert!(
        decisions(&world).is_empty(),
        "nothing is sent while it asks"
    );
    app.dispatch(question.cancel.action).unwrap();
    assert!(app.state().stop_question.is_none());
    assert!(decisions(&world).is_empty());

    app.dispatch(window(&app).pause_all.action).unwrap();
    let stop = app.state().stop_question.clone().unwrap().stop.action;
    app.dispatch(stop).unwrap();
    let sent = decisions(&world);
    assert_eq!(sent.len(), 2, "both schedules that were on");
    assert!(sent.iter().all(|(decision, presence)| !presence
        && matches!(
            decision,
            Decision::Schedule(choice)
                if choice.decision == ScheduleDecision::Pause { running_flows: Some(RunningFlows::Stop) }
        )));
}

/// A pause the runtime refuses shows its words in the Schedules window, which reads everything
/// again.
#[test]
fn a_refused_pause_shows_in_the_window() {
    let world = world();
    canvas(&world);
    let mut app = opened(&world);
    world.borrow_mut().channel_refusal =
        Some(support::refusal("not_found", "No schedule has that ID."));
    app.dispatch(row(&app, SLACK).button.unwrap().action.unwrap())
        .unwrap();
    assert_eq!(
        window(&app).refusal.as_deref(),
        Some("No schedule has that ID.")
    );
    world.borrow_mut().channel_refusal = None;
    app.dispatch(act(WindowAction::CloseSchedulesWindow))
        .unwrap();
    let app = {
        let mut app = app;
        app.dispatch(act(WindowAction::OpenSchedulesWindow))
            .unwrap();
        app
    };
    assert_eq!(window(&app).refusal, None, "closing the window clears it");
}
