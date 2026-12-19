use std::io;
use std::io::Write;

use crate::cmds::Cmd;

mod cmds;

#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();

    match Cmd::from_env(&mut stderr)? {
        Cmd::Help(help) => write!(stdout, "{}", help.text())?,
        Cmd::Issue => {
            ytil_gh::log_into_github()?;
            cmds::issue::run(&mut stdout)?;
        }
        Cmd::Pr => {
            ytil_gh::log_into_github()?;
            cmds::pr::run(&mut stdout)?;
        }
        Cmd::Branch => {
            ytil_gh::log_into_github()?;
            cmds::branch::run(&mut stdout)?;
        }
        Cmd::List(args) => cmds::list::run(args, &mut stdout, &mut stderr)?,
    }

    Ok(())
}
