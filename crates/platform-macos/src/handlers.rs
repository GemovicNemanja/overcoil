//! What Launch Services says opens what, for Fix with (`spec/policy/fix-handoff.md`): the default
//! application for a content type, read with `NSWorkspace`'s `URLForApplicationToOpenContentType:`
//! for a `UTType`, and named by its bundle identifier; where an application with a bundle
//! identifier is installed; and whether macOS lists an application for a link scheme.
//!
//! Every call only reads: none sets a default handler, registers a type or opens anything, and
//! none is cached, so a default the person changes is read at the next call.

use std::path::PathBuf;

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSBundle, NSString, NSURL};

#[expect(
    unsafe_code,
    reason = "linking AppKit, whose NSWorkspace is reached by class name, takes an extern block"
)]
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[expect(
    unsafe_code,
    reason = "linking UniformTypeIdentifiers, whose UTType is reached by class name, takes an extern block"
)]
#[link(name = "UniformTypeIdentifiers", kind = "framework")]
unsafe extern "C" {}

/// The bundle identifier of the application Launch Services opens `content_type` with, such as
/// `com.apple.Terminal` for `com.apple.terminal.shell-script`, or none when it names none, the
/// type is unknown or the application has no identifier.
pub fn default_handler(content_type: &str) -> Option<String> {
    let kind = content_type_named(content_type)?;
    let url = application_for_content_type(&kind)?;
    NSBundle::bundleWithURL(&url)?
        .bundleIdentifier()
        .map(|identifier| identifier.to_string())
}

/// Where the application with `bundle_identifier` is installed, as Launch Services finds it, or
/// none when no such application is installed.
#[expect(
    unsafe_code,
    reason = "NSWorkspace is reached through the Objective-C runtime by class name"
)]
pub fn application(bundle_identifier: &str) -> Option<PathBuf> {
    let workspace = workspace()?;
    let identifier = NSString::from_str(bundle_identifier);
    // SAFETY: URLForApplicationWithBundleIdentifier: is an instance method of NSWorkspace that
    // takes one NSString and returns an NSURL, or nil; `workspace` is the shared workspace.
    let url: Option<Retained<NSURL>> =
        unsafe { msg_send![&*workspace, URLForApplicationWithBundleIdentifier: &*identifier] };
    url?.path().map(|path| PathBuf::from(path.to_string()))
}

/// Whether macOS lists an application that opens links of `scheme`, such as `claude`.
#[expect(
    unsafe_code,
    reason = "NSWorkspace is reached through the Objective-C runtime by class name"
)]
pub fn handles_scheme(scheme: &str) -> bool {
    let Some(workspace) = workspace() else {
        return false;
    };
    let Some(link) = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}:"))) else {
        return false;
    };
    // SAFETY: URLForApplicationToOpenURL: is an instance method of NSWorkspace that takes one
    // NSURL and returns an NSURL, or nil; `workspace` is the shared workspace and `link` a live
    // NSURL.
    let url: Option<Retained<NSURL>> =
        unsafe { msg_send![&*workspace, URLForApplicationToOpenURL: &*link] };
    url.is_some()
}

#[expect(
    unsafe_code,
    reason = "NSWorkspace is reached through the Objective-C runtime by class name"
)]
fn workspace() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSWorkspace")?;
    // SAFETY: sharedWorkspace is a class property of NSWorkspace that takes nothing and returns
    // the process's shared workspace.
    unsafe { msg_send![class, sharedWorkspace] }
}

#[expect(
    unsafe_code,
    reason = "UTType is reached through the Objective-C runtime by class name"
)]
fn content_type_named(identifier: &str) -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"UTType")?;
    let identifier = NSString::from_str(identifier);
    // SAFETY: typeWithIdentifier: is a class method of UTType that takes one NSString and
    // returns a UTType, or nil for an identifier the system doesn't know.
    unsafe { msg_send![class, typeWithIdentifier: &*identifier] }
}

#[expect(
    unsafe_code,
    reason = "NSWorkspace is reached through the Objective-C runtime by class name"
)]
fn application_for_content_type(kind: &AnyObject) -> Option<Retained<NSURL>> {
    let workspace = workspace()?;
    // SAFETY: URLForApplicationToOpenContentType: is an instance method of NSWorkspace, on
    // macOS 12 and later, that takes one UTType and returns an NSURL, or nil; `kind` is a live
    // UTType and `workspace` the shared workspace.
    unsafe { msg_send![&*workspace, URLForApplicationToOpenContentType: kind] }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;

        /// Reads Launch Services on this Mac, opening nothing: Terminal is installed where
        /// macOS keeps it, some application opens `https` links and `.command` files, and an
        /// identifier or scheme nothing claims gives none.
        #[test]
        #[ignore = "reads this Mac's Launch Services database; run with make test-macos"]
        fn launch_services_answers_for_what_this_mac_has() {
            let terminal = application("com.apple.Terminal").unwrap();
            assert!(terminal.ends_with("Terminal.app"), "{}", terminal.display());
            assert!(application("dev.overcoil.nothing-has-this-identifier").is_none());
            assert!(handles_scheme("https"));
            assert!(!handles_scheme("overcoil-nothing-handles-this"));
            assert!(default_handler("com.apple.terminal.shell-script").is_some());
            assert!(default_handler("dev.overcoil.no-such-type").is_none());
        }
    }
}
