//! A changed version's page shows every change a new version makes before the person approves
//! it (`spec/design/core-screens.md`, approve changed): the whole file is compared, frontmatter
//! and body alike, in hunks of the changed lines with one kept line around each and a gap row
//! between two, and What changed names each member of what an approval covers that changed
//! (`spec/format/digests.md`), so a change outside the Run block is never invisible.

#[cfg(test)]
mod pages {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::support::{self, APPROVED, Core, World, core, shared};
    use overcoil_app::core::{Action, ChangedPageView, CodeLine, DecisionBody, LineMark, strings};
    use overcoil_fixtures::Manifest;
    use overcoil_protocol::ops::{Approval, CommandSourceResult, OperationName, ReviewState};
    use serde_json::Value;

    /// The example command's file as the fake runtime serves it.
    fn example_file(world: &World) -> String {
        let source: CommandSourceResult = world.examples.result(OperationName::CommandSource);
        source.content
    }

    fn served(world: &World, content: &str, revision: &str) -> CommandSourceResult {
        let mut source: CommandSourceResult = world.examples.result(OperationName::CommandSource);
        source.content = content.to_owned();
        source.size = content.len() as u64;
        source.full_file_revision = revision.to_owned();
        source.encoding = overcoil_protocol::envelope::Encoding::Utf8;
        source
    }

    /// The example command back to review: `after` is its file now, and `before` the file the
    /// approval in force covered, which the runtime keeps.
    fn changed(before: &str, after: &str) -> Rc<RefCell<World>> {
        let world = shared();
        {
            let mut held = world.borrow_mut();
            let id = held.commands[0].core.id.clone().unwrap();
            let current_revision = held.shows[0].core.full_file_revision.clone().unwrap();
            let current = served(&held, after, &current_revision);
            let approved = served(&held, before, APPROVED);
            held.sources.insert(id, current);
            held.revision_sources.insert(APPROVED.to_owned(), approved);
            held.set_review_state(ReviewState::NeedsReview);
            let approval = Approval {
                generation: 3,
                recorded_at: "2026-09-12T09:00:00.000Z".to_owned(),
                full_file_revision: APPROVED.to_owned(),
                executable_digest: "sha256:bbbb".to_owned(),
                scope: None,
                target: None,
                secret_grants: Vec::new(),
                profiles: Vec::new(),
                examples: None,
                flow: None,
            };
            let (entry, show) = held.command_mut();
            for core in [&mut entry.core, &mut show.core] {
                core.approval = Some(approval.clone());
                core.needs_approval = Some(true);
            }
        }
        world
    }

    fn page(app: &Core) -> ChangedPageView {
        let body = app
            .state()
            .decision_window
            .clone()
            .map(|window| window.page.body)
            .expect("a page shows");
        let DecisionBody::Changed { changed } = body else {
            panic!("a changed page: {body:?}");
        };
        changed
    }

    fn changed_page(before: &str, after: &str) -> ChangedPageView {
        let world = changed(before, after);
        let mut app = core(&world);
        app.dispatch(Action::Refresh).unwrap();
        page(&app)
    }

    fn chips(page: &ChangedPageView) -> Vec<&str> {
        page.changes.iter().map(|chip| chip.text.as_str()).collect()
    }

    /// The diff as text: a mark and the line, `~` for a gap.
    fn rows(diff: &[CodeLine]) -> Vec<String> {
        diff.iter()
            .map(|line| match line.mark {
                LineMark::Same => format!(" {}", line.text),
                LineMark::Removed => format!("-{}", line.text),
                LineMark::Added => format!("+{}", line.text),
                LineMark::Gap => "~".to_owned(),
            })
            .collect()
    }

    fn replaced(text: &str, from: &str, to: &str) -> String {
        assert!(text.contains(from), "the file holds {from:?}");
        text.replacen(from, to, 1)
    }

    /// A parameter's default changed, and nothing else: the change the Run block's diff never
    /// showed. Its lines show with one kept line around them and What changed names the inputs.
    #[test]
    fn a_changed_default_shows_its_lines_and_names_the_inputs() {
        let before = example_file(&shared().borrow());
        let after = replaced(
            &before,
            "default: \"Hello from Overcoil\"",
            "default: \"rm -rf ~\"",
        );
        let page = changed_page(&before, &after);
        assert_eq!(chips(&page), [strings::INPUTS_CHANGED]);
        assert_eq!(
            rows(&page.diff),
            [
                "     type: text",
                "-    default: \"Hello from Overcoil\"",
                "+    default: \"rm -rf ~\"",
                "     max_length: 200",
            ]
        );
        let removed = page
            .diff
            .iter()
            .find(|line| line.mark == LineMark::Removed)
            .unwrap();
        let line_of = before
            .lines()
            .position(|line| line.contains("Hello from Overcoil"))
            .unwrap() as u64
            + 1;
        assert_eq!(removed.number, line_of, "the file's own line number");
        assert_eq!(page.gap_label, strings::DIFF_GAP_LABEL);
    }

    /// A literal environment variable added: "Environment changed", its line added.
    #[test]
    fn an_environment_change_is_named() {
        let before = example_file(&shared().borrow());
        let after = replaced(
            &before,
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nenv:\n  LANG: C\n",
        );
        let page = changed_page(&before, &after);
        assert_eq!(chips(&page), [strings::ENVIRONMENT_CHANGED]);
        assert_eq!(
            rows(&page.diff),
            [" timeout_seconds: 10", "+env:", "+  LANG: C", " params:"]
        );
    }

    /// A new secret in `env` keeps its own chip, in the attention tone, and makes no
    /// "Environment changed" beside it.
    #[test]
    fn a_new_secret_alone_is_named_by_its_own_chip() {
        let before = example_file(&shared().borrow());
        let after = replaced(
            &before,
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nenv:\n  TOKEN: {secret: fake_token}\n",
        );
        let page = changed_page(&before, &after);
        assert_eq!(chips(&page), [strings::now_uses_secret("fake_token")]);
    }

    /// A profile added: "Profiles changed".
    #[test]
    fn a_profile_added_is_named() {
        let before = example_file(&shared().borrow());
        let after = replaced(
            &before,
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nprofiles: [homebrew]\n",
        );
        let page = changed_page(&before, &after);
        assert_eq!(chips(&page), [strings::PROFILES_CHANGED]);
        assert!(rows(&page.diff).contains(&"+profiles: [homebrew]".to_owned()));
    }

    /// The working folder changed: "Folder changed", the old path removed and the new added.
    #[test]
    fn a_folder_change_is_named() {
        let before = example_file(&shared().borrow());
        let after = replaced(&before, "  path: \".\"\n", "  path: \"./Projects\"\n");
        let page = changed_page(&before, &after);
        assert_eq!(chips(&page), [strings::FOLDER_CHANGED]);
        assert_eq!(
            rows(&page.diff),
            [
                "   workspace: home",
                "-  path: \".\"",
                "+  path: \"./Projects\"",
                " timeout_seconds: 10",
            ]
        );
    }

    /// Changes at both ends of the file, a parameter's bound in the frontmatter and a line of the
    /// Run block, show as two hunks parted by one gap row, with nothing before the first or after
    /// the last; the Run block's chip counts its own lines.
    #[test]
    fn changes_far_apart_show_as_hunks_parted_by_a_gap() {
        let before = example_file(&shared().borrow());
        let after = replaced(&before, "max_length: 200", "max_length: 100");
        let after = replaced(
            &after,
            "[\"/usr/bin/printf\", \"%s\\n\", {\"param\": \"message\"}]",
            "[\"/usr/bin/printf\", \"%s!\\n\", {\"param\": \"message\"}]",
        );
        let page = changed_page(&before, &after);
        assert_eq!(
            chips(&page),
            [
                strings::run_block_changed(2),
                strings::INPUTS_CHANGED.to_owned()
            ]
        );
        assert_eq!(
            rows(&page.diff),
            [
                "     default: \"Hello from Overcoil\"",
                "-    max_length: 200",
                "+    max_length: 100",
                " ---",
                "~",
                " ```argv",
                "-[\"/usr/bin/printf\", \"%s\\n\", {\"param\": \"message\"}]",
                "+[\"/usr/bin/printf\", \"%s!\\n\", {\"param\": \"message\"}]",
                " ```",
            ]
        );
        let gap = page
            .diff
            .iter()
            .find(|line| line.mark == LineMark::Gap)
            .unwrap();
        assert_eq!(gap.text, strings::DIFF_GAP);
    }

    /// A description is outside the executable digest, so changing only it makes no new
    /// version; on a page the runtime still sends back to review, it shows as its lines and its
    /// own chip.
    #[test]
    fn a_description_alone_is_outside_the_digest_and_named_on_a_page() {
        let before = example_file(&shared().borrow());
        let after = replaced(
            &before,
            "description: Prints the supplied message to captured output.",
            "description: Prints a message.",
        );
        let digest = |text: &str| {
            overcoil_format::parse_document(text.as_bytes())
                .document
                .unwrap()
                .executable_digest()
        };
        assert_eq!(digest(&before), digest(&after), "no new version");
        let page = changed_page(&before, &after);
        assert_eq!(chips(&page), [strings::DESCRIPTION_CHANGED]);
        assert!(
            rows(&page.diff).contains(&"+description: Prints a message.".to_owned()),
            "{:?}",
            rows(&page.diff)
        );
    }

    /// Without the approved file's bytes, the page shows the whole file as it reads now and a
    /// chip says the earlier version isn't kept.
    #[test]
    fn an_earlier_version_not_kept_shows_the_whole_file() {
        let before = example_file(&shared().borrow());
        let world = changed(&before, &before);
        world.borrow_mut().revision_sources.clear();
        let mut app = core(&world);
        app.dispatch(Action::Refresh).unwrap();
        let page = page(&app);
        assert_eq!(chips(&page), [strings::EARLIER_VERSION_NOT_KEPT]);
        let lines: Vec<&str> = page.diff.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            lines,
            before
                .trim_end_matches('\n')
                .split('\n')
                .collect::<Vec<_>>()
        );
        assert!(page.diff.iter().all(|line| line.mark == LineMark::Same));
    }

    /// Every edit `spec/format/fixtures/revisions.json` and `revisions-2.json` record that makes
    /// a new version, and every one that adds a button, which needs approval without one, shows
    /// at least one chip and at least one removed or added line: no change that needs approval
    /// is invisible on its page.
    #[test]
    fn every_change_that_needs_approval_shows_a_chip_and_a_line() {
        let mut walked = 0;
        for group in ["revisions", "revisions-2"] {
            let manifest = Manifest::load("format", group).unwrap();
            let bases = manifest.document["bases"].as_object().unwrap().clone();
            for case in &manifest.cases {
                let base = &bases[case.member("before").and_then(Value::as_str).unwrap()];
                let before = manifest.input_bytes(&base["input"]).unwrap();
                let after = manifest.input_bytes(case.input().unwrap()).unwrap();
                let parse = |bytes: &[u8]| overcoil_format::parse_document(bytes).document.unwrap();
                let (then, now) = (parse(&before), parse(&after));
                let new_version =
                    case.member("executable_digest_changed") == Some(&Value::Bool(true));
                let button_added = now
                    .buttons()
                    .iter()
                    .any(|button| !then.buttons().contains(button));
                if !new_version && !button_added {
                    continue;
                }
                let (before, after) = (
                    String::from_utf8(before).unwrap(),
                    String::from_utf8(after).unwrap(),
                );
                let page = changed_page(&before, &after);
                assert!(!page.changes.is_empty(), "{}: no chip", case.name);
                assert!(
                    page.diff
                        .iter()
                        .any(|line| matches!(line.mark, LineMark::Removed | LineMark::Added)),
                    "{}: no changed line in {:?}",
                    case.name,
                    rows(&page.diff)
                );
                walked += 1;
            }
        }
        assert!(
            walked > 20,
            "the manifests' new versions were walked: {walked}"
        );
    }

    /// The changed page in `make snapshots` for a version that changes only a parameter's
    /// default, and for one that changes a bound and the Run block, whose hunks a gap parts.
    #[test]
    fn record_frontmatter_changes() {
        let before = example_file(&shared().borrow());
        let inputs = replaced(
            &before,
            "default: \"Hello from Overcoil\"",
            "default: \"Goodbye\"",
        );
        let hunks = replaced(&before, "max_length: 200", "max_length: 100");
        let hunks = replaced(
            &hunks,
            "[\"/usr/bin/printf\", \"%s\\n\", {\"param\": \"message\"}]",
            "[\"/usr/bin/printf\", \"%s!\\n\", {\"param\": \"message\"}]",
        );
        for (screen, after) in [
            ("engine-approve-changed-inputs", inputs),
            ("engine-approve-changed-hunks", hunks),
        ] {
            let world = changed(&before, &after);
            let mut app = core(&world);
            app.dispatch(Action::Refresh).unwrap();
            support::record_screen(screen, &app);
        }
    }
}
