//! The Overcoil engine: what happens between a bound invocation and its outcome.
//!
//! This crate is responsible for input binding, preparation, the `argv` and `bash` runners,
//! environment profiles and outcomes. It holds the shapes those responsibilities read and write:
//! the environment profile from `spec/environment/`, and the result file, the saved example case
//! and the results diagnostic from `spec/results/`.
//!
//! The types carry no validation. Reading a file, resolving a deliverable, evaluating an assertion
//! and composing an environment are behavior the contracts define and this crate implements.
//!
//! [`bind`] applies a command's parameter declarations to supplied values, [`paths`] resolves
//! the working directory and checks path inputs against the file system, reading nothing
//! inside a protected location of [`locations`] unless the runtime holds Full Disk Access,
//! [`argv`] turns an
//! `argv` block into arguments and resolves its executable, [`bash`] turns a `bash` block into
//! the bundled Bash's invocation, [`environment`] builds a run's environment from nothing and
//! checks it against the [`protected`] names, [`preview`] describes the invocation all of those
//! would give without starting anything, [`redact`] replaces a run's known values in its output,
//! [`capture`] bounds what an output stream keeps, and
//! [`process`] spawns the command and observes what it did. Only [`process`] starts a command,
//! [`bash::version`] asks the bundled Bash for its version, and [`probe::run`] starts an agent
//! CLI for a `doctor` probe. [`recipes`] reads the agent CLI recipes, and [`findings`] scans a
//! command file for what `check` warns about, and [`advisories`] for the notes the review
//! shows beside the executable text; [`slots`] warns about a secret slot this Mac lacks. [`result`] reads what a run wrote to its result
//! file, with the strict [`json`] reading and the [`deliverable`] path rules, and [`artifacts`]
//! decides what a run's artifact directory keeps. [`values`] checks a command's outputs and a
//! service's readiness value against their declarations after redaction, and [`ready`] follows a
//! service's readiness file across checks. [`inputs`] writes the files a version 2 command's
//! `json` parameters reach it through, and [`scratch`] creates and removes a flow's scratch
//! folder, and [`flow_result`] composes what a flow's run reports from how its steps settled.
//! [`example`] reads a saved example case, and [`verify`] judges a verification's
//! assertions, repetitions and cases from data alone, and what a verification binds `dry_run` to.
#![forbid(unsafe_code)]

pub mod advisories;
pub mod argv;
pub mod artifacts;
pub mod bash;
pub mod bind;
pub mod capture;
pub mod deliverable;
pub mod diagnostic;
pub mod environment;
pub mod example;
pub mod findings;
pub mod flow_result;
pub mod inputs;
pub mod json;
pub mod locations;
pub mod paths;
pub mod preview;
pub mod probe;
pub mod process;
pub mod profile;
pub mod protected;
pub mod ready;
pub mod recipes;
pub mod redact;
pub mod result;
pub mod scratch;
pub(crate) mod shell;
pub mod slots;
pub mod values;
pub mod verify;
