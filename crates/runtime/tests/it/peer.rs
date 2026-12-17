//! The approval endpoint's peer check as a connection sees it: verified once per connection,
//! never cached across reconnects, off the path of every other connection while it runs,
//! confirmed again before the runtime acts on any frame, and a deadline on the first frame that
//! a peer can't stretch by sending part of one. The verifier is substituted behind the platform
//! interface; the `macos` module drives the audit-token implementation itself.

#![cfg(debug_assertions)]

use crate::support;

use std::os::fd::BorrowedFd;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use overcoil_runtime::platform::{PeerIdentity, PeerRejection, PeerVerifier};
use serde_json::json;
use support::{Client, FakeVerifier, Temp, base_command};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A verifier whose first verification waits until the test opens the gate, as a slow
    /// static check of a large bundle would; every later one is immediate.
    #[derive(Default)]
    pub struct GatedVerifier {
        pub calls: AtomicUsize,
        pub open: Mutex<bool>,
        pub opened: Condvar,
    }

    impl GatedVerifier {
        pub fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }
    }

    impl PeerVerifier for GatedVerifier {
        fn verify(&self, _socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                let guard = self.open.lock().unwrap();
                // Bounded, so a runtime that never lets the test open the gate fails the test
                // rather than hanging it.
                let _unused = self
                    .opened
                    .wait_timeout_while(guard, Duration::from_secs(20), |open| !*open)
                    .unwrap();
            }
            Ok(PeerIdentity(vec![1]))
        }

        fn same_peer(&self, _socket: BorrowedFd<'_>, identity: &PeerIdentity) -> bool {
            identity.0 == [1]
        }
    }

    /// A verifier that accepts every peer and finds it replaced from its `after`-th comparison
    /// on, so a test can replace the process between a frame's arrival and its decision.
    pub struct FlippingVerifier {
        pub comparisons: AtomicUsize,
        pub after: usize,
    }

    impl PeerVerifier for FlippingVerifier {
        fn verify(&self, _socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection> {
            Ok(PeerIdentity(vec![1]))
        }

        fn same_peer(&self, _socket: BorrowedFd<'_>, _identity: &PeerIdentity) -> bool {
            self.comparisons.fetch_add(1, Ordering::SeqCst) < self.after
        }
    }

    pub fn code(response: &overcoil_protocol::envelope::Response) -> &str {
        response
            .error
            .as_ref()
            .map_or("", |error| error.code.as_str())
    }

    pub async fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let started = Instant::now();
        while !condition() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "timed out waiting until {what}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

use helpers::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_verification_holds_up_no_other_connection() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let verifier = Arc::new(GatedVerifier::default());
    let mut config = temp.config();
    config.peer_verifier = Arc::clone(&verifier) as Arc<dyn PeerVerifier>;
    let running = overcoil_runtime::serve::start(config).await.unwrap();

    // The first peer's verification is held.
    let mut slow = Client::connect(&running.approval_socket()).await;
    wait_until("the first peer is being verified", || {
        verifier.calls.load(Ordering::SeqCst) == 1
    })
    .await;

    // Another peer of the approval endpoint is verified and served meanwhile, and so is the
    // protocol endpoint.
    let mut other = Client::connect(&running.approval_socket()).await;
    let hello = tokio::time::timeout(Duration::from_secs(5), other.hello())
        .await
        .expect("a second peer is served while the first is still being verified");
    assert!(hello.ok, "{:?}", hello.error);
    let listed = other.call("command.list", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(
        tokio::time::timeout(Duration::from_secs(5), cli.hello())
            .await
            .expect("the protocol endpoint is served meanwhile")
            .ok
    );

    // Once its verification ends, the held peer is served too, and nothing it sent was read
    // before then.
    verifier.open();
    let hello = slow.hello().await;
    assert!(hello.ok, "{:?}", hello.error);
    assert_eq!(verifier.calls.load(Ordering::SeqCst), 2);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_connection_is_verified_and_many_at_once_are_served() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let verifier = FakeVerifier::accepting();
    let running = overcoil_runtime::serve::start(temp.config_with(
        Arc::clone(&verifier),
        Arc::new(overcoil_runtime::clock::SystemClock),
    ))
    .await
    .unwrap();
    let socket = running.approval_socket();

    // Forty peers at once, each saying hello and reading the catalogue.
    let mut sessions = Vec::new();
    for _ in 0..40 {
        let socket = socket.clone();
        sessions.push(tokio::spawn(async move {
            let mut app = Client::connect(&socket).await;
            let hello = app.hello().await;
            assert!(hello.ok, "{:?}", hello.error);
            let listed = app.call("command.list", json!({}), None).await;
            assert!(listed.ok, "{:?}", listed.error);
            app
        }));
    }
    let mut open = Vec::new();
    for session in sessions {
        open.push(session.await.unwrap());
    }
    assert_eq!(verifier.verified.load(Ordering::SeqCst), 40);
    drop(open);

    // A reconnect is a new connection and is verified again: nothing is remembered about the
    // process that held an earlier one.
    for round in 1..=3 {
        let mut app = Client::connect(&socket).await;
        assert!(app.hello().await.ok);
        assert_eq!(verifier.verified.load(Ordering::SeqCst), 40 + round);
    }

    // A refusal in between leaves the next verified peer unaffected, and a peer refused once is
    // refused again when it reconnects, however many times.
    verifier.accept.store(false, Ordering::SeqCst);
    for _ in 0..3 {
        let mut refused = Client::connect(&socket).await;
        let response = refused.next_response().await;
        assert_eq!(response.id, None);
        assert_eq!(code(&response), "approval_channel_rejected");
        assert_eq!(refused.next_object().await, None);
    }
    verifier.accept.store(true, Ordering::SeqCst);
    let mut app = Client::connect(&socket).await;
    assert!(app.hello().await.ok);
    assert_eq!(verifier.verified.load(Ordering::SeqCst), 47);
    running.stop().await;
}

#[tokio::test]
async fn a_replaced_peer_is_refused_on_any_frame_and_a_new_connection_is_judged_afresh() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let verifier = FakeVerifier::accepting();
    let running = overcoil_runtime::serve::start(temp.config_with(
        Arc::clone(&verifier),
        Arc::new(overcoil_runtime::clock::SystemClock),
    ))
    .await
    .unwrap();
    let socket = running.approval_socket();

    // Replaced after hello: an ordinary read is refused like a decision, and the session ends.
    let mut app = Client::connect(&socket).await;
    assert!(app.hello().await.ok);
    verifier.replaced.store(true, Ordering::SeqCst);
    let refused = app.call("command.list", json!({}), None).await;
    assert_eq!(code(&refused), "approval_channel_rejected");
    assert_eq!(app.next_object().await, None, "the connection closes");

    // Replaced between the peer check and the hello: the hello itself is refused.
    let mut early = Client::connect(&socket).await;
    let refused = early.hello().await;
    assert_eq!(code(&refused), "approval_channel_rejected");
    assert!(refused.result.is_none());
    assert_eq!(early.next_object().await, None);

    // A run request from a replaced peer records nothing.
    verifier.replaced.store(false, Ordering::SeqCst);
    let mut app = Client::connect(&socket).await;
    assert!(app.hello().await.ok);
    verifier.replaced.store(true, Ordering::SeqCst);
    let refused = app
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "x"}, "expected_schema_digest": null}),
            Some("r-replaced"),
        )
        .await;
    assert_eq!(code(&refused), "approval_channel_rejected");
    assert_eq!(app.next_object().await, None);

    // The same process verified again on a new connection is served.
    verifier.replaced.store(false, Ordering::SeqCst);
    let mut again = Client::connect(&socket).await;
    assert!(again.hello().await.ok);
    let listed = again.call("run.pending", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    assert_eq!(listed.result.unwrap()["runs"], json!([]));
    let store = temp.open_store();
    assert_eq!(
        store
            .last_run(
                "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
                overcoil_store::runs::RunsOf::Principal("prn_00000000000000000000000000")
            )
            .unwrap(),
        None,
        "the refused request left no run behind"
    );
    running.stop().await;
}

#[tokio::test]
async fn a_peer_replaced_while_its_decision_waits_is_refused_before_the_decision() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    // The hello, the read and the decision's frame find the verified process; the check made
    // next to the decision does not.
    let verifier = Arc::new(FlippingVerifier {
        comparisons: AtomicUsize::new(0),
        after: 3,
    });
    let mut config = temp.config();
    config.peer_verifier = Arc::clone(&verifier) as Arc<dyn PeerVerifier>;
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = app
        .call(
            "command.show",
            json!({"command": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d"}),
            None,
        )
        .await
        .result
        .unwrap();
    let refused = app
        .call(
            "decision.admit",
            json!({
                "decision": {
                    "command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
                    "executable_digest": shown["executable_digest"],
                    "schema_digest": shown["schema_digest"],
                    "policy": "confirm",
                    "scope": null,
                    "target": null,
                    "profiles": [],
                    "secret_grants": [],
                },
                "presence": null
            }),
            None,
        )
        .await;
    assert_eq!(code(&refused), "approval_channel_rejected");
    assert_eq!(app.next_object().await, None, "the connection closes");
    assert_eq!(verifier.comparisons.load(Ordering::SeqCst), 4);
    assert_eq!(
        temp.open_store().records().unwrap().len(),
        3,
        "the root registration, the enrollment and its grant the start wrote, and no admission"
    );
    running.stop().await;
}

#[tokio::test]
async fn a_connection_that_never_completes_its_first_frame_is_closed() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = support::start_runtime(&temp).await;

    // Part of a length prefix, then part of a frame: neither is a frame, so neither holds the
    // connection open past the first-frame deadline, on either endpoint.
    let started = Instant::now();
    let mut protocol = Client::connect(&running.protocol_socket()).await;
    protocol.send_bytes(&[0, 0]).await;
    let mut approval = Client::connect(&running.approval_socket()).await;
    approval.send_bytes(&[0, 0, 0, 64, b'{']).await;
    let (protocol_end, approval_end) = tokio::join!(protocol.next_object(), approval.next_object());
    assert_eq!(protocol_end, None);
    assert_eq!(approval_end, None);
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_secs(4),
        "closed at the deadline, not before: {elapsed:?}"
    );
    running.stop().await;
}

#[cfg(target_os = "macos")]
mod macos {
    //! The audit-token path of `platform::PeerVerifier` against real processes. Nothing here is
    //! signed with a certificate, launched from a bundle or shown on the screen: the peers are
    //! the system's Perl, which Apple signs, and this test process, which the linker signs ad
    //! hoc.

    #[cfg(test)]
    mod peers {
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;
        use std::path::Path;
        use std::process::{Child, Command, Stdio};
        use std::time::{Duration, Instant};

        use overcoil_platform_macos::peer::AuditTokenVerifier;
        use overcoil_runtime::platform::APP_IDENTIFIER;

        /// A Perl process that connects to the socket, prints `connected`, waits for a line on its
        /// standard input, and then does what `then` says, keeping the connection open across it.
        pub fn perl_peer(socket: &Path, then: &str) -> Child {
            // `$^F` keeps the socket's descriptor open across exec; the child of a fork inherits it.
            let script = format!(
                r#"use IO::Socket::UNIX; $^F = 255; $| = 1;
                   my $s = IO::Socket::UNIX->new(Type => SOCK_STREAM(), Peer => $ARGV[0]) or die "connect: $!";
                   print "connected\n"; my $go = <STDIN>; {then}"#
            );
            Command::new("/usr/bin/perl")
                .arg("-e")
                .arg(script)
                .arg(socket)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap()
        }

        pub fn wait_for_line(child: &mut Child) -> String {
            let mut line = String::new();
            BufReader::new(child.stdout.as_mut().unwrap())
                .read_line(&mut line)
                .unwrap();
            line
        }

        pub fn go(child: &mut Child) {
            use std::io::Write;
            child.stdin.as_mut().unwrap().write_all(b"go\n").unwrap();
        }

        pub fn eventually(what: &str, condition: impl Fn() -> bool) {
            let started = Instant::now();
            while !condition() {
                assert!(
                    started.elapsed() < Duration::from_secs(10),
                    "timed out waiting until {what}"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        pub fn listener() -> (tempdir::Dir, UnixListener) {
            let dir = tempdir::Dir::new();
            let listener = UnixListener::bind(dir.0.join("p.sock")).unwrap();
            (dir, listener)
        }

        pub mod tempdir {
            pub struct Dir(pub std::path::PathBuf);

            impl Dir {
                pub fn new() -> Self {
                    use std::sync::atomic::{AtomicUsize, Ordering};
                    static COUNTER: AtomicUsize = AtomicUsize::new(0);
                    let path = std::env::temp_dir().join(format!(
                        "ocpeer{}-{}",
                        std::process::id() % 100_000,
                        COUNTER.fetch_add(1, Ordering::Relaxed)
                    ));
                    let _ = std::fs::remove_dir_all(&path);
                    std::fs::create_dir(&path).unwrap();
                    Self(path)
                }
            }

            impl Drop for Dir {
                fn drop(&mut self) {
                    let _ = std::fs::remove_dir_all(&self.0);
                }
            }
        }

        /// The directory cargo put this test's executables in: `target/<profile>`.
        pub fn target_dir() -> std::path::PathBuf {
            let exe = std::env::current_exe().unwrap();
            exe.parent().unwrap().parent().unwrap().to_path_buf()
        }

        pub fn repo_root() -> std::path::PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf()
        }

        /// A runtime started as a subprocess on a disposable support directory, stopped when
        /// dropped.
        pub struct Runtime(pub Child);

        impl Drop for Runtime {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        pub fn start_runtime(binary: &Path, support: &Path, root: &Path) -> Runtime {
            let child = Command::new(binary)
                .arg("--support")
                .arg(support)
                .arg("--root")
                .arg(format!("fixtures={}", root.display()))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let runtime = Runtime(child);
            eventually(
                "the signed runtime binds its endpoints and is ready",
                || {
                    support.join("run").join("approval.sock").exists()
                        && crate::support::says_ready(&support.join("run").join("protocol.sock"))
                },
            );
            runtime
        }

        /// Runs the trusted backend's `list` and says whether the runtime served it.
        pub fn backend_lists(binary: &Path, support: &Path) -> Result<(), String> {
            let output = Command::new(binary)
                .arg("--support")
                .arg(support)
                .arg("list")
                .output()
                .unwrap();
            if output.status.success() {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&output.stderr).into_owned())
            }
        }

        /// Signs one copy with the owner's identity under an identifier, through the script
        /// library every signing script uses.
        pub fn sign_as(path: &Path, identifier: &str, identity: &str) {
            let signed = Command::new("bash")
                .arg("-c")
                .arg(r#". "$1/scripts/sign-lib.sh"; sign_one "$2" "$3""#)
                .arg("sign")
                .arg(repo_root())
                .arg(path)
                .arg(identifier)
                .env("OC_SIGN_IDENTITY", identity)
                .output()
                .unwrap();
            assert!(
                signed.status.success(),
                "signing {}: {}",
                path.display(),
                String::from_utf8_lossy(&signed.stderr)
            );
        }

        /// What a Perl process, signed by Apple, reads back from the endpoint after connecting.
        pub fn perl_reads(socket: &Path) -> Vec<u8> {
            let output = Command::new("/usr/bin/perl")
                .arg("-e")
                .arg(
                    r#"use IO::Socket::UNIX; my $s = IO::Socket::UNIX->new(Type => SOCK_STREAM(), Peer => $ARGV[0]) or die "connect: $!"; binmode STDOUT; my $all = ""; while (sysread($s, my $chunk, 65536)) { $all .= $chunk; } print $all;"#,
                )
                .arg(socket)
                .output()
                .unwrap();
            output.stdout
        }

        /// A verifier for a team no real certificate carries, so no peer here can pass it; what is
        /// exercised is the kernel's record of each connection.
        pub fn verifier() -> AuditTokenVerifier {
            AuditTokenVerifier::for_team(APP_IDENTIFIER, "ABCDE12345").unwrap()
        }
    }

    use std::os::fd::AsFd;

    use overcoil_platform_macos::peer::peer_audit_token;
    use overcoil_runtime::platform::{APP_IDENTIFIER, PeerIdentity, PeerRejection, PeerVerifier};
    use peers::*;

    #[test]
    #[ignore]
    fn a_process_that_execs_after_the_check_no_longer_holds_its_connection() {
        let (dir, listener) = listener();
        let mut peer = perl_peer(&dir.0.join("p.sock"), r#"exec "/bin/sleep", "5";"#);
        let (stream, _) = listener.accept().unwrap();
        assert_eq!(wait_for_line(&mut peer), "connected\n");
        let verifier = verifier();
        let identity = PeerIdentity(peer_audit_token(stream.as_fd()).unwrap().bytes().to_vec());
        assert!(PeerVerifier::same_peer(
            &verifier,
            stream.as_fd(),
            &identity
        ));

        // The same process ID now runs another image: the kernel's record of the connection
        // carries a new generation, so the process is no longer the one that was judged.
        go(&mut peer);
        eventually("the peer has replaced its image", || {
            !PeerVerifier::same_peer(&verifier, stream.as_fd(), &identity)
        });
        let now = peer_audit_token(stream.as_fd()).unwrap();
        assert_eq!(now.pid(), peer.id());
        let _ = peer.kill();
        let _ = peer.wait();
    }

    #[test]
    #[ignore]
    fn a_connection_handed_to_a_child_after_the_check_is_no_longer_the_verified_peer() {
        let (dir, listener) = listener();
        // The verified process forks a child that keeps the descriptor, then exits. The child
        // ends when this side closes the connection.
        let mut peer = perl_peer(
            &dir.0.join("p.sock"),
            r#"if (fork() == 0) { my $byte; sysread($s, $byte, 1); exit 0; } exit 0;"#,
        );
        let (stream, _) = listener.accept().unwrap();
        assert_eq!(wait_for_line(&mut peer), "connected\n");
        let verifier = verifier();
        let identity = PeerIdentity(peer_audit_token(stream.as_fd()).unwrap().bytes().to_vec());
        assert!(PeerVerifier::same_peer(
            &verifier,
            stream.as_fd(),
            &identity
        ));
        go(&mut peer);
        let _ = peer.wait();
        // The process that connected is gone. The kernel's record of the connection no longer
        // names it: either no process at all, or the child now holding the descriptor, so the
        // peer is not the one that was verified.
        eventually("the verified process is gone", || {
            !PeerVerifier::same_peer(&verifier, stream.as_fd(), &identity)
        });
        if let Ok(now) = peer_audit_token(stream.as_fd()) {
            assert_ne!(now.pid(), peer.id());
        }
        drop(stream);
    }

    #[test]
    #[ignore]
    fn peers_signed_by_apple_or_ad_hoc_fail_the_requirement() {
        let (dir, listener) = listener();
        let verifier = verifier();

        // The system's Perl: a valid signature by Apple, so another team and another identifier.
        let mut perl = perl_peer(&dir.0.join("p.sock"), "");
        let (stream, _) = listener.accept().unwrap();
        assert_eq!(wait_for_line(&mut perl), "connected\n");
        let verdict = PeerVerifier::verify(&verifier, stream.as_fd());
        assert!(
            matches!(verdict, Err(PeerRejection::DynamicCheckFailed(_))),
            "{verdict:?}"
        );
        go(&mut perl);
        let _ = perl.wait();

        // This test process: signed ad hoc by the linker, so no team at all.
        let own = std::os::unix::net::UnixStream::connect(dir.0.join("p.sock")).unwrap();
        let (stream, _) = listener.accept().unwrap();
        let verdict = PeerVerifier::verify(&verifier, stream.as_fd());
        assert!(
            matches!(verdict, Err(PeerRejection::DynamicCheckFailed(_))),
            "{verdict:?}"
        );
        drop(own);
    }

    #[test]
    #[ignore]
    fn a_signed_runtime_serves_its_backend_under_load_and_refuses_every_other_signer() {
        let Ok(identity) = std::env::var("OC_SIGN_IDENTITY") else {
            eprintln!(
                "not run: the signed path needs OC_SIGN_IDENTITY, the Apple Development identity name"
            );
            return;
        };
        let built_approve = target_dir().join("overcoil-approve");
        assert!(
            built_approve.exists(),
            "{} is built by the workspace test build",
            built_approve.display()
        );
        let dir = tempdir::Dir::new();
        let root = dir.0.join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("base.md"), crate::support::base_command()).unwrap();

        // Copies, each signed once: the runtime, the backend as the app, and the backend under
        // another identifier of the same team.
        let runtime = dir.0.join("overcoil-runtime");
        let approve = dir.0.join("overcoil-approve");
        let other_identifier = dir.0.join("other-identifier");
        std::fs::copy(env!("CARGO_BIN_EXE_overcoil-runtime"), &runtime).unwrap();
        std::fs::copy(&built_approve, &approve).unwrap();
        std::fs::copy(&built_approve, &other_identifier).unwrap();
        sign_as(&runtime, "dev.overcoil.runtime", &identity);
        sign_as(&approve, APP_IDENTIFIER, &identity);
        sign_as(&other_identifier, "dev.overcoil.cli", &identity);

        let support = dir.0.join("s");
        let _running = start_runtime(&runtime, &support, &root);
        let socket = support.join("run").join("approval.sock");

        // Twelve backends at once: each connection runs the dynamic and the static check, and
        // every one is served.
        let backends: Vec<_> = (0..12)
            .map(|_| {
                let approve = approve.clone();
                let support = support.clone();
                std::thread::spawn(move || backend_lists(&approve, &support))
            })
            .collect();
        for backend in backends {
            backend.join().unwrap().unwrap();
        }

        // The same team under another identifier, and Apple's signature, are refused with the one
        // frame; the app's backend is served again afterwards.
        let refused = backend_lists(&other_identifier, &support).unwrap_err();
        assert!(refused.contains("approval_channel_rejected"), "{refused}");
        let frame = perl_reads(&socket);
        assert!(frame.len() > 4, "{frame:?}");
        let payload: serde_json::Value = serde_json::from_slice(&frame[4..]).unwrap();
        assert_eq!(payload["id"], serde_json::Value::Null);
        assert_eq!(payload["error"]["code"], "approval_channel_rejected");
        backend_lists(&approve, &support).unwrap();
    }
}
