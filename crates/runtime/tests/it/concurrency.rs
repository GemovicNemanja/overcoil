//! Concurrency over the real socket (`ARCHITECTURE.md` section 5.6, `spec/policy/gates.json`): the
//! running limit and the queue, the per-command overlap check and a command the person allowed
//! parallel runs, and nested-run rejection by process ancestry on both endpoints
//! (`spec/protocol/principals.md`), with a real process inside a real run as the caller.

#![cfg(debug_assertions)]

use crate::support;

use std::path::Path;
use std::process::Command;

use overcoil_runtime::gates::{QUEUE_LIMIT, RUNNING_LIMIT};
use overcoil_runtime::serve::Running;
use overcoil_runtime::support::Paths;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp, outlasting, start_runtime, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A command that runs until `release` exists, so it holds a running slot for as long as the
    /// test needs it. It is [`outlasting`], so a slow machine never ends a held run and frees its
    /// slot before the test releases it.
    pub fn hold(suffix: &str, name: &str, release: &Path) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            "while [ ! -e \"$0\" ]; do /bin/sleep 0.05; done",
            release.to_string_lossy(),
        ]))
        .unwrap();
        outlasting(variant(suffix, name, &argv))
    }

    /// Admits each command under `allow_scoped` for any valid input.
    pub fn admit_all(temp: &Temp, commands: &[(&str, &[u8])]) {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes) in commands {
            temp.write_command(name, bytes);
            temp.admit(
                &mut store,
                &format!("{name}.md"),
                bytes,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
    }

    /// The person allows a command parallel runs on the approval endpoint.
    pub async fn allow_parallel_runs(running: &Running, command_id: &str) {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let allowed = app
            .call(
                "decision.command_settings",
                json!({"command_id": command_id, "allow_parallel_runs": true}),
                None,
            )
            .await;
        assert!(allowed.ok, "{:?}", allowed.error);
    }

    pub async fn request(
        client: &mut Client,
        command: &str,
        request_id: &str,
    ) -> Map<String, Value> {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{request_id}: {:?}", response.error);
        response.result.unwrap()
    }

    pub async fn refused(client: &mut Client, command: &str, request_id: &str) -> (String, Value) {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        let error = response.error.expect("a refusal");
        (error.code, Value::Object(error.details))
    }

    pub async fn wait_for_state(client: &mut Client, run_id: &str, state: &str) {
        for _ in 0..200 {
            let run = client
                .call("run.status", json!({"run_id": run_id}), None)
                .await
                .result
                .unwrap();
            if run["run"]["state"] == state {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("the run {run_id} never reached {state}");
    }

    pub async fn stdout_of(client: &mut Client, run_id: &str) -> String {
        let output = client
            .call("run.output", json!({"run_id": run_id}), None)
            .await
            .result
            .unwrap();
        output["chunks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|chunk| chunk["stream"] == "stdout")
            .map(|chunk| chunk["data"].as_str().unwrap())
            .collect()
    }

    /// A client written in Perl, so it can run inside a run: it waits until `go` exists, then,
    /// in a process it forks when asked to, connects to the socket, sends one hello and prints
    /// the payload of the frame that answers it. Perl is used because every supported platform
    /// ships it at `/usr/bin/perl` and the run's environment carries nothing else to connect
    /// with.
    pub const PERL_CLIENT: &str = "use IO::Socket::UNIX; \
        my ($socket, $hello, $go, $fork) = @ARGV; \
        select(undef, undef, undef, 0.05) until -e $go; \
        if ($fork) { my $child = fork(); die qq{fork: $!} unless defined $child; \
          if ($child) { waitpid($child, 0); exit($? >> 8); } } \
        my $s = IO::Socket::UNIX->new(Peer => $socket) or die qq{connect: $!}; \
        print $s pack(q{N}, length $hello) . $hello; \
        read($s, my $head, 4) == 4 or die q{no answer}; \
        read($s, my $body, unpack(q{N}, $head)); \
        print $body;";

    /// A `session.hello` that sends no run context, so only ancestry can refuse it.
    pub fn hello(kind: &str) -> String {
        json!({
            "protocol": 1,
            "type": "request",
            "id": "1",
            "op": "session.hello",
            "params": {
                "versions": [1],
                "client": {"kind": kind, "name": null, "version": "0"},
                "caller": {"run_context": null}
            }
        })
        .to_string()
    }

    /// The command that runs [`PERL_CLIENT`] against `socket`.
    pub fn perl_command(
        suffix: &str,
        name: &str,
        socket: &Path,
        kind: &str,
        go: &Path,
        fork: bool,
    ) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/usr/bin/perl",
            "-e",
            PERL_CLIENT,
            socket.to_string_lossy(),
            hello(kind),
            go.to_string_lossy(),
            if fork { "1" } else { "0" },
        ]))
        .unwrap();
        variant(suffix, name, &argv)
    }

    /// The same client run by the test itself, outside any run, on a blocking thread so the
    /// runtime in this process keeps serving.
    pub async fn hello_from_outside(socket: &Path, kind: &str, go: &Path) -> Value {
        let mut command = Command::new("/usr/bin/perl");
        command
            .arg("-e")
            .arg(PERL_CLIENT)
            .arg(socket)
            .arg(hello(kind))
            .arg(go)
            .arg("0")
            .env_clear();
        let out = tokio::task::spawn_blocking(move || command.output().unwrap())
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

use helpers::*;

#[tokio::test]
async fn the_running_limit_the_queue_and_the_overlap_check_hold_with_parallel_runs_allowed() {
    let temp = Temp::new();
    let release = temp.root.join("release");
    let parallel = hold("0100", "parallel", &release);
    let single = hold("0101", "single", &release);
    admit_all(&temp, &[("parallel", &parallel), ("single", &single)]);
    let running = start_runtime(&temp).await;
    allow_parallel_runs(&running, "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0100").await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    // A command the person allowed parallel runs takes every running slot at once.
    let mut runs = Vec::new();
    for index in 0..RUNNING_LIMIT {
        let run = request(&mut client, "parallel", &format!("p-{index}")).await;
        runs.push(run["run_id"].as_str().unwrap().to_owned());
    }
    for run_id in &runs {
        wait_for_state(&mut client, run_id, "running").await;
    }

    // The next run of the other command waits in the queue, and while it waits that command
    // refuses a second run with `already_running`, naming the run it has.
    let waiting = request(&mut client, "single", "s-1").await;
    assert_eq!(waiting["state"], "queued");
    let waiting_id = waiting["run_id"].as_str().unwrap().to_owned();
    let (code, details) = refused(&mut client, "single", "s-2").await;
    assert_eq!(code, "already_running");
    assert_eq!(details["active_run_id"], waiting_id.as_str());
    let busy = details["run_id"].as_str().unwrap().to_owned();
    runs.push(waiting_id);

    // Parallel runs fill the rest of the queue, and the run past it is refused with
    // `queue_full` and recorded, whichever command it is for.
    for index in 1..QUEUE_LIMIT {
        let run = request(&mut client, "parallel", &format!("q-{index}")).await;
        assert_eq!(run["state"], "queued", "q-{index}");
        runs.push(run["run_id"].as_str().unwrap().to_owned());
    }
    let (code, details) = refused(&mut client, "parallel", "full-1").await;
    assert_eq!(code, "queue_full");
    assert_eq!(details["limit"], QUEUE_LIMIT);
    let full = details["run_id"].as_str().unwrap().to_owned();
    for run_id in [&busy, &full] {
        let run = client.wait_for_run(run_id).await;
        assert_eq!(run["state"], "rejected", "{run:?}");
        assert_eq!(run["process_outcome"], Value::Null, "nothing spawned");
    }

    // Once released, every admitted run starts and succeeds, the queued ones included.
    std::fs::write(&release, b"").unwrap();
    for run_id in &runs {
        let run = client.wait_for_run(run_id).await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
    }
    running.stop().await;
}

#[tokio::test]
async fn a_process_inside_a_run_is_refused_on_both_endpoints_by_its_ancestry() {
    let temp = Temp::new();
    let go = temp.root.join("go");
    let paths = Paths::under(&temp.support);
    let (protocol, approval) = (paths.protocol_socket, paths.approval_socket);
    let inside_protocol = perl_command("0200", "inside-protocol", &protocol, "cli", &go, true);
    let inside_approval = perl_command("0201", "inside-approval", &approval, "app", &go, false);
    admit_all(
        &temp,
        &[
            ("inside-protocol", &inside_protocol),
            ("inside-approval", &inside_approval),
        ],
    );
    let running = start_runtime(&temp).await;
    assert_eq!(running.protocol_socket(), protocol);
    assert_eq!(running.approval_socket(), approval);
    let mut client = Client::connect(&protocol).await;
    assert!(client.authenticate(&temp.credential()).await.ok);

    // Each run is past its start before its process connects, so the runtime has recorded the
    // process the connection descends from.
    let first = request(&mut client, "inside-protocol", "n-1").await;
    let second = request(&mut client, "inside-approval", "n-2").await;
    let first = first["run_id"].as_str().unwrap().to_owned();
    let second = second["run_id"].as_str().unwrap().to_owned();
    wait_for_state(&mut client, &first, "running").await;
    wait_for_state(&mut client, &second, "running").await;
    std::fs::write(&go, b"").unwrap();

    // A child of the run's process on the protocol endpoint, and the run's process itself on
    // the approval endpoint, neither sending a run context.
    for run_id in [&first, &second] {
        let run = client.wait_for_run(run_id).await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
        let answer: Value = serde_json::from_str(&stdout_of(&mut client, run_id).await).unwrap();
        assert_eq!(answer["ok"], false, "{answer}");
        assert_eq!(answer["error"]["code"], "nested_runs_unsupported");
        assert_eq!(answer["error"]["details"], json!({"signal": "ancestry"}));
    }

    // The same client outside any run is accepted on both endpoints.
    for (socket, kind) in [(&protocol, "cli"), (&approval, "app")] {
        let answer = hello_from_outside(socket, kind, &go).await;
        assert_eq!(answer["ok"], true, "{kind}: {answer}");
    }
    running.stop().await;
}
