//! The `overcoil` binary: resolves what only the process knows, then runs the command line.

use std::ffi::OsString;
use std::io::{self, IsTerminal};

use overcoil_cli::{Environment, Host, Streams, run_cli};
use overcoil_runtime::platform;
use overcoil_runtime::support::support_dir;

fn main() {
    let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
    let environment = Environment::from_process();
    // The support directory comes from the user database, never from the environment, so an
    // inherited variable can't point the client at another socket.
    let host = Host {
        support: platform::login_user()
            .map(|user| support_dir(&user))
            .map_err(|error| error.to_string()),
        stdin_terminal: io::stdin().is_terminal(),
    };
    let code = run_cli(
        &argv,
        &environment,
        &host,
        &mut Streams {
            stdin: &mut io::stdin(),
            stdout: &mut io::stdout(),
            stderr: &mut io::stderr(),
        },
    );
    std::process::exit(code);
}
