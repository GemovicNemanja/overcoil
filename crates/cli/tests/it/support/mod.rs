//! Running the CLI in this process with captured streams, and a disposable support directory
//! with a runtime for the client commands.
#![allow(
    dead_code,
    reason = "most modules that use it build only with debug assertions, and tests/signals uses only part of it"
)]

use std::ffi::OsString;
use std::fs;
use std::io::Cursor;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_cli::{Environment, Host, Streams, run_cli};
use overcoil_fixtures::Manifest;
use overcoil_protocol::cli_output::ResultDocument;

/// What one run of the CLI wrote and returned.
#[derive(Debug)]
pub struct Captured {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Captured {
    /// The one JSON document a JSON-mode run writes: exactly one line, ending in a newline.
    pub fn document(&self) -> ResultDocument {
        let text = String::from_utf8(self.stdout.clone()).expect("stdout is UTF-8");
        assert!(text.ends_with('\n'), "stdout ends with a newline: {text:?}");
        assert_eq!(
            text.matches('\n').count(),
            1,
            "stdout holds exactly one line: {text:?}"
        );
        let document: ResultDocument = serde_json::from_str(&text).expect("a result document");
        assert_eq!(document.overcoil_cli, 1);
        assert_eq!(
            document.exit_code, self.code,
            "exit_code equals the exit code"
        );
        assert!(
            document
                .command
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b == b' ' || b == b'-'),
            "command is lowercase words: {}",
            document.command
        );
        if document.ok {
            assert!(document.error.is_none());
        } else {
            assert!(document.error.is_some() && document.result.is_none() && self.code != 0);
        }
        if document.request_id.is_none() {
            assert!(document.deduplicated.is_none());
        } else {
            assert!(document.deduplicated.is_some());
        }
        document
    }

    pub fn stdout_text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_text(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Runs the CLI in this process.
pub fn cli(args: &[&str], stdin: &[u8], environment: &Environment, host: &Host) -> Captured {
    let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
    let mut input = Cursor::new(stdin.to_vec());
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = run_cli(
        &argv,
        environment,
        host,
        &mut Streams {
            stdin: &mut input,
            stdout: &mut stdout,
            stderr: &mut stderr,
        },
    );
    Captured {
        code,
        stdout,
        stderr,
    }
}

/// A host whose support directory can't be resolved, for the offline commands.
pub fn no_host() -> Host {
    Host {
        support: Err("no support directory in this test".to_owned()),
        stdin_terminal: false,
    }
}

/// A short-lived directory. Names stay short so a socket path fits.
pub struct Temp {
    pub base: PathBuf,
}

impl Temp {
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "occ{}-{}",
            std::process::id() % 100_000,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        Self { base }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, bytes).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

/// The `base-command` case of `spec/format/fixtures/valid.json`: an argv command printing one
/// word.
pub fn base_command() -> Vec<u8> {
    let manifest = Manifest::load("format", "valid").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "base-command")
        .unwrap();
    manifest.input_bytes(case.input().unwrap()).unwrap()
}

/// The base command with another ID, name and argv block.
pub fn variant(id_suffix: &str, name: &str, argv: &str) -> Vec<u8> {
    let text = String::from_utf8(base_command()).unwrap();
    text.replace(
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
        &format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{id_suffix}"),
    )
    .replace("name: base-command", &format!("name: {name}"))
    .replace("[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]", argv)
    .into_bytes()
}

/// A runtime on a disposable support directory, serving one root, admitting commands through
/// the store's API the way the runtime's own tests do, or leaving them as proposals for the
/// approval channel. The store and the runtime share one in-memory keychain.
#[cfg(debug_assertions)]
pub mod mcp;

#[cfg(debug_assertions)]
pub mod runtime {
    use std::fs;
    use std::os::fd::BorrowedFd;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use overcoil_cli::Host;
    use overcoil_format::parse;
    use overcoil_runtime::clock::SystemClock;
    use overcoil_runtime::notifications::{Notifier, SilentNotifier};
    use overcoil_runtime::platform::{
        PeerIdentity, PeerRejection, PeerVerifier, RejectingPeerVerifier,
    };
    use overcoil_runtime::serve::{Config, RootConfig, Running, start};
    use overcoil_store::invocation::Scope;
    use overcoil_store::keys::MemoryKeyStore;
    use overcoil_store::migrations::Migrations;
    use overcoil_store::open::{OpenOptions, Store};
    use overcoil_store::policy::{Admission, Payload, Policy, RootRegistration};

    use super::Temp;

    /// Whether a `session.hello` on the socket reports the runtime `ready`.
    pub fn says_ready(socket: &std::path::Path) -> bool {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        let Ok(mut stream) = UnixStream::connect(socket) else {
            return false;
        };
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let hello = serde_json::json!({
            "protocol": 1,
            "type": "request",
            "id": "1",
            "op": "session.hello",
            "params": {
                "versions": [1],
                "client": {"kind": "cli", "name": "cli", "version": "0.1.0"},
                "caller": {"run_context": null}
            }
        });
        let frame = overcoil_protocol::frame::encode(hello.to_string().as_bytes()).unwrap();
        if stream.write_all(&frame).is_err() {
            return false;
        }
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if let Ok(Some(frame)) = overcoil_protocol::frame::decode(&buffer) {
                let answer: serde_json::Value = serde_json::from_slice(frame.payload).unwrap();
                return answer["result"]["state"] == "ready";
            }
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => return false,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
        }
    }

    pub const NOW_MS: i64 = 1_772_442_240_000;
    pub const ROOT_ID: &str = "root_01j8x3n1b3c5d7e9f1g3h5j7k9";

    /// The verifier substituted behind the platform interface for the approval endpoint: it
    /// accepts every peer as one process, so this test process is the app. This is the one
    /// way a test reaches the endpoint (`spec/protocol/transport.md`).
    #[derive(Debug, Clone, Copy, Default)]
    pub struct AcceptingVerifier;

    impl PeerVerifier for AcceptingVerifier {
        fn verify(&self, _socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection> {
            Ok(PeerIdentity(vec![1]))
        }

        fn same_peer(&self, _socket: BorrowedFd<'_>, identity: &PeerIdentity) -> bool {
            identity.0 == [1]
        }
    }

    pub struct Fixture {
        pub temp: Temp,
        pub support: PathBuf,
        pub root: PathBuf,
        pub tokio: tokio::runtime::Runtime,
        pub running: Option<Running>,
        /// The approval endpoint's verifier; every peer is refused unless a test says otherwise.
        pub peer_verifier: Arc<dyn PeerVerifier>,
        /// The chain key and head of this fixture's store.
        pub keys: Arc<MemoryKeyStore>,
        /// The runtime's bundled Bash directory; none unless a test gives one.
        pub bash_dir: Option<PathBuf>,
        /// What posts the runtime's notices and opens the app at an item; it posts and opens
        /// nothing unless a test says otherwise.
        pub notifier: Arc<dyn Notifier>,
        /// The platform's part of runs without approval; none, so every command needs
        /// approval, unless a test gives [`Undisclaimed`].
        pub unapproved: Option<Arc<dyn overcoil_runtime::unapproved::Platform>>,
        /// The settings file the runtime reads; none, so every preference is at its default,
        /// unless a test writes one with [`Fixture::settings`].
        pub settings_file: Option<PathBuf>,
    }

    /// A platform for runs without approval that starts each run as an ordinary child, so the
    /// tests run on Linux: what is tested is which runs start without approval, not the
    /// disclaim itself.
    pub struct Undisclaimed;

    struct PlainSpawn;

    impl overcoil_engine::process::DisclaimedSpawn for PlainSpawn {
        fn spawn(
            &self,
            invocation: &overcoil_engine::process::Invocation,
        ) -> std::io::Result<overcoil_engine::process::Spawned> {
            use overcoil_engine::process::{Errors, Spawned, standard_command};
            use std::os::unix::process::CommandExt;
            let mut command = standard_command(invocation, Errors::Piped);
            command.process_group(0);
            Spawned::from_child(command.spawn()?)
        }
    }

    impl overcoil_runtime::unapproved::Platform for Undisclaimed {
        fn spawner(&self) -> Arc<dyn overcoil_engine::process::DisclaimedSpawn> {
            Arc::new(PlainSpawn)
        }

        fn code_directory_hash(&self, path: &Path) -> Option<Vec<u8>> {
            fs::read(path)
                .ok()
                .map(|bytes| overcoil_runtime::digests::sha256_hex(&bytes).into_bytes())
        }

        fn signed_by_own_team(&self, bundle: &Path) -> bool {
            bundle
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("Overcoil"))
        }

        fn verified_signature(
            &self,
            path: &Path,
        ) -> Option<overcoil_runtime::unapproved::Signature> {
            let (identifier, code_directory_hash) = overcoil_fixtures::signing::verified(path)?;
            Some(overcoil_runtime::unapproved::Signature {
                identifier,
                team: None,
                code_directory_hash,
            })
        }

        fn sign_bundle(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
            overcoil_fixtures::signing::sign(bundle, identifier).map_err(|error| error.to_string())
        }

        fn forget(&self, _bundle: &Path, _identifier: &str) -> Result<(), String> {
            Ok(())
        }

        fn preflight(
            &self,
            _program: &Path,
            _env: &std::collections::BTreeMap<String, String>,
        ) -> Result<overcoil_runtime::privacy::Answers, String> {
            Err("these tests have no probe program".to_owned())
        }
    }

    impl Fixture {
        /// A support directory and root, with no runtime started yet.
        pub fn new() -> Self {
            let temp = Temp::new();
            let support = temp.path("s");
            let root = temp.path("root");
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let root = fs::canonicalize(&root).unwrap();
            Self {
                temp,
                support,
                root,
                tokio: tokio::runtime::Runtime::new().unwrap(),
                running: None,
                bash_dir: None,
                peer_verifier: Arc::new(RejectingPeerVerifier),
                keys: Arc::new(MemoryKeyStore::new()),
                notifier: Arc::new(SilentNotifier),
                unapproved: None,
                settings_file: None,
            }
        }

        /// Writes `text` as the settings file the runtime reads once it starts.
        pub fn settings(&mut self, text: &str) {
            self.settings_file = Some(self.temp.write("overcoil.yaml", text.as_bytes()));
        }

        pub fn host(&self) -> Host {
            Host {
                support: Ok(self.support.clone()),
                stdin_terminal: false,
            }
        }

        /// The fixture's store, opened beside the runtime when one is serving.
        pub fn open_store(&self) -> Store {
            Store::open(
                &self.support,
                &Migrations::builtin(),
                &OpenOptions {
                    product_version: "test",
                    now_ms: NOW_MS,
                },
                self.keys.clone(),
            )
            .unwrap()
        }

        /// Sets a secret slot in this fixture's store and in-memory keychain.
        pub fn set_secret(&self, slot: &str, value: &str) {
            self.open_store()
                .set_secret(
                    slot,
                    &overcoil_store::keys::SecretValue::new(value.to_owned()),
                    None,
                    NOW_MS,
                )
                .unwrap();
        }

        /// Writes a command file of either format version into the root and, when a policy is
        /// given, admits its bytes.
        pub fn command(&self, name: &str, bytes: &[u8], admit: Option<(Policy, Option<Scope>)>) {
            let path = format!("{name}.md");
            fs::write(self.root.join(&path), bytes).unwrap();
            let mut store = self.open_store();
            let registered = store
                .records()
                .unwrap()
                .iter()
                .any(|record| matches!(&record.payload, Payload::RootRegistration(_)));
            if !registered {
                store
                    .append(
                        Payload::RootRegistration(RootRegistration {
                            name: "fixtures".to_owned(),
                            path: self.root.to_string_lossy().into_owned(),
                            root_id: ROOT_ID.to_owned(),
                        }),
                        NOW_MS,
                    )
                    .unwrap();
            }
            let Some((policy, scope)) = admit else {
                return;
            };
            let document = overcoil_format::parse_document(bytes)
                .document
                .expect("the fixture command is valid");
            let command_id = match &document {
                overcoil_format::Document::V1(command) => command.frontmatter.id.clone(),
                overcoil_format::Document::V2(command) => command.frontmatter.id.clone(),
            };
            store
                .append(
                    Payload::Admission(Admission {
                        buttons: Admission::buttons_of(document.buttons()),
                        command_id,
                        executable_digest: document.executable_digest(),
                        full_file_revision: overcoil_format::full_file_revision(bytes),
                        generation: 1,
                        policy,
                        profiles: Vec::new(),
                        root: ROOT_ID.to_owned(),
                        schema_digest: document.schema_digest(),
                        scope,
                        secret_grants: Vec::new(),
                        source: overcoil_protocol::ops::Source {
                            root: "fixtures".to_owned(),
                            path,
                        },
                        target: None,
                        examples: None,
                        flow: None,
                    }),
                    NOW_MS,
                )
                .unwrap();
        }

        /// Writes a flow into the root and admits it under `allow_scoped` with `any_valid`,
        /// pinning each child at its first generation with a step grant, `allow_scoped` over any
        /// valid `word`, for each `(step, child ID)`. Each child is a fixture command admitted
        /// before.
        pub fn flow(&self, name: &str, bytes: &[u8], steps: &[(&str, &[u8])]) {
            use overcoil_format::{Document, Risk, parse_document};
            use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope};
            use overcoil_store::policy::{ChildPin, FlowAdmission, StepGrant, UnattendedVerdict};
            fs::write(self.root.join(format!("{name}.md")), bytes).unwrap();
            let Some(Document::V2(flow)) = parse_document(bytes).document else {
                panic!("the fixture flow is valid");
            };
            let document = Document::V2(flow.clone());
            let mut children = Vec::new();
            let mut step_grants = Vec::new();
            for (step, child) in steps {
                let command = parse(child).command.expect("the fixture child is valid");
                children.push(ChildPin {
                    command_id: command.frontmatter.id.clone(),
                    executable_digest: overcoil_format::executable_digest(&command),
                    generation: 1,
                });
                step_grants.push(StepGrant {
                    command_id: command.frontmatter.id.clone(),
                    policy: Policy::AllowScoped,
                    scope: Some(MixedScope {
                        any_valid: vec!["word".to_owned()],
                        exact: BoundInputs::new(),
                        kind: MixedKind::Mixed,
                    }),
                    step: (*step).to_owned(),
                    target: None,
                });
            }
            children.sort_by(|a, b| a.command_id.cmp(&b.command_id));
            children.dedup();
            self.open_store()
                .append(
                    Payload::Admission(Admission {
                        buttons: Admission::buttons_of(document.buttons()),
                        command_id: flow.frontmatter.id.clone(),
                        executable_digest: document.executable_digest(),
                        full_file_revision: overcoil_format::full_file_revision(bytes),
                        generation: 1,
                        policy: Policy::AllowScoped,
                        profiles: Vec::new(),
                        root: ROOT_ID.to_owned(),
                        schema_digest: document.schema_digest(),
                        scope: Some(Scope::AnyValid),
                        secret_grants: Vec::new(),
                        source: overcoil_protocol::ops::Source {
                            root: "fixtures".to_owned(),
                            path: format!("{name}.md"),
                        },
                        target: None,
                        examples: None,
                        flow: Some(Box::new(FlowAdmission {
                            children,
                            effective_risk: Risk::Low,
                            step_grants,
                            unattended: UnattendedVerdict {
                                eligible: true,
                                reasons: Vec::new(),
                            },
                        })),
                    }),
                    NOW_MS,
                )
                .unwrap();
        }

        /// Starts the runtime. The tokio runtime's worker threads serve it while the test
        /// thread runs the CLI.
        pub fn start(&mut self) {
            let config = Config {
                support: self.support.clone(),
                roots: vec![RootConfig {
                    name: "fixtures".to_owned(),
                    path: self.root.clone(),
                }],
                product_version: "test".to_owned(),
                clock: Arc::new(SystemClock),
                bash_dir: self.bash_dir.clone(),
                peer_verifier: Arc::clone(&self.peer_verifier),
                notifier: Arc::clone(&self.notifier),
                keys: self.keys.clone(),
                access: Arc::new(overcoil_runtime::access::Unchecked),
                waiter: overcoil_runtime::platform::waiter(),
                limits: overcoil_runtime::gates::Limits::default(),
                watcher: Arc::new(overcoil_runtime::watching::Unwatched),
                power: Arc::new(overcoil_runtime::awake::Unavailable),
                screen_lock: Arc::new(overcoil_runtime::presence_settings::NeverLocked),
                settings_file: self.settings_file.clone(),
                update_settings_file: false,
                settings_watcher: Arc::new(overcoil_runtime::watching::Unwatched),
                unapproved: self.unapproved.clone(),
                login_user: None,
                updater: None,
                relaunch: None,
                log: overcoil_runtime::runtime_log::RuntimeLog::open(
                    self.support.join("logs"),
                    Arc::new(SystemClock),
                ),
            };
            let running = self.tokio.block_on(start(config)).unwrap();
            self.running = Some(running);
        }

        pub fn stop(&mut self) {
            if let Some(running) = self.running.take() {
                self.tokio.block_on(running.stop());
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.stop();
        }
    }
}
