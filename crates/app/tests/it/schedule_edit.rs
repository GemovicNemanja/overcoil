//! The Schedules window's edit panel (`spec/design/core-screens.md`, the Schedules window; the
//! canvas's "Schedules Edit") against the fake runtime and approval channel: Edit on a row that
//! is on or paused opens the panel under it, one row at a time, with controls for each repeat
//! kind starting from the schedule's timing; the controls make the timing Save sends, off while
//! it is invalid or the schedule's own; Save sends `decision.set_schedule_timing` with Touch ID,
//! the revision the window read and the flows that pin the command; each refusal shows in the
//! panel; Cancel restores; and a saved timing closes the panel and shows in the row.

use std::cell::RefCell;
use std::rc::Rc;

use crate::schedules_window::helpers::{CACHES, CLEANUP, METRICS, SLACK, canvas};
use crate::support::{self, World};
use crate::windows::helpers::{act, decisions, presence, refreshed, words_of, world};

use overcoil_app::core::{
    Action, ActionError, Decision, DecisionPage, ScheduleEditKind, ScheduleEditView,
    ScheduleIntervalUnit, ScheduleRowView, WindowAction, strings,
};
use overcoil_protocol::decisions::{Reacknowledgment, SetScheduleTimingDecision};
use overcoil_protocol::ops::{CommandSummary, Dependent, Pin, ReviewState};
use overcoil_protocol::scheduling::Timing;
use serde_json::json;

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn opened(world: &Rc<RefCell<World>>) -> support::Core {
        let mut app = refreshed(world);
        app.dispatch(act(WindowAction::OpenSchedulesWindow))
            .unwrap();
        app
    }

    pub fn row(app: &support::Core, schedule_id: &str) -> ScheduleRowView {
        app.state()
            .schedules_window
            .clone()
            .expect("the Schedules window is open")
            .rows
            .into_iter()
            .find(|row| row.schedule_id == schedule_id)
            .expect("the schedule's row")
    }

    pub fn editor(app: &support::Core, schedule_id: &str) -> ScheduleEditView {
        row(app, schedule_id)
            .editor
            .expect("the row's panel is open")
    }

    /// The window opened and Edit pressed on `schedule_id`'s row.
    pub fn editing(world: &Rc<RefCell<World>>, schedule_id: &str) -> support::Core {
        let mut app = opened(world);
        let edit = row(&app, schedule_id).edit.expect("the row has Edit");
        app.dispatch(edit.action.unwrap()).unwrap();
        app
    }

    /// The command whose file holds `schedule_id`.
    pub fn command_of(world: &Rc<RefCell<World>>, schedule_id: &str) -> String {
        world.borrow().schedule_details[schedule_id]
            .schedule
            .command_id
            .clone()
    }

    pub fn revision_of(world: &Rc<RefCell<World>>, command_id: &str) -> String {
        world
            .borrow()
            .commands
            .iter()
            .find(|entry| entry.core.id.as_deref() == Some(command_id))
            .and_then(|entry| entry.core.full_file_revision.clone())
            .expect("the command's revision")
    }

    pub fn set_timing(world: &Rc<RefCell<World>>, schedule_id: &str, timing: serde_json::Value) {
        world
            .borrow_mut()
            .schedule_details
            .get_mut(schedule_id)
            .unwrap()
            .schedule
            .timing = serde_json::from_value(timing).unwrap();
    }

    /// Presses Save and answers its Touch ID.
    pub fn save(app: &mut support::Core, schedule_id: &str) {
        app.dispatch(editor(app, schedule_id).save.action).unwrap();
        let token = support::ask(app);
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token,
        })
        .unwrap();
    }

    /// The one timing decision sent, with whether it carried presence.
    pub fn sent(world: &Rc<RefCell<World>>) -> (SetScheduleTimingDecision, bool) {
        match decisions(world).as_slice() {
            [(Decision::SetScheduleTiming(decision), presence)] => (decision.clone(), *presence),
            other => panic!("{other:?}"),
        }
    }

    pub fn timing(value: serde_json::Value) -> Timing {
        serde_json::from_value(value).unwrap()
    }

    pub fn dependent(id: &str, approved: bool, holds: Option<bool>) -> Dependent {
        Dependent {
            flow: CommandSummary {
                id: id.to_owned(),
                root: "work".to_owned(),
                name: id.to_owned(),
                title: None,
            },
            review_state: Some(if approved {
                ReviewState::Approved
            } else {
                ReviewState::NeedsReview
            }),
            steps: vec!["fetch".to_owned()],
            pin: holds.map(|holds| Pin {
                generation: 1,
                executable_digest: "sha256:0f3b".to_owned(),
                holds,
            }),
            schedules: Vec::new(),
        }
    }
}

use helpers::*;

fn edit_act(act: WindowAction) -> Action {
    Action::from(act)
}

/// Enabled and paused rows have Edit before Pause or Resume, with no Touch ID mark; a row under
/// review has neither. Edit on a row under review, or one not listed, opens nothing.
#[test]
fn enabled_and_paused_rows_have_edit() {
    let world = world();
    canvas(&world);
    let mut app = opened(&world);
    for id in [SLACK, CACHES, METRICS] {
        let row = row(&app, id);
        let edit = row.edit.expect("Edit");
        assert_eq!(edit.label, "Edit timing");
        assert_eq!(edit.help, "Edit timing");
        assert_eq!(edit.icon, overcoil_app::core::RowIcon::Edit);
        assert!(!edit.touch_id && !edit.off);
        assert_eq!(
            edit.action.unwrap(),
            act(WindowAction::SchedulesEdit {
                schedule_id: id.to_owned()
            })
        );
        assert!(row.button.is_some() && row.editor.is_none());
    }
    let cleanup = row(&app, CLEANUP);
    assert!(cleanup.edit.is_none() && cleanup.button.is_none());
    assert_eq!(
        app.dispatch(act(WindowAction::SchedulesEdit {
            schedule_id: CLEANUP.to_owned()
        })),
        Err(ActionError::ScheduleNotEditable(CLEANUP.to_owned()))
    );
    assert!(row(&app, CLEANUP).editor.is_none());

    // With no approval in force there is no version a save could approve.
    world
        .borrow_mut()
        .schedule_details
        .get_mut(METRICS)
        .unwrap()
        .admission_generation = None;
    app.dispatch(Action::Refresh).unwrap();
    assert!(row(&app, METRICS).edit.unwrap().off);
}

/// The canvas's panel: Fetch Slack feedback on weekdays at 09:00 opens weekly, Monday to
/// Friday chosen, one time field, the hint, Cancel, and Save with the Touch ID mark, off while
/// nothing changed; the row's own Edit and Pause give way to it.
#[test]
fn the_weekly_panel_starts_from_the_schedules_timing() {
    let world = world();
    canvas(&world);
    let app = editing(&world, SLACK);
    let slack = row(&app, SLACK);
    assert!(slack.button.is_none() && slack.edit.is_none());
    let panel = slack.editor.unwrap();
    assert_eq!(panel.repeat_label, "Repeat");
    assert_eq!(panel.kind, ScheduleEditKind::Weekly);
    assert_eq!(panel.kind_value, "Weekly");
    let kinds: Vec<(&str, bool)> = panel
        .kinds
        .iter()
        .map(|option| (option.label.as_str(), option.selected))
        .collect();
    assert_eq!(
        kinds,
        [
            ("Weekly", true),
            ("Daily", false),
            ("Interval", false),
            ("Once", false)
        ]
    );
    assert_eq!(
        panel.kinds[1].action,
        edit_act(WindowAction::SchedulesEditKind {
            kind: ScheduleEditKind::Daily
        })
    );
    let days: Vec<(&str, &str, bool)> = panel
        .days
        .iter()
        .map(|day| (day.letter.as_str(), day.name.as_str(), day.selected))
        .collect();
    assert_eq!(
        days,
        [
            ("M", "Monday", true),
            ("T", "Tuesday", true),
            ("W", "Wednesday", true),
            ("T", "Thursday", true),
            ("F", "Friday", true),
            ("S", "Saturday", false),
            ("S", "Sunday", false),
        ]
    );
    assert_eq!(
        panel.days[6].action,
        edit_act(WindowAction::SchedulesEditDay { day: 6 })
    );
    assert_eq!(panel.at_label, "at");
    assert_eq!(panel.times, ["09:00"]);
    assert_eq!(
        panel.hint,
        "Saving writes it into the command file and approves it."
    );
    assert_eq!(panel.refusal, None);
    assert_eq!(panel.review, None);
    assert_eq!(panel.cancel.label, "Cancel");
    assert!(!panel.cancel.touch_id && !panel.cancel.off);
    assert_eq!(panel.save.label, "Save");
    assert!(panel.save.touch_id);
    assert!(panel.save.off, "nothing changed yet");
    // The other rows keep their buttons.
    assert!(row(&app, CACHES).edit.is_some() && row(&app, CACHES).button.is_some());
    assert!(decisions(&world).is_empty(), "opening decides nothing");
}

/// Each other kind opens with its own controls: an interval its number and unit, a daily timing
/// every time it lists, a once timing its date and time; a paused schedule edits too.
#[test]
fn each_kind_opens_with_its_controls() {
    let world = world();
    canvas(&world);
    let caches = editor(&editing(&world, CACHES), CACHES);
    assert_eq!(caches.kind, ScheduleEditKind::Interval);
    assert_eq!(caches.kind_value, "Interval");
    assert!(caches.days.is_empty() && caches.times.is_empty());
    assert_eq!(caches.every_label, "every");
    assert_eq!(caches.every, "6");
    assert_eq!(caches.unit_value, "hours");
    let units: Vec<(&str, bool)> = caches
        .units
        .iter()
        .map(|unit| (unit.label.as_str(), unit.selected))
        .collect();
    assert_eq!(units, [("minutes", false), ("hours", true)]);

    let metrics = editor(&editing(&world, METRICS), METRICS);
    assert_eq!(metrics.kind, ScheduleEditKind::Weekly);
    assert_eq!(
        metrics
            .days
            .iter()
            .map(|day| day.selected)
            .collect::<Vec<_>>(),
        [true, false, false, false, false, false, false]
    );
    assert_eq!(metrics.times, ["08:30"]);

    set_timing(
        &world,
        SLACK,
        json!({"kind": "daily", "times": ["07:00", "19:30"], "time_zone": "Europe/Belgrade"}),
    );
    let daily = editor(&editing(&world, SLACK), SLACK);
    assert_eq!(daily.kind, ScheduleEditKind::Daily);
    assert_eq!(daily.kind_value, "Daily");
    assert!(daily.days.is_empty());
    assert_eq!(
        daily.times,
        ["07:00", "19:30"],
        "every time, each its field"
    );

    set_timing(
        &world,
        SLACK,
        json!({"kind": "once", "local": "2026-10-01T09:00:00", "time_zone": "Europe/Belgrade"}),
    );
    let once = editor(&editing(&world, SLACK), SLACK);
    assert_eq!(once.kind, ScheduleEditKind::Once);
    assert_eq!(once.kind_value, "Once");
    assert_eq!(once.date, "2026-10-01");
    assert_eq!(once.date_label, "YYYY-MM-DD");
    assert_eq!(once.times, ["09:00"]);
    assert!(once.save.off);

    // Twenty minutes counts in minutes.
    set_timing(
        &world,
        CACHES,
        json!({"kind": "interval", "anchor": "2026-09-15T00:00:00Z", "every_seconds": 1200}),
    );
    let minutes = editor(&editing(&world, CACHES), CACHES);
    assert_eq!(
        (minutes.every.as_str(), minutes.unit_value.as_str()),
        ("20", "minutes")
    );
}

/// Only one row is edited at a time: Edit on another row moves the panel there, and the first
/// row has its buttons back.
#[test]
fn one_row_is_edited_at_a_time() {
    let world = world();
    canvas(&world);
    let mut app = editing(&world, SLACK);
    app.dispatch(row(&app, CACHES).edit.unwrap().action.unwrap())
        .unwrap();
    assert!(row(&app, CACHES).editor.is_some());
    let slack = row(&app, SLACK);
    assert!(slack.editor.is_none());
    assert!(slack.edit.is_some() && slack.button.is_some());
    let open = app
        .state()
        .schedules_window
        .clone()
        .unwrap()
        .rows
        .iter()
        .filter(|row| row.editor.is_some())
        .count();
    assert_eq!(open, 1);
}

/// Cancel closes the panel and sends nothing, and Edit again starts from the schedule's timing,
/// not from the controls left; closing the window drops the panel too.
#[test]
fn cancel_restores_the_row() {
    let world = world();
    canvas(&world);
    let mut app = editing(&world, SLACK);
    app.dispatch(edit_act(WindowAction::SchedulesEditDay { day: 5 }))
        .unwrap();
    app.dispatch(edit_act(WindowAction::SchedulesEditTime {
        index: 0,
        text: "10:00".to_owned(),
    }))
    .unwrap();
    assert!(!editor(&app, SLACK).save.off);
    app.dispatch(editor(&app, SLACK).cancel.action).unwrap();
    let slack = row(&app, SLACK);
    assert!(slack.editor.is_none());
    assert!(slack.edit.is_some() && slack.button.is_some());
    assert!(decisions(&world).is_empty());
    assert!(world.borrow().challenges.is_empty(), "nothing was asked");

    app.dispatch(row(&app, SLACK).edit.unwrap().action.unwrap())
        .unwrap();
    let again = editor(&app, SLACK);
    assert_eq!(again.times, ["09:00"]);
    assert!(!again.days[5].selected);
    assert!(again.save.off);

    app.dispatch(act(WindowAction::CloseSchedulesWindow))
        .unwrap();
    app.dispatch(act(WindowAction::OpenSchedulesWindow))
        .unwrap();
    assert!(row(&app, SLACK).editor.is_none());
    assert_eq!(
        app.dispatch(edit_act(WindowAction::SchedulesEditCancel)),
        Err(ActionError::NoScheduleEdit)
    );
}

/// Save is off, and sends nothing, while the timing is the schedule's own, the same days and
/// times in another form included, or the controls make no timing the schema allows.
#[test]
fn save_is_off_while_the_timing_is_unchanged_or_invalid() {
    let world = world();
    canvas(&world);
    let mut app = editing(&world, SLACK);
    // "9:00" is 09:00.
    app.dispatch(edit_act(WindowAction::SchedulesEditTime {
        index: 0,
        text: "9:00".to_owned(),
    }))
    .unwrap();
    assert!(editor(&app, SLACK).save.off, "the same time");
    assert_eq!(
        app.dispatch(edit_act(WindowAction::SchedulesEditSave)),
        Err(ActionError::TimingUnchanged)
    );
    for text in ["25:00", "9", "", "09:0x"] {
        app.dispatch(edit_act(WindowAction::SchedulesEditTime {
            index: 0,
            text: text.to_owned(),
        }))
        .unwrap();
        assert!(editor(&app, SLACK).save.off, "{text:?}");
        assert_eq!(
            app.dispatch(edit_act(WindowAction::SchedulesEditSave)),
            Err(ActionError::TimingIncomplete)
        );
    }
    app.dispatch(edit_act(WindowAction::SchedulesEditTime {
        index: 0,
        text: "09:00".to_owned(),
    }))
    .unwrap();
    // No day chosen.
    for day in 0..5 {
        app.dispatch(edit_act(WindowAction::SchedulesEditDay { day }))
            .unwrap();
    }
    assert!(editor(&app, SLACK).save.off, "no day");

    // An interval longer than the grace period and at most 366 days.
    let mut app = editing(&world, CACHES);
    for (every, unit, off) in [
        ("1", ScheduleIntervalUnit::Minutes, true),
        ("2", ScheduleIntervalUnit::Minutes, false),
        ("8784", ScheduleIntervalUnit::Hours, false),
        ("8785", ScheduleIntervalUnit::Hours, true),
        ("0", ScheduleIntervalUnit::Hours, true),
        ("x", ScheduleIntervalUnit::Hours, true),
        ("6", ScheduleIntervalUnit::Hours, true),
        ("360", ScheduleIntervalUnit::Minutes, true),
    ] {
        app.dispatch(edit_act(WindowAction::SchedulesEditUnit { unit }))
            .unwrap();
        app.dispatch(edit_act(WindowAction::SchedulesEditEvery {
            text: every.to_owned(),
        }))
        .unwrap();
        assert_eq!(editor(&app, CACHES).save.off, off, "{every} {unit:?}");
    }
    assert!(decisions(&world).is_empty());
    assert!(world.borrow().challenges.is_empty());
}

/// The controls make each kind's timing, and Save sends it with Touch ID, the full-file
/// revision the window read and the zone kept: weekly days in the week's order, daily times,
/// an interval from its own anchor, a once date and time; an interval made into a kind that
/// names a zone takes the Mac's.
#[test]
fn save_sends_the_timing_each_kind_makes() {
    let cases: Vec<(&str, Vec<WindowAction>, Timing)> = vec![
        (
            SLACK,
            vec![
                WindowAction::SchedulesEditDay { day: 5 },
                WindowAction::SchedulesEditTime {
                    index: 0,
                    text: "10:30".to_owned(),
                },
            ],
            timing(json!({
                "kind": "weekly",
                "days": ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday"],
                "times": ["10:30"],
                "time_zone": "Europe/Belgrade"
            })),
        ),
        (
            SLACK,
            vec![WindowAction::SchedulesEditKind {
                kind: ScheduleEditKind::Daily,
            }],
            timing(json!({"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"})),
        ),
        (
            CACHES,
            vec![
                WindowAction::SchedulesEditUnit {
                    unit: ScheduleIntervalUnit::Minutes,
                },
                WindowAction::SchedulesEditEvery {
                    text: "30".to_owned(),
                },
            ],
            timing(
                json!({"kind": "interval", "anchor": "2026-09-15T00:00:00Z", "every_seconds": 1800}),
            ),
        ),
        (
            SLACK,
            vec![WindowAction::SchedulesEditKind {
                kind: ScheduleEditKind::Interval,
            }],
            // From the instant the person chose it, on a whole second: the fakes' clock.
            timing(
                json!({"kind": "interval", "anchor": "2026-09-15T08:01:00Z", "every_seconds": 3600}),
            ),
        ),
        (
            SLACK,
            vec![
                WindowAction::SchedulesEditKind {
                    kind: ScheduleEditKind::Once,
                },
                WindowAction::SchedulesEditDate {
                    text: "2026-10-01".to_owned(),
                },
            ],
            timing(
                json!({"kind": "once", "local": "2026-10-01T09:00:00", "time_zone": "Europe/Belgrade"}),
            ),
        ),
        (
            CACHES,
            vec![
                WindowAction::SchedulesEditKind {
                    kind: ScheduleEditKind::Weekly,
                },
                WindowAction::SchedulesEditDay { day: 0 },
            ],
            timing(
                json!({"kind": "weekly", "days": ["monday"], "times": ["09:00"], "time_zone": support::TIME_ZONE}),
            ),
        ),
    ];
    for (schedule_id, acts, expected) in cases {
        let world = world();
        canvas(&world);
        let command_id = command_of(&world, schedule_id);
        let revision = revision_of(&world, &command_id);
        let mut app = editing(&world, schedule_id);
        for act in acts {
            app.dispatch(edit_act(act)).unwrap();
        }
        let panel = editor(&app, schedule_id);
        assert!(!panel.save.off, "{expected:?}");
        app.dispatch(panel.save.action).unwrap();
        assert!(decisions(&world).is_empty(), "nothing goes before Touch ID");
        assert!(matches!(
            world.borrow().challenges.last(),
            Some(Decision::SetScheduleTiming(_))
        ));
        let token = support::ask(&app);
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token,
        })
        .unwrap();
        let (decision, with_presence) = sent(&world);
        assert!(with_presence);
        assert_eq!(
            decision,
            SetScheduleTimingDecision {
                command_id,
                schedule_id: schedule_id.to_owned(),
                timing: expected,
                expected_revision: revision,
                reacknowledge: Vec::new(),
            }
        );
    }
}

/// A saved timing closes the panel, and the row reads the new timing with its buttons back.
#[test]
fn a_saved_timing_closes_the_panel_and_shows_in_the_row() {
    let world = world();
    canvas(&world);
    let mut app = editing(&world, SLACK);
    app.dispatch(edit_act(WindowAction::SchedulesEditTime {
        index: 0,
        text: "10:00".to_owned(),
    }))
    .unwrap();
    save(&mut app, SLACK);
    let slack = row(&app, SLACK);
    assert!(slack.editor.is_none());
    assert!(slack.edit.is_some() && slack.button.is_some());
    assert_eq!(
        words_of(&slack.line),
        "Weekdays at 10:00 \u{b7} next <time>"
    );
    assert_eq!(app.state().schedules_window.clone().unwrap().refusal, None);
}

/// A schedule with several times shows each as its own field, and a change to one keeps the
/// others.
#[test]
fn several_times_each_have_a_field() {
    let world = world();
    canvas(&world);
    set_timing(
        &world,
        SLACK,
        json!({"kind": "daily", "times": ["07:00", "19:30"], "time_zone": "Europe/Belgrade"}),
    );
    let mut app = editing(&world, SLACK);
    app.dispatch(edit_act(WindowAction::SchedulesEditTime {
        index: 1,
        text: "20:00".to_owned(),
    }))
    .unwrap();
    assert_eq!(
        app.dispatch(edit_act(WindowAction::SchedulesEditTime {
            index: 2,
            text: "21:00".to_owned(),
        })),
        Err(ActionError::NoScheduleEdit),
        "no field adds a time"
    );
    save(&mut app, SLACK);
    assert_eq!(
        sent(&world).0.timing,
        timing(
            json!({"kind": "daily", "times": ["07:00", "20:00"], "time_zone": "Europe/Belgrade"})
        )
    );
}

/// Save names the flows that pin the command, so the one Touch ID carries them: each approved
/// flow whose pin holds, then the approved flows whose pin of one of those holds, each after
/// the flows it pins; a flow under review, or whose pin no longer holds, goes back to review.
#[test]
fn save_reacknowledges_the_flows_that_pin_the_command() {
    let world = world();
    canvas(&world);
    let command_id = command_of(&world, SLACK);
    const DIGEST: &str = "c1a2b3c4-0000-4000-8000-0000000000f";
    let flow = |n: u8| format!("{DIGEST}{n}");
    {
        let mut held = world.borrow_mut();
        held.dependents.insert(
            command_id.clone(),
            vec![
                // The weekly report pins the command and the morning flow, which pins it too.
                dependent(&flow(1), true, Some(true)),
                dependent(&flow(2), true, Some(true)),
                dependent(&flow(3), false, Some(true)),
                dependent(&flow(4), true, Some(false)),
                dependent(&flow(5), true, None),
            ],
        );
        held.dependents
            .insert(flow(2), vec![dependent(&flow(1), true, Some(true))]);
        held.dependents
            .insert(flow(1), vec![dependent(&flow(6), true, Some(true))]);
    }
    let mut app = editing(&world, SLACK);
    app.dispatch(edit_act(WindowAction::SchedulesEditDay { day: 6 }))
        .unwrap();
    save(&mut app, SLACK);
    let named: Vec<String> = sent(&world)
        .0
        .reacknowledge
        .into_iter()
        .map(|Reacknowledgment { command_id }| command_id)
        .collect();
    assert_eq!(named, [flow(2), flow(1), flow(6)]);
}

/// Each refusal shows as a line in the panel, which stays open with its controls, in the core's
/// words for what an edit can meet and the runtime's for the rest; file_changed offers Review,
/// which opens the decision window at the command's page. The window's own refusal line stays
/// empty, and a refusal at the challenge shows the same way.
#[test]
fn each_refusal_shows_in_the_panel() {
    let schedule = |reason: &str| {
        let mut refusal = support::refusal(
            "schedule_refused",
            "The schedule decision doesn\u{2019}t satisfy the rules for this schedule.",
        );
        refusal.details.insert("reason".to_owned(), json!(reason));
        refusal
    };
    let cases = [
        (
            schedule("file_changed"),
            strings::SCHEDULE_EDIT_FILE_CHANGED.to_owned(),
            true,
        ),
        (
            schedule("approval_differs"),
            strings::SCHEDULE_EDIT_APPROVAL_DIFFERS.to_owned(),
            false,
        ),
        (
            schedule("generation_not_current"),
            strings::SCHEDULE_EDIT_NOT_APPROVED.to_owned(),
            false,
        ),
        (
            schedule("policy_not_allow_scoped"),
            strings::SCHEDULE_EDIT_TOUCH_ID_RUNS.to_owned(),
            false,
        ),
        (
            schedule("scope_does_not_cover"),
            strings::SCHEDULE_EDIT_SCOPE.to_owned(),
            false,
        ),
        (
            schedule("state_mismatch"),
            strings::SCHEDULE_EDIT_SCHEDULE_CHANGED.to_owned(),
            false,
        ),
        (
            schedule("flow_not_unattended"),
            strings::SCHEDULE_EDIT_FLOW_ATTENDED.to_owned(),
            false,
        ),
        (
            schedule("service_only"),
            "The schedule decision doesn\u{2019}t satisfy the rules for this schedule.".to_owned(),
            false,
        ),
        (
            support::refusal("examples_failing", "Saved examples failed."),
            strings::SCHEDULE_EDIT_EXAMPLES_FAILING.to_owned(),
            false,
        ),
        (
            support::refusal("revision_conflict", "The file changed."),
            strings::SCHEDULE_EDIT_REVISION_CONFLICT.to_owned(),
            false,
        ),
        (
            support::refusal(
                "reacknowledgment_refused",
                "Morning flow failed its examples.",
            ),
            format!(
                "{}Morning flow failed its examples.",
                strings::SCHEDULE_EDIT_FLOW_NOT_CARRIED
            ),
            false,
        ),
        (
            support::refusal("invalid_params", "The schedule already has this timing."),
            "The schedule already has this timing.".to_owned(),
            false,
        ),
    ];
    for at_challenge in [false, true] {
        for (refusal, sentence, review) in &cases {
            let world = world();
            canvas(&world);
            let command_id = command_of(&world, SLACK);
            let mut app = editing(&world, SLACK);
            app.dispatch(edit_act(WindowAction::SchedulesEditDay { day: 6 }))
                .unwrap();
            if at_challenge {
                world.borrow_mut().challenge_refusal = Some(refusal.clone());
                app.dispatch(editor(&app, SLACK).save.action).unwrap();
            } else {
                world.borrow_mut().channel_refusal = Some(refusal.clone());
                save(&mut app, SLACK);
            }
            let panel = editor(&app, SLACK);
            assert_eq!(
                panel.refusal.as_deref(),
                Some(sentence.as_str()),
                "{}",
                refusal.code
            );
            assert_eq!(panel.review.is_some(), *review, "{}", refusal.code);
            if let Some(button) = panel.review {
                assert_eq!(button.label, "Review");
                assert_eq!(
                    button.action,
                    Action::OpenDecisions {
                        page: Some(DecisionPage::Command {
                            command_id: command_id.clone()
                        })
                    }
                );
            }
            assert!(panel.days[6].selected, "the controls stay as they were");
            assert!(!panel.save.off, "Save can go again");
            assert_eq!(app.state().schedules_window.clone().unwrap().refusal, None);
            let mut found = Vec::new();
            support::straight_apostrophes(&json!(sentence), &mut found);
            assert!(found.is_empty(), "{found:?}");

            // The next Save clears the line.
            world.borrow_mut().channel_refusal = None;
            world.borrow_mut().challenge_refusal = None;
            app.dispatch(editor(&app, SLACK).save.action).unwrap();
            assert_eq!(editor(&app, SLACK).refusal, None);
        }
    }
}

/// After a revision conflict the panel saves against the file the window read again.
#[test]
fn a_revision_conflict_saves_against_the_file_read_again() {
    let world = world();
    canvas(&world);
    let command_id = command_of(&world, SLACK);
    let mut app = editing(&world, SLACK);
    app.dispatch(edit_act(WindowAction::SchedulesEditDay { day: 6 }))
        .unwrap();
    const NEWER: &str = "sha256:1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b";
    {
        let mut held = world.borrow_mut();
        held.channel_refusal = Some(support::refusal("revision_conflict", "The file changed."));
        for entry in &mut held.commands {
            if entry.core.id.as_deref() == Some(command_id.as_str()) {
                entry.core.full_file_revision = Some(NEWER.to_owned());
            }
        }
    }
    save(&mut app, SLACK);
    world.borrow_mut().channel_refusal = None;
    world.borrow_mut().decisions.clear();
    save(&mut app, SLACK);
    assert_eq!(sent(&world).0.expected_revision, NEWER);
}

/// A cancelled Touch ID sends nothing and leaves the panel as it was; a failed one says so in
/// the panel.
#[test]
fn a_cancelled_or_failed_touch_id_sends_nothing() {
    let world = world();
    canvas(&world);
    let mut app = editing(&world, SLACK);
    app.dispatch(edit_act(WindowAction::SchedulesEditDay { day: 6 }))
        .unwrap();
    app.dispatch(editor(&app, SLACK).save.action).unwrap();
    assert!(editor(&app, SLACK).save.off, "off while the dialog is up");
    let token = support::ask(&app);
    app.dispatch(Action::PresenceCancelled { token }).unwrap();
    let panel = editor(&app, SLACK);
    assert_eq!(panel.refusal, None);
    assert!(!panel.save.off);

    app.dispatch(panel.save.action).unwrap();
    let token = support::ask(&app);
    app.dispatch(Action::PresenceFailed { token }).unwrap();
    assert_eq!(
        editor(&app, SLACK).refusal.as_deref(),
        Some(strings::PRESENCE_FAILED)
    );
    assert!(decisions(&world).is_empty());
}

/// With the Mac's zone unknown, an interval made into a kind that names a zone makes no timing,
/// so Save stays off; with it known, the timing takes it.
#[test]
fn an_interval_takes_the_macs_zone() {
    for (zone, off) in [(None, true), (Some("America/New_York"), false)] {
        let world = world();
        canvas(&world);
        let mut app = support::core_in_zone(&world, zone);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(act(WindowAction::OpenSchedulesWindow))
            .unwrap();
        app.dispatch(row(&app, CACHES).edit.unwrap().action.unwrap())
            .unwrap();
        app.dispatch(edit_act(WindowAction::SchedulesEditKind {
            kind: ScheduleEditKind::Daily,
        }))
        .unwrap();
        assert_eq!(editor(&app, CACHES).save.off, off, "{zone:?}");
        if !off {
            save(&mut app, CACHES);
            assert_eq!(
                sent(&world).0.timing,
                timing(
                    json!({"kind": "daily", "times": ["09:00"], "time_zone": "America/New_York"})
                )
            );
        }
    }
}
