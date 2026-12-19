//! Remove files or directories passed as CLI args (recursive for dirs).
//!
//! Strips trailing `:...` suffix from paths before deletion.
//!
//! # Errors
//! - I/O errors from file/directory removal.

use std::fs;
use std::io;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use owo_colors::OwoColorize;
use ytil_sys::cli;
use ytil_sys::cli::Args;

/// Remove files or directories passed as CLI args (recursive for dirs).
fn main() -> io::Result<ExitCode> {
    let files = cli::get();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();

    if files.has_help() {
        writeln!(stdout, "{}", include_str!("../help.txt"))?;

        return Ok(ExitCode::SUCCESS);
    }

    if files.is_empty() {
        writeln!(stdout, "Nothing done")?;
    }

    let mut status = ExitCode::SUCCESS;

    for file in &files {
        if !remove_path(file, &mut stderr)? {
            status = ExitCode::FAILURE;
        }
    }

    Ok(status)
}

/// Deletes one path after stripping the first ':' suffix segment.
///
/// Reports removal failures and returns whether the path was removed.
fn remove_path(file: &str, stderr: &mut impl Write) -> io::Result<bool> {
    let trimmed = before_first_colon(file);
    let path = Path::new(&trimmed);

    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) => {
            writeln!(
                stderr,
                "Cannot read metadata of path={} error={}",
                path.display(),
                format!("{error:?}").red()
            )?;

            return Ok(false);
        }
    };

    let ft = metadata.file_type();

    let (kind, result) = if ft.is_file() || ft.is_symlink() {
        ("file", fs::remove_file(path))
    } else if ft.is_dir() {
        ("dir", fs::remove_dir_all(path))
    } else {
        return Ok(false);
    };

    if let Err(error) = result {
        writeln!(
            stderr,
            "Cannot delete {kind}={} error={}",
            path.display(),
            format!("{error:?}").red()
        )?;

        return Ok(false);
    }

    Ok(true)
}

/// Strips suffix beginning at first ':'.
fn before_first_colon(s: &str) -> &str {
    s.split_once(':').map_or(s, |(before, _)| before)
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;

    #[rstest]
    #[case::no_colon("hello", "hello")]
    #[case::single_colon_at_end("alpha:", "alpha")]
    #[case::multiple_colons("one:two:three", "one")]
    #[case::colon_at_start(":rest", "")]
    #[case::only_colon(":", "")]
    #[case::empty_string("", "")]
    #[case::unicode_characters("\u{03C0}:\u{03C4}:\u{03C9}", "\u{03C0}")]
    fn test_before_first_colon_when_various_inputs_strips_after_first_colon_returns_expected(
        #[case] input: &str,
        #[case] expected: &str,
    ) {
        assert_that!(before_first_colon(input), eq(expected));
    }
}
