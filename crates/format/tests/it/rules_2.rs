//! The version 2 rules no conformance case pins: every bound of `frontmatter-2.schema.json`,
//! `$defs/value_schema` and `flow.schema.json` one step inside and one step outside, the runner
//! rules for each kind, the members that go together, each reference rule of
//! `spec/format/flows.md` at its boundary, and which values a parameter declaration accepts.

use overcoil_format::v2::{Parameter, ValueSchema};
use overcoil_format::{DiagnosticCode, parse_document};
use serde_json::{Value, json};

/// A command ID the blocks name; composition, which would resolve it, isn't this crate's.
const CHILD: &str = "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102";

/// A version 2 work command with `extra` frontmatter lines and a `bash` block.
fn work(extra: &str) -> String {
    format!(
        "---\novercoil: 2\nid: \"5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d\"\nname: w\ntitle: W\nrisk: low\ncwd: /tmp\n{extra}---\n\n## Run\n\n```bash\ntrue\n```\n"
    )
}

/// A version 2 service with `extra` frontmatter lines.
fn service(extra: &str) -> String {
    work(&format!(
        "lifetime: service\ntimeout_seconds: 600\nready: {{type: object}}\n{extra}"
    ))
}

/// A version 2 flow with `extra` frontmatter lines and `block` as its flow block.
fn flow(extra: &str, block: &str) -> String {
    format!(
        "---\novercoil: 2\nid: \"ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2b3\"\nname: f\ntitle: F\nrisk: low\ntimeout_seconds: 600\nparams:\n  - {{name: word, type: text}}\n{extra}---\n\n## Run\n\n```flow\n{block}```\n"
    )
}

/// A flow block of one call step `a` with `extra` members, then `rest`.
fn one(extra: &str, rest: &str) -> String {
    flow(
        "",
        &format!("steps:\n  - {{id: a, command: {{id: \"{CHILD}\"}}{extra}}}\n{rest}"),
    )
}

/// A flow block of a call step `a`, then a call step `b` with `extra` members, then `rest`.
fn two(extra: &str, rest: &str) -> String {
    flow(
        "",
        &format!(
            "steps:\n  - {{id: a, command: {{id: \"{CHILD}\"}}}}\n  - {{id: b, command: {{id: \"{CHILD}\"}}{extra}}}\n{rest}"
        ),
    )
}

/// A list of `n` distinct items written by `item`.
fn list(n: usize, item: impl Fn(usize) -> String) -> String {
    (0..n).map(item).collect::<Vec<_>>().join(", ")
}

/// Each diagnostic's code and field.
fn codes(text: &str) -> Vec<(DiagnosticCode, String)> {
    parse_document(text.as_bytes())
        .diagnostics
        .into_iter()
        .map(|d| (d.code, d.field.unwrap_or_default()))
        .collect()
}

fn accepted(texts: &[String]) {
    for text in texts {
        assert_eq!(codes(text), vec![], "{text}");
    }
}

fn rejected(cases: &[(String, &[(DiagnosticCode, &str)])]) {
    for (text, expected) in cases {
        let expected: Vec<(DiagnosticCode, String)> = expected
            .iter()
            .map(|(code, field)| (*code, (*field).to_owned()))
            .collect();
        assert_eq!(codes(text), expected, "{text}");
    }
}

#[test]
fn the_version_2_frontmatter_bounds_hold_at_their_edges() {
    use DiagnosticCode::*;
    let names = |n: usize| list(n, |i| format!("r{i}"));
    accepted(&[
        work(&format!("exclusive: [{}]\n", names(8))),
        work(&format!("exclusive: [a{}]\n", "b".repeat(31))),
        work("timeout_seconds: 3600\neffects: external\nlifetime: run\n"),
        service("ready_timeout_seconds: 1800\n"),
        service("stop_grace_seconds: 2\n"),
        service("stop_grace_seconds: 60\n"),
        work("timeout_seconds: 1\n"),
        flow(
            "max_parallel: 8\n",
            "steps:\n  - {id: a, command: {id: \"9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102\"}}\n",
        ),
        flow(
            "",
            "steps:\n  - {id: a, command: {id: \"9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102\"}}\n",
        )
        .replace("timeout_seconds: 600", "timeout_seconds: 86400"),
        work(&format!(
            "params:\n  - name: p\n    type: path\n    within: [{}]\n",
            list(16, |i| format!("/r{i}"))
        )),
        work("params:\n  - {name: p, type: path, within: [{workspace: home, path: \".\"}]}\n"),
        work("params:\n  - {name: dry_run, type: boolean}\n"),
        work(
            "params:\n  - {name: j, type: json, sensitive: false, schema: {type: object}, default: {a: [1, x, true]}}\n",
        ),
    ]);
    rejected(&[
        (
            work(&format!("exclusive: [{}]\n", names(9))),
            &[(ItemCount, "/exclusive")],
        ),
        (
            work(&format!("exclusive: [a{}]\n", "b".repeat(32))),
            &[(ValueFormat, "/exclusive/0")],
        ),
        (
            work("exclusive: [Disk]\n"),
            &[(ValueFormat, "/exclusive/0")],
        ),
        (
            work("exclusive: [a, a]\n"),
            &[(ListDuplicate, "/exclusive/1")],
        ),
        (
            work("effects: sometimes\n"),
            &[(ValueNotAllowed, "/effects")],
        ),
        (
            work("lifetime: forever\n"),
            &[(ValueNotAllowed, "/lifetime")],
        ),
        (
            service("ready_timeout_seconds: 1801\n"),
            &[(ValueRange, "/ready_timeout_seconds")],
        ),
        (
            service("stop_grace_seconds: 1\n"),
            &[(ValueRange, "/stop_grace_seconds")],
        ),
        (
            service("stop_grace_seconds: 61\n"),
            &[(ValueRange, "/stop_grace_seconds")],
        ),
        (
            service("").replace("timeout_seconds: 600", "timeout_seconds: 86401"),
            &[(ValueRange, "/timeout_seconds")],
        ),
        (
            work("timeout_seconds: 0\n"),
            &[(ValueRange, "/timeout_seconds")],
        ),
        (
            flow(
                "max_parallel: 9\n",
                "steps:\n  - {id: a, command: {id: \"9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102\"}}\n",
            ),
            &[(ValueRange, "/max_parallel")],
        ),
        (
            work(&format!(
                "params:\n  - name: p\n    type: path\n    within: [{}]\n",
                list(17, |i| format!("/r{i}"))
            )),
            &[(ItemCount, "/params/0/within")],
        ),
        (
            work("params:\n  - {name: p, type: path, within: []}\n"),
            &[(ItemCount, "/params/0/within")],
        ),
        (
            work("params:\n  - {name: p, type: text, within: [/tmp]}\n"),
            &[(FieldUnknown, "/params/0/within")],
        ),
        (
            work("params:\n  - {name: flow_dir, type: text}\n"),
            &[(ValueNotAllowed, "/params/0/name")],
        ),
        (
            work("params:\n  - {name: j, type: json, schema: {type: string}, default: null}\n"),
            &[(ParamDefaultInvalid, "/params/0/default")],
        ),
        (
            work("params:\n  - {name: j, type: json, schema: {type: object}, default: {a: 1.5}}\n"),
            &[(ParamDefaultInvalid, "/params/0/default")],
        ),
        (
            work("params:\n  - {name: j, type: json, schema: {type: string}, schema_: 1}\n"),
            &[(FieldUnknown, "/params/0/schema_")],
        ),
        // A schema with an error doesn't judge the default.
        (
            work(
                "params:\n  - {name: j, type: json, schema: {type: array, items: {type: string}}, default: 1}\n",
            ),
            &[(FieldMissing, "/params/0/schema/maxItems")],
        ),
        (
            work("params:\n  - {name: j, type: json, schema: {type: string}, min_length: 1}\n"),
            &[(FieldUnknown, "/params/0/min_length")],
        ),
    ]);
    // Version 1 keeps its own reserved names and its own bound on `timeout_seconds`.
    let version_1 =
        work("params:\n  - {name: input_dir, type: text}\n  - {name: dry_run, type: text}\n")
            .replace("overcoil: 2", "overcoil: 1");
    assert_eq!(codes(&version_1), vec![]);
    let version_1 = work("timeout_seconds: 3601\noutputs: {type: object}\n")
        .replace("overcoil: 2", "overcoil: 1");
    assert_eq!(
        codes(&version_1),
        vec![
            (ValueRange, "/timeout_seconds".to_owned()),
            (FieldUnknown, "/outputs".to_owned()),
        ]
    );
}

#[test]
fn each_kind_refuses_and_requires_its_own_members() {
    use DiagnosticCode::*;
    let step = format!("steps:\n  - {{id: a, command: {{id: \"{CHILD}\"}}}}\n");
    for member in [
        "env: {}",
        "profiles: []",
        "success_exit_codes: [0]",
        "lifetime: run",
        "exclusive: []",
        "effects: none",
        "ready_timeout_seconds: 5",
        "stop_grace_seconds: 30",
        "outputs: {type: object}",
    ] {
        let key = member.split(':').next().unwrap();
        assert_eq!(
            codes(&flow(&format!("{member}\n"), &step)),
            vec![(MemberConflict, format!("/{key}"))],
            "{member}"
        );
    }
    rejected(&[
        (
            work("ready_timeout_seconds: 5\n"),
            &[(MemberConflict, "/ready_timeout_seconds")],
        ),
        (
            work("stop_grace_seconds: 30\n"),
            &[(MemberConflict, "/stop_grace_seconds")],
        ),
        (
            service("max_parallel: 2\n"),
            &[(MemberConflict, "/max_parallel")],
        ),
        (
            service("").replace("cwd: /tmp\n", ""),
            &[(FieldMissing, "/cwd")],
        ),
        (
            service("").replace("timeout_seconds: 600\n", ""),
            &[(FieldMissing, "/timeout_seconds")],
        ),
        // A flow can't be a service: `lifetime` is refused, and the schema's own rule for a
        // service still asks for `ready`.
        (
            flow("lifetime: service\n", &step),
            &[(FieldMissing, "/ready"), (MemberConflict, "/lifetime")],
        ),
        // A near miss of a member is where the fix is, so no missing member is reported beside
        // it, while a property the format ignores changes nothing.
        (
            work("cwdd: /tmp\n").replace("cwd: /tmp\n", ""),
            &[(FieldUnknown, "/cwdd")],
        ),
        (
            work("created: 2026-12-17\n").replace("cwd: /tmp\n", ""),
            &[(FieldMissing, "/cwd"), (FieldIgnored, "/created")],
        ),
        (
            service("timeout_secnds: 5\n").replace("timeout_seconds: 600\n", ""),
            &[(FieldUnknown, "/timeout_secnds")],
        ),
        // `timout` is more than two edits from `timeout_seconds`, so it's ignored, and the
        // member a service requires is still reported missing.
        (
            service("timout: 5\n").replace("timeout_seconds: 600\n", ""),
            &[
                (FieldMissing, "/timeout_seconds"),
                (FieldIgnored, "/timout"),
            ],
        ),
    ]);
    // `exclusive` is a work command's alone: a service's message says what to write instead.
    accepted(&[work("exclusive: [harness]\n")]);
    let refused = parse_document(service("exclusive: [harness]\n").as_bytes()).diagnostics;
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].code, MemberConflict);
    let message = refused[0].message.as_deref().unwrap_or_default();
    assert!(
        message.contains("lease") && message.contains("steps"),
        "{message}"
    );
    // The rules need the kind, which a Run block with an unsupported info string doesn't give.
    let unknown_kind = work("max_parallel: 2\n").replace("```bash", "```sh");
    assert_eq!(
        codes(&unknown_kind),
        vec![(RunRunnerUnsupported, String::new())]
    );
}

#[test]
fn the_value_schema_bounds_and_rules_hold_at_their_edges() {
    use DiagnosticCode::*;
    let outputs = |schema: &str| {
        work(&format!(
            "outputs:\n  type: object\n  properties:\n    v: {schema}\n"
        ))
    };
    let strings = |n: usize| list(n, |i| format!("s{i}"));
    let members = |n: usize| list(n, |i| format!("m{i}: {{type: boolean}}"));
    accepted(&[
        outputs(&format!("{{type: string, enum: [{}]}}", strings(64))),
        outputs(&format!(
            "{{type: string, enum: [\"{}\"]}}",
            "x".repeat(4096)
        )),
        outputs("{type: string, minLength: 0, maxLength: 1048576}"),
        outputs(&format!(
            "{{type: string, pattern: \"{}\"}}",
            "a".repeat(256)
        )),
        outputs("{type: integer, minimum: -5, maximum: -5, enum: [-5]}"),
        outputs("{type: array, minItems: 1000, maxItems: 1000, items: {type: boolean}}"),
        outputs(&format!(
            "{{type: object, properties: {{{}}}}}",
            members(64)
        )),
        outputs(&format!(
            "{{type: object, properties: {{{}: {{type: boolean}}}}, required: [{0}]}}",
            "A_-9".repeat(16)
        )),
        outputs("{type: object, properties: {}, required: []}"),
        outputs("{type: boolean}"),
    ]);
    rejected(&[
        (
            outputs(&format!("{{type: string, enum: [{}]}}", strings(65))),
            &[(ItemCount, "/outputs/properties/v/enum")],
        ),
        (
            outputs("{type: string, enum: []}"),
            &[(ItemCount, "/outputs/properties/v/enum")],
        ),
        (
            outputs("{type: string, enum: [a, a]}"),
            &[(ListDuplicate, "/outputs/properties/v/enum/1")],
        ),
        (
            outputs(&format!(
                "{{type: string, enum: [\"{}\"]}}",
                "x".repeat(4097)
            )),
            &[(ValueLength, "/outputs/properties/v/enum/0")],
        ),
        (
            outputs("{type: string, maxLength: 1048577}"),
            &[(ValueRange, "/outputs/properties/v/maxLength")],
        ),
        (
            outputs("{type: string, minLength: -1}"),
            &[(ValueRange, "/outputs/properties/v/minLength")],
        ),
        (
            outputs("{type: string, pattern: \"\"}"),
            &[(ValueLength, "/outputs/properties/v/pattern")],
        ),
        (
            outputs(&format!(
                "{{type: string, pattern: \"{}\"}}",
                "a".repeat(257)
            )),
            &[(ValueLength, "/outputs/properties/v/pattern")],
        ),
        (
            outputs("{type: string, pattern: \"[a-z]\", enum: [A]}"),
            &[(SchemaConflict, "/outputs/properties/v/enum/0")],
        ),
        (
            outputs("{type: integer, minimum: 2, maximum: 1}"),
            &[(SchemaConflict, "/outputs/properties/v/minimum")],
        ),
        (
            outputs("{type: integer, maximum: 1, enum: [2]}"),
            &[(SchemaConflict, "/outputs/properties/v/enum/0")],
        ),
        (
            outputs("{type: integer, enum: [a]}"),
            &[(FieldType, "/outputs/properties/v/enum/0")],
        ),
        (
            outputs("{type: array, maxItems: 1001, items: {type: boolean}}"),
            &[(ValueRange, "/outputs/properties/v/maxItems")],
        ),
        (
            outputs("{type: array, minItems: 2, maxItems: 1, items: {type: boolean}}"),
            &[(SchemaConflict, "/outputs/properties/v/minItems")],
        ),
        (
            outputs("{type: array, maxItems: 1, items: {type: nothing}}"),
            &[(ValueNotAllowed, "/outputs/properties/v/items/type")],
        ),
        (
            outputs("{type: array, maxItems: 1, items: {maxItems: 1}}"),
            &[(FieldMissing, "/outputs/properties/v/items/type")],
        ),
        (
            outputs("{type: array, maxItems: 1, items: [boolean]}"),
            &[(FieldType, "/outputs/properties/v/items")],
        ),
        (
            outputs(&format!(
                "{{type: object, properties: {{{}}}}}",
                members(65)
            )),
            &[(ItemCount, "/outputs/properties/v/properties")],
        ),
        (
            outputs("{type: object, properties: {\"a b\": {type: boolean}}}"),
            &[(ValueFormat, "/outputs/properties/v/properties/a b")],
        ),
        (
            outputs(&format!(
                "{{type: object, properties: {{{}: {{type: boolean}}}}}}",
                "a".repeat(65)
            )),
            &[(
                ValueFormat,
                &format!("/outputs/properties/v/properties/{}", "a".repeat(65)),
            )],
        ),
        (
            outputs("{type: object, required: [a]}"),
            &[(SchemaConflict, "/outputs/properties/v/required/0")],
        ),
        (
            outputs("{type: object, properties: {a: {type: boolean}}, required: [a, a]}"),
            &[(ListDuplicate, "/outputs/properties/v/required/1")],
        ),
        (
            outputs("{type: object, required: [\"a b\"]}"),
            &[(ValueFormat, "/outputs/properties/v/required/0")],
        ),
        (
            outputs("{type: boolean, enum: [true]}"),
            &[(FieldUnknown, "/outputs/properties/v/enum")],
        ),
        (
            outputs("{type: 1}"),
            &[(FieldType, "/outputs/properties/v/type")],
        ),
        (
            outputs("{type: [string]}"),
            &[(FieldType, "/outputs/properties/v/type")],
        ),
        (outputs("string"), &[(FieldType, "/outputs/properties/v")]),
        (
            work("outputs: {properties: {}}\n"),
            &[(FieldMissing, "/outputs/type")],
        ),
    ]);
}

#[test]
fn the_flow_block_bounds_hold_at_their_edges() {
    use DiagnosticCode::*;
    let child = format!("{{id: \"{CHILD}\"}}");
    let fan = |extra: &str| format!(", for_each: {{over: {{literal: [x]}}, as: item{extra}}}");
    accepted(&[
        one(&fan(", max_items: 1000, max_parallel: 8"), ""),
        one(
            ", poll: {every_seconds: 10, max_seconds: 86400, until: {check: exists, path: \"\"}}",
            "",
        ),
        one(
            ", poll: {every_seconds: 3600, max_seconds: 3600, until: {check: count, path: /a, max: 9007199254740991}}",
            "",
        ),
        one(
            ", retry: {attempts: 3, states: [failed, timed_out], delay_seconds: 3600}",
            "",
        ),
        one(
            ", detach: {dedupe_key: {literal: k}, max_live: 8, max_per_day: 50}",
            "",
        ),
        one(", person: wait, wait_seconds: 86400", ""),
        one(", person: offer, offer_seconds: 1", ""),
        one(", person: offer, offer_seconds: 604800", ""),
        one(
            &format!(", inputs: {{{}}}", list(32, |i| format!("p{i}: {i}"))),
            "",
        ),
        one(", inputs: {p: {literal: null_}}", ""),
        one(
            &format!(
                ", for_each: {{over: {{literal: [x]}}, as: item, max_items: 1}}, inputs: {{p: {{each: item, path: \"/{}\"}}}}",
                "x".repeat(1023)
            ),
            "",
        ),
        one(
            "",
            &format!(
                "outputs: {{{}}}\n",
                list(32, |i| format!("o{i}: {{from: a, output: \"\"}}"))
            ),
        ),
        one("", "result: [a]\nkeep: [a]\n"),
        two(
            ", when: {all: [{not: {any: [{step: a, process: [succeeded]}]}}]}",
            "",
        ),
        two(
            &format!(
                ", when: {{any: [{}]}}",
                list(16, |_| "{step: a, task: [complete]}".to_owned())
            ),
            "",
        ),
        flow(
            "",
            &format!(
                "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], services: [{}], leases: {{{}}}}}\n",
                list(4, |i| format!("{{id: v{i}, command: {child}}}")),
                list(4, |i| format!("l{i}: {{range: [0, 65535]}}"))
            ),
        ),
        // The scope and sixty-three inner steps: sixty-four in all.
        flow(
            "",
            &format!(
                "steps:\n  - {{id: s, steps: [{}]}}\n",
                list(63, |i| format!("{{id: i{i}, command: {child}}}"))
            ),
        ),
    ]);
    rejected(&[
        (
            one(&fan(", max_items: 1001"), ""),
            &[(ValueRange, "/run/steps/0/for_each/max_items")],
        ),
        (
            one(&fan(", max_items: 0"), ""),
            &[(ValueRange, "/run/steps/0/for_each/max_items")],
        ),
        (
            one(&fan(", max_items: 1, max_parallel: 9"), ""),
            &[(ValueRange, "/run/steps/0/for_each/max_parallel")],
        ),
        (
            one(&fan(""), ""),
            &[(FieldMissing, "/run/steps/0/for_each/max_items")],
        ),
        (
            one(
                ", poll: {every_seconds: 9, max_seconds: 10, until: {check: exists, path: \"\"}}",
                "",
            ),
            &[(ValueRange, "/run/steps/0/poll/every_seconds")],
        ),
        (
            one(
                ", poll: {every_seconds: 10, max_seconds: 86401, until: {check: exists, path: \"\"}}",
                "",
            ),
            &[(ValueRange, "/run/steps/0/poll/max_seconds")],
        ),
        (
            one(
                ", poll: {every_seconds: 20, max_seconds: 19, until: {check: exists, path: \"\"}}",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/poll/every_seconds")],
        ),
        (
            one(", retry: {attempts: 4, states: [failed]}", ""),
            &[(ValueRange, "/run/steps/0/retry/attempts")],
        ),
        (
            one(", retry: {attempts: 1, states: []}", ""),
            &[(ItemCount, "/run/steps/0/retry/states")],
        ),
        (
            one(", retry: {attempts: 1, states: [cancelled]}", ""),
            &[(ValueNotAllowed, "/run/steps/0/retry/states/0")],
        ),
        (
            one(", retry: {attempts: 1, states: [failed, failed]}", ""),
            &[(ListDuplicate, "/run/steps/0/retry/states/1")],
        ),
        (
            one(
                ", retry: {attempts: 1, states: [failed], delay_seconds: 3601}",
                "",
            ),
            &[(ValueRange, "/run/steps/0/retry/delay_seconds")],
        ),
        (
            one(
                ", detach: {dedupe_key: {literal: k}, max_live: 9, max_per_day: 1}",
                "",
            ),
            &[(ValueRange, "/run/steps/0/detach/max_live")],
        ),
        (
            one(
                ", detach: {dedupe_key: {literal: k}, max_live: 1, max_per_day: 51}",
                "",
            ),
            &[(ValueRange, "/run/steps/0/detach/max_per_day")],
        ),
        (
            one(", person: wait, wait_seconds: 86401", ""),
            &[(ValueRange, "/run/steps/0/wait_seconds")],
        ),
        (
            one(", person: offer, offer_seconds: 604801", ""),
            &[(ValueRange, "/run/steps/0/offer_seconds")],
        ),
        (
            one(", person: offer, offer_seconds: 0", ""),
            &[(ValueRange, "/run/steps/0/offer_seconds")],
        ),
        (
            one(", person: offer, offer_seconds: \"1 day\"", ""),
            &[(FieldType, "/run/steps/0/offer_seconds")],
        ),
        (
            one(", person: always", ""),
            &[(ValueNotAllowed, "/run/steps/0/person")],
        ),
        (
            one(", on_failure: retry", ""),
            &[(ValueNotAllowed, "/run/steps/0/on_failure")],
        ),
        (
            one(", always: 1", ""),
            &[(FieldType, "/run/steps/0/always")],
        ),
        (
            one(
                &format!(", inputs: {{{}}}", list(33, |i| format!("p{i}: {i}"))),
                "",
            ),
            &[(ItemCount, "/run/steps/0/inputs")],
        ),
        (
            one(", inputs: {run_id: x}", ""),
            &[(ValueNotAllowed, "/run/steps/0/inputs/run_id")],
        ),
        (
            one(", inputs: {Word: x}", ""),
            &[(ValueFormat, "/run/steps/0/inputs/Word")],
        ),
        (
            one(", inputs: {p: null}", ""),
            &[(FieldType, "/run/steps/0/inputs/p")],
        ),
        (
            one(", inputs: {p: [1, null]}", ""),
            &[(FieldType, "/run/steps/0/inputs/p/1")],
        ),
        (
            one(", inputs: {p: {literal: {a: 1.5}}}", ""),
            &[(FieldType, "/run/steps/0/inputs/p/literal/a")],
        ),
        (
            one(
                &format!(
                    ", for_each: {{over: {{literal: [x]}}, as: item, max_items: 1}}, inputs: {{q: {{each: item, path: \"/{}\"}}}}",
                    "x".repeat(1024)
                ),
                "",
            ),
            &[(ValueLength, "/run/steps/0/inputs/q/path")],
        ),
        (
            one(
                ", for_each: {over: {literal: [x]}, as: item, max_items: 1}, inputs: {q: {each: item, path: x}}",
                "",
            ),
            &[(ValueFormat, "/run/steps/0/inputs/q/path")],
        ),
        (
            one(", inputs: {p: {input: word, extra: 1}}", ""),
            &[(FieldUnknown, "/run/steps/0/inputs/p/extra")],
        ),
        (
            one(
                "",
                &format!(
                    "outputs: {{{}}}\n",
                    list(33, |i| format!("o{i}: {{from: a, output: \"\"}}"))
                ),
            ),
            &[(ItemCount, "/run/outputs")],
        ),
        (
            one("", "outputs: {\"o p\": {from: a, output: \"\"}}\n"),
            &[(ValueFormat, "/run/outputs/o p")],
        ),
        (
            one("", "outputs: {o: {input: word}}\n"),
            &[(MemberConflict, "/run/outputs/o")],
        ),
        (
            one("", &format!("result: [{}]\n", list(9, |_| "a".to_owned()))),
            &[(ItemCount, "/run/result")],
        ),
        (
            one("", "result: [a, a]\n"),
            &[(ListDuplicate, "/run/result/1")],
        ),
        (one("", "result: 1\n"), &[(FieldType, "/run/result")]),
        (one("", "keep: [a, a]\n"), &[(ListDuplicate, "/run/keep/1")]),
        (
            one(", when: {all: []}", ""),
            &[(ItemCount, "/run/steps/0/when/all")],
        ),
        (
            two(
                &format!(
                    ", when: {{any: [{}]}}",
                    list(17, |_| "{step: a, task: [complete]}".to_owned())
                ),
                "",
            ),
            &[(ItemCount, "/run/steps/1/when/any")],
        ),
        (
            two(", when: {step: a, process: []}", ""),
            &[(ItemCount, "/run/steps/1/when/process")],
        ),
        (
            two(", when: {step: a, process: [done]}", ""),
            &[(ValueNotAllowed, "/run/steps/1/when/process/0")],
        ),
        (
            two(", when: {step: a, task: [succeeded]}", ""),
            &[(ValueNotAllowed, "/run/steps/1/when/task/0")],
        ),
        (
            two(
                ", when: {all: [{step: a, task: [complete]}], not: {step: a, task: [failed]}}",
                "",
            ),
            &[(MemberConflict, "/run/steps/1/when")],
        ),
        (flow("", "steps: []\n"), &[(ItemCount, "/run/steps")]),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], services: [{}]}}\n",
                    list(5, |i| format!("{{id: v{i}, command: {child}}}"))
                ),
            ),
            &[(ItemCount, "/run/steps/0/services")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{}}}}\n"
                ),
            ),
            &[(ItemCount, "/run/steps/0/leases")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{{}}}}}\n",
                    list(5, |i| format!("l{i}: {{range: [0, 1]}}"))
                ),
            ),
            &[(ItemCount, "/run/steps/0/leases")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{p: {{range: [0, 65536]}}}}}}\n"
                ),
            ),
            &[(ValueRange, "/run/steps/0/leases/p/range/1")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{p: {{range: [0, 1, 2]}}}}}}\n"
                ),
            ),
            &[(ItemCount, "/run/steps/0/leases/p/range")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{P: {{range: [0, 1]}}}}}}\n"
                ),
            ),
            &[(ValueFormat, "/run/steps/0/leases/P")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{p: {{}}}}}}\n"
                ),
            ),
            &[(FieldMissing, "/run/steps/0/leases/p/range")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{}]}}\n",
                    list(65, |i| format!("{{id: i{i}, command: {child}}}"))
                ),
            ),
            &[(ItemCount, "/run/steps/0/steps")],
        ),
        // A list that is too long has none of its items checked, as `params` doesn't, so the
        // block's limit is reported only where no single list breaks its own.
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{}], services: [{{id: v, command: {child}}}]}}\n",
                    list(63, |i| format!("{{id: i{i}, command: {child}}}"))
                ),
            ),
            &[(LimitExceeded, "")],
        ),
        (
            one(", command_: 1", ""),
            &[(FieldUnknown, "/run/steps/0/command_")],
        ),
        (
            one("", "").replace("{id: \"9b5c4a6e", "{name: X, id: \"9b5c4a6e"),
            &[(ValueFormat, "/run/steps/0/command/name")],
        ),
        (
            one("", "").replace(
                "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102",
                "00000000-0000-0000-0000-000000000000",
            ),
            &[(ValueNotAllowed, "/run/steps/0/command/id")],
        ),
        (
            one("", "").replace("id: a,", "id: A,"),
            &[(ValueFormat, "/run/steps/0/id")],
        ),
        (
            two(", when: {step: a, assert: {path: /x}}", ""),
            &[(FieldMissing, "/run/steps/1/when/assert/check")],
        ),
        (
            two(
                ", when: {step: a, assert: {check: near, path: /x, value: 1}}",
                "",
            ),
            &[(ValueNotAllowed, "/run/steps/1/when/assert/check")],
        ),
        (
            two(", when: {step: a, assert: {check: count, path: /x}}", ""),
            &[(FieldMissing, "/run/steps/1/when/assert/min")],
        ),
        (
            two(", when: {step: a, assert: {check: matches, path: /x}}", ""),
            &[(FieldMissing, "/run/steps/1/when/assert/pattern")],
        ),
        (
            two(
                ", when: {step: a, assert: {check: exists, path: /x, value: 1}}",
                "",
            ),
            &[(FieldUnknown, "/run/steps/1/when/assert/value")],
        ),
        (
            two(
                ", when: {step: a, assert: {check: equals, path: /x, value: [1.5]}}",
                "",
            ),
            &[(FieldType, "/run/steps/1/when/assert/value/0")],
        ),
        (
            two(
                ", when: {step: a, assert: {check: count, path: /x, min: -1}}",
                "",
            ),
            &[(ValueRange, "/run/steps/1/when/assert/min")],
        ),
        (
            two(
                ", when: {step: a, assert: {check: equals, path: x, value: null}}",
                "",
            ),
            &[(ValueFormat, "/run/steps/1/when/assert/path")],
        ),
        // An assertion's pattern follows the pattern syntax, in a poll's `until` as in a
        // condition, and is compiled only once it passes its own length.
        (
            one(
                ", poll: {every_seconds: 10, max_seconds: 60, until: {check: matches, path: /x, pattern: \"a(\"}}",
                "",
            ),
            &[(PatternInvalid, "/run/steps/0/poll/until/pattern")],
        ),
        (
            two(
                ", when: {step: a, assert: {check: matches, path: /x, pattern: \"\"}}",
                "",
            ),
            &[(ValueLength, "/run/steps/1/when/assert/pattern")],
        ),
        // A missing `check` stops the assertion's other checks, unknown members included.
        (
            two(", when: {step: a, assert: {path: 1, artifact: x}}", ""),
            &[(FieldMissing, "/run/steps/1/when/assert/check")],
        ),
    ]);
    accepted(&[two(
        ", when: {step: a, assert: {check: matches, path: /x, pattern: \"[a-z]+(-[a-z]+)*\"}}",
        "",
    )]);
}

/// The cascades `spec/format/diagnostics.md` states for flow blocks: a list that can't be read
/// declares no names, so no reference is checked, and a `needs` that can't be read leaves what
/// its step follows unknown, so nothing reading through it is reported as unordered.
#[test]
fn unread_names_and_order_report_no_references() {
    use DiagnosticCode::*;
    let child = format!("{{id: \"{CHILD}\"}}");
    let steps =
        |n: usize, prefix: &str| list(n, |i| format!("{{id: {prefix}{i}, command: {child}}}"));
    rejected(&[
        (
            flow("", &format!("steps: [{}]\nresult: i0\n", steps(65, "i"))),
            &[(ItemCount, "/run/steps")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{}]}}\n  - {{id: t, command: {child}, inputs: {{x: {{from: i0, collect: \"\"}}}}}}\n",
                    steps(65, "i")
                ),
            ),
            &[(ItemCount, "/run/steps/0/steps")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, services: [{}], steps: [{{id: i, command: {child}, inputs: {{x: {{service: v0, ready: \"\"}}}}}}]}}\n",
                    steps(5, "v")
                ),
            ),
            &[(ItemCount, "/run/steps/0/services")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, leases: {{{}}}, steps: [{{id: i, command: {child}, inputs: {{x: {{lease: l0}}}}}}]}}\n",
                    list(5, |i| format!("l{i}: {{range: [0, 1]}}"))
                ),
            ),
            &[(ItemCount, "/run/steps/0/leases")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, services: x, steps: [{{id: i, command: {child}, inputs: {{x: {{service: v, ready: \"\"}}}}}}]}}\n"
                ),
            ),
            &[(FieldType, "/run/steps/0/services")],
        ),
    ]);
    // `c` follows `b`, whose `needs` can't be read, so whether `c` can read `a` is unknown.
    let order = |needs: &str| {
        flow(
            "",
            &format!(
                "steps:\n  - {{id: a, command: {child}}}\n  - {{id: b, command: {child}, needs: {needs}}}\n  - {{id: c, command: {child}, inputs: {{x: {{from: a, output: \"\"}}}}}}\n"
            ),
        )
    };
    rejected(&[
        (order("1"), &[(FieldType, "/run/steps/1/needs")]),
        (order("[1]"), &[(FieldType, "/run/steps/1/needs/0")]),
        (
            order("[nothing]"),
            &[(FlowReferenceUnknown, "/run/steps/1/needs/0")],
        ),
        (
            order("[]"),
            &[(FlowReferenceUnordered, "/run/steps/2/inputs/x/from")],
        ),
    ]);
}

/// An offer lasts its step's `offer_seconds`, or 24 hours when the step leaves it out, and only a
/// step with `person: offer` or `detach` makes one. The block is taken as written, so writing the
/// member, even at its default, changes the executable digest the flow's approval covers.
#[test]
fn an_offer_lasts_its_steps_offer_seconds_or_24_hours() {
    use overcoil_format::Document;
    use overcoil_format::v2::{DEFAULT_OFFER_SECONDS, Run};
    let lifetime = |text: &str| -> Option<u32> {
        let parsed = parse_document(text.as_bytes());
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let Some(Document::V2(command)) = parsed.document else {
            panic!("not a version 2 command");
        };
        let Run::Flow(block) = &command.run else {
            panic!("not a flow");
        };
        block.graph.all_steps()[0].offer_lifetime_seconds()
    };
    let detach = ", detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}";
    assert_eq!(DEFAULT_OFFER_SECONDS, 86_400);
    assert_eq!(lifetime(&one(", person: offer", "")), Some(86_400));
    assert_eq!(
        lifetime(&one(", person: offer, offer_seconds: 604800", "")),
        Some(604_800)
    );
    assert_eq!(lifetime(&one(detach, "")), Some(86_400));
    assert_eq!(
        lifetime(&one(&format!("{detach}, offer_seconds: 172800"), "")),
        Some(172_800)
    );
    assert_eq!(lifetime(&one("", "")), None);
    assert_eq!(lifetime(&one(", person: skip", "")), None);

    let digest = |text: &str| {
        parse_document(text.as_bytes())
            .document
            .unwrap()
            .executable_digest()
    };
    let left_out = digest(&one(", person: offer", ""));
    let written = digest(&one(", person: offer, offer_seconds: 86400", ""));
    let longer = digest(&one(", person: offer, offer_seconds: 172800", ""));
    assert_ne!(left_out, written);
    assert_ne!(written, longer);
    assert_ne!(left_out, longer);
}

#[test]
fn members_that_go_together_and_their_conflicts() {
    use DiagnosticCode::*;
    let child = format!("{{id: \"{CHILD}\"}}");
    accepted(&[
        one(
            ", person: offer, detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}",
            "",
        ),
        one(", always: true", ""),
        one(
            ", detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}, offer_seconds: 172800",
            "",
        ),
        one(
            ", person: offer, offer_seconds: 172800, detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}",
            "",
        ),
        two(
            ", when: {step: a, assert: {check: equals, path: /x, value: null}}",
            "",
        ),
    ]);
    rejected(&[
        (
            one(
                ", poll: {every_seconds: 10, max_seconds: 10, until: {check: exists, path: \"\"}}, retry: {attempts: 1, states: [failed]}",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/retry")],
        ),
        (
            one(
                ", detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}, poll: {every_seconds: 10, max_seconds: 10, until: {check: exists, path: \"\"}}",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/poll")],
        ),
        (
            one(
                ", detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}, always: true",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/always")],
        ),
        (
            one(
                ", person: wait, wait_seconds: 5, detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/detach")],
        ),
        (
            one(", person: offer, wait_seconds: 5", ""),
            &[(MemberConflict, "/run/steps/0/wait_seconds")],
        ),
        (
            one(", offer_seconds: 3600", ""),
            &[(MemberConflict, "/run/steps/0/offer_seconds")],
        ),
        (
            one(", person: wait, wait_seconds: 60, offer_seconds: 3600", ""),
            &[(MemberConflict, "/run/steps/0/offer_seconds")],
        ),
        (
            one(", person: skip, offer_seconds: 3600", ""),
            &[(MemberConflict, "/run/steps/0/offer_seconds")],
        ),
        (
            one(
                ", detach: {dedupe_key: {from: a, deliverable: x}, max_live: 1, max_per_day: 1}",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/detach/dedupe_key")],
        ),
        (
            one(", for_each: {over: {lease: p}, as: item, max_items: 1}", ""),
            &[(MemberConflict, "/run/steps/0/for_each/over")],
        ),
        (
            one(
                ", for_each: {over: {from: a, deliverable: x}, as: item, max_items: 1}",
                "",
            ),
            &[(MemberConflict, "/run/steps/0/for_each/over")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, flow: {child}, retry: {{attempts: 1, states: [failed]}}}}\n"
                ),
            ),
            &[(MemberConflict, "/run/steps/0/retry")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, command: {child}, services: [{{id: v, command: {child}}}]}}\n"
                ),
            ),
            &[(MemberConflict, "/run/steps/0/services")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], inputs: {{a: 1}}}}\n"
                ),
            ),
            &[(MemberConflict, "/run/steps/0/inputs")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], person: skip}}\n"
                ),
            ),
            &[(MemberConflict, "/run/steps/0/person")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], offer_seconds: 60}}\n"
                ),
            ),
            &[(MemberConflict, "/run/steps/0/offer_seconds")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, flow: {child}, steps: [{{id: i, command: {child}}}]}}\n"
                ),
            ),
            &[(MemberConflict, "/run/steps/0/steps")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}, services: []}}]}}\n"
                ),
            ),
            &[(FieldUnknown, "/run/steps/0/steps/0/services")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], services: [{{id: v, command: {child}, needs: []}}]}}\n"
                ),
            ),
            &[(FieldUnknown, "/run/steps/0/services/0/needs")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], services: [{{command: {child}}}]}}\n"
                ),
            ),
            &[(FieldMissing, "/run/steps/0/services/0/id")],
        ),
        (
            flow(
                "",
                &format!("steps:\n  - {{id: s, steps: [{{id: s, command: {child}}}]}}\n"),
            ),
            &[(ListDuplicate, "/run/steps/0/steps/0/id")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}], leases: {{i: {{range: [0, 1]}}}}}}\n"
                ),
            ),
            &[(ListDuplicate, "/run/steps/0/leases/i")],
        ),
    ]);
}

#[test]
fn references_see_only_what_flows_md_lets_them() {
    use DiagnosticCode::*;
    let child = format!("{{id: \"{CHILD}\"}}");
    let scope = |inner: &str, extra: &str| {
        flow(
            "",
            &format!(
                "steps:\n  - {{id: s, for_each: {{over: {{literal: [x]}}, as: site, max_items: 1}}, leases: {{port: {{range: [1, 2]}}}}, services: [{{id: srv, command: {child}{extra}}}], steps: [{inner}]}}\n"
            ),
        )
    };
    accepted(&[
        // An inner step reads its scope's item, lease and service, and its own item.
        scope(
            &format!(
                "{{id: i, command: {child}, for_each: {{over: {{each: site, path: \"\"}}, as: page, max_items: 1}}, inputs: {{a: {{each: site, path: \"\"}}, b: {{lease: port}}, c: {{service: srv, ready: /p}}, d: {{each: page, path: \"\"}}}}}}"
            ),
            "",
        ),
        // A service reads its scope's item and lease.
        scope(
            &format!("{{id: i, command: {child}}}"),
            ", inputs: {a: {each: site, path: \"\"}, b: {lease: port}}",
        ),
        // Collect gathers one level of fan-out, here the scope's.
        flow(
            "",
            &format!(
                "steps:\n  - {{id: s, for_each: {{over: {{literal: [x]}}, as: site, max_items: 1}}, steps: [{{id: i, command: {child}}}]}}\n  - {{id: t, command: {child}, inputs: {{a: {{from: i, collect: \"\"}}}}}}\n"
            ),
        ),
        // A step reads through every step it follows, and the block reads every step.
        flow(
            "",
            &format!(
                "steps:\n  - {{id: a, command: {child}}}\n  - {{id: b, command: {child}}}\n  - {{id: c, command: {child}, needs: [b], inputs: {{x: {{from: a, deliverable: report}}}}, when: {{step: a, task: [failed]}}}}\noutputs: {{o: {{from: c, output: /x}}}}\nresult: c\nkeep: [a]\n"
            ),
        ),
    ]);
    // `input` isn't checked when `params` isn't a list, so `params` is the only error.
    let not_a_list = flow(
        "",
        &format!("steps:\n  - {{id: a, command: {child}, inputs: {{x: {{input: nothing}}}}}}\n"),
    )
    .replace("params:\n  - {name: word, type: text}\n", "params: {}\n");
    assert_eq!(codes(&not_a_list), vec![(FieldType, "/params".to_owned())]);
    rejected(&[
        (
            one(", inputs: {x: {each: site, path: \"\"}}", ""),
            &[(FlowReferenceUnknown, "/run/steps/0/inputs/x/each")],
        ),
        (
            one(", inputs: {x: {service: srv, ready: \"\"}}", ""),
            &[(FlowReferenceUnknown, "/run/steps/0/inputs/x/service")],
        ),
        (
            one(", inputs: {x: {lease: port}}", ""),
            &[(FlowReferenceUnknown, "/run/steps/0/inputs/x/lease")],
        ),
        (
            one(
                ", for_each: {over: {each: item, path: \"\"}, as: item, max_items: 1}",
                "",
            ),
            &[(FlowReferenceUnknown, "/run/steps/0/for_each/over/each")],
        ),
        (
            scope(
                &format!("{{id: i, command: {child}}}"),
                ", inputs: {a: {service: srv, ready: \"\"}}",
            ),
            &[(
                FlowReferenceUnknown,
                "/run/steps/0/services/0/inputs/a/service",
            )],
        ),
        (
            one(", inputs: {x: {from: a, output: \"\"}}", ""),
            &[(FlowReferenceUnordered, "/run/steps/0/inputs/x/from")],
        ),
        (
            one(", when: {step: a, task: [complete]}", ""),
            &[(FlowReferenceUnordered, "/run/steps/0/when/step")],
        ),
        (
            one(", needs: [a]", ""),
            &[(FlowReferenceUnordered, "/run/steps/0/needs/0")],
        ),
        (
            one(", needs: [item]", "").replace(
                ", needs: [item]",
                ", for_each: {over: {literal: [x]}, as: item, max_items: 1}, needs: [item]",
            ),
            &[(FlowReferenceUnknown, "/run/steps/0/needs/0")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: a, command: {child}}}\n  - {{id: b, command: {child}, inputs: {{x: {{from: a, collect: \"\"}}}}}}\n"
                ),
            ),
            &[(FlowReferenceUnavailable, "/run/steps/1/inputs/x/from")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: a, command: {child}, for_each: {{over: {{literal: [x]}}, as: item, max_items: 1}}}}\n  - {{id: b, command: {child}, inputs: {{x: {{from: a, deliverable: d}}}}}}\n"
                ),
            ),
            &[(FlowReferenceUnavailable, "/run/steps/1/inputs/x/from")],
        ),
        // A step that fans out inside a fan-out scope is two levels out from the block.
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, for_each: {{over: {{literal: [x]}}, as: site, max_items: 1}}, steps: [{{id: i, command: {child}, for_each: {{over: {{literal: [x]}}, as: page, max_items: 1}}}}]}}\noutputs: {{o: {{from: i, collect: \"\"}}}}\n"
                ),
            ),
            &[(FlowReferenceUnavailable, "/run/outputs/o/from")],
        ),
        (
            one(
                ", for_each: {over: {literal: [x]}, as: item, max_items: 1}",
                "result: a\n",
            ),
            &[(FlowReferenceUnavailable, "/run/result")],
        ),
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, steps: [{{id: i, command: {child}}}]}}\nkeep: [s]\n"
                ),
            ),
            &[(FlowReferenceUnavailable, "/run/keep/0")],
        ),
        (
            one(
                ", detach: {dedupe_key: {input: word}, max_live: 1, max_per_day: 1}",
                "result: [a]\n",
            ),
            &[(FlowReferenceUnavailable, "/run/result/0")],
        ),
        (
            one("", "keep: [nothing]\n"),
            &[(FlowReferenceUnknown, "/run/keep/0")],
        ),
        (
            one("", "outputs: {o: {from: nothing, output: \"\"}}\n"),
            &[(FlowReferenceUnknown, "/run/outputs/o/from")],
        ),
        // An inner step reads its scope's item, never another scope's.
        (
            flow(
                "",
                &format!(
                    "steps:\n  - {{id: s, for_each: {{over: {{literal: [x]}}, as: site, max_items: 1}}, steps: [{{id: i, command: {child}}}]}}\n  - {{id: t, steps: [{{id: j, command: {child}, inputs: {{x: {{each: site, path: \"\"}}}}}}]}}\n"
                ),
            ),
            &[(FlowReferenceUnknown, "/run/steps/1/steps/0/inputs/x/each")],
        ),
    ]);
}

#[test]
fn a_parameter_accepts_a_value_by_every_rule_the_value_decides() {
    let parameter = |value: Value| -> Parameter { serde_json::from_value(value).unwrap() };
    let text = parameter(json!({"name": "t", "type": "text"}));
    assert!(text.accepts(&json!("")));
    assert!(text.accepts(&json!("a".repeat(4096))));
    assert!(!text.accepts(&json!("a".repeat(4097))));
    assert!(!text.accepts(&json!("a\0")));
    assert!(!text.accepts(&json!("two\nlines")));
    assert!(!text.accepts(&json!("two\rlines")));
    assert!(!text.accepts(&json!(5)));
    assert!(!text.accepts(&Value::Null));
    let bounded = parameter(json!({
        "name": "t", "type": "text", "min_length": 2, "max_length": 3, "pattern": "[a-z]+",
        "multiline": true
    }));
    assert!(bounded.accepts(&json!("ab")));
    assert!(!bounded.accepts(&json!("AB")));
    assert!(!bounded.accepts(&json!("a")));
    assert!(!bounded.accepts(&json!("abcd")));
    let multiline = parameter(json!({"name": "t", "type": "text", "multiline": true}));
    assert!(multiline.accepts(&json!("two\nlines")));
    let enumerated = parameter(json!({"name": "e", "type": "enum", "values": ["x"]}));
    assert!(enumerated.accepts(&json!("x")));
    assert!(!enumerated.accepts(&json!("y")));
    let integer = parameter(json!({"name": "i", "type": "integer", "min": 1, "max": 2}));
    assert!(integer.accepts(&json!(1)));
    assert!(integer.accepts(&json!(2)));
    assert!(!integer.accepts(&json!(0)));
    assert!(!integer.accepts(&json!(3)));
    assert!(!integer.accepts(&json!(1.5)));
    assert!(!integer.accepts(&json!("1")));
    let unbounded = parameter(json!({"name": "i", "type": "integer"}));
    assert!(unbounded.accepts(&json!(-9_007_199_254_740_991_i64)));
    assert!(!unbounded.accepts(&json!(9_007_199_254_740_992_i64)));
    let boolean = parameter(json!({"name": "b", "type": "boolean"}));
    assert!(boolean.accepts(&json!(false)));
    assert!(!boolean.accepts(&json!("false")));
    let path = parameter(json!({"name": "p", "type": "path"}));
    assert!(path.accepts(&json!("~")));
    assert!(!path.accepts(&json!("")));
    let list = parameter(json!({
        "name": "j", "type": "json", "schema": {"type": "array", "maxItems": 1, "items": {"type": "integer"}}
    }));
    assert!(list.accepts(&json!([1])));
    assert!(!list.accepts(&json!([1, 2])));
    let long = parameter(json!({
        "name": "j", "type": "json", "schema": {"type": "string", "maxLength": 1_048_576}
    }));
    assert!(long.accepts(&json!("a".repeat(1_048_574))));
    assert!(!long.accepts(&json!("a".repeat(1_048_575))));
}

#[test]
fn a_parameter_is_typed_as_the_values_it_takes() {
    let parameter = |value: Value| -> Parameter { serde_json::from_value(value).unwrap() };
    let schema = |value: Value| -> ValueSchema { serde_json::from_value(value).unwrap() };
    assert_eq!(
        parameter(json!({"name": "t", "type": "text", "pattern": "a"})).value_schema(),
        schema(json!({"type": "string", "minLength": 0, "maxLength": 4096, "pattern": "a"}))
    );
    assert_eq!(
        parameter(json!({"name": "e", "type": "enum", "values": ["x"]})).value_schema(),
        schema(json!({"type": "string", "enum": ["x"]}))
    );
    assert_eq!(
        parameter(json!({"name": "i", "type": "integer", "max": 3})).value_schema(),
        schema(json!({"type": "integer", "maximum": 3}))
    );
    assert_eq!(
        parameter(json!({"name": "b", "type": "boolean"})).value_schema(),
        schema(json!({"type": "boolean"}))
    );
    assert_eq!(
        parameter(json!({"name": "p", "type": "path", "must_exist": true})).value_schema(),
        schema(json!({"type": "string", "minLength": 1}))
    );
    assert_eq!(
        parameter(json!({"name": "j", "type": "json", "schema": {"type": "boolean"}}))
            .value_schema(),
        schema(json!({"type": "boolean"}))
    );
}

/// A version 2 schedule's inputs are judged as a default is, a `json` input against its
/// parameter's value schema included, and a flow takes a schedule as a work command does.
#[test]
fn a_schedule_judges_its_inputs_by_the_declarations() {
    let daily = "  - timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}\n";
    let step = format!("steps:\n  - {{id: a, command: {{id: \"{CHILD}\"}}}}\n");
    let json_param = "params:\n  - {name: spec, type: json, schema: {type: object, required: [size], properties: {size: {type: integer, maximum: 3}}}}\n";
    accepted(&[
        work(&format!(
            "{json_param}schedule:\n{daily}    inputs: {{spec: {{size: 3}}}}\n"
        )),
        flow(
            &format!("schedule:\n{daily}    inputs: {{word: hi}}\n"),
            &step,
        ),
    ]);
    rejected(&[
        (
            work(&format!(
                "{json_param}schedule:\n{daily}    inputs: {{spec: {{size: 4}}}}\n"
            )),
            &[(DiagnosticCode::ValueNotAllowed, "/schedule/0/inputs/spec")],
        ),
        (
            work(&format!(
                "{json_param}schedule:\n{daily}    inputs: {{spec: {{}}}}\n"
            )),
            &[(DiagnosticCode::ValueNotAllowed, "/schedule/0/inputs/spec")],
        ),
        (
            flow(&format!("schedule:\n{daily}"), &step),
            &[(DiagnosticCode::FieldMissing, "/schedule/0/inputs/word")],
        ),
    ]);
}
