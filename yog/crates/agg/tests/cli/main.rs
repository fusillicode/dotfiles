use std::io;
use std::io::Write;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;

mod artifact;
mod branch_name;
#[cfg(unix)]
mod run_checks;
mod sync_harness;
mod tok;

fn agg_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_agg"))
}

fn run_with_input(mut command: Command, input: &[u8]) -> io::Result<Output> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("child stdin unavailable"))?
        .write_all(input)?;
    child.wait_with_output()
}
