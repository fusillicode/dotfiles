//! Display file contents or long-list directories.
//!
//! # Errors
//! - Metadata retrieval or command execution fails.
#![feature(exit_status_error)]

use std::fs;
use std::io;
use std::io::Write;
use std::process::Command;

use rootcause::prelude::ResultExt;
use rootcause::report;
use ytil_sys::cli;
use ytil_sys::cli::Args;

/// Display file contents or long‑list directories.
#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let args = cli::get();

    if args.has_help() {
        writeln!(io::stdout(), "{}", include_str!("../help.txt"))?;

        return Ok(());
    }

    let Some(path) = args.first() else {
        writeln!(io::stderr(), "{}", include_str!("../help.txt"))?;

        return Err(report!("Missing path arg")).attach_with(|| format!("args={args:#?}"));
    };

    let metadata = fs::metadata(path)?;

    if metadata.is_dir() {
        return Ok(Command::new("ls")
            .args(["-llAtrh", "--color=always", path])
            .status()?
            .exit_ok()?);
    }

    if metadata.is_file() || metadata.is_symlink() {
        return Ok(Command::new("cat").args([path]).status()?.exit_ok()?);
    }

    Err(report!("Unsupported file type").attach(format!("path={path:?}")))
}
