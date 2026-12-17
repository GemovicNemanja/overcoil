//! What a person reads when something fails is written as the strings module writes it, with
//! each apostrophe curly: the errors the real approval-channel client gives, when the runtime
//! rejects this process, when its hello names no principal and when a folder's challenge names
//! no root ID, read over a fake endpoint and handed to the core by the fake channel, and the
//! core's own refusals, wherever a surface shows them: a notice and setup's folder step.

use crate::support;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::approval::SharedConnection;
use overcoil_app::client::{ClientError, Paths, ProtocolClient};
use overcoil_app::core::{Action, ApprovalChannel, ChannelError, PresenceResult};
use overcoil_protocol::decisions::RootDecision;
use overcoil_protocol::frame;
use overcoil_protocol::ops::OperationName;
use overcoil_protocol::presence::PresenceMethod;
use serde_json::{Map, Value, json};
use support::{Core, core, shared, straight_apostrophes};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A short-lived support directory with its `run` folder, mode 0700 as the runtime makes
    /// them, whose socket path fits the address limit.
    pub struct Support(pub PathBuf);

    impl Support {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "oce{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(path.join("run"))
                .unwrap();
            Self(path)
        }

        pub fn paths(&self) -> Paths {
            Paths::new(&self.0)
        }

        pub fn uid(&self) -> u32 {
            fs::metadata(&self.0).unwrap().uid()
        }
    }

    impl Drop for Support {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read_frame(stream: &mut UnixStream) -> Option<Map<String, Value>> {
        let mut prefix = [0u8; 4];
        stream.read_exact(&mut prefix).ok()?;
        let mut payload = vec![0u8; u32::from_be_bytes(prefix) as usize];
        stream.read_exact(&mut payload).ok()?;
        frame::payload_object(&payload).ok()
    }

    fn write_frame(stream: &mut UnixStream, value: &Value) {
        let bytes = frame::encode(value.to_string().as_bytes()).unwrap();
        stream.write_all(&bytes).unwrap();
    }

    /// The error the real approval-channel client gives for `ask` when its endpoint answers
    /// each request with the frame `answer` makes of it.
    pub fn failure_of<T, E>(
        answer: fn(&Map<String, Value>) -> Value,
        ask: impl FnOnce(&mut SharedConnection) -> Result<T, E>,
    ) -> E {
        let support = Support::new();
        let listener = UnixListener::bind(support.paths().approval_socket()).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            while let Some(request) = read_frame(&mut stream) {
                write_frame(&mut stream, &answer(&request));
            }
        });
        let mut connection = SharedConnection::new(support.paths(), support.uid());
        let failure = ask(&mut connection).err().expect("the call fails");
        drop(connection);
        server.join().unwrap();
        failure
    }

    /// The runtime's rejection of the connecting process (`spec/protocol/transport.md`).
    pub fn rejection(_: &Map<String, Value>) -> Value {
        json!({"protocol": 1, "type": "response", "id": null, "ok": false, "error": {
            "code": "approval_channel_rejected", "message": "", "field": null, "spans": [],
            "diagnostics": [], "retryable": false, "next_step": null, "details": {}
        }})
    }

    /// An approval endpoint's hello result, naming the app principal when `principal` holds.
    fn hello(principal: bool) -> Value {
        let mut result = json!({
            "selected_version": 1,
            "session_id": "ses_00000000000000000000000000",
            "runtime_version": "fake",
            "state": "ready",
            "challenge": null,
            "principal": {
                "principal_id": "prn_00000000000000000000000000",
                "name": "app", "kind": "app", "display_name": "Overcoil",
                "capabilities": ["catalogue.read"], "writable_roots": []
            },
            "operations": ["decision.challenge"],
            "limits": {"max_frame_bytes": 8388608, "max_in_flight": 32, "max_subscriptions": 16, "max_page_limit": 200}
        });
        if !principal {
            result["principal"] = Value::Null;
        }
        result
    }

    fn response(request: &Map<String, Value>, result: Value) -> Value {
        json!({"protocol": 1, "type": "response", "id": request["id"], "ok": true, "result": result})
    }

    /// A hello that names no principal.
    pub fn unidentified(request: &Map<String, Value>) -> Value {
        response(request, hello(false))
    }

    /// The hello, then a challenge whose payload names no root ID.
    pub fn unnamed_root(request: &Map<String, Value>) -> Value {
        if request["op"] == "session.hello" {
            return response(request, hello(true));
        }
        response(
            request,
            json!({
                "challenge": {
                    "presence_assertion": 1,
                    "challenge": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
                    "decision_fingerprint": "0f3b7c2e9a4d6b1c8e5f2a7d4c9b6e3f1a8d5c2b7e4f9a6d3c0b8e5f2a7d4c91",
                    "issued_at": "2026-09-15T08:00:00.000Z",
                    "expires_at": "2026-09-15T08:02:00.000Z"
                },
                "payload": {}
            }),
        )
    }

    /// The channel's failures a screen can show, each as the real client gives it.
    pub struct Failures {
        /// The runtime rejected this process.
        pub rejected: ChannelError,
        /// The hello named no principal.
        pub unidentified: ChannelError,
    }

    pub fn failures() -> Failures {
        Failures {
            rejected: failure_of(rejection, |connection| connection.pending_enrollments()),
            unidentified: failure_of(unidentified, |connection| connection.pending_enrollments()),
        }
    }

    /// Asserts that the state shows `shown` and that nothing in it a person reads carries a
    /// straight apostrophe.
    pub fn reads_curly(app: &Core, shown: &str, stage: &str) {
        fn shows(value: &Value, shown: &str) -> bool {
            match value {
                Value::String(text) => text.contains(shown),
                Value::Array(items) => items.iter().any(|item| shows(item, shown)),
                Value::Object(fields) => fields.values().any(|field| shows(field, shown)),
                _ => false,
            }
        }
        let state = serde_json::to_value(app.state()).unwrap();
        assert!(shows(&state, shown), "{stage} shows {shown:?}");
        let mut found = Vec::new();
        straight_apostrophes(&state, &mut found);
        assert_eq!(found, Vec::<String>::new(), "{stage}");
    }

    pub fn presence() -> PresenceResult {
        PresenceResult {
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:01:00.000Z".to_owned(),
        }
    }
}

use helpers::*;

/// A runtime that rejects the app's process is a notice on whichever screen reads, in the
/// client's words.
#[test]
fn a_rejected_process_is_a_notice_with_curly_apostrophes() {
    let ClientError::Refused(refusal) = failure_of(rejection, |connection| {
        connection.call(OperationName::CommandList, Map::new(), None)
    }) else {
        panic!("the protocol client reports the rejection as a refusal");
    };
    let world = shared();
    world
        .borrow_mut()
        .refusals
        .insert("command.list".to_owned(), (*refusal).clone());
    let mut app = core(&world);
    assert!(app.dispatch(Action::Refresh).is_err());
    let notice = app.state().notice.clone().unwrap();
    assert_eq!(notice.code, "approval_channel_rejected");
    reads_curly(&app, &refusal.message, "the notice");
}

/// Setup's review: a folder's challenge that names no root ID, a challenge the runtime rejects
/// and a decision whose session names no principal.
#[test]
fn set_up_says_what_failed_with_curly_apostrophes() {
    let Failures {
        rejected,
        unidentified,
    } = failures();
    let unnamed = failure_of(unnamed_root, |connection| {
        connection.challenge_root(&RootDecision {
            name: "commands".to_owned(),
            path: "/Users/someone/Overcoil".to_owned(),
            create: true,
        })
    });
    let world = shared();
    world.borrow_mut().roots.clear();
    let mut app = core(&world);
    app.dispatch(Action::Refresh).unwrap();
    app.dispatch(Action::SetupGetStarted).unwrap();
    app.dispatch(Action::OnboardingFolderChosen {
        path: "/Users/someone/Overcoil".to_owned(),
    })
    .unwrap();
    for _ in 0..3 {
        app.dispatch(Action::SetupForward).unwrap();
    }

    for failure in [unnamed, rejected] {
        world.borrow_mut().channel_failure = Some(failure.clone());
        assert!(app.dispatch(Action::SetupForward).is_err());
        reads_curly(&app, &failure.to_string(), "the folder's challenge");
    }

    world.borrow_mut().channel_failure = None;
    app.dispatch(Action::SetupForward).unwrap();
    world.borrow_mut().channel_failure = Some(unidentified.clone());
    assert!(
        app.dispatch(Action::ConfirmPresence {
            presence: presence(),
            token: support::ask(&app),
        })
        .is_err()
    );
    reads_curly(&app, &unidentified.to_string(), "Set up's decision");
}
