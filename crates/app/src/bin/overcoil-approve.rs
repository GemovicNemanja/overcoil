//! The trusted backend without a window: lists the catalogue, approves or rejects one command,
//! lists the runs waiting for a confirmation and answers one, and reports and recovers from
//! integrity lockdown, over the approval channel, so the loop from proposal to a confirmed run
//! and a recovery can be exercised without the app's window (`ARCHITECTURE.md` section 4.5).
//!
//! ```text
//! overcoil-approve [--support <dir>] list
//! overcoil-approve [--support <dir>] approve <command id> --policy <policy> [--scope any_valid] [--target-param <name>]...
//! overcoil-approve [--support <dir>] reject <command id> --note <text>
//! overcoil-approve [--support <dir>] pending
//! overcoil-approve [--support <dir>] confirm <run id> --fingerprint <hex> [--target-value <name>=<value>]... [--target-label <text>]
//! overcoil-approve [--support <dir>] decline <run id> --fingerprint <hex>
//! overcoil-approve [--support <dir>] status
//! overcoil-approve [--support <dir>] recover <retrust|reset>
//! ```
//!
//! `confirm` sends the fingerprint `pending` showed, so it confirms only the invocation that was
//! read. `recover` prints the payload it asks presence for on standard error before the dialog,
//! so the cause is seen before the person authenticates.
//!
//! Everything below `main` compiles only under `debug_assertions`, the same gate the runtime's
//! debug-only paths use: a release build of this target is the stub in `main`, which refuses to
//! run, so no release artifact carries an approval-channel client but the app. What lets a
//! debug build through the runtime's peer check is the signature `scripts/sign-debug-backend.sh`
//! applies; an unsigned or ad-hoc build is refused like any other process.
#![forbid(unsafe_code)]

use std::process::ExitCode;

#[cfg(debug_assertions)]
mod debug {
    use std::path::PathBuf;
    use std::process::ExitCode;

    use serde_json::{Value, json};

    use overcoil_app::approval::ApprovalClient;
    use overcoil_app::bindings::now;
    use overcoil_app::client::Paths;
    use overcoil_protocol::decisions::{
        AdmissionDecision, ConfirmRunChoice, DecisionChallengeParams, DecisionConfirmRunParams,
        RecoveryDecision, RecoveryResolution, RunAnswer, TargetResponse,
    };
    use overcoil_protocol::ops::RunPolicy;
    use overcoil_protocol::presence::{
        PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceChallenge, PresenceMethod,
    };

    const _: () = assert!(
        cfg!(debug_assertions),
        "the trusted backend without a window exists only in debug builds"
    );

    const VERSION: &str = env!("CARGO_PKG_VERSION");
    const USAGE: &str = "usage: overcoil-approve [--support <dir>] list\n       overcoil-approve [--support <dir>] approve <command id> --policy <confirm|allow_scoped|confirm_target> [--scope any_valid] [--target-param <name>]...\n       overcoil-approve [--support <dir>] reject <command id> --note <text>\n       overcoil-approve [--support <dir>] pending\n       overcoil-approve [--support <dir>] confirm <run id> --fingerprint <hex> [--target-value <name>=<value>]... [--target-label <text>]\n       overcoil-approve [--support <dir>] decline <run id> --fingerprint <hex>\n       overcoil-approve [--support <dir>] status\n       overcoil-approve [--support <dir>] recover <retrust|reset>";

    enum Command {
        List,
        Approve {
            command_id: String,
            policy: RunPolicy,
            scope: Option<Value>,
            target_params: Vec<String>,
        },
        Reject {
            command_id: String,
            note: String,
        },
        Pending,
        Answer {
            run_id: String,
            answer: RunAnswer,
            fingerprint: String,
            target: Option<TargetResponse>,
        },
        Status,
        Recover {
            resolution: RecoveryResolution,
        },
    }

    struct Args {
        support: Option<PathBuf>,
        command: Command,
    }

    fn parse(args: &[String]) -> Result<Args, String> {
        let mut support = None;
        let mut positional: Vec<String> = Vec::new();
        let mut policy = None;
        let mut scope = None;
        let mut target_params = Vec::new();
        let mut note = None;
        let mut fingerprint = None;
        let mut target_values = std::collections::BTreeMap::new();
        let mut target_label = None;
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--support" => {
                    support = Some(PathBuf::from(
                        iter.next().ok_or("--support needs a directory")?,
                    ));
                }
                "--policy" => {
                    let name = iter.next().ok_or("--policy needs a policy")?;
                    policy = Some(
                        RunPolicy::ALL
                            .iter()
                            .copied()
                            .find(|p| p.as_str() == name)
                            .ok_or_else(|| format!("unknown policy {name}"))?,
                    );
                }
                "--scope" => {
                    let kind = iter.next().ok_or("--scope needs a kind")?;
                    if kind != "any_valid" {
                        return Err("only the any_valid scope can be given here".to_owned());
                    }
                    scope = Some(json!({"kind": "any_valid"}));
                }
                "--target-param" => {
                    target_params.push(iter.next().ok_or("--target-param needs a name")?.clone());
                }
                "--note" => note = Some(iter.next().ok_or("--note needs text")?.clone()),
                "--fingerprint" => {
                    fingerprint = Some(iter.next().ok_or("--fingerprint needs a value")?.clone());
                }
                "--target-value" => {
                    let pair = iter.next().ok_or("--target-value needs <name>=<value>")?;
                    let (name, value) = pair
                        .split_once('=')
                        .ok_or("--target-value takes <name>=<value>")?;
                    target_values.insert(name.to_owned(), value.to_owned());
                }
                "--target-label" => {
                    target_label = Some(iter.next().ok_or("--target-label needs text")?.clone());
                }
                other if other.starts_with("--") => return Err(format!("unknown option {other}")),
                other => positional.push(other.to_owned()),
            }
        }
        let command = match positional.as_slice() {
            [verb] if verb == "list" => Command::List,
            [verb, command_id] if verb == "approve" => Command::Approve {
                command_id: command_id.clone(),
                policy: policy.ok_or("approve needs --policy")?,
                scope,
                target_params,
            },
            [verb, command_id] if verb == "reject" => Command::Reject {
                command_id: command_id.clone(),
                note: note.ok_or("reject needs --note")?,
            },
            [verb] if verb == "pending" => Command::Pending,
            [verb] if verb == "status" => Command::Status,
            [verb, resolution] if verb == "recover" => Command::Recover {
                resolution: RecoveryResolution::ALL
                    .iter()
                    .copied()
                    .find(|r| r.as_str() == resolution)
                    .ok_or_else(|| format!("unknown resolution {resolution}"))?,
            },
            [verb, run_id] if verb == "confirm" || verb == "decline" => {
                let answer = if verb == "confirm" {
                    RunAnswer::Confirm
                } else {
                    RunAnswer::Decline
                };
                let target = match (target_values.is_empty(), target_label) {
                    (true, None) => None,
                    (false, None) => Some(TargetResponse::Inputs {
                        values: target_values,
                    }),
                    (true, Some(text)) => Some(TargetResponse::Label { text }),
                    (false, Some(_)) => {
                        return Err("give --target-value or --target-label, not both".to_owned());
                    }
                };
                Command::Answer {
                    run_id: run_id.clone(),
                    answer,
                    fingerprint: fingerprint.ok_or("confirm and decline need --fingerprint")?,
                    target,
                }
            }
            _ => {
                return Err(
                    "expected list, approve <command id>, reject <command id>, pending, confirm <run id>, decline <run id>, status or recover <retrust|reset>"
                        .to_owned(),
                );
            }
        };
        Ok(Args { support, command })
    }

    /// The calling process's user ID, from the platform.
    fn own_uid() -> Result<u32, String> {
        #[cfg(target_os = "macos")]
        {
            Ok(overcoil_platform_macos::process::current_uid())
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata("/proc/self")
                .map(|meta| meta.uid())
                .map_err(|e| format!("/proc/self: {e}"))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Err("this platform has no way to read the process's user".to_owned())
        }
    }

    /// `~/Library/Application Support/Overcoil` from the user database, on macOS; elsewhere
    /// `--support` is required.
    fn default_support() -> Result<PathBuf, String> {
        #[cfg(target_os = "macos")]
        {
            overcoil_platform_macos::process::login_home()
                .map(|home| Paths::in_login_home(&home).support().to_path_buf())
                .map_err(|e| e.to_string())
        }
        #[cfg(not(target_os = "macos"))]
        {
            Err("--support is required on this platform".to_owned())
        }
    }

    /// The person's presence for one challenge, through the platform's dialog.
    fn assert_presence(challenge: &PresenceChallenge) -> Result<PresenceAssertion, String> {
        let method: Result<PresenceMethod, String> = {
            #[cfg(target_os = "macos")]
            {
                use overcoil_platform_macos::presence::{authenticate, reason_for};
                // The dialog closes before the challenge expires (`spec/policy/presence.md`).
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| {
                        i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
                    });
                let seconds = overcoil_protocol::time::parse_time(&challenge.expires_at)
                    .map_or(0, |expires| {
                        u64::try_from(expires.saturating_sub(now_ms) / 1000).unwrap_or(0)
                    });
                // This debug tool reads no settings; the runtime refuses a password assertion
                // when the settings file allows only Touch ID, and says so.
                authenticate(&reason_for(&challenge.decision_fingerprint), seconds, true)
                    .map_err(|e| e.to_string())
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err(format!(
                    "this platform has no presence dialog, so a decision that needs presence cannot be made here (challenge {})",
                    challenge.decision_fingerprint
                ))
            }
        };
        let method = method?;
        Ok(PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: challenge.challenge.clone(),
            decision_fingerprint: challenge.decision_fingerprint.clone(),
            method,
            authenticated_at: now(),
        })
    }

    fn run_command(args: Args) -> Result<Value, String> {
        let support = match args.support {
            Some(support) => support,
            None => default_support()?,
        };
        let socket = Paths::new(support).approval_socket();
        let mut client =
            ApprovalClient::connect(&socket, own_uid()?, VERSION).map_err(|e| e.to_string())?;
        match args.command {
            Command::List => {
                let listing = client
                    .call("command.list", json!({}))
                    .map_err(|e| e.to_string())?;
                Ok(Value::Object(listing))
            }
            Command::Approve {
                command_id,
                policy,
                scope,
                target_params,
            } => {
                let shown = client
                    .call("command.show", json!({"command": command_id}))
                    .map_err(|e| e.to_string())?;
                let digest = |member: &str| {
                    shown
                        .get(member)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| format!("the command has no {member}; is it valid?"))
                };
                let target = (!target_params.is_empty())
                    .then(|| json!({"kind": "inputs", "params": target_params}));
                let decision = AdmissionDecision {
                    command_id,
                    executable_digest: digest("executable_digest")?,
                    schema_digest: digest("schema_digest")?,
                    policy,
                    scope: scope.and_then(|v| v.as_object().cloned()),
                    target: target.and_then(|v| v.as_object().cloned()),
                    profiles: Vec::new(),
                    secret_grants: Vec::new(),
                    examples_override: false,
                    children: None,
                    step_grants: None,
                    approve_children: Vec::new(),
                    reacknowledge: Vec::new(),
                };
                let presence = if policy == RunPolicy::AllowScoped {
                    let issued = client.challenge(&decision).map_err(|e| e.to_string())?;
                    Some(assert_presence(&issued.challenge)?)
                } else {
                    None
                };
                let admitted = client
                    .admit(&decision, presence)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(admitted).map_err(|e| e.to_string())
            }
            Command::Reject { command_id, note } => {
                let rejected = client
                    .reject(&command_id, &note)
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(rejected).map_err(|e| e.to_string())
            }
            Command::Pending => {
                let pending = client.pending().map_err(|e| e.to_string())?;
                serde_json::to_value(pending).map_err(|e| e.to_string())
            }
            Command::Answer {
                run_id,
                answer,
                fingerprint,
                target,
            } => {
                // A confirmation carries the presence the run's challenge asks for, which a
                // `touch_id` run's needs; a decline authorizes nothing and carries none.
                let presence = match answer {
                    RunAnswer::Confirm => {
                        let issued = client
                            .challenge_for(&DecisionChallengeParams::confirm_run(
                                ConfirmRunChoice {
                                    run_id: run_id.clone(),
                                    invocation_fingerprint: fingerprint.clone(),
                                },
                            ))
                            .map_err(|e| e.to_string())?;
                        Some(assert_presence(&issued.challenge)?)
                    }
                    RunAnswer::Decline => None,
                };
                let answered = client
                    .confirm_run(&DecisionConfirmRunParams {
                        run_id,
                        answer,
                        invocation_fingerprint: fingerprint,
                        target,
                        presence,
                    })
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(answered).map_err(|e| e.to_string())
            }
            Command::Status => {
                let status = client
                    .call("runtime.status", json!({}))
                    .map_err(|e| e.to_string())?;
                Ok(Value::Object(status))
            }
            Command::Recover { resolution } => {
                let decision = RecoveryDecision { resolution };
                let issued = client
                    .challenge_for(&DecisionChallengeParams::recover(decision))
                    .map_err(|e| e.to_string())?;
                eprintln!(
                    "overcoil-approve: recovering with {}",
                    issued.payload.clone().map_or(Value::Null, Value::Object)
                );
                let presence = assert_presence(&issued.challenge)?;
                let recovered = client
                    .recover(decision, Some(presence))
                    .map_err(|e| e.to_string())?;
                serde_json::to_value(recovered).map_err(|e| e.to_string())
            }
        }
    }

    pub fn run() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let args = match parse(&args) {
            Ok(args) => args,
            Err(message) => {
                eprintln!("overcoil-approve: {message}\n{USAGE}");
                return ExitCode::from(2);
            }
        };
        match run_command(args) {
            Ok(value) => {
                println!("{value}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("overcoil-approve: {message}");
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> ExitCode {
    #[cfg(debug_assertions)]
    {
        debug::run()
    }
    #[cfg(not(debug_assertions))]
    {
        eprintln!(
            "overcoil-approve exists only in debug builds; human decisions are made in the app"
        );
        ExitCode::from(2)
    }
}
