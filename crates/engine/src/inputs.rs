//! A run's input directory: the file each `json` parameter's value reaches the command through
//! (`spec/results/run-directories.md`, The input directory).
//!
//! A `json` value can be far longer than an environment variable should hold, so the runtime
//! writes it to `<run dir>/inputs/<name>.json` after the dispatch commit and before the spawn,
//! and the parameter's own binding holds that file's absolute path. Nothing is read back: the
//! command may change or delete the files, and the runtime keeps using the values it bound.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::Value;

use overcoil_format::json_string_form;
use overcoil_format::v2::Parameter;

/// The input directory's name inside the run directory.
pub const INPUT_DIR: &str = "inputs";

/// The file a `json` parameter's value is written to in the run directory `run_dir`, which its
/// own binding and an `argv` reference to it name: `inputs/<name>.json`.
pub fn file_of(run_dir: &Path, name: &str) -> PathBuf {
    run_dir.join(INPUT_DIR).join(format!("{name}.json"))
}

/// What a run's input directory holds once written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputFiles {
    /// The directory `OC_INPUT_DIR` names.
    pub dir: PathBuf,
    /// Each `json` parameter's file, by the parameter's name, which its own binding names.
    pub files: BTreeMap<String, PathBuf>,
}

/// Why the input directory couldn't be written. No value appears in any of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    /// A declared `json` parameter has no bound value.
    Missing { name: String },
    /// A value names no `json` parameter the command declares.
    Undeclared { name: String },
    /// A bound value holds a number that isn't an integer within +-(2^53-1), so it has no
    /// string form.
    NoStringForm { name: String },
    /// The directory or a file couldn't be created or written.
    Io { path: PathBuf, reason: String },
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing { name } => write!(f, "the json parameter {name} has no bound value"),
            Self::Undeclared { name } => write!(f, "{name} is not a json parameter"),
            Self::NoStringForm { name } => {
                write!(f, "the value bound to {name} has no string form")
            }
            Self::Io { path, reason } => write!(f, "{}: {reason}", path.display()),
        }
    }
}

impl std::error::Error for InputError {}

/// Writes one file per `json` parameter the command declares, in declaration order, holding
/// exactly the bound value's string form (`spec/format/value-schemas.md`, String form): UTF-8
/// with no byte-order mark and no final newline. The directory is created inside `run_dir` with
/// mode `0700` and must not exist yet, and each file is created new with mode `0600`, never
/// through a link. A command that declares no `json` parameter gets no directory, and `None`.
///
/// `values` holds the bound value of each `json` parameter by name, its default included when
/// the request supplied none; binding has already checked each against its schema.
pub fn write(
    run_dir: &Path,
    params: &[Parameter],
    values: &BTreeMap<String, Value>,
) -> Result<Option<InputFiles>, InputError> {
    let declared: Vec<&str> = params
        .iter()
        .filter(|param| matches!(param, Parameter::Json { .. }))
        .map(Parameter::name)
        .collect();
    if let Some(name) = values
        .keys()
        .find(|name| !declared.contains(&name.as_str()))
    {
        return Err(InputError::Undeclared { name: name.clone() });
    }
    let mut forms = Vec::with_capacity(declared.len());
    for name in &declared {
        let value = values.get(*name).ok_or_else(|| InputError::Missing {
            name: (*name).to_owned(),
        })?;
        let form = json_string_form(value).ok_or_else(|| InputError::NoStringForm {
            name: (*name).to_owned(),
        })?;
        forms.push((*name, form));
    }
    if forms.is_empty() {
        return Ok(None);
    }
    let dir = run_dir.join(INPUT_DIR);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|error| io(&dir, &error))?;
    let mut files = BTreeMap::new();
    for (name, form) in forms {
        let path = file_of(run_dir, name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&path)
            .map_err(|error| io(&path, &error))?;
        file.write_all(&form).map_err(|error| io(&path, &error))?;
        files.insert(name.to_owned(), path);
    }
    Ok(Some(InputFiles { dir, files }))
}

fn io(path: &Path, error: &std::io::Error) -> InputError {
    InputError::Io {
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use serde_json::json;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("overcoil-inputs-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn params(value: Value) -> Vec<Parameter> {
        serde_json::from_value(value).unwrap()
    }

    fn options() -> Vec<Parameter> {
        params(json!([
            {"name": "label", "type": "text"},
            {"name": "options", "type": "json", "schema": {"type": "object"}},
            {"name": "list", "type": "json", "schema": {"type": "array", "items": {"type": "integer"}, "maxItems": 3}}
        ]))
    }

    #[test]
    fn each_json_parameter_gets_a_private_file_of_its_string_form() {
        let scratch = Scratch::new("written");
        let values = BTreeMap::from([
            ("options".to_owned(), json!({"b": [true, "café"], "a": 1})),
            ("list".to_owned(), json!([3, 1])),
        ]);
        let written = write(&scratch.0, &options(), &values).unwrap().unwrap();
        assert_eq!(written.dir, scratch.0.join("inputs"));
        assert_eq!(
            fs::metadata(&written.dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(written.files.len(), 2);
        let options = &written.files["options"];
        assert_eq!(options, &scratch.0.join("inputs/options.json"));
        assert_eq!(
            fs::read(options).unwrap(),
            "{\"a\":1,\"b\":[true,\"café\"]}".as_bytes()
        );
        assert_eq!(fs::read(&written.files["list"]).unwrap(), b"[3,1]");
        for path in written.files.values() {
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn a_command_without_json_parameters_gets_no_directory() {
        let scratch = Scratch::new("none");
        let declared = params(json!([{"name": "label", "type": "text"}]));
        assert_eq!(write(&scratch.0, &declared, &BTreeMap::new()), Ok(None));
        assert!(!scratch.0.join("inputs").exists());
    }

    #[test]
    fn nothing_is_written_for_a_value_that_cannot_be_delivered() {
        let scratch = Scratch::new("refused");
        let missing = BTreeMap::from([("options".to_owned(), json!({}))]);
        assert_eq!(
            write(&scratch.0, &options(), &missing),
            Err(InputError::Missing {
                name: "list".to_owned()
            })
        );
        let undeclared = BTreeMap::from([("label".to_owned(), json!("x"))]);
        assert_eq!(
            write(&scratch.0, &options(), &undeclared),
            Err(InputError::Undeclared {
                name: "label".to_owned()
            })
        );
        let fraction = BTreeMap::from([
            ("options".to_owned(), json!({"a": 1.5})),
            ("list".to_owned(), json!([])),
        ]);
        assert_eq!(
            write(&scratch.0, &options(), &fraction),
            Err(InputError::NoStringForm {
                name: "options".to_owned()
            })
        );
        assert!(!scratch.0.join("inputs").exists());
    }

    #[test]
    fn an_existing_directory_or_link_is_never_written_through() {
        let scratch = Scratch::new("existing");
        let elsewhere = scratch.0.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, scratch.0.join("inputs")).unwrap();
        let values = BTreeMap::from([
            ("options".to_owned(), json!({})),
            ("list".to_owned(), json!([])),
        ]);
        assert!(matches!(
            write(&scratch.0, &options(), &values),
            Err(InputError::Io { .. })
        ));
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}
