//! A disposable support directory and root per test, a client that speaks the protocol over
//! the real socket, and the fixtures the tests admit.
#![allow(
    dead_code,
    reason = "most modules that use it build only with debug assertions, so a release build leaves much of it unused"
)]

use std::collections::BTreeMap;
use std::fs;
use std::os::fd::BorrowedFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use overcoil_fixtures::Manifest;
use overcoil_format::{Document, parse_document};
use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::frame;
use overcoil_protocol::ops::FullDiskAccess;
use overcoil_runtime::access::AccessProbe;
use overcoil_runtime::awake::{Held, PowerAssertions};
use overcoil_runtime::base64;
use overcoil_runtime::clock::{Clock, Readings, SystemClock, Waiter};
use overcoil_runtime::notifications::{Notice, NotificationState, Notifier};
use overcoil_runtime::platform::{PeerIdentity, PeerRejection, PeerVerifier};
use overcoil_runtime::presence::CHALLENGE_LIFETIME_MS;
use overcoil_runtime::serve::{Config, RootConfig, Running, start};
use overcoil_runtime::watching::{Change, Pace, RootWatcher, Sink, Watch};
use overcoil_store::invocation::{BoundInputs, BoundValue, Scope};
use overcoil_store::keys::MemoryKeyStore;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::{OpenOptions, Store};
use overcoil_store::policy::{Admission, Payload, Policy, RootRegistration, SecretGrant};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

pub const NOW_MS: i64 = 1_772_442_240_000;

/// How long a test waits for anything the runtime does: an answer, an event, a run's end, a
/// timer armed, a lock on the store. Nothing here measures time; the bound only ends a test that
/// would otherwise hang, so it is one no passing run reaches even on a machine loaded many times
/// over, where the suite runs several times slower and a debug build's answer over tens of
/// thousands of rows takes tens of seconds (`AGENTS.md`, time bounds stay off the clock).
pub const BOUND: Duration = Duration::from_secs(600);

/// The store's database file at `path`, opened apart from the runtime's connection for a test to
/// read or write. It waits within [`BOUND`] for a lock the runtime holds, where a connection's
/// default wait of 5 seconds ends in `database is locked` on a loaded machine.
pub fn open_database(path: &Path) -> rusqlite::Result<rusqlite::Connection> {
    let connection = rusqlite::Connection::open(path)?;
    connection.busy_timeout(BOUND)?;
    Ok(connection)
}

/// A retention decision that leaves every limit of `command_id`'s scope, or the global one, at
/// the default or the global value.
pub fn retention(command_id: Option<String>) -> overcoil_store::policy::RetentionSettings {
    overcoil_store::policy::RetentionSettings {
        artifact_budget_bytes: None,
        artifact_max_age_ms: None,
        command_id,
        metadata_only: false,
        run_max_age_ms: None,
        run_max_count: None,
        run_max_output_bytes: None,
    }
}

/// The verifier tests substitute behind the platform interface: it accepts every peer while
/// `accept` holds, gives each connection the identity `next_identity` names, and reports a
/// peer as replaced while `replaced` holds.
#[derive(Default)]
pub struct FakeVerifier {
    pub accept: AtomicBool,
    pub replaced: AtomicBool,
    pub next_identity: Mutex<Vec<u8>>,
    pub verified: AtomicUsize,
}

impl FakeVerifier {
    pub fn accepting() -> Arc<Self> {
        let fake = Self::default();
        fake.accept.store(true, Ordering::SeqCst);
        *fake.next_identity.lock().unwrap() = vec![1];
        Arc::new(fake)
    }

    pub fn refusing() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl PeerVerifier for FakeVerifier {
    fn verify(&self, _socket: BorrowedFd<'_>) -> Result<PeerIdentity, PeerRejection> {
        self.verified.fetch_add(1, Ordering::SeqCst);
        if self.accept.load(Ordering::SeqCst) {
            Ok(PeerIdentity(self.next_identity.lock().unwrap().clone()))
        } else {
            Err(PeerRejection::DynamicCheckFailed(-67050))
        }
    }

    fn same_peer(&self, _socket: BorrowedFd<'_>, identity: &PeerIdentity) -> bool {
        !self.replaced.load(Ordering::SeqCst) && identity.0 == *self.next_identity.lock().unwrap()
    }
}

/// The notifier tests substitute behind the platform interface: it records every notice and
/// every item withdrawn, and posts and withdraws nothing; `delivered` is what it reports
/// Notification Center holds.
#[derive(Default)]
pub struct RecordingNotifier {
    notices: Mutex<Vec<Notice>>,
    withdrawn: Mutex<Vec<String>>,
    pub delivered: Mutex<Option<Vec<String>>>,
    /// Woken at each notice, for a test waiting on one the runtime posts after the rows it read.
    changed: tokio::sync::Notify,
}

impl RecordingNotifier {
    pub fn posted(&self) -> Vec<Notice> {
        self.notices.lock().unwrap().clone()
    }

    /// The items withdrawn, in order.
    pub fn withdrawn(&self) -> Vec<String> {
        self.withdrawn.lock().unwrap().clone()
    }

    /// Waits, within `BOUND`, until a notice under `item` has been posted.
    pub async fn posted_under(&self, item: &str) {
        tokio::time::timeout(BOUND, async {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.posted().iter().any(|notice| notice.item == item) {
                    return;
                }
                changed.await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no notice under {item} was posted"));
    }
}

impl Notifier for RecordingNotifier {
    fn post(&self, notice: &Notice) {
        self.notices.lock().unwrap().push(notice.clone());
        self.changed.notify_waiters();
    }

    fn withdraw(&self, items: &[String]) {
        self.withdrawn.lock().unwrap().extend(items.iter().cloned());
    }

    fn delivered(&self) -> Option<Vec<String>> {
        self.delivered.lock().unwrap().clone()
    }
}

/// A notifier tests substitute behind the platform interface for opening the app: it posts
/// nothing, records each item the runtime asks to open the app at, opens nothing, and answers
/// that the system took the request while `takes` is true.
pub struct OpeningNotifier {
    pub opened: Mutex<Vec<String>>,
    pub takes: AtomicBool,
}

impl OpeningNotifier {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            opened: Mutex::new(Vec::new()),
            takes: AtomicBool::new(true),
        })
    }

    pub fn opened(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }
}

impl Notifier for OpeningNotifier {
    fn post(&self, _notice: &Notice) {}

    fn open(&self, item: &str) -> bool {
        self.opened.lock().unwrap().push(item.to_owned());
        self.takes.load(Ordering::SeqCst)
    }
}

/// The Full Disk Access probe tests substitute behind the platform interface: it answers what
/// `answer` holds, counts its checks, and keeps the watch's callback so a test can say the
/// grant changed. No test reads the privacy database.
pub struct FakeAccess {
    pub answer: Mutex<FullDiskAccess>,
    pub checks: AtomicUsize,
    pub changed: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl FakeAccess {
    pub fn answering(answer: FullDiskAccess) -> Arc<Self> {
        Arc::new(Self {
            answer: Mutex::new(answer),
            checks: AtomicUsize::new(0),
            changed: Mutex::new(None),
        })
    }

    /// Switches the grant, and says so as the privacy daemon's notification would when `notify`.
    pub fn switch(&self, answer: FullDiskAccess, notify: bool) {
        *self.answer.lock().unwrap() = answer;
        if notify && let Some(changed) = self.changed.lock().unwrap().as_ref() {
            changed();
        }
    }
}

impl AccessProbe for FakeAccess {
    fn probe(&self) -> FullDiskAccess {
        self.checks.fetch_add(1, Ordering::SeqCst);
        *self.answer.lock().unwrap()
    }

    fn watch(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Result<(), String> {
        *self.changed.lock().unwrap() = Some(on_change);
        Ok(())
    }
}

/// The file-system watcher tests substitute behind the platform interface: it records the paths
/// of every watch the runtime starts, keeps the latest sink so a test reports changes as the
/// platform would, and counts the watches not yet dropped. No test waits on FSEvents.
#[derive(Default)]
pub struct FakeWatcher {
    pub watched: Mutex<Vec<Vec<PathBuf>>>,
    pub sink: Mutex<Option<Sink>>,
    pub live: Arc<AtomicUsize>,
    /// What paces the runtime's checks of the roots: [`FakeWatcher::check`] fires one, and no
    /// interval passes on its own.
    pub checks: Arc<tokio::sync::Notify>,
}

struct FakeWatch(Arc<AtomicUsize>);

impl Watch for FakeWatch {}

impl Drop for FakeWatch {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl FakeWatcher {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The paths of each watch started, in order.
    pub fn watched(&self) -> Vec<Vec<PathBuf>> {
        self.watched.lock().unwrap().clone()
    }

    /// How many watches are running.
    pub fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }

    /// Waits until the runtime has started `count` watches, for a re-arm a task or the loop
    /// makes after the operation that asked for it has answered, within [`BOUND`].
    pub async fn until_watched(&self, count: usize) {
        let deadline = std::time::Instant::now() + BOUND;
        while self.watched().len() < count {
            assert!(
                std::time::Instant::now() < deadline,
                "never watched {count} times: {:?}",
                self.watched()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Has the runtime check its roots once, as one [`overcoil_runtime::watching::CHECK_INTERVAL`]
    /// passing would.
    pub fn check(&self) {
        self.checks.notify_one();
    }

    /// Reports changes through the latest watch's sink, as the platform's thread would.
    pub fn report(&self, changes: Vec<Change>) {
        let sink = self
            .sink
            .lock()
            .unwrap()
            .clone()
            .expect("a watch is running");
        sink(changes);
    }
}

impl RootWatcher for FakeWatcher {
    fn watch(&self, paths: &[PathBuf], sink: Sink) -> Result<Box<dyn Watch>, String> {
        self.watched.lock().unwrap().push(paths.to_vec());
        *self.sink.lock().unwrap() = Some(sink);
        self.live.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeWatch(Arc::clone(&self.live))))
    }

    fn pace(&self) -> Pace {
        Pace::ByHand(Arc::clone(&self.checks))
    }
}

/// A notifier tests substitute behind the platform interface with settings they choose: it
/// records every notice and every item withdrawn, posts and withdraws nothing, and answers the
/// settings `state` holds.
pub struct FakeNotifier {
    pub posted: Mutex<Vec<Notice>>,
    pub withdrawn: Mutex<Vec<String>>,
    pub state: Mutex<Option<NotificationState>>,
    pub reads: AtomicUsize,
    observer: Mutex<Option<overcoil_runtime::notifications::ReadObserver>>,
}

impl FakeNotifier {
    pub fn with(state: NotificationState) -> Arc<Self> {
        Arc::new(Self {
            posted: Mutex::new(Vec::new()),
            withdrawn: Mutex::new(Vec::new()),
            state: Mutex::new(Some(state)),
            reads: AtomicUsize::new(0),
            observer: Mutex::new(None),
        })
    }

    /// The settings now read `state`, as the platform's next post finds. False before the
    /// runtime took the observer, when nothing heard it.
    pub fn post_reads(&self, state: NotificationState) -> bool {
        *self.state.lock().unwrap() = Some(state);
        self.observer
            .lock()
            .unwrap()
            .as_ref()
            .map(|observer| observer(state))
            .is_some()
    }

    /// The items posted, in order.
    pub fn items(&self) -> Vec<String> {
        self.posted
            .lock()
            .unwrap()
            .iter()
            .map(|notice| notice.item.clone())
            .collect()
    }

    /// The items withdrawn, in order.
    pub fn withdrawn(&self) -> Vec<String> {
        self.withdrawn.lock().unwrap().clone()
    }
}

impl Notifier for FakeNotifier {
    fn post(&self, notice: &Notice) {
        self.posted.lock().unwrap().push(notice.clone());
    }

    fn withdraw(&self, items: &[String]) {
        self.withdrawn.lock().unwrap().extend(items.iter().cloned());
    }

    fn on_read(&self, observer: overcoil_runtime::notifications::ReadObserver) {
        *self.observer.lock().unwrap() = Some(observer);
    }

    fn state(&self) -> Option<NotificationState> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        *self.state.lock().unwrap()
    }
}

thread_local! {
    /// Set on the thread whose post a [`GatedNotifier`] held, as that post returns: the next
    /// clock read on the same thread is the one a [`GatedClock`] holds.
    static AFTER_HELD_POST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A notifier tests substitute behind the platform interface to look at the runtime while a post
/// is under way: it names each notice on `entered` as its post begins, holds the first post until
/// the test sends its release or drops it, so a test that fails while holding it still ends, and
/// records each notice as its post returns. It posts nothing.
pub struct GatedNotifier {
    pub posted: Mutex<Vec<Notice>>,
    entered: tokio::sync::mpsc::UnboundedSender<String>,
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl GatedNotifier {
    /// The notifier, the items of the posts as they begin, and the release of the first post.
    pub fn new() -> (
        Arc<Self>,
        tokio::sync::mpsc::UnboundedReceiver<String>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, begun) = tokio::sync::mpsc::unbounded_channel();
        let (release, gate) = std::sync::mpsc::channel();
        let notifier = Arc::new(Self {
            posted: Mutex::new(Vec::new()),
            entered,
            gate: Mutex::new(Some(gate)),
        });
        (notifier, begun, release)
    }

    /// The items posted, in order.
    pub fn items(&self) -> Vec<String> {
        self.posted
            .lock()
            .unwrap()
            .iter()
            .map(|notice| notice.item.clone())
            .collect()
    }
}

impl Notifier for GatedNotifier {
    fn post(&self, notice: &Notice) {
        let _ = self.entered.send(notice.item.clone());
        let gate = self.gate.lock().unwrap().take();
        if let Some(gate) = gate {
            // A dropped release ends the wait as a sent one does.
            let _ = gate.recv();
            AFTER_HELD_POST.with(|after| after.set(true));
        }
        self.posted.lock().unwrap().push(notice.clone());
    }

    fn state(&self) -> Option<NotificationState> {
        Some(NotificationState::Authorized)
    }
}

/// The system clock with one read held: the first read on the thread whose post a
/// [`GatedNotifier`] held, after that post returns. It sends on `entered` as that read begins and
/// answers once the test sends its release or drops it. Every other read answers at once.
pub struct GatedClock {
    entered: tokio::sync::mpsc::UnboundedSender<()>,
    gate: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl GatedClock {
    /// The clock, the beginning of the held read, and its release.
    pub fn new() -> (
        Arc<Self>,
        tokio::sync::mpsc::UnboundedReceiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, begun) = tokio::sync::mpsc::unbounded_channel();
        let (release, gate) = std::sync::mpsc::channel();
        let clock = Arc::new(Self {
            entered,
            gate: Mutex::new(Some(gate)),
        });
        (clock, begun, release)
    }
}

impl Clock for GatedClock {
    fn now_ms(&self) -> i64 {
        if AFTER_HELD_POST.with(|after| after.replace(false)) {
            let gate = self.gate.lock().unwrap().take();
            if let Some(gate) = gate {
                let _ = self.entered.send(());
                // A dropped release ends the wait as a sent one does.
                let _ = gate.recv();
            }
        }
        SystemClock.now_ms()
    }
}

/// A waiter that records each deadline the scheduler arms it with and returns only when the test
/// or the runtime nudges it, so a test sees a park commit as the next flow wake it arms.
pub struct GateWaiter {
    armed: tokio::sync::watch::Sender<Vec<i64>>,
    woken: Mutex<bool>,
    changed: std::sync::Condvar,
}

impl GateWaiter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            armed: tokio::sync::watch::channel(Vec::new()).0,
            woken: Mutex::new(false),
            changed: std::sync::Condvar::new(),
        })
    }

    /// The deadlines armed so far, as the scheduler arms them.
    pub fn armed(&self) -> tokio::sync::watch::Receiver<Vec<i64>> {
        self.armed.subscribe()
    }

    /// Waits until the scheduler armed the waiter with `deadline`: a park ending then committed
    /// and is the next flow wake, within [`BOUND`].
    pub async fn armed_at(&self, deadline: i64) {
        let mut receiver = self.armed();
        tokio::time::timeout(BOUND, receiver.wait_for(|armed| armed.contains(&deadline)))
            .await
            .unwrap_or_else(|_| panic!("the scheduler never armed its waiter at {deadline}"))
            .unwrap();
    }

    /// How many times the scheduler armed the waiter so far.
    pub fn arms(&self) -> usize {
        self.armed.borrow().len()
    }

    /// Waits until the scheduler armed the waiter more than `arms` times. An evaluation holds
    /// the scheduler, as the executor's pass does, so once a waiter idle at `arms` is nudged,
    /// the arm that follows says every pass under way at the nudge has ended. The bound is one
    /// no healthy runtime reaches.
    pub async fn armed_after(&self, arms: usize) {
        let mut receiver = self.armed();
        tokio::time::timeout(BOUND, receiver.wait_for(|armed| armed.len() > arms))
            .await
            .unwrap_or_else(|_| panic!("the scheduler never armed its waiter again"))
            .unwrap();
    }

    /// Waits until every pass under way has ended, the executor's and the flows' evaluation
    /// after it included, by [`Self::armed_after`] twice: the first arm leaves the waiter idle,
    /// so the second follows a nudge it was idle for.
    pub async fn passes_ended(&self) {
        for _ in 0..2 {
            let arms = self.arms();
            self.nudge();
            self.armed_after(arms).await;
        }
    }
}

impl Waiter for GateWaiter {
    fn wait_until(&self, deadline_ms: i64, _now_ms: i64) {
        self.armed.send_modify(|armed| armed.push(deadline_ms));
        let mut woken = self.woken.lock().unwrap();
        while !*woken {
            woken = self.changed.wait(woken).unwrap();
        }
        *woken = false;
    }

    fn nudge(&self) {
        *self.woken.lock().unwrap() = true;
        self.changed.notify_all();
    }
}

/// A clock a test moves by hand.
pub struct FakeClock(pub AtomicI64);

impl Clock for FakeClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// What holds a [`HeldClock`]'s readings: while it answers true, a read waits.
type Holding = Box<dyn Fn() -> bool + Send + Sync>;

/// How long a read of a [`HeldClock`] waits for its hold to end: [`BOUND`], since the test
/// makes bounded waits of its own while it holds the clock. The executor reads the clock on a
/// runtime thread, and a tokio runtime shut down waits for its threads, so a read held forever
/// would hang the test instead of failing it.
const HOLD_BOUND: Duration = BOUND;

/// A clock a test moves by hand whose readings it can hold: a flow's dispatch reads the flow's
/// clock before its boundary transaction, so while a read waits the flow's run stays
/// `queued` at its boundary, and the transaction reads whatever the test changed meanwhile.
pub struct HeldClock {
    now: AtomicI64,
    holding: Mutex<Option<Holding>>,
    released: std::sync::Condvar,
    /// Whether a read waited out [`HOLD_BOUND`], which ended the hold.
    outlasted: AtomicBool,
    /// How many reads began waiting on the hold in force.
    waits: tokio::sync::watch::Sender<u64>,
}

/// A hold on a [`HeldClock`]'s readings, which ends when it is dropped, so a test that fails
/// while it holds the clock still lets every read go.
#[must_use = "the hold ends when it is dropped"]
pub struct Hold(Arc<HeldClock>);

impl Hold {
    /// Waits until a read waits on the hold, so the test knows the reader stopped where the hold
    /// says. The bound is one no healthy runtime reaches.
    pub async fn read_waits(&self) {
        let mut waits = self.0.waits.subscribe();
        tokio::time::timeout(BOUND, waits.wait_for(|waits| *waits > 0))
            .await
            .expect("no read waited on the hold")
            .unwrap();
    }

    /// Ends the hold, checking that no read waited out the bound before the test ended it.
    pub fn release(self) {
        assert!(
            !self.0.outlasted.load(Ordering::SeqCst),
            "a read of the held clock waited {HOLD_BOUND:?} for the test to release it"
        );
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.end_hold();
    }
}

impl HeldClock {
    pub fn at(now: i64) -> Arc<Self> {
        Arc::new(Self {
            now: AtomicI64::new(now),
            holding: Mutex::new(None),
            released: std::sync::Condvar::new(),
            outlasted: AtomicBool::new(false),
            waits: tokio::sync::watch::channel(0).0,
        })
    }

    /// Holds every read made while `holds` answers true, until the hold is released or
    /// dropped, or a read has waited [`HOLD_BOUND`].
    pub fn hold_while(self: &Arc<Self>, holds: impl Fn() -> bool + Send + Sync + 'static) -> Hold {
        let mut holding = self.holding.lock().unwrap();
        self.waits.send_replace(0);
        *holding = Some(Box::new(holds));
        Hold(Arc::clone(self))
    }

    /// Holds every read made while a run of the command `command_id` is `queued`, as the store
    /// of `temp` says at each read.
    pub fn hold_while_queued(self: &Arc<Self>, temp: &Temp, command_id: &str) -> Hold {
        self.hold_while_in(temp, command_id, "queued")
    }

    /// Holds every read made while a run of the command `command_id` is in `state`, as the
    /// store of `temp` says at each read.
    pub fn hold_while_in(self: &Arc<Self>, temp: &Temp, command_id: &str, state: &str) -> Hold {
        let database = temp.support.join("store").join("overcoil.db");
        let (command_id, state) = (command_id.to_owned(), state.to_owned());
        self.hold_while(move || {
            open_database(&database)
                .and_then(|db| {
                    db.query_row(
                        "SELECT EXISTS (SELECT 1 FROM runs WHERE command_id = ?1
                                        AND state = ?2)",
                        [&command_id, &state],
                        |row| row.get::<_, bool>(0),
                    )
                })
                .unwrap_or(false)
        })
    }

    fn end_hold(&self) {
        // Dropped while a failing test unwinds too, so it never panics itself.
        *self
            .holding
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.released.notify_all();
    }

    pub fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    /// Waits while the hold answers true, until it ends or [`HOLD_BOUND`] passes. A read counts
    /// as waiting the first time the hold answers true for it, which can be after the read began:
    /// the hold reads the store, which another thread may change between two of its answers.
    fn wait_for_release(&self) {
        let holding = self.holding.lock().unwrap();
        let mut counted = false;
        let (mut holding, waited) = self
            .released
            .wait_timeout_while(holding, HOLD_BOUND, |holding| {
                let holds = holding.as_ref().is_some_and(|holds| holds());
                if holds && !counted {
                    counted = true;
                    self.waits.send_modify(|waits| *waits += 1);
                }
                holds
            })
            .unwrap();
        if waited.timed_out() {
            // The test never released the hold: every read goes on, and the release fails.
            self.outlasted.store(true, Ordering::SeqCst);
            *holding = None;
            self.released.notify_all();
        }
    }
}

impl Clock for HeldClock {
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn readings(&self) -> Readings {
        let held = self.holding.lock().unwrap().is_some();
        // The executor reads the clock on a runtime worker. While a read there waits, the
        // task that worker would run next, which no other worker may take, waits with it,
        // and that can be the request the test is waiting on before it releases the hold;
        // so a held read first hands the worker's tasks to another thread.
        let on_worker = tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
            runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
        });
        if held && on_worker {
            tokio::task::block_in_place(|| self.wait_for_release());
        } else {
            self.wait_for_release();
        }
        let now = self.now_ms();
        Readings {
            wall_ms: now,
            continuous_ms: now,
            uptime_ms: now,
            boot: String::new(),
        }
    }
}

/// How a flow's row settled: its settlement, its reason and whether it failed.
pub type Settled = (String, Option<String>, Option<bool>);

/// Asserts that an ended flow's rows, as `run.steps` lists them, are `expected`, in its order,
/// and that its flow result reports each one as its row: a row at no item as its step's
/// settlement, and a row at one item as that item's.
pub fn rows_as_reported(
    rows: &[overcoil_protocol::ops::StepRow],
    result: &Value,
    expected: &[(&str, Vec<u16>, Settled)],
) {
    let listed: Vec<(&str, Vec<u16>, Settled)> = rows
        .iter()
        .map(|row| {
            (
                row.step.as_str(),
                row.items.clone(),
                (
                    serde_json::to_value(row.settled)
                        .unwrap()
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    row.reason.clone(),
                    row.failed,
                ),
            )
        })
        .collect();
    assert_eq!(listed, expected);
    let reported = |value: &Value| {
        (
            value["settled"].as_str().unwrap().to_owned(),
            value["failed"].as_bool().unwrap(),
        )
    };
    for (step, items, (settled, _, failed)) in expected {
        let whole = &result["steps"][step];
        let value = match items.as_slice() {
            [] => whole,
            [index] => &whole["items"][usize::from(*index)],
            _ => unreachable!(),
        };
        assert_eq!(
            reported(value),
            (settled.clone(), failed.unwrap()),
            "{step} {items:?}"
        );
    }
}

/// A short-lived support directory and command root. Names stay short so the socket path fits.
/// The runtime and every store a test opens share `keys`, the in-memory keychain. `settings` is
/// the settings file the runtime reads, in a folder of the test's own that exists from the start
/// with no file in it, and `settings_watcher` the fake that watches that folder, so a test
/// reports an edit as the platform would and no test reads the person's file.
pub struct Temp {
    pub support: PathBuf,
    pub root: PathBuf,
    pub root_id: String,
    pub keys: Arc<MemoryKeyStore>,
    pub settings: PathBuf,
    pub settings_watcher: Arc<FakeWatcher>,
}

impl Temp {
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "oc{}-{}",
            std::process::id() % 100_000,
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        let support = base.join("s");
        let root = base.join("root");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        let home = base.join("home").join("Overcoil");
        fs::create_dir_all(&home).unwrap();
        Self {
            support,
            root,
            root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            keys: Arc::new(MemoryKeyStore::new()),
            settings: home.join("overcoil.yaml"),
            settings_watcher: FakeWatcher::new(),
        }
    }

    /// Writes the settings file, as the person or their agent would; a runtime that is already
    /// serving reads it once [`Temp::saved_settings`] reports the save.
    pub fn write_settings(&self, text: &str) {
        fs::write(&self.settings, text).unwrap();
    }

    /// Writes the settings file and reports the save through the folder's watch, then reads
    /// `runtime.status` until `until` holds of it, within a bound no healthy run reaches, and
    /// answers that status.
    pub async fn saved_settings(
        &self,
        client: &mut Client,
        text: &str,
        until: impl Fn(&Value) -> bool,
    ) -> Value {
        self.settings_watcher.until_watched(1).await;
        self.write_settings(text);
        let folder = self.settings.parent().unwrap().to_path_buf();
        self.settings_watcher.report(vec![Change::At(folder)]);
        let deadline = std::time::Instant::now() + BOUND;
        loop {
            let status = client.call("runtime.status", json!({}), None).await;
            let status = Value::Object(status.result.expect("runtime.status answers"));
            if until(&status) {
                return status;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the settings were never read: {status}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub fn config(&self) -> Config {
        self.config_with(FakeVerifier::accepting(), Arc::new(SystemClock))
    }

    pub fn config_with(&self, verifier: Arc<FakeVerifier>, clock: Arc<dyn Clock>) -> Config {
        // The runtime log where a runtime serving this support directory writes it.
        let log = overcoil_runtime::runtime_log::RuntimeLog::open(
            self.support.join("logs"),
            Arc::clone(&clock),
        );
        Config {
            support: self.support.clone(),
            roots: vec![RootConfig {
                name: "fixtures".to_owned(),
                path: self.root.clone(),
            }],
            product_version: "test".to_owned(),
            clock,
            bash_dir: None,
            peer_verifier: verifier,
            notifier: Arc::new(RecordingNotifier::default()),
            keys: self.keys.clone(),
            access: Arc::new(overcoil_runtime::access::Unchecked),
            waiter: overcoil_runtime::platform::waiter(),
            limits: overcoil_runtime::gates::Limits::default(),
            watcher: Arc::new(overcoil_runtime::watching::Unwatched),
            power: Arc::new(overcoil_runtime::awake::Unavailable),
            screen_lock: Arc::new(overcoil_runtime::presence_settings::NeverLocked),
            settings_file: Some(self.settings.clone()),
            update_settings_file: false,
            settings_watcher: Arc::clone(&self.settings_watcher) as Arc<dyn RootWatcher>,
            unapproved: None,
            login_user: None,
            log,
            updater: None,
            relaunch: None,
        }
    }

    /// The store's database file, opened apart from the runtime's connection
    /// ([`open_database`]).
    pub fn db(&self) -> rusqlite::Connection {
        open_database(&self.support.join("store").join("overcoil.db")).unwrap()
    }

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

    /// The person's retention decision for one scope, appended to the chain as the app's would
    /// be: `command_id` names the scope, and each limit it leaves null is the default or the
    /// global value.
    pub fn decide_retention(&self, settings: overcoil_store::policy::RetentionSettings) {
        self.open_store()
            .append_retention_decision(&settings, None, None, NOW_MS)
            .unwrap();
    }

    /// Registers the root the runtime will serve, through the store's own API.
    pub fn register_root(&self, store: &mut Store) {
        store
            .append(
                Payload::RootRegistration(RootRegistration {
                    name: "fixtures".to_owned(),
                    path: self.root.to_string_lossy().into_owned(),
                    root_id: self.root_id.clone(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// A login user of the test's own, for [`Config::login_user`]: its home folder is a folder
    /// beside the root, holding `Documents/reports`, so a test that names a protected location
    /// names a disposable one and never the person's.
    pub fn person(&self) -> overcoil_engine::environment::LoginUser {
        let home = self.root.parent().unwrap().join("person");
        fs::create_dir_all(home.join("Documents/reports")).unwrap();
        overcoil_engine::environment::LoginUser {
            home: fs::canonicalize(&home).unwrap(),
            name: "someone".to_owned(),
        }
    }

    /// Puts a command file into the root whole and returns its bytes: written beside the root and
    /// renamed into place, as editors save, so a runtime that reads at any moment finds the old
    /// bytes or the new ones, never an empty or partly written file.
    pub fn write_command(&self, name: &str, bytes: &[u8]) -> Vec<u8> {
        let path = self.root.join(format!("{name}.md"));
        let whole = self.root.with_extension("writing");
        fs::write(&whole, bytes).unwrap();
        fs::rename(&whole, &path).unwrap();
        bytes.to_vec()
    }

    /// Admits a command file's current bytes with a policy and scope.
    pub fn admit(
        &self,
        store: &mut Store,
        path: &str,
        bytes: &[u8],
        policy: Policy,
        scope: Option<Scope>,
    ) {
        self.admit_granting(store, path, bytes, policy, scope, Vec::new());
    }

    /// Admits a command file's current bytes with a policy, a scope and secret grants, as the
    /// next generation of its admission. The file is a version 1 command or a version 2 work
    /// command; a flow's admission also pins its children, which this leaves out.
    pub fn admit_granting(
        &self,
        store: &mut Store,
        path: &str,
        bytes: &[u8],
        policy: Policy,
        scope: Option<Scope>,
        secret_grants: Vec<SecretGrant>,
    ) {
        let document = parse_document(bytes)
            .document
            .expect("the fixture command is valid");
        let command_id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: command_id.clone(),
                    executable_digest: document.executable_digest(),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation: store
                        .records()
                        .unwrap()
                        .iter()
                        .filter(|record| {
                            matches!(&record.payload, Payload::Admission(admission)
                                if admission.command_id == command_id)
                        })
                        .count() as u64
                        + 1,
                    policy,
                    profiles: Vec::new(),
                    root: self.root_id.clone(),
                    schema_digest: document.schema_digest(),
                    scope,
                    secret_grants,
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: path.to_owned(),
                    },
                    target: None,
                    examples: None,
                    flow: None,
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// The credential the runtime wrote for the built-in principal.
    pub fn credential(&self) -> Credential {
        let bytes = fs::read(self.support.join("clients").join("local.json")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Some(base) = self.support.parent() {
            let _ = fs::remove_dir_all(base);
        }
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

/// A command file's bytes with `run: touch_id` written after its `risk`, so every approved run of
/// it waits for the person's confirmation (`spec/format/parsing.md`, the run setting).
pub fn touch_id(bytes: Vec<u8>) -> Vec<u8> {
    let text = String::from_utf8(bytes).unwrap();
    let risk = text.find("\nrisk: ").unwrap() + 1;
    let end = risk + text[risk..].find('\n').unwrap() + 1;
    format!("{}run: touch_id\n{}", &text[..end], &text[end..]).into_bytes()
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

/// The timeout [`outlasting`] gives a command, and the deadline a flow declares when it runs
/// past its boundary until the test releases something: the longest a work command may declare,
/// which a service and a flow accept too, and a bound no test reaches.
///
/// A flow's deadline counts from its boundary on the runtime's clock, which a test on the
/// system clock can't hold back. A flow that holds a child, or waits after its boundary for
/// anything the test releases or answers, makes the test take several bounded waits while it
/// runs, so any shorter deadline can end it `timed_out` on a loaded machine before the test's
/// next move. Its helper writes this as its `timeout_seconds`, unless the deadline is the test's
/// subject.
pub const OUTLASTING_SECONDS: u32 = 3600;

/// A command of either version and any kind but a flow, its declared `timeout_seconds` replaced
/// with [`OUTLASTING_SECONDS`]. A command whose process lasts until the test releases it, or
/// until a stop ends it, takes this: its timeout counts real time from its spawn, and no test
/// clock moves it. A test makes several bounded waits while one such process runs, so any
/// shorter timeout, [`BOUND`] included, can end the run `timed_out` on a loaded machine before
/// the test makes its next move.
pub fn outlasting(bytes: Vec<u8>) -> Vec<u8> {
    const MEMBER: &str = "\ntimeout_seconds: ";
    let text = String::from_utf8(bytes).unwrap();
    assert!(
        !text.contains("\n```flow\n"),
        "a flow's helper writes its deadline: {text}"
    );
    let start = text.find(MEMBER).unwrap() + MEMBER.len();
    let end = start + text[start..].find('\n').unwrap();
    let declared: u32 = text[start..end].parse().unwrap();
    assert!(declared < OUTLASTING_SECONDS, "{text}");
    format!("{}{OUTLASTING_SECONDS}{}", &text[..start], &text[end..]).into_bytes()
}

/// The scratch folder of the flow's run `flow_run_id` (`spec/results/run-directories.md`).
pub fn scratch(temp: &Temp, flow_run_id: &str) -> PathBuf {
    temp.support.join("flows").join(flow_run_id)
}

/// Waits within [`BOUND`] for the scratch folder of the flow's run `flow_run_id` to be removed.
/// The runtime removes it once the commit that ended the run returns
/// (`spec/storage/transactions.md`, flow.settle), after the end reaches a watch, so a run read
/// as ended may still have it for a moment.
pub async fn scratch_removed(temp: &Temp, flow_run_id: &str) {
    let folder = scratch(temp, flow_run_id);
    tokio::time::timeout(BOUND, async {
        while folder.exists() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the scratch folder of {flow_run_id} was not removed"));
}

pub fn exact_word(word: &str) -> Scope {
    let mut inputs = BoundInputs::new();
    inputs.insert("word".to_owned(), BoundValue::Text(word.to_owned()));
    Scope::Exact { inputs }
}

/// A client on the protocol endpoint.
pub struct Client {
    stream: UnixStream,
    buffer: Vec<u8>,
    next_id: u64,
}

impl Client {
    pub async fn connect(path: &Path) -> Self {
        Self {
            stream: UnixStream::connect(path).await.unwrap(),
            buffer: Vec::new(),
            next_id: 1,
        }
    }

    pub async fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    pub async fn send_payload(&mut self, payload: &[u8]) {
        let bytes = frame::encode(payload).unwrap();
        self.send_bytes(&bytes).await;
    }

    /// Sends a request and returns its ID.
    pub async fn request(&mut self, op: &str, params: Value, request_id: Option<&str>) -> String {
        let id = self.next_id.to_string();
        self.next_id += 1;
        let mut envelope = json!({
            "protocol": 1,
            "type": "request",
            "id": id,
            "op": op,
            "params": params,
        });
        if let Some(request_id) = request_id {
            envelope["request_id"] = Value::String(request_id.to_owned());
        }
        self.send_payload(envelope.to_string().as_bytes()).await;
        id
    }

    /// The next frame's payload as an object, or None when the runtime closed the connection,
    /// waiting at most [`BOUND`] for each read.
    pub async fn next_object(&mut self) -> Option<Map<String, Value>> {
        self.next_object_within(BOUND).await
    }

    /// The next frame's payload as an object, or None when the runtime closed the connection,
    /// waiting at most `bound` for each read.
    pub async fn next_object_within(&mut self, bound: Duration) -> Option<Map<String, Value>> {
        loop {
            if let Ok(Some(found)) = frame::decode(&self.buffer) {
                let payload = found.payload.to_vec();
                let consumed = found.consumed;
                self.buffer.drain(..consumed);
                return Some(serde_json::from_slice(&payload).unwrap());
            }
            let mut chunk = vec![0u8; 65_536];
            let read = tokio::time::timeout(bound, self.stream.read(&mut chunk))
                .await
                .unwrap_or_else(|_| panic!("the runtime sends a frame within {bound:?}"));
            let n = match read {
                Ok(0) => return None,
                Ok(n) => n,
                // Linux resets a stream socket that is closed with input still unread, which is
                // how a refused peer's connection ends; the queued frames arrive first.
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => return None,
                Err(error) => panic!("reading from the runtime: {error}"),
            };
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }

    /// The next response. A refusal's message, which the app shows beside its own words, sets
    /// its apostrophes as they do (`spec/protocol/errors.md`, messages), so every refusal the
    /// suite meets is checked for it.
    pub async fn next_response(&mut self) -> Response {
        self.next_response_within(BOUND).await
    }

    /// The next response, waiting at most `bound` for each read, as [`Client::next_response`]
    /// checks it.
    pub async fn next_response_within(&mut self, bound: Duration) -> Response {
        let object = self
            .next_object_within(bound)
            .await
            .expect("a response, not a closed connection");
        let response: Response = serde_json::from_value(Value::Object(object)).unwrap();
        if let Some(error) = &response.error {
            assert_eq!(
                overcoil_fixtures::words::straight_apostrophe(&error.message),
                None,
                "{}: {}",
                error.code,
                error.message
            );
        }
        response
    }

    /// Sends a request and waits within [`BOUND`] for its response.
    pub async fn call(&mut self, op: &str, params: Value, request_id: Option<&str>) -> Response {
        self.call_within(op, params, request_id, BOUND).await
    }

    /// Sends a request and waits at most `bound` for each read of its response.
    pub async fn call_within(
        &mut self,
        op: &str,
        params: Value,
        request_id: Option<&str>,
        bound: Duration,
    ) -> Response {
        let id = self.request(op, params, request_id).await;
        let response = self.next_response_within(bound).await;
        assert_eq!(response.id.as_deref(), Some(id.as_str()));
        response
    }

    /// `session.hello` with the fixtures' client description.
    pub async fn hello(&mut self) -> Response {
        self.call(
            "session.hello",
            json!({
                "versions": [1],
                "client": {"kind": "cli", "name": "cli", "version": "0.1.0"},
                "caller": {"run_context": null}
            }),
            None,
        )
        .await
    }

    /// Hello, then authenticate as the built-in principal with its credential.
    pub async fn authenticate(&mut self, credential: &Credential) -> Response {
        let hello = self.hello().await;
        let result = hello.result.unwrap();
        let session_id = result["session_id"].as_str().unwrap().to_owned();
        let challenge = base64::decode_url(result["challenge"].as_str().unwrap()).unwrap();
        let key: [u8; 32] = base64::decode_url(&credential.key)
            .unwrap()
            .try_into()
            .unwrap();
        let proof =
            overcoil_runtime::auth::proof(&key, &session_id, &credential.principal_id, &challenge);
        self.call(
            "session.authenticate",
            json!({"principal_id": credential.principal_id, "proof": proof}),
            None,
        )
        .await
    }

    /// Approves as the app does after the person's one tap: the challenge for the decision
    /// `params` names, in its `decision` and any `readmit`, then `decision.admit` with the
    /// assertion that challenge binds. A refused challenge is answered as the decision would
    /// be, since the challenge runs every check of the decision but presence.
    pub async fn admit(&mut self, params: Value) -> Response {
        let mut params = params;
        let object = params.as_object_mut().unwrap();
        object.remove("presence");
        let issued = self
            .call("decision.challenge", Value::Object(object.clone()), None)
            .await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        object.insert("presence".to_owned(), answering(&result["challenge"]));
        self.call("decision.admit", params, None).await
    }

    /// Changes how long history is kept as the app does after the person's Touch ID: the
    /// challenge for `choice`, then `decision.retention` with the assertion it binds.
    pub async fn retain(&mut self, choice: Value) -> Response {
        let issued = self
            .call("decision.challenge", json!({"retention": choice}), None)
            .await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        let presence = answering(&result["challenge"]);
        self.call(
            "decision.retention",
            json!({"decision": choice, "presence": presence}),
            None,
        )
        .await
    }

    /// Answers a waiting run as the app does after the person's Touch ID, on a client of the
    /// approval endpoint that said hello: reads the run from `run.pending`, asks for the
    /// `confirm_run` challenge that names it and the fingerprint shown there, and confirms it with
    /// the assertion that challenge binds.
    pub async fn confirm_pending(&mut self, run_id: &str) -> Response {
        let pending = self.call("run.pending", json!({}), None).await;
        let runs = pending.result.expect("run.pending answers")["runs"].clone();
        let run = runs
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["run_id"] == run_id)
            .unwrap_or_else(|| panic!("{run_id} is pending: {runs}"))
            .clone();
        let fingerprint = run["invocation_fingerprint"].clone();
        let issued = self.run_challenge(run_id, &fingerprint).await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        let presence = answering(&result["challenge"]);
        self.confirm_with(run_id, &fingerprint, presence).await
    }

    /// The `confirm_run` challenge for a waiting run and the invocation fingerprint the person
    /// saw, as the app asks for it before Touch ID.
    pub async fn run_challenge(&mut self, run_id: &str, fingerprint: &Value) -> Response {
        self.call(
            "decision.challenge",
            json!({"confirm_run": {"run_id": run_id, "invocation_fingerprint": fingerprint}}),
            None,
        )
        .await
    }

    /// The assertion the person's Touch ID gives for confirming a waiting run: its
    /// `confirm_run` challenge, answered.
    pub async fn run_presence(&mut self, run_id: &str, fingerprint: &Value) -> Value {
        let issued = self.run_challenge(run_id, fingerprint).await;
        let result = issued
            .result
            .unwrap_or_else(|| panic!("the challenge for {run_id}: {:?}", issued.error));
        answering(&result["challenge"])
    }

    /// Confirms a waiting run with the fingerprint and the presence member given, as a client
    /// that skips the challenge, or carries another's assertion, would.
    pub async fn confirm_with(
        &mut self,
        run_id: &str,
        fingerprint: &Value,
        presence: Value,
    ) -> Response {
        self.call(
            "decision.confirm_run",
            json!({
                "run_id": run_id,
                "answer": "confirm",
                "invocation_fingerprint": fingerprint,
                "target": null,
                "presence": presence
            }),
            None,
        )
        .await
    }

    /// Polls `run.status` until the run is terminal, returning the run object. A run ends by what
    /// the runtime does on its own, so it waits within [`BOUND`].
    pub async fn wait_for_run(&mut self, run_id: &str) -> Map<String, Value> {
        tokio::time::timeout(BOUND, async {
            loop {
                let response = self
                    .call("run.status", json!({"run_id": run_id}), None)
                    .await;
                let run = response.result.unwrap()["run"].as_object().unwrap().clone();
                let state = run["state"].as_str().unwrap();
                if [
                    "succeeded",
                    "failed",
                    "cancelled",
                    "timed_out",
                    "interrupted_unknown",
                    "rejected",
                ]
                .contains(&state)
                {
                    return run;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the run {run_id} did not end"))
    }

    /// Polls `run.status` until the run is `running`, past its boundary with its process
    /// recorded, within [`BOUND`].
    pub async fn wait_until_running(&mut self, run_id: &str) {
        tokio::time::timeout(BOUND, async {
            loop {
                let response = self
                    .call("run.status", json!({"run_id": run_id}), None)
                    .await;
                if response.result.unwrap()["run"]["state"] == "running" {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the run {run_id} never ran"));
    }

    /// Polls `verify.status` until the verification is no longer in progress, returning its
    /// status. Its runs end by what the runtime does on its own, so it waits within [`BOUND`].
    pub async fn wait_for_verification(&mut self, verification_id: &str) -> Map<String, Value> {
        tokio::time::timeout(BOUND, async {
            loop {
                let response = self
                    .call(
                        "verify.status",
                        json!({"verification_id": verification_id}),
                        None,
                    )
                    .await;
                assert!(response.ok, "{:?}", response.error);
                let status = response.result.unwrap();
                if status["state"] != "in_progress" {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the verification {verification_id} did not settle"))
    }

    /// Checks that `run.preview` and `run.request` refuse a command with no file present with
    /// `command_unavailable` and `reason` before they look at its inputs or its schema digest:
    /// without inputs, with an input no declaration names, and with a stale digest beside it.
    /// A request is recorded as a rejected run with no inputs; a preview records nothing.
    pub async fn refuses_unavailable(&mut self, command: &str, reason: &str, request_prefix: &str) {
        let cases = [
            json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
            json!({"command": command, "inputs": {"undeclared": "value"}, "expected_schema_digest": null}),
            json!({"command": command, "inputs": {"undeclared": 1}, "expected_schema_digest": "stale"}),
        ];
        for (index, params) in cases.into_iter().enumerate() {
            let previewed = self.call("run.preview", params.clone(), None).await;
            let error = previewed.error.expect("a refused preview");
            assert_eq!(error.code, "command_unavailable", "preview {params}");
            assert_eq!(error.details["reason"], reason, "preview {params}");
            assert!(error.details.get("run_id").is_none(), "preview {params}");

            let request_id = format!("{request_prefix}-{index}");
            let requested = self
                .call("run.request", params.clone(), Some(&request_id))
                .await;
            let error = requested.error.expect("a refused request");
            assert_eq!(error.code, "command_unavailable", "request {params}");
            assert_eq!(error.details["reason"], reason, "request {params}");
            let run_id = error.details["run_id"].as_str().expect("a recorded run");
            let run = self.wait_for_run(run_id).await;
            assert_eq!(run["state"], "rejected", "request {params}");
            assert_eq!(run["rejection"]["code"], "command_unavailable");
            assert_eq!(run["inputs"], json!({}), "request {params}");
        }
    }
}

/// Starts a runtime on the temp directory and returns it.
/// Whether a `session.hello` on the protocol socket reports the runtime `ready`, for a runtime
/// running as another process. It binds its endpoints before restart recovery finishes and says
/// `starting` until then.
pub fn says_ready(socket: &Path) -> bool {
    use std::io::{Read, Write};
    let Ok(mut stream) = std::os::unix::net::UnixStream::connect(socket) else {
        return false;
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let hello = json!({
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
    if stream
        .write_all(&frame::encode(hello.to_string().as_bytes()).unwrap())
        .is_err()
    {
        return false;
    }
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Ok(Some(decoded)) = frame::decode(&buffer) {
            let answer: Value = serde_json::from_slice(decoded.payload).unwrap();
            return answer["result"]["state"] == "ready";
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return false,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
}

pub async fn start_runtime(temp: &Temp) -> Running {
    start(temp.config()).await.unwrap()
}

/// The agent host a test connects alongside the built-in principal.
pub const AGENT_HOST: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7ah";
const AGENT_HOST_KEY: [u8; 32] = [7; 32];
const AGENT_HOST_ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7ah";

/// Enrolls an agent host, a principal of kind `mcp` named `codex`, with its kind's proposed set,
/// as a connection recorded before runs without approval took a grant leaves the chain, and with
/// `runs.without_approval` granted beside it when `allowed`. Answers its credential.
pub fn enroll_agent_host(store: &mut Store, allowed: bool) -> Credential {
    use overcoil_protocol::capabilities;
    use overcoil_protocol::ops::{Capability, ClientKind};
    use overcoil_store::policy::{CapabilityGrant, ClientEnrollment};
    use overcoil_store::runs::PrincipalRow;
    store
        .ensure_principal(&PrincipalRow {
            principal_id: AGENT_HOST.to_owned(),
            name: "codex".to_owned(),
            kind: ClientKind::Mcp,
            display_name: "Codex".to_owned(),
            client_version: "test".to_owned(),
            claimed_info_json: "{}".to_owned(),
            key: AGENT_HOST_KEY,
            created_at: NOW_MS,
        })
        .unwrap();
    store
        .append(
            Payload::ClientEnrollment(ClientEnrollment {
                capabilities: capabilities::proposed(ClientKind::Mcp).unwrap(),
                client_kind: ClientKind::Mcp,
                enrollment_id: AGENT_HOST_ENROLLMENT.to_owned(),
                name: "codex".to_owned(),
                principal_id: AGENT_HOST.to_owned(),
                writable_roots: Vec::new(),
            }),
            NOW_MS,
        )
        .unwrap();
    if allowed {
        store
            .append(
                Payload::CapabilityGrant(CapabilityGrant {
                    capability: Capability::RunsWithoutApproval,
                    principal_id: AGENT_HOST.to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
    }
    Credential {
        overcoil_credential: 1,
        principal_id: AGENT_HOST.to_owned(),
        name: "codex".to_owned(),
        key: base64::encode_url(&AGENT_HOST_KEY),
        enrollment_id: AGENT_HOST_ENROLLMENT.to_owned(),
        created_at: "2026-03-02T09:04:00Z".to_owned(),
    }
}

/// The assertion the app sends after the person authenticates for `challenge`, the `challenge`
/// member of a `decision.challenge` result.
pub fn answering(challenge: &Value) -> Value {
    json!({
        "presence_assertion": 1,
        "challenge": challenge["challenge"],
        "decision_fingerprint": challenge["decision_fingerprint"],
        "method": "biometry",
        "authenticated_at": challenge["issued_at"],
    })
}

/// How many policy records every chain holds, and how many presence challenges a decision
/// consumed, with a record or without one, read from the database file beside the running
/// runtime. It opens no `Store`, so it reads a store in lockdown as well.
pub fn appended_and_consumed(temp: &Temp) -> (i64, i64) {
    let conn = temp.db();
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |row| row.get(0)).unwrap() };
    (
        count("SELECT COUNT(*) FROM policy_records"),
        count(
            "SELECT COUNT(*) FROM presence_challenges
             WHERE consumed_by_seq IS NOT NULL OR consumed_at IS NOT NULL",
        ),
    )
}

/// The challenge the runtime issues for the decision a challenge names under `member`.
pub async fn issue_challenge(app: &mut Client, member: &str, decision: &Value) -> Value {
    let issued = app
        .call("decision.challenge", json!({ member: decision }), None)
        .await;
    assert!(issued.ok, "{member}: {:?}", issued.error);
    issued.result.unwrap()["challenge"].clone()
}

/// Sends one decision that needs presence (`op`, whose challenge names it under `member`) with
/// every assertion `spec/policy/presence.md` refuses, in turn: none, a challenge the runtime
/// never issued, a fingerprint that is not the challenge's, a challenge a record already
/// consumed (`used`), and a challenge past its lifetime, which moves `clock` 120.001 seconds on.
/// Each is `presence_required` with its reason, and none appends a record or consumes a
/// challenge.
pub async fn refuses_every_bad_assertion(
    app: &mut Client,
    temp: &Temp,
    clock: &FakeClock,
    op: &str,
    member: &str,
    decision: &Value,
    used: &Value,
) {
    let params = |presence: Value| json!({"decision": decision, "presence": presence});
    refuses_every_bad_assertion_in(app, temp, clock, op, member, decision, used, &params).await;
}

/// [`refuses_every_bad_assertion`] for an operation whose parameters `params` builds around the
/// assertion, such as one that carries its decision's members beside `presence`.
#[expect(
    clippy::too_many_arguments,
    reason = "the decision, its operation and its parameters"
)]
pub async fn refuses_every_bad_assertion_in(
    app: &mut Client,
    temp: &Temp,
    clock: &FakeClock,
    op: &str,
    member: &str,
    decision: &Value,
    used: &Value,
    params: &dyn Fn(Value) -> Value,
) {
    let before = appended_and_consumed(temp);
    let live = issue_challenge(app, member, decision).await;
    let never = json!({
        "presence_assertion": 1,
        "challenge": "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY",
        "decision_fingerprint": live["decision_fingerprint"],
        "method": "biometry",
        "authenticated_at": live["issued_at"],
    });
    let mut altered = answering(&live);
    altered["decision_fingerprint"] = json!("0".repeat(64));
    let cases = [
        ("missing", Value::Null),
        ("unknown_challenge", never),
        ("decision_mismatch", altered),
        ("used", used.clone()),
    ];
    for (reason, presence) in cases {
        let refused = app.call(op, params(presence), None).await;
        let error = refused
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("{op} without a valid assertion ({reason}) was accepted"));
        assert_eq!(
            (error.code.as_str(), error.details["reason"].as_str()),
            ("presence_required", Some(reason)),
            "{op}: {error:?}"
        );
    }
    let late = issue_challenge(app, member, decision).await;
    clock
        .0
        .fetch_add(CHALLENGE_LIFETIME_MS + 1, Ordering::SeqCst);
    let refused = app.call(op, params(answering(&late)), None).await;
    let error = refused.error.expect("an expired challenge is refused");
    assert_eq!(
        (error.code.as_str(), error.details["reason"].as_str()),
        ("presence_required", Some("expired")),
        "{op}"
    );
    assert_eq!(
        appended_and_consumed(temp),
        before,
        "{op}: a refusal appends nothing and consumes no challenge"
    );
}

/// Counts the assertions taken and those still held; dropping one releases it. While told to
/// refuse, it takes none and answers with [`FakePower::REFUSAL`].
#[derive(Default)]
pub struct FakePower {
    refuse: AtomicBool,
    taken: AtomicUsize,
    held: Arc<AtomicUsize>,
}

struct Assertion(Arc<AtomicUsize>);

impl Drop for Assertion {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl PowerAssertions for FakePower {
    fn prevent_idle_sleep(&self) -> Result<Held, String> {
        if self.refuse.load(Ordering::SeqCst) {
            return Err(Self::REFUSAL.to_owned());
        }
        self.taken.fetch_add(1, Ordering::SeqCst);
        self.held.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Assertion(Arc::clone(&self.held))))
    }
}

impl FakePower {
    /// Why it takes no assertion while told to refuse.
    pub const REFUSAL: &str = "the fake power assertions refused";

    /// Refuses every assertion asked for from now on, or takes them again.
    pub fn refuse(&self, refuse: bool) {
        self.refuse.store(refuse, Ordering::SeqCst);
    }

    /// How many assertions were taken, and how many are held now.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.taken.load(Ordering::SeqCst),
            self.held.load(Ordering::SeqCst),
        )
    }
}

/// The platform's part of a run without approval for tests (`overcoil_runtime::unapproved`): a
/// spawn that starts the process through the standard library in a group of its own and counts
/// what it started, a code directory hash that is the file's bytes' SHA-256, and a bundle that
/// counts as Overcoil's when its name starts with `Overcoil`. Nothing here disclaims anything;
/// the macOS spawn is `macos::` tests' to judge.
/// It signs a bundle with `overcoil_fixtures::signing`, and fails to while `signing_fails` holds;
/// forgetting a bundle's privacy records records the bundle and
/// identifier, and fails while `forget_fails` holds; and a preflight answers what `answers` holds
/// for the program, every service undecided when it holds nothing, and can't tell for a program
/// it maps to none.
#[derive(Default)]
pub struct FakeUnapproved {
    pub started: Arc<Mutex<Vec<PathBuf>>>,
    pub forgotten: Mutex<Vec<(PathBuf, String)>>,
    pub forget_fails: std::sync::atomic::AtomicBool,
    pub answers:
        Mutex<BTreeMap<PathBuf, Option<BTreeMap<&'static str, overcoil_runtime::privacy::Answer>>>>,
    /// Every program a preflight was asked of, with the environment it got.
    pub preflighted: Mutex<Vec<(PathBuf, BTreeMap<String, String>)>>,
    /// Whether signing a command's bundle fails.
    pub signing_fails: std::sync::atomic::AtomicBool,
}

struct CountingSpawn(Arc<Mutex<Vec<PathBuf>>>);

impl overcoil_engine::process::DisclaimedSpawn for CountingSpawn {
    fn spawn(
        &self,
        invocation: &overcoil_engine::process::Invocation,
    ) -> std::io::Result<overcoil_engine::process::Spawned> {
        use overcoil_engine::process::{Errors, Spawned, standard_command};
        use std::os::unix::process::CommandExt;
        let mut command = standard_command(invocation, Errors::Piped);
        command.process_group(0);
        let child = command.spawn()?;
        self.0.lock().unwrap().push(invocation.executable.clone());
        Spawned::from_child(child)
    }
}

impl FakeUnapproved {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The executable of every run started without approval, in order.
    pub fn started(&self) -> Vec<PathBuf> {
        self.started.lock().unwrap().clone()
    }
}

impl overcoil_runtime::unapproved::Platform for FakeUnapproved {
    fn spawner(&self) -> Arc<dyn overcoil_engine::process::DisclaimedSpawn> {
        Arc::new(CountingSpawn(Arc::clone(&self.started)))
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
            || fs::read_to_string(bundle.join("Contents/Info.plist"))
                .is_ok_and(|plist| plist.contains("dev.overcoil.run."))
    }

    fn verified_signature(&self, path: &Path) -> Option<overcoil_runtime::unapproved::Signature> {
        let (identifier, code_directory_hash) = overcoil_fixtures::signing::verified(path)?;
        Some(overcoil_runtime::unapproved::Signature {
            identifier,
            team: None,
            code_directory_hash,
        })
    }

    fn sign_bundle(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
        if self.signing_fails.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("codesign failed".to_owned());
        }
        overcoil_fixtures::signing::sign(bundle, identifier).map_err(|error| error.to_string())
    }

    fn forget(&self, bundle: &Path, identifier: &str) -> Result<(), String> {
        if self.forget_fails.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("tccutil failed".to_owned());
        }
        self.forgotten
            .lock()
            .unwrap()
            .push((bundle.to_path_buf(), identifier.to_owned()));
        Ok(())
    }

    fn preflight(
        &self,
        program: &Path,
        env: &BTreeMap<String, String>,
    ) -> Result<overcoil_runtime::privacy::Answers, String> {
        use overcoil_runtime::privacy::{Answer, SERVICES};
        self.preflighted
            .lock()
            .unwrap()
            .push((program.to_path_buf(), env.clone()));
        let answers = self.answers.lock().unwrap();
        let answered = match answers.get(program) {
            Some(None) => return Err("the probe didn\u{2019}t start".to_owned()),
            Some(Some(answered)) => answered.clone(),
            None => BTreeMap::new(),
        };
        Ok(SERVICES
            .iter()
            .map(|service| {
                (
                    service,
                    answered
                        .get(service.name)
                        .copied()
                        .unwrap_or(Answer::Undecided),
                )
            })
            .collect())
    }
}

/// Helpers for a command file's schedules, which clippy allows to unwrap in a test module.
#[cfg(test)]
pub mod file_schedules {
    use super::*;

    /// The command file `bytes` with its `schedule` member set to `entries`, a list of entries
    /// in the form a proposal takes but `overcoil_schedule`, or left out when `entries` is null.
    pub fn with_schedule(bytes: &[u8], entries: &Value) -> Vec<u8> {
        if entries.is_null() {
            overcoil_format::remove_member(bytes, "schedule").unwrap()
        } else {
            overcoil_format::set_member(bytes, "schedule", entries).unwrap()
        }
    }

    /// Writes a command file and waits until the catalogue serves it, its change reported as
    /// the platform would through `watcher`; the bound is one no healthy runtime reaches.
    pub async fn serve(
        temp: &Temp,
        watcher: &FakeWatcher,
        client: &mut Client,
        name: &str,
        bytes: &[u8],
    ) {
        temp.write_command(name, bytes);
        watcher.report(vec![Change::At(temp.root.clone())]);
        let revision = overcoil_format::full_file_revision(bytes);
        tokio::time::timeout(BOUND, async {
            loop {
                let shown = client
                    .call(
                        "command.show",
                        json!({"command": format!("fixtures/{name}.md")}),
                        None,
                    )
                    .await;
                if shown
                    .result
                    .is_some_and(|result| result["full_file_revision"] == revision)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the catalogue never served {name}.md"));
    }

    /// The decision that approves the command's present file as its run setting `automatic`
    /// records it: its digests from `command.show`, `allow_scoped` with an `any_valid` scope.
    pub async fn present_decision(app: &mut Client, command_id: &str) -> Value {
        let shown = app
            .call("command.show", json!({"command": command_id}), None)
            .await
            .result
            .unwrap();
        json!({
            "command_id": command_id,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "allow_scoped",
            "scope": {"kind": "any_valid"},
            "target": null,
            "profiles": [],
            "secret_grants": [],
        })
    }

    /// Approves the command's present file as the app does after the person's one tap.
    pub async fn approve_present(app: &mut Client, command_id: &str) -> Response {
        let decision = present_decision(app, command_id).await;
        app.admit(json!({"decision": decision})).await
    }

    /// [`present_decision`] as the app makes it for the command's latest admission: for a flow,
    /// the pins it records, every child unchanged, and the step grants the runtime derives, and
    /// for a file whose run setting is `touch_id`, `confirm` with no scope.
    pub async fn admitted_decision(temp: &Temp, app: &mut Client, command_id: &str) -> Value {
        let mut decision = present_decision(app, command_id).await;
        let admission = temp
            .open_store()
            .records()
            .unwrap()
            .into_iter()
            .rev()
            .find_map(|record| match record.payload {
                Payload::Admission(admission) if admission.command_id == command_id => {
                    Some(admission)
                }
                _ => None,
            })
            .unwrap();
        let bytes = fs::read(temp.root.join(&admission.source.path)).unwrap();
        if parse_document(&bytes).document.unwrap().run_setting()
            == overcoil_format::RunSetting::TouchId
        {
            decision["policy"] = json!("confirm");
            decision["scope"] = Value::Null;
        }
        if let Some(flow) = admission.flow {
            // The grants are the ones `admission.forecast` derives from each step's child, one
            // per step that takes one, in written order: the person chooses none.
            let forecast = app.call("admission.forecast", decision.clone(), None).await;
            assert!(forecast.ok, "{command_id}: {:?}", forecast.error);
            let forecast = Value::Object(forecast.result.unwrap());
            decision["children"] = serde_json::to_value(&flow.children).unwrap();
            decision["step_grants"] = forecast["flow"]["steps"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["grant"].clone())
                .filter(|grant| !grant.is_null())
                .collect();
        }
        decision
    }

    /// Approves the command's present file in the app with [`admitted_decision`], as the person's
    /// one tap does, and answers the schedules its file holds, in its order.
    pub async fn approve_as_admitted(
        temp: &Temp,
        app: &mut Client,
        command_id: &str,
    ) -> Vec<String> {
        let decision = admitted_decision(temp, app, command_id).await;
        let admitted = app.admit(json!({"decision": decision})).await;
        assert!(admitted.ok, "{command_id}: {:?}", admitted.error);
        in_file_order(temp, command_id)
    }

    /// The IDs of the schedules the command's file holds, in the order of its entries, read
    /// from the store.
    pub fn in_file_order(temp: &Temp, command_id: &str) -> Vec<String> {
        let db = temp.db();
        let mut statement = db
            .prepare(
                "SELECT schedule_id FROM schedules
                 WHERE command_id = ?1 AND position IS NOT NULL AND state <> 'removed'
                 ORDER BY position",
            )
            .unwrap();
        statement
            .query_map([command_id], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}
