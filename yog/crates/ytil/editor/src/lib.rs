//! Parse `path:line[:column]` specs and build editor open commands for Helix / Nvim panes.
//!
//! Supports absolute or relative paths (resolved against a pane's cwd) and returns shell snippets
//! to open a file and place the cursor at the requested position.

use core::str::FromStr;
use std::path::Path;

use nutype::nutype;
use rootcause::Report;
use rootcause::prelude::ResultExt;
use rootcause::report;
use ytil_wezterm::WeztermPane;

/// Supported text editors for file operations.
pub enum Editor {
    /// Helix editor.
    Hx,
    /// Nvim editor.
    Nvim,
}

impl Editor {
    /// Generates a command string to open the specified [`FileToOpen`] in the [`Editor`].
    pub fn open_file_cmd(&self, file_to_open: &FileToOpen) -> String {
        let path = file_to_open.path.as_str();
        let line_nbr = file_to_open.line_nbr;
        let column = file_to_open.column;

        match self {
            Self::Hx => format!("':o {path}:{line_nbr}'"),
            Self::Nvim => format!(":e {path} | :call cursor({line_nbr}, {column})"),
        }
    }

    /// Returns the pane titles associated with the [`Editor`] variant.
    pub const fn pane_titles(&self) -> &[&str] {
        match self {
            Self::Hx => &["hx"],
            Self::Nvim => &["nvim", "nv"],
        }
    }
}

/// Parses an [`Editor`] from a string representation.
impl FromStr for Editor {
    type Err = Report;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "hx" => Ok(Self::Hx),
            "nvim" | "nv" => Ok(Self::Nvim),
            unknown => Err(report!("unknown editor").attach(format!("value={unknown}"))),
        }
    }
}

/// A nonnegative editor coordinate; zero retains the editor's default positioning behavior.
#[nutype(
    default = 0,
    validate(greater_or_equal = 0),
    derive(Clone, Copy, Debug, Default, Eq, PartialEq, Display, FromStr)
)]
pub struct FileCoordinate(i64);

/// Represents a file to be opened in an editor with optional line and column positioning.
#[derive(Debug, Eq, PartialEq)]
pub struct FileToOpen {
    /// The column number to position the cursor (nonnegative, defaults to 0).
    pub column: FileCoordinate,
    /// The line number to position the cursor (nonnegative, defaults to 0).
    pub line_nbr: FileCoordinate,
    /// The filesystem path to the file.
    pub path: String,
}

/// Attempts to create a [`FileToOpen`] from a file path, pane ID, and list of panes.
impl TryFrom<(&str, i64, &[WeztermPane])> for FileToOpen {
    type Error = Report;

    fn try_from((file_to_open, pane_id, panes): (&str, i64, &[WeztermPane])) -> Result<Self, Self::Error> {
        if Path::new(file_to_open).is_absolute() {
            return Self::from_str(file_to_open);
        }

        let mut source_pane_absolute_cwd = panes
            .iter()
            .find(|pane| pane.pane_id == pane_id)
            .ok_or_else(|| report!("missing pane"))
            .attach_with(|| format!("pane_id={pane_id} panes={panes:#?}"))?
            .absolute_cwd();

        source_pane_absolute_cwd.push(file_to_open);

        Ok(Self::from_str(
            source_pane_absolute_cwd
                .to_str()
                .ok_or_else(|| report!("cannot get path str"))
                .attach_with(|| format!("path={}", source_pane_absolute_cwd.display()))?,
        )
        .context("error parsing file to open")
        .attach_with(|| format!("file_to_open={file_to_open} pane_id={pane_id}"))?)
    }
}

/// Parses a [`FileToOpen`] from a string in the format "path:line:column".
impl FromStr for FileToOpen {
    type Err = Report;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut parts = s.split(':');

        let path = parts
            .next()
            .ok_or_else(|| report!("file path missing"))
            .attach_with(|| format!("str={s}"))?;

        let line_nbr = parts
            .next()
            .map(str::parse::<FileCoordinate>)
            .transpose()
            .context("invalid line number")
            .attach_with(|| format!("str={s:?}"))?
            .unwrap_or_default();

        let column = parts
            .next()
            .map(str::parse::<FileCoordinate>)
            .transpose()
            .context("invalid column number")
            .attach_with(|| format!("str={s:?}"))?
            .unwrap_or_default();

        if !Path::new(path)
            .try_exists()
            .context("error checking if file exists")
            .attach_with(|| format!("path={path:?}"))?
        {
            Err(report!("file missing")).attach_with(|| format!("path={path}"))?;
        }

        Ok(Self {
            path: path.into(),
            line_nbr,
            column,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use test_that::prelude::*;
    use ytil_wezterm::WeztermPane;
    use ytil_wezterm::WeztermPaneSize;

    use super::*;

    #[rstest::rstest]
    #[case::negative_line("Cargo.toml:-1:0")]
    #[case::negative_column("Cargo.toml:0:-1")]
    #[case::both_negative("Cargo.toml:-1:-1")]
    fn test_file_to_open_when_coordinate_is_negative_returns_error(#[case] input: &str) {
        assert_that!(input.parse::<FileToOpen>(), err(anything()));
    }

    #[rstest::rstest]
    #[case::minus_one(-1)]
    #[case::minimum(i64::MIN)]
    fn test_file_coordinate_when_value_is_negative_returns_error(#[case] value: i64) {
        let _error = FileCoordinate::try_new(value).expect_err("negative coordinates must be rejected");
    }

    #[rstest::rstest]
    #[case::minimum(0)]
    #[case::maximum(i64::MAX)]
    fn test_file_coordinate_when_value_is_at_bounds_returns_value(#[case] value: i64) {
        let coordinate = FileCoordinate::try_new(value).expect("nonnegative coordinates must be accepted");

        assert_eq!(coordinate.into_inner(), value);
    }

    #[test]
    fn test_file_coordinate_when_defaulted_returns_zero() {
        assert_eq!(FileCoordinate::default().into_inner(), 0);
    }

    #[test]
    fn test_open_file_cmd_returns_the_expected_cmd_string() {
        let file = FileToOpen {
            path: "src/main.rs".into(),
            line_nbr: FileCoordinate::try_new(12).expect("test coordinate should be valid"),
            column: FileCoordinate::try_new(5).expect("test coordinate should be valid"),
        };

        assert_eq!(Editor::Hx.open_file_cmd(&file), "':o src/main.rs:12'");
        assert_eq!(
            Editor::Nvim.open_file_cmd(&file),
            ":e src/main.rs | :call cursor(12, 5)"
        );
    }

    #[test]
    fn test_pane_titles_are_the_expected_ones() {
        assert_eq!(Editor::Hx.pane_titles(), &["hx"]);
        assert_eq!(Editor::Nvim.pane_titles(), &["nvim", "nv"]);
    }

    #[test]
    fn test_editor_from_str_when_input_varies_returns_expected_editor() {
        assert_that!(
            Editor::from_str("hx").map(|editor| editor
                .pane_titles()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()),
            ok(eq(vec!["hx"]))
        );
        assert_that!(
            Editor::from_str("nvim").map(|editor| editor
                .pane_titles()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()),
            ok(eq(vec!["nvim", "nv"]))
        );
        assert_that!(
            Editor::from_str("nv").map(|editor| editor
                .pane_titles()
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()),
            ok(eq(vec!["nvim", "nv"]))
        );
        assert_that!(
            Editor::from_str("unknown")
                .map(|editor| editor.pane_titles().iter().map(ToString::to_string).collect::<Vec<_>>())
                .map_err(|err| err.to_string()),
            err(contains_substring("unknown editor"))
        );
    }

    #[test]
    fn test_file_to_open_from_str_when_input_varies_returns_expected_file() {
        let root_dir = std::env::current_dir().unwrap();
        // We should always have a Cargo.toml...
        let dummy_path = root_dir.join("Cargo.toml").to_string_lossy().into_owned();

        let expected = FileToOpen {
            path: dummy_path.clone(),
            line_nbr: FileCoordinate::default(),
            column: FileCoordinate::default(),
        };

        assert_that!(FileToOpen::from_str(&dummy_path), ok(eq(expected)));

        let expected = FileToOpen {
            path: dummy_path.clone(),
            line_nbr: FileCoordinate::try_new(3).expect("test coordinate should be valid"),
            column: FileCoordinate::default(),
        };

        assert_that!(FileToOpen::from_str(&format!("{dummy_path}:3")), ok(eq(expected)));

        let input = format!("{dummy_path}:3:7");

        let expected = FileToOpen {
            path: dummy_path,
            line_nbr: FileCoordinate::try_new(3).expect("test coordinate should be valid"),
            column: FileCoordinate::try_new(7).expect("test coordinate should be valid"),
        };

        assert_that!(FileToOpen::from_str(&input), ok(eq(expected)));
    }

    #[test]
    fn test_try_from_errors_when_pane_is_missing() {
        let panes: Vec<WeztermPane> = vec![];

        assert_that!(
            (FileToOpen::try_from(("README.md", 999, panes.as_slice()))).map(|_| ()),
            err(displays_as(contains_substring("missing pane")))
        );
    }

    #[test]
    fn test_try_from_errors_when_relative_file_is_missing() {
        let dir = std::env::current_dir().unwrap();
        let panes = vec![pane_with(1, 1, &dir)];

        assert_that!(
            (FileToOpen::try_from(("definitely_missing_12345__file.rs", 1, panes.as_slice()))).map(|_| ()),
            err(displays_as(contains_substring("error parsing file to open")))
        );
    }

    #[test]
    fn test_try_from_resolves_relative_existing_file() {
        let dir = std::env::current_dir().unwrap();
        let panes = vec![pane_with(7, 1, &dir)];

        let expected = FileToOpen {
            path: dir.join("Cargo.toml").to_string_lossy().into_owned(),
            line_nbr: FileCoordinate::default(),
            column: FileCoordinate::default(),
        };

        assert_that!(
            FileToOpen::try_from(("Cargo.toml", 7, panes.as_slice())),
            ok(eq(expected))
        );
    }

    fn pane_with(pane_id: i64, tab_id: i64, cwd_fs: &std::path::Path) -> WeztermPane {
        WeztermPane {
            cursor_shape: "Block".into(),
            cursor_visibility: "Visible".into(),
            cursor_x: 0,
            cursor_y: 0,
            // Use double-slash host form so absolute_cwd drops the first two components and yields the real filesystem
            // path.
            cwd: PathBuf::from(format!("file://host{}", cwd_fs.display())),
            is_active: true,
            is_zoomed: false,
            left_col: 0,
            pane_id,
            size: WeztermPaneSize {
                cols: 80,
                dpi: 96,
                pixel_height: 800,
                pixel_width: 600,
                rows: 24,
            },
            tab_id,
            tab_title: "tab".into(),
            title: "hx".into(),
            top_row: 0,
            tty_name: "tty".into(),
            window_id: 1,
            window_title: "win".into(),
            workspace: "default".into(),
        }
    }
}
