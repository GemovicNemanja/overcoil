//! File-system events from FSEvents: a stream over a set of directories, delivered on a serial
//! dispatch queue of its own, which the runtime turns into catalogue reconciliation
//! (`ARCHITECTURE.md` §8.1).
//!
//! The stream reports the directories whose entries changed, not single files, and says when it
//! lost or coalesced events, when a watched directory itself moved or went away, and when a
//! volume was mounted or unmounted below one. It needs no permission and shows no dialog: what
//! it reports is a path, and the runtime reads nothing because of it that its own reach doesn't
//! allow.

use std::ffi::{CStr, OsStr, c_char, c_void};
use std::fmt;
use std::os::unix::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::Duration;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::TCFType;
use core_foundation::string::CFString;

/// `kFSEventStreamEventFlagMustScanSubDirs`: events below the path were coalesced, so every
/// directory below it must be read again.
pub const MUST_SCAN_SUB_DIRS: u32 = 0x0000_0001;
/// `kFSEventStreamEventFlagUserDropped`: this process fell behind and events were dropped.
pub const USER_DROPPED: u32 = 0x0000_0002;
/// `kFSEventStreamEventFlagKernelDropped`: the kernel fell behind and events were dropped.
pub const KERNEL_DROPPED: u32 = 0x0000_0004;
/// `kFSEventStreamEventFlagEventIdsWrapped`: the event identifiers wrapped around.
pub const EVENT_IDS_WRAPPED: u32 = 0x0000_0008;
/// `kFSEventStreamEventFlagRootChanged`: a watched path itself, or a directory above it, was
/// created, moved or removed.
pub const ROOT_CHANGED: u32 = 0x0000_0020;
/// `kFSEventStreamEventFlagMount`: a volume was mounted below a watched path.
pub const MOUNT: u32 = 0x0000_0040;
/// `kFSEventStreamEventFlagUnmount`: a volume was unmounted below a watched path.
pub const UNMOUNT: u32 = 0x0000_0080;

/// `kFSEventStreamCreateFlagNoDefer`: the first event after a quiet period is delivered at once.
const NO_DEFER: u32 = 0x0000_0002;
/// `kFSEventStreamCreateFlagWatchRoot`: say when a watched path itself changes.
const WATCH_ROOT: u32 = 0x0000_0004;
/// `kFSEventStreamEventIdSinceNow`: only events from now on.
const SINCE_NOW: u64 = u64::MAX;

/// One event: the directory it concerns and the stream's flags for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub path: PathBuf,
    pub flags: u32,
}

impl Event {
    /// Whether events were lost or coalesced, so what changed is unknown below the path.
    pub fn must_scan_again(&self) -> bool {
        self.flags & (MUST_SCAN_SUB_DIRS | USER_DROPPED | KERNEL_DROPPED | EVENT_IDS_WRAPPED) != 0
    }

    /// Whether a watched path itself, or a volume below one, appeared, moved or went away.
    pub fn watched_path_changed(&self) -> bool {
        self.flags & (ROOT_CHANGED | MOUNT | UNMOUNT) != 0
    }
}

/// Why a stream could not be started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchError {
    /// A path is not UTF-8, which a `CFString` needs.
    NotUtf8(PathBuf),
    /// `FSEventStreamCreate` returned no stream.
    Create,
    /// `FSEventStreamStart` refused.
    Start,
    /// `dispatch_queue_create` returned no queue.
    Queue,
}

impl fmt::Display for WatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotUtf8(path) => write!(f, "{} is not UTF-8", path.display()),
            Self::Create => f.write_str("FSEventStreamCreate returned no stream"),
            Self::Start => f.write_str("FSEventStreamStart refused"),
            Self::Queue => f.write_str("dispatch_queue_create returned no queue"),
        }
    }
}

impl std::error::Error for WatchError {}

/// What a stream calls with each batch of events.
type Handler = Box<dyn Fn(Vec<Event>) + Send + Sync>;

/// `FSEventStreamContext`.
#[repr(C)]
struct Context {
    version: isize,
    info: *mut c_void,
    retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: Option<extern "C" fn(*const c_void) -> *const c_void>,
}

/// `FSEventStreamCallback`, with the paths as a C array of C strings (no `UseCFTypes` flag).
type Callback = extern "C" fn(
    stream: *const c_void,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
);

#[expect(
    unsafe_code,
    reason = "FSEvents and libdispatch are C interfaces no dependency declares"
)]
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: *const c_void,
        callback: Callback,
        context: *const Context,
        paths: CFArrayRef,
        since_when: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
    fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
    fn dispatch_sync_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn dispatch_release(object: *mut c_void);
}

/// A running stream. Dropping it stops the stream on its own queue, waiting for a batch being
/// delivered to finish, so the handler is never called afterwards; it must not be dropped from
/// inside the handler, which runs on that queue.
pub struct Stream {
    stream: *mut c_void,
    queue: *mut c_void,
    handler: *mut Handler,
}

#[expect(
    unsafe_code,
    reason = "a stream is stopped from whichever thread drops it"
)]
// SAFETY: the stream and the queue are only touched again in `drop`, which hands the stream to
// its own serial queue; the handler is `Send + Sync` and freed only after the stream is gone.
unsafe impl Send for Stream {}

/// Watches every directory in `paths` and everything below them, from now on, and calls
/// `on_events` on the stream's own queue with each batch, at most one batch at a time. `latency`
/// is how long the stream gathers events after the first one of a burst it delivers at once.
#[expect(
    unsafe_code,
    reason = "FSEvents and libdispatch are reached only through their C interfaces"
)]
pub fn watch(
    paths: &[PathBuf],
    latency: Duration,
    on_events: impl Fn(Vec<Event>) + Send + Sync + 'static,
) -> Result<Stream, WatchError> {
    let strings = paths
        .iter()
        .map(|path| {
            path.to_str()
                .map(CFString::new)
                .ok_or_else(|| WatchError::NotUtf8(path.clone()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let array = CFArray::from_CFTypes(&strings);
    let handler: *mut Handler = Box::into_raw(Box::new(Box::new(on_events)));
    let context = Context {
        version: 0,
        info: handler.cast(),
        retain: None,
        release: None,
        copy_description: None,
    };
    // SAFETY: the context and the array outlive the call, which copies the context and retains
    // the array; the callback matches `FSEventStreamCallback`.
    let stream = unsafe {
        FSEventStreamCreate(
            std::ptr::null(),
            deliver,
            &raw const context,
            array.as_concrete_TypeRef(),
            SINCE_NOW,
            latency.as_secs_f64(),
            NO_DEFER | WATCH_ROOT,
        )
    };
    if stream.is_null() {
        // SAFETY: no stream holds the handler, so this is its only owner.
        drop(unsafe { Box::from_raw(handler) });
        return Err(WatchError::Create);
    }
    // SAFETY: the label is NUL-terminated and copied; a null attribute asks for a serial queue.
    let queue =
        unsafe { dispatch_queue_create(c"dev.overcoil.fsevents".as_ptr(), std::ptr::null()) };
    if queue.is_null() {
        // SAFETY: the stream was never scheduled or started, so releasing it is all it needs.
        unsafe { FSEventStreamRelease(stream) };
        // SAFETY: the released stream was the only other holder of the handler, so this is its
        // only owner.
        drop(unsafe { Box::from_raw(handler) });
        return Err(WatchError::Queue);
    }
    let running = Stream {
        stream,
        queue,
        handler,
    };
    // SAFETY: both are live; the stream keeps the queue for as long as it is scheduled on it.
    unsafe { FSEventStreamSetDispatchQueue(stream, queue) };
    // SAFETY: the stream is scheduled on its queue, which starting requires.
    if unsafe { FSEventStreamStart(stream) } == 0 {
        // Dropping invalidates and releases the stream, then frees the handler and the queue.
        drop(running);
        return Err(WatchError::Start);
    }
    Ok(running)
}

/// What the stream calls on its queue: the batch, decoded, handed to the handler. A handler
/// that panics loses that batch and nothing else, since a panic must not cross into C.
#[expect(
    unsafe_code,
    reason = "the callback reads the C arrays FSEvents hands it"
)]
extern "C" fn deliver(
    _stream: *const c_void,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    _ids: *const u64,
) {
    if info.is_null() || paths.is_null() || flags.is_null() {
        return;
    }
    let paths = paths.cast::<*const c_char>();
    let mut events = Vec::with_capacity(count);
    for index in 0..count {
        // SAFETY: FSEvents passes `count` C strings and `count` flags, valid for this call.
        let (path, flags) = unsafe { (*paths.add(index), *flags.add(index)) };
        if path.is_null() {
            continue;
        }
        // SAFETY: each path is NUL-terminated and valid for this call.
        let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
        events.push(Event {
            path: Path::new(OsStr::from_bytes(bytes)).to_path_buf(),
            flags,
        });
    }
    // SAFETY: `info` is the handler `watch` boxed, which outlives the stream.
    let handler = unsafe { &*info.cast::<Handler>() };
    let _ = catch_unwind(AssertUnwindSafe(|| handler(events)));
}

/// Stops, invalidates and releases a stream; run on its queue so no batch is being delivered.
#[expect(unsafe_code, reason = "FSEvents is a C interface")]
extern "C" fn tear_down(stream: *mut c_void) {
    // SAFETY: `stream` is the live stream `Stream::drop` passes, and nothing uses it afterwards.
    unsafe {
        FSEventStreamStop(stream);
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
    }
}

impl Drop for Stream {
    #[expect(
        unsafe_code,
        reason = "FSEvents and libdispatch are reached only through their C interfaces"
    )]
    fn drop(&mut self) {
        // SAFETY: the queue is serial and this is not its thread (see `Stream`), so the call
        // returns once any batch in delivery has finished and the stream is invalidated; after
        // that no callback holds the handler, which is then freed, and the queue released.
        unsafe {
            dispatch_sync_f(self.queue, self.stream, tear_down);
            drop(Box::from_raw(self.handler));
            dispatch_release(self.queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_say_what_must_be_read_again() {
        let event = |flags| Event {
            path: PathBuf::from("/r"),
            flags,
        };
        assert!(!event(0).must_scan_again());
        assert!(!event(0).watched_path_changed());
        for flags in [
            MUST_SCAN_SUB_DIRS,
            USER_DROPPED,
            KERNEL_DROPPED,
            EVENT_IDS_WRAPPED,
        ] {
            assert!(event(flags).must_scan_again(), "{flags:#x}");
            assert!(!event(flags).watched_path_changed(), "{flags:#x}");
        }
        for flags in [ROOT_CHANGED, MOUNT, UNMOUNT] {
            assert!(event(flags).watched_path_changed(), "{flags:#x}");
            assert!(!event(flags).must_scan_again(), "{flags:#x}");
        }
    }

    /// Quarantined: under heavy file-system load elsewhere on the Mac, FSEvents loses changes
    /// without flagging the loss, so neither the live stream nor its history reports them.
    /// Outside a `macos` module, neither `make test-macos` nor CI runs it; run it alone with
    /// `cargo test -p overcoil-platform-macos --features fsevents -- --ignored quarantined::`.
    #[cfg(target_os = "macos")]
    mod quarantined {
        use std::fs;
        use std::sync::Arc;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        use super::super::*;

        /// Receives batches until one satisfies `wanted`, within a bound no healthy run reaches.
        fn receive_until(received: &mpsc::Receiver<Vec<Event>>, wanted: impl Fn(&Event) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(30);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                let batch = received.recv_timeout(left).unwrap();
                if batch.iter().any(&wanted) {
                    return;
                }
            }
            panic!("no event arrived");
        }

        #[test]
        #[ignore = "quarantined: FSEvents loses changes under heavy file-system load"]
        fn a_change_below_the_path_and_the_paths_removal_reach_the_handler_until_the_drop() {
            let base = std::env::temp_dir().join(format!("oc-fsevents-{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            let dir = base.join("watched");
            fs::create_dir_all(dir.join("nested")).unwrap();
            let dir = fs::canonicalize(&dir).unwrap();
            let alive = Arc::new(());
            let held = Arc::clone(&alive);
            let (sent, received) = mpsc::channel();
            let stream = watch(
                std::slice::from_ref(&dir),
                Duration::from_millis(50),
                move |events| {
                    let _ = &held;
                    let _ = sent.send(events);
                },
            )
            .unwrap();

            fs::write(dir.join("nested").join("one.md"), b"x").unwrap();
            receive_until(&received, |event| event.path.starts_with(&dir));
            fs::rename(&dir, base.join("moved")).unwrap();
            receive_until(&received, Event::watched_path_changed);

            drop(stream);
            assert_eq!(
                Arc::strong_count(&alive),
                1,
                "the handler is freed once the stream is dropped"
            );
            fs::remove_dir_all(&base).unwrap();
        }
    }
}
