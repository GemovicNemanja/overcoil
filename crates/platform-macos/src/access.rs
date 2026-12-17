//! Full Disk Access, as `spec/decisions/0008-probe-full-disk-access-before-dispatch.md` records
//! it: the probe that reads one byte of the system privacy database, which only Full Disk Access
//! lets a process read and which never raises a dialog, and the notification the privacy daemon
//! posts whenever a record in that database changes.
//!
//! The probe says only whether this process holds the grant. The privacy daemon judges the
//! process macOS holds responsible for it, which for the runtime helper is `Overcoil.app`; for a
//! process a terminal started it is the terminal, so the runtime probes only inside the helper's
//! bundle.

use std::ffi::CStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::FromRawFd;
use std::path::Path;

/// The system privacy database: mode `0644`, so a refusal to read it can only be the privacy
/// system's (decision 0008).
pub const PRIVACY_DATABASE: &str = "/Library/Application Support/com.apple.TCC/TCC.db";

/// The Darwin notification the privacy daemon posts when a record changes, including when the
/// person switches Full Disk Access on or off (decision 0008).
pub const ACCESS_CHANGED: &CStr = c"com.apple.tcc.access.changed";

/// What one probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    Granted,
    /// The read was refused, or failed any other way: the check fails closed.
    Missing,
}

/// Probes this process's Full Disk Access by reading one byte of [`PRIVACY_DATABASE`].
pub fn probe() -> Grant {
    probe_path(Path::new(PRIVACY_DATABASE))
}

/// Reads one byte of `path`: [`Grant::Granted`] when a byte arrives, and [`Grant::Missing`] for
/// a refusal, an error or an empty file alike.
pub fn probe_path(path: &Path) -> Grant {
    let mut byte = [0u8; 1];
    match File::open(path).and_then(|mut file| file.read(&mut byte)) {
        Ok(1) => Grant::Granted,
        _ => Grant::Missing,
    }
}

/// Why a notification could not be watched.
#[derive(Debug)]
pub enum WatchError {
    /// `notify_register_file_descriptor` refused, with its status.
    Register(u32),
    /// The thread that waits for the notification could not start.
    Thread(io::Error),
}

impl std::fmt::Display for WatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Register(status) => write!(f, "notify registration failed with status {status}"),
            Self::Thread(error) => write!(f, "the notification thread did not start: {error}"),
        }
    }
}

impl std::error::Error for WatchError {}

/// `NOTIFY_STATUS_OK` in `notify.h`.
const NOTIFY_STATUS_OK: u32 = 0;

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

/// Calls `on_change` on a thread of its own each time `name` is posted, for the rest of the
/// process's life. Posts that arrive while `on_change` runs are delivered after it returns.
#[expect(
    unsafe_code,
    reason = "notify(3) is the only interface to Darwin notifications"
)]
pub fn watch(name: &CStr, on_change: impl Fn() + Send + 'static) -> Result<(), WatchError> {
    let mut descriptor: libc::c_int = -1;
    let mut token: libc::c_int = 0;
    // SAFETY: `name` is NUL-terminated and outlives the call; the descriptor and token are
    // locals the call writes, and flags 0 asks for a new descriptor.
    let status = unsafe {
        notify_register_file_descriptor(name.as_ptr(), &raw mut descriptor, 0, &raw mut token)
    };
    if status != NOTIFY_STATUS_OK || descriptor < 0 {
        return Err(WatchError::Register(status));
    }
    // SAFETY: the registration succeeded, so `descriptor` is open and owned by this process
    // alone; the file takes it over and closes it when dropped.
    let mut file = unsafe { File::from_raw_fd(descriptor) };
    let spawned = std::thread::Builder::new()
        .name("access-changed".to_owned())
        .spawn(move || {
            // Each post writes the registration's token, four bytes, to the descriptor.
            let mut posted = [0u8; 4];
            while file.read_exact(&mut posted).is_ok() {
                on_change();
            }
        });
    match spawned {
        Ok(_) => Ok(()),
        Err(error) => {
            // SAFETY: `token` names the registration made above, which nothing else holds.
            unsafe { notify_cancel(token) };
            Err(WatchError::Thread(error))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn a_byte_read_is_the_grant_and_every_failure_is_its_absence() {
        let dir =
            std::env::temp_dir().join(format!("overcoil-platform-access-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let readable = dir.join("readable");
        fs::write(&readable, b"x").unwrap();
        let sealed = dir.join("sealed");
        fs::write(&sealed, b"x").unwrap();
        fs::set_permissions(&sealed, fs::Permissions::from_mode(0o000)).unwrap();
        let empty = dir.join("empty");
        fs::write(&empty, b"").unwrap();

        assert_eq!(probe_path(&readable), Grant::Granted);
        assert_eq!(probe_path(&sealed), Grant::Missing);
        assert_eq!(probe_path(&empty), Grant::Missing);
        assert_eq!(probe_path(&dir.join("missing")), Grant::Missing);
        assert_eq!(
            probe_path(&dir),
            Grant::Missing,
            "a directory reads no byte"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use std::ffi::CString;
        use std::sync::mpsc;
        use std::time::Duration;

        use super::super::*;

        #[expect(
            unsafe_code,
            reason = "notify(3) is a C interface the libc crate doesn't declare"
        )]
        unsafe extern "C" {
            fn notify_post(name: *const libc::c_char) -> u32;
        }

        #[test]
        #[ignore = "macOS integration test: posts a Darwin notification of its own; run with make test-macos"]
        fn a_posted_name_reaches_the_watcher_each_time() {
            let name = CString::new(format!(
                "dev.overcoil.test.access-changed.{}",
                std::process::id()
            ))
            .unwrap();
            let (sent, received) = mpsc::channel();
            watch(&name, move || {
                let _ = sent.send(());
            })
            .unwrap();
            for _ in 0..2 {
                // SAFETY: `name` is NUL-terminated and outlives the call.
                #[expect(unsafe_code, reason = "notify_post is a C call")]
                let status = unsafe { notify_post(name.as_ptr()) };
                assert_eq!(status, NOTIFY_STATUS_OK);
                received.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        }
    }
}
