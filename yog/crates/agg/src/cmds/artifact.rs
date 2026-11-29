use std::ffi::OsStr;
use std::io;
use std::io::Write;
use std::iter;
use std::path::Path;
use std::path::PathBuf;

use jiff::ZonedDateTime;
use rootcause::Report;
use rootcause::prelude::ResultExt;
use rootcause::report;
use tempfile::NamedTempFile;
use ytil_sys::pico_args::Arguments;

#[derive(Debug, Eq, PartialEq)]
pub struct Opts {
    destination: Destination,
}

impl TryFrom<Arguments> for Opts {
    type Error = Report;

    fn try_from(mut args: Arguments) -> Result<Self, Self::Error> {
        if args.subcommand()?.as_deref() != Some("create") {
            return Err(report!("expected agg artifact create"));
        }

        Ok(Self {
            destination: Destination::try_from(args)?,
        })
    }
}

pub fn run(opts: &Opts) -> rootcause::Result<()> {
    opts.destination.check_available()?;
    let output_dir = opts.destination.output_dir();
    // Accept a hidden partial file on Ctrl-C. Prompt cleanup would require interrupting
    // a blocked stdin read. The final path is published only after a successful copy.
    let mut temp_file = NamedTempFile::new_in(output_dir)
        .context("cannot prepare artifact in destination directory")
        .attach_with(|| format!("dir={}", output_dir.display()))?;
    io::copy(&mut io::stdin().lock(), &mut temp_file).context("cannot write artifact from stdin")?;

    let artifact_path = opts.destination.persist(temp_file)?;
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(artifact_path.as_os_str().as_encoded_bytes())
        .context("cannot report created artifact path")?;
    stdout
        .write_all(b"\n")
        .context("cannot finish reporting created artifact path")?;
    Ok(())
}

#[derive(Debug, Eq, PartialEq)]
enum Destination {
    ExplicitPath(PathBuf),
    Generated(GeneratedDestination),
}

impl Destination {
    fn check_available(&self) -> rootcause::Result<()> {
        let Self::ExplicitPath(path) = self else {
            return Ok(());
        };

        match path.symlink_metadata() {
            Ok(_) => Err(occupied_path(path)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error)
                .context("cannot inspect artifact path")
                .attach_with(|| format!("path={}", path.display()))
                .map_err(Into::into),
        }
    }

    fn output_dir(&self) -> &Path {
        match self {
            Self::ExplicitPath(explicit_path) => explicit_path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new(".")),
            Self::Generated(generated_dest) => &generated_dest.output_dir,
        }
    }

    fn persist(&self, temp_file: NamedTempFile) -> rootcause::Result<PathBuf> {
        let explicit_path = match self {
            Self::ExplicitPath(explicit_path) => explicit_path,
            Self::Generated(generated_dest) => {
                let now = ZonedDateTime::now();
                return generated_dest.persist(temp_file, &now.strftime("%Y%m%d-%H%M").to_string());
            }
        };

        let Err(error) = temp_file.persist_noclobber(explicit_path) else {
            return Ok(explicit_path.clone());
        };
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            return Err(occupied_path(explicit_path));
        }

        Err(error.error)
            .context("cannot create artifact")
            .attach_with(|| format!("path={}", explicit_path.display()))
            .map_err(Into::into)
    }
}

impl TryFrom<Arguments> for Destination {
    type Error = Report;

    fn try_from(mut args: Arguments) -> Result<Self, Self::Error> {
        if let Some(explicit_path) = args.opt_value_from_os_str("--path", parse_nonempty_path)? {
            if !args.finish().is_empty() {
                return Err(report!("agg artifact create --path accepts no naming options"));
            }
            if explicit_path.file_name().is_none() {
                return Err(report!("explicit artifact path must name a file")
                    .attach(format!("path={}", explicit_path.display())));
            }
            return Ok(Self::ExplicitPath(explicit_path));
        }

        let generated_dest = GeneratedDestination {
            output_dir: args.value_from_os_str("--dir", parse_nonempty_path)?,
            artifact_kind: args.value_from_fn("--kind", FilenamePart::parse)?,
            slug: args.value_from_fn("--slug", FilenamePart::parse)?,
            ext: args.value_from_fn("--ext", FilenamePart::parse)?,
            ticket_key: args.opt_value_from_fn("--ticket", FilenamePart::parse)?,
        };
        if !args.finish().is_empty() {
            return Err(report!("unexpected agg artifact create argument"));
        }
        Ok(Self::Generated(generated_dest))
    }
}

#[derive(Debug, Eq, PartialEq)]
struct GeneratedDestination {
    output_dir: PathBuf,
    artifact_kind: FilenamePart,
    slug: FilenamePart,
    ext: FilenamePart,
    ticket_key: Option<FilenamePart>,
}

impl GeneratedDestination {
    fn persist(&self, mut temp_file: NamedTempFile, timestamp: &str) -> rootcause::Result<PathBuf> {
        let ticket_prefix = self
            .ticket_key
            .as_ref()
            .map_or_else(String::new, |ticket_key| format!("{}_", ticket_key.0));
        let filename_stem = format!("{ticket_prefix}{timestamp}_{}_{}", self.artifact_kind.0, self.slug.0);
        let unsuffixed_filename = format!("{filename_stem}.{}", self.ext.0);

        // Keep suffixes three digits wide so they sort numerically as text.
        let numbered_filenames = (2..=999).map(|number| format!("{filename_stem}_{number:03}.{}", self.ext.0));
        for candidate_filename in iter::once(unsuffixed_filename).chain(numbered_filenames) {
            let candidate_path = self.output_dir.join(candidate_filename);
            match temp_file.persist_noclobber(&candidate_path) {
                Ok(_persisted_file) => return Ok(candidate_path),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => temp_file = error.file,
                Err(error) => {
                    return Err(error.error)
                        .context("cannot create artifact")
                        .attach_with(|| format!("path={}", candidate_path.display()))
                        .map_err(Into::into);
                }
            }
        }

        Err(report!("artifact suffixes exhausted")
            .attach(format!("dir={} stem={filename_stem}", self.output_dir.display())))
    }
}

#[derive(Debug, Eq, PartialEq)]
struct FilenamePart(String);

impl FilenamePart {
    fn parse(value: &str) -> Result<Self, &'static str> {
        let starts_with_alphanumeric = value.chars().next().is_some_and(char::is_alphanumeric);
        let has_valid_chars = value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !starts_with_alphanumeric || !has_valid_chars {
            return Err(
                "expected a filename part starting with a letter or digit and using only letters, digits, -, _, or .",
            );
        }

        Ok(Self(value.to_owned()))
    }
}

fn parse_nonempty_path(value: &OsStr) -> Result<PathBuf, &'static str> {
    if value.is_empty() {
        return Err("expected a nonempty path");
    }
    Ok(PathBuf::from(value))
}

fn occupied_path(path: &Path) -> Report {
    report!("artifact path is occupied").attach(format!("path={}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn test_generated_artifact_when_names_are_occupied_retries_in_filename_sort_order() {
        let dir = tempfile::tempdir().expect("artifact directory");
        let generated_dest = GeneratedDestination {
            output_dir: dir.path().to_owned(),
            artifact_kind: FilenamePart::parse("diag").expect("valid kind"),
            slug: FilenamePart::parse("publish").expect("valid slug"),
            ext: FilenamePart::parse("md").expect("valid extension"),
            ticket_key: Some(FilenamePart::parse("PROJ-42").expect("valid ticket")),
        };
        let stem = "PROJ-42_20261128-1330_diag_publish";
        let expected = [
            "", "_002", "_003", "_004", "_005", "_006", "_007", "_008", "_009", "_010",
        ]
        .map(|suffix| dir.path().join(format!("{stem}{suffix}.md")));
        let [existing, dangling, ..] = &expected;
        let missing = dir.path().join("missing");
        fs::write(existing, b"original").expect("seed existing artifact");
        symlink(&missing, dangling).expect("seed dangling symlink");

        let mut created = Vec::new();
        for _ in &expected[2..] {
            let mut temp_file = NamedTempFile::new_in(dir.path()).expect("temporary artifact");
            temp_file.write_all(b"checkpoint").expect("write temporary content");
            created.push(
                generated_dest
                    .persist(temp_file, "20261128-1330")
                    .expect("persist checkpoint"),
            );
        }
        let mut sorted = fs::read_dir(dir.path())
            .expect("read artifact directory")
            .map(|entry| entry.expect("read artifact entry").path())
            .collect::<Vec<_>>();
        sorted.sort();

        assert_eq!(created, expected[2..]);
        assert_eq!(sorted, expected);
        assert_eq!(fs::read(&created[0]).expect("read checkpoint"), b"checkpoint");
        assert_eq!(fs::read(existing).expect("read original"), b"original");
        assert_eq!(fs::read_link(dangling).expect("read symlink"), missing);
        assert!(!missing.exists());
    }
}
