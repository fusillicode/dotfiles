//! Generate fake data strings from an enum façade over selected [`fake`] providers.
//!
//! # Errors
//! - Interactive selection UI fails.
//! - Writing the generated value to stdout fails.
//! - Writing the generated value to the clipboard fails.

use std::io;
use std::io::Write;

use fkr::FkrOption;
use ytil_sys::cli;
use ytil_sys::cli::Args;
use ytil_sys::file;

/// Entry point for the fake data generator CLI.
#[ytil_sys::main]
fn main() -> rootcause::Result<()> {
    let args = cli::get();

    if args.has_help() {
        writeln!(io::stdout(), "{}", include_str!("../help.txt"))?;

        return Ok(());
    }

    let Some(generated_value) = ytil_tui::minimal_select(FkrOption::to_vec())?.map(|fkr_opt| fkr_opt.gen_string())
    else {
        return Ok(());
    };

    writeln!(io::stdout(), "{generated_value}")?;

    if args.first().is_some_and(|arg| arg == "cp") {
        file::cp_to_system_clipboard(&mut generated_value.as_bytes())?;
    }

    Ok(())
}
