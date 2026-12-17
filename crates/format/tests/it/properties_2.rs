//! Property tests for version 2 files over a seeded generator: random byte edits of the version 2
//! worked examples never panic and always yield a verdict with sorted spans inside the file; and
//! over random rewrites of a flow block, the executable digest ignores key order, comments and
//! child name hints and follows every change of behavior.
//!
//! The generator is a small xorshift, so the runs are deterministic, offline and fast, and a
//! failure names the iteration that produced it. Every input is a variant of a stored fixture.

use overcoil_fixtures::Manifest;
use overcoil_format::{Severity, parse_document};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % (n as u64)) as usize
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.below(i + 1);
            items.swap(i, j);
        }
    }
}

/// A stored fixture's bytes. Clippy doesn't count a top-level helper of an integration test as
/// test code, so the unwrap is allowed here explicitly.
#[expect(clippy::unwrap_used, reason = "a missing fixture fails the test")]
fn file(name: &str) -> Vec<u8> {
    Manifest::load("format", "valid-2")
        .unwrap()
        .file(&format!("files/{name}"))
        .unwrap()
}

#[test]
fn random_edits_of_version_2_files_never_panic_and_always_yield_a_verdict() {
    let bases = [
        file("flow-scope.md"),
        file("flow-tidy.md"),
        file("typed-command.md"),
        file("service-command.md"),
    ];
    let mut rng = Rng::new(29);
    let bytes_of_interest: &[u8] = b"-:#\n \"'{}[]|>&*!%?\\\r\x00\xc3\xa9\xff\t.~/_0";
    for iteration in 0..4000 {
        let mut input = rng.pick(&bases).clone();
        for _ in 0..1 + rng.below(4) {
            let at = rng.below(input.len() + 1);
            match rng.below(4) {
                0 => input.insert(at, *rng.pick(bytes_of_interest)),
                1 if at < input.len() => {
                    input.remove(at);
                }
                2 if at < input.len() => input[at] = *rng.pick(bytes_of_interest),
                _ => input.truncate(at),
            }
        }
        let parsed = parse_document(&input);
        let has_error = parsed
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error);
        assert_eq!(
            parsed.document.is_some(),
            !has_error,
            "iteration {iteration}: a command exists exactly when nothing is an error"
        );
        if let Some(document) = &parsed.document {
            assert_eq!(document.executable_digest().len(), 64);
        }
        let mut previous: Option<(u64, u64, &str)> = None;
        for diagnostic in &parsed.diagnostics {
            assert!(diagnostic.span.start <= diagnostic.span.end);
            assert!(
                diagnostic.span.end <= input.len() as u64,
                "iteration {iteration}"
            );
            let key = (
                diagnostic.span.start,
                diagnostic.span.end,
                diagnostic.code.as_str(),
            );
            assert!(
                previous.is_none_or(|p| p <= key),
                "iteration {iteration}: unsorted"
            );
            previous = Some(key);
        }
    }
}

/// The two steps of `base-flow.md`, each as its member lines, so a rewrite can reorder them.
const CHILD_A: &str = "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102";
const CHILD_B: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

/// `base-flow.md` with its flow block replaced by `block`.
fn with_block(block: &str) -> Vec<u8> {
    let base = String::from_utf8(file("base-flow.md")).unwrap_or_default();
    let start = base
        .find("```flow\n")
        .map_or(0, |at| at + "```flow\n".len());
    let end = base.rfind("```").unwrap_or(base.len());
    format!("{}{block}{}", &base[..start], &base[end..]).into_bytes()
}

/// A flow block over the two steps, with each step's members in a random order, a random style
/// for each child mapping, random comment lines and random name hints. `second_id` and `word`
/// are the behavior a rewrite may change.
fn rewrite(rng: &mut Rng, second_id: &str, word: &str) -> String {
    let hint = |rng: &mut Rng| match rng.below(3) {
        0 => String::new(),
        1 => ", name: some-hint".to_owned(),
        _ => format!(", name: hint-{}", rng.below(100)),
    };
    let child = |rng: &mut Rng, id: &str| {
        let hint = hint(rng);
        if rng.below(2) == 0 {
            format!("command: {{id: \"{id}\"{hint}}}")
        } else {
            let hint = hint.trim_start_matches(", ");
            if hint.is_empty() {
                format!("command:\n      id: \"{id}\"")
            } else {
                format!("command:\n      id: \"{id}\"\n      {hint}")
            }
        }
    };
    let mut block = String::from("steps:\n");
    let steps = [
        ("first", CHILD_A, "{word: {input: word}}".to_owned()),
        (
            second_id,
            CHILD_B,
            format!("{{word: {{from: first, output: /word}}, other: {word}}}"),
        ),
    ];
    for (id, command, inputs) in steps {
        let mut members = vec![
            format!("id: {id}"),
            child(rng, command),
            format!("inputs: {inputs}"),
        ];
        rng.shuffle(&mut members);
        for (index, member) in members.iter().enumerate() {
            if rng.below(4) == 0 {
                block.push_str("    # a comment\n");
            }
            block.push_str(if index == 0 { "  - " } else { "    " });
            block.push_str(member);
            block.push('\n');
        }
    }
    block
}

#[test]
fn a_flow_digest_ignores_order_comments_and_hints_and_follows_behavior() {
    let mut rng = Rng::new(31);
    let digest = |bytes: &[u8]| {
        let parsed = parse_document(bytes);
        assert!(
            parsed.is_valid(),
            "{}\n{:?}",
            String::from_utf8_lossy(bytes),
            parsed.diagnostics
        );
        parsed
            .document
            .map(|document| (document.executable_digest(), document.schema_digest()))
            .unwrap_or_default()
    };
    let reference = digest(&with_block(&rewrite(&mut rng, "second", "x")));
    for iteration in 0..300 {
        let same = digest(&with_block(&rewrite(&mut rng, "second", "x")));
        assert_eq!(same, reference, "iteration {iteration}");
        let renamed = digest(&with_block(&rewrite(&mut rng, "later", "x")));
        assert_ne!(
            renamed.0, reference.0,
            "iteration {iteration}: a step's name"
        );
        assert_eq!(renamed.1, reference.1, "the declarations didn't change");
        let rebound = digest(&with_block(&rewrite(&mut rng, "second", "z")));
        assert_ne!(rebound.0, reference.0, "iteration {iteration}: a literal");
    }
}

/// The most steps the size limit and the list bounds allow, each needing and reading several
/// others, still yields a verdict: the limit of 64 steps and services, and every reference.
#[test]
fn a_block_at_the_list_bounds_yields_a_verdict() {
    let child = "{id: \"9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102\"}";
    let mut block = String::from("steps:\n");
    for scope in 0..64 {
        block.push_str(&format!("  - id: s{scope}\n    steps:\n"));
        for step in 0..63 {
            let needs: Vec<String> = (step.max(6) - 6..step)
                .map(|n| format!("i{scope}_{n}"))
                .collect();
            let from = format!("i{scope}_{}", step.max(1) - 1);
            block.push_str(&format!(
                "      - {{id: i{scope}_{step}, needs: [{}], command: {child}, inputs: {{a: {{from: {from}, output: \"\"}}, b: {{from: s0, output: \"\"}}}}}}\n",
                needs.join(", ")
            ));
        }
    }
    let bytes = with_block(&block);
    assert!(bytes.len() < overcoil_format::MAX_FILE_SIZE);
    let parsed = parse_document(&bytes);
    assert!(!parsed.is_valid());
    assert!(
        parsed
            .diagnostics
            .iter()
            .any(|d| d.code == overcoil_format::DiagnosticCode::LimitExceeded)
    );
}
