use std::io;
use std::path::PathBuf;

use rootcause::report;

use crate::cmds::Cmd;

mod cmds;

#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    match Cmd::from_env()? {
        Cmd::Help(help) => print!("{}", help.text()),
        Cmd::SessionsList => cmds::sessions::list::run(&home_dir()?)?,
        Cmd::SessionsListJson(args) => cmds::sessions::list::run_json(&args, &home_dir()?)?,
        Cmd::CodexCompact => cmds::codex::compact::run()?,
        Cmd::Artifact(opts) => cmds::artifact::run(&opts)?,
        Cmd::RunChecks(args) => {
            let status = cmds::run_checks::run(&args, &mut io::stdout().lock(), &mut io::stderr().lock())?;
            if status != 0 {
                std::process::exit(status);
            }
        }
        Cmd::SyncHarness(options) => cmds::sync_harness::run(
            &options,
            &home_dir()?,
            &mut io::stdout().lock(),
            &mut io::stderr().lock(),
        )?,
        Cmd::Tok(options) => cmds::tok::run(&options)?,
    }
    Ok(())
}

fn home_dir() -> rootcause::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| report!("HOME environment variable is not set"))
}
