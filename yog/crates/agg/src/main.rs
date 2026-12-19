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
        Cmd::Sessiol => cmds::sessiol::run(&home_dir()?, &mut stdout)?,
        Cmd::Sessiolj(args) => cmds::sessiolj::run(&args, &home_dir()?, &mut stdout, &mut stderr)?,
        Cmd::Codexomp => cmds::codexomp::run(&mut stdout)?,
        Cmd::Arty(opts) => cmds::arty::run(&opts, &mut stdout.lock())?,
        Cmd::Brancho(opts) => cmds::brancho::run(&opts, &mut stdout.lock())?,
        Cmd::Checku(args) => {
            let status = cmds::checku::run(&args, &mut stdout.lock(), &mut stderr.lock())?;

            if status != 0 {
                std::process::exit(status);
            }
        }
        Cmd::Syncha(options) => {
            cmds::syncha::run(&options, &home_dir()?, &mut stdout.lock(), &mut stderr.lock())?;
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
