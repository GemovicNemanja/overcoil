//! Reconciling the catalogue from file-system events on the registered roots (`ARCHITECTURE.md` §8.1).
//!
//! The platform's watcher reports changes behind [`RootWatcher`]; the binary takes
//! [`crate::platform::root_watcher`], FSEvents on macOS, and a test substitutes one it drives by
//! hand. A change in a directory the walk reads marks the catalogue for reconciliation, and a
//! burst of them, such as an editor's save, is debounced into one ([`Debounce`]). Lost or
//! coalesced events, a watched root that appears, moves or goes away, a volume mounted or
//! unmounted below one, a wake from sleep and a root whose availability changed each lead to a
//! full rescan after the roots are watched again.
//!
//! macOS can also lose a change and report no loss, under heavy file-system load: the stream
//! and its history both leave it out. So every [`CHECK_INTERVAL`] the loop also walks each root
//! it may read and compares every command file's identity and times with the stamp the served
//! catalogue holds for it, opening no file ([`checked`]), and a file that differs is marked as
//! an event naming its directory is. A change is in the catalogue within one interval of
//! happening, whatever the platform delivered.
//!
//! A burst of changes that names only directories under the roots reads again only below those
//! directories, and of the files there only those whose identity and times changed
//! (`overcoil_catalogue::rescan`); every other entry stays as the served catalogue has it, which
//! is what a full scan would find, since nothing else changed. Anything else, and every
//! reconciliation a decision asks for, scans every registered root whole. Either way the
//! reconciliation commits the `observe` transaction of `spec/storage/transactions.md` per root
//! that has a changed row to write. It holds
//! `Shared::writer`, so it never interleaves with a managed write, an archive, a restore or a
//! recovery, and holds the store only to read the rows it knew and to commit: the scan itself
//! runs with the store free, so dispatch never waits for it. A root the runtime may not read is
//! never watched, so the watch follows Full Disk Access as the scan does, and dispatch re-reads
//! the source whatever the catalogue says. Deciding which roots may be read, and whether one's
//! availability changed, reads each root's volume, so it runs off the async threads as the scan
//! does. A watch's sink reaches only the changes waiting, never the runtime's state, so nothing
//! a watcher's thread drops stops a watch.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use overcoil_catalogue::{Catalogue, Root, ScanOptions, is_walked};
use overcoil_engine::locations::Reach;
use tokio::sync::{Notify, watch};

use crate::catalogue::{self, RegisteredRoot};
use crate::clock::Readings;
use crate::server::Shared;

/// What a watcher reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The entries of this directory, or this file, changed.
    At(PathBuf),
    /// Events were lost or coalesced, so what changed is unknown: everything is scanned again.
    Lost,
    /// A watched root itself, or a volume below one, appeared, moved or went away: the roots are
    /// watched again and everything is scanned again.
    Moved,
}

/// What a watcher calls with each batch of changes, from a thread of its own.
pub type Sink = Arc<dyn Fn(Vec<Change>) + Send + Sync>;

/// A running watch. Dropping it stops the watch; nothing calls its sink afterwards.
pub trait Watch: Send {}

/// Watches directories for changes. The binary takes the platform's from
/// [`crate::platform::root_watcher`]; a test substitutes one it drives by hand, so no test
/// depends on how fast the platform delivers an event.
pub trait RootWatcher: Send + Sync {
    /// Starts watching every directory in `paths` and everything below them, from now on, and
    /// hands each batch of changes to `sink`. An error is reported and the catalogue is then
    /// reconciled only at start, after a decision about it, on wake, when a root's availability
    /// changes and when a check finds a file that changed ([`checked`]).
    fn watch(&self, paths: &[PathBuf], sink: Sink) -> Result<Box<dyn Watch>, String>;

    /// What paces the loop's checks of the roots ([`checked`]), which find what this watcher's
    /// events missed: every [`CHECK_INTERVAL`] unless the watcher says otherwise.
    fn pace(&self) -> Pace {
        Pace::Every(CHECK_INTERVAL)
    }
}

/// What paces the loop's checks of the roots.
#[derive(Debug, Clone)]
pub enum Pace {
    /// A check every so long, on the process's monotonic clock.
    Every(Duration),
    /// A check each time this is notified, which a test does by hand, so no test waits an
    /// interval out.
    ByHand(Arc<Notify>),
}

/// The loop's checks, as their [`Pace`] has them come.
enum Checks {
    Every(tokio::time::Interval),
    ByHand(Arc<Notify>),
}

impl Checks {
    fn new(pace: Pace) -> Self {
        match pace {
            Pace::Every(period) => {
                // An interval of no length is refused by the timer.
                let period = period.max(Duration::from_millis(1));
                let mut interval =
                    tokio::time::interval_at(tokio::time::Instant::now() + period, period);
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                Self::Every(interval)
            }
            Pace::ByHand(notify) => Self::ByHand(notify),
        }
    }

    /// Waits for the next check.
    async fn next(&mut self) {
        match self {
            Self::Every(interval) => {
                interval.tick().await;
            }
            Self::ByHand(notify) => notify.notified().await,
        }
    }
}

/// The watcher of a platform with no file-system events: it watches nothing and never calls
/// its sink.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unwatched;

struct Nothing;

impl Watch for Nothing {}

impl RootWatcher for Unwatched {
    fn watch(&self, _paths: &[PathBuf], _sink: Sink) -> Result<Box<dyn Watch>, String> {
        Ok(Box::new(Nothing))
    }
}

/// How long a burst of changes is gathered before the catalogue is reconciled. The clock is the
/// caller's: this type only decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Debounce {
    /// How long, in milliseconds, no change must arrive before the burst counts as over.
    pub quiet_ms: u64,
    /// The longest, in milliseconds, a burst is gathered from its first change, so a directory
    /// that never stops changing is still reconciled.
    pub max_ms: u64,
}

impl Debounce {
    /// An editor's save is a few changes within tens of milliseconds; 300 ms of quiet gathers
    /// it whole, and a change shows within 2 s however busy the directory.
    pub const DEFAULT: Self = Self {
        quiet_ms: 300,
        max_ms: 2_000,
    };

    /// How much longer to wait at `now_ms` for a burst whose first change arrived at `first_ms`
    /// and whose latest at `last_ms`; none once it is due.
    pub fn remaining(&self, first_ms: u64, last_ms: u64, now_ms: u64) -> Option<u64> {
        let due = last_ms
            .saturating_add(self.quiet_ms)
            .min(first_ms.saturating_add(self.max_ms));
        (now_ms < due).then(|| due - now_ms)
    }
}

/// How often the loop checks for a wake from sleep, for a root whose availability changed, and
/// for a command file that changed without an event saying so ([`checked`]).
pub const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// How much more the clock that counts sleep must have advanced than the one that doesn't, in
/// milliseconds, for the runtime to count it as a wake.
pub const SLEPT_MS: i64 = 5_000;

/// Whether the Mac slept, or booted again, between two readings: the time asleep grew by at
/// least [`SLEPT_MS`] (`crate::clock`, the boot clocks), or the boot session changed.
pub fn slept(previous: &Readings, now: &Readings) -> bool {
    if previous.boot != now.boot {
        return true;
    }
    let before = previous.continuous_ms.saturating_sub(previous.uptime_ms);
    let after = now.continuous_ms.saturating_sub(now.uptime_ms);
    after.saturating_sub(before) >= SLEPT_MS
}

/// Whether a change at `path` can change what a scan of `roots` finds: a change in a directory
/// the walk reads (`overcoil_catalogue::is_walked`), or at or above a root. A change below a
/// skipped or saved-examples directory, or deeper than the walk goes, is not. A path under no
/// root can't be judged, so it counts.
pub fn relevant(roots: &[Root], path: &Path, options: &ScanOptions) -> bool {
    for root in roots {
        if let Ok(relative) = path.strip_prefix(&root.path) {
            let relative = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            return is_walked(&root.path, &relative, options);
        }
        if root.path.starts_with(path) {
            return true;
        }
    }
    true
}

/// The directories to watch: every root the runtime may read under `reach`. A root in a
/// protected location without the grant, or on a volume that is not mounted, is left out
/// (`catalogue::withheld`), as the scan leaves it unread.
pub fn watched_paths(roots: &[Root], reach: &Reach) -> Vec<PathBuf> {
    roots
        .iter()
        .filter(|root| catalogue::withheld(root, reach).is_none())
        .map(|root| root.path.clone())
        .collect()
}

/// Whether any root's availability now differs from the one the served catalogue records; a
/// root the served catalogue doesn't list counts as changed.
fn availability_changed(roots: &[RegisteredRoot], served: &Catalogue, reach: &Reach) -> bool {
    roots.iter().any(|registered| {
        served
            .root(&registered.root.name)
            .map(|status| status.availability)
            != Some(catalogue::root_availability(&registered.root, reach))
    })
}

/// What a check every [`CHECK_INTERVAL`] decides: whether the catalogue must be reconciled,
/// after watching the roots again, because the Mac slept between `previous` and `now`
/// ([`slept`]) or a root's availability differs from the served catalogue's. It reads every
/// root's folder, so the loop runs it off the async threads.
pub fn due_after_check(
    previous: &Readings,
    now: &Readings,
    roots: &[RegisteredRoot],
    served: &Catalogue,
    reach: &Reach,
) -> bool {
    slept(previous, now) || availability_changed(roots, served, reach)
}

/// What a check every [`CHECK_INTERVAL`] finds (`ARCHITECTURE.md` §8.1): everything, after watching
/// the roots again, when [`due_after_check`] says so; otherwise the directories where a command
/// file differs from the one the served catalogue holds, found without opening a file
/// (`overcoil_catalogue::drifted`) and judged by [`needed`] as a watcher's report of them is.
/// macOS can lose a file-system event without reporting the loss, so this is what bounds how
/// long the catalogue can miss a change. None when nothing changed: an unchanged root is walked
/// and nothing in it read. It reads every root's folder, so the loop runs it off the async
/// threads.
pub fn checked(
    previous: &Readings,
    now: &Readings,
    roots: &[RegisteredRoot],
    served: &Catalogue,
    reach: &Reach,
    reading_skipped: &BTreeSet<PathBuf>,
) -> Option<Due> {
    if due_after_check(previous, now, roots, served, reach) {
        return Some(Due {
            rearm: true,
            scope: Scope::Everything,
        });
    }
    let roots: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
    let options = catalogue::scan_options(&roots, reach, reading_skipped, None);
    let changes = overcoil_catalogue::drifted(&roots, &options, served)
        .into_iter()
        .map(Change::At)
        .collect();
    needed(&roots, changes)
}

/// What a reconciliation reads again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// Every root, whole: lost or coalesced events, a moved root, a wake, a root whose
    /// availability changed, and every decision that asks.
    Everything,
    /// Only below these directories, each under, at or above a root.
    Below(BTreeSet<PathBuf>),
}

/// A reconciliation that is due: what it reads, and whether the roots are watched again first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub rearm: bool,
    pub scope: Scope,
}

impl Due {
    /// Takes in what `other` asks for too: the wider scope, and watching again if either asks.
    fn merge(&mut self, other: Due) {
        self.rearm |= other.rearm;
        match (&mut self.scope, other.scope) {
            (Scope::Everything, _) => {}
            (scope, Scope::Everything) => *scope = Scope::Everything,
            (Scope::Below(paths), Scope::Below(more)) => paths.extend(more),
        }
    }
}

/// Whether `path` is under, at or above one of the roots, so a rescan below it can be placed.
fn placed(roots: &[Root], path: &Path) -> bool {
    roots
        .iter()
        .any(|root| path.starts_with(&root.path) || root.path.starts_with(path))
}

/// Which of `changes` call for a reconciliation of `roots`, and what it reads: none when no
/// change can change what a scan finds. A `Change::At` counts when [`relevant`], and reads below
/// its path, or everything for a path under no root; `Lost` and `Moved` always count and read
/// everything, and `Moved` also watches again.
pub fn needed(roots: &[Root], changes: Vec<Change>) -> Option<Due> {
    let options = ScanOptions::new();
    let mut due: Option<Due> = None;
    for change in changes {
        let next = match change {
            Change::At(path) if !relevant(roots, &path, &options) => continue,
            Change::At(path) if placed(roots, &path) => Due {
                rearm: false,
                scope: Scope::Below(BTreeSet::from([path])),
            },
            Change::At(_) | Change::Lost => Due {
                rearm: false,
                scope: Scope::Everything,
            },
            Change::Moved => Due {
                rearm: true,
                scope: Scope::Everything,
            },
        };
        match &mut due {
            Some(due) => due.merge(next),
            None => due = Some(next),
        }
    }
    due
}

/// Changes waiting to be reconciled, timed in milliseconds on the caller's clock.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pending {
    first_ms: Option<u64>,
    last_ms: u64,
    due: Option<Due>,
}

impl Pending {
    /// Notes at `now_ms` a reconciliation of everything; `rearm` when the roots must be watched
    /// again first.
    pub fn mark(&mut self, now_ms: u64, rearm: bool) {
        self.mark_due(
            now_ms,
            Due {
                rearm,
                scope: Scope::Everything,
            },
        );
    }

    /// Notes at `now_ms` a reconciliation as `due` asks for it, merged with what waits.
    pub fn mark_due(&mut self, now_ms: u64, due: Due) {
        self.first_ms.get_or_insert(now_ms);
        self.last_ms = now_ms;
        match &mut self.due {
            Some(waiting) => waiting.merge(due),
            None => self.due = Some(due),
        }
    }

    /// How much longer to wait at `now_ms`; none when nothing waits or the burst is due.
    pub fn remaining(&self, debounce: Debounce, now_ms: u64) -> Option<u64> {
        self.first_ms
            .and_then(|first_ms| debounce.remaining(first_ms, self.last_ms, now_ms))
    }

    /// Takes what waits: none when nothing does.
    pub fn take(&mut self) -> Option<Due> {
        std::mem::take(self).due
    }
}

/// What a watch's sink reaches: the changes waiting and the loop's wake. The sink holds it
/// weakly, and it holds no watch, so whatever a watcher's own thread drops is never a watch:
/// a stream is never stopped from inside its own delivery.
struct Signal {
    started: Instant,
    pending: Mutex<Pending>,
    wake: Notify,
}

impl Signal {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn mark(&self, due: Due) {
        let now = self.now_ms();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .mark_due(now, due);
        self.wake.notify_one();
    }
}

/// The watch held now, and whether the runtime stopped watching for good. One lock covers both,
/// so a watch started while the runtime stops is dropped rather than held past the stop.
#[derive(Default)]
struct Held {
    watch: Option<Box<dyn Watch>>,
    stopped: bool,
}

/// The watch the runtime holds and the changes waiting for the loop.
pub struct Watching {
    signal: Arc<Signal>,
    held: Mutex<Held>,
}

impl Default for Watching {
    fn default() -> Self {
        Self {
            signal: Arc::new(Signal {
                started: Instant::now(),
                pending: Mutex::new(Pending::default()),
                wake: Notify::new(),
            }),
            held: Mutex::new(Held::default()),
        }
    }
}

impl Watching {
    /// Marks every root for reconciliation, after watching the roots again when `rearm`, and
    /// wakes the loop.
    pub fn mark(&self, rearm: bool) {
        self.signal.mark(Due {
            rearm,
            scope: Scope::Everything,
        });
    }

    fn remaining(&self) -> Option<Duration> {
        let now = self.signal.now_ms();
        self.signal
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remaining(Debounce::DEFAULT, now)
            .map(Duration::from_millis)
    }

    fn take(&self) -> Option<Due> {
        self.signal
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The sink for a watch of `roots`: it marks the changes [`needed`] judges, while this
    /// `Watching` lasts, and does nothing after.
    pub fn sink(&self, roots: Vec<Root>) -> Sink {
        let signal = Arc::downgrade(&self.signal);
        Arc::new(move |changes| {
            if let Some(due) = needed(&roots, changes)
                && let Some(signal) = signal.upgrade()
            {
                signal.mark(due);
            }
        })
    }

    /// Holds `watch` in place of the current one, which is dropped after; once stopped, drops
    /// `watch` instead.
    pub fn replace(&self, watch: Option<Box<dyn Watch>>) {
        let dropped = {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            if held.stopped {
                watch
            } else {
                std::mem::replace(&mut held.watch, watch)
            }
        };
        drop(dropped);
    }

    /// Stops the watch for good: the current one is dropped and none is held again.
    pub fn stop(&self) {
        let current = {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            held.stopped = true;
            held.watch.take()
        };
        drop(current);
    }
}

/// Watches `paths` for changes to `roots`, replacing the current watch; with no path to watch,
/// the current one is dropped.
fn start_watch(shared: &Shared, roots: Vec<Root>, paths: &[PathBuf]) {
    if paths.is_empty() {
        shared.watching.replace(None);
        return;
    }
    match shared.watcher.watch(paths, shared.watching.sink(roots)) {
        Ok(watch) => shared.watching.replace(Some(watch)),
        Err(error) => {
            shared.watching.replace(None);
            eprintln!("overcoil-runtime: the registered roots are not watched: {error}");
            shared.log.failed(crate::runtime_log::Failure::Watch(
                crate::runtime_log::Watched::Roots,
            ));
        }
    }
}

/// Watches the roots the runtime may read under `reach`, replacing the current watch, on this
/// thread: what the start does, which reads the roots before anything dispatches.
pub(crate) fn arm_starting(shared: &Shared, roots: &[RegisteredRoot], reach: &Reach) {
    let roots: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
    let paths = watched_paths(&roots, reach);
    start_watch(shared, roots, &paths);
}

/// Watches the roots the runtime may read under `reach`, replacing the current watch. Which
/// roots it may read is decided off the async threads, since that reads each root's volume.
pub(crate) async fn arm(shared: &Shared, roots: &[RegisteredRoot], reach: &Reach) {
    let roots: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
    let decided = {
        let (roots, reach) = (roots.clone(), reach.clone());
        tokio::task::spawn_blocking(move || watched_paths(&roots, &reach)).await
    };
    match decided {
        Ok(paths) => start_watch(shared, roots, &paths),
        Err(error) => {
            shared.watching.replace(None);
            eprintln!("overcoil-runtime: the registered roots are not watched: {error}");
            shared.log.failed(crate::runtime_log::Failure::Watch(
                crate::runtime_log::Watched::Roots,
            ));
        }
    }
}

/// Watches the current roots again and reconciles the catalogue now, holding the writer: what
/// a change of the roots or of Full Disk Access does.
pub(crate) async fn rearm_and_refresh(shared: &Arc<Shared>) {
    let _writer = shared.writer.lock().await;
    arm(shared, &shared.roots(), &shared.reach()).await;
    catalogue::refresh(shared, shared.now_ms()).await;
}

/// Reconciles the catalogue each time a burst of relevant changes is over, and checks at the
/// watcher's [`Pace`], every [`CHECK_INTERVAL`] for the platform's, for a wake from sleep, a root
/// whose availability changed or a command file that changed without an event ([`checked`], off
/// the async threads), until `stop`. A file the check finds changed is marked as a watcher's
/// report of its directory is, so it is reconciled as an event's change is.
pub(crate) async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    let mut readings = shared.clock.readings();
    let mut checks = Checks::new(shared.watcher.pace());
    loop {
        tokio::select! {
            () = shared.watching.signal.wake.notified() => {}
            () = checks.next() => {
                let now = shared.clock.readings();
                let previous = std::mem::replace(&mut readings, now.clone());
                let (roots, served, reach) = (shared.roots(), shared.catalogue(), shared.reach());
                let plain: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
                let reading = shared
                    .with_store(move |store| catalogue::reading_skipped(store, &plain))
                    .await
                    .unwrap_or_default();
                let due = tokio::task::spawn_blocking(move || {
                    checked(&previous, &now, &roots, &served, &reach, &reading)
                })
                .await;
                match due {
                    Ok(Some(due)) => shared.watching.signal.mark(due),
                    Ok(None) => {}
                    // A check that did not finish is taken as due everything: the
                    // reconciliation reads the roots afresh either way.
                    Err(_) => shared.watching.mark(true),
                }
                continue;
            }
            _ = stop.changed() => return,
        }
        while let Some(wait) = shared.watching.remaining() {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                _ = stop.changed() => return,
            }
        }
        let Some(due) = shared.watching.take() else {
            continue;
        };
        let _writer = shared.writer.lock().await;
        if due.rearm {
            arm(&shared, &shared.roots(), &shared.reach()).await;
        }
        match due.scope {
            Scope::Everything => catalogue::refresh(&shared, shared.now_ms()).await,
            Scope::Below(changed) => {
                catalogue::refresh_below(&shared, shared.now_ms(), changed).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use overcoil_catalogue::{Availability, RootStatus, UnavailableReason};

    use super::*;

    #[test]
    fn a_burst_is_due_after_its_quiet_period_or_its_longest_gathering() {
        let debounce = Debounce::DEFAULT;
        assert_eq!(debounce.remaining(1_000, 1_000, 1_000), Some(300));
        assert_eq!(debounce.remaining(1_000, 1_000, 1_299), Some(1));
        assert_eq!(debounce.remaining(1_000, 1_000, 1_300), None);
        // Each change restarts the quiet period, up to the longest gathering.
        assert_eq!(debounce.remaining(1_000, 2_500, 2_600), Some(200));
        assert_eq!(debounce.remaining(1_000, 2_900, 2_950), Some(50));
        assert_eq!(debounce.remaining(1_000, 2_999, 3_000), None);
        assert_eq!(
            debounce.remaining(u64::MAX - 1, u64::MAX - 1, u64::MAX),
            None
        );
    }

    #[test]
    fn changes_coalesce_into_one_reconciliation_that_watches_again_when_any_asked() {
        let mut pending = Pending::default();
        assert_eq!(pending.remaining(Debounce::DEFAULT, 0), None);
        assert_eq!(pending.take(), None, "nothing waits");
        for at in [10, 20, 30] {
            pending.mark(at, false);
        }
        assert_eq!(pending.remaining(Debounce::DEFAULT, 40), Some(290));
        pending.mark(50, true);
        pending.mark(60, false);
        assert_eq!(pending.remaining(Debounce::DEFAULT, 360), None);
        let everything = |rearm| Due {
            rearm,
            scope: Scope::Everything,
        };
        assert_eq!(pending.take(), Some(everything(true)));
        assert_eq!(pending.take(), None, "taken once");
        pending.mark(70, false);
        assert_eq!(pending.take(), Some(everything(false)));
    }

    #[test]
    fn named_directories_gather_until_anything_asks_for_everything() {
        let below = |paths: &[&str]| Due {
            rearm: false,
            scope: Scope::Below(paths.iter().map(PathBuf::from).collect()),
        };
        let mut pending = Pending::default();
        pending.mark_due(10, below(&["/r/a"]));
        pending.mark_due(20, below(&["/r/b", "/r/a"]));
        assert_eq!(pending.take(), Some(below(&["/r/a", "/r/b"])));
        // Lost events, a moved root or a wake read everything, whichever comes first.
        pending.mark_due(30, below(&["/r/a"]));
        pending.mark(40, false);
        pending.mark_due(50, below(&["/r/b"]));
        assert_eq!(
            pending.take(),
            Some(Due {
                rearm: false,
                scope: Scope::Everything
            })
        );
    }

    #[test]
    fn a_wake_is_time_asleep_or_a_new_boot() {
        let reading = |continuous_ms, uptime_ms, boot: &str| Readings {
            wall_ms: 0,
            continuous_ms,
            uptime_ms,
            boot: boot.to_owned(),
        };
        let before = reading(100_000, 99_000, "a");
        assert!(!slept(&before, &reading(130_000, 129_000, "a")), "awake");
        assert!(!slept(&before, &reading(135_999, 130_000, "a")));
        assert!(
            slept(&before, &reading(136_000, 130_000, "a")),
            "asleep 5 s"
        );
        assert!(slept(&before, &reading(1_000, 1_000, "b")), "booted again");
        // A clock that knows only the wall clock never shows sleep.
        assert!(!slept(
            &reading(5, 5, ""),
            &reading(10_000_000, 10_000_000, "")
        ));
    }

    #[test]
    fn only_a_change_the_walk_could_see_counts() {
        let base = std::env::temp_dir().join(format!("oc-watch-relevant-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("a/log.examples/case")).unwrap();
        fs::create_dir_all(base.join("b")).unwrap();
        fs::write(base.join("a/log.md"), b"").unwrap();
        let root = |name: &str| Root {
            root_id: format!("root_{name}"),
            name: name.to_owned(),
            path: base.join(name),
        };
        let roots = [root("a"), root("b")];
        let options = ScanOptions::new();
        let counts = |path: &str| relevant(&roots, &base.join(path), &options);
        assert!(counts("a"));
        assert!(counts("a/"));
        assert!(counts("a/nested/deeper"));
        assert!(counts("b/notes.md"));
        assert!(!counts("a/node_modules"));
        assert!(!counts("a/nested/target/debug"));
        assert!(!counts("b/.git/objects"));
        assert!(!counts("a/log.examples/case"), "a saved-examples folder");
        assert!(!counts("a/.trash"), "a trash folder");
        assert!(!counts("a/.trash/x.md"));
        assert!(!counts("b/sub/.Trash/y.md"));
        assert!(
            counts("a/sub/trash"),
            "a folder named trash without the dot"
        );
        let mut deep = String::from("a");
        for level in 0..=overcoil_catalogue::MAX_DEPTH {
            deep.push_str(&format!("/d{level}"));
        }
        assert!(!counts(&deep), "deeper than the walk goes");
        // A change above a root, such as the root moving away, and one under no root count.
        assert!(relevant(&roots, &base, &options));
        assert!(relevant(&roots, Path::new("/elsewhere"), &options));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_root_the_runtime_may_not_read_is_not_watched() {
        let base = std::env::temp_dir().join(format!("oc-watch-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("Documents/cmds")).unwrap();
        fs::create_dir_all(base.join("work")).unwrap();
        let home = fs::canonicalize(&base).unwrap();
        let root = |path: PathBuf| Root {
            root_id: "root_00000000000000000000000000".to_owned(),
            name: "r".to_owned(),
            path,
        };
        let documents = root(home.join("Documents/cmds"));
        let work = root(home.join("work"));
        let volume = root(PathBuf::from(format!(
            "/Volumes/OvercoilTestNoSuchVolume{}/cmds",
            std::process::id()
        )));
        let roots = [documents.clone(), work.clone(), volume];
        let unprotected = Reach::unprotected(&home);
        assert_eq!(
            watched_paths(&roots, &unprotected),
            std::slice::from_ref(&work.path)
        );
        assert_eq!(
            watched_paths(&roots, &Reach::Everywhere),
            [documents.path, work.path],
            "with the grant, every mounted root"
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_change_counts_as_the_walk_could_see_it_and_a_move_watches_again() {
        let base = std::env::temp_dir().join(format!("oc-watch-needed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let roots = [Root {
            root_id: "root_a".to_owned(),
            name: "a".to_owned(),
            path: base.clone(),
        }];
        let at = |path: &str| Change::At(base.join(path));
        let everything = |rearm| {
            Some(Due {
                rearm,
                scope: Scope::Everything,
            })
        };
        assert_eq!(needed(&roots, vec![]), None);
        assert_eq!(needed(&roots, vec![at("node_modules")]), None);
        assert_eq!(
            needed(&roots, vec![at(".trash/x.md"), at("sub/.Trash/y.md")]),
            None,
            "a change inside a trash folder triggers nothing"
        );
        assert_eq!(
            needed(&roots, vec![at("node_modules"), at("x"), at("y/z")]),
            Some(Due {
                rearm: false,
                scope: Scope::Below(BTreeSet::from([base.join("x"), base.join("y/z")])),
            }),
            "only what the events name is read again"
        );
        assert_eq!(
            needed(
                &roots,
                vec![at("x"), Change::At(PathBuf::from("/elsewhere"))]
            ),
            everything(false),
            "a path under no root reads everything"
        );
        assert_eq!(
            needed(&roots, vec![at("node_modules"), Change::Lost, at("x")]),
            everything(false)
        );
        assert_eq!(
            needed(&roots, vec![Change::Moved, at("x")]),
            everything(true)
        );
        let above = base.parent().unwrap().to_path_buf();
        assert_eq!(
            needed(&roots, vec![Change::At(above.clone())]),
            Some(Due {
                rearm: false,
                scope: Scope::Below(BTreeSet::from([above])),
            }),
            "a path above a root reads that root again"
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_check_is_due_after_a_wake_or_when_a_roots_availability_changed() {
        let base = std::env::temp_dir().join(format!("oc-watch-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("Documents/cmds")).unwrap();
        fs::create_dir_all(base.join("work")).unwrap();
        let home = fs::canonicalize(&base).unwrap();
        let registered = |name: &str, path: PathBuf| RegisteredRoot {
            root: Root {
                root_id: format!("root_{name}"),
                name: name.to_owned(),
                path,
            },
            registered_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let roots = [
            registered("work", home.join("work")),
            registered("documents", home.join("Documents/cmds")),
        ];
        let served = |work: Availability, documents: Availability| Catalogue {
            roots: [(&roots[0], work), (&roots[1], documents)]
                .into_iter()
                .map(|(registered, availability)| RootStatus {
                    root: registered.root.clone(),
                    availability,
                    truncated: false,
                })
                .collect(),
            entries: Vec::new(),
        };
        let unprotected = Reach::unprotected(&home);
        let withheld = Availability::Unavailable(UnavailableReason::FullDiskAccess);
        let as_served = served(Availability::Available, withheld);
        let reading = |continuous_ms| Readings {
            wall_ms: 0,
            continuous_ms,
            uptime_ms: 1_000,
            boot: "a".to_owned(),
        };
        let (before, awake, woke) = (reading(1_000), reading(1_000), reading(10_000));
        let due = |now: &Readings, served: &Catalogue, reach: &Reach| {
            due_after_check(&before, now, &roots, served, reach)
        };

        assert!(!due(&awake, &as_served, &unprotected), "nothing changed");
        assert!(due(&woke, &as_served, &unprotected), "a wake");
        // The grant arrived, so the protected root is readable now.
        assert!(due(&awake, &as_served, &Reach::Everywhere));
        assert!(!due(
            &awake,
            &served(Availability::Available, Availability::Available),
            &Reach::Everywhere
        ));
        // A root that went away, and one the served catalogue doesn't list.
        fs::remove_dir_all(home.join("work")).unwrap();
        assert!(due(&awake, &as_served, &unprotected));
        let missing = Availability::Unavailable(UnavailableReason::Missing);
        assert!(!due(&awake, &served(missing, withheld), &unprotected));
        let unlisted = Catalogue {
            roots: served(missing, withheld).roots[..1].to_vec(),
            entries: Vec::new(),
        };
        assert!(due(&awake, &unlisted, &unprotected), "a root not served");
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_check_names_what_changed_without_an_event_and_nothing_when_nothing_did() {
        let base = std::env::temp_dir().join(format!("oc-watch-checked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("r/a")).unwrap();
        fs::write(base.join("r/a/one.md"), b"Not a command, still an entry.\n").unwrap();
        let path = fs::canonicalize(base.join("r")).unwrap();
        let roots = [RegisteredRoot {
            root: Root {
                root_id: "root_r".to_owned(),
                name: "r".to_owned(),
                path: path.clone(),
            },
            registered_at: "2026-01-01T00:00:00Z".to_owned(),
        }];
        let plain: Vec<Root> = roots.iter().map(|root| root.root.clone()).collect();
        let wall_ms = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        // A clock an hour ahead, so every file the scan reads has settled and carries a stamp.
        let skipping = BTreeSet::new();
        let options = catalogue::scan_options(
            &plain,
            &Reach::Everywhere,
            &skipping,
            Some(wall_ms + 3_600_000),
        );
        let served = overcoil_catalogue::reconcile(overcoil_catalogue::scan(&plain, &options), &[])
            .catalogue;
        let reading = |continuous_ms| Readings {
            wall_ms: 0,
            continuous_ms,
            uptime_ms: 1_000,
            boot: "a".to_owned(),
        };
        let (before, awake) = (reading(1_000), reading(1_000));
        let check = || {
            checked(
                &before,
                &awake,
                &roots,
                &served,
                &Reach::Everywhere,
                &skipping,
            )
        };

        assert_eq!(check(), None, "nothing changed");
        fs::create_dir_all(path.join("node_modules")).unwrap();
        fs::write(path.join("node_modules/dep.md"), b"").unwrap();
        assert_eq!(check(), None, "a directory the walk skips");
        fs::write(path.join("a/two.md"), b"").unwrap();
        assert_eq!(
            check(),
            Some(Due {
                rearm: false,
                scope: Scope::Below(BTreeSet::from([path.join("a")])),
            }),
            "read again as an event naming the directory is"
        );
        assert_eq!(
            checked(
                &before,
                &reading(10_000),
                &roots,
                &served,
                &Reach::Everywhere,
                &skipping,
            ),
            Some(Due {
                rearm: true,
                scope: Scope::Everything,
            }),
            "a wake reads everything after watching again"
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_platforms_watcher_is_checked_every_interval() {
        assert!(matches!(Unwatched.pace(), Pace::Every(CHECK_INTERVAL)));
    }

    /// A watch that counts how many of its kind are held.
    struct Counted(Arc<std::sync::atomic::AtomicUsize>);

    impl Watch for Counted {}

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    fn a_watch_replaced_or_started_after_the_stop_is_dropped() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let live = Arc::new(AtomicUsize::new(0));
        let counted = || -> Option<Box<dyn Watch>> {
            live.fetch_add(1, Ordering::SeqCst);
            Some(Box::new(Counted(Arc::clone(&live))))
        };
        let watching = Watching::default();
        watching.replace(counted());
        assert_eq!(live.load(Ordering::SeqCst), 1);
        watching.replace(counted());
        assert_eq!(
            live.load(Ordering::SeqCst),
            1,
            "the earlier watch is dropped"
        );
        watching.replace(None);
        assert_eq!(live.load(Ordering::SeqCst), 0);
        watching.replace(counted());
        watching.stop();
        assert_eq!(live.load(Ordering::SeqCst), 0, "stopping drops the watch");
        // A watch started while the runtime stopped, such as by a re-arm already under way, is
        // never held.
        watching.replace(counted());
        assert_eq!(live.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_sink_marks_what_counts_while_its_watching_lasts_and_nothing_after() {
        let base = std::env::temp_dir().join(format!("oc-watch-sink-{}", std::process::id()));
        let roots = vec![Root {
            root_id: "root_a".to_owned(),
            name: "a".to_owned(),
            path: base.clone(),
        }];
        let watching = Watching::default();
        let sink = watching.sink(roots);
        sink(vec![Change::At(base.join("node_modules"))]);
        assert_eq!(watching.take(), None, "a change the walk can't see");
        sink(vec![Change::At(base.clone())]);
        sink(vec![Change::Moved]);
        assert!(watching.remaining().is_some(), "the burst is gathered");
        assert_eq!(
            watching.take(),
            Some(Due {
                rearm: true,
                scope: Scope::Everything,
            }),
            "a moved root reads everything after watching again"
        );
        drop(watching);
        // The platform's thread may still deliver a batch; it reaches nothing.
        sink(vec![Change::Lost]);
    }
}
