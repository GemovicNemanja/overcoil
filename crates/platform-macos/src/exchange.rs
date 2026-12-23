//! Exchanging two files in one step, and giving one the access and attributes of another: what
//! replacing an agent host's configuration takes beyond the standard library
//! (`spec/storage/host-cleanup.md`, replacing a file).

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, fchown};
use std::path::Path;

/// Exchanges the names of the files at `a` and `b`, so neither name is ever without a file. A
/// link at either is exchanged itself, not followed. A volume that can't is an error, with
/// nothing changed.
#[expect(
    unsafe_code,
    reason = "renamex_np is a C library call with no safe wrapper"
)]
pub fn swap(a: &Path, b: &Path) -> io::Result<()> {
    let name = |path: &Path| {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    };
    let (a, b) = (name(a)?, name(b)?);
    // SAFETY: both paths are NUL-terminated strings that outlive the call, which only reads them.
    checked(unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) })
}

/// Gives the file at `to` the group, access control list and extended attributes of the one at
/// `from`. Its owner, permission bits and content stay.
#[expect(
    unsafe_code,
    reason = "fcopyfile is a C library call with no safe wrapper"
)]
pub fn copy_access(from: &Path, to: &Path) -> io::Result<()> {
    let from = File::open(from)?;
    let to = File::options().write(true).open(to)?;
    fchown(&to, None, Some(from.metadata()?.gid()))?;
    // SAFETY: both descriptors are open for the call, and a null state asks for none.
    checked(unsafe {
        libc::fcopyfile(
            from.as_raw_fd(),
            to.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
        )
    })
}

fn checked(status: libc::c_int) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    struct Temporary(PathBuf);

    impl Temporary {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("overcoil-exchange-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn two_files_are_exchanged_whole_and_a_missing_one_changes_nothing() {
        let at = Temporary::new("swap");
        let (a, b) = (at.0.join("a"), at.0.join("b"));
        fs::write(&a, "first").unwrap();
        fs::write(&b, "second").unwrap();
        swap(&a, &b).unwrap();
        assert_eq!(fs::read(&a).unwrap(), b"second");
        assert_eq!(fs::read(&b).unwrap(), b"first");
        assert!(swap(&a, &at.0.join("missing")).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"second");
        assert!(swap(Path::new("a\0"), &b).is_err());
    }

    #[test]
    fn a_file_takes_anothers_access_list_and_attributes_but_not_its_content() {
        let at = Temporary::new("access");
        let (from, to) = (at.0.join("from"), at.0.join("to"));
        fs::write(&from, "from").unwrap();
        fs::write(&to, "to").unwrap();
        for (tool, arguments) in [
            ("/bin/chmod", &["+a", "everyone deny execute"][..]),
            ("/usr/bin/xattr", &["-w", "dev.overcoil.test", "kept"]),
        ] {
            let status = Command::new(tool)
                .args(arguments)
                .arg(&from)
                .status()
                .unwrap();
            assert!(status.success(), "{tool}");
        }
        copy_access(&from, &to).unwrap();
        let read = |tool: &str, arguments: &[&str]| {
            let output = Command::new(tool)
                .args(arguments)
                .arg(&to)
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        assert!(read("/bin/ls", &["-le"]).contains("everyone deny execute"));
        assert_eq!(
            read("/usr/bin/xattr", &["-p", "dev.overcoil.test"]),
            "kept\n"
        );
        assert_eq!(fs::read(&to).unwrap(), b"to");
        assert!(copy_access(&at.0.join("missing"), &to).is_err());
    }
}
