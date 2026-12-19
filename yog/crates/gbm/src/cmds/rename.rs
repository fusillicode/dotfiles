use std::io::Write;

use owo_colors::OwoColorize;
use ytil_git::branch;

pub fn run(branch_name: &str, stdout: &mut impl Write) -> rootcause::Result<()> {
    branch::rename_current(branch_name, None)?;
    writeln!(stdout, "{} {}", ">".magenta().bold(), branch_name.bold())?;

    Ok(())
}
