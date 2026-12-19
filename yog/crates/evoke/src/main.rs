//! Format, lint, build, and deploy workspace binaries and Nvim libs.
//!
//! # Errors
//! - Cargo commands or file copy operations fail.
#![feature(exit_status_error)]

use std::io;
use std::io::Write;

mod cargo_metadata;
mod cmds;

/// Format, lint, build, and deploy workspace binaries and Nvim libs.
#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let mut stdout = io::stdout();

    match cmds::Cmd::from_env(&mut io::stderr())? {
        cmds::Cmd::Help(help) => write!(stdout, "{}", help.text())?,
        cmds::Cmd::Ci(command) => command.run(&ytil_sys::dir::get_workspace_root()?)?,
        cmds::Cmd::Local(mut args) => cmds::local::run(&mut args, &mut stdout)?,
    }

    Ok(())
}
