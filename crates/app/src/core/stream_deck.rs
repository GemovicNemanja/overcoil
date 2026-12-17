//! Connecting Stream Deck (`spec/export/stream-deck.md`, connecting and installing): setup's
//! Stream Deck card, shown while the Stream Deck app is on this Mac; its Connect, which begins the
//! plugin's enrollment for the decision window's Connect page to approve (`super::raycast`) and
//! then offers the plugin's installer when Stream Deck holds no plugin or another version; the
//! Connections window's line for a plugin that is missing or out of date; and setup's next step
//! once Stream Deck is connected.
//!
//! What Stream Deck holds is read by the shell (`bindings::check_stream_deck`): whether its app
//! is installed and the installed plugin's `manifest.json` version. The plugin in the app's bundle
//! is the product version followed by `.0`, so any other installed version is out of date.

use overcoil_protocol::ops::ClientKind;

use super::labels::STREAM_DECK_NAME;
use super::model::Model;
use super::raycast::STREAM_DECK;
use super::state::{
    AppWindow, DecisionPage, Effect, SetupButtonView, SetupIdeaIcon, SetupIdeaView, SetupPage,
    SetupToolCardView, StreamDeckFound, Tone,
};
use super::strings;
use super::{Action, ActionError, AppCore, ApprovalChannel, ProtocolClient};

/// The version the plugin in the app's bundle carries: the product version followed by `.0`
/// (`spec/export/stream-deck.md`, the plugin).
pub fn bundled_version() -> String {
    format!("{}.0", env!("CARGO_PKG_VERSION"))
}

/// Where the plugin in Stream Deck stands against the bundle's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Plugin {
    Missing,
    OutOfDate,
    Current,
}

/// What Stream Deck holds, as the shell last read it; none before it has.
fn found(model: &Model) -> Option<&StreamDeckFound> {
    model.stream_deck.as_ref()
}

/// The plugin in Stream Deck, by its version; none before the shell has looked.
pub(crate) fn plugin(model: &Model) -> Option<Plugin> {
    found(model).map(|found| match found.plugin_version.as_deref() {
        None => Plugin::Missing,
        Some(version) if version == bundled_version() => Plugin::Current,
        Some(_) => Plugin::OutOfDate,
    })
}

/// Whether the Stream Deck plugin's principal is enrolled.
pub(crate) fn connected(model: &Model) -> bool {
    super::setup::enrolled_by_name(model, STREAM_DECK_NAME)
}

/// A `stream-deck` request still waiting that the app didn't begin: the plugin's own, approved
/// by its pairing code, which holds the name.
fn plugins_request(model: &Model) -> Option<String> {
    let began = model
        .setup_stream_deck
        .as_ref()
        .map(|begun| begun.enrollment_id.as_str());
    model
        .enrollment_requests
        .iter()
        .flatten()
        .find(|request| {
            request.name == STREAM_DECK_NAME
                && request.kind == ClientKind::StreamDeck
                && Some(request.enrollment_id.as_str()) != began
                && !super::setup::set_up_began(model).any(|begun| begun == request.enrollment_id)
        })
        .map(|request| request.enrollment_id.clone())
}

fn card_button(label: &str, touch_id: bool, action: Action) -> SetupButtonView {
    SetupButtonView {
        label: label.to_owned(),
        touch_id,
        enabled: true,
        action,
    }
}

/// The plugin's line and its button when it is missing or out of date: (line, button label).
pub(crate) fn plugin_offer(model: &Model) -> Option<(&'static str, &'static str)> {
    match plugin(model)? {
        Plugin::Missing => Some((
            strings::STREAM_DECK_PLUGIN_NOT_INSTALLED,
            strings::STREAM_DECK_INSTALL_PLUGIN,
        )),
        Plugin::OutOfDate => Some((
            strings::STREAM_DECK_PLUGIN_OUT_OF_DATE,
            strings::STREAM_DECK_UPDATE_PLUGIN,
        )),
        Plugin::Current => None,
    }
}

/// Setup's Stream Deck card, while the Stream Deck app is on this Mac: connected, with the
/// plugin's state when it isn't the bundle's, or Connect.
pub(crate) fn card(model: &Model) -> Option<SetupToolCardView> {
    if !found(model).is_some_and(|found| found.app_installed) {
        return None;
    }
    let name = strings::CLIENT_STREAM_DECK.to_owned();
    if connected(model) {
        let (status, button) = match plugin(model) {
            Some(Plugin::Missing) => (
                strings::STREAM_DECK_CARD_NOT_INSTALLED,
                Some(card_button(
                    strings::STREAM_DECK_INSTALL_PLUGIN,
                    false,
                    Action::InstallStreamDeckPlugin,
                )),
            ),
            Some(Plugin::OutOfDate) => (
                strings::STREAM_DECK_CARD_OUT_OF_DATE,
                Some(card_button(
                    strings::STREAM_DECK_UPDATE_PLUGIN,
                    false,
                    Action::InstallStreamDeckPlugin,
                )),
            ),
            Some(Plugin::Current) | None => (strings::CLIENT_CONNECTED, None),
        };
        return Some(SetupToolCardView {
            name,
            status: status.to_owned(),
            tone: Tone::Success,
            connected: true,
            progress: None,
            detail: None,
            button,
            unchoose: None,
        });
    }
    Some(SetupToolCardView {
        name,
        status: strings::CLIENT_NOT_CONNECTED.to_owned(),
        tone: Tone::Neutral,
        connected: false,
        progress: None,
        detail: plugins_request(model).map(|_| strings::STREAM_DECK_ALREADY_ASKED.to_owned()),
        button: Some(card_button(
            strings::CONNECT,
            model
                .presence
                .asks(overcoil_protocol::presence::PresenceDecision::ConnectClient),
            Action::ConnectSetupStreamDeck,
        )),
        unchoose: None,
    })
}

/// Setup's next step once Stream Deck is connected.
pub(crate) fn idea(model: &Model) -> Option<SetupIdeaView> {
    connected(model).then(|| SetupIdeaView {
        icon: SetupIdeaIcon::StreamDeck,
        text: strings::ONBOARD_IDEA_STREAM_DECK.to_owned(),
    })
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Stream Deck's Connect on setup's card or the Connections window's row: begins the plugin's
    /// enrollment with a fresh key and its credential file and opens the decision window at the
    /// Connect page that approves exactly it with Touch ID. While the plugin's own request holds
    /// the name, it opens that request's page instead, where the person approves it by its code or
    /// declines it.
    pub(crate) fn connect_setup_stream_deck(&mut self) -> Result<(), ActionError> {
        if !self.connecting_shown()
            || connected(&self.model)
            || !found(&self.model).is_some_and(|found| found.app_installed)
        {
            return Err(ActionError::StreamDeckConnectionNotOffered);
        }
        // The page comes forward with the keyboard, over setup, even when the window was open.
        self.asked = Some(AppWindow::Decisions);
        if let Some(enrollment_id) = plugins_request(&self.model) {
            return self.open_decisions(Some(DecisionPage::Connect { enrollment_id }));
        }
        let begun = self.begin_button_client(STREAM_DECK)?;
        self.model.setup_stream_deck = Some(begun.clone());
        self.read_clients()?;
        let waiting = self
            .model
            .enrollment_requests
            .iter()
            .flatten()
            .any(|request| request.enrollment_id == begun.enrollment_id);
        if !waiting {
            return Err(ActionError::StreamDeckRequestGone);
        }
        self.open_decisions(Some(DecisionPage::Connect {
            enrollment_id: begun.enrollment_id,
        }))
    }

    /// Install plugin or Update plugin: the shell opens the bundle's installer with the Stream
    /// Deck app, which asks the person to install it, and reads what Stream Deck holds again.
    pub(crate) fn install_stream_deck_plugin(&mut self) -> Result<(), ActionError> {
        if !connected(&self.model) || plugin_offer(&self.model).is_none() {
            return Err(ActionError::StreamDeckInstallNotOffered);
        }
        self.open_stream_deck_installer();
        Ok(())
    }

    /// Asks the shell to open the plugin's installer, and follows what Stream Deck holds until
    /// it holds the bundle's plugin.
    fn open_stream_deck_installer(&mut self) {
        self.model.effects.push(Effect::OpenStreamDeckInstaller);
        self.model.stream_deck_installer_opened = true;
    }

    /// What the shell read of Stream Deck. Once it holds the bundle's plugin, an installer the app
    /// opened is done.
    pub(crate) fn stream_deck_checked(&mut self, found: StreamDeckFound) {
        self.model.stream_deck = Some(found);
        if plugin(&self.model) == Some(Plugin::Current) {
            self.model.stream_deck_installer_opened = false;
        }
    }

    /// Asks the shell what Stream Deck holds, as setup's connect step and the Connections window
    /// show it.
    pub(crate) fn check_stream_deck(&mut self) {
        self.model.effects.push(Effect::CheckStreamDeck);
    }

    /// Whether a surface that shows what Stream Deck holds is open: setup's connect step or the
    /// Connections window.
    fn stream_deck_shown(&self) -> bool {
        self.model.windows.connections_open
            || self
                .model
                .setup
                .as_ref()
                .is_some_and(|setup| setup.page == SetupPage::Connect)
    }

    /// Reads what Stream Deck holds again, on a refresh or as setup's window becomes active,
    /// while an installer the app opened hasn't yet left the bundle's plugin and a surface shows
    /// it, so the card and the row follow the person's Install in Stream Deck.
    pub(crate) fn follow_stream_deck_installer(&mut self) {
        if self.model.stream_deck_installer_opened && self.stream_deck_shown() {
            self.check_stream_deck();
        }
    }

    /// Once the plugin's enrollment setup began is approved, opens the installer when Stream
    /// Deck holds no plugin or another version, which completes Connect.
    pub(crate) fn offer_stream_deck_installer(&mut self) {
        if plugin_offer(&self.model).is_some() {
            self.open_stream_deck_installer();
        }
    }
}
