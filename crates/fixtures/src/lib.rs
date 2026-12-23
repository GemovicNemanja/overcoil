//! Loads the conformance fixtures under `spec/` for the workspace's tests.
//!
//! `spec/README.md` defines one fixture convention for every area: a manifest per group of cases,
//! five input forms, and the rules a test follows when it loads them. This crate implements that
//! convention once, as a development dependency of every crate whose tests read fixtures, so the
//! manifests stay the single source of truth and no test copies a case.
//!
//! Only tests read files, so this crate is never a normal dependency of a workspace crate.
#![forbid(unsafe_code)]

pub mod bash;
pub mod executable;
pub mod signing;
pub mod words;

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The `spec/` directory of this repository.
///
/// Every workspace crate sits at `crates/<crate>/`, so the tree is two levels above this crate's
/// manifest directory, and the workspace is never published.
pub fn spec_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec")
}

/// A path inside `spec/`, given relative to it, such as `format/frontmatter.schema.json`.
pub fn spec_path(relative: &str) -> PathBuf {
    spec_dir().join(relative)
}

/// Reads and parses a JSON document inside `spec/`, given relative to it.
pub fn spec_json(relative: &str) -> Result<Value, Error> {
    let path = spec_path(relative);
    let bytes = std::fs::read(&path).map_err(|source| Error::Read {
        path: path.clone(),
        source,
    })?;
    serde_json::from_slice(&bytes).map_err(|source| Error::Json { path, source })
}

/// Reads a text file inside `spec/`, given relative to it.
pub fn spec_text(relative: &str) -> Result<String, Error> {
    let path = spec_path(relative);
    std::fs::read_to_string(&path).map_err(|source| Error::Read { path, source })
}

/// The value at an RFC 6901 JSON Pointer inside a spec document.
pub fn pointer<'a>(document: &'a Value, pointer: &str) -> Result<&'a Value, Error> {
    document.pointer(pointer).ok_or_else(|| Error::Pointer {
        pointer: pointer.to_owned(),
    })
}

/// Replaces the value at an RFC 6901 JSON Pointer, the edit form the `policy` and `scheduling`
/// manifests use for `json` bases. The pointer must name an existing location.
pub fn set_pointer(document: &mut Value, pointer: &str, value: Value) -> Result<(), Error> {
    let target = document
        .pointer_mut(pointer)
        .ok_or_else(|| Error::Pointer {
            pointer: pointer.to_owned(),
        })?;
    *target = value;
    Ok(())
}

/// Why a fixture couldn't be loaded or an input couldn't be built. Every variant means the
/// manifest, not the implementation under test, is wrong.
#[derive(Debug)]
pub enum Error {
    /// A file couldn't be read.
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// A file isn't the JSON it should be.
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    /// A manifest has no `cases` array, or an empty one.
    EmptyCorpus { path: PathBuf },
    /// A case lacks its `name`, or a `name` isn't a string.
    UnnamedCase { path: PathBuf, index: usize },
    /// An input isn't one of the five forms `spec/README.md` defines.
    UnknownInputForm { input: Value },
    /// An edit's `replace` string doesn't occur exactly once in the text it applies to.
    EditNotUnique { replace: String, occurrences: usize },
    /// An edit is applied to bytes that aren't UTF-8.
    EditOnBinary,
    /// A generated input's `length` is shorter than its prefix and suffix together.
    GenerateTooShort { length: usize, fixed: usize },
    /// A generated input's `repeat` is empty, so nothing can fill the middle.
    GenerateEmptyRepeat,
    /// A generated input's bytes don't hash to the manifest's `sha256`.
    DigestMismatch { expected: String, actual: String },
    /// A JSON Pointer names nothing in the document.
    Pointer { pointer: String },
    /// A document lacks the passage a test reads, or the passage isn't in the form it should be.
    Passage { path: PathBuf, what: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read { path, source } => write!(f, "cannot read {}: {source}", path.display()),
            Self::Json { path, source } => {
                write!(f, "{} isn't valid JSON: {source}", path.display())
            }
            Self::EmptyCorpus { path } => write!(f, "{} holds no cases", path.display()),
            Self::UnnamedCase { path, index } => {
                write!(f, "case {index} in {} has no name", path.display())
            }
            Self::UnknownInputForm { input } => write!(f, "unknown input form: {input}"),
            Self::EditNotUnique {
                replace,
                occurrences,
            } => write!(f, "edit {replace:?} occurs {occurrences} times, not once"),
            Self::EditOnBinary => write!(f, "an edit applies to bytes that aren't UTF-8"),
            Self::GenerateTooShort { length, fixed } => {
                write!(
                    f,
                    "generated length {length} is below the {fixed} fixed bytes"
                )
            }
            Self::GenerateEmptyRepeat => write!(f, "a generated input has an empty repeat"),
            Self::DigestMismatch { expected, actual } => {
                write!(f, "generated input hashes to {actual}, not {expected}")
            }
            Self::Pointer { pointer } => write!(f, "nothing at JSON Pointer {pointer:?}"),
            Self::Passage { path, what } => write!(f, "{}: {what}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

/// One case of a manifest: its `name`, its `covers`, and the whole case object.
#[derive(Debug, Clone)]
pub struct Case {
    pub name: String,
    pub covers: String,
    pub value: Value,
}

impl Case {
    /// The case's `input`, when it has one.
    pub fn input(&self) -> Option<&Value> {
        self.value.get("input")
    }

    /// The case's `expected`, when it has one.
    pub fn expected(&self) -> Option<&Value> {
        self.value.get("expected")
    }

    /// Any member of the case object, for manifests whose expected outcome is a top-level member.
    pub fn member(&self, key: &str) -> Option<&Value> {
        self.value.get(key)
    }
}

/// One manifest under `spec/<area>/fixtures/<group>.json`, with its cases and the directory its
/// stored files are read from.
#[derive(Debug, Clone)]
pub struct Manifest {
    path: PathBuf,
    dir: PathBuf,
    /// The whole manifest document, for members beside `cases` such as `bases` or `worlds`.
    pub document: Value,
    /// Every case, in manifest order. Never empty.
    pub cases: Vec<Case>,
}

impl Manifest {
    /// Loads `spec/<area>/fixtures/<group>.json`, failing when it is missing or holds no cases.
    pub fn load(area: &str, group: &str) -> Result<Self, Error> {
        let dir = spec_dir().join(area).join("fixtures");
        let path = dir.join(format!("{group}.json"));
        let bytes = std::fs::read(&path).map_err(|source| Error::Read {
            path: path.clone(),
            source,
        })?;
        let document: Value = serde_json::from_slice(&bytes).map_err(|source| Error::Json {
            path: path.clone(),
            source,
        })?;
        let raw_cases = document
            .get("cases")
            .and_then(Value::as_array)
            .filter(|cases| !cases.is_empty())
            .ok_or_else(|| Error::EmptyCorpus { path: path.clone() })?;
        let mut cases = Vec::with_capacity(raw_cases.len());
        for (index, value) in raw_cases.iter().enumerate() {
            let name = value
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::UnnamedCase {
                    path: path.clone(),
                    index,
                })?
                .to_owned();
            let covers = value
                .get("covers")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            cases.push(Case {
                name,
                covers,
                value: value.clone(),
            });
        }
        Ok(Self {
            path,
            dir,
            document,
            cases,
        })
    }

    /// The manifest's path, for messages.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The bytes of a stored file, given as the manifest writes it, such as `files/base.md`.
    pub fn file(&self, relative: &str) -> Result<Vec<u8>, Error> {
        let path = self.dir.join(relative);
        std::fs::read(&path).map_err(|source| Error::Read { path, source })
    }

    /// Builds an input's bytes from any of the five forms `spec/README.md` defines.
    pub fn input_bytes(&self, input: &Value) -> Result<Vec<u8>, Error> {
        if let Some(text) = input.get("text").and_then(Value::as_str) {
            return Ok(text.as_bytes().to_vec());
        }
        if let Some(json) = input.get("json") {
            return serde_json::to_vec(json).map_err(|source| Error::Json {
                path: self.path.clone(),
                source,
            });
        }
        if let Some(file) = input.get("file").and_then(Value::as_str) {
            return self.file(file);
        }
        if let Some(base) = input.get("base").and_then(Value::as_str) {
            let edits = input.get("edits").and_then(Value::as_array);
            return self.apply_edits(self.file(base)?, edits.map_or(&[][..], Vec::as_slice));
        }
        if let Some(generate) = input.get("generate") {
            return self.generate(generate);
        }
        Err(Error::UnknownInputForm {
            input: input.clone(),
        })
    }

    fn apply_edits(&self, bytes: Vec<u8>, edits: &[Value]) -> Result<Vec<u8>, Error> {
        let mut text = String::from_utf8(bytes).map_err(|_| Error::EditOnBinary)?;
        for edit in edits {
            let replace = edit
                .get("replace")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let with = edit.get("with").and_then(Value::as_str).unwrap_or_default();
            let occurrences = text.matches(replace).count();
            if replace.is_empty() || occurrences != 1 {
                return Err(Error::EditNotUnique {
                    replace: replace.to_owned(),
                    occurrences,
                });
            }
            text = text.replacen(replace, with, 1);
        }
        Ok(text.into_bytes())
    }

    fn generate(&self, generate: &Value) -> Result<Vec<u8>, Error> {
        let empty = Value::Object(serde_json::Map::new());
        let prefix = self.input_bytes(generate.get("prefix").unwrap_or(&empty))?;
        let suffix = self.input_bytes(generate.get("suffix").unwrap_or(&empty))?;
        let repeat = generate
            .get("repeat")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .as_bytes();
        if repeat.is_empty() {
            return Err(Error::GenerateEmptyRepeat);
        }
        let length = generate
            .get("length")
            .and_then(Value::as_u64)
            .and_then(|length| usize::try_from(length).ok())
            .unwrap_or_default();
        let fixed = prefix.len() + suffix.len();
        let middle = length
            .checked_sub(fixed)
            .ok_or(Error::GenerateTooShort { length, fixed })?;
        let mut bytes = Vec::with_capacity(length);
        bytes.extend_from_slice(&prefix);
        bytes.extend(repeat.iter().cycle().take(middle));
        bytes.extend_from_slice(&suffix);
        let expected = generate
            .get("sha256")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let actual = sha256_hex(&bytes);
        if actual != expected {
            return Err(Error::DigestMismatch {
                expected: expected.to_owned(),
                actual,
            });
        }
        Ok(bytes)
    }
}

/// The lowercase hexadecimal SHA-256 of some bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// The cases that failed a check, each with its message. Displayed one per line, so a failing test
/// names every case before it fails.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Failures(pub Vec<(String, String)>);

impl fmt::Display for Failures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{} case(s) failed:", self.0.len())?;
        for (name, message) in &self.0 {
            writeln!(f, "  {name}: {message}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Failures {}

/// Runs a check against every case of a manifest and collects the failures instead of stopping at
/// the first, so one run reports every case that disagrees with the implementation.
pub fn check_cases<F>(manifest: &Manifest, mut check: F) -> Result<(), Failures>
where
    F: FnMut(&Case) -> Result<(), String>,
{
    let failures: Vec<(String, String)> = manifest
        .cases
        .iter()
        .filter_map(|case| {
            check(case)
                .err()
                .map(|message| (case.name.clone(), message))
        })
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Failures(failures))
    }
}

/// Deserializes a JSON value into `T` and serializes it again, returning the typed value when the
/// result equals the input. Members a type preserves as absent must stay absent, and members it
/// carries as null must stay null, so a shape that drops or invents a member fails here.
pub fn round_trip<T>(value: &Value) -> Result<T, String>
where
    T: DeserializeOwned + Serialize,
{
    let typed: T = serde_json::from_value(value.clone())
        .map_err(|error| format!("does not deserialize: {error}"))?;
    let again =
        serde_json::to_value(&typed).map_err(|error| format!("does not serialize: {error}"))?;
    if again == *value {
        Ok(typed)
    } else {
        Err(format!(
            "round trip changed the value\n  input:  {value}\n  output: {again}"
        ))
    }
}

/// Deserializes a JSON value into `T` and compares its serialization with an expected value, for
/// manifests whose expected outcome is the input with every default materialized.
pub fn normalizes_to<T>(input: &Value, expected: &Value) -> Result<T, String>
where
    T: DeserializeOwned + Serialize,
{
    let typed: T = serde_json::from_value(input.clone())
        .map_err(|error| format!("does not deserialize: {error}"))?;
    let normalized =
        serde_json::to_value(&typed).map_err(|error| format!("does not serialize: {error}"))?;
    if normalized == *expected {
        Ok(typed)
    } else {
        Err(format!(
            "normalized value differs\n  expected: {expected}\n  actual:   {normalized}"
        ))
    }
}

/// Checks that a code enum's variants are exactly the strings a schema or registry lists.
///
/// `variants` are the serialized forms of every variant, and `listed` is the schema's `enum`
/// array or the registry's values. Both directions are checked, so an enum can neither miss a
/// listed value nor invent one.
pub fn enum_matches(variants: &[String], listed: &Value) -> Result<(), String> {
    let listed: Vec<&str> = listed
        .as_array()
        .ok_or_else(|| format!("expected a JSON array of strings, found {listed}"))?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let missing: Vec<&str> = listed
        .iter()
        .copied()
        .filter(|value| !variants.iter().any(|variant| variant == value))
        .collect();
    let extra: Vec<&str> = variants
        .iter()
        .map(String::as_str)
        .filter(|variant| !listed.contains(variant))
        .collect();
    if missing.is_empty() && extra.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "enum disagrees with the list: missing {missing:?}, extra {extra:?}"
        ))
    }
}

/// The member names a value serializes to, for comparison with a schema's `required` list
/// through [`enum_matches`].
pub fn member_names<T: Serialize>(value: &T) -> Result<Vec<String>, String> {
    let value = serde_json::to_value(value).map_err(|error| error.to_string())?;
    value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .ok_or_else(|| format!("value serializes to {value}, not an object"))
}

/// The serialized string of every variant in `variants`, for [`enum_matches`].
pub fn variant_strings<T: Serialize>(variants: &[T]) -> Result<Vec<String>, String> {
    variants
        .iter()
        .map(|variant| {
            serde_json::to_value(variant)
                .map_err(|error| error.to_string())
                .and_then(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| format!("variant serializes to {value}, not a string"))
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn loads_a_manifest_and_names_its_cases() {
        let manifest = Manifest::load("format", "examples-folder").unwrap();
        assert!(!manifest.cases.is_empty());
        assert!(manifest.cases.iter().all(|case| !case.name.is_empty()));
        assert!(manifest.path().ends_with("examples-folder.json"));
    }

    #[test]
    fn refuses_a_missing_manifest() {
        let error = Manifest::load("format", "does-not-exist").unwrap_err();
        assert!(matches!(error, Error::Read { .. }), "{error}");
    }

    #[test]
    fn refuses_an_empty_corpus() {
        // states.json is a registry with no cases member, so a test that loaded it as a manifest
        // would be testing nothing.
        let error = Manifest::load("scheduling", "../states").unwrap_err();
        assert!(matches!(error, Error::EmptyCorpus { .. }), "{error}");
    }

    #[test]
    fn builds_text_json_and_file_inputs() {
        let manifest = Manifest::load("format", "valid").unwrap();
        assert_eq!(
            manifest.input_bytes(&json!({"text": "a\u{0}b"})).unwrap(),
            b"a\0b"
        );
        assert_eq!(
            manifest
                .input_bytes(&json!({"json": {"b": 1, "a": [true]}}))
                .unwrap(),
            br#"{"a":[true],"b":1}"#
        );
        let file = manifest
            .input_bytes(&json!({"file": "files/base.md"}))
            .unwrap();
        assert_eq!(file, manifest.file("files/base.md").unwrap());
        assert!(file.starts_with(b"---\n"));
    }

    #[test]
    fn applies_edits_that_occur_exactly_once() {
        let manifest = Manifest::load("format", "valid").unwrap();
        let base = String::from_utf8(manifest.file("files/base.md").unwrap()).unwrap();
        let edited = manifest
            .input_bytes(&json!({
                "base": "files/base.md",
                "edits": [{"replace": "risk: low", "with": "risk: confirm"}]
            }))
            .unwrap();
        assert_eq!(
            String::from_utf8(edited).unwrap(),
            base.replacen("risk: low", "risk: confirm", 1)
        );
        let error = manifest
            .input_bytes(&json!({
                "base": "files/base.md",
                "edits": [{"replace": "\n", "with": ""}]
            }))
            .unwrap_err();
        assert!(matches!(error, Error::EditNotUnique { occurrences, .. } if occurrences > 1));
        let error = manifest
            .input_bytes(&json!({
                "base": "files/base.md",
                "edits": [{"replace": "no such text", "with": ""}]
            }))
            .unwrap_err();
        assert!(matches!(error, Error::EditNotUnique { occurrences: 0, .. }));
    }

    #[test]
    fn generates_and_verifies_large_inputs() {
        let manifest = Manifest::load("format", "valid").unwrap();
        let generate = json!({"generate": {
            "prefix": {"text": "a"},
            "repeat": "b",
            "suffix": {"text": "c"},
            "length": 3,
            "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        }});
        assert_eq!(manifest.input_bytes(&generate).unwrap(), b"abc");
        let cut = json!({"generate": {
            "prefix": {"text": "a"},
            "repeat": "xyz",
            "suffix": {"text": "c"},
            "length": 7,
            "sha256": sha256_hex(b"axyzxyc")
        }});
        assert_eq!(manifest.input_bytes(&cut).unwrap(), b"axyzxyc");
        let wrong = json!({"generate": {
            "prefix": {"text": "a"},
            "repeat": "b",
            "suffix": {"text": "c"},
            "length": 3,
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000"
        }});
        assert!(matches!(
            manifest.input_bytes(&wrong).unwrap_err(),
            Error::DigestMismatch { .. }
        ));
        let short = json!({"generate": {
            "prefix": {"text": "abc"},
            "repeat": "b",
            "suffix": {"text": "c"},
            "length": 2,
            "sha256": ""
        }});
        assert!(matches!(
            manifest.input_bytes(&short).unwrap_err(),
            Error::GenerateTooShort { .. }
        ));
    }

    #[test]
    fn refuses_an_unknown_input_form() {
        let manifest = Manifest::load("format", "valid").unwrap();
        let error = manifest.input_bytes(&json!({"bytes": "x"})).unwrap_err();
        assert!(matches!(error, Error::UnknownInputForm { .. }));
    }

    #[test]
    fn hashes_like_the_manifests() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn collects_every_failing_case() {
        let manifest = Manifest::load("format", "examples-folder").unwrap();
        let failures =
            check_cases(&manifest, |case| Err(format!("failed {}", case.name))).unwrap_err();
        assert_eq!(failures.0.len(), manifest.cases.len());
        assert!(failures.to_string().contains("case(s) failed"));
        check_cases(&manifest, |_| Ok(())).unwrap();
    }

    #[test]
    fn round_trip_reports_changed_values() {
        #[derive(Debug, serde::Serialize, serde::Deserialize)]
        struct Lossy {
            kept: u32,
        }
        round_trip::<Lossy>(&json!({"kept": 1})).unwrap();
        let error = round_trip::<Lossy>(&json!({"kept": 1, "dropped": 2})).unwrap_err();
        assert!(error.contains("round trip changed"));
        let error = round_trip::<Lossy>(&json!({"kept": "one"})).unwrap_err();
        assert!(error.contains("does not deserialize"));
    }

    #[test]
    fn normalizes_and_compares() {
        #[derive(Debug, serde::Serialize, serde::Deserialize)]
        struct Defaulted {
            #[serde(default)]
            count: u32,
        }
        normalizes_to::<Defaulted>(&json!({}), &json!({"count": 0})).unwrap();
        assert!(normalizes_to::<Defaulted>(&json!({}), &json!({"count": 1})).is_err());
    }

    #[test]
    fn enum_lists_must_agree_both_ways() {
        let listed = json!(["a", "b"]);
        enum_matches(&["a".to_owned(), "b".to_owned()], &listed).unwrap();
        assert!(enum_matches(&["a".to_owned()], &listed).is_err());
        assert!(enum_matches(&["a".to_owned(), "b".to_owned(), "c".to_owned()], &listed).is_err());
        assert!(enum_matches(&[], &json!("not a list")).is_err());
    }

    #[test]
    fn member_names_lists_an_objects_keys() {
        #[derive(Debug, serde::Serialize)]
        struct Shape {
            b: u32,
            a: u32,
        }
        let mut names = member_names(&Shape { b: 1, a: 2 }).unwrap();
        names.sort();
        assert_eq!(names, ["a", "b"]);
        assert!(member_names(&7).is_err());
    }

    #[test]
    fn pointers_read_and_write() {
        let mut document = json!({"a": {"b": [1, 2]}});
        assert_eq!(pointer(&document, "/a/b/1").unwrap(), &json!(2));
        assert!(pointer(&document, "/a/c").is_err());
        set_pointer(&mut document, "/a/b/0", json!(9)).unwrap();
        assert_eq!(document, json!({"a": {"b": [9, 2]}}));
        assert!(set_pointer(&mut document, "/missing", json!(0)).is_err());
    }
}
