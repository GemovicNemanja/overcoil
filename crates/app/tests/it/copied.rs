//! A copy control's feedback: the control a press copied from says "Copied" for two seconds by
//! the core's clock, then reads as before. The core asks the shell to send `CopiedEnded` once the
//! time has passed; the clock here is moved by hand, so no test waits.

use crate::support;
use crate::waits::helpers::hand_clock;
use crate::windows::helpers::{act, connection, world};

use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_app::core::{Action, Effect, RaycastFolderView, WindowAction, strings};
use support::Core;

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A core over the example world, Raycast connected, on a clock moved by hand, with the example
    /// run's result and the Connections window open.
    pub fn opened() -> (Core, std::sync::Arc<AtomicI64>) {
        let world = world();
        let run_id = world.borrow().runs.keys().next().unwrap().clone();
        let (clock, now) = hand_clock();
        let mut app = support::core_with_clock(&world, clock);
        app.dispatch(Action::Refresh).unwrap();
        app.dispatch(act(WindowAction::OpenResult { run_id }))
            .unwrap();
        app.dispatch(act(WindowAction::OpenConnectionsWindow))
            .unwrap();
        (app, now)
    }

    /// Copy details as the footer draws it: its label and whether it says "Copied".
    pub fn details(app: &Core) -> (String, bool) {
        let window = app.state().result_window.clone().unwrap();
        (window.copy_details.label, window.copy_details_copied)
    }

    pub fn raycast_folder(app: &Core) -> RaycastFolderView {
        connection(app, "Raycast").folder.expect("Raycast's folder")
    }

    pub fn request(app: &Core) -> u64 {
        app.state()
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::CopyText { request, .. } => *request,
                _ => None,
            })
            .expect("copy control requested a pasteboard answer")
    }

    pub fn accepted(app: &mut Core) {
        app.dispatch(Action::CopyFinished {
            request: request(app),
            written: true,
        })
        .unwrap();
    }

    pub fn copied_text(app: &Core) -> Option<String> {
        app.state().effects.iter().find_map(|effect| match effect {
            Effect::CopyText { text, .. } => Some(text.clone()),
            _ => None,
        })
    }
}
use helpers::{accepted, copied_text, details, opened, raycast_folder, request};

/// Copy details copies, then says "Copied" with its check until two seconds have passed on the
/// core's clock, and asks the shell to read again then; the answer before that changes nothing,
/// and once the time has passed the button reads as before, even on the timer's read.
#[test]
fn copy_details_says_copied_for_two_seconds() {
    let (mut app, now) = opened();
    assert_eq!(
        details(&app),
        (strings::RESULT_COPY_DETAILS.to_owned(), false)
    );

    let press = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .copy_details
        .action;
    app.dispatch(press).unwrap();
    assert!(
        copied_text(&app).is_some(),
        "the shell received the details"
    );
    assert!(!details(&app).1);
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RaiseWindow { .. } | Effect::CloseMenu))
    );
    accepted(&mut app);
    assert_eq!(
        app.state().effects.last(),
        Some(&Effect::EndCopiedAfter { ms: 2000 })
    );
    assert!(
        !app.state()
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RaiseWindow { .. } | Effect::CloseMenu)),
        "copying raises and closes nothing"
    );
    assert_eq!(details(&app), (strings::COPIED.to_owned(), true));

    // A millisecond short of two seconds it still says so, and an early answer leaves it.
    now.fetch_add(1999, Ordering::SeqCst);
    app.dispatch(Action::CopiedEnded).unwrap();
    assert_eq!(details(&app), (strings::COPIED.to_owned(), true));
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(details(&app), (strings::COPIED.to_owned(), true));

    // At two seconds the shell's answer ends it, asking for nothing more.
    now.fetch_add(1, Ordering::SeqCst);
    app.dispatch(Action::CopiedEnded).unwrap();
    assert_eq!(
        details(&app),
        (strings::RESULT_COPY_DETAILS.to_owned(), false)
    );
    assert!(app.state().effects.is_empty());
}

/// The time is the core's: a read after two seconds shows the button as before even when the
/// shell's answer hasn't come.
#[test]
fn the_word_ends_with_its_time_whatever_reads_next() {
    let (mut app, now) = opened();
    let press = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .copy_details
        .action;
    app.dispatch(press).unwrap();
    accepted(&mut app);
    now.fetch_add(2000, Ordering::SeqCst);
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(
        details(&app),
        (strings::RESULT_COPY_DETAILS.to_owned(), false)
    );
}

/// Copy path, an icon button, copies the folder's whole path and its label, which the shell
/// shows as its tooltip, says "Copied"; a press on another control moves the word there, and the
/// first press's answer leaves the second's showing until its own time has passed.
#[test]
fn a_later_copy_takes_the_word_until_its_own_time_ends() {
    let (mut app, now) = opened();
    let folder = raycast_folder(&app);
    assert_eq!(folder.copy_label, strings::RAYCAST_FOLDER_COPY);
    assert!(!folder.copied);

    app.dispatch(folder.copy).unwrap();
    assert_eq!(
        copied_text(&app).as_deref(),
        Some("/tmp/overcoil-fixture-support/exports/raycast")
    );
    accepted(&mut app);
    let folder = raycast_folder(&app);
    assert_eq!(folder.copy_label, strings::COPIED);
    assert!(folder.copied);
    assert_eq!(
        details(&app),
        (strings::RESULT_COPY_DETAILS.to_owned(), false)
    );

    // Copy details a second and a half later: only it says "Copied" now.
    now.fetch_add(1500, Ordering::SeqCst);
    let press = app
        .state()
        .result_window
        .clone()
        .unwrap()
        .copy_details
        .action;
    app.dispatch(press).unwrap();
    accepted(&mut app);
    assert!(!raycast_folder(&app).copied);
    assert_eq!(
        raycast_folder(&app).copy_label,
        strings::RAYCAST_FOLDER_COPY
    );
    assert_eq!(details(&app), (strings::COPIED.to_owned(), true));

    // Copy path's answer, at its two seconds, leaves Copy details saying it.
    now.fetch_add(500, Ordering::SeqCst);
    app.dispatch(Action::CopiedEnded).unwrap();
    assert_eq!(details(&app), (strings::COPIED.to_owned(), true));

    // Copy details' own answer ends it.
    now.fetch_add(1500, Ordering::SeqCst);
    app.dispatch(Action::CopiedEnded).unwrap();
    assert_eq!(
        details(&app),
        (strings::RESULT_COPY_DETAILS.to_owned(), false)
    );
    assert!(!raycast_folder(&app).copied);
}

/// The shell's answer is no press of the person's: it keeps the notice their last action left.
#[test]
fn the_answer_keeps_the_notice() {
    let (mut app, _) = opened();
    app.dispatch(act(WindowAction::CloseResult)).unwrap();
    let refused = app.dispatch(act(WindowAction::CopyResultDetails));
    assert!(refused.is_err(), "no result is open");
    let notice = app.state().notice.clone();
    assert!(notice.is_some());
    app.dispatch(Action::CopiedEnded).unwrap();
    assert_eq!(app.state().notice, notice);
}

#[test]
fn a_refused_write_and_late_or_repeated_answers_cannot_claim_a_copy() {
    let (mut app, _) = opened();
    let copy = act(WindowAction::CopyResultDetails);
    app.dispatch(copy.clone()).unwrap();
    let first = request(&app);
    app.dispatch(copy).unwrap();
    let latest = request(&app);
    assert_ne!(first, latest);
    for (request, written) in [(first, true), (latest, false), (latest, true)] {
        app.dispatch(Action::CopyFinished { request, written })
            .unwrap();
        assert!(!details(&app).1);
        assert!(app.state().effects.is_empty());
    }
}
