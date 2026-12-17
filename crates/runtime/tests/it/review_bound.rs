//! The review's bound over the real socket (`spec/protocol/operations.md`, `command.show`): a
//! 1 MiB file whose scan finds hundreds of thousands of findings, and one whose advisories'
//! subjects or messages run to megabytes, each get an answer a frame carries, marked where it was
//! cut, and a file at the bound is carried whole with no mark.

#![cfg(debug_assertions)]

use std::collections::BTreeMap;
use std::time::Duration;

use crate::support;

use overcoil_protocol::frame::MAX_FRAME_BYTES;
use overcoil_protocol::ops::{REVIEW_PER_CODE, REVIEW_SUBJECT_BYTES};
use serde_json::{Map, Value, json};
use support::{Client, Temp, start_runtime};

/// How long a test waits for one of these answers: the debug build scans a 1 MiB file for
/// several seconds. Nothing here measures time; the bound only keeps a lost answer from hanging.
#[cfg(test)]
const ANSWER_BOUND: Duration = Duration::from_secs(600);

#[cfg(test)]
const TAIL: &str = "```\n";

/// The file's text up to its Run block's content, for a command named `name` whose ID ends in
/// `last`.
#[cfg(test)]
fn head(name: &str, last: char) -> String {
    format!(
        "---\novercoil: 1\nid: \"6e5f4a3b-2c1d-4f7a-8b6c-0e9f4a8b9c7{last}\"\nname: {name}\n\
         title: Big\nrisk: confirm\ncwd: /tmp\n---\n\n# Big\n\n## Run\n\n```bash\n"
    )
}

/// A command file whose Run block is `body` repeated while the file stays within 1 MiB.
#[cfg(test)]
fn filled(body: &str) -> Vec<u8> {
    let head = head("big", '0');
    let room = 1_048_576 - head.len() - TAIL.len();
    let block = body.repeat(room / body.len());
    format!("{head}{block}{TAIL}").into_bytes()
}

/// A command file named `name`, whose ID ends in `last` and whose Run block is `block`.
#[cfg(test)]
fn command(name: &str, last: char, block: &str) -> Vec<u8> {
    format!("{}{block}{TAIL}", head(name, last)).into_bytes()
}

/// `command.show` of each named command, as the frame's payload, after starting a runtime over
/// the files.
#[cfg(test)]
async fn shown(files: &[(&str, &[u8])]) -> Vec<Map<String, Value>> {
    let temp = Temp::new();
    for (name, bytes) in files {
        temp.write_command(name, bytes);
    }
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let mut answers = Vec::new();
    for (name, _) in files {
        let id = client
            .request(
                "command.show",
                json!({"command": format!("fixtures/{name}.md")}),
                None,
            )
            .await;
        let answer = client
            .next_object_within(ANSWER_BOUND)
            .await
            .expect("an answer, not a closed connection");
        assert_eq!(answer["id"], json!(id));
        answers.push(answer);
    }
    running.stop().await;
    answers
}

/// The result of an answer that a frame carried and that succeeded.
#[cfg(test)]
fn result(answer: &Map<String, Value>) -> &Map<String, Value> {
    let payload = serde_json::to_vec(answer).unwrap();
    assert!(
        payload.len() <= MAX_FRAME_BYTES as usize,
        "{}",
        payload.len()
    );
    assert_eq!(answer["ok"], true, "{:?}", answer.get("error"));
    answer["result"].as_object().unwrap()
}

#[cfg(test)]
fn count_by(list: &Value, member: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for entry in list.as_array().unwrap() {
        *counts
            .entry(entry[member].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    counts
}

/// 1 MiB of `claude x` lines: the scan finds each invocation's findings, more than 800,000 in
/// all, and the review carries the first of each code and counts the rest.
#[tokio::test]
async fn a_review_of_a_file_full_of_agent_calls_fits_a_frame_and_counts_what_it_left_out() {
    let bytes = filled("claude x\n");
    let parsed = overcoil_format::parse(&bytes);
    let found = overcoil_engine::findings::scan(&bytes, &parsed.command.unwrap()).unwrap();
    let mut expected: BTreeMap<String, usize> = BTreeMap::new();
    for finding in &found {
        *expected.entry(finding.code.clone()).or_default() += 1;
    }
    assert!(expected.values().any(|count| *count > REVIEW_PER_CODE));

    let answers = shown(&[("big", &bytes)]).await;
    let shown = result(&answers[0]);

    let carried = count_by(&shown["diagnostics"], "code");
    let kept: BTreeMap<String, usize> = expected
        .iter()
        .map(|(code, count)| (code.clone(), (*count).min(REVIEW_PER_CODE)))
        .collect();
    assert_eq!(carried, kept);
    let omitted: BTreeMap<&String, usize> = expected
        .iter()
        .filter(|(_, count)| **count > REVIEW_PER_CODE)
        .map(|(code, count)| (code, count - REVIEW_PER_CODE))
        .collect();
    assert_eq!(shown["diagnostics_omitted"], json!(omitted));
    assert!(!shown.contains_key("advisories_omitted"));
    // The ones carried are the first of each code, in the scan's order.
    let mut first: Vec<(String, u64)> = Vec::new();
    let mut taken: BTreeMap<&str, usize> = BTreeMap::new();
    for finding in &found {
        let count = taken.entry(&finding.code).or_default();
        if *count < REVIEW_PER_CODE {
            *count += 1;
            first.push((finding.code.clone(), finding.span.start));
        }
    }
    let carried: Vec<(String, u64)> = shown["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| {
            (
                diagnostic["code"].as_str().unwrap().to_owned(),
                diagnostic["spans"][0]["start"]["offset"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(carried, first);
}

/// One line of fifteen `rm` commands, each a substitution inside the double quotes of the one
/// around it, around about 1 MiB of text: each command's operand holds everything inside it, so
/// the subjects run to megabytes, and the review carries each cut to the bound.
#[tokio::test]
async fn a_review_of_nested_deletions_fits_a_frame_with_each_long_subject_cut() {
    let mut nested = "x".repeat(1_040_000);
    for _ in 0..15 {
        nested = format!("rm \"$({nested})\"");
    }
    let bytes = command("big", '0', &format!("{nested}\n"));
    assert!(bytes.len() <= 1_048_576);

    let answers = shown(&[("big", &bytes)]).await;
    let shown = result(&answers[0]);

    let advisories = shown["advisories"].as_array().unwrap();
    assert_eq!(advisories.len(), 15);
    assert!(!shown.contains_key("advisories_omitted"));
    for advisory in advisories {
        assert_eq!(advisory["kind"], "file_delete");
        let subject = advisory["subject"].as_str().unwrap();
        assert_eq!(subject.len(), REVIEW_SUBJECT_BYTES);
        assert_eq!(advisory["subject_truncated"], true);
    }
}

/// One line of fifteen `claude` calls, each reading its prompt from a substitution inside the
/// double quotes of the one around it, around about 1 MiB of text: each call's standard input
/// names everything inside it, so the messages that quote it would run to megabytes, and each
/// quotes it cut to the bound instead. Every finding is carried.
#[tokio::test]
async fn a_review_of_nested_prompt_files_fits_a_frame_with_each_quote_cut() {
    let mut nested = "x".repeat(1_040_000);
    for _ in 0..15 {
        nested = format!("claude -p > o < \"$({nested})\"");
    }
    let bytes = command("big", '0', &format!("{nested}\n"));
    assert!(bytes.len() <= 1_048_576);
    let parsed = overcoil_format::parse(&bytes);
    let found = overcoil_engine::findings::scan(&bytes, &parsed.command.unwrap()).unwrap();
    let prompts: Vec<&String> = found
        .iter()
        .filter(|finding| finding.message.contains("reads its prompt from"))
        .map(|finding| &finding.message)
        .collect();
    assert_eq!(prompts.len(), 15);

    let answers = shown(&[("big", &bytes)]).await;
    let shown = result(&answers[0]);

    assert_eq!(shown["diagnostics"].as_array().unwrap().len(), found.len());
    assert!(!shown.contains_key("diagnostics_omitted"));
    let quoting: Vec<&str> = shown["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|diagnostic| diagnostic["message"].as_str())
        .filter(|message| message.contains("reads its prompt from"))
        .collect();
    assert_eq!(quoting.len(), 15);
    for message in quoting {
        let (_, quoted) = message.split_once("reads its prompt from ").unwrap();
        let (quoted, _) = quoted.split_once(". The approval").unwrap();
        assert!(quoted.ends_with('\u{2026}'), "{quoted}");
        assert_eq!(
            quoted.len(),
            overcoil_engine::findings::QUOTED_BYTES + '\u{2026}'.len_utf8()
        );
    }
}

/// A list of exactly the bound, and a subject of exactly the bound, are carried whole with no
/// mark; one more of either is cut and marked.
#[tokio::test]
async fn a_review_at_the_bound_is_whole_and_one_past_it_is_marked() {
    let operand = |length: usize| "a".repeat(length);
    let edge = command(
        "edge",
        '1',
        &format!(
            "rm {}\n{}",
            operand(REVIEW_SUBJECT_BYTES),
            "rm b\n".repeat(REVIEW_PER_CODE - 1)
        ),
    );
    let past = command(
        "past",
        '2',
        &format!(
            "rm {}\n{}",
            operand(REVIEW_SUBJECT_BYTES + 1),
            "rm b\n".repeat(REVIEW_PER_CODE)
        ),
    );

    let answers = shown(&[("edge", &edge), ("past", &past)]).await;

    let edge = result(&answers[0]);
    assert_eq!(
        edge["advisories"].as_array().unwrap().len(),
        REVIEW_PER_CODE
    );
    assert!(!edge.contains_key("advisories_omitted"));
    assert!(!edge.contains_key("diagnostics_omitted"));
    assert_eq!(
        edge["advisories"][0]["subject"],
        json!(operand(REVIEW_SUBJECT_BYTES))
    );
    assert!(
        edge["advisories"]
            .as_array()
            .unwrap()
            .iter()
            .all(|advisory| advisory.get("subject_truncated").is_none())
    );

    let past = result(&answers[1]);
    assert_eq!(
        past["advisories"].as_array().unwrap().len(),
        REVIEW_PER_CODE
    );
    assert_eq!(past["advisories_omitted"], json!({"file_delete": 1}));
    assert_eq!(
        past["advisories"][0]["subject"],
        json!(operand(REVIEW_SUBJECT_BYTES))
    );
    assert_eq!(past["advisories"][0]["subject_truncated"], true);
    assert!(past["advisories"][1].get("subject_truncated").is_none());
}
