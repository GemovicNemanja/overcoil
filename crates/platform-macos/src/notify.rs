//! The runtime helper's notifications, as decision 0009 records them from its spike: the helper is the `UNUserNotificationCenter` client, reads the
//! settings before every post and posts only while authorized, never asks for authorization on
//! its own, and hands a click to the app by opening the app's item URL through LaunchServices.
//! It also takes back what it posted about something that no longer waits (`ARCHITECTURE.md` §9.5), and
//! lists what it has delivered so a restarted helper can.
//!
//! The framework ends a process that has no main bundle with an Objective-C exception, so
//! nothing here touches it until [`Notifications::for_bundle`] has confirmed the process is the
//! bundle it expects. Delegate callbacks and some completion handlers arrive on the main queue,
//! which [`run_application`] serves; the caller runs everything else on other threads.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use core_foundation::runloop::{CFRunLoop, kCFRunLoopDefaultMode};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSError, NSObjectProtocol, NSString, NSURL};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

// The frameworks reached by class name rather than by symbol: `NSApplication` for the run loop
// that delivers clicks, and LaunchServices for opening the app's URL.
#[expect(
    unsafe_code,
    reason = "LSOpenCFURLRef is a C function of LaunchServices with no binding in the dependencies"
)]
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSOpenCFURLRef(url: *const c_void, launched: *mut *const c_void) -> i32;
}

#[expect(
    unsafe_code,
    reason = "linking AppKit, whose NSApplication is reached by class name, takes an extern block"
)]
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

/// `NSApplicationActivationPolicyProhibited`: no Dock icon, no menu bar, never frontmost.
const ACTIVATION_POLICY_PROHIBITED: isize = 2;

/// Where the person's notification settings for this process stand, as the framework reports
/// them; anything but `Authorized` means nothing is posted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authorization {
    NotDetermined,
    Denied,
    Authorized,
    Provisional,
    /// A status the SDK this was built against does not name for macOS.
    Other(isize),
}

impl Authorization {
    fn from_status(status: UNAuthorizationStatus) -> Self {
        match status {
            UNAuthorizationStatus::NotDetermined => Self::NotDetermined,
            UNAuthorizationStatus::Denied => Self::Denied,
            UNAuthorizationStatus::Authorized => Self::Authorized,
            UNAuthorizationStatus::Provisional => Self::Provisional,
            other => Self::Other(other.0),
        }
    }

    /// The only state in which the helper posts (decision 0009).
    pub fn allows_posting(self) -> bool {
        self == Self::Authorized
    }
}

impl fmt::Display for Authorization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotDetermined => f.write_str("not determined"),
            Self::Denied => f.write_str("denied"),
            Self::Authorized => f.write_str("authorized"),
            Self::Provisional => f.write_str("provisional"),
            Self::Other(status) => write!(f, "status {status}"),
        }
    }
}

/// The error the framework answered a request for authorization with: its domain and code, and
/// never its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestError {
    pub domain: String,
    pub code: isize,
}

impl RequestError {
    fn of(error: &NSError) -> Self {
        Self {
            domain: error.domain().to_string(),
            code: error.code(),
        }
    }
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.domain, self.code)
    }
}

/// Why notifications are unavailable to this process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifyError {
    /// The process has no main bundle identifier, so the framework must not be touched.
    NotBundled,
    /// The process is a bundle, but not the one that posts.
    OtherBundle(String),
    /// The framework did not answer in time.
    TimedOut,
    /// The item does not make a URL, so nothing was opened.
    NotAUrl,
    /// LaunchServices refused to open the URL, with its status.
    OpenRefused(i32),
}

impl fmt::Display for NotifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBundled => f.write_str("the process is not an app bundle"),
            Self::OtherBundle(identifier) => {
                write!(f, "the process is the bundle {identifier}, not the helper")
            }
            Self::TimedOut => f.write_str("the notification framework did not answer in time"),
            Self::NotAUrl => f.write_str("the item does not make a URL"),
            Self::OpenRefused(status) => {
                write!(
                    f,
                    "LaunchServices refused to open the URL (status {status})"
                )
            }
        }
    }
}

impl std::error::Error for NotifyError {}

/// The process's main bundle identifier, or none for a bare executable. Reading it never
/// touches the notification framework.
pub use crate::process::main_bundle_identifier;

/// The helper's notification client. It holds no framework object, so it can be shared across
/// threads; each call reaches the current notification center.
#[derive(Debug, Clone)]
pub struct Notifications {
    url_prefix: String,
    posts: Arc<Mutex<Posts>>,
}

/// The posts under way: a post reads the settings before it adds its request, and a withdrawal
/// that comes in between must keep the request from being added after it.
#[derive(Debug, Default)]
struct Posts {
    next: u64,
    /// Each item with a post under way, and that post's number: only the latest post of an item
    /// adds its request, and only while no withdrawal came after it.
    under_way: HashMap<String, u64>,
}

impl Posts {
    /// Records a post of `item` under way and answers its number.
    fn begin(&mut self, item: &str) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.under_way.insert(item.to_owned(), self.next);
        self.next
    }

    /// Ends the post numbered `post`: true when it is still the latest post of `item` and no
    /// withdrawal came after it, so its request is added.
    fn finish(&mut self, item: &str, post: u64) -> bool {
        if self.under_way.get(item) == Some(&post) {
            self.under_way.remove(item);
            return true;
        }
        false
    }

    /// A withdrawal of `item`: no post of it under way adds its request any more.
    fn withdraw(&mut self, item: &str) {
        self.under_way.remove(item);
    }
}

/// The item a click opens: what the notification targets when it names one, and otherwise its
/// own identifier.
fn clicked_item(identifier: String, target: Option<String>) -> String {
    target
        .filter(|target| !target.is_empty())
        .unwrap_or(identifier)
}

struct DelegateIvars {
    url_prefix: String,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class implements no Drop.
    #[unsafe(super = NSObject)]
    #[name = "OvercoilNotificationDelegate"]
    #[ivars = DelegateIvars]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: each method's signature is the protocol's.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion_handler
                .call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &block2::DynBlock<dyn Fn()>,
        ) {
            // SAFETY: the framework's constant is a valid NSString for the process's life.
            #[expect(unsafe_code, reason = "a framework constant is an extern static")]
            let default_action = unsafe { UNNotificationDefaultActionIdentifier };
            if response.actionIdentifier().isEqualToString(default_action) {
                let request = response.notification().request();
                let item = clicked_item(
                    request.identifier().to_string(),
                    request
                        .content()
                        .targetContentIdentifier()
                        .map(|target| target.to_string()),
                );
                // A click has nobody to tell that the app did not open.
                let _ = open_url(&format!("{}{item}", self.ivars().url_prefix));
            }
            completion_handler.call(());
        }
    }
);

impl Delegate {
    #[expect(
        unsafe_code,
        reason = "a defined class is initialized through its superclass's init"
    )]
    fn new(url_prefix: String) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { url_prefix });
        // SAFETY: NSObject's init has no preconditions and the ivars are set.
        unsafe { msg_send![super(this), init] }
    }
}

/// Opens a URL through LaunchServices, which starts the app that claims its scheme when it is
/// not running. A string that is not a URL opens nothing.
#[expect(
    unsafe_code,
    reason = "LSOpenCFURLRef is a C function of LaunchServices with no binding in the dependencies"
)]
fn open_url(url: &str) -> Result<(), NotifyError> {
    let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
        return Err(NotifyError::NotAUrl);
    };
    // SAFETY: NSURL is toll-free bridged to CFURL, the pointer is live for the call because
    // `url` is held until it returns, and a null out-pointer asks for no launched URL.
    let status = unsafe {
        LSOpenCFURLRef(
            Retained::as_ptr(&url).cast::<c_void>(),
            std::ptr::null_mut(),
        )
    };
    match status {
        0 => Ok(()),
        status => Err(NotifyError::OpenRefused(status)),
    }
}

impl Notifications {
    /// The client for the process when it is the bundle `bundle_identifier` names; a click on
    /// a notification opens `url_prefix` followed by the notification's item. Any other process
    /// gets an error and never reaches the framework.
    pub fn for_bundle(bundle_identifier: &str, url_prefix: &str) -> Result<Self, NotifyError> {
        match main_bundle_identifier() {
            None => Err(NotifyError::NotBundled),
            Some(identifier) if identifier != bundle_identifier => {
                Err(NotifyError::OtherBundle(identifier))
            }
            Some(_) => Ok(Self {
                url_prefix: url_prefix.to_owned(),
                posts: Arc::default(),
            }),
        }
    }

    /// Makes this process the notification center's delegate, so a click reaches it. Called
    /// once, before the process serves the main queue with [`run_application`].
    pub fn install_delegate(&self) {
        let delegate = Delegate::new(self.url_prefix.clone());
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The center holds its delegate weakly; the delegate lives as long as the process.
        std::mem::forget(delegate);
    }

    /// Opens the app at `item` as a click on its notification does: `url_prefix` followed by
    /// the item, through LaunchServices, which starts the app when it is not running and brings
    /// it forward. Returns once LaunchServices has answered; what the app shows is the app's.
    pub fn open_item(&self, item: &str) -> Result<(), NotifyError> {
        open_url(&format!("{}{item}", self.url_prefix))
    }

    /// Posts one notification under `item`, which is its identity, so a repeat for the same item
    /// replaces the one delivered; a click on it opens `opens`, through `url_prefix`, which the
    /// notification carries as the content it targets. The settings are read first and nothing
    /// is posted unless the person authorized notifications, nor once [`Self::withdraw`] took
    /// the item back meanwhile. `read` gets the authorization that read found, on the framework's
    /// queue, before anything is posted. Returns at once; the framework answers later.
    #[expect(
        unsafe_code,
        reason = "the framework hands the settings to the completion block as a raw pointer"
    )]
    pub fn post(
        &self,
        item: &str,
        opens: &str,
        title: &str,
        body: &str,
        read: impl Fn(Authorization) + 'static,
    ) {
        let (item, opens, title, body) = (
            item.to_owned(),
            opens.to_owned(),
            title.to_owned(),
            body.to_owned(),
        );
        let post = self
            .posts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .begin(&item);
        let posts = Arc::clone(&self.posts);
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let block = block2::RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: the framework passes a live settings object for the callback's duration.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            let authorization = Authorization::from_status(status);
            read(authorization);
            // The request is added with the posts held, so a withdrawal either keeps it from
            // being added or removes it after it was.
            let mut held = posts.lock().unwrap_or_else(PoisonError::into_inner);
            if !held.finish(&item, post) {
                return;
            }
            if !authorization.allows_posting() {
                return;
            }
            let content = UNMutableNotificationContent::new();
            content.setTitle(&NSString::from_str(&title));
            content.setBody(&NSString::from_str(&body));
            content.setTargetContentIdentifier(Some(&NSString::from_str(&opens)));
            let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
                &NSString::from_str(&item),
                &content,
                None,
            );
            UNUserNotificationCenter::currentNotificationCenter()
                .addNotificationRequest_withCompletionHandler(&request, None);
            drop(held);
        });
        center.getNotificationSettingsWithCompletionHandler(&block);
    }

    /// Takes back the notifications posted under `items`: removes each one delivered from
    /// Notification Center and each request not delivered yet, and keeps a post still reading
    /// the settings from adding its request. Returns at once; an item with nothing delivered is
    /// no error.
    pub fn withdraw(&self, items: &[String]) {
        if items.is_empty() {
            return;
        }
        let mut held = self.posts.lock().unwrap_or_else(PoisonError::into_inner);
        for item in items {
            held.withdraw(item);
        }
        let identifiers: Vec<Retained<NSString>> =
            items.iter().map(|item| NSString::from_str(item)).collect();
        let identifiers = NSArray::from_retained_slice(&identifiers);
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.removePendingNotificationRequestsWithIdentifiers(&identifiers);
        center.removeDeliveredNotificationsWithIdentifiers(&identifiers);
        drop(held);
    }

    /// The identifiers of the notifications this client delivered that are still in
    /// Notification Center. Waits on the calling thread, serving the main queue when that is the
    /// main thread, for at most `timeout`.
    #[expect(
        unsafe_code,
        reason = "the framework hands the notifications to the completion block as a raw pointer"
    )]
    pub fn delivered(&self, timeout: Duration) -> Result<Vec<String>, NotifyError> {
        let (tx, rx) = mpsc::channel();
        let block = block2::RcBlock::new(move |delivered: NonNull<NSArray<UNNotification>>| {
            // SAFETY: the framework passes a live array for the callback's duration.
            let delivered = unsafe { delivered.as_ref() };
            let items = delivered
                .to_vec()
                .iter()
                .map(|notification| notification.request().identifier().to_string())
                .collect::<Vec<_>>();
            let _ = tx.send(items);
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .getDeliveredNotificationsWithCompletionHandler(&block);
        wait(&rx, timeout)
    }

    /// Reads the authorization, without a dialog. Waits on the calling thread, serving the main
    /// queue when that is the main thread, for at most `timeout`.
    #[expect(
        unsafe_code,
        reason = "the framework hands the settings to the completion block as a raw pointer"
    )]
    pub fn authorization(&self, timeout: Duration) -> Result<Authorization, NotifyError> {
        let (tx, rx) = mpsc::channel();
        let block = block2::RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
            // SAFETY: the framework passes a live settings object for the callback's duration.
            let status = unsafe { settings.as_ref() }.authorizationStatus();
            let _ = tx.send(Authorization::from_status(status));
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .getNotificationSettingsWithCompletionHandler(&block);
        wait(&rx, timeout)
    }

    /// Asks the person, once, for alert, sound and badge (decision 0009), and only while the
    /// authorization is not determined; in any other state it asks nothing and reports it.
    /// Returns the authorization read before asking, waiting at most `timeout` for that read,
    /// and never waits for the person: `answered` runs once, on the framework's queue, when the
    /// system reports the answer, and only when this returned `NotDetermined`. It gets the error
    /// the system answered with, if any: the system can refuse a request without a prompt, and
    /// the authorization then stays not determined. The system shows its prompt, so this is the
    /// person's own step and never a test's.
    #[expect(
        unsafe_code,
        reason = "the framework hands the error to the completion block as a raw pointer"
    )]
    pub fn request_authorization(
        &self,
        timeout: Duration,
        answered: impl FnOnce(Option<RequestError>) + Send + 'static,
    ) -> Result<Authorization, NotifyError> {
        let current = self.authorization(timeout)?;
        if current != Authorization::NotDetermined {
            return Ok(current);
        }
        let answered = Mutex::new(Some(answered));
        let block = block2::RcBlock::new(move |_granted: Bool, error: *mut NSError| {
            // SAFETY: the framework passes null or an error that lives for the callback.
            let error = unsafe { error.as_ref() }.map(RequestError::of);
            let once = answered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(answered) = once {
                answered(error);
            }
        });
        UNUserNotificationCenter::currentNotificationCenter()
            .requestAuthorizationWithOptions_completionHandler(
                UNAuthorizationOptions::Alert
                    | UNAuthorizationOptions::Sound
                    | UNAuthorizationOptions::Badge,
                &block,
            );
        Ok(current)
    }
}

/// Waits for one answer, running the current thread's run loop meanwhile so an answer the
/// framework dispatches to the main queue arrives when this is the main thread.
#[expect(
    unsafe_code,
    reason = "the run loop's default mode is an extern static"
)]
fn wait<T>(rx: &mpsc::Receiver<T>, timeout: Duration) -> Result<T, NotifyError> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(answer) = rx.try_recv() {
            return Ok(answer);
        }
        if Instant::now() >= deadline {
            return Err(NotifyError::TimedOut);
        }
        // SAFETY: the default mode constant is a valid CFString for the process's life.
        let mode = unsafe { kCFRunLoopDefaultMode };
        CFRunLoop::run_in_mode(mode, Duration::from_millis(50), true);
    }
}

/// Serves the main queue for the rest of the process's life as an application with no Dock
/// icon, no menu bar and no window, so the notification center's delegate receives clicks.
/// The process holds off sudden termination first, so a logout sends it a quit event, which
/// calls `on_quit.stop` on the main thread; any quit that doesn't end the session calls
/// `on_quit.refused` and is cancelled (`crate::termination`). Called on the main thread; it never
/// returns, and the process ends by exiting.
#[expect(
    unsafe_code,
    reason = "NSApplication is reached through the Objective-C runtime by class name"
)]
pub fn run_application(on_quit: crate::termination::QuitHandlers) -> ! {
    if let Err(error) = crate::termination::hold_off_sudden_termination() {
        // Without the mark a logout kills the process, and the next start stops what its runs
        // left, as after any kill.
        eprintln!("overcoil-runtime: sudden termination is not held off: {error}");
    }
    if let Some(class) = AnyClass::get(c"NSApplication") {
        let delegate = crate::termination::TerminationDelegate::new(on_quit);
        // SAFETY: sharedApplication creates or returns the application object and takes no
        // arguments; setActivationPolicy: takes an NSInteger, setDelegate: an object that
        // answers the delegate methods it implements, and run takes none.
        unsafe {
            let app: *mut AnyObject = msg_send![class, sharedApplication];
            if !app.is_null() {
                let _: Bool = msg_send![app, setActivationPolicy: ACTIVATION_POLICY_PROHIBITED];
                let _: () = msg_send![app, setDelegate: &*delegate];
                // NSWorkspace says when the session is powering off, in case loginwindow's quit
                // event gives no reason.
                delegate.observe_power_off();
                // The application and the notification center hold the delegate weakly; this one
                // lives as long as the process.
                std::mem::forget(delegate);
                let _: () = msg_send![app, run];
            }
        }
    }
    // Without an application object the main thread still serves the main queue.
    loop {
        CFRunLoop::run_current();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A click opens what the notification targets, and a notification that targets nothing
    /// opens its own item.
    #[test]
    fn a_click_opens_the_target_or_else_the_item() {
        assert_eq!(
            clicked_item(
                "finished.4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
                Some("run_01j8x4a0b2c4d6e8f0g2h4j6k8".to_owned()),
            ),
            "run_01j8x4a0b2c4d6e8f0g2h4j6k8"
        );
        for target in [None, Some(String::new())] {
            assert_eq!(clicked_item("lockdown".to_owned(), target), "lockdown");
        }
    }

    /// A withdrawal that comes while a post reads the settings keeps that post from adding its
    /// request, and only the latest post of an item adds one.
    #[test]
    fn a_post_under_way_adds_nothing_once_withdrawn_or_superseded() {
        let mut posts = Posts::default();
        let first = posts.begin("run_a");
        posts.withdraw("run_a");
        assert!(!posts.finish("run_a", first), "withdrawn while under way");

        let earlier = posts.begin("run_b");
        let later = posts.begin("run_b");
        assert!(!posts.finish("run_b", earlier), "superseded");
        assert!(posts.finish("run_b", later));
        assert!(
            !posts.finish("run_b", later),
            "a post adds its request once"
        );

        // A withdrawal of another item leaves a post alone.
        let kept = posts.begin("run_c");
        posts.withdraw("run_d");
        assert!(posts.finish("run_c", kept));
        assert!(posts.under_way.is_empty());
    }

    #[test]
    fn a_requests_error_is_its_domain_and_code() {
        let error = NSError::new(1, &NSString::from_str("UNErrorDomain"));
        let read = RequestError::of(&error);
        assert_eq!(
            read,
            RequestError {
                domain: "UNErrorDomain".to_owned(),
                code: 1
            }
        );
        assert_eq!(read.to_string(), "UNErrorDomain 1");
    }

    #[test]
    fn only_the_authorized_state_posts() {
        assert!(Authorization::Authorized.allows_posting());
        for other in [
            Authorization::NotDetermined,
            Authorization::Denied,
            Authorization::Provisional,
            Authorization::Other(4),
        ] {
            assert!(!other.allows_posting(), "{other}");
        }
        assert_eq!(
            Authorization::from_status(UNAuthorizationStatus::Denied),
            Authorization::Denied
        );
        assert_eq!(
            Authorization::from_status(UNAuthorizationStatus(9)),
            Authorization::Other(9)
        );
    }
}
