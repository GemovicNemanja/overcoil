//! The Full Disk Access guidance (decision 0008): System Settings opened at Full Disk Access only
//! when the person asks, from setup's permissions step or a notification's link, with the panel
//! to drag Overcoil into the pane's list, up from opening the pane until the grant lands or the
//! person closes it. Nothing here opens System Settings or shows a panel: the shell performs the
//! effect and draws the state.

use crate::support;

use overcoil_app::core::{Action, DiskAccessHelperView, Effect, SettingsPane, strings};
use overcoil_protocol::ops::FullDiskAccess;
use support::{core, shared};

/// A notification's link for a missing grant opens System Settings at Full Disk Access with the
/// panel, as setup's Open System Settings does; nothing opens before the person follows it.
#[test]
fn the_missing_grants_link_opens_the_pane_with_the_panel_only_when_followed() {
    let world = shared();
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Missing;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(
        app.state().effects.is_empty(),
        "nothing opens System Settings until the person asks"
    );
    assert_eq!(app.state().disk_access_helper, None);
    assert_eq!(app.state().setup, None);

    app.dispatch(Action::OpenItem {
        url: "overcoil://item/full-disk-access".to_owned(),
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::OpenSystemSettings {
            pane: SettingsPane::FullDiskAccess
        }]
    );
    assert!(
        app.state().disk_access_helper.is_some(),
        "the link's pane comes with the panel to drag Overcoil in, as setup's does"
    );
    assert_eq!(app.state().setup, None, "setup stays closed");
}

/// Once the grant is on, the link opens the pane alone.
#[test]
fn with_the_grant_on_the_link_opens_the_pane_alone() {
    let world = shared();
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Granted;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::OpenItem {
        url: "overcoil://item/full-disk-access".to_owned(),
    })
    .unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::OpenSystemSettings {
            pane: SettingsPane::FullDiskAccess
        }]
    );
    assert_eq!(app.state().disk_access_helper, None);
}

#[cfg(test)]
fn open_pane() -> Action {
    Action::OpenSystemSettings {
        pane: SettingsPane::FullDiskAccess,
    }
}

#[test]
fn opening_the_pane_puts_up_the_panel_until_the_grant_lands() {
    let world = shared();
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Missing;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    assert_eq!(
        app.state().disk_access_helper,
        None,
        "nothing shows unasked"
    );

    app.dispatch(open_pane()).unwrap();
    assert_eq!(
        app.state().effects,
        vec![Effect::OpenSystemSettings {
            pane: SettingsPane::FullDiskAccess
        }]
    );
    let helper = app
        .state()
        .disk_access_helper
        .clone()
        .expect("the panel is up");
    assert_eq!(
        helper,
        DiskAccessHelperView {
            title: strings::DISK_ACCESS_HELPER_TITLE.to_owned(),
            line: strings::DISK_ACCESS_HELPER_LINE.to_owned(),
            item_label: strings::WORDMARK.to_owned(),
            close_label: strings::CLOSE.to_owned(),
            close: Action::CloseDiskAccessHelper,
        }
    );

    // The timer's refresh keeps it up while the grant is still off.
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(app.state().disk_access_helper.is_some());

    // The helper's check reports the grant: the panel goes by itself.
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Granted;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().disk_access_helper, None);

    // Switched off later, it doesn't come back by itself.
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Missing;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().disk_access_helper, None);
}

#[test]
fn the_close_button_closes_the_panel_and_nothing_else() {
    let world = shared();
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Unknown;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    // A check that couldn't be made isn't a grant, so the panel comes up.
    app.dispatch(open_pane()).unwrap();
    let helper = app
        .state()
        .disk_access_helper
        .clone()
        .expect("the panel is up");

    app.dispatch(helper.close).unwrap();
    assert_eq!(app.state().disk_access_helper, None);
    assert!(app.state().effects.is_empty(), "closing opens nothing");
    // Closing it again is harmless.
    app.dispatch(Action::CloseDiskAccessHelper).unwrap();
    assert_eq!(app.state().disk_access_helper, None);
}

/// The panel to drag Overcoil into the Full Disk Access list, beside System Settings.
#[test]
fn screen_sample_disk_access_helper() {
    let world = shared();
    world.borrow_mut().runtime.full_disk_access = FullDiskAccess::Missing;
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(open_pane()).unwrap();
    assert!(app.state().disk_access_helper.is_some());
    support::record_screen("disk-access-helper", &app);
}
