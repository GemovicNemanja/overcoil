//! The runtime helper's background registration, as decision 0004 records it from its spike:
//! the app registers the helper nested at
//! `Contents/Library/LoginItems` as an `SMAppService` login item, reads its status, unregisters
//! it for an uninstall, and starts a helper that exited cleanly with `launchctl kickstart`.
//!
//! Beside it, the app's own login item (decision 0015): `SMAppService.mainApp`, which opens the
//! app at login without a window to host the menu bar extra, registered and unregistered only
//! when the person turns "Show Overcoil in the menu bar" on or off, and unregistered by the
//! uninstall ([`AppItem`]).
//!
//! Only the process whose main bundle contains the helper can name it, so nothing here reaches
//! the framework until [`LoginItem::for_app`] or [`AppItem::for_app`] has confirmed the process
//! is the app's bundle. A test binary, or the app run from outside its bundle, gets
//! [`BackgroundError::NotBundled`] and changes nothing. Registering shows the system's notice
//! that a background item was added and adds the item to the person's login items, so no test
//! calls [`LoginItem::register`] or [`AppItem::register`].
//!
//! A status read of the helper's service, not only a registration, makes the background task
//! manager (`backgroundtaskmanagementd`) point the app's item at the bundle of the process that
//! made it,
//! and launchd then starts the helper from that bundle. A copy of the app opened from a build
//! folder takes the item over that way, and once that folder is gone launchd finds no program to
//! start. So the app's side calls this module only from the installed copy, and
//! [`LoginItem::claim`] is the read the update makes from the installed bundle to take the item
//! back. Were a status read ever to stop moving the item on some macOS release, the fallback is
//! [`LoginItem::register`] from the installed copy: it succeeds on a registered item and records
//! the registering bundle, at the cost of the system's notice that a background item was added;
//! only the status read has been seen moving an existing item.

use std::fmt;
use std::process::{Command, Stdio};

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSBundle, NSError, NSString};

#[expect(
    unsafe_code,
    reason = "linking ServiceManagement, whose SMAppService is reached by class name, takes an extern block"
)]
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// The one program that starts a job launchd holds but is not running (decision 0004).
pub const LAUNCHCTL: &str = "/bin/launchctl";

/// `SMAppServiceStatus`, in the SDK header's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceStatus {
    /// `SMAppServiceStatusNotRegistered`: registered once and unregistered since.
    NotRegistered,
    /// `SMAppServiceStatusEnabled`: launchd holds the job and starts it at login.
    Enabled,
    /// `SMAppServiceStatusRequiresApproval`: the person switched the item off in System
    /// Settings.
    RequiresApproval,
    /// `SMAppServiceStatusNotFound`: never registered, or the helper is not in the bundle.
    NotFound,
    /// A value the header does not name.
    Other(isize),
}

impl ServiceStatus {
    pub fn from_raw(raw: isize) -> Self {
        match raw {
            0 => Self::NotRegistered,
            1 => Self::Enabled,
            2 => Self::RequiresApproval,
            3 => Self::NotFound,
            other => Self::Other(other),
        }
    }
}

/// Why a step on the background item did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackgroundError {
    /// The process has no main bundle identifier, so it cannot name a nested helper.
    NotBundled,
    /// The process is another bundle than the app.
    OtherBundle(String),
    /// The ServiceManagement framework's class is not loaded in this process.
    NoFramework,
    /// The framework returned no service for the helper's identifier or for the app.
    NoService,
    /// The framework refused the step, with the `NSError`'s domain and code.
    Refused { domain: String, code: isize },
    /// `launchctl` could not be started.
    Spawn(String),
    /// `launchctl` ended with a failure, with its exit code when it exited.
    Launchctl(Option<i32>),
}

impl fmt::Display for BackgroundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBundled => f.write_str("the process has no main bundle identifier"),
            Self::OtherBundle(identifier) => {
                write!(f, "the process is the bundle {identifier}, not the app")
            }
            Self::NoFramework => f.write_str("the SMAppService class is not loaded"),
            Self::NoService => f.write_str("SMAppService returned no service for the item"),
            Self::Refused { domain, code } => {
                write!(f, "SMAppService refused the step: {domain} {code}")
            }
            Self::Spawn(reason) => write!(f, "{LAUNCHCTL} could not be started: {reason}"),
            Self::Launchctl(Some(code)) => write!(f, "{LAUNCHCTL} kickstart exited with {code}"),
            Self::Launchctl(None) => write!(f, "{LAUNCHCTL} kickstart ended by a signal"),
        }
    }
}

impl std::error::Error for BackgroundError {}

/// The service target `launchctl kickstart` names: the helper's job in the user's GUI domain,
/// which `SMAppService` labels with the helper's bundle identifier.
pub fn kickstart_target(uid: u32, helper_identifier: &str) -> String {
    format!("gui/{uid}/{helper_identifier}")
}

/// The helper as a login item of the app this process is. It holds no framework object, so it
/// can be shared across threads; each call reaches the framework afresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginItem {
    helper_identifier: String,
}

impl LoginItem {
    /// The login item `helper_identifier`, only when this process's main bundle is
    /// `app_identifier`. Nothing reaches ServiceManagement before this check.
    pub fn for_app(app_identifier: &str, helper_identifier: &str) -> Result<Self, BackgroundError> {
        match NSBundle::mainBundle().bundleIdentifier() {
            None => Err(BackgroundError::NotBundled),
            Some(identifier) if identifier.to_string() != app_identifier => {
                Err(BackgroundError::OtherBundle(identifier.to_string()))
            }
            Some(_) => Ok(Self {
                helper_identifier: helper_identifier.to_owned(),
            }),
        }
    }

    /// The item's status. Reading it shows nothing, but it points the item at this process's
    /// bundle (the module's notes).
    pub fn status(&self) -> Result<ServiceStatus, BackgroundError> {
        status_of(&*self.service()?)
    }

    /// Points the item at this process's bundle by reading its status, and answers the status:
    /// the update's claim from the installed copy after a swap. It registers, starts and stops
    /// nothing, and shows nothing.
    pub fn claim(&self) -> Result<ServiceStatus, BackgroundError> {
        self.status()
    }

    /// Registers the item, which makes launchd start the helper now and at every login. A
    /// repeated registration succeeds. macOS shows its notice that a background item was added.
    pub fn register(&self) -> Result<(), BackgroundError> {
        register_service(&*self.service()?)
    }

    /// Unregisters the item, which stops the helper and removes its job. launchd keeps the
    /// `enabled` override the registration wrote (decision 0004).
    pub fn unregister(&self) -> Result<(), BackgroundError> {
        unregister_service(&*self.service()?)
    }

    /// Starts the helper when launchd holds its job but it is not running, as after a clean
    /// exit; a running helper is left as it is.
    pub fn start(&self, uid: u32) -> Result<(), BackgroundError> {
        let status = Command::new(LAUNCHCTL)
            .arg("kickstart")
            .arg(kickstart_target(uid, &self.helper_identifier))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|error| BackgroundError::Spawn(error.to_string()))?;
        if status.success() {
            Ok(())
        } else {
            Err(BackgroundError::Launchctl(status.code()))
        }
    }

    #[expect(
        unsafe_code,
        reason = "SMAppService is reached through the Objective-C runtime by class name"
    )]
    fn service(&self) -> Result<Retained<AnyObject>, BackgroundError> {
        let class = AnyClass::get(c"SMAppService").ok_or(BackgroundError::NoFramework)?;
        let identifier = NSString::from_str(&self.helper_identifier);
        // SAFETY: loginItemServiceWithIdentifier: is a class method of SMAppService that takes
        // one NSString and returns an SMAppService, or nil.
        let service: Option<Retained<AnyObject>> =
            unsafe { msg_send![class, loginItemServiceWithIdentifier: &*identifier] };
        service.ok_or(BackgroundError::NoService)
    }
}

/// The app's own login item, `SMAppService.mainApp` (decision 0015): while it is registered,
/// macOS opens the app at login. It holds no framework object, so it can be shared across
/// threads; each call reaches the framework afresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppItem {
    _checked: (),
}

impl AppItem {
    /// The app's own login item, only when this process's main bundle is `app_identifier`.
    /// Nothing reaches ServiceManagement before this check.
    pub fn for_app(app_identifier: &str) -> Result<Self, BackgroundError> {
        match NSBundle::mainBundle().bundleIdentifier() {
            None => Err(BackgroundError::NotBundled),
            Some(identifier) if identifier.to_string() != app_identifier => {
                Err(BackgroundError::OtherBundle(identifier.to_string()))
            }
            Some(_) => Ok(Self { _checked: () }),
        }
    }

    /// The item's status. Reading it shows nothing; the app's side reads it only from the
    /// installed copy, as it does the helper's.
    pub fn status(&self) -> Result<ServiceStatus, BackgroundError> {
        status_of(&*Self::service()?)
    }

    /// Registers the app as a login item, so macOS opens it at every login. A repeated
    /// registration succeeds.
    pub fn register(&self) -> Result<(), BackgroundError> {
        register_service(&*Self::service()?)
    }

    /// Unregisters the app's login item. The running app is left as it is.
    pub fn unregister(&self) -> Result<(), BackgroundError> {
        unregister_service(&*Self::service()?)
    }

    #[expect(
        unsafe_code,
        reason = "SMAppService is reached through the Objective-C runtime by class name"
    )]
    fn service() -> Result<Retained<AnyObject>, BackgroundError> {
        let class = AnyClass::get(c"SMAppService").ok_or(BackgroundError::NoFramework)?;
        // SAFETY: mainAppService is a class property of SMAppService that takes nothing and
        // returns the SMAppService of the main bundle, or nil.
        let service: Option<Retained<AnyObject>> = unsafe { msg_send![class, mainAppService] };
        service.ok_or(BackgroundError::NoService)
    }
}

/// A service's status.
#[expect(
    unsafe_code,
    reason = "SMAppService is reached through the Objective-C runtime by class name"
)]
fn status_of(service: &AnyObject) -> Result<ServiceStatus, BackgroundError> {
    // SAFETY: `status` is a property of SMAppService that takes nothing and returns NSInteger;
    // `service` is a live SMAppService.
    let raw: isize = unsafe { msg_send![service, status] };
    Ok(ServiceStatus::from_raw(raw))
}

/// Registers a service.
#[expect(
    unsafe_code,
    reason = "SMAppService is reached through the Objective-C runtime by class name"
)]
fn register_service(service: &AnyObject) -> Result<(), BackgroundError> {
    // SAFETY: registerAndReturnError: takes an NSError out pointer and returns BOOL, which the
    // macro checks and turns into the error when it is NO; `service` is a live SMAppService.
    let outcome: Result<(), Retained<NSError>> =
        unsafe { msg_send![service, registerAndReturnError: _] };
    outcome.map_err(|error| refused(&error))
}

/// Unregisters a service.
#[expect(
    unsafe_code,
    reason = "SMAppService is reached through the Objective-C runtime by class name"
)]
fn unregister_service(service: &AnyObject) -> Result<(), BackgroundError> {
    // SAFETY: unregisterAndReturnError: takes an NSError out pointer and returns BOOL, as
    // registerAndReturnError: does; `service` is a live SMAppService.
    let outcome: Result<(), Retained<NSError>> =
        unsafe { msg_send![service, unregisterAndReturnError: _] };
    outcome.map_err(|error| refused(&error))
}

/// The framework's refusal, by its error's domain and code.
fn refused(error: &NSError) -> BackgroundError {
    BackgroundError::Refused {
        domain: error.domain().to_string(),
        code: error.code(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_in_the_headers_order() {
        assert_eq!(ServiceStatus::from_raw(0), ServiceStatus::NotRegistered);
        assert_eq!(ServiceStatus::from_raw(1), ServiceStatus::Enabled);
        assert_eq!(ServiceStatus::from_raw(2), ServiceStatus::RequiresApproval);
        assert_eq!(ServiceStatus::from_raw(3), ServiceStatus::NotFound);
        assert_eq!(ServiceStatus::from_raw(4), ServiceStatus::Other(4));
        assert_eq!(ServiceStatus::from_raw(-1), ServiceStatus::Other(-1));
    }

    #[test]
    fn the_kickstart_target_is_the_helpers_job_in_the_gui_domain() {
        assert_eq!(
            kickstart_target(501, "dev.overcoil.runtime"),
            "gui/501/dev.overcoil.runtime"
        );
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;

        /// A test binary has no main bundle, so the adapter refuses before any call reaches
        /// ServiceManagement or launchctl: nothing is read, registered or started.
        #[test]
        #[ignore = "macOS integration test; run with make test-macos"]
        fn outside_the_apps_bundle_nothing_reaches_service_management() {
            assert_eq!(
                LoginItem::for_app("dev.overcoil.app", "dev.overcoil.runtime"),
                Err(BackgroundError::NotBundled)
            );
        }

        /// The app's own login item is refused the same way, so no test reads, registers or
        /// unregisters it.
        #[test]
        #[ignore = "macOS integration test; run with make test-macos"]
        fn outside_the_apps_bundle_the_apps_own_item_is_refused() {
            assert_eq!(
                AppItem::for_app("dev.overcoil.app"),
                Err(BackgroundError::NotBundled)
            );
        }
    }
}
