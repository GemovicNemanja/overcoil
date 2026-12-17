//! Where the app finds the runtime and its own files, from `spec/protocol/transport.md`,
//! `principals.md` and `spec/results/run-directories.md`.

use std::path::{Path, PathBuf};

/// The support directory and the paths inside it the app uses.
///
/// `support` is `~/Library/Application Support/Overcoil`, where `~` is the home folder the user
/// database records. The platform adapter resolves it and never reads it from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    support: PathBuf,
}

impl Paths {
    /// The application-support directory the platform adapter resolved.
    pub fn new(support: impl Into<PathBuf>) -> Self {
        Self {
            support: support.into(),
        }
    }

    /// `<home>/Library/Application Support/Overcoil`, where `home` is the login user's home
    /// directory as the platform adapter read it from the user database.
    pub fn in_login_home(home: &Path) -> Self {
        Self::new(
            home.join("Library")
                .join("Application Support")
                .join("Overcoil"),
        )
    }

    /// The login home a support directory [`in_login_home`](Self::in_login_home) made lies
    /// in; none for a support directory elsewhere.
    pub fn login_home(&self) -> Option<&Path> {
        let application_support = self.support.parent()?;
        let library = application_support.parent()?;
        let named = |path: &Path, name: &str| path.file_name().is_some_and(|leaf| leaf == name);
        (named(&self.support, "Overcoil")
            && named(application_support, "Application Support")
            && named(library, "Library"))
        .then(|| library.parent())
        .flatten()
    }

    /// The support directory itself.
    pub fn support(&self) -> &Path {
        &self.support
    }

    /// `<support>/run/protocol.sock`.
    pub fn protocol_socket(&self) -> PathBuf {
        self.support.join("run").join("protocol.sock")
    }

    /// `<support>/run/approval.sock`, the endpoint the app's trusted backend connects to.
    pub fn approval_socket(&self) -> PathBuf {
        self.support.join("run").join("approval.sock")
    }

    /// `<support>/clients`, where clients and the app keep credential files.
    pub fn clients(&self) -> PathBuf {
        self.support.join("clients")
    }

    /// `<support>/clients/<name>.json`.
    pub fn credential(&self, name: &str) -> PathBuf {
        self.clients().join(format!("{name}.json"))
    }

    /// `<support>/exports/raycast`, the folder the runtime writes Raycast's shims in
    /// (`spec/storage/layout.md`).
    pub fn raycast_exports(&self) -> PathBuf {
        self.support.join("exports").join("raycast")
    }

    /// `<support>/runs/<run id>/artifacts/<name>`, an admitted artifact's file.
    pub fn artifact(&self, run_id: &str, name: &str) -> PathBuf {
        self.support
            .join("runs")
            .join(run_id)
            .join("artifacts")
            .join(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_support_directory_in_a_login_home_names_the_home() {
        let paths = Paths::in_login_home(Path::new("/Users/someone"));
        assert_eq!(paths.login_home(), Some(Path::new("/Users/someone")));
        assert_eq!(Paths::new("/tmp/overcoil-support").login_home(), None);
    }

    #[test]
    fn paths_follow_the_transport_and_results_contracts() {
        let paths = Paths::new("/tmp/support");
        assert_eq!(
            paths.protocol_socket(),
            Path::new("/tmp/support/run/protocol.sock")
        );
        assert_eq!(
            paths.approval_socket(),
            Path::new("/tmp/support/run/approval.sock")
        );
        assert_eq!(paths.clients(), Path::new("/tmp/support/clients"));
        assert_eq!(
            paths.credential("local"),
            Path::new("/tmp/support/clients/local.json")
        );
        assert_eq!(
            Paths::in_login_home(Path::new("/Users/someone")).support(),
            Path::new("/Users/someone/Library/Application Support/Overcoil")
        );
        assert_eq!(
            paths.artifact("run_x", "report.md"),
            Path::new("/tmp/support/runs/run_x/artifacts/report.md")
        );
    }
}
