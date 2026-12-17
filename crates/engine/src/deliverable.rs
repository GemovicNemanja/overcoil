//! Deliverable paths: `spec/results/result-file.md` (Deliverable paths).
//!
//! A deliverable is the routine's claim that it produced a file. The engine never trusts the
//! string: it normalizes the path lexically, requires it inside the run's artifact directory or
//! a registered output folder, then resolves the real path and checks it is still inside the
//! same directory. Resolving neither copies nor protects the file. Without Full Disk Access a
//! deliverable in a protected location is not looked at (`spec/environment/baseline.md`,
//! Protected locations).

use std::fs;
use std::path::{Path, PathBuf};

use crate::diagnostic::ResultsDiagnosticCode;
use crate::locations::Reach;

/// Where a deliverable path leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// A regular file inside the directory the path named.
    Resolved(PathBuf),
    /// The path is allowed, and no regular file is at it: `deliverable_unresolved`, a warning.
    Unresolved(PathBuf),
    /// The path is refused: `deliverable_path_invalid` or `deliverable_outside_run`.
    Refused(ResultsDiagnosticCode),
    /// The path, or the folder it must stay in, is in a protected location the reach excludes:
    /// `deliverable_protected`, a warning. Nothing at it was read.
    Protected(PathBuf),
}

/// A path that passed the lexical rules: where it points, and the directory it must stay in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub path: PathBuf,
    pub within: PathBuf,
}

/// Rules 1 to 4: the path as written, against the run's artifact directory and the registered
/// output folders, with no file-system access. Nothing is expanded, and `.`, empty segments and
/// `..` are resolved lexically.
pub fn locate(
    path: &str,
    artifact_dir: &Path,
    output_folders: &[PathBuf],
) -> Result<Located, ResultsDiagnosticCode> {
    if path.contains('\0') || path.ends_with('/') || path.is_empty() {
        return Err(ResultsDiagnosticCode::DeliverablePathInvalid);
    }
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return Err(ResultsDiagnosticCode::DeliverableOutsideRun);
                }
            }
            name => segments.push(name),
        }
    }
    if !path.starts_with('/') {
        // The directory itself is not a file inside it.
        if segments.is_empty() {
            return Err(ResultsDiagnosticCode::DeliverableOutsideRun);
        }
        let mut resolved = artifact_dir.to_path_buf();
        resolved.extend(&segments);
        return Ok(Located {
            path: resolved,
            within: artifact_dir.to_path_buf(),
        });
    }
    let mut resolved = PathBuf::from("/");
    resolved.extend(&segments);
    output_folders
        .iter()
        .find(|folder| resolved.starts_with(folder) && resolved != **folder)
        .map(|folder| Located {
            path: resolved.clone(),
            within: folder.clone(),
        })
        .ok_or(ResultsDiagnosticCode::DeliverableOutsideRun)
}

/// Rules 5 to 7: follows symbolic links to the real path and requires it inside the real path
/// of the directory the deliverable must stay in. Run when a result is read, and again each time
/// a surface opens the file, because the file system can change in between. Neither is followed
/// into a protected location `reach` excludes.
pub fn confirm(located: &Located, reach: &Reach) -> Resolution {
    if !reach.may_read(&located.path) || !reach.may_read(&located.within) {
        return Resolution::Protected(located.path.clone());
    }
    let Ok(real) = fs::canonicalize(&located.path) else {
        // Nothing is there, or a link leads nowhere; either way the claim has no file behind it.
        return Resolution::Unresolved(located.path.clone());
    };
    let Ok(within) = fs::canonicalize(&located.within) else {
        return Resolution::Unresolved(located.path.clone());
    };
    if !real.starts_with(&within) || real == within {
        return Resolution::Refused(ResultsDiagnosticCode::DeliverableOutsideRun);
    }
    match fs::metadata(&real) {
        Ok(meta) if meta.is_file() => Resolution::Resolved(real),
        _ => Resolution::Unresolved(located.path.clone()),
    }
}

/// [`locate`], then [`confirm`].
pub fn resolve(
    path: &str,
    artifact_dir: &Path,
    output_folders: &[PathBuf],
    reach: &Reach,
) -> Resolution {
    match locate(path, artifact_dir, output_folders) {
        Ok(located) => confirm(&located, reach),
        Err(code) => Resolution::Refused(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-deliverable-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("artifacts")).unwrap();
            fs::create_dir_all(dir.join("elsewhere")).unwrap();
            fs::create_dir_all(dir.join("folder")).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_inside_resolves_and_a_missing_one_is_unresolved() {
        let scratch = Scratch::new("inside");
        let artifacts = scratch.0.join("artifacts");
        fs::create_dir_all(artifacts.join("out")).unwrap();
        fs::write(artifacts.join("out/report.md"), b"r").unwrap();
        let Resolution::Resolved(real) =
            resolve("out/report.md", &artifacts, &[], &Reach::Everywhere)
        else {
            panic!("the report resolves");
        };
        assert!(real.ends_with("artifacts/out/report.md"));
        assert_eq!(
            resolve("gone.md", &artifacts, &[], &Reach::Everywhere),
            Resolution::Unresolved(artifacts.join("gone.md"))
        );
        // A directory is not the file a deliverable names.
        assert_eq!(
            resolve("out", &artifacts, &[], &Reach::Everywhere),
            Resolution::Unresolved(artifacts.join("out"))
        );
    }

    #[test]
    fn a_link_that_leads_out_is_outside_the_run() {
        let scratch = Scratch::new("link");
        let artifacts = scratch.0.join("artifacts");
        fs::write(scratch.0.join("elsewhere/secret.txt"), b"s").unwrap();
        std::os::unix::fs::symlink(
            scratch.0.join("elsewhere/secret.txt"),
            artifacts.join("report.md"),
        )
        .unwrap();
        std::os::unix::fs::symlink(scratch.0.join("elsewhere"), artifacts.join("dir")).unwrap();
        assert_eq!(
            resolve("report.md", &artifacts, &[], &Reach::Everywhere),
            Resolution::Refused(ResultsDiagnosticCode::DeliverableOutsideRun)
        );
        assert_eq!(
            resolve("dir/secret.txt", &artifacts, &[], &Reach::Everywhere),
            Resolution::Refused(ResultsDiagnosticCode::DeliverableOutsideRun)
        );
        // A link that stays inside is followed.
        fs::write(artifacts.join("real.md"), b"r").unwrap();
        std::os::unix::fs::symlink(artifacts.join("real.md"), artifacts.join("alias.md")).unwrap();
        assert!(matches!(
            resolve("alias.md", &artifacts, &[], &Reach::Everywhere),
            Resolution::Resolved(_)
        ));
        // A dangling link has no file behind it.
        std::os::unix::fs::symlink(scratch.0.join("nowhere"), artifacts.join("dangling.md"))
            .unwrap();
        assert!(matches!(
            resolve("dangling.md", &artifacts, &[], &Reach::Everywhere),
            Resolution::Unresolved(_)
        ));
    }

    #[test]
    fn an_absolute_path_needs_a_registered_folder() {
        let scratch = Scratch::new("folder");
        let artifacts = scratch.0.join("artifacts");
        let folder = scratch.0.join("folder");
        fs::write(folder.join("week.md"), b"w").unwrap();
        let path = folder.join("week.md");
        let path = path.to_str().unwrap();
        assert!(matches!(
            resolve(
                path,
                &artifacts,
                std::slice::from_ref(&folder),
                &Reach::Everywhere
            ),
            Resolution::Resolved(_)
        ));
        assert_eq!(
            resolve(path, &artifacts, &[], &Reach::Everywhere),
            Resolution::Refused(ResultsDiagnosticCode::DeliverableOutsideRun)
        );
        assert_eq!(
            resolve(
                folder.to_str().unwrap(),
                &artifacts,
                std::slice::from_ref(&folder),
                &Reach::Everywhere
            ),
            Resolution::Refused(ResultsDiagnosticCode::DeliverableOutsideRun)
        );
    }

    #[test]
    fn the_directory_itself_and_an_empty_path_are_refused() {
        let artifacts = Path::new("/nowhere/artifacts");
        assert_eq!(
            locate(".", artifacts, &[]),
            Err(ResultsDiagnosticCode::DeliverableOutsideRun)
        );
        assert_eq!(
            locate("", artifacts, &[]),
            Err(ResultsDiagnosticCode::DeliverablePathInvalid)
        );
        assert_eq!(
            locate("/..", artifacts, &[]),
            Err(ResultsDiagnosticCode::DeliverableOutsideRun)
        );
    }

    #[test]
    fn without_the_grant_a_deliverable_in_a_protected_location_is_not_looked_at() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("protected");
        // The scratch directory is the home folder; its Documents is a registered output folder
        // nobody may look inside, so reading there would fail.
        let artifacts = scratch.0.join("artifacts");
        let documents = scratch.0.join("Documents");
        fs::create_dir_all(documents.join("reports")).unwrap();
        fs::write(documents.join("reports/week.md"), b"w").unwrap();
        std::os::unix::fs::symlink(documents.join("reports/week.md"), artifacts.join("week.md"))
            .unwrap();
        fs::set_permissions(&documents, fs::Permissions::from_mode(0o000)).unwrap();
        let unprotected = Reach::unprotected(&scratch.0);
        let path = documents.join("reports/week.md");
        assert_eq!(
            resolve(
                path.to_str().unwrap(),
                &artifacts,
                std::slice::from_ref(&documents),
                &unprotected
            ),
            Resolution::Protected(path.clone())
        );
        // A link in the artifact directory that leads into the location is caught the same
        // way, before anything inside it is read.
        assert_eq!(
            resolve("week.md", &artifacts, &[], &unprotected),
            Resolution::Protected(artifacts.join("week.md"))
        );
        fs::set_permissions(&documents, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(
            resolve(
                path.to_str().unwrap(),
                &artifacts,
                std::slice::from_ref(&documents),
                &Reach::Everywhere
            ),
            Resolution::Resolved(_)
        ));
    }
}
