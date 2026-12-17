//! The working directory and the path inputs of a run: the working-directory rules of
//! `spec/environment/baseline.md` and the `must_exist`, `kind` and version 2 `within` checks of
//! `spec/format/parameters.md`, which belong to preparation because they read the file system.
//!
//! Nothing here expands a path. `~`, `$HOME` and `*` stay literal, and a relative value is
//! joined to the resolved working directory as written.

use std::fs;
use std::path::{Path, PathBuf};

use overcoil_format::v2;
use overcoil_format::{Cwd, Parameter, PathKind};

use crate::bind::{BindError, Bound, Value};
use crate::environment::LoginUser;
use crate::locations::{self, Reach};

/// Why `cwd` names no directory this run can start in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwdError {
    /// The workspace isn't configured on this machine. Only the built-in `home` workspace exists.
    UnknownWorkspace { workspace: String },
    /// After resolving every symbolic link, the path left the workspace folder.
    EscapesWorkspace { path: PathBuf },
}

impl std::fmt::Display for CwdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownWorkspace { workspace } => {
                write!(
                    f,
                    "the workspace {workspace} isn\u{2019}t configured on this Mac"
                )
            }
            Self::EscapesWorkspace { path } => {
                write!(f, "{} leaves its workspace folder", path.display())
            }
        }
    }
}

impl std::error::Error for CwdError {}

/// Resolves `cwd` to the one absolute path the process, the relative path inputs and the
/// preview all use: an absolute path as written, or a path inside the built-in `home`
/// workspace, which must stay inside the home folder after every symbolic link is resolved.
/// Whether the path is a directory is a separate fact: a preview reports a missing one as
/// unresolved, and a run that reaches the spawn ends with the spawn's error. Under
/// [`Reach::Unprotected`] the links are resolved only up to a protected location, whose inside
/// is never read (`spec/environment/baseline.md`, Protected locations).
pub fn resolve_cwd(cwd: &Cwd, user: &LoginUser, reach: &Reach) -> Result<PathBuf, CwdError> {
    match cwd {
        Cwd::Absolute(path) => Ok(PathBuf::from(path)),
        Cwd::Workspace { workspace, path } if workspace == "home" => {
            let joined = user.home.join(path);
            let resolved = match reach {
                Reach::Everywhere => fs::canonicalize(&joined).unwrap_or(joined),
                // Locations that can't be known leave the path as written, and read nothing.
                Reach::Unprotected(protection) => locations::place(&joined, protection)
                    .map(|placed| placed.path)
                    .unwrap_or(joined),
            };
            let home = fs::canonicalize(&user.home).unwrap_or_else(|_| user.home.clone());
            if resolved.starts_with(&home) {
                Ok(resolved)
            } else {
                Err(CwdError::EscapesWorkspace { path: resolved })
            }
        }
        Cwd::Workspace { workspace, .. } => Err(CwdError::UnknownWorkspace {
            workspace: workspace.clone(),
        }),
    }
}

/// The absolute path a path input names: the value as written when absolute, otherwise joined
/// to the working directory. Nothing is expanded or normalized.
pub fn resolve_input(cwd: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// Whether a declaration asks anything of the file system: `must_exist`, or a `kind` that
/// implies existence.
pub fn checks_file_system(param: &Parameter) -> bool {
    match param {
        Parameter::Path {
            must_exist, kind, ..
        } => {
            must_exist.unwrap_or(false)
                || matches!(kind, Some(PathKind::File) | Some(PathKind::Directory))
        }
        _ => false,
    }
}

/// Checks a resolved path input against its declaration's `must_exist` and `kind`; the error
/// names the member the path breaks. A declaration that asks nothing of the file system always
/// passes, and a symbolic link counts as what it points at. A path `reach` may not read is not
/// checked here: the runtime refuses the run for the location instead.
pub fn check_input(param: &Parameter, resolved: &Path, reach: &Reach) -> Result<(), &'static str> {
    let Parameter::Path {
        must_exist, kind, ..
    } = param
    else {
        return Ok(());
    };
    let kind = kind.unwrap_or(PathKind::Any);
    let implied = matches!(kind, PathKind::File | PathKind::Directory);
    if !must_exist.unwrap_or(false) && !implied {
        return Ok(());
    }
    if !reach.may_read(resolved) {
        return Ok(());
    }
    let Ok(metadata) = fs::metadata(resolved) else {
        return Err("must_exist");
    };
    let matches = match kind {
        PathKind::Any => true,
        PathKind::File => metadata.is_file(),
        PathKind::Directory => metadata.is_dir(),
    };
    if matches { Ok(()) } else { Err("kind") }
}

/// Checks every bound path input in declaration order and reports the first that breaks its
/// declaration, as `spec/format/parameters.md` places it: at preparation and again at dispatch.
pub fn check_inputs(
    params: &[Parameter],
    bound: &Bound,
    cwd: &Path,
    reach: &Reach,
) -> Result<(), BindError> {
    for param in params {
        let Some(Value::Text(value)) = bound.get(param.name()).map(|input| &input.value) else {
            continue;
        };
        if let Err(constraint) = check_input(param, &resolve_input(cwd, value), reach) {
            return Err(BindError::Invalid {
                name: param.name().to_owned(),
                constraint: constraint.to_owned(),
            });
        }
    }
    Ok(())
}

/// A path with every symbolic link resolved: its longest leading part that exists, resolved,
/// with the rest as written. None when that rest names a parent directory, which only the file
/// system could resolve, so nothing is placed under a root by a `..` no link resolves.
fn resolve_links(path: &Path) -> Option<PathBuf> {
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(mut resolved) = fs::canonicalize(&existing) {
            resolved.extend(rest.iter().rev());
            return Some(resolved);
        }
        // A path that ends in `..` has no file name, so the rest never holds one.
        rest.push(existing.file_name()?.to_os_string());
        existing.pop();
    }
}

/// Whether a resolved path input lies under one of `within`'s roots once every symbolic link is
/// followed, each root resolved the way `cwd` is (`spec/format/parameters.md`, Values). A root
/// that names no directory this Mac has holds nothing, and a path whose links can't all be
/// followed lies under none. Like `must_exist`, a path `reach` may not read is not looked at
/// here: the runtime refuses the run for the location instead. A root inside a protected
/// location `reach` may not read is resolved only up to that location, as `cwd` is, so nothing
/// inside it is read (`spec/environment/baseline.md`, Protected locations).
pub fn lies_within(resolved: &Path, within: &[Cwd], user: &LoginUser, reach: &Reach) -> bool {
    if !reach.may_read(resolved) {
        return true;
    }
    let Some(path) = resolve_links(resolved) else {
        return false;
    };
    within.iter().any(|root| {
        resolve_cwd(root, user, reach)
            .ok()
            .and_then(|root| resolve_root(&root, reach))
            .is_some_and(|root| path.starts_with(root))
    })
}

/// A `within` root with its symbolic links resolved: every one when `reach` may read it, and
/// otherwise only up to the protected location it is in, whose inside is never read. None when
/// the registry of locations doesn't parse, so the root holds nothing.
fn resolve_root(root: &Path, reach: &Reach) -> Option<PathBuf> {
    match reach {
        Reach::Unprotected(protection) if !reach.may_read(root) => {
            locations::place(root, protection)
                .ok()
                .map(|placed| placed.path)
        }
        _ => resolve_links(root),
    }
}

/// Checks every bound version 2 `path` input that declares `within` in declaration order and
/// reports the first that lies under none of its roots, with the constraint `within`: when the
/// value binds and again at dispatch, as `spec/format/parameters.md` places it.
pub fn check_within(
    params: &[v2::Parameter],
    bound: &Bound,
    cwd: &Path,
    user: &LoginUser,
    reach: &Reach,
) -> Result<(), BindError> {
    for param in params {
        let v2::Parameter::Path {
            name,
            within: Some(within),
            ..
        } = param
        else {
            continue;
        };
        let Some(Value::Text(value)) = bound.get(name).map(|input| &input.value) else {
            continue;
        };
        if !lies_within(&resolve_input(cwd, value), within, user, reach) {
            return Err(BindError::Invalid {
                name: name.clone(),
                constraint: "within".to_owned(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bind::BoundInput;

    fn path_param(name: &str, must_exist: Option<bool>, kind: Option<PathKind>) -> Parameter {
        Parameter::Path {
            name: name.to_owned(),
            description: None,
            sensitive: None,
            default: None,
            must_exist,
            kind,
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-engine-paths-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn cwd_resolves_absolute_paths_and_the_home_workspace_only() {
        let home = scratch("home");
        fs::create_dir_all(home.join("work")).unwrap();
        let user = LoginUser {
            home: home.clone(),
            name: "example".to_owned(),
        };
        assert_eq!(
            resolve_cwd(
                &Cwd::Absolute(home.to_string_lossy().into_owned()),
                &user,
                &Reach::Everywhere
            )
            .unwrap(),
            home
        );
        assert_eq!(
            resolve_cwd(
                &Cwd::Workspace {
                    workspace: "home".to_owned(),
                    path: "work".to_owned()
                },
                &user,
                &Reach::Everywhere
            )
            .unwrap(),
            home.join("work")
        );
        assert_eq!(
            resolve_cwd(
                &Cwd::Workspace {
                    workspace: "home".to_owned(),
                    path: "..".to_owned()
                },
                &user,
                &Reach::Everywhere
            )
            .unwrap_err(),
            CwdError::EscapesWorkspace {
                path: home.parent().unwrap().to_path_buf()
            }
        );
        assert_eq!(
            resolve_cwd(
                &Cwd::Workspace {
                    workspace: "clients".to_owned(),
                    path: ".".to_owned()
                },
                &user,
                &Reach::Everywhere
            )
            .unwrap_err(),
            CwdError::UnknownWorkspace {
                workspace: "clients".to_owned()
            }
        );
        let missing = home.join("missing");
        assert_eq!(
            resolve_cwd(
                &Cwd::Absolute(missing.to_string_lossy().into_owned()),
                &user,
                &Reach::Everywhere
            )
            .unwrap(),
            missing,
            "an absolute cwd resolves as written; whether it exists is a separate fact"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn within_holds_under_a_root_once_every_link_is_followed() {
        let home = scratch("within");
        let user = LoginUser {
            home: home.clone(),
            name: "example".to_owned(),
        };
        fs::create_dir_all(home.join("work/inside")).unwrap();
        fs::create_dir_all(home.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), home.join("work/escape")).unwrap();
        let roots = [Cwd::Workspace {
            workspace: "home".to_owned(),
            path: "work".to_owned(),
        }];
        let within = |path: &str| lies_within(&home.join(path), &roots, &user, &Reach::Everywhere);
        assert!(within("work"));
        assert!(within("work/inside"));
        assert!(
            within("work/inside/not-yet/file"),
            "a path that doesn't exist yet"
        );
        assert!(!within("elsewhere"));
        assert!(!within("work/escape"), "a link out of the root is followed");
        assert!(!within("work/escape/file"));
        assert!(
            !within("work/missing/../../elsewhere"),
            "a `..` no link resolves"
        );
        assert!(!lies_within(
            &home.join("work"),
            &[Cwd::Workspace {
                workspace: "clients".to_owned(),
                path: ".".to_owned(),
            }],
            &user,
            &Reach::Everywhere
        ));

        let params: Vec<v2::Parameter> = serde_json::from_value(serde_json::json!([
            {"name": "free", "type": "path"},
            {"name": "kept", "type": "path", "within": [{"workspace": "home", "path": "work"}]},
        ]))
        .unwrap();
        let mut bound = Bound::new();
        for (name, value) in [("free", "../elsewhere"), ("kept", "inside")] {
            bound.insert(
                name.to_owned(),
                BoundInput {
                    value: Value::Text(value.to_owned()),
                    sensitive: false,
                    defaulted: false,
                },
            );
        }
        let cwd = home.join("work");
        assert_eq!(
            check_within(&params, &bound, &cwd, &user, &Reach::Everywhere),
            Ok(())
        );
        bound.get_mut("kept").unwrap().value = Value::Text("escape".to_owned());
        assert_eq!(
            check_within(&params, &bound, &cwd, &user, &Reach::Everywhere).unwrap_err(),
            BindError::Invalid {
                name: "kept".to_owned(),
                constraint: "within".to_owned()
            }
        );
        fs::remove_dir_all(&home).unwrap();
    }

    /// Without the grant, a root inside a protected location is placed, never read: a link
    /// inside it isn't followed, so a path it would lead to lies under no root, while with the
    /// grant the link is followed.
    #[test]
    fn without_the_grant_a_protected_root_is_not_read() {
        let home = scratch("within-protected");
        let user = LoginUser {
            home: home.clone(),
            name: "example".to_owned(),
        };
        fs::create_dir_all(home.join("Documents")).unwrap();
        fs::create_dir_all(home.join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), home.join("Documents/shared")).unwrap();
        let roots = [Cwd::Workspace {
            workspace: "home".to_owned(),
            path: "Documents/shared".to_owned(),
        }];
        let input = home.join("elsewhere/file");
        let unprotected = Reach::unprotected(&home);
        assert!(unprotected.may_read(&input));
        assert!(
            !lies_within(&input, &roots, &user, &unprotected),
            "the link inside Documents isn't followed"
        );
        assert!(lies_within(&input, &roots, &user, &Reach::Everywhere));
        assert!(
            lies_within(
                &home.join("Documents/shared/file"),
                &roots,
                &user,
                &unprotected
            ),
            "a path in the protected location is left to the location's own check"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn inputs_resolve_against_cwd_without_expansion() {
        let cwd = Path::new("/work");
        assert_eq!(resolve_input(cwd, "/abs/file"), PathBuf::from("/abs/file"));
        assert_eq!(
            resolve_input(cwd, "sub/../file"),
            PathBuf::from("/work/sub/../file")
        );
        assert_eq!(resolve_input(cwd, "~/file"), PathBuf::from("/work/~/file"));
        assert_eq!(
            resolve_input(cwd, "$HOME/*"),
            PathBuf::from("/work/$HOME/*")
        );
    }

    #[test]
    fn existence_and_kind_name_the_member_they_break() {
        let dir = scratch("inputs");
        let file = dir.join("file");
        fs::write(&file, "x").unwrap();
        let missing = dir.join("missing");
        let any = path_param("p", None, None);
        let exists = path_param("p", Some(true), None);
        let file_kind = path_param("p", None, Some(PathKind::File));
        let dir_kind = path_param("p", Some(true), Some(PathKind::Directory));
        assert!(!checks_file_system(&any));
        assert!(checks_file_system(&exists));
        assert!(checks_file_system(&file_kind));
        assert_eq!(check_input(&any, &missing, &Reach::Everywhere), Ok(()));
        assert_eq!(
            check_input(&exists, &missing, &Reach::Everywhere),
            Err("must_exist")
        );
        assert_eq!(check_input(&exists, &file, &Reach::Everywhere), Ok(()));
        assert_eq!(check_input(&exists, &dir, &Reach::Everywhere), Ok(()));
        assert_eq!(
            check_input(&file_kind, &missing, &Reach::Everywhere),
            Err("must_exist")
        );
        assert_eq!(check_input(&file_kind, &file, &Reach::Everywhere), Ok(()));
        assert_eq!(
            check_input(&file_kind, &dir, &Reach::Everywhere),
            Err("kind")
        );
        assert_eq!(
            check_input(&dir_kind, &file, &Reach::Everywhere),
            Err("kind")
        );
        assert_eq!(check_input(&dir_kind, &dir, &Reach::Everywhere), Ok(()));

        let params = [
            Parameter::Text {
                name: "t".to_owned(),
                description: None,
                sensitive: None,
                default: None,
                min_length: None,
                max_length: None,
                pattern: None,
                multiline: None,
            },
            path_param("first", Some(true), None),
            path_param("second", None, Some(PathKind::File)),
        ];
        let mut bound = Bound::new();
        for (name, value) in [("t", "missing"), ("first", "file"), ("second", "missing")] {
            bound.insert(
                name.to_owned(),
                BoundInput {
                    value: Value::Text(value.to_owned()),
                    sensitive: false,
                    defaulted: false,
                },
            );
        }
        assert_eq!(
            check_inputs(&params, &bound, &dir, &Reach::Everywhere).unwrap_err(),
            BindError::Invalid {
                name: "second".to_owned(),
                constraint: "must_exist".to_owned()
            }
        );
        bound.get_mut("second").unwrap().value = Value::Text("file".to_owned());
        assert_eq!(
            check_inputs(&params, &bound, &dir, &Reach::Everywhere),
            Ok(())
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn without_the_grant_a_protected_cwd_and_input_are_not_read() {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch("protected");
        fs::create_dir_all(home.join("Documents/reports")).unwrap();
        std::os::unix::fs::symlink(home.join("Documents/reports"), home.join("reports")).unwrap();
        fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o000)).unwrap();
        let user = LoginUser {
            home: home.clone(),
            name: "example".to_owned(),
        };
        let unprotected = Reach::unprotected(&home);
        // The link that leads into Documents is followed up to it and no further.
        assert_eq!(
            resolve_cwd(
                &Cwd::Workspace {
                    workspace: "home".to_owned(),
                    path: "reports".to_owned()
                },
                &user,
                &unprotected
            )
            .unwrap(),
            home.join("Documents/reports")
        );
        let inside = home.join("Documents/notes.txt");
        let exists = path_param("p", Some(true), None);
        assert_eq!(check_input(&exists, &inside, &unprotected), Ok(()));
        assert_eq!(
            check_input(&exists, &inside, &Reach::Everywhere),
            Err("must_exist"),
            "with the grant the path is read, and this one can't be"
        );
        fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn without_the_grant_a_cwd_and_input_in_an_added_folder_are_not_read() {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch("added");
        fs::create_dir_all(home.join("work/clients/acme")).unwrap();
        std::os::unix::fs::symlink(home.join("work/clients/acme"), home.join("acme")).unwrap();
        fs::set_permissions(home.join("work/clients"), fs::Permissions::from_mode(0o000)).unwrap();
        let user = LoginUser {
            home: home.clone(),
            name: "example".to_owned(),
        };
        let added = Reach::Unprotected(locations::Protection::with_added(
            &home,
            &["~/work/clients".to_owned()],
        ));
        assert_eq!(
            resolve_cwd(
                &Cwd::Workspace {
                    workspace: "home".to_owned(),
                    path: "acme".to_owned()
                },
                &user,
                &added
            )
            .unwrap(),
            home.join("work/clients/acme"),
            "followed up to the added folder and no further"
        );
        let inside = home.join("acme/notes.txt");
        let exists = path_param("p", Some(true), None);
        assert_eq!(check_input(&exists, &inside, &added), Ok(()));
        assert_eq!(
            check_input(&exists, &inside, &Reach::unprotected(&home)),
            Err("must_exist"),
            "the registry alone reads it, and it can\u{2019}t be read"
        );
        fs::set_permissions(home.join("work/clients"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&home).unwrap();
    }
}
