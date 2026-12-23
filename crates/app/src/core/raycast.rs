//! Connecting a button's client from setup: Raycast (`spec/protocol/principals.md`, connecting
//! Raycast in the app; decision 0012) and the Stream Deck plugin (connecting the Stream Deck
//! plugin in the app; decision 0026). No Raycast process reaches the runtime, and the plugin runs
//! the command-line tool, so Connect on the client's card begins its enrollment on the approval
//! endpoint and writes its credential file as any client writes its own; the decision window's
//! Connect page then approves that enrollment with the person's presence through
//! `decision.enroll_client`.
//!
//! The rules this module keeps:
//!
//! - **One request at a time.** A request under the client's name begun anywhere else holds the
//!   name, so the app's begin is refused with `already_exists`.
//! - **The key goes to the runtime once and to the file once.** [`ClientKey`] is drawn, sent and
//!   written within one call and dropped there; no model, state, notice or error holds it.
//! - **No file outlives its request.** Once the request no longer waits, setup removes the file
//!   unless `client.list` lists its principal enrolled (`AppCore::settle_setup_clients`).

use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::ops::{ClientEnrollBeginParams, ClientKind};
use serde_json::Map;

use crate::client::session::CLIENT_VERSION;
use crate::client::{ClientKey, remove_credential, write_credential};

use super::channel::RejectClient;
use super::copied::{self, CopiedControl, RaycastFolderPlace};
use super::model::{BegunEnrollment, Model};
use super::state::RaycastFolderView;
use super::{
    Action, ActionError, AppCore, ApprovalChannel, Decision, ProtocolClient, WindowAction, strings,
};

/// The name the app begins Raycast's enrollment under, which the exported shims select.
pub const RAYCAST_NAME: &str = "raycast";

/// The display name the app claims for Raycast.
const RAYCAST_DISPLAY_NAME: &str = "Raycast";

/// The display name the app claims for the Stream Deck plugin, whose name is
/// [`super::labels::STREAM_DECK_NAME`].
const STREAM_DECK_DISPLAY_NAME: &str = "Stream Deck";

/// A client of a button the app connects for it: its kind, the name its requests select with
/// `--client`, and the display name the app claims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ButtonClient {
    pub kind: ClientKind,
    pub name: &'static str,
    pub display_name: &'static str,
}

/// Raycast's folder and the one step that adds it in Raycast's settings, which no other app
/// can do for the person (`spec/export/raycast.md`, where Raycast finds the shims): the path
/// with `~` for the login home, and Copy path at `place`, which puts the whole path on the
/// pasteboard.
pub(crate) fn folder_view(model: &Model, place: RaycastFolderPlace) -> RaycastFolderView {
    let control = CopiedControl::RaycastFolder(place);
    RaycastFolderView {
        step: strings::RAYCAST_FOLDER_STEP.to_owned(),
        hint: strings::RAYCAST_FOLDER_HINT.to_owned(),
        path: super::windows::home_relative(model, &model.raycast_folder()),
        copy_label: copied::label(model, &control, strings::RAYCAST_FOLDER_COPY),
        copy: match place {
            RaycastFolderPlace::Connections => {
                Action::from(WindowAction::ConnectionsCopyRaycastFolder)
            }
            RaycastFolderPlace::Setup => Action::CopySetupRaycastFolder,
        },
        copied: copied::shows(model, &control),
    }
}

pub(crate) const RAYCAST: ButtonClient = ButtonClient {
    kind: ClientKind::Raycast,
    name: RAYCAST_NAME,
    display_name: RAYCAST_DISPLAY_NAME,
};

pub(crate) const STREAM_DECK: ButtonClient = ButtonClient {
    kind: ClientKind::StreamDeck,
    name: super::labels::STREAM_DECK_NAME,
    display_name: STREAM_DECK_DISPLAY_NAME,
};

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// Draws the key, sends `client.enroll.begin` on the approval endpoint for the client and
    /// writes its credential file. The key is dropped before this returns; when the file can't
    /// be written, the request is rejected at once.
    pub(crate) fn begin_button_client(
        &mut self,
        client: ButtonClient,
    ) -> Result<BegunEnrollment, ActionError> {
        let key = ClientKey::draw().map_err(|error| ActionError::NoKey(error.to_string()))?;
        let params = ClientEnrollBeginParams {
            name: client.name.to_owned(),
            kind: client.kind,
            display_name: client.display_name.to_owned(),
            client_version: CLIENT_VERSION.to_owned(),
            claimed_info: Map::new(),
            key: key.encoded(),
        };
        let begun = self.channel.begin_enrollment(&params)?;
        drop(params);
        let credential = Credential {
            overcoil_credential: CREDENTIAL_VERSION,
            principal_id: begun.principal_id.clone(),
            name: client.name.to_owned(),
            key: key.encoded(),
            enrollment_id: begun.enrollment_id.clone(),
            created_at: crate::bindings::now(),
        };
        drop(key);
        let written = write_credential(&self.config.paths.clients(), &credential);
        drop(credential);
        let begun = BegunEnrollment {
            enrollment_id: begun.enrollment_id,
            principal_id: begun.principal_id,
        };
        if let Err(error) = written {
            let _ = self.channel.send(
                &Decision::RejectClient(RejectClient {
                    enrollment_id: begun.enrollment_id.clone(),
                    note: None,
                }),
                None,
            );
            remove_credential(
                &self.config.paths.clients(),
                client.name,
                &begun.principal_id,
            );
            return Err(ActionError::CredentialNotWritten(error.to_string()));
        }
        Ok(begun)
    }
}
