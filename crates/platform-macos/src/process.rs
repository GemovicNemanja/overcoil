//! The calling process's user and login home, from the C library, for the trusted backend's
//! client-side checks (`spec/protocol/transport.md`), and its main bundle from Foundation.

use std::ffi::CStr;
use std::io;
use std::path::PathBuf;

/// The user ID the process runs as.
#[expect(
    unsafe_code,
    reason = "getuid is a C library call, and the standard library exposes no user ID"
)]
pub fn current_uid() -> u32 {
    // SAFETY: getuid takes no arguments, cannot fail and reads no memory the caller owns.
    unsafe { libc::getuid() }
}

/// The process's main bundle identifier, or none for a bare executable such as a test binary.
pub fn main_bundle_identifier() -> Option<String> {
    objc2_foundation::NSBundle::mainBundle()
        .bundleIdentifier()
        .map(|identifier| identifier.to_string())
}

/// The folder of the process's main bundle, such as `.../Overcoil.app`; for a bare executable,
/// the folder it is in.
pub fn main_bundle_path() -> PathBuf {
    PathBuf::from(
        objc2_foundation::NSBundle::mainBundle()
            .bundlePath()
            .to_string(),
    )
}

/// Where the process's main bundle was opened from (`main_bundle_origin`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleOrigin {
    /// The bundle's folder as the person put it: the folder it was opened from, also while App
    /// Translocation runs it from a copy elsewhere.
    pub path: PathBuf,
    /// Whether macOS's App Translocation runs it from a random read-only folder rather than from
    /// `path`, as it does for an app carrying the download quarantine attribute that the person
    /// opened where they downloaded it.
    pub translocated: bool,
}

/// The process's main bundle and where it was opened from. App Translocation runs a quarantined
/// app opened from where it was downloaded from a random read-only folder; Security's
/// `SecTranslocateIsTranslocatedURL` says so and `SecTranslocateCreateOriginalPathForURL` names
/// the folder the person opened it from. Neither has a header in the SDK, so both are looked up
/// with `dlsym`; where either is missing, or answers an error, the bundle's folder is taken as
/// it is and counted as not translocated.
pub fn main_bundle_origin() -> BundleOrigin {
    let path = main_bundle_path();
    match translocation::original(&path) {
        Some(original) => BundleOrigin {
            path: original,
            translocated: true,
        },
        None => BundleOrigin {
            path,
            translocated: false,
        },
    }
}

mod translocation {
    use core_foundation::base::TCFType;
    use core_foundation::url::{CFURL, CFURLRef};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    type IsTranslocated = unsafe extern "C" fn(CFURLRef, *mut bool, *mut *const c_void) -> u8;
    type CreateOriginal = unsafe extern "C" fn(CFURLRef, *mut *const c_void) -> CFURLRef;

    /// A symbol of the running process's images, by name, as an address, or none.
    #[expect(
        unsafe_code,
        reason = "dlsym is the C library's symbol lookup, and the translocation calls have no header to link against"
    )]
    fn symbol(name: &std::ffi::CStr) -> Option<usize> {
        // SAFETY: RTLD_DEFAULT searches every image loaded in the process, and the name is a
        // valid NUL-terminated string that outlives the call; dlsym only reads it.
        let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!found.is_null()).then_some(found as usize)
    }

    /// The two calls, looked up once.
    #[expect(
        unsafe_code,
        reason = "a symbol found by dlsym becomes callable only through a transmute to its function type"
    )]
    fn calls() -> Option<(IsTranslocated, CreateOriginal)> {
        static FOUND: OnceLock<Option<(usize, usize)>> = OnceLock::new();
        let (is, create) = (*FOUND.get_or_init(|| {
            Some((
                symbol(c"SecTranslocateIsTranslocatedURL")?,
                symbol(c"SecTranslocateCreateOriginalPathForURL")?,
            ))
        }))?;
        // SAFETY: the addresses are Security's `SecTranslocateIsTranslocatedURL`, whose
        // signature is `Boolean (CFURLRef, bool *, CFErrorRef *)`, and
        // `SecTranslocateCreateOriginalPathForURL`, `CFURLRef (CFURLRef, CFErrorRef *)`, which
        // `IsTranslocated` and `CreateOriginal` spell; a function's address is never null and
        // stays valid for the process's life.
        Some(unsafe {
            (
                std::mem::transmute::<usize, IsTranslocated>(is),
                std::mem::transmute::<usize, CreateOriginal>(create),
            )
        })
    }

    /// The folder `path` was opened from when App Translocation runs it from elsewhere; none when
    /// it doesn't, or the calls are missing or answer an error.
    #[expect(
        unsafe_code,
        reason = "the translocation calls are reached through the function pointers dlsym found"
    )]
    pub(super) fn original(path: &Path) -> Option<PathBuf> {
        let (is_translocated, create_original) = calls()?;
        let url = CFURL::from_path(path, true)?;
        let mut translocated = false;
        // SAFETY: the URL is a valid CFURL this function holds for the call, the flag a valid
        // bool it writes, and a null error pointer asks for no error object.
        let answered = unsafe {
            is_translocated(
                url.as_concrete_TypeRef(),
                &raw mut translocated,
                std::ptr::null_mut(),
            )
        };
        if answered == 0 || !translocated {
            return None;
        }
        // SAFETY: as above; the call follows the create rule, so a non-null answer is a CFURL
        // this function owns, which `wrap_under_create_rule` releases when dropped.
        let original = unsafe { create_original(url.as_concrete_TypeRef(), std::ptr::null_mut()) };
        if original.is_null() {
            return None;
        }
        // SAFETY: a non-null CFURL the create rule gave this function.
        let original = unsafe { CFURL::wrap_under_create_rule(original) };
        original.to_path()
    }
}

/// Moves the file or folder at `path` to the login user's Trash, as the Finder's Move to Trash
/// does, through `NSFileManager`.
pub fn move_to_trash(path: &std::path::Path) -> io::Result<()> {
    let url = objc2_foundation::NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(
        &path.to_string_lossy(),
    ));
    objc2_foundation::NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| io::Error::other(error.localizedDescription().to_string()))
}

/// The login user's home directory from the user database, never from the environment.
pub fn login_home() -> io::Result<PathBuf> {
    user_record(|passwd| passwd.pw_dir)
}

/// The login user's shell from the user database, never from the environment, such as
/// `/bin/zsh`.
pub fn login_shell() -> io::Result<PathBuf> {
    user_record(|passwd| passwd.pw_shell)
}

/// One string member of the login user's record in the user database.
#[expect(
    unsafe_code,
    reason = "getpwuid_r is the C library's user database lookup, and the standard library has none"
)]
fn user_record(member: fn(&libc::passwd) -> *mut libc::c_char) -> io::Result<PathBuf> {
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
    let text = member(&passwd);
    if text.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the user database record lacks that member",
        ));
    }
    // SAFETY: getpwuid_r succeeded, so the member points at a NUL-terminated string inside the
    // buffer, which outlives this read; a null one was refused above.
    let value = unsafe { CStr::from_ptr(text).to_string_lossy().into_owned() };
    Ok(PathBuf::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_home_is_an_absolute_directory() {
        let home = login_home().unwrap();
        assert!(home.is_absolute());
        assert!(home.is_dir());
        assert!(login_shell().unwrap().is_absolute());
        let _ = current_uid();
    }

    #[test]
    fn a_test_binary_is_not_translocated() {
        assert_eq!(
            main_bundle_origin(),
            BundleOrigin {
                path: main_bundle_path(),
                translocated: false
            }
        );
        // Every folder a test can make is one the person opened from, never a translocated one.
        assert_eq!(translocation::original(&std::env::temp_dir()), None);
    }

    #[test]
    fn a_test_binary_is_its_own_folder_with_no_bundle_identifier() {
        let executable = std::env::current_exe().unwrap();
        assert_eq!(
            std::fs::canonicalize(main_bundle_path()).unwrap(),
            std::fs::canonicalize(executable.parent().unwrap()).unwrap()
        );
        assert_eq!(main_bundle_identifier(), None);
    }
}
