//! Prepare or execute a current Git branch rename.

use std::io;
use std::io::Write;

use crate::cmds::Cmd;

mod cmds;

#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let mut stdout = io::stdout();

    match Cmd::from_env(&mut io::stderr())? {
        Cmd::Help(help) => write!(stdout, "{}", help.text())?,
        Cmd::Pick => cmds::pick::run(&mut stdout)?,
        Cmd::Install => cmds::install::run(&mut stdout)?,
        Cmd::InitZsh => cmds::init::run(&mut stdout)?,
        Cmd::Rename(branch_name) => cmds::rename::run(&branch_name, &mut stdout)?,
    }

    Ok(())
}
