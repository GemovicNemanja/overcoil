//! The app's own login item following the settings file's `menu_bar.open_at_login`
//! (`spec/storage/settings-file.md`; decision 0015) over the fakes: at start, once the runtime's
//! status and macOS's answer are both read, the core asks the shell to register or unregister the
//! item when they disagree; a changed file read at the timer's refresh asks again; an item already
//! in step, a status macOS couldn't name and a refused registration ask for nothing more. Nothing
//! here reaches ServiceManagement; the shell performs the effects.

use crate::support;

use overcoil_app::core::{Action, BackgroundStatus, Effect};
use support::{Core, core, shared};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A core whose first refresh read the runtime with the file's `open_at_login` as given.
    pub fn started(open_at_login: bool) -> (std::rc::Rc<std::cell::RefCell<support::World>>, Core) {
        let world = shared();
        world.borrow_mut().runtime.settings.menu_bar.open_at_login = open_at_login;
        let mut app = core(&world);
        app.dispatch(Action::Refresh).unwrap();
        assert_eq!(app.state().effects, [Effect::CheckAppLoginItem]);
        (world, app)
    }

    /// macOS's answer for the item, as the shell reports it.
    pub fn checked(app: &mut Core, status: BackgroundStatus, refused: bool) {
        app.dispatch(Action::AppLoginItemChecked { status, refused })
            .unwrap();
    }
}

use helpers::*;

/// At start, an item out of step with the file is registered or unregistered once, and an item
/// that macOS then reports in step asks for nothing.
#[test]
fn at_start_the_item_is_brought_in_step_with_the_file() {
    for status in [BackgroundStatus::NotRegistered, BackgroundStatus::NotFound] {
        let (_world, mut app) = started(true);
        checked(&mut app, status, false);
        assert_eq!(
            app.state().effects,
            [Effect::RegisterAppLoginItem],
            "{status:?}"
        );
        checked(&mut app, BackgroundStatus::Enabled, false);
        assert!(app.state().effects.is_empty());
    }

    let (_world, mut app) = started(false);
    checked(&mut app, BackgroundStatus::Enabled, false);
    assert_eq!(app.state().effects, [Effect::UnregisterAppLoginItem]);
    checked(&mut app, BackgroundStatus::NotRegistered, false);
    assert!(app.state().effects.is_empty());
}

/// An item already in step asks for nothing, nor does one switched off in Login Items while the
/// file wants it, which only the person can switch back on, nor a status macOS couldn't name.
#[test]
fn an_item_already_in_step_asks_for_nothing() {
    for (open_at_login, status) in [
        (true, BackgroundStatus::Enabled),
        (true, BackgroundStatus::RequiresApproval),
        (false, BackgroundStatus::NotRegistered),
        (false, BackgroundStatus::NotFound),
        (true, BackgroundStatus::Unknown),
        (false, BackgroundStatus::Unknown),
    ] {
        let (_world, mut app) = started(open_at_login);
        checked(&mut app, status, false);
        assert!(app.state().effects.is_empty(), "{open_at_login} {status:?}");
        app.dispatch(Action::RefreshPending).unwrap();
        assert!(app.state().effects.is_empty(), "{open_at_login} {status:?}");
    }
}

/// A file changed to the other value, read at the timer's refresh, asks once for the step that
/// follows it, either way.
#[test]
fn a_changed_file_brings_the_item_in_step_again() {
    let (world, mut app) = started(true);
    checked(&mut app, BackgroundStatus::Enabled, false);
    assert!(app.state().effects.is_empty());

    world.borrow_mut().runtime.settings.menu_bar.open_at_login = false;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().effects, [Effect::UnregisterAppLoginItem]);
    checked(&mut app, BackgroundStatus::NotRegistered, false);
    assert!(app.state().effects.is_empty());
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(app.state().effects.is_empty(), "in step, nothing more");

    world.borrow_mut().runtime.settings.menu_bar.open_at_login = true;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().effects, [Effect::RegisterAppLoginItem]);
}

/// A registration macOS refused isn't asked for again until the file changes.
#[test]
fn a_refused_registration_is_not_repeated() {
    let (world, mut app) = started(true);
    checked(&mut app, BackgroundStatus::NotRegistered, false);
    assert_eq!(app.state().effects, [Effect::RegisterAppLoginItem]);
    checked(&mut app, BackgroundStatus::NotRegistered, true);
    assert!(app.state().effects.is_empty());
    for _ in 0..3 {
        app.dispatch(Action::RefreshPending).unwrap();
        assert!(app.state().effects.is_empty());
    }

    world.borrow_mut().runtime.settings.menu_bar.open_at_login = false;
    app.dispatch(Action::RefreshPending).unwrap();
    assert!(
        app.state().effects.is_empty(),
        "the file and the item agree"
    );
    world.borrow_mut().runtime.settings.menu_bar.open_at_login = true;
    app.dispatch(Action::RefreshPending).unwrap();
    assert_eq!(app.state().effects, [Effect::RegisterAppLoginItem]);
}

/// Without the runtime's status the file is unknown, so nothing is asked.
#[test]
fn without_the_runtime_nothing_is_asked() {
    let world = shared();
    world.borrow_mut().transport_down = true;
    let mut app = core(&world);
    let _ = app.dispatch(Action::Refresh);
    checked(&mut app, BackgroundStatus::NotRegistered, false);
    assert!(app.state().effects.is_empty());
}
