use std::ffi::OsStr;
use std::fs;
use std::io;
use std::io::Write;
use std::iter;
use std::path::Path;
use std::path::PathBuf;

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

    fn try_from(args: Arguments) -> Result<Self, Self::Error> {
        Ok(Self {
            destination: Destination::try_from(args)?,
        })
    }
}

pub fn run(opts: &Opts, stdout: &mut impl Write) -> rootcause::Result<()> {
    opts.destination.check_available()?;
    let output_dir = opts.destination.output_dir();

    // Accept a hidden partial file on Ctrl-C. Prompt cleanup would require interrupting
    // a blocked stdin read. The final path is published only after a successful copy.
    let mut temp_file = NamedTempFile::new_in(output_dir)
        .context("cannot prepare artifact in destination directory")
        .attach_with(|| format!("dir={}", output_dir.display()))?;

    io::copy(&mut io::stdin().lock(), &mut temp_file).context("cannot write artifact from stdin")?;

    let artifact_path = opts.destination.persist(temp_file)?;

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
            Self::Generated(generated_dest) => return generated_dest.persist(temp_file),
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
                return Err(report!("Omit naming options when using agg arty --path"));
            }

            if explicit_path.file_name().is_none() {
                return Err(report!("Explicit artifact path must name a file")
                    .attach(format!("path={}", explicit_path.display())));
            }

            return Ok(Self::ExplicitPath(explicit_path));
        }

        let output_dir = args.opt_value_from_os_str("--dir", parse_nonempty_path)?;
        let use_default = output_dir.is_none();

        let output_dir = match output_dir {
            Some(path) => path,
            None => default_artifact_dir()?,
        };

        let destination = Self::Generated(GeneratedDestination {
            output_dir,
            repository: repository_name()?,
            artifact_kind: args.value_from_fn("--kind", FilenamePart::parse)?,
            slug: args.value_from_fn("--slug", FilenamePart::parse)?,
            ticket_key: args.opt_value_from_fn("--ticket", FilenamePart::parse)?,
            layout: if args.contains("--folder") {
                let ext = args.opt_value_from_fn("--ext", FilenamePart::parse)?;

                Layout::Folder(ext.unwrap_or_else(|| FilenamePart("md".into())))
            } else {
                Layout::File(args.value_from_fn("--ext", FilenamePart::parse)?)
            },
        });

        if !args.finish().is_empty() {
            return Err(report!("Unexpected agg arty argument"));
        }

        if use_default {
            fs::create_dir_all(destination.output_dir()).context("cannot create default artifact directory")?;
        }

        Ok(destination)
    }
}

#[derive(Debug, Eq, PartialEq)]
struct GeneratedDestination {
    output_dir: PathBuf,
    repository: Option<String>,
    artifact_kind: FilenamePart,
    slug: FilenamePart,
    layout: Layout,
    ticket_key: Option<FilenamePart>,
}

impl GeneratedDestination {
    fn persist(&self, mut temp_file: NamedTempFile) -> rootcause::Result<PathBuf> {
        let repository = self
            .repository
            .as_ref()
            .map_or_else(String::new, |name| format!("{name}_"));

        let ticket = self
            .ticket_key
            .as_ref()
            .map_or_else(String::new, |key| format!("{}_", key.0));

        let stem = format!("{}_{repository}{ticket}{}", self.artifact_kind.0, self.slug.0);

        let ext = match &self.layout {
            Layout::Folder(ext) => {
                let filename = format!("{}.{}", self.artifact_kind.0, ext.0);

                return persist_folder(&self.output_dir, &stem, &filename, temp_file);
            }
            Layout::File(ext) => ext,
        };

        for suffix in collision_suffixes() {
            let candidate_path = self.output_dir.join(format!("{stem}{suffix}.{}", ext.0));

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

        Err(report!("Artifact suffixes exhausted").attach(format!("dir={} stem={stem}", self.output_dir.display())))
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

#[derive(Debug, Eq, PartialEq)]
enum Layout {
    File(FilenamePart),
    Folder(FilenamePart),
}

fn collision_suffixes() -> impl Iterator<Item = String> {
    // Keep suffixes three digits wide so they sort numerically as text.
    iter::once(String::new()).chain((2..=999).map(|number| format!("_{number:03}")))
}

fn default_artifact_dir() -> rootcause::Result<PathBuf> {
    let home = crate::home_dir()?;

    if !home.is_absolute() {
        return Err(report!("HOME must be absolute for the default artifact directory"));
    }

    Ok(home.join("ai-artifacts"))
}

fn repository_name() -> rootcause::Result<Option<String>> {
    let repo = match git2::Repository::discover(".") {
        Ok(repo) => repo,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };

    let common = repo.commondir();

    let root = if common.ends_with(".git") {
        common.parent().unwrap_or(common)
    } else {
        common
    };

    Ok(root
        .file_name()
        .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
        .filter(|name| !name.is_empty()))
}

fn parse_nonempty_path(value: &OsStr) -> Result<PathBuf, &'static str> {
    if value.is_empty() {
        return Err("expected a nonempty path");
    }

    Ok(PathBuf::from(value))
}

fn occupied_path(path: &Path) -> Report {
    report!("Artifact path is occupied").attach(format!("path={}", path.display()))
}

fn persist_folder(
    output_dir: &Path,
    stem: &str,
    filename: &str,
    temp_file: NamedTempFile,
) -> rootcause::Result<PathBuf> {
    for suffix in collision_suffixes() {
        let dir = output_dir.join(format!("{stem}{suffix}"));

        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error)
                    .context("cannot create artifact folder")
                    .attach_with(|| format!("dir={}", dir.display()))
                    .map_err(Into::into);
            }
        }

        let path = dir.join(filename);

        if let Err(error) = temp_file.persist_noclobber(&path) {
            let _ = fs::remove_dir(&dir);

            return Err(error.error)
                .context("cannot create artifact")
                .attach_with(|| format!("path={}", path.display()))
                .map_err(Into::into);
        }

        return Ok(path);
    }

    Err(report!("Artifact suffixes exhausted").attach(format!("dir={} stem={stem}", output_dir.display())))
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
            repository: Some("sample".into()),
            artifact_kind: FilenamePart::parse("diag").expect("valid kind"),
            slug: FilenamePart::parse("publish").expect("valid slug"),
            layout: Layout::File(FilenamePart::parse("md").expect("valid extension")),
            ticket_key: Some(FilenamePart::parse("PRJ-42").expect("valid ticket")),
        };

        let stem = "diag_sample_PRJ-42_publish";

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

            created.push(generated_dest.persist(temp_file).expect("persist checkpoint"));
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
