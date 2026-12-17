//! Composition rules the `format` area's composition fixtures don't pin: resolution among
//! several claimants, cycles and depth at their edges, sub-flows with errors and their outputs
//! type, version 1 children, parameters, sensitivity, deliverables, lists, keys, assertions,
//! services, the flows that use each command, and a long chain of files.

use crate::support;

use overcoil_catalogue::{Catalogue, Composition, MAX_FLOW_DEPTH, Member, scan};
use overcoil_format::{DiagnosticCode, Document, Severity, parse_document};
use support::{Temp, options};

fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// A version 2 work command, with `extra` frontmatter lines such as `params` and `outputs`.
fn work(n: u32, name: &str, extra: &str) -> String {
    format!(
        "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /tmp\n{extra}---\n\n# {name}\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n",
        id(n)
    )
}

/// A version 2 flow with `extra` frontmatter lines and its flow block.
fn flow(n: u32, name: &str, extra: &str, block: &str) -> String {
    format!(
        "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: {name}\nrisk: low\ntimeout_seconds: 600\n{extra}---\n\n# {name}\n\n## Run\n\n```flow\n{block}```\n",
        id(n)
    )
}

/// A version 1 command with one `text` parameter `word` and no default.
fn version_1(n: u32, name: &str) -> String {
    format!(
        "---\novercoil: 1\nid: \"{}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /tmp\nparams:\n  - {{name: word, type: text}}\n---\n\n# {name}\n\n## Run\n\n```argv\n[\"/usr/bin/printf\", \"%s\", {{\"param\": \"word\"}}]\n```\n",
        id(n)
    )
}

#[expect(
    clippy::panic,
    reason = "a test helper names the file a test wrote invalid"
)]
fn member(root: &str, path: &str, text: &str) -> Member {
    let parsed = parse_document(text.as_bytes());
    let Some(document) = parsed.document else {
        panic!("{path} is invalid: {:?}", parsed.diagnostics);
    };
    Member {
        root: root.to_owned(),
        path: path.to_owned(),
        document,
    }
}

fn composition(files: &[&str]) -> Composition {
    Composition::new(
        files
            .iter()
            .enumerate()
            .map(|(position, text)| member("r", &format!("f{position}.md"), text))
            .collect(),
    )
}

/// The codes and fields of the first file's composition diagnostics.
#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when its first file is no flow"
)]
fn check(files: &[&str]) -> Vec<(DiagnosticCode, String)> {
    let composition = composition(files);
    let flow = composition.members()[0]
        .flow()
        .expect("the first file is a flow");
    composition
        .check(flow)
        .into_iter()
        .map(|diagnostic| (diagnostic.code, diagnostic.field.unwrap_or_default()))
        .collect()
}

fn found(code: DiagnosticCode, field: &str) -> (DiagnosticCode, String) {
    (code, field.to_owned())
}

/// A command that reports `word`, a short string, and `count`, an integer.
fn producer(n: u32) -> String {
    work(
        n,
        "producer",
        "outputs:\n  type: object\n  required: [word, count]\n  properties:\n    word: {type: string, maxLength: 64}\n    count: {type: integer, minimum: 0}\n    tags: {type: array, maxItems: 4, items: {type: string, enum: [a, b]}}\n    level: {type: string, enum: [low, high]}\n",
    )
}

/// A command taking one parameter of each kind composition compares.
fn consumer(n: u32) -> String {
    work(
        n,
        "consumer",
        "params:\n  - {name: text, type: text, default: x}\n  - {name: number, type: integer, default: 1}\n  - {name: choice, type: enum, values: [low, high], default: low}\n  - {name: place, type: path, default: /tmp}\n  - {name: secret, type: text, sensitive: true}\n",
    )
}

#[test]
fn a_command_several_files_claim_is_unresolved() {
    let files = [
        flow(
            1,
            "outer",
            "",
            &format!("steps:\n  - {{id: one, command: {{id: \"{}\"}}}}\n", id(2)),
        ),
        work(2, "first", ""),
        work(2, "second", ""),
    ];
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    assert!(composition(&refs).resolve(&id(2)).is_none());
    assert_eq!(
        check(&refs),
        [found(
            DiagnosticCode::ChildUnresolved,
            "/run/steps/0/command/id"
        )]
    );
    // The message tells a conflict from an absence, so it never says to write a command that
    // exists twice.
    let several = messages(&refs);
    assert!(several[0].contains(&id(2)), "{several:?}");
    assert!(several[0].starts_with("Several valid command files claim"));
    let none = messages(&refs[..1]);
    assert!(none[0].contains(&id(2)), "{none:?}");
    assert!(none[0].starts_with("No valid command file claims"));
}

/// The messages of the first file's composition diagnostics.
#[expect(
    clippy::expect_used,
    reason = "a test helper fails the test when its first file is no flow"
)]
fn messages(files: &[&str]) -> Vec<String> {
    let composition = composition(files);
    let flow = composition.members()[0]
        .flow()
        .expect("the first file is a flow");
    composition
        .check(flow)
        .into_iter()
        .map(|diagnostic| diagnostic.message.unwrap_or_default())
        .collect()
}

#[test]
fn a_flow_that_names_itself_is_a_cycle_reported_once() {
    let block = format!(
        "steps:\n  - {{id: a, flow: {{id: \"{0}\"}}}}\n  - {{id: b, flow: {{id: \"{0}\"}}}}\n",
        id(1)
    );
    let own = flow(1, "self", "", &block);
    assert_eq!(
        check(&[&own]),
        [found(DiagnosticCode::FlowCycle, "/run/steps/0/flow/id")]
    );
}

/// A chain of flows `first..=last`, each naming the next and the last naming the command
/// `leaf`.
fn chain(first: u32, last: u32, leaf: u32) -> Vec<String> {
    (first..=last)
        .map(|n| {
            let child = if n == last {
                format!("command: {{id: \"{}\"}}", id(leaf))
            } else {
                format!("flow: {{id: \"{}\"}}", id(n + 1))
            };
            flow(
                n,
                &format!("chain-{n}"),
                "",
                &format!("steps:\n  - {{id: s, {child}}}\n"),
            )
        })
        .collect()
}

#[test]
fn only_the_first_step_too_deep_is_reported() {
    // Flows 10 to 13 make a chain whose head has depth MAX_FLOW_DEPTH.
    let mut files = chain(10, 10 + MAX_FLOW_DEPTH, 99);
    files.push(work(99, "leaf", ""));
    let block = format!(
        "steps:\n  - {{id: a, flow: {{id: \"{0}\"}}, inputs: {{unknown: 1}}}}\n  - {{id: b, flow: {{id: \"{0}\"}}}}\n  - {{id: c, flow: {{id: \"{1}\"}}}}\n",
        id(10),
        id(11)
    );
    let outer = flow(1, "outer", "", &block);
    let mut refs = vec![outer.as_str()];
    refs.extend(files.iter().map(String::as_str));
    // The step at the limit's edge, `c`, is fine; `a` and `b` are too deep, and only `a` is
    // reported, with no check of its inputs.
    assert_eq!(
        check(&refs),
        [found(
            DiagnosticCode::FlowDepthExceeded,
            "/run/steps/0/flow/id"
        )]
    );
}

#[test]
fn a_long_chain_of_files_is_walked_without_deep_recursion() {
    let mut files = chain(1, 3000, 9999);
    files.push(work(9999, "leaf", ""));
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    assert_eq!(
        check(&refs),
        [found(
            DiagnosticCode::FlowDepthExceeded,
            "/run/steps/0/flow/id"
        )]
    );
    // Closing the chain into a loop puts its head on a cycle.
    let last = files.len() - 2;
    files[last] = flow(
        3000,
        "chain-3000",
        "",
        &format!("steps:\n  - {{id: s, flow: {{id: \"{}\"}}}}\n", id(1)),
    );
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    assert_eq!(
        check(&refs),
        [found(DiagnosticCode::FlowCycle, "/run/steps/0/flow/id")]
    );
}

#[test]
fn a_sub_flow_with_errors_keeps_its_parameter_checks_but_no_type_checks() {
    let inner = flow(
        2,
        "inner",
        "params:\n  - {name: count, type: integer}\n",
        &format!("steps:\n  - {{id: s, command: {{id: \"{}\"}}}}\n", id(50)),
    );
    let outer = flow(
        1,
        "outer",
        "",
        &format!(
            "steps:\n  - id: a\n    flow: {{id: \"{}\"}}\n    inputs: {{count: not-a-number, extra: 1}}\n  - id: b\n    when: {{step: a, assert: {{check: exists, path: /anything}}}}\n    command: {{id: \"{}\"}}\n",
            id(2),
            id(3)
        ),
    );
    let leaf = work(3, "leaf", "");
    assert_eq!(
        check(&[&outer, &inner, &leaf]),
        [
            found(DiagnosticCode::ChildConflict, "/run/steps/0/flow"),
            found(DiagnosticCode::BindingUnknown, "/run/steps/0/inputs/extra"),
        ]
    );
    // Its outputs have no known type, and a work command is no flow to have one.
    let composed = composition(&[&outer, &inner, &leaf]);
    assert_eq!(composed.flow_outputs(&id(2)), None);
    assert_eq!(composed.flow_outputs(&id(3)), None);
}

#[test]
fn a_sub_flows_outputs_are_one_required_member_per_output_and_none_without_outputs() {
    let inner = flow(
        2,
        "inner",
        "",
        &format!(
            "steps:\n  - {{id: p, command: {{id: \"{}\"}}}}\noutputs:\n  word: {{from: p, output: /word}}\n",
            id(3)
        ),
    );
    let silent = flow(
        4,
        "silent",
        "",
        &format!("steps:\n  - {{id: p, command: {{id: \"{}\"}}}}\n", id(3)),
    );
    let outer = flow(
        1,
        "outer",
        "params:\n  - {name: key, type: text, sensitive: true}\n",
        &format!(
            "steps:\n  - {{id: a, flow: {{id: \"{inner}\"}}}}\n  - {{id: q, flow: {{id: \"{silent}\"}}}}\n  - id: b\n    when: {{all: [{{step: a, assert: {{check: count, path: \"\", min: 1}}}}, {{step: q, assert: {{check: exists, path: \"\"}}}}]}}\n    command: {{id: \"{consumer}\"}}\n    inputs: {{text: {{from: a, output: /word}}, number: {{from: a, output: /word}}, place: {{from: a, output: /count}}, secret: {{input: key}}}}\n",
            inner = id(2),
            silent = id(4),
            consumer = id(5)
        ),
    );
    assert_eq!(
        check(&[&outer, &inner, &silent, &producer(3), &consumer(5)]),
        [
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/2/when/all/1/assert"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/2/inputs/number"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/2/inputs/place"
            ),
        ]
    );
    let composed = composition(&[&outer, &inner, &silent, &producer(3), &consumer(5)]);
    let outputs = composed
        .flow_outputs(&id(2))
        .flatten()
        .map(|schema| serde_json::to_value(schema).unwrap_or_default());
    assert_eq!(
        outputs.as_ref().and_then(|schema| schema.get("required")),
        Some(&serde_json::json!(["word"]))
    );
    assert_eq!(composed.flow_outputs(&id(4)), Some(None));
}

#[test]
fn a_version_1_child_has_no_outputs_and_its_parameters_bind() {
    let outer = flow(
        1,
        "outer",
        "",
        &format!(
            "steps:\n  - id: a\n    command: {{id: \"{0}\"}}\n    inputs: {{word: hi}}\n  - id: b\n    when: {{step: a, assert: {{check: exists, path: \"\"}}}}\n    command: {{id: \"{0}\"}}\n    inputs: {{word: {{from: a, output: \"\"}}}}\n  - id: c\n    command: {{id: \"{0}\"}}\n",
            id(2)
        ),
    );
    assert_eq!(
        check(&[&outer, &version_1(2, "say")]),
        [
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/1/when/assert"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/1/inputs/word"
            ),
            found(DiagnosticCode::BindingMissing, "/run/steps/2/command"),
        ]
    );
}

#[test]
fn every_missing_parameter_is_reported_at_the_inputs_key() {
    let child = work(
        2,
        "two",
        "params:\n  - {name: a, type: text}\n  - {name: b, type: boolean}\n  - {name: c, type: integer, default: 3}\n",
    );
    let outer = flow(
        1,
        "outer",
        "",
        &format!(
            "steps:\n  - id: s\n    command: {{id: \"{}\"}}\n    inputs: {{c: 4}}\n",
            id(2)
        ),
    );
    let composition = composition(&[&outer, &child]);
    let flow = composition.members()[0].flow().unwrap();
    let diagnostics = composition.check(flow);
    let fields: Vec<(DiagnosticCode, Option<&str>)> = diagnostics
        .iter()
        .map(|d| (d.code, d.field.as_deref()))
        .collect();
    assert_eq!(
        fields,
        [
            (DiagnosticCode::BindingMissing, Some("/run/steps/0/inputs")),
            (DiagnosticCode::BindingMissing, Some("/run/steps/0/inputs")),
        ]
    );
    let inputs_key = outer.find("inputs:").unwrap() as u64;
    assert!(diagnostics.iter().all(|d| d.span.start == inputs_key
        && d.span.end == inputs_key + 6
        && d.severity == Severity::Error));
}

#[test]
fn literals_listed_values_deliverables_and_sensitive_values() {
    let outer = flow(
        1,
        "outer",
        "params:\n  - {name: key, type: text, sensitive: true}\n  - {name: plain, type: text}\n",
        &format!(
            "steps:\n  - {{id: p, command: {{id: \"{p}\"}}}}\n  - id: a\n    command: {{id: \"{c}\"}}\n    inputs:\n      text: \"two\\nlines\"\n      number: 0\n      choice: {{from: p, output: /level}}\n      place: {{from: p, deliverable: report}}\n      secret: {{input: key}}\n  - id: b\n    command: {{id: \"{c}\"}}\n    inputs:\n      text: {{input: key}}\n      choice: {{from: p, deliverable: report}}\n      secret: {{input: plain}}\n  - id: d\n    command: {{id: \"{c}\"}}\n    inputs:\n      choice: {{from: p, output: /word}}\n      secret: {{literal: hidden}}\n",
            p = id(2),
            c = id(3)
        ),
    );
    assert_eq!(
        check(&[&outer, &producer(2), &consumer(3)]),
        [
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/1/inputs/text"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/2/inputs/text"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/2/inputs/choice"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/2/inputs/secret"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/3/inputs/choice"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/3/inputs/secret"
            ),
        ]
    );
}

#[test]
fn lists_keys_and_the_flows_outputs() {
    let child = work(
        2,
        "take",
        "params:\n  - {name: item, type: text, default: x}\n",
    );
    let outer = flow(
        1,
        "outer",
        "params:\n  - {name: one, type: text, default: x}\n  - {name: key, type: integer, sensitive: true}\n",
        &format!(
            "steps:\n  - {{id: p, command: {{id: \"{p}\"}}}}\n  - id: a\n    for_each: {{over: {{input: one}}, as: x, max_items: 2}}\n    command: {{id: \"{c}\"}}\n  - id: b\n    for_each: {{over: {{literal: [{{w: hi}}, {{w: yo}}, {{w: ok}}]}}, as: wb, max_items: 2}}\n    command: {{id: \"{c}\"}}\n    inputs: {{item: {{each: wb, path: /w}}}}\n  - id: c\n    for_each: {{over: {{literal: [{{w: hi}}]}}, as: z, max_items: 2}}\n    command: {{id: \"{c}\"}}\n    inputs: {{item: {{each: z, path: /v}}}}\n  - id: d\n    for_each: {{over: {{input: key}}, as: k, max_items: 2}}\n    command: {{id: \"{c}\"}}\n  - id: e\n    command: {{id: \"{c}\"}}\n    detach: {{dedupe_key: {{literal: true}}, max_live: 1, max_per_day: 1}}\n  - id: f\n    command: {{id: \"{c}\"}}\n    detach: {{dedupe_key: {{from: p, output: /count}}, max_live: 1, max_per_day: 1}}\n  - id: g\n    command: {{id: \"{c}\"}}\n    detach: {{dedupe_key: {{input: key}}, max_live: 1, max_per_day: 1}}\n  - id: h\n    for_each: {{over: {{from: p, output: /tags}}, as: t, max_items: 2}}\n    command: {{id: \"{c}\"}}\n    inputs: {{item: {{each: t, path: \"\"}}}}\noutputs:\n  good: {{from: p, output: /word}}\n  bad: {{from: p, output: /missing}}\n",
            p = id(3),
            c = id(2)
        ),
    );
    assert_eq!(
        check(&[&outer, &child, &producer(3)]),
        [
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/1/for_each/over"
            ),
            found(
                DiagnosticCode::FanOutTooLarge,
                "/run/steps/2/for_each/max_items"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/3/inputs/item"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/4/for_each/over"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/5/detach/dedupe_key"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/7/detach/dedupe_key"
            ),
            found(
                DiagnosticCode::FanOutTooLarge,
                "/run/steps/8/for_each/max_items"
            ),
            found(DiagnosticCode::BindingTypeMismatch, "/run/outputs/bad"),
        ]
    );
}

#[test]
fn each_assertion_check_needs_a_schema_it_suits() {
    let assertion = |check: &str| format!("{{step: p, assert: {check}}}");
    let checks = [
        "{check: count, path: /count, min: 1}",
        "{check: matches, path: /count, pattern: \"[0-9]+\"}",
        "{check: equals, path: /level, value: middle}",
        "{check: contains, path: /tags, value: c}",
        "{check: contains, path: /tags, value: a}",
        "{check: contains, path: /word, value: a}",
        "{check: count, path: /tags, max: 2}",
        "{check: not_equals, path: /count, value: 3}",
    ];
    let mut block = format!("steps:\n  - {{id: p, command: {{id: \"{}\"}}}}\n", id(2));
    for (position, check) in checks.iter().enumerate() {
        block.push_str(&format!(
            "  - id: s{position}\n    needs: [p]\n    when: {}\n    command: {{id: \"{}\"}}\n",
            assertion(check),
            id(3)
        ));
    }
    block.push_str(&format!(
        "  - id: poll\n    command: {{id: \"{}\"}}\n    poll: {{every_seconds: 10, max_seconds: 60, until: {{check: matches, path: /count, pattern: \"1\"}}}}\n",
        id(2)
    ));
    let outer = flow(1, "outer", "", &block);
    assert_eq!(
        check(&[&outer, &producer(2), &work(3, "leaf", "")]),
        [
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/1/when/assert"
            ),
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/2/when/assert"
            ),
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/3/when/assert"
            ),
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/4/when/assert"
            ),
            found(
                DiagnosticCode::AssertionTypeMismatch,
                "/run/steps/9/poll/until"
            ),
        ]
    );
}

#[test]
fn services_bind_like_steps() {
    let service = work(
        3,
        "serve",
        "lifetime: service\ntimeout_seconds: 60\nparams:\n  - {name: port, type: integer}\nready:\n  type: object\n  required: [port]\n  properties:\n    port: {type: integer}\n",
    );
    let user = work(
        4,
        "use",
        "params:\n  - {name: port, type: text, default: x}\n",
    );
    let outer = flow(
        1,
        "outer",
        "",
        &format!(
            "steps:\n  - id: scope\n    services:\n      - id: one\n        command: {{id: \"{service}\", name: serve}}\n        inputs: {{port: 1, other: 2}}\n      - id: two\n        command: {{id: \"{service}\"}}\n      - id: three\n        command: {{id: \"{user}\"}}\n    steps:\n      - id: a\n        command: {{id: \"{user}\"}}\n        inputs: {{port: {{service: one, ready: /port}}}}\n      - id: b\n        command: {{id: \"{user}\"}}\n        inputs: {{port: {{service: one, ready: /host}}}}\n",
            service = id(3),
            user = id(4)
        ),
    );
    assert_eq!(
        check(&[&outer, &service, &user]),
        [
            found(
                DiagnosticCode::BindingUnknown,
                "/run/steps/0/services/0/inputs/other"
            ),
            found(
                DiagnosticCode::BindingMissing,
                "/run/steps/0/services/1/command"
            ),
            found(
                DiagnosticCode::ChildConflict,
                "/run/steps/0/services/2/command"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/0/steps/0/inputs/port"
            ),
            found(
                DiagnosticCode::BindingTypeMismatch,
                "/run/steps/0/steps/1/inputs/port"
            ),
        ]
    );
}

#[test]
fn used_by_lists_the_flows_whose_files_name_a_command() {
    let target = work(
        9,
        "target",
        "lifetime: service\ntimeout_seconds: 60\nready: {type: object}\n",
    );
    let leaf = work(8, "leaf", "");
    let scoped = flow(
        2,
        "scoped",
        "",
        &format!(
            "steps:\n  - id: first\n    command: {{id: \"{leaf}\"}}\n  - id: scope\n    services:\n      - {{id: svc, command: {{id: \"{target}\"}}}}\n    steps:\n      - {{id: inner, command: {{id: \"{leaf}\"}}}}\n",
            leaf = id(8),
            target = id(9)
        ),
    );
    let direct = flow(
        3,
        "direct",
        "",
        &format!(
            "steps:\n  - {{id: one, command: {{id: \"{leaf}\"}}}}\n  - {{id: two, flow: {{id: \"{scoped}\"}}}}\n  - {{id: three, command: {{id: \"{leaf}\"}}}}\n",
            leaf = id(8),
            scoped = id(2)
        ),
    );
    let elsewhere = flow(
        4,
        "aaa-first-by-name",
        "",
        &format!("steps:\n  - {{id: only, command: {{id: \"{}\"}}}}\n", id(8)),
    );
    let composition = Composition::new(vec![
        member("work", "scoped.md", &scoped),
        member("work", "direct.md", &direct),
        member("other", "x.md", &elsewhere),
        member("work", "target.md", &target),
        member("work", "leaf.md", &leaf),
    ]);
    let listed = |command: u32| -> Vec<(String, String, Vec<String>)> {
        composition
            .used_by(&id(command))
            .into_iter()
            .map(|dependent| {
                (
                    dependent.flow.root.clone(),
                    dependent.flow.name().to_owned(),
                    dependent.steps,
                )
            })
            .collect()
    };
    let owned = |root: &str, name: &str, steps: &[&str]| {
        (
            root.to_owned(),
            name.to_owned(),
            steps
                .iter()
                .map(|step| (*step).to_owned())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        listed(8),
        [
            owned("other", "aaa-first-by-name", &["only"]),
            owned("work", "direct", &["one", "three"]),
            owned("work", "scoped", &["first", "inner"]),
        ]
    );
    // A service counts, and a flow that reaches the command through a sub-flow doesn't.
    assert_eq!(listed(9), [owned("work", "scoped", &["svc"])]);
    assert_eq!(listed(2), [owned("work", "direct", &["two"])]);
    assert!(listed(3).is_empty());
}

#[test]
fn the_catalogue_composes_valid_files_of_both_versions_only() {
    let temp = Temp::new();
    let root = temp.root("r");
    let outer = flow(
        1,
        "outer",
        "",
        &format!(
            "steps:\n  - {{id: a, command: {{id: \"{}\"}}, inputs: {{word: hi}}}}\n",
            id(2)
        ),
    );
    temp.write(&root.path.join("outer.md"), outer.as_bytes());
    temp.write(&root.path.join("say.md"), version_1(2, "say").as_bytes());
    // An invalid flow that names the same command is neither a member nor a dependent.
    temp.write(
        &root.path.join("broken.md"),
        outer
            .replace("name: outer", "name: Outer")
            .replace(&id(1), &id(3))
            .as_bytes(),
    );
    let found = scan(&[root], &options());
    let catalogue = Catalogue {
        roots: found.roots,
        entries: found.entries,
    };
    let composition = Composition::from_catalogue(&catalogue);
    let paths: Vec<&str> = composition
        .members()
        .iter()
        .map(|m| m.path.as_str())
        .collect();
    assert_eq!(paths, ["outer.md", "say.md"]);
    assert!(matches!(
        composition.resolve(&id(2)).map(|m| &m.document),
        Some(Document::V1(_))
    ));
    let outer = composition.resolve(&id(1)).and_then(Member::flow).unwrap();
    assert!(composition.check(outer).is_empty());
    let users: Vec<&str> = composition
        .used_by(&id(2))
        .iter()
        .map(|dependent| dependent.flow.path.as_str())
        .collect();
    assert_eq!(users, ["outer.md"]);
}

#[test]
fn a_member_reads_its_kind_risk_and_parameters_whatever_its_version() {
    let old = member("r", "old.md", &version_1(1, "old"));
    assert_eq!(old.kind(), overcoil_format::v2::Kind::Work);
    assert_eq!(old.risk(), overcoil_format::Risk::Low);
    let params = old.params();
    assert_eq!(params.len(), 1);
    assert_eq!(params[0].name(), "word");
    let flow = member(
        "r",
        "flow.md",
        &flow(
            2,
            "flow",
            "params:\n  - {name: day, type: text, default: monday}\n",
            &format!(
                "steps:\n  - {{id: first, command: {{id: \"{}\"}}}}\n",
                id(1)
            ),
        )
        .replace("risk: low", "risk: confirm"),
    );
    assert_eq!(flow.kind(), overcoil_format::v2::Kind::Flow);
    assert_eq!(flow.risk(), overcoil_format::Risk::Confirm);
    let names: Vec<String> = flow
        .params()
        .iter()
        .map(|param| param.name().to_owned())
        .collect();
    assert_eq!(names, ["day"]);
}

/// Each source a step binds or fans out over is typed as composition reads it, by its field: an
/// output at its pointer, an item of a literal list of strings or integers as the schema listing
/// its values once each and of booleans as a boolean, a deliverable as a string, a flow input as
/// its declaration, a lease by its range, a collection as a list bounded by its fan-out, and a
/// literal list, a read of an unresolved step or an item of a list of several types as
/// nothing.
#[test]
fn each_source_is_typed_as_composition_reads_it() {
    let outer = flow(
        1,
        "outer",
        "params:\n  - {name: tags, type: json, default: [], schema: {type: array, maxItems: 3, items: {type: string}}}\n",
        &format!(
            "steps:\n  - id: p\n    command: {{id: \"{p}\"}}\n  - id: q\n    for_each: {{over: {{literal: [ab, cd, ab]}}, as: item, max_items: 3}}\n    command: {{id: \"{p}\"}}\n  - id: a\n    command: {{id: \"{c}\"}}\n    inputs:\n      text: {{from: p, output: /word}}\n      place: {{from: p, deliverable: report}}\n  - id: u\n    command: {{id: \"{u}\"}}\n  - id: b\n    for_each: {{over: {{input: tags}}, as: tag, max_items: 3}}\n    command: {{id: \"{c}\"}}\n    inputs:\n      text: {{from: u, output: /word}}\n      choice: {{each: tag, path: \"\"}}\n  - id: s\n    for_each: {{over: {{literal: [1, 2]}}, as: num, max_items: 2}}\n    leases: {{port: {{range: [5000, 5009]}}}}\n    steps:\n      - id: inner\n        command: {{id: \"{c}\"}}\n        inputs:\n          number: {{lease: port}}\n          text: {{from: q, collect: /word}}\n          choice: {{each: num, path: \"\"}}\n  - id: t\n    for_each: {{over: {{literal: [ab, cd, ab]}}, as: word, max_items: 3}}\n    command: {{id: \"{c}\"}}\n    inputs: {{text: {{each: word, path: \"\"}}}}\n  - id: f\n    for_each: {{over: {{literal: [true, false, true]}}, as: flag, max_items: 3}}\n    command: {{id: \"{c}\"}}\n    inputs: {{text: {{each: flag, path: \"\"}}}}\n  - id: m\n    for_each: {{over: {{literal: [1, ab]}}, as: mixed, max_items: 2}}\n    command: {{id: \"{c}\"}}\n    inputs: {{text: {{each: mixed, path: \"\"}}}}\n",
            p = id(2),
            c = id(3),
            u = id(9),
        ),
    );
    let composed = composition(&[&outer, &producer(2), &consumer(3)]);
    let flow = composed.members()[0].flow().unwrap();
    let schemas = composed.source_schemas(flow);
    let schema = |field: &str| {
        schemas
            .get(field)
            .unwrap_or_else(|| panic!("no source at {field}: {schemas:?}"))
            .as_ref()
            .map(|schema| serde_json::to_value(schema).unwrap())
    };
    assert_eq!(
        schema("/run/steps/2/inputs/text"),
        Some(serde_json::json!({"type": "string", "maxLength": 64}))
    );
    assert_eq!(
        schema("/run/steps/2/inputs/place"),
        Some(serde_json::json!({"type": "string"}))
    );
    assert_eq!(schema("/run/steps/1/for_each/over"), None);
    assert_eq!(
        schema("/run/steps/4/for_each/over"),
        Some(serde_json::json!({"type": "array", "maxItems": 3, "items": {"type": "string"}}))
    );
    assert_eq!(schema("/run/steps/4/inputs/text"), None);
    assert_eq!(
        schema("/run/steps/4/inputs/choice"),
        Some(serde_json::json!({"type": "string"}))
    );
    assert_eq!(
        schema("/run/steps/5/steps/0/inputs/number"),
        Some(serde_json::json!({"type": "integer", "minimum": 5000, "maximum": 5009}))
    );
    assert_eq!(
        schema("/run/steps/5/steps/0/inputs/text"),
        Some(
            serde_json::json!({"type": "array", "maxItems": 3, "items": {"type": "string", "maxLength": 64}})
        )
    );
    assert_eq!(
        schema("/run/steps/5/steps/0/inputs/choice"),
        Some(serde_json::json!({"type": "integer", "enum": [1, 2]}))
    );
    assert_eq!(schema("/run/steps/5/for_each/over"), None);
    assert_eq!(
        schema("/run/steps/6/inputs/text"),
        Some(serde_json::json!({"type": "string", "enum": ["ab", "cd"]})),
        "a list of strings is listed once each, in order"
    );
    assert_eq!(
        schema("/run/steps/7/inputs/text"),
        Some(serde_json::json!({"type": "boolean"}))
    );
    assert_eq!(
        schema("/run/steps/8/inputs/text"),
        None,
        "values of several types share no one schema"
    );
    assert_eq!(schemas.len(), 16, "{schemas:?}");
}
