//! `overcoil run`, `run status`, `run output` and `run cancel`: requesting, observing and
//! cancelling runs over the protocol endpoint. `run --wait` polls `run.status` until the run reaches a terminal state,
//! the polling path `spec/protocol/envelopes.md` allows, and an interrupt while waiting asks the
//! runtime to cancel the run and exits with `interrupted`.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::signal::unix::{Signal, SignalKind, signal};

use overcoil_protocol::envelope::{Chunk, Encoding, ProtocolError, Stream};
use overcoil_protocol::ops::{CommandShowResult, OperationName, RunOutputResult};
use overcoil_runtime::platform;

use crate::args::RunArgs;
use crate::client::{self, ClientError, ClientIdentity, Session};
use crate::commands::{follow, history};
use crate::document::{Outcome, TERMINAL_STATES};
use crate::{Streams, inputs, registry};

/// How often a waiting `run` asks for the run's status.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// What a client command needs to reach the runtime.
#[derive(Debug)]
pub struct Context {
    pub support: Result<PathBuf, String>,
    pub identity: ClientIdentity,
}

/// A lowercase random UUID for a submission the caller didn't name.
pub fn new_request_id() -> Result<String, Box<ProtocolError>> {
    let mut bytes = [0u8; 16];
    platform::random_bytes(&mut bytes).map_err(|error| {
        registry::error(
            "internal_error",
            format!("No random bytes for a request ID: {error}."),
            None,
            json!({"incident": "random"}),
        )
    })?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

pub(crate) async fn session(context: &Context) -> Result<Session, Box<ProtocolError>> {
    let support = context
        .support
        .as_ref()
        .map_err(|reason| ClientError::Support(reason.clone()).into_error())?;
    client::open_session(support, &context.identity)
        .await
        .map_err(ClientError::into_error)
}

fn run_id_of(error: &ProtocolError) -> Option<String> {
    error
        .details
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `run <command> [inputs] [--wait | --follow] [--open | --show]`. With `--follow`, the run's
/// states and output reach `streams` as they happen, as event documents when `json` is set.
pub async fn request(
    args: &RunArgs,
    inputs_json: Option<Map<String, Value>>,
    request_id: String,
    context: &Context,
    json: bool,
    streams: &mut Streams<'_>,
) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("run", error),
    };
    let shown = session
        .connection
        .call(
            OperationName::CommandShow.as_str(),
            json_map(json!({"command": args.command})),
            None,
        )
        .await
        .and_then(|response| {
            client::typed::<CommandShowResult>(response.result.unwrap_or_default())
        });
    let shown = match shown {
        Ok(shown) => shown,
        Err(error) => return Outcome::error("run", error.into_error()),
    };
    let declared = shown
        .authored
        .map(|authored| authored.params)
        .unwrap_or_default();
    let inputs = match inputs::convert(&declared, &args.params, inputs_json) {
        Ok(inputs) => inputs,
        Err(error) => return Outcome::error("run", error),
    };
    let expected = args
        .expect_schema_digest
        .clone()
        .or(shown.core.schema_digest);
    let params = json_map(json!({
        "command": args.command,
        "inputs": inputs,
        "expected_schema_digest": expected,
    }));
    let response = match session
        .connection
        .call_raw(
            OperationName::RunRequest.as_str(),
            params,
            Some(&request_id),
        )
        .await
    {
        Ok(response) => response,
        Err(error) => return Outcome::error("run", error.into_error()),
    };
    let mut outcome = Outcome::ok("run", Map::new());
    outcome.request_id = response.request_id.clone();
    outcome.deduplicated = response.deduplicated;
    match (response.ok, response.result, response.error) {
        (true, Some(result), _) => {
            outcome.state = result
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned);
            outcome.run_id = result
                .get("run_id")
                .and_then(Value::as_str)
                .map(str::to_owned);
            outcome.body = Ok(result);
        }
        (_, _, Some(error)) => {
            outcome.run_id = run_id_of(&error);
            outcome.body = Err(Box::new(error));
            // A run refused at a gate is still recorded, and `--show` opens the app at it so
            // the person sees why.
            if args.show
                && let Some(run_id) = outcome.run_id.as_deref()
            {
                open_app(&mut session, run_id, "see it", streams).await;
            }
            return outcome;
        }
        _ => {
            outcome.body = Err(registry::simple(
                "internal_error",
                "The runtime answered run.request without a result or an error.",
            ));
            return outcome;
        }
    }
    let waits_for_confirmation = outcome.state.as_deref() == Some("awaiting_confirmation");
    let then = if waits_for_confirmation {
        "confirm it"
    } else {
        "see it"
    };
    if (args.show || (args.open && waits_for_confirmation))
        && let Some(run_id) = outcome.run_id.as_deref()
    {
        open_app(&mut session, run_id, then, streams).await;
    }
    let waits = (args.wait || args.follow)
        && outcome
            .state
            .as_deref()
            .is_some_and(|state| !TERMINAL_STATES.contains(&state));
    if !waits {
        return outcome;
    }
    let Some(run_id) = outcome.run_id.clone() else {
        return outcome;
    };
    if args.follow {
        return follow::run(&mut session, &run_id, outcome, json, streams).await;
    }
    wait(&mut session, &run_id, outcome).await
}

/// `--open` and `--show`: asks the runtime to show the run in the app (`app.open` with view
/// `run`). The document stays the run's, since the run was requested either way; when the app
/// can't be opened, stderr says so and the person opens it themselves to do `then`.
async fn open_app(session: &mut Session, run_id: &str, then: &str, streams: &mut Streams<'_>) {
    let opened = session
        .connection
        .call(
            OperationName::AppOpen.as_str(),
            json_map(json!({"view": "run", "target": {"run_id": run_id}})),
            None,
        )
        .await;
    if let Err(error) = opened {
        let error = error.into_error();
        let _ = writeln!(
            streams.stderr,
            "overcoil: the app was not opened at the run ({}): {} Open Overcoil to {then}.",
            error.code, error.message
        );
    }
}

/// Polls `run.status` until the run is terminal. The final document carries that result; an
/// interrupt asks the runtime to cancel the run first.
pub(crate) async fn wait(session: &mut Session, run_id: &str, mut outcome: Outcome) -> Outcome {
    let mut interrupt = signal(SignalKind::interrupt()).ok();
    loop {
        let response = session
            .connection
            .call(
                OperationName::RunStatus.as_str(),
                json_map(json!({"run_id": run_id})),
                None,
            )
            .await;
        let result = match response {
            Ok(response) => response.result.unwrap_or_default(),
            Err(error) => {
                outcome.body = Err(error.into_error());
                return outcome;
            }
        };
        let run = result.get("run").and_then(Value::as_object).cloned();
        let state = run
            .as_ref()
            .and_then(|run| run.get("state"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        outcome.state = state.clone();
        if state
            .as_deref()
            .is_some_and(|state| TERMINAL_STATES.contains(&state))
        {
            outcome.body = if state.as_deref() == Some("rejected") {
                Err(run
                    .as_ref()
                    .and_then(|run| run.get("rejection"))
                    .and_then(|rejection| serde_json::from_value(rejection.clone()).ok())
                    .map(Box::new)
                    .unwrap_or_else(|| {
                        registry::simple("internal_error", "A rejected run carries no rejection.")
                    }))
            } else {
                Ok(result)
            };
            return outcome;
        }
        let interrupted = match interrupt.as_mut() {
            Some(interrupt) => tokio::select! {
                _ = interrupt.recv() => true,
                _ = tokio::time::sleep(POLL_INTERVAL) => false,
            },
            None => {
                tokio::time::sleep(POLL_INTERVAL).await;
                false
            }
        };
        if interrupted {
            return cancel_after_interrupt(session, run_id, outcome, interrupt.as_mut()).await;
        }
    }
}

/// Sends `run.cancel` for the run and reports `interrupted`. Once the runtime has answered, the
/// wait goes on until the run ends, so the document's state is where the cancellation got: a
/// started run takes up to the grace period to stop. A second interrupt stops the wait at once,
/// and the runtime still carries the cancellation out.
pub(crate) async fn cancel_after_interrupt(
    session: &mut Session,
    run_id: &str,
    mut outcome: Outcome,
    mut interrupt: Option<&mut Signal>,
) -> Outcome {
    let cancel = session.connection.call(
        OperationName::RunCancel.as_str(),
        json_map(json!({"run_id": run_id})),
        None,
    );
    let answer = match interrupt.as_deref_mut() {
        // An answer that has already arrived is reported even when a second interrupt arrived
        // with it; one still outstanding is given up, and the document says it wasn't confirmed.
        Some(interrupt) => tokio::select! {
            biased;
            result = cancel => result.ok(),
            _ = interrupt.recv() => None,
        },
        None => cancel.await.ok(),
    };
    let acknowledged = answer.is_some();
    if let Some(state) = answer
        .and_then(|response| response.result)
        .and_then(|result| {
            result
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    {
        outcome.state = Some(state);
    }
    let mut ended = outcome
        .state
        .as_deref()
        .is_some_and(|state| TERMINAL_STATES.contains(&state));
    while acknowledged && !ended {
        let paused = match interrupt.as_deref_mut() {
            Some(interrupt) => tokio::select! {
                _ = interrupt.recv() => false,
                () = tokio::time::sleep(POLL_INTERVAL) => true,
            },
            None => {
                tokio::time::sleep(POLL_INTERVAL).await;
                true
            }
        };
        if !paused {
            break;
        }
        let Ok(response) = session
            .connection
            .call(
                OperationName::RunStatus.as_str(),
                json_map(json!({"run_id": run_id})),
                None,
            )
            .await
        else {
            break;
        };
        outcome.state = response
            .result
            .as_ref()
            .and_then(|result| result.get("run"))
            .and_then(|run| run.get("state"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or(outcome.state);
        ended = outcome
            .state
            .as_deref()
            .is_some_and(|state| TERMINAL_STATES.contains(&state));
    }
    outcome.body = Err(registry::error(
        "interrupted",
        interrupted_message(acknowledged, outcome.state.as_deref()),
        None,
        json!({"cancel_requested": acknowledged, "run_id": run_id}),
    ));
    outcome
}

/// What an interrupted wait says: whether the runtime answered the cancellation, and whether
/// the run had ended when the CLI stopped waiting.
fn interrupted_message(acknowledged: bool, state: Option<&str>) -> String {
    match (acknowledged, state) {
        (false, _) => "Interrupted; the runtime didn't confirm the cancellation.".to_owned(),
        (true, Some(state)) if TERMINAL_STATES.contains(&state) => {
            format!("Interrupted; cancellation was requested, and the run is now {state}.")
        }
        (true, _) => "Interrupted; cancellation was requested.".to_owned(),
    }
}

/// `run status <run>`.
pub async fn status(run_id: &str, context: &Context) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("run status", error),
    };
    let mut outcome = Outcome::ok("run status", Map::new());
    outcome.run_id = Some(run_id.to_owned());
    match session
        .connection
        .call(
            OperationName::RunStatus.as_str(),
            json_map(json!({"run_id": run_id})),
            None,
        )
        .await
    {
        Ok(response) => {
            let result = response.result.unwrap_or_default();
            outcome.state = result
                .get("run")
                .and_then(|run| run.get("state"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            outcome.body = Ok(result);
        }
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

/// `run cancel <run> [--step <step> [--item <n>]...]`: one `run.cancel`, with no request ID,
/// since repeating it is harmless. With a step, the step's runs in flight of the flow's run, one
/// instance when items name it. The document's state is the run's state afterwards.
pub async fn cancel(run_id: &str, step: Option<&str>, items: &[u16], context: &Context) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("run cancel", error),
    };
    let mut params = json_map(json!({"run_id": run_id}));
    if let Some(step) = step {
        params.insert("step".to_owned(), Value::from(step));
        if !items.is_empty() {
            params.insert("items".to_owned(), json!(items));
        }
    }
    let mut outcome = Outcome::ok("run cancel", Map::new());
    outcome.run_id = Some(run_id.to_owned());
    match session
        .connection
        .call(OperationName::RunCancel.as_str(), params, None)
        .await
    {
        Ok(response) => {
            let result = response.result.unwrap_or_default();
            outcome.state = result
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned);
            outcome.body = Ok(result);
        }
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

/// What a cancellation did to a run, in words.
fn cancel_words(result: &Map<String, Value>) -> &'static str {
    match result.get("cancel").and_then(Value::as_str) {
        Some("requested") => "cancellation requested",
        Some("already_requested") => "cancellation was already requested",
        Some("not_needed") => "the run had already ended",
        _ => "-",
    }
}

/// `run cancel` in human mode: the run, what the request did, and the run's state; with a step,
/// one line for each of its runs the request reached, or a line saying none was in flight.
pub fn render_cancel(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let Some(step_runs) = result.get("step_runs").and_then(Value::as_array) else {
        writeln!(
            streams.stdout,
            "{}: {}; state {}",
            text(result, "run_id"),
            cancel_words(result),
            text(result, "state")
        )?;
        match result.get("before_dispatch").and_then(Value::as_bool) {
            Some(true) => writeln!(streams.stdout, "no process started")?,
            Some(false) => writeln!(streams.stdout, "recorded after the run started")?,
            None => {}
        }
        return Ok(());
    };
    writeln!(
        streams.stdout,
        "{}: flow state {}",
        text(result, "run_id"),
        text(result, "state")
    )?;
    if step_runs.is_empty() {
        writeln!(streams.stdout, "no run of the step was in flight")?;
    }
    for run in step_runs.iter().filter_map(Value::as_object) {
        let when = match run.get("before_dispatch").and_then(Value::as_bool) {
            Some(true) => "; no process started",
            Some(false) => "; recorded after the run started",
            None => "",
        };
        writeln!(
            streams.stdout,
            "{}: {}; state {}{when}",
            text(run, "run_id"),
            cancel_words(run),
            text(run, "state")
        )?;
    }
    Ok(())
}

/// `run steps <run> [--limit <n>] [--cursor <c>]`: one page of `run.steps`.
pub async fn steps(
    run_id: &str,
    limit: Option<u64>,
    cursor: Option<&str>,
    context: &Context,
) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("run steps", error),
    };
    let mut params = json_map(json!({"run_id": run_id}));
    if limit.is_some() || cursor.is_some() {
        params.insert(
            "page".to_owned(),
            json!({"limit": limit.unwrap_or(50), "cursor": cursor}),
        );
    }
    let mut outcome = Outcome::ok("run steps", Map::new());
    outcome.run_id = Some(run_id.to_owned());
    match session
        .connection
        .call(OperationName::RunSteps.as_str(), params, None)
        .await
    {
        Ok(response) => {
            let result = response.result.unwrap_or_default();
            outcome.state = result
                .get("state")
                .and_then(Value::as_str)
                .map(str::to_owned);
            outcome.body = Ok(result);
        }
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

/// `run steps` in human mode: one line per row ([`step_line`]), then the next cursor on stderr
/// when there is one.
pub fn render_steps(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for row in history::items(result) {
        writeln!(streams.stdout, "{}", step_line(row))?;
    }
    history::more(result, streams)
}

/// A step row as human mode writes it, tab-separated: the step with its item indexes and its
/// lane, and for a settled row its settlement and reason, its run's state and its task status.
pub fn step_line(row: &Map<String, Value>) -> String {
    let items: Vec<String> = row
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(Value::to_string)
        .collect();
    let named = if items.is_empty() {
        text(row, "step").to_owned()
    } else {
        format!("{}[{}]", text(row, "step"), items.join(","))
    };
    let lane = text(row, "lane");
    if lane == "settled" {
        format!(
            "{named}\t{lane}\t{}\t{}\t{}\t{}",
            text(row, "settled"),
            text(row, "reason"),
            text(row, "run_state"),
            text(row, "task_status")
        )
    } else {
        format!("{named}\t{lane}")
    }
}

/// `offers [--run <run>] [--limit <n>] [--cursor <c>]`: one page of `offer.list`, what flows
/// left for the person. Taking an offer or answering a waiting step happens in the app.
pub async fn offers(
    run_id: Option<&str>,
    limit: Option<u64>,
    cursor: Option<&str>,
    context: &Context,
) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("offers", error),
    };
    let mut params = Map::new();
    if let Some(run_id) = run_id {
        params.insert("run_id".to_owned(), Value::from(run_id));
    }
    if limit.is_some() || cursor.is_some() {
        params.insert(
            "page".to_owned(),
            json!({"limit": limit.unwrap_or(50), "cursor": cursor}),
        );
    }
    let mut outcome = Outcome::ok("offers", Map::new());
    outcome.run_id = run_id.map(str::to_owned);
    match session
        .connection
        .call(OperationName::OfferList.as_str(), params, None)
        .await
    {
        Ok(response) => outcome.body = Ok(response.result.unwrap_or_default()),
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

/// `offers` in human mode: one line per item, its kind, the flow's name, the step with its item
/// indexes, the child's name, an offer's reason and when it ends; then the next cursor on stderr
/// when there is one. An offer's inputs are left to `--json`.
pub fn render_offers(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for item in history::items(result) {
        let items: Vec<String> = item
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(Value::to_string)
            .collect();
        let step = if items.is_empty() {
            text(item, "step").to_owned()
        } else {
            format!("{}[{}]", text(item, "step"), items.join(","))
        };
        let name = |member: &str| {
            item.get(member)
                .and_then(|summary| summary.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("-")
                .to_owned()
        };
        writeln!(
            streams.stdout,
            "{}\t{}\t{step}\t{}\t{}\t{}",
            text(item, "kind"),
            name("flow"),
            name("child"),
            text(item, "reason"),
            text(item, "expires_at")
        )?;
    }
    history::more(result, streams)
}

/// `run output <run> [--after-seq <n>]`.
pub async fn output(run_id: &str, after_seq: Option<u64>, context: &Context) -> Outcome {
    let mut session = match session(context).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("run output", error),
    };
    let mut params = json_map(json!({"run_id": run_id}));
    if let Some(after_seq) = after_seq {
        params.insert("after_seq".to_owned(), Value::from(after_seq));
    }
    let mut outcome = Outcome::ok("run output", Map::new());
    outcome.run_id = Some(run_id.to_owned());
    match session
        .connection
        .call(OperationName::RunOutput.as_str(), params, None)
        .await
    {
        Ok(response) => outcome.body = Ok(response.result.unwrap_or_default()),
        Err(error) => outcome.body = Err(error.into_error()),
    }
    outcome
}

pub(crate) fn json_map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("-")
}

/// `run` in human mode: the run and its state, or the final record when it waited.
pub fn render_request(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    if result.contains_key("run") {
        return render_status(result, streams);
    }
    writeln!(
        streams.stdout,
        "{}: {}",
        text(result, "run_id"),
        text(result, "state")
    )?;
    if let Some(expires) = result
        .get("confirmation_expires_at")
        .and_then(Value::as_str)
    {
        writeln!(
            streams.stdout,
            "confirm the run in Overcoil.app before {expires}"
        )?;
    }
    Ok(())
}

/// `run status` in human mode: the run record's main members, one per line.
pub fn render_status(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let Some(run) = result.get("run").and_then(Value::as_object) else {
        return Ok(());
    };
    let command = run.get("command").and_then(Value::as_object);
    writeln!(streams.stdout, "run: {}", text(run, "run_id"))?;
    if let Some(command) = command {
        writeln!(
            streams.stdout,
            "command: {}/{}",
            text(command, "root"),
            text(command, "name")
        )?;
    }
    writeln!(streams.stdout, "state: {}", text(run, "state"))?;
    for key in ["requested_at", "started_at", "ended_at"] {
        if let Some(at) = run.get(key).and_then(Value::as_str) {
            writeln!(streams.stdout, "{}: {at}", key.replace('_', " "))?;
        }
    }
    if let Some(process) = run.get("process_outcome").and_then(Value::as_object) {
        match process.get("exit_code") {
            Some(Value::Number(code)) => writeln!(streams.stdout, "exit code: {code}")?,
            _ => {
                if let Some(signal) = process.get("signal").and_then(Value::as_str) {
                    writeln!(streams.stdout, "signal: {signal}")?;
                }
                if let Some(error) = process.get("spawn_error").and_then(Value::as_str) {
                    writeln!(streams.stdout, "spawn error: {error}")?;
                }
            }
        }
    }
    if let Some(task) = run.get("task_outcome").and_then(Value::as_object) {
        writeln!(
            streams.stdout,
            "task outcome: {} (result file {})",
            task.get("status")
                .and_then(Value::as_str)
                .unwrap_or("not reported"),
            text(task, "result_file")
        )?;
    }
    if let Some(rejection) = run.get("rejection").and_then(Value::as_object) {
        writeln!(
            streams.stdout,
            "rejected: {} ({})",
            text(rejection, "message"),
            text(rejection, "code")
        )?;
    }
    Ok(())
}

/// `run output` in human mode: each chunk rendered on the stream it was captured from, with
/// control characters and bytes that aren't UTF-8 escaped as `\xHH`; gaps are noted on stderr.
pub fn render_output(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let output: RunOutputResult = match serde_json::from_value(Value::Object(result.clone())) {
        Ok(output) => output,
        Err(_) => return Ok(()),
    };
    for chunk in &output.chunks {
        render_chunk(chunk, streams)?;
    }
    if !output.complete {
        writeln!(
            streams.stderr,
            "output continues after sequence {}",
            output.next_seq
        )?;
    }
    Ok(())
}

/// One chunk on the stream it was captured from, escaped; a gap is noted on stderr.
pub(crate) fn render_chunk(chunk: &Chunk, streams: &mut Streams<'_>) -> io::Result<()> {
    match chunk {
        Chunk::Data {
            stream,
            encoding,
            data,
            ..
        } => {
            let bytes = match encoding {
                Encoding::Utf8 => data.as_bytes().to_vec(),
                Encoding::Base64 => decode_standard(data).unwrap_or_default(),
            };
            let rendered = escape_bytes(&bytes);
            match stream {
                Stream::Stdout => streams.stdout.write_all(rendered.as_bytes()),
                Stream::Stderr => streams.stderr.write_all(rendered.as_bytes()),
            }
        }
        Chunk::Gap { stream, length, .. } => writeln!(
            streams.stderr,
            "[{} bytes of {} omitted]",
            length,
            stream.as_str()
        ),
    }
}

/// Escapes control characters other than line feed and tab, `DEL`, the C1 controls and every
/// byte that isn't valid UTF-8 as `\xHH`.
pub fn escape_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                escape_text(text, &mut out);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                escape_text(String::from_utf8_lossy(&rest[..valid]).as_ref(), &mut out);
                let bad = error.error_len().unwrap_or(rest.len() - valid);
                for byte in &rest[valid..valid + bad] {
                    out.push_str(&format!("\\x{byte:02X}"));
                }
                rest = &rest[valid + bad..];
            }
        }
    }
    out
}

fn escape_text(text: &str, out: &mut String) {
    for c in text.chars() {
        let code = u32::from(c);
        if c == '\n' || c == '\t' {
            out.push(c);
        } else if code < 0x20 || (0x7f..=0x9f).contains(&code) {
            out.push_str(&format!("\\x{code:02X}"));
        } else {
            out.push(c);
        }
    }
}

/// Decodes the standard base64 alphabet with padding, as output chunks use it.
pub fn decode_standard(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let trimmed = text.trim_end_matches('=');
    if !text.len().is_multiple_of(4) || text.len() - trimmed.len() > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    let mut bits = 0u32;
    let mut count = 0u32;
    for byte in trimmed.bytes() {
        let value = ALPHABET.iter().position(|c| *c == byte)? as u32;
        bits = (bits << 6) | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push(((bits >> count) & 0xff) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interrupted_wait_says_how_far_the_cancellation_got() {
        assert_eq!(
            interrupted_message(false, Some("running")),
            "Interrupted; the runtime didn't confirm the cancellation."
        );
        assert_eq!(
            interrupted_message(true, Some("running")),
            "Interrupted; cancellation was requested."
        );
        assert_eq!(
            interrupted_message(true, Some("cancelled")),
            "Interrupted; cancellation was requested, and the run is now cancelled."
        );
        assert_eq!(
            interrupted_message(true, Some("succeeded")),
            "Interrupted; cancellation was requested, and the run is now succeeded."
        );
    }

    #[test]
    fn request_ids_are_lowercase_version_four_uuids() {
        let id = new_request_id().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
        assert_ne!(id, new_request_id().unwrap());
    }

    #[test]
    fn output_escapes_controls_and_invalid_bytes_but_keeps_text() {
        assert_eq!(escape_bytes(b"a\tb\nc"), "a\tb\nc");
        assert_eq!(escape_bytes(b"\x1b[31mred\x7f"), "\\x1B[31mred\\x7F");
        assert_eq!(escape_bytes("\u{85}x".as_bytes()), "\\x85x");
        assert_eq!(escape_bytes(b"ok\xff\xfeend"), "ok\\xFF\\xFEend");
        assert_eq!(escape_bytes("caf\u{e9}".as_bytes()), "caf\u{e9}");
    }

    #[test]
    fn standard_base64_decodes_with_padding() {
        assert_eq!(decode_standard("").unwrap(), b"");
        assert_eq!(decode_standard("Zg==").unwrap(), b"f");
        assert_eq!(decode_standard("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_standard("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_standard("+/8=").unwrap(), [0xfb, 0xff]);
        assert_eq!(decode_standard("Zg"), None);
        assert_eq!(decode_standard("Z-8="), None);
    }
}
