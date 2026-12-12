use std::io;
use std::io::Write;
use std::path::PathBuf;

use rootcause::report;

use crate::cmds::Cmd;

mod cmds;

#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();

    match Cmd::from_env(&mut stderr)? {
        Cmd::Help(help) => write!(stdout, "{}", help.text())?,
        Cmd::SessionsList => cmds::sessions::list::run(&home_dir()?, &mut stdout)?,
        Cmd::SessionsListJson(args) => cmds::sessions::list::run_json(&args, &home_dir()?, &mut stdout, &mut stderr)?,
        Cmd::CodexCompact => cmds::codex::compact::run(&mut stdout)?,
        Cmd::Artifact(opts) => cmds::artifact::run(&opts, &mut stdout.lock())?,
        Cmd::BranchName(opts) => cmds::branch_name::run(&opts, &mut stdout.lock())?,
        Cmd::RunChecks(args) => {
            let status = cmds::run_checks::run(&args, &mut stdout.lock(), &mut stderr.lock())?;
            if status != 0 {
                std::process::exit(status);
            }
        }
        Cmd::SyncHarness(options) => {
            cmds::sync_harness::run(&options, &home_dir()?, &mut stdout.lock(), &mut stderr.lock())?;
        }
        Cmd::Tok(options) => cmds::tok::run(&options, &mut stdout)?,
    }
    Ok(())
}

fn home_dir() -> rootcause::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| report!("HOME environment variable is not set"))
}
