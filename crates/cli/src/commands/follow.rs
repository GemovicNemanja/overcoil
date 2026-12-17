//! `run --follow` and `run output --follow` (`spec/protocol/cli.md`): a `run.watch` subscription
//! whose `run.state` and `run.output` events, and for a flow's run its `run.step` events, reach
//! the person as they happen. In JSON mode each is one event document on its own line, carrying
//! the event's data unchanged, after one for the state `run.request` answered with for `run
//! --follow`, and the result document is the last line; in human mode output
//! chunks are rendered on the stream they were captured from, escaped, and state changes and
//! each step row that changed are noted on stderr, after the state the watch began at for
//! `run --follow`.
//!
//! An interrupt while `run --follow` waits asks the runtime to cancel the run it requested, as
//! `run --wait` does; an interrupt while `run output --follow` waits only stops watching.

use std::io;

use serde_json::{Map, Value, json};
use tokio::signal::unix::{Signal, SignalKind, signal};

use overcoil_protocol::cli_output::CliEvent;
use overcoil_protocol::envelope::{Chunk, ProtocolError};
use overcoil_protocol::ops::{EventName, OperationName};

use crate::client::{ClientError, Session};
use crate::commands::run::{
    Context, cancel_after_interrupt, json_map, render_chunk, render_status, session, step_line,
    wait,
};
use crate::document::{Outcome, write_event};
use crate::{Streams, registry};

/// How a watch ended.
enum Watched {
    /// `run.ended` arrived, with the run's final state.
    Ended(Option<String>),
    /// The person interrupted the CLI.
    Interrupted,
    /// The connection or the subscription failed before the run ended.
    Failed(Box<ProtocolError>),
}

/// `run --follow`, once `run.request` answered with a run that hasn't ended: watches it until
/// `run.ended`, then reads its final `run.status` the way `run --wait` does, so the result
/// document is the same.
pub async fn run(
    session: &mut Session,
    run_id: &str,
    mut outcome: Outcome,
    json: bool,
    streams: &mut Streams<'_>,
) -> Outcome {
    let mut interrupt = signal(SignalKind::interrupt()).ok();
    let subscription = match subscribe(session, run_id, None).await {
        Ok(result) => {
            // The watch sends each state change after the state its response reports, which the
            // run may have reached before the watch began, so human mode notes that state first.
            // JSON mode opens with the state `run.request` answered with instead, as an event
            // document, since a program reading it learns a state only from an event: without it
            // a run waiting for Touch ID would say nothing until the person answered.
            let state = result.get("state").and_then(Value::as_str);
            let noted = if json {
                match requested_state(&outcome) {
                    Some(data) => write_event(streams.stdout, CliEvent::RunState, &data),
                    None => Ok(()),
                }
            } else {
                note_state(streams, state)
            };
            if noted.is_err() {
                outcome.body = Err(unwritable());
                return outcome;
            }
            subscription_id(&result)
        }
        Err(error) => {
            outcome.body = Err(error);
            return outcome;
        }
    };
    match pump(session, &subscription, json, streams, interrupt.as_mut()).await {
        Watched::Ended(_) => wait(session, run_id, outcome).await,
        Watched::Interrupted => {
            cancel_after_interrupt(session, run_id, outcome, interrupt.as_mut()).await
        }
        Watched::Failed(error) => {
            outcome.body = Err(error);
            outcome
        }
    }
}

/// The `run.state` event's data for the state `run.request` answered with, read from its result
/// in `outcome`: the run, its command, the state, and the request's `requested_at`, the instant the
/// request's commit recorded that state. None when the result names no run or command.
fn requested_state(outcome: &Outcome) -> Option<Map<String, Value>> {
    let result = outcome.body.as_ref().ok()?;
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let run_id = text(result.get("run_id"))?;
    let command_id = text(result.get("command").and_then(|command| command.get("id")))?;
    let state = text(result.get("state"))?;
    let at = text(result.get("requested_at"))?;
    Some(json_map(json!({
        "run_id": run_id,
        "command_id": command_id,
        "state": state,
        "at": at,
        "rejection": null,
    })))
}

/// `run output <run> --follow [--after-seq <n>]`: the stored chunks after `--after-seq`, then the
/// live ones, until the run ends. The result is `run.watch`'s, unchanged, and the document's
/// state is the run's state when the watch ended.
pub async fn output(
    run_id: &str,
    after_seq: Option<u64>,
    context: &Context,
    json: bool,
    streams: &mut Streams<'_>,
) -> Outcome {
    let mut outcome = Outcome::ok("run output", Map::new());
    outcome.run_id = Some(run_id.to_owned());
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => {
            outcome.body = Err(error);
            return outcome;
        }
    };
    let mut interrupt = signal(SignalKind::interrupt()).ok();
    let result = match subscribe(&mut session, run_id, after_seq).await {
        Ok(result) => result,
        Err(error) => {
            outcome.body = Err(error);
            return outcome;
        }
    };
    outcome.state = result
        .get("state")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let subscription = subscription_id(&result);
    match pump(
        &mut session,
        &subscription,
        json,
        streams,
        interrupt.as_mut(),
    )
    .await
    {
        Watched::Ended(state) => {
            outcome.state = state.or(outcome.state);
            outcome.body = Ok(result);
        }
        Watched::Interrupted => {
            outcome.body = Err(registry::error(
                "interrupted",
                "Interrupted; the run goes on.",
                None,
                json!({"cancel_requested": false, "run_id": run_id}),
            ));
        }
        Watched::Failed(error) => outcome.body = Err(error),
    }
    outcome
}

/// `run --follow` in human mode: the output went to its streams as it arrived, so the final
/// record goes to stderr beside the state changes.
pub fn render_run(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let mut record = Vec::new();
    render_status(
        result,
        &mut Streams {
            stdin: &mut io::empty(),
            stdout: &mut record,
            stderr: &mut io::sink(),
        },
    )?;
    streams.stderr.write_all(&record)
}

/// `run output --follow` in human mode: everything was written while the run went on.
pub fn render_output(_: &Map<String, Value>, _: &mut Streams<'_>) -> io::Result<()> {
    Ok(())
}

async fn subscribe(
    session: &mut Session,
    run_id: &str,
    after_seq: Option<u64>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let mut params = json_map(json!({"run_id": run_id}));
    if let Some(after_seq) = after_seq {
        params.insert("after_seq".to_owned(), Value::from(after_seq));
    }
    session
        .connection
        .call(OperationName::RunWatch.as_str(), params, None)
        .await
        .map(|response| response.result.unwrap_or_default())
        .map_err(ClientError::into_error)
}

/// A run's state on stderr, as human mode notes it.
fn note_state(streams: &mut Streams<'_>, state: Option<&str>) -> io::Result<()> {
    writeln!(streams.stderr, "state: {}", state.unwrap_or("-"))
}

/// A flow's step row that changed, on stderr: `step: ` and the row as `run steps` writes it
/// ([`step_line`]).
fn note_step(streams: &mut Streams<'_>, data: &Map<String, Value>) -> io::Result<()> {
    let empty = Map::new();
    let row = data.get("row").and_then(Value::as_object).unwrap_or(&empty);
    writeln!(streams.stderr, "step: {}", step_line(row))
}

/// A stream the CLI couldn't write to; the run goes on in the runtime.
fn unwritable() -> Box<ProtocolError> {
    registry::error(
        "internal_error",
        "The CLI couldn't write the run's output.",
        None,
        json!({"incident": "output_write"}),
    )
}

fn subscription_id(result: &Map<String, Value>) -> String {
    result
        .get("subscription_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Passes the subscription's events on until `run.ended`, an interrupt, or a failure.
async fn pump(
    session: &mut Session,
    subscription: &str,
    json: bool,
    streams: &mut Streams<'_>,
    mut interrupt: Option<&mut Signal>,
) -> Watched {
    loop {
        let next = match interrupt.as_mut() {
            Some(interrupt) => tokio::select! {
                next = session.connection.next_event() => next,
                _ = interrupt.recv() => return Watched::Interrupted,
            },
            None => session.connection.next_event().await,
        };
        let event = match next {
            Ok(Some(event)) => event,
            Ok(None) => {
                return Watched::Failed(
                    ClientError::Protocol("the runtime closed the connection".to_owned())
                        .into_error(),
                );
            }
            Err(error) => return Watched::Failed(error.into_error()),
        };
        if event.subscription.as_deref() != Some(subscription) {
            continue;
        }
        let state = || {
            event
                .data
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let shown = match EventName::ALL
            .iter()
            .find(|name| name.as_str() == event.event)
        {
            Some(EventName::RunState) => {
                if json {
                    write_event(streams.stdout, CliEvent::RunState, &event.data)
                } else {
                    note_state(streams, state().as_deref())
                }
            }
            Some(EventName::RunOutput) => {
                if json {
                    write_event(streams.stdout, CliEvent::RunOutput, &event.data)
                } else {
                    match event
                        .data
                        .get("chunk")
                        .cloned()
                        .and_then(|chunk| serde_json::from_value::<Chunk>(chunk).ok())
                    {
                        Some(chunk) => render_chunk(&chunk, streams),
                        None => Ok(()),
                    }
                }
            }
            Some(EventName::RunStep) => {
                if json {
                    write_event(streams.stdout, CliEvent::RunStep, &event.data)
                } else {
                    note_step(streams, &event.data)
                }
            }
            Some(EventName::RunEnded) => return Watched::Ended(state()),
            Some(EventName::SubscriptionEnded) => {
                return Watched::Failed(registry::error(
                    "internal_error",
                    format!(
                        "The runtime ended the watch before the run ended ({}).",
                        event
                            .data
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("-")
                    ),
                    None,
                    json!({"incident": "subscription_ended"}),
                ));
            }
            _ => Ok(()),
        };
        if shown.is_err() {
            // A reader that went away takes nothing more; the run goes on in the runtime.
            return Watched::Failed(unwritable());
        }
        let _ = streams.stdout.flush();
    }
}

#[cfg(test)]
mod tests {
    use overcoil_protocol::credential::Credential;
    use overcoil_protocol::ops::ClientKind;
    use overcoil_runtime::platform;

    use super::*;
    use crate::client::testing::{example, expected, fake_credential, fake_endpoint, temp_dir};
    use crate::client::{ClientIdentity, Connection};

    /// The run the protocol examples watch.
    const RUN_ID: &str = "run_01j8x4a0b2c4d6e8f0g2h4j6k8";

    /// What `run --follow` wrote on stdout and stderr, how it ended and the operations it sent,
    /// for a run that was already `running` when the watch began: `run.watch` reports `running`,
    /// and its events are the protocol example's after that state.
    async fn follow_a_running_run(name: &str, json: bool) -> (Outcome, String, String, Vec<Value>) {
        follow(name, json, RUN_ID, Map::new(), |request| {
            let mut response = example("run-watch", request);
            response["result"]["state"] = json!("running");
            let events = expected("run-watch")["events"].as_array().unwrap().clone();
            let after_running = events.into_iter().filter(|event| {
                !(event["event"] == "run.state" && event["data"]["state"] == "running")
            });
            std::iter::once(response).chain(after_running).collect()
        })
        .await
    }

    /// The flow's run `spec/protocol/fixtures/flows.json` watches.
    const FLOW_RUN_ID: &str = "run_01j9f1a0b2c4d6e8f0g2h4j6k8";

    /// What `run --follow` of a flow's run wrote, as [`follow_a_running_run`] answers: the watch
    /// answers as the `run-watch-flow-run` case of `flows.json`, its `run.step` events included.
    async fn follow_a_flow(name: &str, json: bool) -> (Outcome, String, String, Vec<Value>) {
        follow(name, json, FLOW_RUN_ID, Map::new(), |request| {
            let flows = overcoil_fixtures::Manifest::load("protocol", "flows").unwrap();
            let case = flows
                .cases
                .iter()
                .find(|case| case.name == "run-watch-flow-run")
                .unwrap();
            let expected = case.expected().unwrap();
            let mut response = expected["response"].clone();
            response["id"] = request["id"].clone();
            let events = expected["events"].as_array().unwrap().clone();
            std::iter::once(response).chain(events).collect()
        })
        .await
    }

    /// What `run --follow` of `run_id` wrote on stdout and stderr, how it ended and the
    /// operations it sent, once `run.request` answered with `requested`, with `watch` answering
    /// its `run.watch`.
    async fn follow(
        name: &str,
        json: bool,
        run_id: &str,
        requested: Map<String, Value>,
        watch: fn(&Map<String, Value>) -> Vec<Value>,
    ) -> (Outcome, String, String, Vec<Value>) {
        let dir = temp_dir(name);
        let socket = dir.join("p.sock");
        let endpoint = fake_endpoint(&socket, move |_, request| match request["op"].as_str() {
            Some("session.hello") => vec![example("session-hello", request)],
            Some("session.authenticate") => vec![example("session-authenticate", request)],
            Some("run.watch") => watch(request),
            Some("run.status") => vec![example("run-status", request)],
            op => panic!("an operation `run --follow` doesn't send: {op:?}"),
        })
        .await;
        let mut connection = Connection::open(&socket, platform::current_uid())
            .await
            .unwrap();
        let identity = ClientIdentity {
            kind: ClientKind::Cli,
            name: "cli".to_owned(),
            version: "0.1.0".to_owned(),
            run_context: None,
        };
        let hello = connection.hello(&identity).await.unwrap();
        let credential: Credential = serde_json::from_str(&fake_credential("cli")).unwrap();
        let authenticated = connection.authenticate(&credential, &hello).await.unwrap();
        let mut session = Session {
            connection,
            hello,
            principal: authenticated.principal,
            operations: authenticated.operations,
        };
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let outcome = run(
            &mut session,
            run_id,
            Outcome::ok("run", requested),
            json,
            &mut Streams {
                stdin: &mut io::empty(),
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
        )
        .await;
        drop(session);
        let ops = endpoint
            .await
            .unwrap()
            .into_iter()
            .map(|request| request["op"].clone())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        (
            outcome,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
            ops,
        )
    }

    /// No `run.state` event says `running`, so the note of the state the watch began at is the
    /// only one, and it comes before every state after it.
    #[tokio::test]
    async fn human_mode_notes_the_state_the_watch_began_at_first() {
        let (outcome, stdout, stderr, ops) =
            follow_a_running_run("follow-began-human", false).await;
        assert_eq!(stderr, "state: running\nstate: succeeded\n");
        assert_eq!(stdout, "Hi\n");
        assert_eq!(outcome.state.as_deref(), Some("succeeded"));
        assert_eq!(
            ops,
            [
                "session.hello",
                "session.authenticate",
                "run.watch",
                "run.status"
            ]
        );
    }

    /// With no run named by the request's result, JSON mode carries the subscription's events
    /// alone, so the state the watch began at is in no event document.
    #[tokio::test]
    async fn json_mode_writes_the_events_alone() {
        let (outcome, stdout, stderr, _) = follow_a_running_run("follow-began-json", true).await;
        assert_eq!(stderr, "");
        let events: Vec<(String, Value)> = stdout
            .lines()
            .map(|line| {
                let document: Value = serde_json::from_str(line).unwrap();
                (
                    document["event"].as_str().unwrap().to_owned(),
                    document["data"].clone(),
                )
            })
            .collect();
        let names: Vec<&str> = events.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["run.output", "run.state"]);
        assert_eq!(events[1].1["state"], "succeeded");
        assert_eq!(outcome.state.as_deref(), Some("succeeded"));
    }

    /// JSON mode opens with the state `run.request` answered with, as the `run.state` event the
    /// request's commit would have sent, so a run that waits for Touch ID says so at once: the
    /// protocol examples' request answers `awaiting_confirmation`, and its watch, which began once
    /// the run was `queued`, sends only the changes after that.
    #[tokio::test]
    async fn json_mode_opens_with_the_state_the_request_answered_with() {
        let requested = expected("run-request")["response"]["result"]
            .as_object()
            .unwrap()
            .clone();
        let (outcome, stdout, stderr, _) = follow(
            "follow-requested-json",
            true,
            RUN_ID,
            requested.clone(),
            |request| {
                let response = example("run-watch", request);
                let events = expected("run-watch")["events"].as_array().unwrap().clone();
                std::iter::once(response).chain(events).collect()
            },
        )
        .await;
        assert_eq!(stderr, "");
        let documents: Vec<Value> = stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let states: Vec<&str> = documents
            .iter()
            .filter(|document| document["event"] == "run.state")
            .map(|document| document["data"]["state"].as_str().unwrap())
            .collect();
        assert_eq!(states, ["awaiting_confirmation", "running", "succeeded"]);
        assert_eq!(documents[0]["type"], "event");
        assert_eq!(
            documents[0]["data"],
            json!({
                "run_id": requested["run_id"],
                "command_id": requested["command"]["id"],
                "state": "awaiting_confirmation",
                "at": requested["requested_at"],
                "rejection": null,
            })
        );
        assert_eq!(outcome.state.as_deref(), Some("succeeded"));

        // Human mode notes the state the watch began at, as before, and no event.
        let (_, stdout, stderr, _) = follow(
            "follow-requested-human",
            false,
            RUN_ID,
            requested,
            |request| {
                let response = example("run-watch", request);
                let events = expected("run-watch")["events"].as_array().unwrap().clone();
                std::iter::once(response).chain(events).collect()
            },
        )
        .await;
        assert_eq!(stderr, "state: queued\nstate: running\nstate: succeeded\n");
        assert_eq!(stdout, "Hi\n");
    }

    /// A flow's run: JSON mode writes each `run.step` event as its own document, carrying the
    /// row unchanged, before the flow's `run.state`.
    #[tokio::test]
    async fn json_mode_writes_a_flows_step_events() {
        let (_, stdout, stderr, _) = follow_a_flow("follow-flow-json", true).await;
        assert_eq!(stderr, "");
        let documents: Vec<Value> = stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let names: Vec<&str> = documents
            .iter()
            .filter(|document| document["type"] == "event")
            .map(|document| document["event"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["run.step", "run.step", "run.step", "run.state"]);
        assert_eq!(documents[1]["data"]["row"]["step"], "remove");
        assert_eq!(documents[1]["data"]["row"]["offer_state"], "open");
    }

    /// A flow's run in human mode: each step row that changed is noted on stderr between the
    /// states, as `run steps` writes the row.
    #[tokio::test]
    async fn human_mode_notes_a_flows_steps() {
        let (_, stdout, stderr, _) = follow_a_flow("follow-flow-human", false).await;
        assert_eq!(stdout, "");
        assert_eq!(
            stderr,
            "state: running\nstep: archive\tsettled\tran\t-\tsucceeded\tcomplete\n\
             step: remove\tsettled\toffered\tperson_offer\t-\t-\n\
             step: note\tsettled\tran\t-\tsucceeded\t-\nstate: succeeded\n"
        );
    }
}
