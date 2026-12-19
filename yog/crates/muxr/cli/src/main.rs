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
        Cmd::Sessions => cmds::sessions::run(&mut stdout, &mut stderr)?,
        Cmd::Start {
            session,
            external_layout,
        } => cmds::start::run(&session, external_layout)?,
    }

    Ok(())
}
