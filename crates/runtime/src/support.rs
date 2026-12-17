//! The application-support directory and every path the runtime keeps under it
//! (`spec/storage/layout.md`, `spec/protocol/transport.md`, `spec/results/run-directories.md`).

use std::path::{Path, PathBuf};

use overcoil_engine::environment::LoginUser;

/// The longest endpoint path, in bytes: the socket address limit less its terminating NUL.
pub const MAX_SOCKET_PATH_BYTES: usize = 103;

/// `~/Library/Application Support/Overcoil`, where `~` is the home the user database records.
pub fn support_dir(user: &LoginUser) -> PathBuf {
    user.home
        .join("Library")
        .join("Application Support")
        .join("Overcoil")
}

/// The settings file a runtime serving `support` reads: `~/Overcoil/overcoil.yaml`, where `~` is
/// the home the user database records (`spec/storage/settings-file.md`), for a runtime serving
/// the account's own support directory, and none for a runtime started with another, so a
/// runtime a developer or a test starts elsewhere never reads the person's preferences.
pub fn settings_file(support: &Path, user: &LoginUser) -> Option<PathBuf> {
    (support == support_dir(user)).then(|| {
        user.home
            .join(crate::settings_file::FOLDER_NAME)
            .join(crate::settings_file::FILE_NAME)
    })
}

/// The paths under one support directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub support: PathBuf,
    pub run_dir: PathBuf,
    pub lock: PathBuf,
    pub protocol_socket: PathBuf,
    pub approval_socket: PathBuf,
    pub runs: PathBuf,
    pub state: PathBuf,
    pub clients: PathBuf,
    /// `<support>/exports/raycast`: the Raycast export folder (`spec/storage/layout.md`).
    pub raycast_exports: PathBuf,
    /// `<support>/fixes`: the repair packages Fix with hands to the person's agent
    /// (`spec/policy/fix-handoff.md`).
    pub fixes: PathBuf,
}

impl Paths {
    pub fn under(support: &Path) -> Self {
        let run_dir = support.join("run");
        Self {
            support: support.to_path_buf(),
            lock: run_dir.join("runtime.lock"),
            protocol_socket: run_dir.join("protocol.sock"),
            approval_socket: run_dir.join("approval.sock"),
            run_dir,
            runs: support.join("runs"),
            state: support.join("state"),
            clients: support.join("clients"),
            raycast_exports: support.join("exports").join("raycast"),
            fixes: support.join("fixes"),
        }
    }

    /// `<support>/runs/<run id>`.
    pub fn run_dir_of(&self, run_id: &str) -> PathBuf {
        self.runs.join(run_id)
    }

    /// `<support>/runs/<run id>/script.bash`: a `bash` run's script file, inside the run
    /// directory only the login user can enter and outside `TMPDIR`, which a run starts with
    /// empty. The executor removes it when the job ends.
    pub fn script_of(&self, run_id: &str) -> PathBuf {
        self.run_dir_of(run_id).join("script.bash")
    }

    /// `<support>/fixes/<run id>.json`: the file Fix with hands a run's repair package over in.
    pub fn fix_file_of(&self, run_id: &str) -> PathBuf {
        self.fixes.join(format!("{run_id}.json"))
    }

    /// `<support>/fixes/<run id>.json.partial`: that file while it is written, before it is
    /// renamed into place.
    pub fn fix_partial_of(&self, run_id: &str) -> PathBuf {
        self.fixes.join(format!("{run_id}.json.partial"))
    }

    /// `<support>/state/<command id>`.
    pub fn state_dir_of(&self, command_id: &str) -> PathBuf {
        self.state.join(command_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_follow_the_layout() {
        let paths = Paths::under(Path::new("/s"));
        assert_eq!(paths.protocol_socket, Path::new("/s/run/protocol.sock"));
        assert_eq!(paths.approval_socket, Path::new("/s/run/approval.sock"));
        assert_eq!(paths.lock, Path::new("/s/run/runtime.lock"));
        assert_eq!(paths.run_dir_of("run_x"), Path::new("/s/runs/run_x"));
        assert_eq!(
            paths.script_of("run_x"),
            Path::new("/s/runs/run_x/script.bash")
        );
        assert_eq!(paths.state_dir_of("c"), Path::new("/s/state/c"));
        assert_eq!(paths.raycast_exports, Path::new("/s/exports/raycast"));
        assert_eq!(paths.fix_file_of("run_x"), Path::new("/s/fixes/run_x.json"));
        assert_eq!(
            paths.fix_partial_of("run_x"),
            Path::new("/s/fixes/run_x.json.partial")
        );
        let user = LoginUser {
            home: PathBuf::from("/Users/example"),
            name: "example".to_owned(),
        };
        assert_eq!(
            support_dir(&user),
            Path::new("/Users/example/Library/Application Support/Overcoil")
        );
    }
}
