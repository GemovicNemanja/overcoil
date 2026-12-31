//! The runtime's platform calls, kept here so the rest of the crate stays safe code: the user
//! ID, the login user's record, random bytes, a connection's peer credentials, opening a file
//! without following a symbolic link, the session and process group each run starts in with the
//! signals that stop it, the seam behind which the approval endpoint's peer is
//! identified and its code signature verified, the keychain behind the store's key-store
//! interface, the platform's notifier with the main-thread loop that receives a click on a
//! notification, and the Full Disk Access probe.

use std::ffi::CStr;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::net::UnixStream;

use overcoil_engine::environment::LoginUser;
use overcoil_engine::process::{GroupSignal, Groups};
#[cfg(target_os = "macos")]
use overcoil_store::keys::{KeyItem, KeyStoreError, SecretFailure, SecretStoreError, SecretValue};
use overcoil_store::keys::{KeyStore, UnavailableKeyStore};

#[cfg(target_os = "macos")]
use crate::notifications;
use crate::notifications::{Notifier, SilentNotifier};

/// The signing identifier the approval endpoint expects of the app's trusted backend
/// (`spec/protocol/transport.md`). Every Overcoil executable takes its own identifier under
/// `dev.overcoil.` (`spec/decisions/0002-sign-everything-with-one-identity.md`).
pub const APP_IDENTIFIER: &str = "dev.overcoil.app";

/// The runtime's own signing identifier.
pub const RUNTIME_IDENTIFIER: &str = "dev.overcoil.runtime";

/// The kernel's identity for the process at the other end of an approval-endpoint connection,
/// as the verifier established it. Comparing two of these says whether the same process still
/// holds the connection; on macOS it is the audit token, whose generation counter changes when
/// a process ID is reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIdentity(pub Vec<u8>);

/// Why a peer is refused. Every variant is answered with `approval_channel_rejected`; the
/// variant is what the runtime records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerRejection {
    /// The kernel gave no identity for the connection.
    IdentityUnavailable(String),
    /// The peer's user differs from the runtime's.
    UserDiffers,
    /// The code-signing subsystem has no code object for the peer.
    CodeNotFound(i32),
    /// The running image fails the requirement: unsigned, ad-hoc, another team or identifier.
    DynamicCheckFailed(i32),
    /// The code on disk, nested code and resources included, fails the requirement.
    StaticCheckFailed(i32),
    /// The process holding the connection is not the one that was verified.
    PeerReplaced,
    /// This platform has no verifier, so no peer is ever accepted.
    NoVerifier,
}

impl fmt::Display for PeerRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IdentityUnavailable(detail) => write!(f, "peer identity unavailable: {detail}"),
            Self::UserDiffers => f.write_str("peer user differs"),
            Self::CodeNotFound(status) => write!(f, "no code object for the peer ({status})"),
            Self::DynamicCheckFailed(status) => {
                write!(f, "the running image fails the requirement ({status})")
            }
            Self::StaticCheckFailed(status) => {
                write!(f, "the code on disk fails the requirement ({status})")
            }
            Self::PeerReplaced => f.write_str("the process holding the connection was replaced"),
            Self::NoVerifier => f.write_str("this platform has no peer verifier"),
        }
    }
}

impl PeerRejection {
    /// The rejection's kind, as the runtime log's `peer_refused` names it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::IdentityUnavailable(_) => "identity_unavailable",
            Self::UserDiffers => "user_differs",
            Self::CodeNotFound(_) => "code_not_found",
            Self::DynamicCheckFailed(_) => "dynamic_check_failed",
            Self::StaticCheckFailed(_) => "static_check_failed",
            Self::PeerReplaced => "peer_replaced",
            Self::NoVerifier => "no_verifier",
        }
    }

    /// The runtime log's `peer_refused` event: the kind and the code-signing status, never the
    /// text an identity failure carries.
    pub fn log_event(&self) -> crate::runtime_log::Event {
        crate::runtime_log::Event::PeerRefused {
            kind: self.kind(),
            status: match self {
                Self::CodeNotFound(status)
                | Self::DynamicCheckFailed(status)
                | Self::StaticCheckFailed(status) => Some(*status),
                _ => None,
            },
        }
    }
}

/// Identifies the process behind an approval-endpoint connection from the kernel's record of
/// it and verifies its code signature (`spec/protocol/transport.md`). The runtime calls
/// [`verify`](Self::verify) before it reads a frame and [`same_peer`](Self::same_peer) before
/// it acts on each human decision. Tests substitute an implementation; a build that can ship
/// gets the platform's, chosen by [`peer_verifier`].
pub trait PeerVerifier: Send + Sync {
    fn verify(&self, socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection>;
    fn same_peer(&self, socket: BorrowedFd<'_>, identity: &PeerIdentity) -> bool;
}

/// Why the platform's verifier could not be built, which refuses to serve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerVerifierError {
    /// The runtime's own code signature could not be read.
    OwnSignatureUnreadable(i32),
    /// The runtime's signature carries no team identifier, so it could never tell the app
    /// from anything else.
    NoTeam,
    /// The requirement text did not compile.
    RequirementInvalid(i32),
}

impl fmt::Display for PeerVerifierError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OwnSignatureUnreadable(status) => {
                write!(f, "the runtime\u{2019}s own code signature could not be read ({status})")
            }
            Self::NoTeam => f.write_str(
                "the runtime\u{2019}s code signature carries no team identifier, so it cannot verify the app",
            ),
            Self::RequirementInvalid(status) => {
                write!(f, "the peer requirement did not compile ({status})")
            }
        }
    }
}

impl std::error::Error for PeerVerifierError {}

/// The verifier for a platform without code-signature identity: every peer is refused, so the
/// approval endpoint accepts nothing and the runtime fails closed.
#[derive(Debug, Clone, Copy, Default)]
pub struct RejectingPeerVerifier;

impl PeerVerifier for RejectingPeerVerifier {
    fn verify(&self, _socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection> {
        Err(PeerRejection::NoVerifier)
    }

    fn same_peer(&self, _socket: BorrowedFd<'_>, _identity: &PeerIdentity) -> bool {
        false
    }
}

#[cfg(target_os = "macos")]
impl PeerVerifier for overcoil_platform_macos::peer::AuditTokenVerifier {
    fn verify(&self, socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection> {
        use overcoil_platform_macos::peer::Rejection;
        self.verify(socket)
            .map(|token| PeerIdentity(token.bytes().to_vec()))
            .map_err(|rejection| match rejection {
                Rejection::NoAuditToken(error) => {
                    PeerRejection::IdentityUnavailable(error.to_string())
                }
                Rejection::PeerUserDiffers => PeerRejection::UserDiffers,
                Rejection::GuestNotFound(status) | Rejection::StaticCodeUnavailable(status) => {
                    PeerRejection::CodeNotFound(status)
                }
                Rejection::DynamicCheckFailed(status) => PeerRejection::DynamicCheckFailed(status),
                Rejection::StaticCheckFailed(status) => PeerRejection::StaticCheckFailed(status),
            })
    }

    fn same_peer(&self, socket: BorrowedFd<'_>, identity: &PeerIdentity) -> bool {
        overcoil_platform_macos::peer::peer_audit_token(socket)
            .is_ok_and(|token| token.bytes().as_slice() == identity.0.as_slice())
    }
}

/// The release verifier a build that can ship uses (`crate::updater::ReleaseVerifier`). On macOS
/// it runs `verify_release_bundle` from the installed bundle's own sealed `bundle-checks.sh`
/// (`overcoil_platform_macos::release::verify_release`); elsewhere every bundle is refused.
pub fn release_verifier() -> Arc<dyn crate::updater::ReleaseVerifier> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(crate::updater::SealedChecks::new(
            overcoil_platform_macos::release::verify_release,
        ))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(crate::updater::Unverified)
    }
}

/// The verifier a build that can ship uses. On macOS it judges peers against the runtime's own
/// team and [`APP_IDENTIFIER`], and a runtime whose signature carries no team gets an error
/// and refuses to serve. Elsewhere every peer is refused.
pub fn peer_verifier() -> Result<Arc<dyn PeerVerifier>, PeerVerifierError> {
    #[cfg(target_os = "macos")]
    {
        use overcoil_platform_macos::peer::{AuditTokenVerifier, VerifierError};
        AuditTokenVerifier::from_own_signature(APP_IDENTIFIER)
            .map(|verifier| Arc::new(verifier) as Arc<dyn PeerVerifier>)
            .map_err(|error| match error {
                VerifierError::OwnSignatureUnreadable(status) => {
                    PeerVerifierError::OwnSignatureUnreadable(status)
                }
                VerifierError::NoTeam => PeerVerifierError::NoTeam,
                VerifierError::RequirementInvalid(status) => {
                    PeerVerifierError::RequirementInvalid(status)
                }
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(Arc::new(RejectingPeerVerifier))
    }
}

/// The notifications this process can post, and whether it must serve the main thread for a
/// click on one to reach it.
pub struct PlatformNotifications {
    pub notifier: Arc<dyn Notifier>,
    /// True when the notifier is the platform's and its delegate waits on the main thread's
    /// run loop; the binary then serves on another thread and gives the main thread to
    /// [`serve_main_thread`].
    pub needs_main_thread: bool,
}

/// The helper's notification client and its one request for the person's permission.
#[cfg(target_os = "macos")]
struct UserNotifications {
    client: overcoil_platform_macos::notify::Notifications,
    request: notifications::OneRequest<UserPermission>,
    observer: Arc<std::sync::OnceLock<notifications::ReadObserver>>,
}

#[cfg(target_os = "macos")]
impl UserNotifications {
    fn new(client: overcoil_platform_macos::notify::Notifications) -> Self {
        Self {
            request: notifications::OneRequest::new(UserPermission(client.clone())),
            client,
            observer: Arc::default(),
        }
    }
}

/// The framework's settings and request, as the one request reaches them.
#[cfg(target_os = "macos")]
struct UserPermission(overcoil_platform_macos::notify::Notifications);

#[cfg(target_os = "macos")]
impl notifications::Permission for UserPermission {
    fn read(&self) -> Option<notifications::NotificationState> {
        // Read without a dialog; the framework answers in milliseconds, and a read that doesn't
        // answer keeps the state last read.
        Some(state_of(self.0.authorization(STATE_TIMEOUT).ok()?))
    }

    fn ask(&self, answered: notifications::Answered) -> bool {
        use notifications::Answer;
        use overcoil_platform_macos::notify::{Authorization, RequestError};
        let answered = move |error: Option<RequestError>| {
            answered(match error {
                None => Answer::Given,
                Some(error) => {
                    eprintln!(
                        "overcoil-runtime: macOS answered the notification request with an error: {error}"
                    );
                    Answer::Error
                }
            });
        };
        // The request returns at once; the system's prompt waits for the person, and the
        // framework reports the answer to `answered`.
        match self.0.request_authorization(STATE_TIMEOUT, answered) {
            Ok(Authorization::NotDetermined) => true,
            Ok(_) => false,
            Err(error) => {
                eprintln!("overcoil-runtime: the notification request was not sent: {error}");
                false
            }
        }
    }
}

#[cfg(target_os = "macos")]
impl Notifier for UserNotifications {
    fn post(&self, notice: &notifications::Notice) {
        let judge = self.request.judge();
        let observer = Arc::clone(&self.observer);
        self.client.post(
            &notice.item,
            &notice.opens,
            &notice.title,
            &notice.body,
            move |authorization| {
                if let Some(observer) = observer.get() {
                    observer(judge(state_of(authorization)));
                }
            },
        );
    }

    fn withdraw(&self, items: &[String]) {
        self.client.withdraw(items);
    }

    fn delivered(&self) -> Option<Vec<String>> {
        self.client.delivered(STATE_TIMEOUT).ok()
    }

    fn state(&self) -> Option<notifications::NotificationState> {
        self.request.state()
    }

    fn on_read(&self, observer: notifications::ReadObserver) {
        // Called once, at the start; a second observer would change nothing.
        let _ = self.observer.set(observer);
    }

    fn request(&self) -> Option<notifications::NotificationState> {
        self.request.request()
    }

    fn open(&self, item: &str) -> bool {
        match self.client.open_item(item) {
            Ok(()) => true,
            Err(error) => {
                eprintln!("overcoil-runtime: the app did not open: {error}");
                false
            }
        }
    }
}

/// How the settings the framework reports read as Overcoil's states.
#[cfg(target_os = "macos")]
fn state_of(
    authorization: overcoil_platform_macos::notify::Authorization,
) -> notifications::NotificationState {
    use notifications::NotificationState;
    use overcoil_platform_macos::notify::Authorization;
    match authorization {
        Authorization::Authorized => NotificationState::Authorized,
        Authorization::NotDetermined => NotificationState::NotAsked,
        Authorization::Denied | Authorization::Provisional | Authorization::Other(_) => {
            NotificationState::Off
        }
    }
}

/// How long a read of the notification settings waits for the framework.
#[cfg(target_os = "macos")]
const STATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);

/// The macOS client, only when this process is the helper's bundle: anything else, a bare
/// executable or the CLI's `serve`, must never reach the framework (decision 0009).
#[cfg(target_os = "macos")]
fn helper_client() -> Option<overcoil_platform_macos::notify::Notifications> {
    overcoil_platform_macos::notify::Notifications::for_bundle(
        RUNTIME_IDENTIFIER,
        notifications::ITEM_URL_PREFIX,
    )
    .ok()
}

/// The notifier the binary uses. On macOS, inside the helper's bundle, it is the
/// UserNotifications client with the click delegate installed; everywhere else it posts
/// nothing.
pub fn notifications() -> PlatformNotifications {
    #[cfg(target_os = "macos")]
    if let Some(client) = helper_client() {
        client.install_delegate();
        return PlatformNotifications {
            notifier: Arc::new(UserNotifications::new(client)),
            needs_main_thread: true,
        };
    }
    PlatformNotifications {
        notifier: Arc::new(SilentNotifier),
        needs_main_thread: false,
    }
}

/// Serves the main thread for the rest of the process's life, so the notification center's
/// delegate receives clicks. When the application is asked to quit it calls `on_quit` there if
/// the quit ends the session, as loginwindow's does at logout once the helper has held off sudden
/// termination, and `on_refused` for any other quit, which it refuses
/// (`overcoil_platform_macos::termination`). It never returns; the process ends by exiting from
/// another thread.
pub fn serve_main_thread(
    on_quit: Box<dyn Fn() + Send + Sync>,
    on_refused: Box<dyn Fn() + Send + Sync>,
) -> ! {
    #[cfg(target_os = "macos")]
    {
        overcoil_platform_macos::notify::run_application(
            overcoil_platform_macos::termination::QuitHandlers {
                stop: on_quit,
                refused: on_refused,
            },
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        // No application is asked to quit here; signals stop the runtime.
        drop((on_quit, on_refused));
        loop {
            std::thread::park();
        }
    }
}

/// The Full Disk Access probe of the helper's bundle: one byte of the system privacy database,
/// read from this process, and the privacy daemon's change notification (decision 0008).
#[cfg(target_os = "macos")]
struct PrivacyDatabaseProbe;

#[cfg(target_os = "macos")]
impl crate::access::AccessProbe for PrivacyDatabaseProbe {
    fn probe(&self) -> overcoil_protocol::ops::FullDiskAccess {
        use overcoil_platform_macos::access::{Grant, probe};
        match probe() {
            Grant::Granted => overcoil_protocol::ops::FullDiskAccess::Granted,
            Grant::Missing => overcoil_protocol::ops::FullDiskAccess::Missing,
        }
    }

    fn watch(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Result<(), String> {
        use overcoil_platform_macos::access::{ACCESS_CHANGED, watch};
        watch(ACCESS_CHANGED, on_change).map_err(|error| error.to_string())
    }
}

/// The Full Disk Access probe the binary uses. Only the helper's bundle probes: the privacy
/// daemon judges the process responsible for the reader, which for the helper is
/// `Overcoil.app` and for anything a terminal started is the terminal, so another process's
/// answer would say nothing about Overcoil's grant (decision 0008). Every other process and
/// platform gets [`crate::access::Unchecked`].
pub fn access_probe() -> Arc<dyn crate::access::AccessProbe> {
    #[cfg(target_os = "macos")]
    if overcoil_platform_macos::notify::main_bundle_identifier().as_deref()
        == Some(RUNTIME_IDENTIFIER)
    {
        return Arc::new(PrivacyDatabaseProbe);
    }
    Arc::new(crate::access::Unchecked)
}

/// The platform's part of a run without approval on macOS: the disclaimed spawn, the code
/// directory hash of a program on disk and the team of a bundle's signature (decision 0025), and
/// a command bundle's signature (decision 0065), privacy records and preflight (decision 0028).
#[cfg(target_os = "macos")]
struct DisclaimedRuns {
    /// The team this process's signature names, none for an ad-hoc build, which then can't tell
    /// a bundle of its own team from another.
    team: Option<String>,
    /// The probe program `runtime.privacy_grants` has a program replace itself with: this
    /// executable, when it is the helper's, which answers [`crate::privacy::PREFLIGHT_OPTION`].
    probe: Option<PathBuf>,
}

#[cfg(target_os = "macos")]
struct DisclaimedSpawner;

#[cfg(target_os = "macos")]
impl overcoil_engine::process::DisclaimedSpawn for DisclaimedSpawner {
    fn spawn(
        &self,
        invocation: &overcoil_engine::process::Invocation,
    ) -> io::Result<overcoil_engine::process::Spawned> {
        use overcoil_platform_macos::spawn;
        use std::os::unix::process::ExitStatusExt;
        let started = spawn::spawn_disclaimed(
            &invocation.executable,
            &invocation.args,
            &invocation.cwd,
            &invocation.env,
        )?;
        let pid = started.pid;
        Ok(overcoil_engine::process::Spawned {
            pid,
            stdout: started.stdout,
            stderr: started.stderr,
            wait: Box::new(move || spawn::wait(pid).map(std::process::ExitStatus::from_raw)),
        })
    }
}

#[cfg(target_os = "macos")]
impl crate::unapproved::Platform for DisclaimedRuns {
    fn spawner(&self) -> Arc<dyn overcoil_engine::process::DisclaimedSpawn> {
        Arc::new(DisclaimedSpawner)
    }

    fn code_directory_hash(&self, path: &Path) -> Option<Vec<u8>> {
        overcoil_platform_macos::peer::file_code(path)
            .ok()?
            .code_directory_hash
    }

    fn signed_by_own_team(&self, bundle: &Path) -> bool {
        let Some(team) = &self.team else {
            return true;
        };
        match overcoil_platform_macos::peer::file_code(bundle) {
            Ok(code) => code.signing.team.as_deref() == Some(team.as_str()),
            Err(_) => true,
        }
    }

    fn verified_signature(&self, path: &Path) -> Option<crate::unapproved::Signature> {
        let code = overcoil_platform_macos::peer::verified_code(path).ok()?;
        Some(crate::unapproved::Signature {
            identifier: code.signing.identifier,
            team: code.signing.team,
            code_directory_hash: code.code_directory_hash?,
        })
    }

    fn sign_bundle(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
        overcoil_platform_macos::privacy::sign_bundle(bundle, identifier)
    }

    fn forget(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
        overcoil_platform_macos::privacy::forget(bundle, identifier)
    }

    fn preflight(
        &self,
        program: &Path,
        env: &std::collections::BTreeMap<String, String>,
    ) -> Result<crate::privacy::Answers, String> {
        let probe = self.probe.as_ref().ok_or_else(|| {
            "this runtime isn\u{2019}t the helper, which holds the probe program".to_owned()
        })?;
        preflight_from(program, probe, env)
    }
}

/// What macOS would answer `program` for each service the privacy probe asks about: `program`,
/// a Bash, started disclaimed from `/` with the environment `env`, replaces itself with `probe`,
/// an executable that answers [`crate::privacy::PREFLIGHT_OPTION`], whose answers are then
/// `program`'s. An error says it can't tell.
#[cfg(target_os = "macos")]
pub fn preflight_from(
    program: &Path,
    probe: &Path,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<crate::privacy::Answers, String> {
    let stdout = bounded_output(program, &crate::privacy::arguments(probe), env)?;
    crate::privacy::read_answers(&stdout)
        .ok_or_else(|| "the probe program didn\u{2019}t answer for every service".to_owned())
}

/// How long the privacy probe of one program may take before it is ended.
#[cfg(target_os = "macos")]
const PREFLIGHT_BOUND: std::time::Duration = std::time::Duration::from_secs(10);

/// Starts `program` with `args` disclaimed, from `/` with the environment `env`, standard input
/// on the null device and standard error discarded, and answers what it wrote on standard output
/// once it ended within [`PREFLIGHT_BOUND`]; past it, its group is ended and nothing is answered.
#[cfg(target_os = "macos")]
fn bounded_output(
    program: &Path,
    args: &[String],
    env: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<u8>, String> {
    use overcoil_platform_macos::spawn;
    let started = spawn::spawn_disclaimed_with(
        program,
        args,
        Path::new("/"),
        env,
        spawn::Input::Null,
        spawn::Errors::Discarded,
    )
    .map_err(|error| format!("the probe didn\u{2019}t start: {error}"))?;
    let pid = started.pid;
    let stdout = started.stdout;
    let reader = std::thread::spawn(move || {
        let mut output = Vec::new();
        let _ = File::from(stdout)
            .take(overcoil_engine::probe::MAX_PROBE_OUTPUT as u64)
            .read_to_end(&mut output);
        output
    });
    let deadline = std::time::Instant::now() + PREFLIGHT_BOUND;
    let status = loop {
        match spawn::try_wait(pid) {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok(None) | Err(_) => {
                let _ = spawn::kill_group(pid);
                let _ = spawn::wait(pid);
                break None;
            }
        }
    };
    let output = reader
        .join()
        .map_err(|_| "the probe\u{2019}s output couldn\u{2019}t be read".to_owned())?;
    match status {
        Some(0) => Ok(output),
        Some(status) => Err(format!("the probe ended with wait status {status}")),
        None => Err(format!(
            "the probe didn\u{2019}t finish within {PREFLIGHT_BOUND:?}"
        )),
    }
}

/// The probe program's answer, when the helper's executable is started with
/// [`crate::privacy::PREFLIGHT_OPTION`] and `services`: a line for each service the probe asks
/// about, with what `TCCAccessPreflight` answers this process, and exit status 0; 1 when the call
/// is missing, which says it can't tell. It raises no dialog and writes no record.
pub fn preflight_main(services: &[String]) -> u8 {
    #[cfg(target_os = "macos")]
    {
        let mut answered = Vec::new();
        for service in services {
            match overcoil_platform_macos::privacy::preflight(service) {
                Ok(answer) => answered.push((service.as_str(), answer)),
                Err(_) => return 1,
            }
        }
        print!("{}", crate::privacy::write_answers(&answered));
        0
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = services;
        1
    }
}

/// The platform's part of a run without approval, where this macOS release can start a process
/// with its responsibility disclaimed; none elsewhere, and then every command needs approval
/// (decision 0025).
pub fn unapproved() -> Option<Arc<dyn crate::unapproved::Platform>> {
    #[cfg(target_os = "macos")]
    if overcoil_platform_macos::spawn::disclaim_available() {
        let team = overcoil_platform_macos::peer::own_signing_info()
            .ok()
            .and_then(|own| own.team);
        let probe = (overcoil_platform_macos::process::main_bundle_identifier().as_deref()
            == Some(RUNTIME_IDENTIFIER))
        .then(|| std::env::current_exe().ok())
        .flatten();
        return Some(Arc::new(DisclaimedRuns { team, probe }));
    }
    None
}

/// The process macOS holds responsible for `pid`, which a run without approval is for itself and
/// everything below it; none where the platform can't say.
pub fn responsible_pid(pid: u32) -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        overcoil_platform_macos::spawn::responsible_pid(pid)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// The keychain services the chain key and head, whose accounts are the store's names for them
/// (`overcoil_store::keys::KeyItem::as_str`), and the secret slots, whose accounts are the
/// slots' names, are filed under. The adapter names them, since the uninstall's removal of
/// Overcoil's items reaches the same services from the app.
#[cfg(target_os = "macos")]
pub use overcoil_platform_macos::keychain::{CHAIN_KEYCHAIN_SERVICE, SECRET_KEYCHAIN_SERVICE};

/// The macOS keychain as the store's key store: generic passwords under
/// [`CHAIN_KEYCHAIN_SERVICE`] and [`SECRET_KEYCHAIN_SERVICE`] in one keychain, every call
/// non-interactive. A status code travels in the error's detail, never an item's bytes.
#[cfg(target_os = "macos")]
pub struct KeychainKeyStore {
    chain: overcoil_platform_macos::keychain::Keychain,
    secrets: overcoil_platform_macos::keychain::Keychain,
}

#[cfg(target_os = "macos")]
impl KeychainKeyStore {
    /// The user's default keychain, which is the login keychain.
    pub fn default_keychain() -> Result<Self, overcoil_platform_macos::keychain::KeychainError> {
        use overcoil_platform_macos::keychain::Keychain;
        Ok(Self {
            chain: Keychain::default_keychain(CHAIN_KEYCHAIN_SERVICE)?,
            secrets: Keychain::default_keychain(SECRET_KEYCHAIN_SERVICE)?,
        })
    }

    /// The keychain file at `path`, which must exist.
    pub fn at_path(path: &Path) -> Result<Self, overcoil_platform_macos::keychain::KeychainError> {
        use overcoil_platform_macos::keychain::Keychain;
        Ok(Self {
            chain: Keychain::at_path(path, CHAIN_KEYCHAIN_SERVICE)?,
            secrets: Keychain::at_path(path, SECRET_KEYCHAIN_SERVICE)?,
        })
    }
}

/// Which `secret_unavailable` reason a keychain status is: no keychain to reach is
/// `keychain_missing`, and every other refusal, a lookup that would need a person included, is
/// `keychain_locked`.
#[cfg(target_os = "macos")]
fn secret_failure(error: overcoil_platform_macos::keychain::KeychainError) -> SecretStoreError {
    use overcoil_platform_macos::keychain::{ERR_SEC_INVALID_KEYCHAIN, ERR_SEC_NO_SUCH_KEYCHAIN};
    let failure = if [ERR_SEC_NO_SUCH_KEYCHAIN, ERR_SEC_INVALID_KEYCHAIN].contains(&error.0) {
        SecretFailure::Missing
    } else {
        SecretFailure::Locked
    };
    SecretStoreError {
        failure,
        detail: error.to_string(),
    }
}

#[cfg(target_os = "macos")]
impl KeyStore for KeychainKeyStore {
    fn read(&self, item: KeyItem) -> Result<Option<Vec<u8>>, KeyStoreError> {
        self.chain
            .read(item.as_str())
            .map_err(|error| KeyStoreError {
                item,
                detail: error.to_string(),
            })
    }

    fn write(&self, item: KeyItem, bytes: &[u8]) -> Result<(), KeyStoreError> {
        self.chain
            .write(item.as_str(), bytes)
            .map_err(|error| KeyStoreError {
                item,
                detail: error.to_string(),
            })
    }

    fn read_secret(&self, slot: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        match self.secrets.read(slot).map_err(secret_failure)? {
            None => Ok(None),
            // Overcoil writes only UTF-8, so other bytes are an item it cannot use.
            Some(bytes) => String::from_utf8(bytes)
                .map(|text| Some(SecretValue::new(text)))
                .map_err(|_| SecretStoreError {
                    failure: SecretFailure::Locked,
                    detail: "the item is not UTF-8".to_owned(),
                }),
        }
    }

    fn write_secret(&self, slot: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        self.secrets
            .write(slot, value.expose().as_bytes())
            .map_err(secret_failure)
    }

    fn delete_secret(&self, slot: &str) -> Result<(), SecretStoreError> {
        self.secrets.delete(slot).map_err(secret_failure)
    }
}

/// The key store a build that can ship uses: on macOS the login keychain, and in a debug build
/// the keychain file `keychain_file` names instead when one is given, which is how a `macos`
/// test keeps its items out of the login keychain. A keychain that cannot be reached gives a
/// store that is in lockdown with `key_unreadable`, as does every other platform, which has no
/// keychain at all. Nothing here reads or writes an item; the store does, through the result.
pub fn key_store(keychain_file: Option<&Path>) -> Arc<dyn KeyStore> {
    #[cfg(target_os = "macos")]
    {
        #[cfg(debug_assertions)]
        if let Some(file) = keychain_file {
            return match KeychainKeyStore::at_path(file) {
                Ok(keychain) => Arc::new(keychain),
                Err(_) => Arc::new(UnavailableKeyStore),
            };
        }
        let _ = keychain_file;
        match KeychainKeyStore::default_keychain() {
            Ok(keychain) => Arc::new(keychain),
            Err(_) => Arc::new(UnavailableKeyStore),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = keychain_file;
        Arc::new(UnavailableKeyStore)
    }
}

/// The user ID the runtime runs as.
#[expect(
    unsafe_code,
    reason = "getuid is a C library call, and the standard library exposes no user ID"
)]
pub fn current_uid() -> u32 {
    // SAFETY: getuid takes no arguments, cannot fail and reads no memory the caller owns.
    unsafe { libc::getuid() }
}

/// The login user's home directory and short name, from the user database, never from the
/// environment (`spec/protocol/transport.md`).
#[expect(
    unsafe_code,
    reason = "getpwuid_r is the C library's user database lookup, and the standard library has none"
)]
pub fn login_user() -> io::Result<LoginUser> {
    let mut buffer = vec![0u8; 16 * 1024];
    // SAFETY: all zeros is a valid passwd, null pointers and zero integers, and getpwuid_r
    // fills it before anything reads it.
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer names memory this function owns for the whole call; the buffer's
    // length is passed beside it, and the result pointer is read only when the call reported
    // success and set it to the passwd record inside that buffer.
    let status = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut passwd,
            buffer.as_mut_ptr().cast::<libc::c_char>(),
            buffer.len(),
            &mut result,
        )
    };
    if status != 0 || result.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the user database has no record for this user",
        ));
    }
    // SAFETY: getpwuid_r succeeded, so pw_dir and pw_name point at NUL-terminated strings
    // inside the buffer, which outlives these reads.
    let (home, name) = unsafe {
        (
            CStr::from_ptr(passwd.pw_dir).to_string_lossy().into_owned(),
            CStr::from_ptr(passwd.pw_name)
                .to_string_lossy()
                .into_owned(),
        )
    };
    Ok(LoginUser {
        home: PathBuf::from(home),
        name,
    })
}

/// Takes an exclusive, non-blocking record lock on the whole file. `Ok(true)` when this process
/// now holds it and `Ok(false)` when another process does.
///
/// A record lock belongs to the process, not to the open file description: a child the runtime
/// forks never holds it, so a command spawned between `fork` and `exec` cannot keep a second
/// runtime out, and the kernel releases it when the process exits however it exits. Two
/// descriptions inside one process never conflict, which the caller handles; and any close of
/// the file by this process releases it, so the runtime opens its lock file exactly once.
#[expect(
    unsafe_code,
    reason = "fcntl record locks are a C library call, and the standard library's file locks are description locks that a forked child shares"
)]
pub fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    // SAFETY: a zeroed flock is a valid value for every platform's layout; the fields set below
    // are named, so the layout difference between platforms does not matter.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as libc::c_short;
    lock.l_whence = libc::SEEK_SET as libc::c_short;
    lock.l_start = 0;
    lock.l_len = 0;
    // SAFETY: the descriptor is open for the file's lifetime, and fcntl reads the flock through a
    // pointer that outlives the call.
    let result = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &raw const lock) };
    if result == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EACCES | libc::EAGAIN) => Ok(false),
        _ => Err(error),
    }
}

/// A run's process group (`spec/environment/baseline.md`): the process starts a new session,
/// which makes it the leader of a new process group with no controlling terminal, and the
/// runner's signals go to that group and nowhere else.
///
/// On macOS the process starts through `posix_spawn` with `POSIX_SPAWN_SETSID`
/// (`overcoil_platform_macos::spawn::spawn_in_session`), never a fork: a forked child of the
/// many-threaded runtime runs libSystem's fork handlers, which can kill it before it execs when
/// another thread held a lock they take, and the run then ends killed with no output. Elsewhere
/// the standard library forks and the child calls `setsid` before it execs.
pub struct ProcessGroups;

impl Groups for ProcessGroups {
    #[cfg(target_os = "macos")]
    fn spawn(
        &self,
        invocation: &overcoil_engine::process::Invocation,
        errors: overcoil_engine::process::Errors,
    ) -> io::Result<overcoil_engine::process::Spawned> {
        use overcoil_platform_macos::spawn;
        use std::os::unix::process::ExitStatusExt;
        let started = spawn::spawn_in_session(
            &invocation.executable,
            &invocation.args,
            &invocation.cwd,
            &invocation.env,
            match errors {
                overcoil_engine::process::Errors::Piped => spawn::Errors::Piped,
                overcoil_engine::process::Errors::Discarded => spawn::Errors::Discarded,
            },
        )?;
        let pid = started.pid;
        Ok(overcoil_engine::process::Spawned {
            pid,
            stdout: started.stdout,
            stderr: started.stderr,
            wait: Box::new(move || spawn::wait(pid).map(std::process::ExitStatus::from_raw)),
        })
    }

    #[cfg(not(target_os = "macos"))]
    #[expect(
        unsafe_code,
        reason = "setsid must run in the child between fork and exec, which only a pre-exec hook reaches"
    )]
    fn spawn(
        &self,
        invocation: &overcoil_engine::process::Invocation,
        errors: overcoil_engine::process::Errors,
    ) -> io::Result<overcoil_engine::process::Spawned> {
        use std::os::unix::process::CommandExt;
        let mut command = overcoil_engine::process::standard_command(invocation, errors);
        // SAFETY: the hook runs in the forked child before exec, where only async-signal-safe
        // calls are allowed. setsid is one, and the closure allocates nothing, takes no lock and
        // reads errno only when setsid failed. It captures nothing.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        overcoil_engine::process::Spawned::from_child(command.spawn()?)
    }

    fn signal(&self, group: u32, signal: GroupSignal) -> io::Result<()> {
        let signal = match signal {
            GroupSignal::Terminate => libc::SIGTERM,
            GroupSignal::Kill => libc::SIGKILL,
        };
        signal_group(run_group(group)?, signal)
    }

    fn occupied(&self, group: u32) -> bool {
        let Ok(group) = run_group(group) else {
            return false;
        };
        match signal_group(group, 0) {
            Ok(()) => true,
            // A process of the group that the runtime may not signal is still in it.
            Err(error) => error.raw_os_error() == Some(libc::EPERM),
        }
    }
}

/// Who macOS holds responsible for a program the runtime starts: the runtime, whose Full Disk
/// Access an approved run uses, or the program itself, for one that runs code no approval covers
/// (`spec/decisions/0029-start-the-programs-overcoil-runs-for-itself-disclaimed.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Responsibility {
    /// The runtime's own: [`ProcessGroups`].
    Runtime,
    /// Disclaimed: [`DisclaimedGroups`].
    Disclaimed,
}

/// The process groups that start programs under `responsibility`.
pub fn groups(responsibility: Responsibility) -> Arc<dyn Groups> {
    match responsibility {
        Responsibility::Runtime => Arc::new(ProcessGroups),
        Responsibility::Disclaimed => Arc::new(DisclaimedGroups),
    }
}

/// [`ProcessGroups`] whose leader starts with its responsibility disclaimed
/// (`overcoil_platform_macos::spawn::spawn_disclaimed_with`), so macOS's privacy checks judge the
/// program and everything it starts as themselves and the helper's Full Disk Access reaches none
/// of it: a doctor probe, which starts whatever program a profile's `PATH` names, and the version
/// probe of the Bash copy a run without approval starts. Where the disclaim call is missing nothing
/// starts. Elsewhere no process has a responsible process, and it starts as [`ProcessGroups`]
/// starts a run.
pub struct DisclaimedGroups;

impl Groups for DisclaimedGroups {
    #[cfg(target_os = "macos")]
    fn spawn(
        &self,
        invocation: &overcoil_engine::process::Invocation,
        errors: overcoil_engine::process::Errors,
    ) -> io::Result<overcoil_engine::process::Spawned> {
        use overcoil_platform_macos::spawn;
        use std::os::unix::process::ExitStatusExt;
        let started = spawn::spawn_disclaimed_with(
            &invocation.executable,
            &invocation.args,
            &invocation.cwd,
            &invocation.env,
            spawn::Input::Null,
            match errors {
                overcoil_engine::process::Errors::Piped => spawn::Errors::Piped,
                overcoil_engine::process::Errors::Discarded => spawn::Errors::Discarded,
            },
        )?;
        let pid = started.pid;
        Ok(overcoil_engine::process::Spawned {
            pid,
            stdout: started.stdout,
            stderr: started.stderr,
            wait: Box::new(move || spawn::wait(pid).map(std::process::ExitStatus::from_raw)),
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn spawn(
        &self,
        invocation: &overcoil_engine::process::Invocation,
        errors: overcoil_engine::process::Errors,
    ) -> io::Result<overcoil_engine::process::Spawned> {
        ProcessGroups.spawn(invocation, errors)
    }

    fn signal(&self, group: u32, signal: GroupSignal) -> io::Result<()> {
        ProcessGroups.signal(group, signal)
    }

    fn occupied(&self, group: u32) -> bool {
        ProcessGroups.occupied(group)
    }
}

/// A group ID a run's process can have. Zero would name the runtime's own group and one
/// launchd's, so neither is ever signalled, and neither is the runtime's own group.
fn run_group(group: u32) -> io::Result<libc::pid_t> {
    match libc::pid_t::try_from(group) {
        Ok(group) if group > 1 && group != own_group() => Ok(group),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{group} is not a run\u{2019}s process group"),
        )),
    }
}

#[expect(
    unsafe_code,
    reason = "getpgrp is a C library call, and the standard library exposes no process group"
)]
fn own_group() -> libc::pid_t {
    // SAFETY: getpgrp takes no arguments, cannot fail and reads no memory the caller owns.
    unsafe { libc::getpgrp() }
}

#[expect(
    unsafe_code,
    reason = "killpg is the C library's call for signalling a process group, which the standard library lacks"
)]
fn signal_group(group: libc::pid_t, signal: libc::c_int) -> io::Result<()> {
    // SAFETY: killpg takes two integers and reads no memory; `run_group` checked that the group
    // is neither the runtime's own nor one of the system's.
    if unsafe { libc::killpg(group, signal) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The macOS product version, such as `15.3.1`, read from the system's version file, or
/// `unknown` where there is none: a repair package states it as a fact about the Mac and never
/// needs it to be right to be safe.
pub fn macos_version() -> String {
    std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist")
        .ok()
        .and_then(|plist| product_version(&plist))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// The `ProductVersion` string of a version property list.
fn product_version(plist: &str) -> Option<String> {
    let after = &plist[plist.find("<key>ProductVersion</key>")? + 25..];
    let start = after.find("<string>")? + 8;
    let end = after[start..].find("</string>")? + start;
    let version = after[start..end].trim();
    (!version.is_empty() && version.len() <= 64 && version.bytes().all(|b| b.is_ascii_graphic()))
        .then(|| version.to_owned())
}

/// Where the executables a runtime serves from sit in the app bundle, relative to its
/// `Contents` directory: the helper launchd starts (decision 0004) and the command-line tool
/// whose `serve` runs the same code, as `scripts/embed-executables.sh` places them.
const BUNDLED_EXECUTABLES: [&str; 2] = [
    "Library/LoginItems/OvercoilRuntime.app/Contents/MacOS/OvercoilRuntime",
    "Helpers/overcoil",
];

/// The bundled Bash directory relative to the app bundle's `Contents` directory (decision 0006).
const BUNDLED_BASH_DIR: &str = "Resources/bash";

/// The bundled Bash directory of the app bundle holding `executable`, when `executable` is the
/// helper or the command-line tool at its place inside an `.app` bundle
/// (`spec/environment/bash.md`, where the runtime finds it). Any other path, a relative one or
/// one with a `..` component included, has none. It reads nothing: whether the directory holds
/// an executable Bash is [`overcoil_engine::bash::executable`]'s to say.
pub fn bash_dir_in_bundle(executable: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if !executable.is_absolute()
        || executable
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return None;
    }
    BUNDLED_EXECUTABLES.iter().find_map(|place| {
        let place = Path::new(place);
        if !executable.ends_with(place) {
            return None;
        }
        let contents = executable.ancestors().nth(place.components().count())?;
        let app = contents.parent()?.file_name()?.to_str()?;
        let in_app = contents.file_name()? == "Contents"
            && app.len() > ".app".len()
            && app.ends_with(".app");
        in_app.then(|| contents.join(BUNDLED_BASH_DIR))
    })
}

/// [`bash_dir_in_bundle`] for an executable path with its symbolic links resolved, so the
/// command-line tool reached through the link the install script makes finds its own bundle's
/// Bash. A path that doesn't resolve has none.
pub fn bash_dir_of_executable(executable: &Path) -> Option<PathBuf> {
    bash_dir_in_bundle(&std::fs::canonicalize(executable).ok()?)
}

/// The bundled Bash directory of this process's bundle: on macOS the one
/// [`bash_dir_of_executable`] finds for the running executable, and none elsewhere or for an
/// executable outside the app bundle, such as a cargo-built one.
pub fn bundled_bash_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::current_exe()
            .ok()
            .and_then(|executable| bash_dir_of_executable(&executable))
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// The bundled Bash directory a runtime serves with: the one it was started with, which is how
/// development and tests name one, else its own bundle's ([`bundled_bash_dir`]). Launchd starts
/// the helper with no arguments, so an installed runtime always takes its bundle's. No other
/// Bash is ever looked for: with neither, the runtime has no directory and runs no `bash` block.
pub fn bash_dir(named: Option<PathBuf>) -> Option<PathBuf> {
    named.or_else(bundled_bash_dir)
}

/// Fills a buffer from the kernel's random source.
pub fn random_bytes(buffer: &mut [u8]) -> io::Result<()> {
    File::open("/dev/urandom")?.read_exact(buffer)
}

/// Opens a file for reading without following a symbolic link at its last component: a link
/// there fails with the platform's "too many links" error, which a managed write reports as an
/// escape from its root.
pub fn open_no_follow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// Whether an error is the one [`open_no_follow`] gives for a symbolic link.
pub fn is_symlink_refusal(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}

/// What the kernel reports of a live process: when it started, in Unix milliseconds, its parent,
/// its process group and its user. A process that has ended, a zombie included, has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessInfo {
    pub started_at_ms: i64,
    pub parent: u32,
    pub group: u32,
    pub uid: u32,
}

/// The kernel's record of process `pid`, or none when no live process has that ID or the
/// platform keeps no such record. The start time is what identifies the process together with its
/// ID, so a reused ID is never taken for the process that had it before
/// (`spec/storage/transactions.md`, started).
pub fn process_info(pid: u32) -> Option<ProcessInfo> {
    let pid = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0)?;
    kernel_process_info(pid)
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "proc_pidinfo is the only interface to the kernel's record of another process"
)]
fn kernel_process_info(pid: libc::pid_t) -> Option<ProcessInfo> {
    /// `SZOMB` in the kernel's `proc.h`: the process has exited and waits to be reaped.
    const ZOMBIE: u32 = 5;
    // SAFETY: proc_bsdinfo is plain old data, so the all-zero value is a valid one.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: the buffer is a proc_bsdinfo this function owns, and its exact size is passed
    // beside it, so the kernel writes nothing outside it.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast::<libc::c_void>(),
            size,
        )
    };
    if written != size || info.pbi_status == ZOMBIE {
        return None;
    }
    let seconds = i64::try_from(info.pbi_start_tvsec).ok()?;
    let micros = i64::try_from(info.pbi_start_tvusec).ok()?;
    Some(ProcessInfo {
        started_at_ms: seconds.checked_mul(1_000)?.checked_add(micros / 1_000)?,
        parent: info.pbi_ppid,
        group: info.pbi_pgid,
        uid: info.pbi_uid,
    })
}

#[cfg(target_os = "linux")]
fn kernel_process_info(pid: libc::pid_t) -> Option<ProcessInfo> {
    use std::os::unix::fs::MetadataExt;
    let dir = PathBuf::from(format!("/proc/{pid}"));
    let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
    // The command name is in parentheses and may hold anything, so the fields are read from after
    // the last closing one: the state is field 3, the parent 4, the group 5, the start 22.
    let fields: Vec<&str> = stat
        .get(stat.rfind(')')? + 1..)?
        .split_whitespace()
        .collect();
    if fields.first() == Some(&"Z") {
        return None;
    }
    let parent = fields.get(1)?.parse().ok()?;
    let group = fields.get(2)?.parse().ok()?;
    let ticks: i64 = fields.get(19)?.parse().ok()?;
    let uid = std::fs::metadata(&dir).ok()?.uid();
    let boot_seconds: i64 = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    let hertz = i64::from(clock_ticks_per_second()?);
    Some(ProcessInfo {
        started_at_ms: boot_seconds
            .checked_mul(1_000)?
            .checked_add(ticks.checked_mul(1_000)? / hertz)?,
        parent,
        group,
        uid,
    })
}

#[cfg(target_os = "linux")]
#[expect(
    unsafe_code,
    reason = "sysconf is the C library's call for the clock tick rate, which the standard library lacks"
)]
fn clock_ticks_per_second() -> Option<u32> {
    // SAFETY: sysconf takes an integer and reads no memory the caller owns.
    let hertz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u32::try_from(hertz).ok().filter(|hertz| *hertz > 0)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn kernel_process_info(_pid: libc::pid_t) -> Option<ProcessInfo> {
    None
}

/// The user ID of the process at the other end of a connection, from the kernel's record of it.
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    stream.peer_cred().map(|cred| cred.uid())
}

/// The process ID at the other end of a connection, from the kernel's record of it: the process
/// that connected, or none when the kernel names none.
pub fn peer_pid(stream: &UnixStream) -> Option<u32> {
    stream
        .peer_cred()
        .ok()
        .and_then(|cred| cred.pid())
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
}

/// Reads a clock the kernel keeps, in milliseconds, or none when it can't be read.
#[expect(
    unsafe_code,
    reason = "clock_gettime is the only interface to the boot clocks, which the standard library hides"
)]
fn clock_ms(clock: libc::clockid_t) -> Option<i64> {
    let mut spec = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `spec` is a valid timespec the call writes into, and it lives for the call.
    if unsafe { libc::clock_gettime(clock, &raw mut spec) } != 0 {
        return None;
    }
    spec.tv_sec
        .checked_mul(1000)?
        .checked_add(spec.tv_nsec / 1_000_000)
}

/// The clock that counts time asleep and the one that doesn't, and the boot session they count
/// from: `CLOCK_MONOTONIC` and `CLOCK_UPTIME_RAW` with `kern.bootsessionuuid` on macOS
/// (decision 0001), `CLOCK_BOOTTIME` and `CLOCK_MONOTONIC` with the kernel's boot ID on Linux.
#[cfg(target_os = "macos")]
fn boot_clocks() -> Option<(i64, i64, String)> {
    Some((
        clock_ms(libc::CLOCK_MONOTONIC)?,
        clock_ms(libc::CLOCK_UPTIME_RAW)?,
        sysctl_text(c"kern.bootsessionuuid")?,
    ))
}

#[cfg(target_os = "linux")]
fn boot_clocks() -> Option<(i64, i64, String)> {
    Some((
        clock_ms(libc::CLOCK_BOOTTIME)?,
        clock_ms(libc::CLOCK_MONOTONIC)?,
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()?
            .trim()
            .to_owned(),
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn boot_clocks() -> Option<(i64, i64, String)> {
    None
}

/// A string the kernel reports by name through `sysctl`.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "sysctlbyname is the only interface to the kernel's boot session"
)]
fn sysctl_text(name: &CStr) -> Option<String> {
    let mut buffer = [0u8; 128];
    let mut length: libc::size_t = buffer.len();
    // SAFETY: `name` is NUL-terminated, `buffer` holds `length` bytes the call may write, and
    // `length` is updated to the bytes written; no new value is set.
    let status = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &raw mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return None;
    }
    let bytes = buffer.get(..length)?;
    let text = bytes.split(|b| *b == 0).next()?;
    std::str::from_utf8(text).ok().map(str::to_owned)
}

/// The scheduler's clock reading at `wall_ms`. Where the boot clocks can't be read, they take
/// the wall clock's value, so the reading shows neither sleep nor a clock set.
pub fn clock_readings(wall_ms: i64) -> crate::clock::Readings {
    match boot_clocks() {
        Some((continuous_ms, uptime_ms, boot)) => crate::clock::Readings {
            wall_ms,
            continuous_ms,
            uptime_ms,
            boot,
        },
        None => crate::clock::Readings {
            wall_ms,
            continuous_ms: wall_ms,
            uptime_ms: wall_ms,
            boot: String::new(),
        },
    }
}

/// The clock a flow's deadline, a park's end and an offer's end are measured on, and the boot
/// session it counts from (decision 0017, point 5): mach continuous time, read as
/// `CLOCK_MONOTONIC_RAW`, on macOS, and `CLOCK_BOOTTIME` on Linux, both of which count time
/// asleep and move with no change of the wall clock.
#[cfg(target_os = "macos")]
fn flow_continuous() -> Option<(i64, String)> {
    Some((
        clock_ms(libc::CLOCK_MONOTONIC_RAW)?,
        sysctl_text(c"kern.bootsessionuuid")?,
    ))
}

#[cfg(target_os = "linux")]
fn flow_continuous() -> Option<(i64, String)> {
    boot_clocks().map(|(continuous_ms, _, boot)| (continuous_ms, boot))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn flow_continuous() -> Option<(i64, String)> {
    None
}

/// The flow's clock at `wall_ms`. Where the continuous clock can't be read, it takes the wall
/// clock's value in an unnamed boot session, so a deadline then moves with the wall clock.
pub fn flow_clock(wall_ms: i64) -> overcoil_store::flows::FlowClock {
    let (continuous_ms, boot) = flow_continuous().unwrap_or((wall_ms, String::new()));
    overcoil_store::flows::FlowClock {
        boot,
        continuous_ms,
        wall_ms,
    }
}

/// How long FSEvents gathers events after the first of a burst, which it delivers at once; the
/// runtime's own debounce (`crate::watching::Debounce`) decides when a burst is over.
#[cfg(target_os = "macos")]
const FSEVENTS_LATENCY: std::time::Duration = std::time::Duration::from_millis(100);

/// The registered roots' file-system events on macOS: an FSEvents stream over the roots.
#[cfg(target_os = "macos")]
struct FsEventsWatcher;

#[cfg(target_os = "macos")]
impl crate::watching::Watch for overcoil_platform_macos::fsevents::Stream {}

#[cfg(target_os = "macos")]
impl crate::watching::RootWatcher for FsEventsWatcher {
    fn watch(
        &self,
        paths: &[PathBuf],
        sink: crate::watching::Sink,
    ) -> Result<Box<dyn crate::watching::Watch>, String> {
        use crate::watching::Change;
        let stream =
            overcoil_platform_macos::fsevents::watch(paths, FSEVENTS_LATENCY, move |events| {
                sink(
                    events
                        .into_iter()
                        .map(|event| {
                            if event.watched_path_changed() {
                                Change::Moved
                            } else if event.must_scan_again() {
                                Change::Lost
                            } else {
                                Change::At(event.path)
                            }
                        })
                        .collect(),
                );
            })
            .map_err(|error| error.to_string())?;
        Ok(Box::new(stream))
    }
}

/// The watcher the binaries use: FSEvents on macOS, which needs no permission and shows no
/// dialog, and [`crate::watching::Unwatched`] on every other platform.
pub fn root_watcher() -> Arc<dyn crate::watching::RootWatcher> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(FsEventsWatcher)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(crate::watching::Unwatched)
    }
}

/// The power assertions the binaries use: IOKit's `PreventUserIdleSystemSleep` on macOS, which
/// needs no permission and shows nothing, and [`crate::awake::Unavailable`] on every other
/// platform.
pub fn power_assertions() -> Arc<dyn crate::awake::PowerAssertions> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(IdleSleep)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(crate::awake::Unavailable)
    }
}

/// Whether the screen is locked, for `confirmations.drop_on_screen_lock`: the login session's
/// own report on macOS, and a screen never locked on every other platform, which has none to
/// drop a confirmation for.
pub fn screen_lock() -> Arc<dyn crate::presence_settings::ScreenLock> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(SessionScreen)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(crate::presence_settings::NeverLocked)
    }
}

/// The login session's screen lock, through the platform adapter.
#[cfg(target_os = "macos")]
struct SessionScreen;

#[cfg(target_os = "macos")]
impl crate::presence_settings::ScreenLock for SessionScreen {
    fn locked(&self) -> bool {
        overcoil_platform_macos::screen::locked()
    }
}

/// The name `pmset -g assertions` shows beside the runtime's assertion.
#[cfg(target_os = "macos")]
const ASSERTION_NAME: &str = "Overcoil keeps this Mac awake while something runs";

/// IOKit's idle-sleep assertion, through the platform adapter.
#[cfg(target_os = "macos")]
struct IdleSleep;

#[cfg(target_os = "macos")]
impl crate::awake::PowerAssertions for IdleSleep {
    fn prevent_idle_sleep(&self) -> Result<crate::awake::Held, String> {
        overcoil_platform_macos::power::IdleSleepAssertion::take(ASSERTION_NAME)
            .map(|assertion| Box::new(assertion) as crate::awake::Held)
            .map_err(|error| error.to_string())
    }
}

/// The scheduler's wait on this platform: on macOS a kqueue holding a timer on the clock that
/// counts sleep with the clock and time zone notifications (decision 0001) and the power state
/// notification, and reading the dark wake from IOKit (decision 0041); where that can't be set
/// up, and on every other platform, a timed wait on the process's own clock, which a nudge ends
/// early, always fully awake.
pub fn waiter() -> Arc<dyn crate::clock::Waiter> {
    #[cfg(target_os = "macos")]
    if let Some(waiter) = kqueue::KqueueWaiter::new() {
        return Arc::new(waiter);
    }
    Arc::new(TimedWaiter::default())
}

/// A wait on the process's own clock, ended early by a nudge. Its clock stops while the machine
/// sleeps, so a deadline that passes during sleep is reached late; the scheduler's cap on every
/// wait bounds how late.
#[derive(Default)]
pub struct TimedWaiter {
    nudged: std::sync::Mutex<bool>,
    wake: std::sync::Condvar,
}

impl crate::clock::Waiter for TimedWaiter {
    fn wait_until(&self, deadline_ms: i64, now_ms: i64) {
        let wait = std::time::Duration::from_millis(
            u64::try_from(deadline_ms.saturating_sub(now_ms)).unwrap_or(0),
        );
        let nudged = self
            .nudged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut nudged, _) = self
            .wake
            .wait_timeout_while(nudged, wait, |nudged| !*nudged)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *nudged = false;
    }

    fn nudge(&self) {
        *self
            .nudged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        self.wake.notify_all();
    }
}

#[cfg(target_os = "macos")]
mod kqueue {
    //! The kqueue wait of decision 0001: a one-shot `EVFILT_TIMER` with
    //! `NOTE_MACH_CONTINUOUS_TIME`, which keeps counting while the Mac sleeps, a notify(3)
    //! descriptor for each of the clock and time zone notifications, and an `EVFILT_USER` event
    //! that a nudge triggers. Decision 0041 adds the power state notification, which ends a wait
    //! when a dark wake becomes a full wake, and reads the dark wake from IOKit.
    //!
    //! libnotify owns a descriptor it hands out: `notify_cancel` of its token closes it, so a
    //! waiter cancels its tokens and never closes the descriptors itself. Every registration and
    //! cancellation in the process goes through [`NOTIFY`], and none uses `NOTIFY_REUSE`: its
    //! lookup of the descriptor reads libnotify's table without the library's lock, and a
    //! registration on another thread at the same moment crashed a test process with SIGSEGV
    //! inside `notify_register_file_descriptor`.

    use std::ffi::CStr;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::sync::{Mutex, PoisonError};

    /// The notifications the system posts when the wall clock is set and when the time zone
    /// changes (`notify_keys.h`).
    const NOTIFICATIONS: [&CStr; 2] = [c"com.apple.system.clock_set", c"com.apple.system.timezone"];

    /// Held for every notify(3) registration and cancellation this process makes.
    static NOTIFY: Mutex<()> = Mutex::new(());

    const NUDGE: libc::uintptr_t = 1;
    const TIMER: libc::uintptr_t = 2;

    #[expect(
        unsafe_code,
        reason = "notify(3) is a C interface the libc crate doesn't declare"
    )]
    unsafe extern "C" {
        fn notify_register_file_descriptor(
            name: *const libc::c_char,
            notify_fd: *mut libc::c_int,
            flags: libc::c_int,
            out_token: *mut libc::c_int,
        ) -> u32;
        fn notify_cancel(token: libc::c_int) -> u32;
    }

    /// One notification's registration: the token, and the descriptor libnotify owns, which
    /// cancelling the token closes.
    struct Registration {
        token: libc::c_int,
        fd: RawFd,
    }

    impl Registration {
        #[expect(unsafe_code, reason = "notify(3) is a C interface")]
        fn new(name: &CStr) -> Option<Self> {
            Self::made_by(
                |fd, token| {
                    // SAFETY: `name` is NUL-terminated; `fd` and `token` are valid for writes.
                    // Without NOTIFY_REUSE the call creates a descriptor and reads nothing
                    // through `fd`.
                    unsafe { notify_register_file_descriptor(name.as_ptr(), fd, 0, token) }
                },
                |token| {
                    // SAFETY: `made_by` passes only a token a successful call handed out, once,
                    // under the lock it already holds.
                    unsafe {
                        notify_cancel(token);
                    }
                },
            )
        }

        /// Registers through `register`, which writes the descriptor and the token and answers
        /// libnotify's status, holding [`NOTIFY`] for the call. A `Registration` is made only
        /// once the call succeeded with a descriptor: dropping one takes [`NOTIFY`] to cancel its
        /// token, so a value made for a refused call would wait on the lock this thread holds,
        /// for ever, and every later registration or cancellation in the process with it. A
        /// call that succeeded without a descriptor still handed out a token, which goes to
        /// `cancel` directly, under the lock already held.
        fn made_by(
            register: impl FnOnce(&mut libc::c_int, &mut libc::c_int) -> u32,
            cancel: impl FnOnce(libc::c_int),
        ) -> Option<Self> {
            let _held = NOTIFY.lock().unwrap_or_else(PoisonError::into_inner);
            let mut fd: libc::c_int = -1;
            let mut token: libc::c_int = 0;
            if register(&mut fd, &mut token) != 0 {
                return None;
            }
            if fd < 0 {
                cancel(token);
                return None;
            }
            Some(Self { token, fd })
        }
    }

    impl Drop for Registration {
        #[expect(unsafe_code, reason = "notify(3) is a C interface")]
        fn drop(&mut self) {
            let _held = NOTIFY.lock().unwrap_or_else(PoisonError::into_inner);
            // SAFETY: the token is one this registration received and cancels once; libnotify
            // closes the descriptor, which nothing else here closes.
            unsafe {
                notify_cancel(self.token);
            }
        }
    }

    pub struct KqueueWaiter {
        /// Declared first, so it is dropped before the registrations whose descriptors it
        /// watches are closed.
        queue: OwnedFd,
        /// The clock and time zone notifications; empty when they could not be registered, and
        /// the wait's cap then bounds how late a clock change is noticed. The power state
        /// notification follows them when it could be registered; without it the scheduler's
        /// short wait in a dark wake bounds how late a full wake is noticed.
        notifications: Vec<Registration>,
    }

    fn event(
        ident: libc::uintptr_t,
        filter: i16,
        flags: u16,
        fflags: u32,
        data: isize,
    ) -> libc::kevent {
        libc::kevent {
            ident,
            filter,
            flags,
            fflags,
            data,
            udata: std::ptr::null_mut(),
        }
    }

    #[expect(
        unsafe_code,
        reason = "kqueue and kevent are the only interface to the continuous-time timer"
    )]
    fn change(queue: &OwnedFd, changes: &[libc::kevent]) -> bool {
        let count = libc::c_int::try_from(changes.len()).unwrap_or(0);
        // SAFETY: `changes` holds `count` initialized events; no events are received, so the
        // output list is empty and the call returns at once.
        unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                changes.as_ptr(),
                count,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            ) >= 0
        }
    }

    impl KqueueWaiter {
        #[expect(
            unsafe_code,
            reason = "kqueue is a C interface the standard library lacks"
        )]
        pub fn new() -> Option<Self> {
            // SAFETY: kqueue takes no arguments; a negative result is an error.
            let raw = unsafe { libc::kqueue() };
            if raw < 0 {
                return None;
            }
            // SAFETY: `raw` is a descriptor this process just opened and owns alone.
            let queue = unsafe { OwnedFd::from_raw_fd(raw) };
            if !change(
                &queue,
                &[event(
                    NUDGE,
                    libc::EVFILT_USER,
                    libc::EV_ADD | libc::EV_CLEAR,
                    0,
                    0,
                )],
            ) {
                return None;
            }
            // Both or neither: a waiter that hears one of the two notifications would miss the
            // other without a word.
            let mut notifications: Vec<Registration> = NOTIFICATIONS
                .iter()
                .map(|name| Registration::new(name))
                .collect::<Option<_>>()
                .unwrap_or_default();
            notifications.extend(Registration::new(
                overcoil_platform_macos::power::POWER_STATE_CHANGED,
            ));
            for registration in &notifications {
                let ident = libc::uintptr_t::try_from(registration.fd).unwrap_or(0);
                if !change(
                    &queue,
                    &[event(ident, libc::EVFILT_READ, libc::EV_ADD, 0, 0)],
                ) {
                    return None;
                }
            }
            Some(Self {
                queue,
                notifications,
            })
        }

        /// Reads the tokens a notification left on its descriptor, so it doesn't stay readable.
        #[expect(unsafe_code, reason = "reading notify(3) tokens from a raw descriptor")]
        fn drain(&self, ident: libc::uintptr_t, available: isize) {
            let Some(registration) = self.notifications.iter().find(|registration| {
                libc::uintptr_t::try_from(registration.fd).ok() == Some(ident)
            }) else {
                return;
            };
            let mut buffer = [0u8; 64];
            let mut left = usize::try_from(available).unwrap_or(0);
            while left > 0 {
                let want = left.min(buffer.len());
                // SAFETY: `buffer` holds at least `want` writable bytes, and the descriptor stays
                // open while its registration is held.
                let read = unsafe { libc::read(registration.fd, buffer.as_mut_ptr().cast(), want) };
                if read <= 0 {
                    return;
                }
                left = left.saturating_sub(usize::try_from(read).unwrap_or(left));
            }
        }
    }

    impl crate::clock::Waiter for KqueueWaiter {
        #[expect(unsafe_code, reason = "waiting on the kqueue")]
        fn wait_until(&self, deadline_ms: i64, now_ms: i64) {
            let after =
                isize::try_from(deadline_ms.saturating_sub(now_ms).max(1)).unwrap_or(isize::MAX);
            let arm = [event(
                TIMER,
                libc::EVFILT_TIMER,
                libc::EV_ADD | libc::EV_ONESHOT,
                libc::NOTE_MACH_CONTINUOUS_TIME,
                after,
            )];
            let mut received = [event(0, 0, 0, 0, 0)];
            // SAFETY: `arm` holds one initialized event and `received` room for one; the call
            // blocks until an event arrives and writes at most one.
            let count = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    arm.as_ptr(),
                    1,
                    received.as_mut_ptr(),
                    1,
                    std::ptr::null(),
                )
            };
            if count == 1 && received[0].filter == libc::EVFILT_READ {
                self.drain(received[0].ident, received[0].data);
            }
        }

        fn nudge(&self) {
            change(
                &self.queue,
                &[event(NUDGE, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER, 0)],
            );
        }

        fn power(&self) -> crate::clock::Power {
            use overcoil_platform_macos::power::{PowerState, power_state};
            match power_state() {
                PowerState::FullWake => crate::clock::Power::FullyAwake,
                PowerState::DarkWake => crate::clock::Power::DarkWake,
                PowerState::Asleep => crate::clock::Power::Asleep,
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// libnotify can refuse a registration, as with its status 19, and a value
        /// made for the refusal would take [`NOTIFY`] again on drop and wait for ever. The
        /// refusal here is the stand-in's, so nothing reaches notifyd. It runs on a thread of
        /// its own, so a lock taken twice fails the test instead of hanging it; the bound is one
        /// no healthy run reaches, since the call returns at once.
        /// Runs `made_by` with the stand-ins on a thread of its own and answers whether it made
        /// a registration and the tokens it cancelled, or `None` when it did not return within a
        /// bound no healthy run reaches. A registration made here is forgotten, never dropped,
        /// so its token never reaches notifyd.
        fn made_on_a_thread(
            register: impl FnOnce(&mut libc::c_int, &mut libc::c_int) -> u32 + Send + 'static,
        ) -> Option<(bool, Vec<libc::c_int>)> {
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut cancelled = Vec::new();
                let made = Registration::made_by(register, |token| cancelled.push(token));
                let was_made = made.is_some();
                std::mem::forget(made);
                let _ = sent.send((was_made, cancelled));
            });
            received
                .recv_timeout(std::time::Duration::from_secs(60))
                .ok()
        }

        /// libnotify can refuse a registration, as with its status 19, and a value
        /// made for the refusal would take [`NOTIFY`] again on drop and wait for ever. The
        /// refusal here is the stand-in's, so nothing reaches notifyd. It runs on a thread of
        /// its own, so a lock taken twice fails the test instead of hanging it; the bound is one
        /// no healthy run reaches, since the call returns at once.
        #[test]
        fn a_refused_registration_makes_nothing_and_returns() {
            let (made, cancelled) = made_on_a_thread(|fd, token| {
                *fd = 7;
                *token = 41;
                19
            })
            .expect("a refused registration returns without taking the lock it holds");
            assert!(!made, "a refused registration makes nothing to cancel");
            assert!(
                cancelled.is_empty(),
                "a refused call handed out no token to cancel"
            );
        }

        /// A call that succeeds without a descriptor handed out a token all the same. It is
        /// cancelled once, directly, and no registration is made whose drop would take
        /// [`NOTIFY`] again on the thread holding it.
        #[test]
        fn a_registration_without_a_descriptor_cancels_its_token_and_returns() {
            let (made, cancelled) = made_on_a_thread(|fd, token| {
                *fd = -1;
                *token = 41;
                0
            })
            .expect("a registration without a descriptor returns without taking the lock it holds");
            assert!(!made, "a registration without a descriptor makes nothing");
            assert_eq!(
                cancelled,
                vec![41],
                "the token the call handed out is cancelled exactly once"
            );
        }

        mod macos {
            use super::super::*;
            use crate::clock::Waiter;

            /// A waiter registers the power state notification beside the clock and time zone
            /// ones, and reads the Mac running the test as fully awake: its graphics system is
            /// on in a full wake whether or not a display is attached or asleep.
            #[test]
            #[ignore = "registers with notifyd and reads IOKit; run with make test-macos"]
            fn a_waiter_hears_the_power_state_and_reads_a_full_wake() {
                let waiter = KqueueWaiter::new().expect("a kqueue with its registrations");
                assert_eq!(waiter.notifications.len(), NOTIFICATIONS.len() + 1);
                assert_eq!(waiter.power(), crate::clock::Power::FullyAwake);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The flow's clock keeps the wall clock it was given, and on the platforms that have a
    /// continuous clock names the boot session and never runs backwards between two readings.
    #[test]
    fn the_flow_clock_counts_on_within_one_boot_session() {
        let first = flow_clock(5);
        let second = flow_clock(3);
        assert_eq!((first.wall_ms, second.wall_ms), (5, 3));
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert!(!first.boot.is_empty());
            assert_eq!(first.boot, second.boot);
            assert!(second.continuous_ms >= first.continuous_ms);
        }
    }

    #[test]
    fn the_product_version_is_read_from_a_version_property_list() {
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t\
                     <key>ProductVersion</key>\n\t<string>15.3.1</string>\n</dict>";
        assert_eq!(product_version(plist).as_deref(), Some("15.3.1"));
        assert_eq!(product_version("<dict></dict>"), None);
        let empty = "<key>ProductVersion</key><string> </string>";
        assert_eq!(product_version(empty), None);
    }

    #[test]
    fn the_helper_and_the_tool_find_the_bash_of_the_bundle_holding_them() {
        let bash = Some(PathBuf::from(
            "/Users/someone/Applications/Overcoil.app/Contents/Resources/bash",
        ));
        let helper = "/Users/someone/Applications/Overcoil.app/Contents/Library/LoginItems/\
                      OvercoilRuntime.app/Contents/MacOS/OvercoilRuntime";
        assert_eq!(bash_dir_in_bundle(Path::new(helper)), bash);
        let tool = "/Users/someone/Applications/Overcoil.app/Contents/Helpers/overcoil";
        assert_eq!(bash_dir_in_bundle(Path::new(tool)), bash);
        let spaced = "/Volumes/A Disk/My Overcoil.app/Contents/Helpers/overcoil";
        assert_eq!(
            bash_dir_in_bundle(Path::new(spaced)),
            Some(PathBuf::from(
                "/Volumes/A Disk/My Overcoil.app/Contents/Resources/bash"
            ))
        );
    }

    #[test]
    fn an_executable_outside_the_bundle_layout_has_no_bash_directory() {
        for path in [
            // A cargo-built runtime and tool.
            "/Users/someone/overcoil/target/debug/overcoil-runtime",
            "/Users/someone/overcoil/target/release/overcoil",
            // The app's own executable, and an executable of another name in either place.
            "/Applications/Overcoil.app/Contents/MacOS/Overcoil",
            "/Applications/Overcoil.app/Contents/Helpers/overcoil-runtime",
            "/Applications/Overcoil.app/Contents/Library/LoginItems/Other.app/Contents/MacOS/OvercoilRuntime",
            // The right places, but not inside an app bundle.
            "/Applications/Overcoil/Contents/Helpers/overcoil",
            "/Applications/.app/Contents/Helpers/overcoil",
            "/Contents/Helpers/overcoil",
            "/Applications/Overcoil.app/Resources/Helpers/overcoil",
            // A relative path, and one that climbs out of where it names.
            "Overcoil.app/Contents/Helpers/overcoil",
            "/Applications/Overcoil.app/Contents/Helpers/../Helpers/overcoil",
            "/",
            "",
        ] {
            assert_eq!(bash_dir_in_bundle(Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn the_tool_reached_through_a_link_finds_its_bundles_bash() {
        let root = std::env::temp_dir().join(format!("oc-bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let helpers = root.join("Overcoil.app/Contents/Helpers");
        std::fs::create_dir_all(&helpers).unwrap();
        std::fs::write(helpers.join("overcoil"), "").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(helpers.join("overcoil"), bin.join("overcoil")).unwrap();
        std::os::unix::fs::symlink(helpers.join("absent"), bin.join("dangling")).unwrap();

        let expected = std::fs::canonicalize(&root)
            .unwrap()
            .join("Overcoil.app/Contents/Resources/bash");
        assert_eq!(
            bash_dir_of_executable(&bin.join("overcoil")),
            Some(expected.clone())
        );
        assert_eq!(
            bash_dir_of_executable(&helpers.join("overcoil")),
            Some(expected)
        );
        // A link whose target is gone, and a path where nothing is, resolve to nothing.
        assert_eq!(bash_dir_of_executable(&bin.join("dangling")), None);
        assert_eq!(bash_dir_of_executable(&bin.join("missing")), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_named_bash_directory_wins_and_a_test_binary_has_no_bundle_of_its_own() {
        let named = PathBuf::from("/somewhere/bash");
        assert_eq!(bash_dir(Some(named.clone())), Some(named));
        assert_eq!(bundled_bash_dir(), None);
        assert_eq!(bash_dir(None), None);
    }

    fn invocation(script: &str) -> overcoil_engine::process::Invocation {
        overcoil_engine::process::Invocation {
            executable: PathBuf::from("/bin/sh"),
            args: vec!["-c".to_owned(), script.to_owned()],
            cwd: PathBuf::from("/"),
            env: std::collections::BTreeMap::from([(
                "PATH".to_owned(),
                "/usr/bin:/bin".to_owned(),
            )]),
        }
    }

    /// A process [`ProcessGroups`] started, with its standard output to read.
    struct Isolated {
        pid: u32,
        stdout: File,
        stderr: Option<File>,
        wait: Box<dyn FnOnce() -> io::Result<std::process::ExitStatus> + Send>,
    }

    impl Isolated {
        fn id(&self) -> u32 {
            self.pid
        }

        fn output(&mut self) -> String {
            let mut out = String::new();
            self.stdout.read_to_string(&mut out).unwrap();
            out
        }

        fn wait(self) -> io::Result<std::process::ExitStatus> {
            (self.wait)()
        }
    }

    fn started(
        invocation: &overcoil_engine::process::Invocation,
        errors: overcoil_engine::process::Errors,
    ) -> Isolated {
        let spawned = ProcessGroups.spawn(invocation, errors).unwrap();
        Isolated {
            pid: spawned.pid,
            stdout: File::from(spawned.stdout),
            stderr: spawned.stderr.map(File::from),
            wait: spawned.wait,
        }
    }

    fn isolated(script: &str) -> Isolated {
        started(&invocation(script), overcoil_engine::process::Errors::Piped)
    }

    /// A run sees exactly its environment and working directory, reads end of file on standard
    /// input and writes to the two pipes. On macOS, where the spawn closes every descriptor it
    /// doesn't hand over, `lsof`, started with no pipe of its own, finds the shell holding only
    /// the standard three.
    #[test]
    fn a_run_gets_its_environment_working_directory_and_standard_descriptors() {
        let dir = std::env::temp_dir().join(format!("oc-spawned-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let held = if cfg!(target_os = "macos") {
            "/usr/sbin/lsof -a -p $$ -d 0-1023 -F f"
        } else {
            ":"
        };
        let mut run = invocation(&format!(
            "env | sort | tr '\\n' ' '; echo; pwd -P; \
             if read -r _; then echo input; else echo eof; fi; printf err >&2; {held}"
        ));
        run.env.insert("OC_ONLY".to_owned(), "this".to_owned());
        run.cwd.clone_from(&dir);
        let mut child = started(&run, overcoil_engine::process::Errors::Piped);
        let out = child.output();
        let mut err = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut err)
            .unwrap();
        assert!(child.wait().unwrap().success());
        let lines: Vec<&str> = out.lines().collect();
        let env: Vec<&str> = lines[0]
            .split_whitespace()
            .filter(|var| {
                ["PWD=", "SHLVL=", "_="]
                    .iter()
                    .all(|set| !var.starts_with(set))
            })
            .collect();
        assert_eq!(env, ["OC_ONLY=this", "PATH=/usr/bin:/bin"], "{out}");
        assert_eq!(
            Path::new(lines[1]),
            std::fs::canonicalize(&dir).unwrap(),
            "{out}"
        );
        assert_eq!(lines[2], "eof");
        assert_eq!(err, "err");
        if cfg!(target_os = "macos") {
            let held: Vec<&str> = lines[3..]
                .iter()
                .filter_map(|line| line.strip_prefix('f'))
                .collect();
            assert_eq!(
                held,
                ["0", "1", "2"],
                "no descriptor beyond the standard three"
            );
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A helper's standard error goes to the null device, and none is handed back.
    #[test]
    fn a_discarded_standard_error_goes_to_the_null_device() {
        let mut child = started(
            &invocation("printf lost >&2 && echo written"),
            overcoil_engine::process::Errors::Discarded,
        );
        assert!(child.stderr.is_none());
        let out = child.output();
        assert!(child.wait().unwrap().success());
        assert_eq!(out.trim(), "written");
    }

    /// A program that doesn't exist starts nothing and is an error.
    #[test]
    fn a_program_that_cant_start_is_an_error() {
        let mut run = invocation("");
        run.executable = PathBuf::from("/nonexistent/overcoil-test-program");
        let error = ProcessGroups
            .spawn(&run, overcoil_engine::process::Errors::Piped)
            .err()
            .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
    }

    fn ps(field: &str, pid: u32) -> String {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", &format!("{field}="), "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// The process leads a new group and has no controlling terminal: opening `/dev/tty` fails
    /// even when the tests run in a terminal. The probe runs in a subshell because a failed
    /// redirection on a special builtin ends a POSIX shell such as dash outright.
    #[test]
    fn a_run_leads_a_new_session_without_a_terminal() {
        let mut child =
            isolated("if (: < /dev/tty) 2>/dev/null; then echo terminal; else echo none; fi");
        let out = child.output();
        child.wait().unwrap();
        assert_eq!(out.trim(), "none");
    }

    /// The runner's signals reach the run's group, and the group is seen empty once the kernel
    /// has torn it down after its only process was reaped.
    #[test]
    fn the_group_is_signalled_and_seen_empty() {
        use std::os::unix::process::ExitStatusExt;
        let child = isolated("exec /bin/sleep 30");
        let group = child.id();
        assert_eq!(ps("pgid", group), group.to_string());
        assert!(ProcessGroups.occupied(group));
        ProcessGroups.signal(group, GroupSignal::Terminate).unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        // XNU can still find the group for a moment after its only process was reaped: under
        // load, `killpg` with signal 0 succeeded for up to about 2 ms after `wait` returned, with
        // no process left in it. The engine polls `occupied` for the same reason
        // (`overcoil_engine::process`), so the group has to be seen empty within a bound, not at
        // once.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while ProcessGroups.occupied(group) {
            assert!(
                std::time::Instant::now() < deadline,
                "the group still held a process a second after its only one was reaped"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn no_signal_reaches_the_runtimes_own_group_or_the_systems() {
        let own = u32::try_from(own_group()).unwrap();
        for group in [0, 1, own, u32::MAX] {
            assert!(ProcessGroups.signal(group, GroupSignal::Terminate).is_err());
            assert!(!ProcessGroups.occupied(group));
        }
    }

    #[test]
    fn a_nudge_ends_a_timed_wait_even_before_it_begins() {
        use crate::clock::Waiter;
        let waiter = TimedWaiter::default();
        waiter.nudge();
        // An hour's deadline returns at once: the nudge was kept for the wait.
        waiter.wait_until(3_600_000, 0);
    }

    /// Two readings with no sleep between them, as the scheduler compares them. Neither clock is
    /// ordered against the other: each is read separately and truncated to the millisecond, and
    /// on macOS the clock that counts sleep follows the time service's rate adjustments while
    /// the raw uptime clock does not, so on a machine that has not slept uptime can be the
    /// larger. What the scheduler uses is how their difference changes between readings, which
    /// stays far inside the tolerance that labels a sleep.
    fn assert_no_sleep_between_readings() {
        let first = clock_readings(1_772_442_240_000);
        let second = clock_readings(1_772_442_240_000);
        assert_eq!(first.wall_ms, 1_772_442_240_000);
        assert_eq!(first.boot, second.boot);
        let asleep =
            (second.continuous_ms - second.uptime_ms) - (first.continuous_ms - first.uptime_ms);
        assert!(
            asleep.abs() < crate::scheduler::STEP_TOLERANCE_MS,
            "{first:?} {second:?}"
        );
        assert_eq!(
            crate::scheduler::cause(Some(&first), &second, second.wall_ms),
            "late"
        );
    }

    #[test]
    fn readings_carry_the_wall_clock_given() {
        assert_no_sleep_between_readings();
    }

    /// Creates and deletes its own keychain file; never the login keychain.
    #[cfg(target_os = "macos")]
    mod macos {
        use super::*;
        use overcoil_platform_macos::keychain::DisposableKeychain;

        /// The groups a doctor probe and a run without approval's version probe start through:
        /// the leader is its own responsible process, and the group is signalled and seen as any
        /// run's; the runtime's own groups leave the leader the caller's.
        #[tokio::test]
        #[ignore = "starts processes with the disclaimed spawn; make test-macos runs it"]
        async fn disclaimed_groups_start_a_leader_that_is_its_own_responsible_process() {
            use overcoil_engine::process::{Errors, Invocation};
            let invocation = Invocation {
                executable: PathBuf::from("/bin/sleep"),
                args: vec!["30".to_owned()],
                cwd: PathBuf::from("/"),
                env: std::collections::BTreeMap::new(),
            };
            let disclaimed = groups(Responsibility::Disclaimed);
            let spawned = disclaimed.spawn(&invocation, Errors::Discarded).unwrap();
            let pid = spawned.pid;
            assert!(spawned.stderr.is_none());
            assert_eq!(responsible_pid(pid), Some(pid));
            assert!(disclaimed.occupied(pid));
            disclaimed.signal(pid, GroupSignal::Kill).unwrap();
            let status = (spawned.wait)().unwrap();
            assert!(!status.success());

            let runtime = groups(Responsibility::Runtime);
            let spawned = runtime.spawn(&invocation, Errors::Discarded).unwrap();
            let pid = spawned.pid;
            assert_ne!(responsible_pid(pid), Some(pid));
            runtime.signal(pid, GroupSignal::Kill).unwrap();
            (spawned.wait)().unwrap();
        }

        #[test]
        #[ignore = "registers with notifyd from many threads at once; run with make test-macos"]
        fn waiters_are_made_and_dropped_on_many_threads_at_once() {
            // Every thread starts at once, so the process's first registrations meet, as the
            // runtimes the tests of `tests/it/channel.rs` start together did when one crashed.
            let start = std::sync::Arc::new(std::sync::Barrier::new(16));
            let threads: Vec<_> = (0..16)
                .map(|_| {
                    let start = std::sync::Arc::clone(&start);
                    std::thread::spawn(move || {
                        start.wait();
                        for _ in 0..20 {
                            assert!(kqueue::KqueueWaiter::new().is_some());
                        }
                    })
                })
                .collect();
            for thread in threads {
                thread.join().unwrap();
            }
        }

        #[test]
        #[ignore = "waits on the kernel's continuous-time timer; run with make test-macos"]
        fn the_kqueue_waiter_wakes_for_its_deadline_and_a_nudge() {
            use crate::clock::Waiter;
            let waiter = kqueue::KqueueWaiter::new().expect("a kqueue with its registrations");
            waiter.nudge();
            let started = std::time::Instant::now();
            waiter.wait_until(3_600_000, 0);
            assert!(
                started.elapsed() < std::time::Duration::from_secs(5),
                "the nudge woke it"
            );
            let started = std::time::Instant::now();
            waiter.wait_until(50, 0);
            let waited = started.elapsed();
            assert!(waited >= std::time::Duration::from_millis(40), "{waited:?}");
            assert!(waited < std::time::Duration::from_secs(5), "{waited:?}");
            let readings = clock_readings(0);
            assert!(!readings.boot.is_empty(), "the boot session is read");
            assert_no_sleep_between_readings();
        }

        #[test]
        #[ignore = "creates a keychain file in a temporary directory; run with make test-macos"]
        fn secret_slots_round_trip_apart_from_the_chain_items_without_a_dialog() {
            let directory =
                std::env::temp_dir().join(format!("oc-secret-slots-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let disposable = DisposableKeychain::create(&directory).unwrap();
            let keys = KeychainKeyStore::at_path(disposable.path()).unwrap();
            let fake = SecretValue::new("fake-keychain-value-5e2d".to_owned());
            let rotated = SecretValue::new("fake-keychain-rotated-8a1f".to_owned());
            assert_eq!(keys.read_secret("key").unwrap(), None);
            keys.write_secret("key", &fake).unwrap();
            assert_eq!(keys.read_secret("key").unwrap(), Some(fake));
            assert_eq!(
                keys.read(KeyItem::Key).unwrap(),
                None,
                "a slot named like a chain item is another item"
            );
            keys.write(KeyItem::Key, &[3; 32]).unwrap();
            keys.write_secret("key", &rotated).unwrap();
            assert_eq!(keys.read_secret("key").unwrap(), Some(rotated));
            assert_eq!(keys.read(KeyItem::Key).unwrap(), Some(vec![3; 32]));
            keys.delete_secret("key").unwrap();
            keys.delete_secret("key").unwrap();
            assert_eq!(keys.read_secret("key").unwrap(), None);
            assert_eq!(keys.read(KeyItem::Key).unwrap(), Some(vec![3; 32]));
            let path = disposable.path().to_path_buf();
            drop(keys);
            drop(disposable);
            assert!(!path.exists());
            let _ = std::fs::remove_dir_all(&directory);
        }
    }

    /// A child's record names this process as its parent, its own group, this user and a start
    /// time that does not change between two reads; once it has been reaped there is none.
    #[test]
    fn a_live_process_is_identified_by_its_start_time() {
        let child = isolated("exec /bin/sleep 30");
        let pid = child.id();
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let info = process_info(pid).unwrap();
        assert_eq!(info.parent, std::process::id());
        assert_eq!(info.group, pid);
        assert_eq!(info.uid, current_uid());
        let started = u128::try_from(info.started_at_ms).unwrap();
        assert!(
            started <= before + 1_000 && started + 60_000 >= before,
            "{started} is near {before}"
        );
        assert_eq!(process_info(pid), Some(info), "the same record twice");
        ProcessGroups.signal(pid, GroupSignal::Kill).unwrap();
        child.wait().unwrap();
        assert_eq!(process_info(pid), None);
        assert_eq!(process_info(0), None);
        assert_eq!(process_info(u32::MAX), None);
    }

    #[test]
    fn record_locks_belong_to_the_process_not_the_description() {
        let path = std::env::temp_dir().join(format!("oc-lock-{}", std::process::id()));
        let first = File::create(&path).unwrap();
        // A write lock needs a descriptor open for writing.
        let second = File::options().write(true).open(&path).unwrap();
        // Two descriptions in one process never conflict, which is why the server keeps its own
        // registry of the lock files it holds.
        assert!(try_lock_exclusive(&first).unwrap());
        assert!(try_lock_exclusive(&second).unwrap());
        let _ = std::fs::remove_file(&path);
    }
}
