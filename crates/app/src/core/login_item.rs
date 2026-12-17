//! The app's own login item (decision 0015): the core asks the shell, once since the app opened,
//! what macOS reports for it, and keeps it in step with the settings file's
//! `menu_bar.open_at_login` (`spec/storage/settings-file.md`): when the file and the item
//! disagree, at start and whenever a `runtime.status` read brings a changed file, the core asks
//! the shell to register or unregister the item, and reads what macOS says afterwards.

use crate::client::ProtocolClient;

use super::state::{BackgroundStatus, Effect};
use super::{AppCore, ApprovalChannel};

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Asks the shell, once since the app opened, what macOS reports for the app's own login
    /// item. A copy outside the installed locations never asks, so it never registers or
    /// unregisters the item either (`placement`).
    pub(crate) fn ask_app_login_item_once(&mut self) {
        if !self.model.placement.is_installed() {
            return;
        }
        if !self.model.app_login_item_asked {
            self.model.app_login_item_asked = true;
            self.model.effects.push(Effect::CheckAppLoginItem);
        }
    }

    /// What macOS reports for the app's own login item, and whether it refused a registration.
    pub(crate) fn app_login_item_checked(&mut self, status: BackgroundStatus, refused: bool) {
        self.model.app_login_item = Some(status);
        self.model.app_login_item_refused = refused;
        self.follow_open_at_login();
    }

    /// Asks the shell to register or unregister the app's login item when the settings file's
    /// `menu_bar.open_at_login` and what macOS last reported disagree. Nothing is asked before
    /// both are known, for a status macOS couldn't name, or a second time for the same value
    /// of the file, so a refused registration isn't repeated until the file changes.
    pub(crate) fn follow_open_at_login(&mut self) {
        if !self.model.placement.is_installed() {
            return;
        }
        let Some(wanted) = self
            .model
            .runtime
            .as_ref()
            .map(|runtime| runtime.settings.menu_bar.open_at_login)
        else {
            return;
        };
        let registered = match self.model.app_login_item {
            // The person switched it off in Login Items: it stays registered, and only they can
            // switch it back on.
            Some(BackgroundStatus::Enabled | BackgroundStatus::RequiresApproval) => true,
            Some(BackgroundStatus::NotRegistered | BackgroundStatus::NotFound) => false,
            Some(BackgroundStatus::Unknown) | None => return,
        };
        if registered == wanted {
            self.model.app_login_item_wanted = Some(wanted);
            return;
        }
        if self.model.app_login_item_wanted == Some(wanted) {
            return;
        }
        self.model.app_login_item_wanted = Some(wanted);
        self.model.effects.push(if wanted {
            Effect::RegisterAppLoginItem
        } else {
            Effect::UnregisterAppLoginItem
        });
    }
}
