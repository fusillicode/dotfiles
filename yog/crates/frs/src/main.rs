//! Local Rust repo maintenance commands.

use std::io;
use std::io::Write;

use ytil_sys::pico_args::Arguments;

use crate::cmds::Cmd;

mod cmds;

#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();

    match Cmd::from_env(&mut stderr)? {
        Cmd::Help(help) => write!(stdout, "{}", help.text())?,
        Cmd::Repo(args) => crate::cmds::repo::run(Arguments::from_vec(args), &mut stdout, &mut stderr)?,
        Cmd::Rsl(args) => {
            let output = crate::cmds::rsl::run(Arguments::from_vec(args), &mut stdout, &mut stderr)?;

            if output.is_empty() {
                return Ok(());
            }

            writeln!(stdout, "{}", output.render())?;

            if output.has_violations() {
                stdout.flush()?;
                std::process::exit(1);
            }
        }
    }

    Ok(())
}
