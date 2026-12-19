//! Private muxr server runner.
//!
//! The public `muxr` binary remains the only user entrypoint. This separate process owns PTYs, session state, and
//! scrollback so the long-lived runtime does not inherit picker/UI-only CLI dependencies and memory attribution stays
//! clear while debugging server footprint.

use std::env;
use std::io;
use std::io::Write;
use std::process::ExitCode;

use muxr_core::ServerRunnerArgs;

fn main() -> io::Result<ExitCode> {
    if let Err(error) = run() {
        writeln!(io::stderr(), "{error:?}")?;

        return Ok(ExitCode::FAILURE);
    }

    Ok(ExitCode::SUCCESS)
}

fn run() -> rootcause::Result<()> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();

    let ServerRunnerArgs {
        external_layout,
        session,
    } = ServerRunnerArgs::parse(&args)?;

    muxr_server::serve_session(&session, external_layout)
}
