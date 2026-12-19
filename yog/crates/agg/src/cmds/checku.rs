#[cfg(unix)]
use std::env;
#[cfg(unix)]
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;

use rootcause::Report;
use rootcause::prelude::ResultExt;
use rootcause::report;
use serde::Serialize;
use subprocess::Exec;
use subprocess::Job;
use subprocess::Redirection;

pub fn run(args: &[OsString], output: &mut impl Write, diagnostics: &mut impl Write) -> rootcause::Result<i32> {
    let batch = match Batch::prepare(args) {
        Ok(batch) => batch,
        Err(error) => {
            writeln!(diagnostics, "{error:?}")?;

            // Match argparse's exit status for invalid arguments and log setup errors.
            return Ok(2);
        }
    };

    // Match Python's close_fds default by marking inherited descriptors above 2 close-on-exec.
    #[cfg(unix)]
    close_fds::set_fds_cloexec(3, &[]);

    let mut batch_exit_code = 0;

    for (number, check) in (1..).zip(&batch.checks) {
        let path = batch.log_dir.join(format!("{number}.log"));
        let log = File::create(&path).context("cannot create check log")?;
        let outcome = check.run(&log)?;

        if batch_exit_code == 0 {
            batch_exit_code = outcome.batch_exit_code();
        }

        let receipt = Receipt {
            check: number,
            log: &path,
            outcome,
        };

        serde_json::to_writer(&mut *output, &receipt).context("cannot write check receipt")?;
        writeln!(output)?;
        output.flush()?;
    }

    Ok(batch_exit_code)
}

struct Batch {
    log_dir: PathBuf,
    checks: Vec<Check>,
}

impl Batch {
    fn prepare(raw: &[OsString]) -> rootcause::Result<Self> {
        let [directory, json] = raw else {
            return Err(report!("agg checku requires a log directory and a JSON argument"));
        };

        let json = json.to_str().ok_or_else(|| report!("check arguments must be UTF-8"))?;
        // The plan is Unicode-only. Python also accepted surrogate-escaped Unix bytes.
        let commands = serde_json::from_str::<Vec<Vec<String>>>(json).context("invalid check arguments")?;

        if commands.is_empty() {
            return Err(report!("agg checku requires at least one command"));
        }

        let checks = commands
            .into_iter()
            .map(Check::try_from)
            .collect::<Result<Vec<_>, _>>()?;

        let parent = Path::new(directory)
            .canonicalize()
            .context("cannot resolve check log directory")?;

        if parent.to_str().is_none() {
            return Err(report!("check log directory must be UTF-8"));
        }

        let mut builder = tempfile::Builder::new();
        builder.prefix("checks-");

        // Match mkdtemp's owner-only mode at creation.
        #[cfg(unix)]
        builder.permissions(std::fs::Permissions::from_mode(0o700));

        let log_dir = builder
            .tempdir_in(parent)
            .context("cannot create check log directory")?
            .keep();

        Ok(Self { log_dir, checks })
    }
}

struct Check {
    program: String,
    args: Vec<String>,
}

impl Check {
    fn run(&self, log: &File) -> rootcause::Result<Outcome> {
        let job = match self.start(log) {
            Ok(job) => job,
            Err(error) => return Ok(Outcome::launch_failure(&error, log)?),
        };

        let status = job.join().context("cannot wait for check")?;

        let exit_code = status
            .code()
            .map(u32::cast_signed)
            .or_else(|| status.signal().map(i32::saturating_neg))
            .ok_or_else(|| report!("check exit code unavailable").attach(format!("{status:?}")))?;

        Ok(Outcome::Exited { exit_code })
    }

    fn start(&self, log: &File) -> io::Result<Job> {
        #[cfg(unix)]
        if !self.program.contains('/') {
            return self.start_from_path(log);
        }

        self.start_at(Path::new(&self.program), log)
    }

    fn start_at(&self, executable: &Path, log: &File) -> io::Result<Job> {
        // Use subprocess to report executable-format errors without a shell fallback.
        // On Unix, it clears the signal mask and preserves an ignored SIGXFSZ.
        Exec::cmd(executable)
            .arg0(&self.program)
            .args(&self.args)
            .stdin(Redirection::Null)
            .stdout(log.try_clone()?)
            .stderr(Redirection::Merge)
            .start()
    }

    #[cfg(unix)]
    fn start_from_path(&self, log: &File) -> io::Result<Job> {
        // Match Python's PATH search by keeping empty entries and the first meaningful launch error.
        let path = env::var_os("PATH");
        let path = path.as_deref().unwrap_or_else(|| OsStr::new("/bin:/usr/bin"));
        let mut launch_error = None;
        let mut lookup_error = io::Error::from(io::ErrorKind::NotFound);

        for directory in env::split_paths(path) {
            let directory = if directory.as_os_str().is_empty() {
                Path::new(".")
            } else {
                directory.as_path()
            };

            let candidate = directory.join(&self.program);

            let error = match self.start_at(&candidate, log) {
                Ok(job) => return Ok(job),
                Err(error) => error,
            };

            if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) {
                lookup_error = error;
            } else if launch_error.is_none() {
                launch_error = Some(error);
            }
        }

        Err(launch_error.unwrap_or(lookup_error))
    }
}

impl TryFrom<Vec<String>> for Check {
    type Error = Report;

    fn try_from(argv: Vec<String>) -> Result<Self, Self::Error> {
        let mut argv = argv.into_iter();

        let program = argv
            .next()
            .filter(|program| !program.is_empty())
            .ok_or_else(|| report!("each check requires a nonempty executable"))?;

        let argv = argv.collect::<Vec<_>>();

        if program.contains('\0') || argv.iter().any(|arg| arg.contains('\0')) {
            return Err(report!("check arguments cannot contain NUL bytes"));
        }

        Ok(Self { program, args: argv })
    }
}

#[derive(Serialize)]
struct Receipt<'a> {
    check: usize,
    log: &'a Path,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Outcome {
    Exited { exit_code: i32 },
    FailedToStart { exit_code: (), start_error: String },
}

impl Outcome {
    fn launch_failure(error: &io::Error, mut log: &File) -> io::Result<Self> {
        writeln!(log, "{error}")?;

        Ok(Self::FailedToStart {
            exit_code: (),
            start_error: error.to_string(),
        })
    }

    const fn batch_exit_code(&self) -> i32 {
        match *self {
            // Receipts keep Python's negative signal number. The batch uses shell status.
            Self::Exited { exit_code } if cfg!(unix) && exit_code < 0 => 128_i32.saturating_sub(exit_code),
            Self::Exited { exit_code } => exit_code,
            Self::FailedToStart { .. } => 1,
        }
    }
}
