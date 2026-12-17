//! How the runtime helper learns that it must stop when the person logs out (`ARCHITECTURE.md` §5.6).
//!
//! At logout loginwindow ends every background-only app of the session. It asks the kernel
//! whether each is tracked for sudden termination and clean (`proc_get_dirty`): one that is gets
//! `SIGKILL` at once, with no chance to stop anything; any other is sent a quit Apple event, and
//! loginwindow waits for those to quit before it goes on. launchd tracks the helper, as
//! `EnableTransactions` in launchd.plist(5) describes, and a helper that never marks itself dirty
//! is clean, so loginwindow killed it while a run's process group, in a session of its own, ran
//! on past the logout.
//!
//! [`hold_off_sudden_termination`] marks the process dirty for the rest of its life, so
//! loginwindow sends it the quit event instead, and [`TerminationDelegate`] turns that event into
//! the caller's stop: AppKit asks the application's delegate whether it may terminate, and the
//! delegate starts the stop and answers that it will terminate later, which it does by exiting
//! once the stop is done.

use std::io;

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::NSObjectProtocol;

#[expect(
    unsafe_code,
    reason = "proc_set_dirty is a C function of libproc, declared in the SDK's libproc.h with no binding in the dependencies"
)]
unsafe extern "C" {
    fn proc_set_dirty(pid: libc::pid_t, dirty: bool) -> libc::c_int;
}

/// `NSTerminateLater`: the application terminates once its delegate has done what it must, which
/// here is the process exiting once the runtime has stopped.
pub const TERMINATE_LATER: usize = 2;

/// Marks the process as one that must not be ended suddenly, for the rest of its life: the
/// documented counter of `NSProcessInfo.disableSuddenTermination`, and the kernel's dirty mark
/// that loginwindow and launchd read, set directly, since the counter reaches the kernel only
/// when the XPC runtime tracks transactions for the process. A process nobody tracks has no mark
/// to set, which is the error: `EINVAL` for a helper launchd did not start.
#[expect(
    unsafe_code,
    reason = "NSProcessInfo is reached by class name, and proc_set_dirty is a C function"
)]
pub fn hold_off_sudden_termination() -> io::Result<()> {
    if let Some(class) = AnyClass::get(c"NSProcessInfo") {
        // SAFETY: processInfo takes no arguments and returns the process's shared object;
        // disableSuddenTermination takes none and returns nothing.
        unsafe {
            let info: *mut AnyObject = msg_send![class, processInfo];
            if !info.is_null() {
                let _: () = msg_send![info, disableSuddenTermination];
            }
        }
    }
    // SAFETY: the call takes a process ID and a flag and reads or writes none of our memory.
    let status = unsafe { proc_set_dirty(libc::getpid(), true) };
    match status {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

/// What the delegate calls when the application is asked to terminate.
pub struct DelegateIvars {
    on_terminate: Box<dyn Fn() + Send + Sync>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class implements no Drop.
    #[unsafe(super = NSObject)]
    #[name = "OvercoilTerminationDelegate"]
    #[ivars = DelegateIvars]
    pub struct TerminationDelegate;

    // SAFETY: NSObjectProtocol has no requirements.
    unsafe impl NSObjectProtocol for TerminationDelegate {}

    impl TerminationDelegate {
        /// `-[NSApplicationDelegate applicationShouldTerminate:]`: a quit event, such as
        /// loginwindow's at logout, starts the stop, and the application terminates later.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _sender: *mut AnyObject) -> usize {
            (self.ivars().on_terminate)();
            TERMINATE_LATER
        }
    }
);

impl TerminationDelegate {
    #[expect(
        unsafe_code,
        reason = "a defined class is initialized through its superclass's init"
    )]
    pub fn new(on_terminate: Box<dyn Fn() + Send + Sync>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { on_terminate });
        // SAFETY: NSObject's init has no preconditions and the ivars are set.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Asked whether it may terminate, the delegate starts the caller's stop and answers that the
    /// application terminates later, so AppKit neither exits at once nor cancels the logout.
    #[test]
    #[expect(
        unsafe_code,
        reason = "the delegate's method is called as AppKit calls it"
    )]
    fn asked_to_terminate_the_delegate_starts_the_stop_and_terminates_later() {
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&asked);
        let delegate = TerminationDelegate::new(Box::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let sender: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: the method takes one object, which it never reads, and returns an NSUInteger.
        let reply: usize = unsafe { msg_send![&*delegate, applicationShouldTerminate: sender] };
        assert_eq!(reply, TERMINATE_LATER);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    /// Marks the test process itself for sudden termination tracking, as launchd marks the
    /// helper; the mark ends with the process and shows nothing.
    #[cfg(target_os = "macos")]
    #[expect(
        unsafe_code,
        reason = "libproc's dirty tracking is a set of C functions"
    )]
    mod macos {
        use super::super::hold_off_sudden_termination;

        unsafe extern "C" {
            fn proc_track_dirty(pid: libc::pid_t, flags: u32) -> libc::c_int;
            fn proc_get_dirty(pid: libc::pid_t, flags: *mut u32) -> libc::c_int;
        }

        /// `PROC_DIRTY_TRACK` and `PROC_DIRTY_TRACKED`, from the SDK's `sys/proc_info.h`.
        const TRACK: u32 = 0x1;
        /// `PROC_DIRTY_IS_DIRTY`.
        const IS_DIRTY: u32 = 0x4;

        fn flags() -> u32 {
            let mut flags = 0;
            // SAFETY: the call writes one u32 through a pointer to a live local.
            let status = unsafe { proc_get_dirty(libc::getpid(), &mut flags) };
            assert_eq!(status, 0);
            flags
        }

        /// Tracked as launchd tracks the helper, this process is clean, which loginwindow reads
        /// as killable, until it holds off sudden termination: then it is dirty, which loginwindow
        /// reads as a process to send a quit event and wait for.
        #[test]
        #[ignore = "tracks the test process for sudden termination: run with make test-macos"]
        fn a_tracked_process_that_holds_off_sudden_termination_is_dirty() {
            // Untracked, as a test binary starts, the process has no mark to set, and says so.
            let untracked = hold_off_sudden_termination().unwrap_err();
            assert_eq!(untracked.raw_os_error(), Some(libc::EINVAL));
            // SAFETY: the call takes a process ID and flags and touches none of our memory.
            assert_eq!(unsafe { proc_track_dirty(libc::getpid(), TRACK) }, 0);
            assert_eq!(flags() & (TRACK | IS_DIRTY), TRACK, "tracked and clean");
            hold_off_sudden_termination().unwrap();
            assert_eq!(
                flags() & (TRACK | IS_DIRTY),
                TRACK | IS_DIRTY,
                "tracked and dirty"
            );
        }
    }
}
