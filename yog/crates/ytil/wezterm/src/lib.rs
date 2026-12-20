//! Discover `WezTerm` panes and build command strings for sending text, submitting input or activating panes.
//!
//! Query panes (`wezterm cli list`) and generate shell‑safe strings for actions. Helpers locate sibling
//! panes in the same tab by title and derive absolute working directories from file URIs.

use std::env;
use std::path::PathBuf;
use std::process::Command;

use rootcause::prelude::ResultExt;
use rootcause::report;
use serde::Deserialize;

const BIN: &str = "wezterm";

/// Generates a command string to send text to a specific [`WeztermPane`] using the `WezTerm` CLI.
pub fn send_text_to_pane_cmd(text: &str, pane_id: i64) -> String {
    format!("{BIN} cli send-text {text} --pane-id '{pane_id}' --no-paste")
}

/// Generates a command string to submit (send a carriage return) to a specific [`WeztermPane`].
pub fn submit_pane_cmd(pane_id: i64) -> String {
    format!(r#"printf "\r" | {BIN} cli send-text --pane-id '{pane_id}' --no-paste"#)
}

/// Generates a command string to activate a specific [`WeztermPane`] using the `WezTerm` CLI.
pub fn activate_pane_cmd(pane_id: i64) -> String {
    format!("{BIN} cli activate-pane --pane-id '{pane_id}'")
}

/// Retrieves the current pane ID from the `WEZTERM_PANE` environment variable.
///
/// # Errors
/// - A required environment variable is missing or invalid Unicode.
/// - `WEZTERM_PANE` cannot be parsed as an integer.
/// - `WEZTERM_PANE` is unset.
pub fn get_current_pane_id() -> rootcause::Result<i64> {
    let value = env::var("WEZTERM_PANE").context("error missing WEZTERM_PANE environment variable")?;

    Ok(value
        .parse()
        .context("error parsing WEZTERM_PANE value as i64")
        .attach_with(|| format!("value={value:?}"))?)
}

/// Retrieves all `WezTerm` panes using the `WezTerm` CLI.
///
/// The `envs` parameter is required because `WezTerm` may not be found in the PATH
/// when called by the `oe` CLI when a file path is clicked in `WezTerm` itself.
///
/// # Errors
/// - Invoking `wezterm` (list command) fails or returns a non-zero exit status.
/// - Output JSON cannot be deserialized into panes.
pub fn get_all_panes(envs: &[(&str, &str)]) -> rootcause::Result<Vec<WeztermPane>> {
    let mut cmd = Command::new(BIN);
    cmd.args(["cli", "list", "--format", "json"]);
    cmd.envs(envs.iter().copied());

    Ok(
        serde_json::from_slice(&cmd.output().context("error running wezterm cli list")?.stdout)
            .context("error parsing wezterm cli list output")
            .attach("format=JSON")?,
    )
}

/// Finds a sibling [`WeztermPane`] in the same tab that matches one of the given titles.
///
/// # Errors
/// - No pane in the same tab matches any of `pane_titles`.
/// - The current pane ID is not present in `panes`.
pub fn get_sibling_pane_with_titles(
    panes: &[WeztermPane],
    current_pane_id: i64,
    pane_titles: &[&str],
) -> rootcause::Result<WeztermPane> {
    let current_pane_tab_id = panes
        .iter()
        .find(|w| w.pane_id == current_pane_id)
        .ok_or_else(|| report!("Error finding current pane"))
        .attach_with(|| format!("pane_id={current_pane_id} panes={panes:#?}"))?
        .tab_id;

    Ok(panes
        .iter()
        .find(|w| w.tab_id == current_pane_tab_id && pane_titles.contains(&w.title.as_str()))
        .ok_or_else(|| {
            report!("Error finding pane title in tab")
                .attach(format!("pane_titles={pane_titles:#?} tab_id={current_pane_tab_id}"))
        })?
        .clone())
}

/// Represents a `WezTerm` pane with all its properties and state information.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(any(test, feature = "fake"), derive(fake::Dummy))]
pub struct WeztermPane {
    /// The shape of the cursor.
    pub cursor_shape: String,
    /// The visibility state of the cursor.
    pub cursor_visibility: String,
    /// The X coordinate of the cursor.
    pub cursor_x: i64,
    /// The Y coordinate of the cursor.
    pub cursor_y: i64,
    /// The current working directory as a file URI.
    pub cwd: PathBuf,
    /// Whether this pane is currently active.
    pub is_active: bool,
    /// Whether this pane is zoomed (maximized).
    pub is_zoomed: bool,
    /// The left column position of the pane.
    pub left_col: i64,
    /// The unique ID of this pane.
    pub pane_id: i64,
    /// The size dimensions of the pane.
    pub size: WeztermPaneSize,
    /// The ID of the tab containing this pane.
    pub tab_id: i64,
    /// The title of the tab containing this pane.
    pub tab_title: String,
    /// The title of the pane.
    pub title: String,
    /// The top row position of the pane.
    pub top_row: i64,
    /// The TTY device name associated with this pane.
    pub tty_name: String,
    /// The ID of the window containing this pane.
    pub window_id: i64,
    /// The title of the window containing this pane.
    pub window_title: String,
    /// The workspace name.
    pub workspace: String,
}

impl WeztermPane {
    /// Given two [`WeztermPane`] checks if they are in the same tab and if the first
    /// has a current working directory that is the same or a child of the second one.
    pub fn is_sibling_terminal_pane_of(&self, other: &Self) -> bool {
        self.pane_id != other.pane_id && self.tab_id == other.tab_id && self.cwd.starts_with(&other.cwd)
    }

    /// Converts the current working directory from a file URI to an absolute [`PathBuf`].
    pub fn absolute_cwd(&self) -> PathBuf {
        let mut path_parts = self.cwd.components();
        path_parts.next(); // Skip `file://`
        path_parts.next(); // Skip hostname

        PathBuf::from("/").join(path_parts.collect::<PathBuf>())
    }
}

/// Represents the size and dimensions of a `WezTerm` pane.
#[derive(Clone, Debug, Deserialize)]
#[cfg_attr(any(test, feature = "fake"), derive(fake::Dummy))]
pub struct WeztermPaneSize {
    /// Number of character columns in the pane.
    pub cols: i64,
    /// Dots per inch (DPI) of the display.
    pub dpi: i64,
    /// Height of the pane in pixels.
    pub pixel_height: i64,
    /// Width of the pane in pixels.
    pub pixel_width: i64,
    /// Number of character rows in the pane.
    pub rows: i64,
}

#[cfg(test)]
mod tests {
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_send_text_to_pane_cmd_returns_the_expected_bash_cmd_string() {
        assert_that!(
            send_text_to_pane_cmd("echo hi", 7),
            eq("wezterm cli send-text echo hi --pane-id '7' --no-paste")
        );
    }

    #[test]
    fn test_submit_pane_cmd_returns_the_expected_bash_cmd_string() {
        assert_that!(
            submit_pane_cmd(3),
            eq("printf \"\\r\" | wezterm cli send-text --pane-id '3' --no-paste")
        );
    }

    #[test]
    fn test_activate_pane_cmd_returns_the_expected_bash_cmd_string() {
        assert_that!(activate_pane_cmd(9), eq("wezterm cli activate-pane --pane-id '9'"));
    }

    #[test]
    fn test_get_sibling_pane_with_titles_returns_the_expected_match_in_same_tab() {
        let panes = vec![
            pane_with(1, 10, "file:///host/home/user/project", "hx"),
            pane_with(2, 10, "file:///host/home/user/project", "shell"),
            pane_with(3, 11, "file:///host/home/user/other", "hx"),
        ];

        assert_that!(
            get_sibling_pane_with_titles(&panes, 2, &["hx"]),
            ok(result_of!(|sibling: &WeztermPane| sibling.pane_id, eq(1)))
        );
    }

    #[test]
    fn test_get_sibling_pane_with_titles_errors_when_no_title_match() {
        let panes = vec![pane_with(1, 10, "file:///host/home/user/project", "shell")];

        assert_that!(
            (get_sibling_pane_with_titles(&panes, 1, &["hx"])).map(|_| ()),
            err(displays_as(contains_substring("Error finding pane title in tab")))
        );
    }

    #[test]
    fn test_absolute_cwd_strips_file_uri_prefix() {
        let pane = pane_with(1, 10, "file:///localhost/Users/alice/src", "hx");
        let abs = pane.absolute_cwd();

        assert_that!(abs.to_string_lossy().as_ref(), starts_with("/Users/alice/src"));
    }

    #[test]
    fn test_is_sibling_terminal_pane_of_when_pane_titles_match_returns_expected_bool() {
        let root = pane_with(1, 10, "file:///localhost/Users/alice/src", "hx");
        let child = pane_with(2, 10, "file:///localhost/Users/alice/src/project", "shell");
        let other_tab = pane_with(3, 11, "file:///localhost/Users/alice/src/project", "shell");

        assert_that!(child.is_sibling_terminal_pane_of(&root), eq(true));
        assert_that!(root.is_sibling_terminal_pane_of(&root), eq(false));
        assert_that!(other_tab.is_sibling_terminal_pane_of(&root), eq(false));
    }

    fn pane_with(id: i64, tab: i64, cwd: &str, title: &str) -> WeztermPane {
        WeztermPane {
            cursor_shape: "Block".into(),
            cursor_visibility: "Visible".into(),
            cursor_x: 0,
            cursor_y: 0,
            cwd: PathBuf::from(cwd),
            is_active: false,
            is_zoomed: false,
            left_col: 0,
            pane_id: id,
            size: WeztermPaneSize {
                cols: 80,
                dpi: 96,
                pixel_height: 800,
                pixel_width: 600,
                rows: 24,
            },
            tab_id: tab,
            tab_title: "tab".into(),
            title: title.into(),
            top_row: 0,
            tty_name: "tty".into(),
            window_id: 1,
            window_title: "win".into(),
            workspace: "default".into(),
        }
    }
}
