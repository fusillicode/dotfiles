//! Execute system commands with structured errors and optional silenced output in release builds.
//!
//! Exposes an extension trait [`CmdExt`] with an `exec` method plus a helper [`silent_cmd`] that
//! null-routes stdout/stderr outside debug mode. Errors capture the command name, args and working
//! directory for concise diagnostics.
//!
//! See [`CmdError`] for failure variants with rich context.

#![feature(error_generic_member_access, exit_status_error)]

use core::str::Utf8Error;
use std::fmt::Display;
use std::fmt::Formatter;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Output;
use std::process::Stdio;
use std::string::FromUtf8Error;

use rootcause::prelude::ResultExt;

/// Extension trait for [`Command`] to execute and handle errors.
pub trait CmdExt {
    /// Run the command; capture stdout & stderr; return [`Output`] on success.
    ///
    ///
    /// # Errors
    /// - Spawning or waiting fails ([`CmdError::Io`]).
    /// - Non-zero exit with valid UTF-8 stderr ([`CmdError::CmdFailure`]).
    /// - Non-zero exit with invalid UTF-8 stderr ([`CmdError::FromUtf8`]).
    /// - Borrowed UTF-8 validation failure ([`CmdError::Utf8`]).
    fn exec(&mut self) -> Result<Output, CmdError>;
}

/// Extracts and validates successful command output, converting it to a trimmed string.
///
/// # Errors
/// - UTF-8 conversion fails.
pub fn extract_success_output(output: &Output) -> rootcause::Result<String> {
    output.status.exit_ok().context("command exited with non-zero status")?;

    Ok(std::str::from_utf8(&output.stdout)
        .context("error decoding command stdout")?
        .trim()
        .into())
}

/// Command execution errors with contextual details.
///
/// Each variant embeds [`Cmd`] (program, args, cwd) for terse diagnostics. `Utf8`
/// is currently not produced by [`CmdExt::exec`] but kept for potential future APIs.
#[derive(Debug, thiserror::Error)]
pub enum CmdError {
    /// Non-zero exit status; stderr captured & UTF-8 decoded.
    #[error("CmdFailure(\n{cmd}\nstatus={status:?}\nstderr=\n{stderr}\nstdout=\n{stdout})")]
    CmdFailure {
        /// Command metadata snapshot.
        cmd: Cmd,
        /// Full (untruncated) stderr.
        stderr: String,
        /// Full (untruncated) stdout.
        stdout: String,
        /// Failing status.
        status: ExitStatus,
    },
    /// I/O failure spawning or waiting.
    #[error("{source} {cmd}")]
    Io {
        /// Command metadata snapshot.
        cmd: Cmd,
        #[backtrace]
        /// Underlying OS error.
        source: std::io::Error,
    },
    /// Borrowed data UTF-8 validation failed.
    #[error("{source} {cmd}")]
    Utf8 {
        /// Command metadata snapshot.
        cmd: Cmd,
        #[backtrace]
        /// UTF-8 error.
        source: Utf8Error,
    },
    /// Owned stderr bytes not valid UTF-8.
    #[error("{source} {cmd}")]
    FromUtf8 {
        /// Command metadata snapshot.
        cmd: Cmd,
        #[backtrace]
        /// Conversion error.
        source: FromUtf8Error,
    },
}

/// Snapshot of command name, args and cwd.
///
/// Arguments/program are converted lossily from [`std::ffi::OsStr`] to [`String`] for ease of logging.
#[derive(Debug)]
pub struct Cmd {
    /// Ordered arguments (lossy UTF-8).
    args: Vec<String>,
    /// Working directory (if set).
    cur_dir: Option<PathBuf>,
    /// Program / executable name.
    name: String,
}

/// Formats [`Cmd`] for display, showing command name, arguments, and working directory.
impl Display for Cmd {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Cmd=(name={:?} args={:?} cur_dir={:?})",
            self.name, self.args, self.cur_dir,
        )
    }
}

/// Converts a [`Command`] reference to [`Cmd`] for error reporting.
impl From<&Command> for Cmd {
    fn from(value: &Command) -> Self {
        Self {
            // Use into_owned() instead of to_string() to avoid extra allocation when Cow is already owned
            name: value.get_program().to_string_lossy().into_owned(),
            args: value.get_args().map(|x| x.to_string_lossy().into_owned()).collect(),
            cur_dir: value.get_current_dir().map(Path::to_path_buf),
        }
    }
}

/// Converts a mutable [`Command`] reference to [`Cmd`] for error reporting.
impl From<&mut Command> for Cmd {
    fn from(value: &mut Command) -> Self {
        Self {
            // Use into_owned() instead of to_string() to avoid extra allocation when Cow is already owned
            name: value.get_program().to_string_lossy().into_owned(),
            args: value.get_args().map(|x| x.to_string_lossy().into_owned()).collect(),
            cur_dir: value.get_current_dir().map(Path::to_path_buf),
        }
    }
}

/// Creates a [`Command`] for `program`; silences stdout/stderr in release builds.
///
/// In debug (`debug_assertions`), output is inherited for easier troubleshooting.
/// In release, both streams are redirected to [`Stdio::null()`] to keep logs quiet.
pub fn silent_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);

    if !cfg!(debug_assertions) {
        cmd.stdout(Stdio::null()).stderr(Stdio::null());
    }

    cmd
}

impl CmdExt for Command {
    fn exec(&mut self) -> Result<Output, CmdError> {
        let output = self.output().map_err(|source| CmdError::Io {
            cmd: Cmd::from(&*self),
            source,
        })?;

        if !output.status.success() {
            return Err(CmdError::CmdFailure {
                cmd: Cmd::from(&*self),
                stderr: to_utf8_string(self, output.stderr)?,
                stdout: to_utf8_string(self, output.stdout)?,
                status: output.status,
            });
        }

        Ok(output)
    }
}

fn to_utf8_string(cmd: &Command, bytes: Vec<u8>) -> Result<String, CmdError> {
    String::from_utf8(bytes).map_err(|error| CmdError::FromUtf8 {
        cmd: Cmd::from(cmd),
        source: error,
    })
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_exec_success_returns_output() {
        let mut cmd = Command::new("bash");
        cmd.args(["-c", "echo -n ok"]);

        assert_that!(
            cmd.exec().map(|out| (
                out.status.success(),
                String::from_utf8(out.stdout).unwrap(),
                String::from_utf8(out.stderr).unwrap(),
            )),
            ok(eq((true, "ok".to_string(), String::new())))
        );
    }

    #[test]
    fn test_exec_captures_non_zero_status() {
        let mut cmd = Command::new("bash");
        cmd.args(["-c", "echo foo error 1>&2; exit 7"]);

        assert_that!(
            cmd.exec().map_err(|err| match err {
                CmdError::CmdFailure {
                    status, stderr, stdout, ..
                } => (status.code(), stderr, stdout),
                CmdError::Io { .. } | CmdError::Utf8 { .. } | CmdError::FromUtf8 { .. } => {
                    panic!("asserted command failure error")
                }
            }),
            err(eq((Some(7), "foo error\n".to_string(), String::new())))
        );
    }
}
