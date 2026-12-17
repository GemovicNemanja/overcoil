//! The agent CLI recipes and the `check` findings of `spec/environment/`: every case of
//! `spec/environment/fixtures/warnings.json` through the scan, and the registries walked so a
//! recipe can never name a finding, a profile or a flag form the scan doesn't know.

use overcoil_engine::findings::{self, Finding};
use overcoil_engine::recipes::{self, CheckKind, Stream};
use overcoil_engine::{probe, profile};
use overcoil_fixtures::{Manifest, check_cases, spec_json};
use overcoil_format::parse;
use serde_json::{Value, json};

fn as_fixture(finding: &Finding) -> Value {
    json!({
        "code": finding.code,
        "severity": finding.severity.as_str(),
        "field": finding.field,
        "spans": [{"start": finding.span.start, "end": finding.span.end}],
    })
}

/// Every sentence the recipes give, such as a group's `why` or where a CLI finds its
/// instruction files, which a finding's message quotes as the registry writes it.
fn recipe_texts(value: &Value, texts: &mut Vec<String>) {
    match value {
        Value::String(text) if text.contains(' ') => texts.push(text.clone()),
        Value::Object(members) => members
            .values()
            .for_each(|member| recipe_texts(member, texts)),
        Value::Array(items) => items.iter().for_each(|item| recipe_texts(item, texts)),
        _ => {}
    }
}

#[test]
fn every_warnings_case_reports_exactly_its_findings() {
    let manifest = Manifest::load("environment", "warnings").unwrap();
    let mut quoted = Vec::new();
    recipe_texts(&spec_json("environment/recipes.json").unwrap(), &mut quoted);
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let parsed = parse(&bytes);
        if !parsed.diagnostics.is_empty() {
            return Err(format!("format diagnostics {:?}", parsed.diagnostics));
        }
        let command = parsed.command.ok_or("the file is invalid")?;
        let scanned = findings::scan(&bytes, &command).map_err(|e| e.to_string())?;
        // A message's own words set their apostrophes as every sentence for a person does
        // (`spec/environment/checks.md`); the recipe's words it quotes keep the registry's text.
        for finding in &scanned {
            let own = quoted
                .iter()
                .fold(finding.message.clone(), |message, text| {
                    message.replace(text, "")
                });
            if let Some(word) = overcoil_fixtures::words::straight_apostrophe(&own) {
                return Err(format!("{} writes {word}", finding.code));
            }
        }
        let found: Vec<Value> = scanned.iter().map(as_fixture).collect();
        let expected = case.member("findings").ok_or("no findings")?;
        if Value::Array(found.clone()) != *expected {
            return Err(format!("found {found:?}, expected {expected}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_registries_agree_with_each_other_and_with_the_scan() {
    let checks = recipes::checks().unwrap();
    // The codes the scan names in code are the registry's, with its severities.
    for code in [
        findings::ENV_NAME_PROTECTED,
        findings::PROMPTING_FLAG,
        findings::PROFILE_MISSING,
        findings::OUTPUT_UNCAPTURED,
        findings::UNRESTRICTED,
        findings::SECRET_IN_MCP_ARGS,
        findings::SECRET_IN_URL,
        findings::SHELL_UNPINNED,
        findings::NESTING_TOO_DEEP,
    ] {
        let entry = checks.finding(code).unwrap_or_else(|| panic!("{code}"));
        assert_eq!(entry.severity, "warning", "{code}");
        assert_eq!(entry.group, None, "{code}");
    }
    // The two codes a group produces, which the scan also names for its other rules.
    assert_eq!(
        checks
            .for_group("read_only")
            .map(|entry| entry.code.as_str()),
        Some(findings::WRITE_MODE)
    );
    assert_eq!(
        checks
            .for_group("own_configuration")
            .map(|entry| entry.code.as_str()),
        Some(findings::READS_EXTERNAL_FILE)
    );
    // A finding about what an agent may do or read says in the registry that it isn't traced.
    for code in [
        findings::WRITE_MODE,
        findings::UNRESTRICTED,
        findings::READS_EXTERNAL_FILE,
        findings::SECRET_IN_MCP_ARGS,
        findings::SECRET_IN_URL,
        findings::SHELL_UNPINNED,
    ] {
        let entry = checks.finding(code).unwrap_or_else(|| panic!("{code}"));
        assert!(entry.reports.contains("not traced"), "{code}");
    }
    // The note about instruction files says so too, and is the one finding that isn't a warning
    // (checks.md); every severity is one the scan reads.
    let note = checks.finding(findings::INSTRUCTION_FILES).unwrap();
    assert_eq!(note.severity, "note");
    assert_eq!(note.group, None);
    assert!(note.reports.contains("not traced"));
    for entry in &checks.findings {
        let expected = if entry.code == findings::INSTRUCTION_FILES {
            findings::Severity::Note
        } else {
            findings::Severity::Warning
        };
        assert_eq!(entry.severity, expected.as_str(), "{}", entry.code);
    }
    let all = recipes::recipes().unwrap();
    for recipe in all {
        // A variant names a recipe of its own, whose program it shares, and the profile that
        // tells a file's calls of it apart from that recipe's is its own.
        if let Some(base) = &recipe.variant_of {
            let base = recipes::recipe(base).unwrap().unwrap();
            assert_eq!(base.variant_of, None, "{}", recipe.name);
            assert_eq!(recipe.executable, base.executable, "{}", recipe.name);
            assert_ne!(recipe.profile, base.profile, "{}", recipe.name);
        }
        // Recipes that share a program are a recipe and its variants, each with a profile of
        // its own (checks.md, recipes that share a program).
        for other in all
            .iter()
            .filter(|other| other.executable == recipe.executable)
        {
            assert!(
                other.name == recipe.name
                    || other.variant_of.as_ref() == Some(&recipe.name)
                    || recipe.variant_of.as_ref() == Some(&other.name)
                    || other.variant_of.is_some() && other.variant_of == recipe.variant_of,
                "{} and {} share a program",
                recipe.name,
                other.name
            );
            assert!(other.name == recipe.name || other.profile != recipe.profile);
        }
        // An agent shell names a variable, which a profile may set.
        if let Some(shell) = &recipe.agent_shell {
            assert!(
                !shell.why.is_empty()
                    && overcoil_engine::protected::protecting(&shell.variable)
                        .unwrap()
                        .is_none(),
                "{}",
                recipe.name
            );
        }
        // The profile is a shipped preset, so a first grant can store it.
        assert!(
            profile::preset(&recipe.profile).unwrap().is_some(),
            "{} names the profile {}, which no preset ships",
            recipe.name,
            recipe.profile
        );
        // The set of groups is closed by checks.json.
        for group in &recipe.required_flags {
            assert!(
                checks.for_group(&group.id).is_some(),
                "{}: no finding for the group {}",
                recipe.name,
                group.id
            );
            for alternative in &group.any_of {
                assert!(
                    alternative.flag.is_some() != alternative.subcommand.is_some(),
                    "{}: an alternative is a flag or a subcommand",
                    recipe.name
                );
                assert!(alternative.subcommand.is_none() || alternative.values.is_none());
            }
        }
        // Every recipe says how it stays read-only and how it keeps to its own configuration,
        // so neither finding can be missing for a recipe.
        for id in ["non_interactive", "read_only", "own_configuration"] {
            assert!(
                recipe.required_flags.iter().any(|group| group.id == id),
                "{}: no {id} group",
                recipe.name
            );
        }
        // The instruction file names a file and where the CLI looks, which the note's message
        // names, and the flags that turn the reading off are flags.
        assert!(
            !recipe.instruction_files.name.is_empty()
                && !recipe.instruction_files.name.contains('/')
                && !recipe.instruction_files.r#where.is_empty()
                && !recipe.instruction_files.why.is_empty()
                && recipe
                    .instruction_files
                    .off
                    .iter()
                    .all(|alternative| alternative.flag.is_some()
                        && alternative.subcommand.is_none()),
            "{}",
            recipe.name
        );
        // An external-file flag is present whatever its value (checks.md), so it lists none.
        for noted in &recipe.external_file_flags {
            assert_eq!(noted.values, None, "{}: {}", recipe.name, noted.flag);
        }
        // A flag that lifts the agent's guard is never also the way to keep it read-only.
        let read_only = recipe
            .required_flags
            .iter()
            .find(|group| group.id == "read_only")
            .unwrap();
        for noted in recipe
            .unrestricted_flags
            .iter()
            .chain(&recipe.external_file_flags)
        {
            assert!(!noted.why.is_empty(), "{}", recipe.name);
            assert!(
                !read_only.any_of.iter().any(|alternative| {
                    alternative.flag.as_deref() == Some(noted.flag.as_str())
                        && alternative.values == noted.values
                }),
                "{}: {} is both read-only and noted",
                recipe.name,
                noted.flag
            );
        }
        match recipe.output.stream {
            Stream::Stdout => assert_eq!(recipe.output.flag, None, "{}", recipe.name),
            Stream::File => assert!(recipe.output.flag.is_some(), "{}", recipe.name),
        }
        assert!(!recipe.tested_versions.is_empty(), "{}", recipe.name);
        // The probes read one stream, and the sign-in probe is either pointers or patterns.
        let probe = &recipe.sign_in.probe;
        assert_eq!(recipe.version.stream, Stream::Stdout, "{}", recipe.name);
        assert_eq!(probe.stream, Stream::Stdout, "{}", recipe.name);
        assert!(
            probe.signed_in_pointer.is_some() != probe.signed_in_pattern.is_some(),
            "{}",
            recipe.name
        );
        assert!(
            recipe.version.pattern.contains("(?<version>"),
            "{}",
            recipe.name
        );
        // Every pattern compiles, and output that says nothing yields nothing.
        assert_eq!(
            probe::read_version(recipe, b"").unwrap(),
            None,
            "{}",
            recipe.name
        );
        assert!(
            probe::read_sign_in(recipe, b"")
                .unwrap()
                .is_none_or(|signed| !signed.signed_in),
            "{}",
            recipe.name
        );
    }
    // The doctor checks this area names: two passive, two probes.
    let kinds: Vec<(&str, CheckKind)> = checks
        .doctor
        .iter()
        .map(|entry| (entry.check.as_str(), entry.kind))
        .collect();
    assert_eq!(
        kinds
            .iter()
            .filter(|(_, kind)| *kind == CheckKind::Probe)
            .count(),
        2
    );
    assert!(
        checks
            .doctor
            .iter()
            .all(|entry| (entry.kind == CheckKind::Probe) == entry.runs.is_some())
    );
    // The embedded copies are the files under spec/.
    let on_disk = spec_json("environment/recipes.json").unwrap();
    assert_eq!(
        on_disk["recipes"].as_array().unwrap().len(),
        recipes::recipes().unwrap().len()
    );
}

#[test]
fn a_file_the_scan_finds_nothing_in_has_only_not_tripped_it() {
    // A name reached through a variable is not detected (checks.md): no finding appears.
    let bytes = b"---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: confirm\ncwd: /tmp\n---\n\n# T\n\n## Run\n\n```bash\ncli=claude\n\"$cli\"\n```\n";
    let command = parse(bytes).command.unwrap();
    assert_eq!(findings::scan(bytes, &command).unwrap(), Vec::new());
}

/// A bash command file whose Run block is `line`, listing `profile`.
fn bash_file(profile: &str, line: &str) -> Vec<u8> {
    format!(
        "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: confirm\ncwd: /tmp\nprofiles: [{profile}]\n---\n\n# T\n\n## Run\n\n```bash\n{line}\n```\n"
    )
    .into_bytes()
}

/// Running the scan over one line for a recipe, and writing a flag as a script would.
#[cfg(test)]
mod helpers {
    use super::*;

    /// The scan's view of `line` for `recipe`: the instruction-files notes it gives.
    pub fn notes_for(
        recipe: &recipes::Recipe,
        line: &str,
    ) -> (Vec<u8>, Vec<Finding>, Vec<Finding>) {
        let bytes = bash_file(&recipe.profile, line);
        let command = parse(&bytes).command.unwrap();
        let found = findings::scan(&bytes, &command).unwrap();
        let notes = found
            .iter()
            .filter(|finding| finding.code == findings::INSTRUCTION_FILES)
            .cloned()
            .collect();
        (bytes, found, notes)
    }

    /// A flag with its first value, quoted, as a script would write it.
    pub fn written(flag: &str, values: Option<&Vec<String>>) -> String {
        match values.and_then(|values| values.first()) {
            Some(value) => format!("{flag} '{value}'"),
            None => flag.to_owned(),
        }
    }
}

use helpers::{notes_for, written};

#[test]
fn every_recipe_invocation_gets_one_instruction_files_note_unless_a_flag_turns_it_off() {
    for recipe in recipes::recipes().unwrap() {
        let files = &recipe.instruction_files;
        // The program alone: one note at its command word, after its warnings, naming the
        // recipe, the file and where the recipe says the CLI looks.
        let line = format!("{} > o", recipe.executable);
        let (bytes, found, notes) = notes_for(recipe, &line);
        assert_eq!(notes.len(), 1, "{line}: {found:?}");
        let note = &notes[0];
        assert_eq!(note.severity, findings::Severity::Note, "{line}");
        let word = &bytes[note.span.start as usize..note.span.end as usize];
        assert_eq!(word, recipe.executable.as_bytes(), "{line}");
        for part in [&recipe.title, &files.name, &files.r#where] {
            assert!(
                note.message.contains(part.as_str()),
                "{line}: {}",
                note.message
            );
        }
        assert_eq!(found.last(), Some(note), "{line}: the note comes last");
        // Any one flag that turns the reading off removes the note.
        for alternative in &files.off {
            let flag = alternative.flag.as_deref().unwrap();
            let line = format!(
                "{} {} > o",
                recipe.executable,
                written(flag, alternative.values.as_ref())
            );
            let (_, found, notes) = notes_for(recipe, &line);
            assert!(notes.is_empty(), "{line}: {found:?}");
        }
        // With an alternative of every required group, own configuration included, the note
        // stays unless one of those alternatives is also a flag that turns the reading off.
        let mut words: Vec<String> = Vec::new();
        let mut turned_off = false;
        for group in &recipe.required_flags {
            let alternative = &group.any_of[0];
            if let Some(subcommand) = &alternative.subcommand {
                words.insert(0, subcommand.clone());
            }
            if let Some(flag) = &alternative.flag {
                words.push(written(flag, alternative.values.as_ref()));
                let value = alternative
                    .values
                    .as_ref()
                    .and_then(|values| values.first());
                turned_off |= files.off.iter().any(|off| {
                    off.flag.as_ref() == Some(flag)
                        && match (&off.values, value) {
                            (None, _) => true,
                            (Some(values), Some(value)) => values.contains(value),
                            (Some(_), None) => false,
                        }
                });
            }
        }
        let line = format!("{} {} > o", recipe.executable, words.join(" "));
        let (_, found, notes) = notes_for(recipe, &line);
        assert_eq!(notes.len(), usize::from(!turned_off), "{line}: {found:?}");
    }
}
