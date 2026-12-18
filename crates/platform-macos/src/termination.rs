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
//!
//! Only a quit that ends the session stops the runtime. The helper carries the name a person
//! reads, Overcoil, so `quit app "Overcoil"` reaches it whenever the app isn't running, and so
//! does any program that quits applications. The delegate reads why the quit event was sent, its
//! `kAEQuitReason` attribute, and stops only for a logout, a restart or a shut down, or once
//! NSWorkspace has said the session is powering off; it refuses every other quit, and the
//! runtime goes on serving.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_foundation::{NSObjectProtocol, NSString};

#[expect(
    unsafe_code,
    reason = "proc_set_dirty is a C function of libproc, declared in the SDK's libproc.h with no binding in the dependencies"
)]
unsafe extern "C" {
    fn proc_set_dirty(pid: libc::pid_t, dirty: bool) -> libc::c_int;
}

/// `NSTerminateCancel`: the application doesn't terminate and goes on running.
pub const TERMINATE_CANCEL: usize = 0;

/// `NSTerminateLater`: the application terminates once its delegate has done what it must, which
/// here is the process exiting once the runtime has stopped.
pub const TERMINATE_LATER: usize = 2;

/// A four-character code as the Apple Event Manager holds it.
const fn four_char_code(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

/// `kAEQuitReason`, `'why?'`: the attribute of a quit event that says why it was sent.
pub const QUIT_REASON: u32 = four_char_code(b"why?");

/// The quit reasons that end the session, from the SDK's `AppleEvents.h`: `kAELogOut`,
/// `kAEReallyLogOut`, `kAEShowRestartDialog`, `kAEShowShutdownDialog`, `kAERestart` and
/// `kAEShutDown`.
pub const SESSION_ENDS: [u32; 6] = [
    four_char_code(b"logo"),
    four_char_code(b"rlgo"),
    four_char_code(b"rrst"),
    four_char_code(b"rsdn"),
    four_char_code(b"rest"),
    four_char_code(b"shut"),
];

/// The name of `NSWorkspaceWillPowerOffNotification`, which NSWorkspace posts when the person
/// asks to log out, restart or shut down.
const WILL_POWER_OFF: &str = "NSWorkspaceWillPowerOffNotification";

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

/// How the application answers a request to quit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitAnswer {
    /// The session is ending: the runtime stops, and the process exits once it has.
    Stop,
    /// Any other quit: refused, and the runtime goes on serving.
    Refuse,
}

/// The answer to a quit event that gives `reason`, none when it gives no reason or one that
/// isn't a four-character code, after NSWorkspace has (`power_off_seen`) or hasn't said that the
/// session is powering off. A session-ending reason stops the runtime, and so does any quit once
/// the session is powering off, in case loginwindow's quit event gives no reason.
pub fn answer(reason: Option<u32>, power_off_seen: bool) -> QuitAnswer {
    match reason {
        Some(reason) if SESSION_ENDS.contains(&reason) => QuitAnswer::Stop,
        _ if power_off_seen => QuitAnswer::Stop,
        _ => QuitAnswer::Refuse,
    }
}

/// What the application does when it is asked to quit.
pub struct QuitHandlers {
    /// Called for a quit that ends the session: starts the runtime's stop.
    pub stop: Box<dyn Fn() + Send + Sync>,
    /// Called for any other quit, which is refused.
    pub refused: Box<dyn Fn() + Send + Sync>,
}

/// The reason the quit event being handled gives, read from the Apple Event Manager's current
/// event: none outside the handling of an event, and none when the event gives no reason.
#[expect(
    unsafe_code,
    reason = "NSAppleEventManager is reached through the Objective-C runtime by class name"
)]
fn current_quit_reason() -> Option<u32> {
    let class = AnyClass::get(c"NSAppleEventManager")?;
    // SAFETY: sharedAppleEventManager takes no arguments and returns the shared manager, which
    // lives as long as the process; currentAppleEvent takes none and returns the event being
    // handled, or nil, which the Retained keeps alive.
    let event: Option<Retained<AnyObject>> = unsafe {
        let manager: *mut AnyObject = msg_send![class, sharedAppleEventManager];
        if manager.is_null() {
            return None;
        }
        msg_send![manager, currentAppleEvent]
    };
    quit_reason_of(&*event?)
}

/// The reason `event`, an `NSAppleEventDescriptor`, gives: its `kAEQuitReason` attribute, or a
/// parameter of that keyword, as a four-character code.
#[expect(
    unsafe_code,
    reason = "NSAppleEventDescriptor is read through the Objective-C runtime"
)]
fn quit_reason_of(event: &AnyObject) -> Option<u32> {
    // SAFETY: attributeDescriptorForKeyword: and paramDescriptorForKeyword: take an AEKeyword
    // and return a descriptor or nil, which the Retained keeps alive.
    let descriptor: Option<Retained<AnyObject>> = unsafe {
        let attribute: Option<Retained<AnyObject>> =
            msg_send![event, attributeDescriptorForKeyword: QUIT_REASON];
        match attribute {
            Some(attribute) => Some(attribute),
            None => msg_send![event, paramDescriptorForKeyword: QUIT_REASON],
        }
    };
    let descriptor = descriptor?;
    // SAFETY: typeCodeValue takes no arguments and returns the descriptor's contents as an
    // OSType, coercing an enumeration, or 0 when they can't be.
    let code: u32 = unsafe { msg_send![&*descriptor, typeCodeValue] };
    (code != 0).then_some(code)
}

/// What the delegate holds: what it calls, and whether the session is powering off.
pub struct DelegateIvars {
    handlers: QuitHandlers,
    power_off_seen: AtomicBool,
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
        /// `-[NSApplicationDelegate applicationShouldTerminate:]`: a quit event that ends the
        /// session, such as loginwindow's at logout, starts the stop, and the application
        /// terminates later; any other is refused.
        #[unsafe(method(applicationShouldTerminate:))]
        fn should_terminate(&self, _sender: *mut AnyObject) -> usize {
            self.respond(current_quit_reason())
        }

        /// NSWorkspace's `NSWorkspaceWillPowerOffNotification`.
        #[unsafe(method(workspaceWillPowerOff:))]
        fn will_power_off(&self, _notification: *mut AnyObject) {
            self.ivars().power_off_seen.store(true, Ordering::SeqCst);
        }
    }
);

impl TerminationDelegate {
    #[expect(
        unsafe_code,
        reason = "a defined class is initialized through its superclass's init"
    )]
    pub fn new(handlers: QuitHandlers) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars {
            handlers,
            power_off_seen: AtomicBool::new(false),
        });
        // SAFETY: NSObject's init has no preconditions and the ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    /// Answers a quit event that gives `reason`, calling the handler the answer names, and gives
    /// AppKit's reply.
    fn respond(&self, reason: Option<u32>) -> usize {
        let ivars = self.ivars();
        match answer(reason, ivars.power_off_seen.load(Ordering::SeqCst)) {
            QuitAnswer::Stop => {
                (ivars.handlers.stop)();
                TERMINATE_LATER
            }
            QuitAnswer::Refuse => {
                (ivars.handlers.refused)();
                TERMINATE_CANCEL
            }
        }
    }

    /// Asks NSWorkspace to tell the delegate when the session is powering off. The center holds
    /// its observers without retaining them, so the delegate must outlive the process's run.
    #[expect(
        unsafe_code,
        reason = "NSWorkspace is reached through the Objective-C runtime by class name"
    )]
    pub fn observe_power_off(&self) {
        let Some(class) = AnyClass::get(c"NSWorkspace") else {
            return;
        };
        let name = NSString::from_str(WILL_POWER_OFF);
        let object: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: sharedWorkspace and notificationCenter take no arguments and return the
        // shared objects; addObserver:selector:name:object: takes an object answering the
        // selector, which this class implements with one object argument, a name and an object,
        // here nil for any sender.
        unsafe {
            let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
            if workspace.is_null() {
                return;
            }
            let center: *mut AnyObject = msg_send![workspace, notificationCenter];
            if center.is_null() {
                return;
            }
            let _: () = msg_send![
                center,
                addObserver: self,
                selector: sel!(workspaceWillPowerOff:),
                name: &*name,
                object: object
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    /// Handlers that count how often each is called.
    fn counting() -> (QuitHandlers, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let stops = Arc::new(AtomicUsize::new(0));
        let refusals = Arc::new(AtomicUsize::new(0));
        let (stopped, refused) = (Arc::clone(&stops), Arc::clone(&refusals));
        let handlers = QuitHandlers {
            stop: Box::new(move || {
                stopped.fetch_add(1, Ordering::SeqCst);
            }),
            refused: Box::new(move || {
                refused.fetch_add(1, Ordering::SeqCst);
            }),
        };
        (handlers, stops, refusals)
    }

    fn counts(stops: &AtomicUsize, refusals: &AtomicUsize) -> (usize, usize) {
        (
            stops.load(Ordering::SeqCst),
            refusals.load(Ordering::SeqCst),
        )
    }

    /// A logout, a restart and a shut down, each as the Apple Event Manager names it, end the
    /// session.
    #[test]
    fn a_session_ending_reason_stops() {
        for reason in [b"logo", b"rlgo", b"rrst", b"rsdn", b"rest", b"shut"] {
            assert_eq!(
                answer(Some(four_char_code(reason)), false),
                QuitAnswer::Stop,
                "{}",
                String::from_utf8_lossy(reason)
            );
        }
    }

    /// A quit that gives no reason, as `quit app "Overcoil"` sends it, or another reason, is
    /// refused while the session isn't powering off.
    #[test]
    fn a_plain_quit_or_no_reason_is_refused() {
        assert_eq!(answer(None, false), QuitAnswer::Refuse);
        assert_eq!(
            answer(Some(four_char_code(b"quia")), false),
            QuitAnswer::Refuse
        );
    }

    /// Once NSWorkspace has said the session is powering off, any quit stops, so a logout stops
    /// the runtime even if loginwindow's quit event gives no reason.
    #[test]
    fn once_the_session_powers_off_any_quit_stops() {
        assert_eq!(answer(None, true), QuitAnswer::Stop);
        assert_eq!(
            answer(Some(four_char_code(b"quia")), true),
            QuitAnswer::Stop
        );
    }

    /// For a session-ending reason the delegate calls the stop once and answers that the
    /// application terminates later, so AppKit neither exits at once nor cancels the logout; for
    /// a quit with no reason it calls the refusal once and cancels the quit.
    #[test]
    fn the_delegate_stops_for_a_logout_and_cancels_a_plain_quit() {
        let (handlers, stops, refusals) = counting();
        let delegate = TerminationDelegate::new(handlers);
        assert_eq!(
            delegate.respond(Some(four_char_code(b"rlgo"))),
            TERMINATE_LATER
        );
        assert_eq!(counts(&stops, &refusals), (1, 0));
        assert_eq!(delegate.respond(None), TERMINATE_CANCEL);
        assert_eq!(counts(&stops, &refusals), (1, 1));
    }

    /// Asked whether it may terminate as AppKit asks it, outside the handling of any Apple
    /// event, the delegate finds no reason and refuses; once told the session is powering off,
    /// as NSWorkspace tells it, it stops.
    #[test]
    #[expect(
        unsafe_code,
        reason = "the delegate's methods are called as AppKit and NSWorkspace call them"
    )]
    fn asked_to_terminate_with_no_quit_event_the_delegate_refuses_until_the_session_powers_off() {
        let (handlers, stops, refusals) = counting();
        let delegate = TerminationDelegate::new(handlers);
        let sender: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: the method takes one object, which it never reads, and returns an NSUInteger.
        let reply: usize = unsafe { msg_send![&*delegate, applicationShouldTerminate: sender] };
        assert_eq!(reply, TERMINATE_CANCEL);
        assert_eq!(counts(&stops, &refusals), (0, 1));
        // SAFETY: the method takes one object, which it never reads, and returns nothing.
        let _: () = unsafe { msg_send![&*delegate, workspaceWillPowerOff: sender] };
        // SAFETY: as above.
        let reply: usize = unsafe { msg_send![&*delegate, applicationShouldTerminate: sender] };
        assert_eq!(reply, TERMINATE_LATER);
        assert_eq!(counts(&stops, &refusals), (1, 1));
    }

    /// Marks the test process itself for sudden termination tracking, as launchd marks the
    /// helper, and dispatches Apple events to a handler of the test's own; both end with the
    /// process and show nothing.
    #[cfg(target_os = "macos")]
    #[expect(
        unsafe_code,
        reason = "libproc's dirty tracking is a set of C functions, and the Apple Event Manager is reached through the Objective-C runtime"
    )]
    mod macos {
        use super::super::{
            QUIT_REASON, current_quit_reason, four_char_code, hold_off_sudden_termination,
        };
        use std::ffi::c_void;
        use std::sync::Mutex;

        use objc2::encode::{Encode, Encoding, RefEncode};
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject, NSObject};
        use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};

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

        /// `AEDesc`, from the SDK's `AEDataModel.h`: a descriptor's type and its opaque data,
        /// packed to 2 bytes as the header packs it, so the data starts at offset 4.
        #[repr(C, packed(2))]
        struct AeDesc {
            descriptor_type: u32,
            data_handle: *mut c_void,
        }

        // SAFETY: the layout is AEDesc's, a DescType and an AEDataStorage, a pointer to a
        // pointer to the opaque storage type, as the encoding names them.
        unsafe impl Encode for AeDesc {
            const ENCODING: Encoding = Encoding::Struct(
                "AEDesc",
                &[
                    u32::ENCODING,
                    Encoding::Pointer(&Encoding::Pointer(&Encoding::Struct(
                        "OpaqueAEDataStorageType",
                        &[],
                    ))),
                ],
            );
        }

        // SAFETY: a pointer to the struct encodes as a pointer to its encoding.
        unsafe impl RefEncode for AeDesc {
            const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
        }

        /// An event class of the test's own, so the handler it installs replaces none of the
        /// process's.
        const TEST_CLASS: u32 = four_char_code(b"OvTs");
        /// `kAEQuitApplication`.
        const QUIT: u32 = four_char_code(b"quit");
        /// `typeNull`.
        const TYPE_NULL: u32 = four_char_code(b"null");

        /// What the handler read: none until it is called, then the reason it found.
        struct HandlerIvars {
            seen: Mutex<Option<Option<u32>>>,
        }

        define_class!(
            // SAFETY: NSObject has no subclassing requirements, and the class implements no Drop.
            #[unsafe(super = NSObject)]
            #[name = "OvercoilQuitReasonTestHandler"]
            #[ivars = HandlerIvars]
            struct Handler;

            impl Handler {
                /// An Apple event handler, as NSAppleEventManager calls it, which reads the
                /// reason of the event it is handling as the delegate does.
                #[unsafe(method(handleEvent:withReply:))]
                fn handle(&self, _event: *mut AnyObject, _reply: *mut AnyObject) {
                    let reason = current_quit_reason();
                    if let Ok(mut seen) = self.ivars().seen.lock() {
                        *seen = Some(reason);
                    }
                }
            }
        );

        impl Handler {
            fn new() -> Retained<Self> {
                let this = Self::alloc().set_ivars(HandlerIvars {
                    seen: Mutex::new(None),
                });
                // SAFETY: NSObject's init has no preconditions and the ivars are set.
                unsafe { msg_send![super(this), init] }
            }
        }

        /// The test's quit event, with `reason` as its `kAEQuitReason` attribute when there is
        /// one: a code, made an enumeration (`true`) or a type code (`false`).
        fn quit_event(reason: Option<(u32, bool)>) -> Retained<AnyObject> {
            let class = AnyClass::get(c"NSAppleEventDescriptor").unwrap();
            let target: *mut AnyObject = std::ptr::null_mut();
            // SAFETY: the factory takes an event class and ID, a target descriptor or nil, a
            // return ID (kAutoGenerateReturnID) and a transaction ID (kAnyTransactionID).
            let event: Option<Retained<AnyObject>> = unsafe {
                msg_send![
                    class,
                    appleEventWithEventClass: TEST_CLASS,
                    eventID: QUIT,
                    targetDescriptor: target,
                    returnID: -1_i16,
                    transactionID: 0_i32
                ]
            };
            let event = event.unwrap();
            if let Some((code, enumerated)) = reason {
                // SAFETY: each factory takes a four-character code and returns a descriptor;
                // setAttributeDescriptor:forKeyword: takes a descriptor and a keyword.
                unsafe {
                    let value: Option<Retained<AnyObject>> = if enumerated {
                        msg_send![class, descriptorWithEnumCode: code]
                    } else {
                        msg_send![class, descriptorWithTypeCode: code]
                    };
                    let value = value.unwrap();
                    let _: () = msg_send![
                        &*event,
                        setAttributeDescriptor: &*value,
                        forKeyword: QUIT_REASON
                    ];
                }
            }
            event
        }

        /// Dispatches `event` through the Apple Event Manager to a handler of the test's own, as
        /// AppKit's handler receives a quit event, and gives the reason the handler read while it
        /// was the current event.
        fn dispatched(event: &AnyObject) -> Option<u32> {
            let manager_class = AnyClass::get(c"NSAppleEventManager").unwrap();
            let handler = Handler::new();
            // SAFETY: the manager is the process's shared one. The handler answers the selector,
            // which takes two descriptors, and is removed before it is released. aeDesc gives
            // the event's own AEDesc, alive as long as the event; the reply is a null descriptor
            // the call fills and nothing reads, and the reference constant is unused.
            let status: i16 = unsafe {
                let manager: *mut AnyObject = msg_send![manager_class, sharedAppleEventManager];
                let _: () = msg_send![
                    manager,
                    setEventHandler: &*handler,
                    andSelector: sel!(handleEvent:withReply:),
                    forEventClass: TEST_CLASS,
                    andEventID: QUIT
                ];
                let raw: *const AeDesc = msg_send![event, aeDesc];
                let mut reply = AeDesc {
                    descriptor_type: TYPE_NULL,
                    data_handle: std::ptr::null_mut(),
                };
                let refcon: *mut c_void = std::ptr::null_mut();
                let status: i16 = msg_send![
                    manager,
                    dispatchRawAppleEvent: raw,
                    withRawReply: &raw mut reply,
                    handlerRefCon: refcon
                ];
                let _: () = msg_send![
                    manager,
                    removeEventHandlerForEventClass: TEST_CLASS,
                    andEventID: QUIT
                ];
                status
            };
            assert_eq!(status, 0, "the dispatch failed");
            let seen = handler.ivars().seen.lock().unwrap().take();
            seen.expect("the handler was not called")
        }

        /// The delegate's reading of the quit reason, against the Apple Event Manager itself: a
        /// quit event handled with a logout or shut down reason, as an enumeration or a type
        /// code, reads as that reason; one with no reason reads as none, and so does the time
        /// outside any event.
        #[test]
        #[ignore = "dispatches Apple events to the test process: run with make test-macos"]
        fn the_event_being_handled_gives_its_quit_reason() {
            let logout = four_char_code(b"rlgo");
            let shut_down = four_char_code(b"shut");
            assert_eq!(dispatched(&quit_event(Some((logout, true)))), Some(logout));
            assert_eq!(
                dispatched(&quit_event(Some((shut_down, false)))),
                Some(shut_down)
            );
            assert_eq!(dispatched(&quit_event(None)), None);
            assert_eq!(current_quit_reason(), None);
        }
    }
}
