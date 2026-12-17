//! The `overcoil` command-line tool.
//!
//! This crate is responsible for the offline `check` command, the runtime client commands, the
//! foreground runtime `serve`, and the `mcp` subcommand. It is a thin client of the local
//! protocol: it reads files through the `format` crate, speaks the `protocol` crate's shapes, and
//! never spawns a command, writes the store or reaches a human decision. The [`eval`] harness
//! behind the separate `overcoil-eval` binary starts only the agent command a person names.
//!
//! Every document the CLI writes in JSON mode is a `protocol` crate type, and every exit code comes
//! from `spec/protocol/errors.json`. [`run_cli`] takes a command line from argv to an exit code
//! with every stream and the support directory supplied, so the binary and the tests run the same
//! code, and [`client`] is the protocol client with no command-line concern in it.
#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;

pub mod args;
pub mod client;
pub mod commands;
pub mod document;
pub mod eval;
pub mod inputs;
pub mod registry;

use args::{Command, EditArgs, Invocation, Usage};
use document::Outcome;

/// The CLI's own version, reported by `--version` and sent in `session.hello`.
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The protocol versions this client speaks, in ascending order.
pub const PROTOCOL_VERSIONS: &[u32] = &[overcoil_protocol::PROTOCOL_VERSION];

/// The CLI JSON output versions this client writes.
pub const OUTPUT_VERSIONS: &[u32] = &[overcoil_protocol::cli_output::CLI_OUTPUT_VERSION];

/// The principal a client command acts as when neither `--client` nor `OVERCOIL_CLIENT` names one.
pub const DEFAULT_CLIENT: &str = "cli";

/// What the CLI reads from its environment: exactly the variables `spec/protocol/cli.md` names
/// for a client. Nothing else from the environment reaches the CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    /// `OVERCOIL_CLIENT`, when set and non-empty.
    pub client: Option<String>,
    /// `OC_RUN_ID`, sent unchanged as the caller's run context.
    pub run_context: Option<String>,
}

impl Environment {
    /// Reads the two variables from the process environment.
    pub fn from_process() -> Self {
        Self {
            client: std::env::var("OVERCOIL_CLIENT")
                .ok()
                .filter(|name| !name.is_empty()),
            run_context: std::env::var("OC_RUN_ID").ok(),
        }
    }
}

/// Where the runtime keeps its endpoints and the credential files: `<support>` of
/// `spec/protocol/transport.md`, computed from the user database by the binary and supplied by a
/// test. An error is the reason the user database couldn't be read, reported only by the commands
/// that need the directory.
#[derive(Debug)]
pub struct Host {
    pub support: Result<PathBuf, String>,
    /// Whether standard input is a terminal, which `secret add` refuses, since a value typed
    /// there is echoed.
    pub stdin_terminal: bool,
}

/// The process streams, injected so a test captures every byte.
pub struct Streams<'a> {
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
}

/// Runs one command line and returns the process exit code.
pub fn run_cli(
    argv: &[OsString],
    environment: &Environment,
    host: &Host,
    streams: &mut Streams<'_>,
) -> i32 {
    let json = args::json_mode(argv);
    let invocation = match args::parse(argv) {
        Ok(invocation) => invocation,
        Err(usage) => {
            let outcome = usage_outcome(&usage);
            return document::write(&outcome, json, streams, |_, _| Ok(()));
        }
    };
    if let Some(requested) = invocation.schema
        && !OUTPUT_VERSIONS.contains(&requested)
    {
        let outcome = Outcome::error(
            invocation.command.name(),
            registry::error(
                "unsupported_schema",
                format!(
                    "This CLI writes JSON output version {}.",
                    OUTPUT_VERSIONS[0]
                ),
                None,
                serde_json::json!({"requested": requested, "supported": OUTPUT_VERSIONS}),
            ),
        );
        return document::write(&outcome, json, streams, |_, _| Ok(()));
    }
    match &invocation.command {
        Command::Help => {
            let _ = streams.stdout.write_all(args::HELP.as_bytes());
            0
        }
        Command::Version => {
            let outcome = commands::version::outcome();
            document::write(&outcome, json, streams, commands::version::render)
        }
        Command::Check { paths, examples } => {
            let outcome = commands::check::run(paths, examples.as_deref(), streams.stdin);
            document::write(&outcome, json, streams, commands::check::render)
        }
        Command::Format { path } => {
            let outcome = commands::check::format(path);
            document::write(&outcome, json, streams, commands::check::render_format)
        }
        Command::Serve(serve) => commands::serve::run(serve, host, streams),
        Command::Mcp => {
            let name = invocation
                .client
                .clone()
                .or_else(|| environment.client.clone())
                .unwrap_or_else(|| commands::mcp::DEFAULT_CLIENT.to_owned());
            commands::mcp::run(
                host.support.clone(),
                name,
                environment.run_context.clone(),
                streams,
            )
        }
        Command::Preview(preview) => {
            let inputs_json = match &preview.inputs_json {
                Some(source) => match inputs::read_inputs_json(source, streams.stdin) {
                    Ok(object) => Some(object),
                    Err(error) => {
                        let outcome = Outcome::error("preview", error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
                None => None,
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::preview::request(preview, inputs_json, &context));
            document::write(&outcome, json, streams, commands::preview::render)
        }
        Command::Run(run) => {
            let inputs_json = match &run.inputs_json {
                Some(source) => match inputs::read_inputs_json(source, streams.stdin) {
                    Ok(object) => Some(object),
                    Err(error) => {
                        let outcome = Outcome::error("run", error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
                None => None,
            };
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error("run", error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::run::request(
                run,
                inputs_json,
                request_id,
                &context,
                json,
                streams,
            ));
            if run.follow {
                document::write(&outcome, json, streams, commands::follow::render_run)
            } else {
                document::write(&outcome, json, streams, commands::run::render_request)
            }
        }
        Command::List(args) => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::catalogue::list(args, &context));
            document::write(&outcome, json, streams, commands::catalogue::render_list)
        }
        Command::Show(args) => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::catalogue::show(args, &context));
            document::write(&outcome, json, streams, commands::catalogue::render_show)
        }
        Command::Repair(args) => {
            let note = match args
                .note_file
                .as_deref()
                .map(|file| commands::proposals::read_text("--note-file", file, streams.stdin))
            {
                None => None,
                Some(Ok(note)) => Some(note),
                Some(Err(error)) => {
                    let outcome = Outcome::error("repair", error);
                    return document::write(&outcome, json, streams, |_, _| Ok(()));
                }
            };
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error("repair", error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::repair::build(args, note, request_id, &context));
            document::write(&outcome, json, streams, commands::repair::render_build)
        }
        Command::Examples { command } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::examples::list(command, &context));
            document::write(&outcome, json, streams, commands::examples::render_list)
        }
        Command::VerifyStatus { verification_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::examples::status(verification_id, &context));
            document::write(
                &outcome,
                json,
                streams,
                commands::examples::render_verification,
            )
        }
        Command::ExamplePut(_) | Command::ExampleRemove(_) | Command::Verify(_) => {
            let name = invocation.command.name();
            let files = match &invocation.command {
                Command::ExamplePut(args) => match commands::examples::read_case_dir(&args.dir) {
                    Ok(files) => files,
                    Err(error) => {
                        let outcome = Outcome::error(name, error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
                _ => Vec::new(),
            };
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error(name, error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            match &invocation.command {
                Command::ExamplePut(args) => {
                    let outcome =
                        block_on(commands::examples::put(args, files, request_id, &context));
                    document::write(&outcome, json, streams, commands::examples::render_write)
                }
                Command::ExampleRemove(args) => {
                    let outcome = block_on(commands::examples::remove(args, request_id, &context));
                    document::write(&outcome, json, streams, commands::examples::render_write)
                }
                Command::Verify(args) => {
                    let outcome = block_on(commands::examples::verify(args, request_id, &context));
                    document::write(
                        &outcome,
                        json,
                        streams,
                        commands::examples::render_verification,
                    )
                }
                _ => 1,
            }
        }
        Command::RepairShow { repair_package_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::repair::show(repair_package_id, &context));
            document::write(&outcome, json, streams, commands::repair::render_show)
        }
        Command::RunStatus { run_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::run::status(run_id, &context));
            document::write(&outcome, json, streams, commands::run::render_status)
        }
        Command::New(_) | Command::Edit(_) | Command::Adopt(_) | Command::Archive(_) => {
            let name = invocation.command.name();
            let content = match &invocation.command {
                Command::New(args) => Some(("--file", &args.file)),
                Command::Edit(EditArgs {
                    edits: Some(edits), ..
                }) => Some(("--edits", edits)),
                Command::Edit(EditArgs {
                    file: Some(file), ..
                }) => Some(("--file", file)),
                _ => None,
            }
            .map(|(option, file)| commands::proposals::read_text(option, file, streams.stdin))
            .transpose();
            let content = match content {
                Ok(content) => content.unwrap_or_default(),
                Err(error) => {
                    let outcome = Outcome::error(name, error);
                    return document::write(&outcome, json, streams, |_, _| Ok(()));
                }
            };
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error(name, error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(async {
                match &invocation.command {
                    Command::New(args) => {
                        commands::proposals::new(args, content, request_id, &context).await
                    }
                    Command::Edit(args) => {
                        commands::proposals::edit(args, content, request_id, &context).await
                    }
                    Command::Adopt(args) => {
                        commands::proposals::adopt(args, request_id, &context).await
                    }
                    Command::Archive(args) => {
                        commands::proposals::archive(args, request_id, &context).await
                    }
                    _ => Outcome::error(name, registry::simple("internal_error", "unreachable")),
                }
            });
            document::write(&outcome, json, streams, commands::proposals::render)
        }
        Command::ExportStatus => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::export::status(&context));
            document::write(&outcome, json, streams, commands::export::render_status)
        }
        Command::ExportRaycast => {
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error("export raycast", error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::export::raycast(request_id, &context));
            document::write(&outcome, json, streams, commands::export::render_raycast)
        }
        Command::KeyRecord { command_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::export::key_record(command_id, &context));
            document::write(&outcome, json, streams, |_, _| Ok(()))
        }
        Command::ClientList => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::clients::list(&context));
            document::write(&outcome, json, streams, commands::clients::render_list)
        }
        Command::ClientRequestAccess => {
            let name = invocation.command.name();
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error(name, error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::requests::request_access(request_id, &context));
            document::write(&outcome, json, streams, commands::requests::render_request)
        }
        Command::ClientEnroll(args) => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::clients::enroll(args, &context, streams.stderr));
            document::write(&outcome, json, streams, commands::clients::render_enroll)
        }
        Command::Doctor { probes } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::doctor::run(probes, &context));
            document::write(&outcome, json, streams, commands::doctor::render)
        }
        Command::Log(args) => {
            let context = client_context(&invocation, environment, host);
            let mut from_files = None;
            let outcome = block_on(async {
                let read = commands::log::read(args, &context).await;
                from_files = read.from_files;
                read.outcome
            });
            if let Some(dir) = &from_files {
                let _ = writeln!(
                    streams.stderr,
                    "no runtime answered, so this read the log files in {} itself",
                    dir.display()
                );
            }
            document::write(&outcome, json, streams, commands::log::render)
        }
        Command::RunCancel {
            run_id,
            step,
            items,
        } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::run::cancel(
                run_id,
                step.as_deref(),
                items,
                &context,
            ));
            document::write(&outcome, json, streams, commands::run::render_cancel)
        }
        Command::RunSteps {
            run_id,
            limit,
            cursor,
        } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::run::steps(
                run_id,
                *limit,
                cursor.as_deref(),
                &context,
            ));
            document::write(&outcome, json, streams, commands::run::render_steps)
        }
        Command::Offers {
            run_id,
            limit,
            cursor,
        } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::run::offers(
                run_id.as_deref(),
                *limit,
                cursor.as_deref(),
                &context,
            ));
            document::write(&outcome, json, streams, commands::run::render_offers)
        }
        Command::Results { run_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::results::get(run_id, &context));
            document::write(&outcome, json, streams, commands::results::render)
        }
        Command::Artifacts(args) => {
            let context = client_context(&invocation, environment, host);
            match (&args.name, &args.output) {
                (Some(name), Some(output)) => {
                    let outcome = match commands::artifacts::Sink::open(output, streams.stdout) {
                        Ok(sink) => block_on(commands::artifacts::read(args, name, sink, &context)),
                        Err(error) => Outcome::error("artifacts", error),
                    };
                    document::write(&outcome, json, streams, commands::artifacts::render_read)
                }
                _ => {
                    let outcome = block_on(commands::artifacts::list(args, &context));
                    document::write(&outcome, json, streams, commands::artifacts::render_list)
                }
            }
        }
        Command::State(args) => {
            let context = client_context(&invocation, environment, host);
            match (&args.path, &args.output) {
                (Some(path), Some(output)) => {
                    let outcome = match commands::artifacts::Sink::open(output, streams.stdout) {
                        Ok(sink) => {
                            block_on(commands::artifacts::read_state(args, path, sink, &context))
                        }
                        Err(error) => Outcome::error("state", error),
                    };
                    document::write(
                        &outcome,
                        json,
                        streams,
                        commands::artifacts::render_state_read,
                    )
                }
                _ => {
                    let outcome = block_on(commands::artifacts::list_state(args, &context));
                    document::write(
                        &outcome,
                        json,
                        streams,
                        commands::artifacts::render_state_list,
                    )
                }
            }
        }
        Command::ProfileSave(_) | Command::ProfileDelete { .. } | Command::RequestCreate(_) => {
            let name = invocation.command.name();
            let written = match &invocation.command {
                Command::ProfileSave(args) => {
                    commands::proposals::read_text("--file", &args.file, streams.stdin)
                }
                Command::RequestCreate(args) => commands::proposals::read_text(
                    "--decision-json",
                    &args.decision_json,
                    streams.stdin,
                ),
                _ => Ok(String::new()),
            };
            let written = match written {
                Ok(written) => written,
                Err(error) => {
                    let outcome = Outcome::error(name, error);
                    return document::write(&outcome, json, streams, |_, _| Ok(()));
                }
            };
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error(name, error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            match &invocation.command {
                Command::ProfileSave(args) => {
                    let outcome = block_on(commands::requests::profile_save(
                        args, &written, request_id, &context,
                    ));
                    document::write(&outcome, json, streams, commands::requests::render_profile)
                }
                Command::ProfileDelete {
                    name,
                    expect_revision,
                } => {
                    let outcome = block_on(commands::requests::profile_delete(
                        name,
                        *expect_revision,
                        request_id,
                        &context,
                    ));
                    document::write(&outcome, json, streams, commands::requests::render_profile)
                }
                Command::RequestCreate(args) => {
                    let outcome = block_on(commands::requests::request_create(
                        args, &written, request_id, &context,
                    ));
                    document::write(&outcome, json, streams, commands::requests::render_request)
                }
                _ => 1,
            }
        }
        Command::SecretAdd { slot } => {
            let outcome = match commands::requests::typed_value(host.stdin_terminal, streams.stdin)
            {
                Ok(value) => {
                    let context = client_context(&invocation, environment, host);
                    block_on(commands::requests::secret_add(slot, value, &context))
                }
                Err(error) => Outcome::error("secret add", error),
            };
            document::write(&outcome, json, streams, commands::requests::render_request)
        }
        Command::SecretImport(decision) => {
            let request_id = match invocation.request_id.clone() {
                Some(request_id) => request_id,
                None => match commands::run::new_request_id() {
                    Ok(request_id) => request_id,
                    Err(error) => {
                        let outcome = Outcome::error("secret import", error);
                        return document::write(&outcome, json, streams, |_, _| Ok(()));
                    }
                },
            };
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::requests::secret_import(
                decision, request_id, &context,
            ));
            document::write(&outcome, json, streams, commands::requests::render_request)
        }
        Command::RequestStatus { request_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::requests::request_status(request_id, &context));
            document::write(&outcome, json, streams, commands::requests::render_request)
        }
        Command::ScheduleList { command } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::schedules::list(command.as_deref(), &context));
            document::write(&outcome, json, streams, commands::schedules::render_list)
        }
        Command::ScheduleShow { schedule_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::schedules::show(schedule_id, &context));
            document::write(&outcome, json, streams, commands::schedules::render_show)
        }
        Command::History(args) => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::history::list(args, &context));
            document::write(&outcome, json, streams, commands::history::render)
        }
        Command::Problems(args) => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::problems::list(args, &context));
            document::write(&outcome, json, streams, commands::problems::render_list)
        }
        Command::ProblemShow { problem_id } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::problems::show(problem_id, &context));
            document::write(&outcome, json, streams, commands::problems::render_show)
        }
        Command::RootList => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::configuration::roots(&context));
            document::write(
                &outcome,
                json,
                streams,
                commands::configuration::render_roots,
            )
        }
        Command::ProfileList => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::configuration::profiles(&context));
            document::write(
                &outcome,
                json,
                streams,
                commands::configuration::render_profiles,
            )
        }
        Command::SecretList => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::configuration::secrets(&context));
            document::write(
                &outcome,
                json,
                streams,
                commands::configuration::render_secrets,
            )
        }
        Command::RetentionShow { command } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::configuration::retention(
                command.as_deref(),
                &context,
            ));
            document::write(
                &outcome,
                json,
                streams,
                commands::configuration::render_retention,
            )
        }
        Command::ProfileShow { name } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::configuration::profile(name, &context));
            document::write(
                &outcome,
                json,
                streams,
                commands::configuration::render_profile,
            )
        }
        Command::RunOutput {
            run_id,
            after_seq,
            follow: false,
        } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::run::output(run_id, *after_seq, &context));
            document::write(&outcome, json, streams, commands::run::render_output)
        }
        Command::RunOutput {
            run_id,
            after_seq,
            follow: true,
        } => {
            let context = client_context(&invocation, environment, host);
            let outcome = block_on(commands::follow::output(
                run_id, *after_seq, &context, json, streams,
            ));
            document::write(&outcome, json, streams, commands::follow::render_output)
        }
    }
}

fn usage_outcome(usage: &Usage) -> Outcome {
    Outcome::error(
        usage.command,
        registry::error(
            "usage_error",
            usage.message.clone(),
            None,
            serde_json::json!({"argument": usage.argument}),
        ),
    )
}

fn client_context(
    invocation: &Invocation,
    environment: &Environment,
    host: &Host,
) -> commands::run::Context {
    let name = invocation
        .client
        .clone()
        .or_else(|| environment.client.clone())
        .unwrap_or_else(|| DEFAULT_CLIENT.to_owned());
    commands::run::Context {
        support: host.support.clone(),
        identity: client::ClientIdentity {
            kind: overcoil_protocol::ops::ClientKind::Cli,
            name,
            version: CLI_VERSION.to_owned(),
            run_context: environment.run_context.clone(),
        },
    }
}

/// Runs a client command to completion on a runtime of its own. The client commands are short
/// conversations on one socket, so one thread serves them.
fn block_on<F: Future<Output = Outcome>>(future: F) -> Outcome {
    match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime.block_on(future),
        Err(error) => Outcome::error(
            "run",
            registry::error(
                "internal_error",
                format!("The CLI couldn't start its event loop: {error}."),
                None,
                serde_json::json!({"incident": "event_loop"}),
            ),
        ),
    }
}
