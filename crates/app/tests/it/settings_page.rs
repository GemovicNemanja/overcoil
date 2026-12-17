//! The decision window's page of safety values the settings file asks for
//! (`spec/design/core-screens.md`, other pages; `spec/policy/decisions.md`, safety values the
//! settings file asks for): it opens by itself, names each change's scope, key, values and
//! direction with what the key does, says when a change reaches commands not yet written or
//! removes what can't come back, approves the page with one Touch ID bound to it, and declines it
//! with none and no note. A runtime that doesn't serve `settings.pending` shows no page.

use crate::decision_window::helpers::{
    decisions, no_straight_apostrophes, page_of, presence, refreshed,
};
use crate::support;

use overcoil_app::core::{
    Action, Decision, DecisionBody, DecisionPage, SettingsDecision, WaitingIcon, strings,
};
use overcoil_protocol::decisions::{
    PendingSetting, SettingDirection, SettingScope, SettingsAnswer, SettingsPage,
};
use serde_json::json;
use support::shared;

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PAGE: &str = "set_01j8x3n1b3c5d7e9f1g3h5j7k9";

    /// A page of two changes: a looser approval key everywhere, and a stricter retention key,
    /// which deletes kept data, for one client.
    pub fn page() -> SettingsPage {
        SettingsPage {
            page_id: PAGE.to_owned(),
            read: 3,
            read_at: "2026-09-15T07:58:00.000Z".to_owned(),
            changes: vec![
                PendingSetting {
                    key: "approval.needed_when.secret".to_owned(),
                    scope: SettingScope::Global,
                    in_force: json!(true),
                    asked: json!(false),
                    direction: SettingDirection::Looser,
                    reaches_new_commands: true,
                },
                PendingSetting {
                    key: "retention.run_payload_age_days".to_owned(),
                    scope: SettingScope::Command {
                        name: "8730cfc7-f70a-4e48-b37f-bff7d321c5e0".to_owned(),
                    },
                    in_force: json!(30),
                    asked: json!(7),
                    direction: SettingDirection::Stricter,
                    reaches_new_commands: false,
                },
            ],
        }
    }
}

use helpers::*;

/// A folder's and a client's changes are rows like any other: a new folder's path goes from
/// none, and disconnecting a client is stricter and says it can't come back from the file.
#[test]
fn a_folder_and_a_client_change_read_as_rows() {
    let world = shared();
    world.borrow_mut().settings_pages = vec![SettingsPage {
        changes: vec![
            PendingSetting {
                key: "path".to_owned(),
                scope: SettingScope::Folder {
                    name: "Automation".to_owned(),
                },
                in_force: serde_json::Value::Null,
                asked: json!("~/automation"),
                direction: SettingDirection::Looser,
                reaches_new_commands: false,
            },
            PendingSetting {
                key: "connected".to_owned(),
                scope: SettingScope::Client {
                    name: "codex".to_owned(),
                },
                in_force: json!(true),
                asked: json!(false),
                direction: SettingDirection::Stricter,
                reaches_new_commands: false,
            },
        ],
        ..page()
    }];
    let app = refreshed(&world);
    let page_view = page_of(&app);
    let DecisionBody::Settings { settings } = &page_view.body else {
        panic!("a settings page");
    };
    let folder = &settings.rows[0];
    assert_eq!(folder.scope, strings::settings_for_folder("Automation"));
    assert_eq!(
        folder.from_to,
        strings::settings_from_to(strings::SETTINGS_NONE, "~/automation")
    );
    assert_eq!(folder.badge, strings::SETTINGS_LOOSER);
    assert_eq!(folder.warning, None);
    let client = &settings.rows[1];
    assert_eq!(client.key, "connected");
    assert_eq!(client.badge, strings::SETTINGS_STRICTER);
    assert_eq!(client.warning.as_deref(), Some(strings::SETTINGS_REMOVES));
    no_straight_apostrophes(&app);
}

/// The page opens by itself and says what each change is, its scope, key, the values in force
/// and asked for with the direction, what the key does and what it reaches beyond it.
#[test]
fn a_settings_page_says_what_each_change_does() {
    let world = shared();
    world.borrow_mut().settings_pages = vec![page()];
    let app = refreshed(&world);
    let page_view = page_of(&app);
    assert_eq!(
        page_view.key,
        DecisionPage::Settings {
            page_id: PAGE.to_owned()
        }
    );
    assert_eq!(page_view.title, strings::settings_title(2));
    assert_eq!(page_view.title, "Change 2 safety settings?");
    let DecisionBody::Settings { settings } = &page_view.body else {
        panic!("a settings page");
    };
    assert_eq!(settings.line, strings::SETTINGS_LINE);
    assert_eq!(settings.changes_label, strings::SETTINGS_CHANGES);
    let looser = &settings.rows[0];
    assert_eq!(looser.scope, strings::SETTINGS_EVERYWHERE);
    assert_eq!(looser.key, "approval.needed_when.secret");
    assert_eq!(looser.from_to, strings::settings_from_to("true", "false"));
    assert_eq!(
        (looser.badge.as_str(), looser.looser),
        (strings::SETTINGS_LOOSER, true)
    );
    let catalogue = overcoil_protocol::settings::catalogue();
    assert_eq!(
        looser.what.as_deref(),
        Some(
            catalogue
                .key("approval.needed_when.secret")
                .unwrap()
                .comment
                .what
                .as_str()
        )
    );
    assert_eq!(
        looser.warning.as_deref(),
        Some(strings::SETTINGS_REACHES_NEW)
    );
    let stricter = &settings.rows[1];
    // A command is named by its title.
    assert_eq!(stricter.scope, strings::settings_for("Print a message"));
    assert_eq!(
        (stricter.badge.as_str(), stricter.looser),
        (strings::SETTINGS_STRICTER, false)
    );
    assert_eq!(stricter.warning.as_deref(), Some(strings::SETTINGS_REMOVES));
    assert_eq!(page_view.footer, strings::SETTINGS_FOOTER);
    assert_eq!(page_view.dismiss.label, strings::DECLINE);
    let decide = page_view.decide.unwrap();
    assert_eq!(
        (decide.label.as_str(), decide.touch_id),
        ("Change settings", true)
    );
    let rows = app.state().menu.clone().expect("the menu shows").needs_you;
    let row = rows
        .iter()
        .find(|row| matches!(row.page, DecisionPage::Settings { .. }))
        .expect("a Needs you row");
    assert_eq!(row.icon, WaitingIcon::Request);
    assert_eq!(row.words, strings::SETTINGS_ASKED);
    no_straight_apostrophes(&app);
}

/// Approving takes one Touch ID bound to the page: the challenge names it, and the decision
/// carries the assertion. Nothing is sent before the person's touch.
#[test]
fn approving_a_settings_page_takes_touch_id() {
    let world = shared();
    world.borrow_mut().settings_pages = vec![page()];
    let mut app = refreshed(&world);
    app.dispatch(Action::Decide).unwrap();
    let approve = Decision::Settings(SettingsDecision {
        page_id: PAGE.to_owned(),
        answer: SettingsAnswer::Approve,
    });
    assert_eq!(world.borrow().challenges.last(), Some(&approve));
    assert!(
        decisions(&world).is_empty(),
        "nothing goes before the touch"
    );
    app.dispatch(Action::ConfirmPresence {
        presence: presence(),
        token: support::ask(&app),
    })
    .unwrap();
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert_eq!(sent, approve);
    assert!(assertion.is_some());
    assert!(world.borrow().settings_pages.is_empty());
}

/// Decline sends the page's decline at once, with no Touch ID and no note.
#[test]
fn declining_a_settings_page_needs_no_touch_id() {
    let world = shared();
    world.borrow_mut().settings_pages = vec![page()];
    let mut app = refreshed(&world);
    app.dispatch(Action::DismissDecision).unwrap();
    assert!(world.borrow().challenges.is_empty());
    let (sent, assertion) = world.borrow().decisions.last().cloned().unwrap();
    assert_eq!(
        sent,
        Decision::Settings(SettingsDecision {
            page_id: PAGE.to_owned(),
            answer: SettingsAnswer::Decline,
        })
    );
    assert_eq!(assertion, None);
}

/// A runtime that doesn't serve `settings.pending` shows no settings page, and the window reads
/// everything else as before.
#[test]
fn a_runtime_without_settings_pages_shows_none() {
    let world = shared();
    {
        let mut world = world.borrow_mut();
        world.settings_pages = vec![page()];
        world.unserved.insert("settings.pending".to_owned());
    }
    let app = refreshed(&world);
    assert!(app.state().decision_window.is_none());
}
