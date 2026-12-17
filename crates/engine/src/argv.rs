//! `argv` blocks at run time: the arguments of `spec/format/parsing.md` and the executable
//! resolution of `spec/environment/baseline.md`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use overcoil_format::ArgvElement;

use crate::bind::Bound;
use crate::locations::{self, Location, Placed, Reach, RegistryError};

/// Why an `argv` block couldn't become an argument list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgvError {
    /// A reference names a parameter the bound inputs don't hold.
    Unbound { name: String },
    /// The block is empty, which the format refuses before a file is valid.
    Empty,
}

impl std::fmt::Display for ArgvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unbound { name } => write!(f, "argv references the unbound parameter {name}"),
            Self::Empty => f.write_str("the argv block has no elements"),
        }
    }
}

impl std::error::Error for ArgvError {}

/// The program name and the arguments after it, each a whole process string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arguments {
    pub program: String,
    pub args: Vec<String>,
}

/// Expands the block: every literal stays one argument, and every reference becomes the bound
/// value's string form.
pub fn arguments(elements: &[ArgvElement], bound: &Bound) -> Result<Arguments, ArgvError> {
    let mut strings = Vec::with_capacity(elements.len());
    for element in elements {
        match element {
            ArgvElement::Literal(text) => strings.push(text.clone()),
            ArgvElement::Param(name) => {
                let input = bound
                    .get(name)
                    .ok_or_else(|| ArgvError::Unbound { name: name.clone() })?;
                strings.push(input.value.string_form());
            }
        }
    }
    let mut iter = strings.into_iter();
    let program = iter.next().ok_or(ArgvError::Empty)?;
    Ok(Arguments {
        program,
        args: iter.collect(),
    })
}

/// Resolves the executable: an absolute path as written, or a bare name searched along `path`
/// left to right, taking the first regular file the user may execute. `None` is
/// `executable_not_found`.
pub fn resolve_executable(program: &str, path: &str) -> Option<PathBuf> {
    if program.starts_with('/') {
        let candidate = PathBuf::from(program);
        return is_executable_file(&candidate).then_some(candidate);
    }
    path.split(':')
        .filter(|dir| !dir.is_empty())
        .map(|dir| Path::new(dir).join(program))
        .find(|candidate| is_executable_file(candidate))
}

/// Resolves the executable as [`resolve_executable`] does, reading nothing `reach` may not read:
/// an absolute path in a protected location, or a search that reaches a `PATH` entry in one
/// before it finds the name, names that location instead, because which file the name resolves
/// to can't be known without looking inside it (`spec/environment/baseline.md`, Protected
/// locations). Locations in force that can't be known name no location and resolve nothing.
pub fn find_executable(
    program: &str,
    path: &str,
    reach: &Reach,
) -> Result<Option<PathBuf>, Protected> {
    let Reach::Unprotected(protection) = reach else {
        return Ok(resolve_executable(program, path));
    };
    let candidates: Vec<PathBuf> = if program.starts_with('/') {
        vec![PathBuf::from(program)]
    } else {
        path.split(':')
            .filter(|dir| !dir.is_empty())
            .map(|dir| Path::new(dir).join(program))
            .collect()
    };
    for candidate in candidates {
        match locations::place(&candidate, protection) {
            Ok(Placed {
                location: Some(location),
                ..
            }) => return Err(Protected::Location(location)),
            Ok(_) => {}
            Err(error) => return Err(Protected::Unreadable(error)),
        }
        if is_executable_file(&candidate) {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

/// Why [`find_executable`] stopped before a protected location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Protected {
    /// The search would have looked inside this location.
    Location(Location),
    /// The location registry didn't parse, or the folders added to it can't be known, so no path
    /// could be placed.
    Unreadable(RegistryError),
}

fn is_executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bind::{BoundInput, Value};

    fn bound_word(value: Value) -> Bound {
        let mut bound = Bound::new();
        bound.insert(
            "word".to_owned(),
            BoundInput {
                value,
                sensitive: false,
                defaulted: false,
            },
        );
        bound
    }

    #[test]
    fn references_become_one_argument_each() {
        let elements = [
            ArgvElement::Literal("printf".to_owned()),
            ArgvElement::Literal("[%s] {{word}} $HOME".to_owned()),
            ArgvElement::Param("word".to_owned()),
            ArgvElement::Param("word".to_owned()),
            ArgvElement::Literal(String::new()),
        ];
        let arguments = arguments(&elements, &bound_word(Value::Integer(-3))).unwrap();
        assert_eq!(arguments.program, "printf");
        assert_eq!(
            arguments.args,
            ["[%s] {{word}} $HOME", "-3", "-3", ""]
                .map(str::to_owned)
                .to_vec()
        );
        let error = arguments_error(&[
            ArgvElement::Literal("x".to_owned()),
            ArgvElement::Param("other".to_owned()),
        ]);
        assert_eq!(
            error,
            ArgvError::Unbound {
                name: "other".to_owned()
            }
        );
        assert_eq!(arguments_error(&[]), ArgvError::Empty);
    }

    fn arguments_error(elements: &[ArgvElement]) -> ArgvError {
        arguments(elements, &bound_word(Value::Boolean(true))).unwrap_err()
    }

    #[test]
    fn executables_resolve_along_the_path_or_as_written() {
        let dir = std::env::temp_dir().join(format!("overcoil-engine-argv-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let tool = dir.join("tool");
        fs::write(&tool, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        let plain = dir.join("plain");
        fs::write(&plain, "").unwrap();
        fs::set_permissions(&plain, fs::Permissions::from_mode(0o600)).unwrap();
        let path = format!("/nonexistent:{}", dir.display());
        assert_eq!(resolve_executable("tool", &path), Some(tool.clone()));
        assert_eq!(resolve_executable("plain", &path), None);
        assert_eq!(resolve_executable("missing", &path), None);
        assert_eq!(
            resolve_executable(tool.to_str().unwrap(), ""),
            Some(tool.clone())
        );
        assert_eq!(resolve_executable(dir.to_str().unwrap(), ""), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_search_without_the_grant_stops_at_a_protected_location() {
        let home =
            std::env::temp_dir().join(format!("overcoil-engine-argv-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("bin")).unwrap();
        fs::create_dir_all(home.join("Documents/bin")).unwrap();
        let home = fs::canonicalize(home).unwrap();
        for dir in ["bin", "Documents/bin"] {
            let tool = home.join(dir).join("tool");
            fs::write(&tool, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let unprotected = Reach::unprotected(&home);
        let location = |found: Result<Option<PathBuf>, Protected>| match found {
            Err(Protected::Location(location)) => location.location.clone(),
            other => panic!("expected a protected location, got {other:?}"),
        };
        // An entry before the protected one resolves as usual; a search that reaches the
        // protected one first names it, whether the name is found there or not.
        let outside_first = format!(
            "{}:{}",
            home.join("bin").display(),
            home.join("Documents/bin").display()
        );
        assert_eq!(
            find_executable("tool", &outside_first, &unprotected),
            Ok(Some(home.join("bin/tool")))
        );
        let protected_first = format!(
            "{}:{}",
            home.join("Documents/bin").display(),
            home.join("bin").display()
        );
        assert_eq!(
            location(find_executable("tool", &protected_first, &unprotected)),
            "documents"
        );
        assert_eq!(
            location(find_executable("missing", &protected_first, &unprotected)),
            "documents"
        );
        let absolute = home.join("Documents/bin/tool");
        assert_eq!(
            location(find_executable(
                absolute.to_str().unwrap(),
                "",
                &unprotected
            )),
            "documents"
        );
        // With the grant the search is the ordinary one.
        assert_eq!(
            find_executable("tool", &protected_first, &Reach::Everywhere),
            Ok(Some(home.join("Documents/bin/tool")))
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_search_without_the_grant_stops_at_an_added_folder() {
        let home =
            std::env::temp_dir().join(format!("overcoil-engine-argv-added-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(home.join("bin")).unwrap();
        fs::create_dir_all(home.join("tools/bin")).unwrap();
        let home = fs::canonicalize(home).unwrap();
        for dir in ["bin", "tools/bin"] {
            let tool = home.join(dir).join("tool");
            fs::write(&tool, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let added = Reach::Unprotected(locations::Protection::with_added(
            &home,
            &["~/tools".to_owned()],
        ));
        let added_first = format!(
            "{}:{}",
            home.join("tools/bin").display(),
            home.join("bin").display()
        );
        match find_executable("tool", &added_first, &added) {
            Err(Protected::Location(location)) => assert_eq!(location.location, "~/tools"),
            other => panic!("expected the added folder, got {other:?}"),
        }
        let absolute = home.join("tools/bin/tool");
        assert!(matches!(
            find_executable(absolute.to_str().unwrap(), "", &added),
            Err(Protected::Location(_))
        ));
        // The registry alone finds it, as before the folder was added.
        assert_eq!(
            find_executable("tool", &added_first, &Reach::unprotected(&home)),
            Ok(Some(absolute))
        );
        fs::remove_dir_all(&home).unwrap();
    }
}
