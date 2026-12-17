//! Every example the authoring guidance shows (`spec/<area>/guidance/*.md`, served by
//! `guidance_get`) is judged by the code that judges an agent's files, so the guidance can't
//! teach a file the runtime refuses: each command file parses with no diagnostic, as creation
//! content when it has no `id`; every flow among them composes with no diagnostic against the
//! others; and every saved example case reads with no diagnostic against the flow it is a case
//! of, its stubs checked against what each child declares.
//!
//! A top-level fenced block of the guidance is an example: `markdown` for a whole command file,
//! `json` for a saved example case of the one flow among them that the line before it names in
//! backticks. Any other kind of block, a `json` block that isn't such a case included, is refused
//! here, so a new kind of example comes with its check.

#[cfg(test)]
mod guidance {
    use std::collections::BTreeSet;
    use std::path::Path;

    use serde_json::Value;

    use overcoil_catalogue::{Composition, Member};
    use overcoil_engine::example::{
        CaseCommand, CaseContext, ChildOutputs, Declarations, StubChild, read,
    };
    use overcoil_fixtures::spec_dir;
    use overcoil_format::v2::Kind;
    use overcoil_format::{
        Document, DocumentCreation, has_id, parse_document, parse_document_creation,
    };

    /// The ID creation content is judged with.
    const PLACEHOLDER_ID: &str = "00000000-0000-4000-8000-000000000000";

    /// One top-level fenced block: the section file it is in, its info string, its content and
    /// the spans in backticks on the line before it.
    struct Example {
        file: String,
        info: String,
        content: String,
        named: Vec<String>,
    }

    /// The spans in backticks on a line, as `tidy-caches` and `flows` in "A case of
    /// `tidy-caches` from the `flows` section:".
    fn code_spans(line: &str) -> Vec<String> {
        line.split('`')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    /// Every guidance section's prose file, `spec/<area>/guidance/<id>.md`, in path order.
    fn section_files() -> Vec<(String, String)> {
        let mut files = Vec::new();
        let mut areas: Vec<_> = std::fs::read_dir(spec_dir())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        areas.sort();
        for area in areas {
            let folder = area.join("guidance");
            if !folder.is_dir() {
                continue;
            }
            let mut sections: Vec<_> = std::fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
                .collect();
            sections.sort();
            for section in sections {
                let name = relative(&section);
                files.push((name, std::fs::read_to_string(&section).unwrap()));
            }
        }
        files
    }

    fn relative(path: &Path) -> String {
        path.strip_prefix(spec_dir())
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    /// The top-level fenced blocks of a Markdown file. A block opens with a line of three or more
    /// backticks and an info string, and closes at the next line of exactly as many backticks, so a
    /// shorter fence inside it, such as a command file's Run block, is its content.
    fn examples(file: &str, text: &str) -> Vec<Example> {
        let mut found = Vec::new();
        let mut open: Option<(String, String, Vec<String>, Vec<&str>)> = None;
        let mut before = "";
        for line in text.lines() {
            match &mut open {
                Some((fence, _, _, content)) => {
                    if line == fence.as_str() {
                        let (_, info, named, content) = open.take().unwrap();
                        found.push(Example {
                            file: file.to_owned(),
                            info,
                            content: content.join("\n") + "\n",
                            named,
                        });
                    } else {
                        content.push(line);
                    }
                }
                None => {
                    let ticks = line.chars().take_while(|c| *c == '`').count();
                    if ticks >= 3 {
                        let fence = "`".repeat(ticks);
                        let info = line[ticks..].trim().to_owned();
                        open = Some((fence, info, code_spans(before), Vec::new()));
                    } else if !line.trim().is_empty() {
                        before = line;
                    }
                }
            }
        }
        assert!(open.is_none(), "{file}: a fenced block is never closed");
        found
    }

    fn all_examples() -> Vec<Example> {
        section_files()
            .iter()
            .flat_map(|(file, text)| examples(file, text))
            .collect()
    }

    /// What a flow's step child declares, as a stub of its run is checked against it.
    fn stub_child(composition: &Composition, id: &str) -> Option<StubChild> {
        let member = composition.resolve(id)?;
        Some(match &member.document {
            Document::V1(_) => StubChild {
                outputs: ChildOutputs::None,
                ready: None,
            },
            Document::V2(command) if command.kind == Kind::Flow => StubChild {
                outputs: match composition.flow_outputs(id) {
                    Some(Some(schema)) => ChildOutputs::Schema(schema),
                    Some(None) => ChildOutputs::None,
                    None => ChildOutputs::Unknown,
                },
                ready: None,
            },
            Document::V2(command) => StubChild {
                outputs: command
                    .frontmatter
                    .outputs
                    .clone()
                    .map_or(ChildOutputs::None, ChildOutputs::Schema),
                ready: command.frontmatter.ready.clone(),
            },
        })
    }

    #[test]
    fn every_block_in_the_guidance_is_an_example_this_test_checks() {
        let found = all_examples();
        for example in &found {
            assert!(
                ["markdown", "json"].contains(&example.info.as_str()),
                "{}: a `{}` block is no example this test checks",
                example.file,
                example.info
            );
        }
        // The parser found what the guidance holds: the version 1 creation example, the version 2
        // files and flows, and a flow case.
        let markdown = found.iter().filter(|e| e.info == "markdown").count();
        assert!(markdown >= 7, "{markdown} command files");
        assert!(found.iter().any(|e| e.info == "json"));
    }

    #[test]
    fn every_command_file_in_the_guidance_parses_with_no_diagnostic() {
        for example in all_examples().iter().filter(|e| e.info == "markdown") {
            let bytes = example.content.as_bytes();
            if has_id(bytes) {
                let parsed = parse_document(bytes);
                assert!(
                    parsed.document.is_some() && parsed.diagnostics.is_empty(),
                    "{}: {:?}",
                    example.file,
                    parsed.diagnostics
                );
            } else {
                match parse_document_creation(bytes, PLACEHOLDER_ID) {
                    DocumentCreation::IdPresent => {
                        panic!("{}: content without an id holds one", example.file)
                    }
                    DocumentCreation::Parsed {
                        parsed,
                        diagnostics,
                        ..
                    } => assert!(
                        parsed.is_valid() && diagnostics.is_empty(),
                        "{}: {:?}",
                        example.file,
                        diagnostics
                    ),
                }
            }
        }
    }

    /// Every command file of the guidance that has an `id`, as the catalogue would hold it.
    fn members() -> Vec<Member> {
        all_examples()
            .iter()
            .filter(|e| e.info == "markdown" && has_id(e.content.as_bytes()))
            .enumerate()
            .map(|(index, example)| Member {
                root: "guidance".to_owned(),
                path: format!("{}/{index}.md", example.file),
                document: parse_document(example.content.as_bytes())
                    .document
                    .unwrap_or_else(|| panic!("{} is invalid", example.file)),
            })
            .collect()
    }

    #[test]
    fn every_flow_in_the_guidance_composes_with_no_diagnostic() {
        let members = members();
        let ids: BTreeSet<&str> = members.iter().map(Member::id).collect();
        assert_eq!(ids.len(), members.len(), "every example has its own ID");
        let names: BTreeSet<&str> = members.iter().map(Member::name).collect();
        assert_eq!(names.len(), members.len(), "every example has its own name");
        let composition = Composition::new(members.clone());
        let mut kinds = BTreeSet::new();
        for member in &members {
            kinds.insert(member.kind().as_str());
            if let Some(flow) = member.flow() {
                assert_eq!(
                    composition.check(flow),
                    Vec::new(),
                    "{} composes",
                    member.name()
                );
            }
        }
        assert_eq!(
            kinds,
            BTreeSet::from(["flow", "service", "work"]),
            "the guidance shows every kind of version 2 file"
        );
    }

    #[test]
    fn every_case_in_the_guidance_reads_with_no_diagnostic() {
        let members = members();
        let composition = Composition::new(members.clone());
        let child = |id: &str| stub_child(&composition, id);
        let mut cases = 0;
        for example in all_examples().iter().filter(|e| e.info == "json") {
            let value: Value = serde_json::from_str(&example.content)
                .unwrap_or_else(|error| panic!("{}: {error}", example.file));
            assert!(
                value.get("overcoil_example").is_some(),
                "{}: a `json` block is a saved example case",
                example.file
            );
            // The flow it is a case of: the one flow example the line before it names.
            let flows: Vec<&Member> = members
                .iter()
                .filter(|member| member.flow().is_some())
                .filter(|member| example.named.iter().any(|name| name == member.name()))
                .collect();
            let [flow] = flows.as_slice() else {
                panic!(
                    "{}: the line before a case names one flow example, not {:?}",
                    example.file, example.named
                );
            };
            let Document::V2(command) = &flow.document else {
                panic!("{} is a version 2 file", flow.name());
            };
            cases += 1;
            let reading = read(
                example.content.as_bytes(),
                &CaseContext {
                    command: CaseCommand {
                        command_id: flow.id(),
                        declarations: Declarations::Version2(command),
                    },
                    holds: &|_, _| false,
                    verifier: &|_| None,
                    child: &child,
                },
            );
            assert!(
                reading.is_valid(),
                "{}: {:?}",
                example.file,
                reading.diagnostics
            );
        }
        assert!(cases > 0, "the guidance shows a flow case");
    }
}
