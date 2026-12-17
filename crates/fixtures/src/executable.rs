//! Writes the executables a test starts, such as a fake tool or a fake Bash.
//!
//! Linux refuses to start a file that any process holds open for writing, with `ETXTBSY` ("Text
//! file busy"). A test that writes the file itself holds such a descriptor while it writes, and a
//! process another test thread forks in that moment holds a copy of it until that process starts
//! its own program, which can be after the writing test has closed its own and started the file.
//! Close-on-exec doesn't help, because the copy lives until the exec. So starting a file a test
//! has just written fails now and then when tests run in parallel, and a test that expects the
//! start to fail can pass for that reason.
//!
//! [`write`] gives the writing to a short-lived `/bin/sh`, which opens the file, writes it with
//! its built-in `printf` and has exited before [`write`] returns. The test's own process never
//! holds a descriptor to the file, so no fork in it can copy one, and the file is started with no
//! writer left anywhere. Its mode is set afterwards by path, which opens nothing.

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes `text` to `path`, replacing what was there, and gives the file `mode`.
///
/// The text reaches the shell as one argument, so it must hold no NUL and must fit in one
/// argument, which Linux bounds at 128 KiB (`MAX_ARG_STRLEN`). A NUL is refused as
/// [`io::ErrorKind::InvalidInput`] and a longer text with `E2BIG`; neither writes a shortened file.
pub fn write(path: &Path, text: &str, mode: u32) -> io::Result<()> {
    let output = Command::new("/bin/sh")
        .args(["-c", "printf '%s' \"$1\" > \"$2\"", "sh", text])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "writing {} ended with {}: {}",
            path.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim_end()
        )));
    }
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-fixtures-executable-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_file_holds_the_text_unchanged_with_the_mode_and_starts() {
        let dir = scratch("text");
        let path = dir.join("tool");
        // Everything a shell or `printf` could reinterpret: a leading dash, a format, escapes,
        // quotes, expansions and text past ASCII.
        let text = "#!/bin/sh\n# -n %s %% \\n \\\\ ' \" $HOME `x` caf\u{e9}\nprintf '%s' started\n";
        write(&path, text, 0o700).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let ran = Command::new(&path).output().unwrap();
        assert_eq!(ran.stdout, b"started");

        write(&path, "#!/bin/sh\nexit 4\n", 0o755).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "#!/bin/sh\nexit 4\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(Command::new(&path).status().unwrap().code(), Some(4));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_text_holding_a_nul_is_an_error_and_writes_nothing() {
        let dir = scratch("nul");
        let path = dir.join("tool");
        let error = write(&path, "#!/bin/sh\n\0exit 0\n", 0o700).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_written_is_an_error() {
        let dir = scratch("missing");
        let error = write(&dir.join("absent/tool"), "#!/bin/sh\n", 0o700).unwrap_err();
        assert!(error.to_string().contains("absent/tool"), "{error}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
