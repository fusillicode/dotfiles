//! Exposes a dictionary with a `create_scratch_file` function for selecting and copying scratch files from the attempts
//! directory.

use std::fs;
use std::fs::DirEntry;
use std::fs::ReadDir;
use std::path::Path;
use std::path::PathBuf;

use jiff::ZonedDateTime;
use nvim_oxi::Dictionary;
use rootcause::report;
use ytil_noxi::buffer;
use ytil_noxi::notify;
use ytil_noxi::vim_ui_select;
use ytil_sys::dir;

const SCRATCHES_PATH_PARTS: &[&str] = &["crates", "nvrim", "src", "plugins", "attempt"];

/// [`Dictionary`] of scratch file utilities.
pub fn dict() -> Dictionary {
    dict! {
        "create_scratch_file": fn_from!(create_scratch_file),
    }
}

/// An available scratch file.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(Eq, PartialEq))]
struct Scratch {
    /// The name shown when selecting the scratch file.
    display_name: String,
    /// The base name of the scratch file without extension.
    base_name: String,
    /// The file extension of the scratch file.
    extension: String,
    /// The full path to the scratch file.
    path: PathBuf,
}

impl Scratch {
    /// Attempts to build a [`Scratch`] file from a [`DirEntry`] result.
    pub fn from(read_dir_res: std::io::Result<DirEntry>) -> Option<rootcause::Result<Self>> {
        let path = match read_dir_res.map(|entry| entry.path()) {
            Ok(path) => path,
            Err(err) => return Some(Err(err.into())),
        };

        if !path.is_file() {
            return None;
        }

        let display_name = match path.file_name().map(|s| s.to_string_lossy()) {
            Some(s) => s.to_string(),
            None => {
                return Some(Err(
                    report!("error missing file name in path").attach(format!("path={}", path.display()))
                ));
            }
        };

        let base_name = match path.file_stem().map(|s| s.to_string_lossy()) {
            Some(s) => s.to_string(),
            None => {
                return Some(Err(
                    report!("error missing file stem in path").attach(format!("path={}", path.display()))
                ));
            }
        };

        let extension = match path.extension().map(|s| s.to_string_lossy()) {
            Some(s) => s.to_string(),
            None => {
                return Some(Err(
                    report!("error missing extension in path").attach(format!("path={}", path.display()))
                ));
            }
        };

        Some(Ok(Self {
            display_name,
            base_name,
            extension,
            path,
        }))
    }

    /// Generates the destination file path for the scratch.
    ///
    /// The path is constructed as `{dest_dir}/{base_name}-{timestamp}.{extension}` where timestamp is a provided
    /// [`ZonedDateTime`] date time.
    pub fn dest_file_path(&self, dest_dir: &Path, date_time: &ZonedDateTime) -> PathBuf {
        dest_dir.join(format!(
            "{}-{}.{}",
            self.base_name,
            date_time.strftime("%Y%m%d-%H%M%S"),
            self.extension
        ))
    }
}

/// Creates a scratch file by selecting and copying a template file.
///
/// This function retrieves available scratch files, presents a selection UI to the user,
/// and creates a new scratch file based on the selection inside a tmp folder.
fn create_scratch_file(_: ()) {
    let Ok(scratches_dir_content) = get_scratches_dir_content() else {
        return;
    };

    let scratches = scratches_dir_content
        .into_iter()
        .filter_map(|entry| {
            Scratch::from(entry)?
                .inspect_err(|err| {
                    notify::error(format!("error building Scratch struct | error={err:#?}"));
                })
                .ok()
        })
        .collect::<Vec<_>>();

    let dest_dir = Path::new("/tmp").join("attempt.rs");

    if let Err(err) = fs::create_dir_all(&dest_dir) {
        notify::error(format!(
            "cannot create dest dir | dest_dir={} error={err:#?}",
            dest_dir.display()
        ));

        return;
    }

    let callback = {
        let scratches = scratches.clone();

        move |choice_idx| {
            let Some(scratch): Option<&Scratch> = scratches.get(choice_idx) else {
                return;
            };

            let dest = scratch.dest_file_path(&dest_dir, &ZonedDateTime::now());

            if let Err(err) = fs::copy(&scratch.path, &dest) {
                notify::error(format!(
                    "cannot copy file | from={} to={} error={err:#?}",
                    scratch.path.display(),
                    dest.display()
                ));

                return;
            }

            drop(buffer::open(&dest, None, None));
        }
    };

    if let Err(err) = vim_ui_select::open(
        scratches.iter().map(|scratch| scratch.display_name.as_str()),
        &[("prompt", "Create scratch file ")],
        callback,
        None,
    ) {
        notify::error(format!("error creating scratch file | error={err:#?}"));
    }
}

/// Retrieves the entries of the scratches directory.
///
/// # Errors
/// Returns an error if the workspace root cannot be determined or the directory cannot be read.
fn get_scratches_dir_content() -> rootcause::Result<ReadDir> {
    dir::get_workspace_root()
        .map(|workspace_root| dir::build_path(workspace_root, SCRATCHES_PATH_PARTS))
        .inspect_err(|err| {
            notify::error(format!("error getting workspace root | error={err:#?}"));
        })
        .and_then(|dir| fs::read_dir(dir).map_err(From::from))
        .inspect_err(|err| {
            notify::error(format!("error reading attempt files dir | error={err:#?}"));
        })
}

#[cfg(test)]
mod tests {
    use jiff::ZonedDateTime;
    use rstest::rstest;
    use tempfile::TempDir;
    use test_that::prelude::*;

    use super::*;

    #[rstest]
    #[case("test.txt", "test.txt", "test", "txt")]
    #[case(".hidden.txt", ".hidden.txt", ".hidden", "txt")]
    fn test_scratch_from_when_valid_file_returns_some_ok(
        #[case] file_name: &str,
        #[case] expected_display: &str,
        #[case] expected_base: &str,
        #[case] expected_ext: &str,
    ) {
        let (_tmp_dir, entry) = dummy_dir_entry(file_name);
        let expected_path = entry.path();

        let result = Scratch::from(Ok(entry));

        assert_that!(result, some(ok(anything())));

        let actual = result
            .expect("scratch conversion should return a result")
            .expect("valid file should convert to scratch");

        assert_that!(
            actual,
            eq(Scratch {
                display_name: expected_display.to_string(),
                base_name: expected_base.to_string(),
                extension: expected_ext.to_string(),
                path: expected_path,
            })
        );
    }

    #[test]
    fn test_scratch_from_when_directory_returns_none() {
        let temp_dir = TempDir::new().unwrap();
        let sub_dir = temp_dir.path().join("subdir");
        std::fs::create_dir(&sub_dir).unwrap();
        let mut read_dir = std::fs::read_dir(temp_dir.path()).unwrap();
        let entry = read_dir.next().unwrap().unwrap();

        let result = Scratch::from(Ok(entry));

        assert_that!(result, none());
    }

    #[rstest]
    #[case("test", "missing extension")]
    #[case(".hidden", "missing extension")]
    fn test_scratch_from_when_invalid_file_returns_some_expected_error(
        #[case] file_name: &str,
        #[case] expected_error: &str,
    ) {
        let (_tmp_dir, entry) = dummy_dir_entry(file_name);

        let result = Scratch::from(Ok(entry));

        assert_that!(
            result.as_ref().map(|res| res.as_ref().map(|_| ())),
            some(err(anything()))
        );

        let err = result
            .expect("invalid file should return a result")
            .map_or_else(|err| err, |_| panic!("invalid file should fail to convert"));

        assert_that!(err.to_string(), contains_substring(expected_error));
    }

    #[test]
    fn test_scratch_from_when_io_error_returns_some_expected_err() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "test error");

        let result = Scratch::from(Err(io_err));

        assert_that!(
            result.as_ref().map(|res| res.as_ref().map(|_| ())),
            some(err(anything()))
        );

        let err = result
            .expect("I/O failure should return a result")
            .map_or_else(|err| err, |_| panic!("I/O failure should propagate"));

        assert_that!(err.to_string(), contains_substring("test error"));
    }

    #[test]
    fn test_scratch_dest_file_path_returns_expected_path() {
        let scratch = Scratch {
            display_name: "test.txt".to_string(),
            base_name: "test".to_string(),
            extension: "txt".to_string(),
            path: PathBuf::from("/some/path/test.txt"),
        };

        let date_time = ZonedDateTime::now()
            .with()
            .year(2023)
            .month(1)
            .day(1)
            .hour(12)
            .minute(0)
            .second(0)
            .subsec_nanosecond(0)
            .build()
            .unwrap();

        let result = scratch.dest_file_path(Path::new("/tmp"), &date_time);

        assert_that!(result, eq(PathBuf::from("/tmp/test-20230101-120000.txt")));
    }

    fn dummy_dir_entry(file_name: &str) -> (TempDir, DirEntry) {
        let tmp_dir = TempDir::new().unwrap();
        let file_path = tmp_dir.path().join(file_name);
        std::fs::write(&file_path, "content").unwrap();
        let mut read_dir = std::fs::read_dir(tmp_dir.path()).unwrap();

        (tmp_dir, read_dir.next().unwrap().unwrap())
    }
}
