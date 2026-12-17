//! The `format` area's fixtures through a scan: every valid case of either format version
//! classifies as `valid` with the manifest's revision and digests and the parsed command of its
//! version, every invalid case as `invalid` or `unsupported_version` with the manifest's
//! diagnostics, every examples folder case decides which sibling directories the walk leaves
//! alone, and every composition case checks its flow against the files a scan found with the
//! manifest's diagnostics. Loaded from `spec/`, never copied.

use crate::support;

use std::fs;

use overcoil_catalogue::{Availability, Catalogue, Composition, UnavailableReason, scan};
use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::ops::CatalogueState;
use serde_json::{Value, json};
use support::{Temp, base_command, options, variant};

/// A diagnostic as the manifests state it: without `message`, which tests never compare.
fn without_message(diagnostic: &overcoil_format::Diagnostic) -> Value {
    let mut value = serde_json::to_value(diagnostic).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.remove("message");
    }
    value
}

/// Each group's cases through a scan, as the tests below name them; helpers that unwrap, which
/// clippy allows in a test module and not at the top level of an integration test file.
#[cfg(test)]
mod groups {
    use super::*;

    pub fn valid_cases_scan_as_valid(group: &str, version_2: bool) {
        let manifest = Manifest::load("format", group).unwrap();
        check_cases(&manifest, |case| {
            let temp = Temp::new();
            let root = temp.root("r");
            let bytes = manifest
                .input_bytes(case.input().ok_or("no input")?)
                .map_err(|e| e.to_string())?;
            temp.write(&root.path.join("case.md"), &bytes);
            let found = scan(&[root], &options());
            let [entry] = found.entries.as_slice() else {
                return Err(format!("{} entries", found.entries.len()));
            };
            if entry.state != CatalogueState::Valid {
                return Err(format!("state {:?}", entry.state));
            }
            let revision = case.member("revision").and_then(Value::as_str);
            if entry.full_file_revision.as_deref() != revision {
                return Err(format!("revision {:?}", entry.full_file_revision));
            }
            let digest = case.member("executable_digest").and_then(Value::as_str);
            if entry.executable_digest.as_deref() != digest {
                return Err(format!("digest {:?}", entry.executable_digest));
            }
            let schema = case.member("schema_digest").and_then(Value::as_str);
            if entry.schema_digest.as_deref() != schema {
                return Err(format!("schema digest {:?}", entry.schema_digest));
            }
            let warnings: Vec<Value> = entry.diagnostics.iter().map(without_message).collect();
            let expected = case.member("diagnostics").cloned().unwrap_or(json!([]));
            if Value::Array(warnings.clone()) != expected {
                return Err(format!("diagnostics {warnings:?}, expected {expected}"));
            }
            if entry.id.is_none() || entry.name.is_none() || entry.title.is_none() {
                return Err("a valid entry names its command".to_owned());
            }
            if entry.command.is_some() == version_2 || entry.version_2.is_some() != version_2 {
                return Err("a valid entry carries the command of its own version".to_owned());
            }
            Ok(())
        })
        .unwrap();
    }

    pub fn invalid_cases_scan_as_invalid(group: &str) {
        let manifest = Manifest::load("format", group).unwrap();
        check_cases(&manifest, |case| {
            let temp = Temp::new();
            let root = temp.root("r");
            let bytes = manifest
                .input_bytes(case.input().ok_or("no input")?)
                .map_err(|e| e.to_string())?;
            temp.write(&root.path.join("case.md"), &bytes);
            let found = scan(&[root], &options());
            let [entry] = found.entries.as_slice() else {
                return Err(format!("{} entries", found.entries.len()));
            };
            let expected = case.member("diagnostics").cloned().unwrap_or(json!([]));
            let unsupported = expected.as_array().is_some_and(|list| {
                list.iter()
                    .any(|d| d["code"] == "format_version_unsupported")
            });
            let state = if unsupported {
                CatalogueState::UnsupportedVersion
            } else {
                CatalogueState::Invalid
            };
            if entry.state != state {
                return Err(format!("state {:?}, expected {state:?}", entry.state));
            }
            let revision = case.member("revision").and_then(Value::as_str);
            if entry.full_file_revision.as_deref() != revision {
                return Err(format!("revision {:?}", entry.full_file_revision));
            }
            if entry.executable_digest.is_some() || entry.schema_digest.is_some() {
                return Err("an invalid entry has no digests".to_owned());
            }
            if entry.id.is_some()
                || entry.name.is_some()
                || entry.command.is_some()
                || entry.version_2.is_some()
            {
                return Err("an invalid entry never carries a definition".to_owned());
            }
            let diagnostics: Vec<Value> = entry.diagnostics.iter().map(without_message).collect();
            if Value::Array(diagnostics.clone()) != expected {
                return Err(format!("diagnostics {diagnostics:?}, expected {expected}"));
            }
            Ok(())
        })
        .unwrap();
    }
}

use groups::{invalid_cases_scan_as_invalid, valid_cases_scan_as_valid};

#[test]
fn valid_cases_scan_as_valid_with_the_manifest_digests() {
    for (group, version_2) in [("valid", false), ("valid-2", true)] {
        valid_cases_scan_as_valid(group, version_2);
    }
}

#[test]
fn invalid_cases_scan_as_invalid_with_the_manifest_diagnostics() {
    for group in ["invalid", "invalid-2"] {
        invalid_cases_scan_as_invalid(group);
    }
}

/// Each composition case's files go into one root, the flow under check first, and the
/// composition over what the scan found checks the flow.
#[test]
fn composition_cases_check_the_flow_against_the_scanned_files() {
    let manifest = Manifest::load("format", "composition-2").unwrap();
    check_cases(&manifest, |case| {
        let temp = Temp::new();
        let root = temp.root("r");
        let files = case
            .member("files")
            .and_then(Value::as_array)
            .ok_or("no files")?;
        for (position, file) in files.iter().enumerate() {
            let bytes = manifest.input_bytes(file).map_err(|e| e.to_string())?;
            temp.write(&root.path.join(format!("file-{position:02}.md")), &bytes);
        }
        let found = scan(&[root], &options());
        if found.entries.len() != files.len() {
            return Err(format!("{} entries", found.entries.len()));
        }
        let catalogue = Catalogue {
            roots: found.roots,
            entries: found.entries,
        };
        let composition = Composition::from_catalogue(&catalogue);
        if composition.members().len() != files.len() {
            return Err(format!("{} members", composition.members().len()));
        }
        let flow = composition
            .members()
            .iter()
            .find(|member| member.path == "file-00.md")
            .and_then(|member| member.flow())
            .ok_or("the first file is no flow")?;
        let diagnostics: Vec<Value> = composition
            .check(flow)
            .iter()
            .map(without_message)
            .collect();
        let expected = case.member("diagnostics").cloned().unwrap_or(json!([]));
        if Value::Array(diagnostics.clone()) != expected {
            return Err(format!("diagnostics {diagnostics:?}, expected {expected}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn examples_folders_are_skipped_and_other_names_are_not_command_files() {
    let manifest = Manifest::load("format", "examples-folder").unwrap();
    check_cases(&manifest, |case| {
        let temp = Temp::new();
        let root = temp.root("r");
        let name = case
            .input()
            .and_then(|i| i["text"].as_str())
            .ok_or("no text")?;
        temp.write(&root.path.join(name), &base_command());
        match case.member("folder").and_then(Value::as_str) {
            Some(folder) => {
                // The folder's case holds a command file that must never be catalogued, and
                // a directory of the same name elsewhere is an ordinary directory.
                temp.write(
                    &root.path.join(folder).join("case").join("inner.md"),
                    &variant("0001", "inner"),
                );
                temp.write(
                    &root.path.join("other").join(folder).join("deep.md"),
                    &variant("0002", "deep"),
                );
                let found = scan(&[root], &options());
                let paths: Vec<&str> = found.entries.iter().map(|e| e.path.as_str()).collect();
                let expected = [name, &format!("other/{folder}/deep.md")];
                if paths != expected {
                    return Err(format!("scanned {paths:?}, expected {expected:?}"));
                }
            }
            None => {
                let found = scan(&[root], &options());
                if !found.entries.is_empty() {
                    return Err(format!("{name} was scanned as a command file"));
                }
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_root_that_is_gone_is_reported_unavailable_and_never_dropped() {
    let temp = Temp::new();
    let root = temp.root("r");
    fs::remove_dir_all(&root.path).unwrap();
    let found = scan(std::slice::from_ref(&root), &options());
    assert_eq!(found.roots.len(), 1);
    assert_eq!(
        found.roots[0].availability,
        Availability::Unavailable(UnavailableReason::Missing)
    );
    assert!(found.entries.is_empty());
}
