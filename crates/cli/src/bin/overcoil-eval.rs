//! The `overcoil-eval` binary: the authoring evaluation harness behind `make eval`. It is not
//! part of the app bundle.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use overcoil_cli::Streams;
use overcoil_cli::eval::command;
use overcoil_runtime::platform;
use overcoil_runtime::support::support_dir;

fn main() {
    let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
    // As for `overcoil`, the support directory comes from the user database, never from the
    // environment or a flag.
    let support = platform::login_user()
        .map(|user| support_dir(&user))
        .map_err(|error| error.to_string());
    let server_program = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("overcoil-eval"));
    let code = command::main(
        &argv,
        support,
        server_program,
        &mut Streams {
            stdin: &mut io::stdin(),
            stdout: &mut io::stdout(),
            stderr: &mut io::stderr(),
        },
    );
    std::process::exit(code);
}
