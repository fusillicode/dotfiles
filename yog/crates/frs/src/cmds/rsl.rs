//! `list` and `explain` read embedded rule docs before file selection, so both work
//! outside Git and never run rustfmt. Report mode also skips rustfmt.
//! Violations always print and cause exit status 1, even without `--verbose`.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;
use std::str::FromStr;

use rootcause::Report;
use rootcause::report;
use ytil_sys::pico_args::Arguments;

use crate::cmds::rsl::engine::IncompleteReason;
use crate::cmds::rsl::input_files::GitScope;
use crate::cmds::rsl::input_files::InputFiles;
pub use crate::cmds::rsl::output::RslOutput;
use crate::cmds::rsl::rules::SelectedRules;

mod analysis;
mod ast;
mod compiler;
mod crate_roots;
mod engine;
mod input_files;
mod mod_resolution;
mod output;
mod rules;
mod rustfmt;
mod source;

/// Runs `frs rsl`.
///
/// Applies selected rewrites, or inspects without changing files. Always reports violations. Other findings require
/// `--verbose`.
///
/// # Errors
///
/// Returns an error if arguments or Git selection are invalid, file processing fails or edits do not stabilize.
pub fn run(mut cli_args: Arguments, stdout: &mut impl Write, stderr: &mut impl Write) -> rootcause::Result<RslOutput> {
    if cli_args.contains("--help") {
        write!(stdout, "{}", crate::cmds::Help::Rsl.text())?;

        return Ok(RslOutput::default());
    }

    let args = cli_args.finish();

    match args.as_slice() {
        [command] if command == "list" => {
            for rule in SelectedRules::All.iter() {
                let summary = rule.documentation().lines().next().unwrap_or_default();
                writeln!(stdout, "{:<24} {summary}", rule.id())?;
            }

            return Ok(RslOutput::default());
        }
        [command, id] if command == "explain" => {
            let rule = rules::lookup(&id.to_string_lossy())?;
            write!(stdout, "{}", rule.documentation())?;

            return Ok(RslOutput::default());
        }
        [command, ..] if command == "list" || command == "explain" => {
            return Err(report!("Expected 'frs rsl list' or 'frs rsl explain ID'"));
        }
        _ => {}
    }

    let opts = match RslOpts::try_from(args) {
        Ok(opts) => opts,
        Err(error) => {
            writeln!(stderr, "{}", crate::cmds::Help::Rsl.text())?;

            return Err(error);
        }
    };

    let (mut reports, incomplete) = engine::process_files(opts.files, &opts.rules, opts.mode)?;

    print_incomplete(stderr, incomplete)?;

    if !opts.verbose {
        for report in &mut reports {
            report.findings.retain(output::RuleFinding::is_violation);
        }
    }

    Ok(RslOutput { reports })
}

fn print_incomplete(stderr: &mut impl Write, incomplete: engine::Incomplete) -> std::io::Result<()> {
    let mut failures = BTreeMap::new();

    for ((path, rule), reason) in incomplete {
        match reason {
            IncompleteReason::File(message) => writeln!(stderr, "{}: incomplete [{rule}]: {message}", path.display())?,
            IncompleteReason::Target(failure) => failures.entry(failure).or_insert_with(Vec::new).push((path, rule)),
        }
    }

    for (failure, checks) in failures {
        let (target, message) = failure.as_ref();
        let paths: BTreeSet<_> = checks.iter().map(|(path, _)| path).collect();

        let rules: BTreeSet<_> = checks.iter().map(|(_, rule)| *rule).collect();
        let names = rules.into_iter().collect::<Vec<_>>();

        writeln!(
            stderr,
            "{}: incomplete [{}] (files={}, rules={}, checks={}): {message}",
            target.root.display(),
            names.join(", "),
            paths.len(),
            names.len(),
            checks.len()
        )?;

        for path in paths {
            writeln!(stderr, "  {}", path.display())?;
        }
    }

    Ok(())
}

#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Write,
    Report,
}

impl FromStr for Mode {
    type Err = Report;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "write" => Ok(Self::Write),
            "report" => Ok(Self::Report),
            _ => Err(report!("Unknown rsl mode")
                .attach(format!("mode={value}"))
                .attach("available_modes=write, report")),
        }
    }
}

struct RslOpts {
    files: InputFiles,
    rules: SelectedRules,
    mode: Mode,
    verbose: bool,
}

impl TryFrom<Vec<OsString>> for RslOpts {
    type Error = Report;

    fn try_from(raw: Vec<OsString>) -> Result<Self, Self::Error> {
        let mut before_separator = Vec::new();
        let mut after_separator = Vec::new();
        let mut separator_seen = false;

        for argument in raw {
            if separator_seen {
                after_separator.push(argument);
            } else if argument == "--" {
                separator_seen = true;
            } else {
                before_separator.push(argument);
            }
        }

        let mut cli_args = Arguments::from_vec(before_separator);
        let mode = cli_args.opt_value_from_str("--mode")?.unwrap_or_default();
        let verbose = cli_args.contains("--verbose");
        let new = cli_args.contains("--new");
        let workspace = cli_args.contains("--workspace");
        let package = cli_args.opt_value_from_str::<_, String>("--package")?;
        let mut rule_ids = Vec::new();

        while let Some(rule_list) = cli_args.opt_value_from_str::<_, String>("--rules")? {
            rule_ids.extend(rule_list.split(',').map(str::to_owned));
        }

        let rules = SelectedRules::try_from(rule_ids)?;
        let mut paths = cli_args.finish();

        if let Some(option) = paths.iter().find(|path| path.to_string_lossy().starts_with('-')) {
            return Err(report!("Unknown rsl option").attach(format!("option={}", option.to_string_lossy())));
        }

        paths.extend(after_separator);

        let files = if workspace || package.is_some() {
            if new || !paths.is_empty() || (workspace && package.is_some()) {
                return Err(report!("Use only one of --workspace, --package, --new or file paths"));
            }

            InputFiles::Cargo(package)
        } else if paths.is_empty() {
            InputFiles::Git(if new { GitScope::New } else { GitScope::All })
        } else if new {
            return Err(report!("--new cannot be combined with file paths"));
        } else {
            InputFiles::Explicit(paths.into_iter().map(Into::into).collect())
        };

        Ok(Self {
            files,
            rules,
            mode,
            verbose,
        })
    }
}
