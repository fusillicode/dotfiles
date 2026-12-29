use std::env;
use std::io::Write;

use crossterm::Command;
use crossterm::QueueableCommand;
use crossterm::cursor::Hide;
use crossterm::cursor::MoveTo;
use crossterm::cursor::RestorePosition;
use crossterm::cursor::SavePosition;
use crossterm::style::Attribute;
use crossterm::style::Print;
use crossterm::style::ResetColor;
use crossterm::style::SetAttribute;
use crossterm::style::SetBackgroundColor;
use crossterm::style::SetForegroundColor;
use muxr_config::TabBarConfig;
use muxr_core::LayoutSnapshot;
use muxr_core::PaneSnapshot;
use muxr_core::RenderColor;
use muxr_core::TabId;
use muxr_core::TabSnapshot;
use muxr_core::TrackedProcessState;
use rootcause::prelude::ResultExt;
use unicode_width::UnicodeWidthChar;

const ROWS_PER_TAB: u16 = 4;
const SEPARATOR: &str = "\u{2502}";

/// Queue the left tab sidebar.
///
/// # Errors
/// - The sidebar cmds cannot be written.
pub fn queue(
    stdout: &mut impl Write,
    config: TabBarConfig,
    layout: &LayoutSnapshot,
    rows: u16,
) -> rootcause::Result<()> {
    queue_cmd(stdout, Hide)?;
    queue_cmd(stdout, SavePosition)?;

    let tabs = sidebar_tabs(layout);
    let mut row = 0;

    for tab in &tabs {
        let title = title_label(tab.title, usize::from(config.width.saturating_sub(2)));

        let lines = [
            (title.as_str(), TrackedProcessState::None),
            (tab.path_label.as_str(), TrackedProcessState::None),
            (tab.cmd_label.as_deref().unwrap_or(""), tab.tracked_process_state),
            ("", TrackedProcessState::None),
        ];

        for (text, activity) in lines {
            if row >= rows {
                break;
            }

            queue_sidebar_row(stdout, config, row, tab.state, activity, text)?;
            row = row.saturating_add(1);
        }

        if row >= rows {
            break;
        }
    }

    while row < rows {
        queue_sidebar_row(
            stdout,
            config,
            row,
            TabBarItemState::Inactive,
            TrackedProcessState::None,
            "",
        )?;

        row = row.saturating_add(1);
    }

    queue_cmd(stdout, ResetColor)?;
    queue_cmd(stdout, SetAttribute(Attribute::Reset))?;
    queue_cmd(stdout, RestorePosition)?;

    Ok(())
}

#[must_use]
pub fn tab_id_at_row(layout: &LayoutSnapshot, row: u16) -> Option<TabId> {
    let index = usize::from(row / ROWS_PER_TAB);

    layout.tabs().get(index).map(|tab| *tab.id())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TabBarItemState {
    Active,
    Inactive,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct SidebarTab<'a> {
    title: &'a str,
    state: TabBarItemState,
    tracked_process_state: TrackedProcessState,
    cmd_label: Option<String>,
    path_label: String,
}

fn queue_sidebar_row(
    stdout: &mut impl Write,
    config: TabBarConfig,
    row: u16,
    state: TabBarItemState,
    tracked_process_state: TrackedProcessState,
    text: &str,
) -> rootcause::Result<()> {
    let content_width = usize::from(config.width.saturating_sub(2));
    queue_cmd(stdout, MoveTo(0, row))?;

    queue_cmd(
        stdout,
        SetBackgroundColor(crate::frame_buffer::crossterm_color(config.bg)),
    )?;

    queue_cmd(
        stdout,
        SetForegroundColor(if state == TabBarItemState::Active {
            crate::frame_buffer::crossterm_color(config.rail.active_fg)
        } else {
            crate::frame_buffer::crossterm_color(config.rail.inactive_fg)
        }),
    )?;

    queue_cmd(stdout, Print("\u{258e}"))?;
    queue_sidebar_text_style(stdout, config, state)?;

    // Keep normal labels flush after the rail; marker rows prefix the dot and one space.
    let marker_width = if tracked_process_state_dot_color(config, tracked_process_state).is_some() {
        2
    } else {
        0
    };

    // Alacritty advances its grid per codepoint using `unicode-width`, so a Rust character
    // count is not a terminal width. Use the same cell contract for truncation and padding.
    let label = take_terminal_cells(text, content_width.saturating_sub(marker_width));
    let used_width = terminal_cell_width(&label).saturating_add(marker_width);
    queue_tracked_process_state_marker(stdout, config, state, tracked_process_state)?;
    queue_cmd(stdout, Print(&label))?;
    queue_sidebar_text_style(stdout, config, state)?;
    let trailing_width = content_width.saturating_sub(used_width);

    if trailing_width > 0 {
        queue_cmd(stdout, Print(pad("", trailing_width)))?;
    }

    queue_cmd(stdout, SetAttribute(Attribute::Reset))?;

    queue_cmd(
        stdout,
        SetBackgroundColor(crate::frame_buffer::crossterm_color(config.bg)),
    )?;

    queue_cmd(
        stdout,
        SetForegroundColor(crate::frame_buffer::crossterm_color(config.separator_fg)),
    )?;

    queue_cmd(stdout, Print(SEPARATOR))?;

    Ok(())
}

fn queue_sidebar_text_style(
    stdout: &mut impl Write,
    config: TabBarConfig,
    state: TabBarItemState,
) -> rootcause::Result<()> {
    queue_cmd(stdout, SetAttribute(Attribute::Reset))?;

    queue_cmd(
        stdout,
        SetBackgroundColor(crate::frame_buffer::crossterm_color(config.bg)),
    )?;

    queue_cmd(
        stdout,
        SetForegroundColor(if state == TabBarItemState::Active {
            crate::frame_buffer::crossterm_color(config.active_fg)
        } else {
            crate::frame_buffer::crossterm_color(config.inactive_fg)
        }),
    )?;

    if state == TabBarItemState::Active {
        queue_cmd(stdout, SetAttribute(Attribute::Bold))?;
    }

    Ok(())
}

fn queue_tracked_process_state_marker(
    stdout: &mut impl Write,
    config: TabBarConfig,
    state: TabBarItemState,
    tracked_process_state: TrackedProcessState,
) -> rootcause::Result<()> {
    let Some(color) = tracked_process_state_dot_color(config, tracked_process_state) else {
        return Ok(());
    };

    queue_cmd(stdout, SetAttribute(Attribute::Bold))?;
    queue_cmd(stdout, SetForegroundColor(crate::frame_buffer::crossterm_color(color)))?;
    queue_cmd(stdout, Print("\u{2022}"))?;
    queue_sidebar_text_style(stdout, config, state)?;
    queue_cmd(stdout, Print(" "))?;

    Ok(())
}

const fn tracked_process_state_dot_color(
    config: TabBarConfig,
    tracked_process_state: TrackedProcessState,
) -> Option<RenderColor> {
    match tracked_process_state {
        TrackedProcessState::Busy => Some(config.tracked_process.busy_fg),
        TrackedProcessState::Unseen => Some(config.tracked_process.unseen_fg),
        TrackedProcessState::None | TrackedProcessState::Seen => None,
    }
}

fn sidebar_tabs(layout: &LayoutSnapshot) -> Vec<SidebarTab<'_>> {
    let home = env::var("HOME").ok();

    sidebar_tabs_with_home(layout, home.as_deref())
}

fn sidebar_tabs_with_home<'a>(layout: &'a LayoutSnapshot, home: Option<&str>) -> Vec<SidebarTab<'a>> {
    layout
        .tabs()
        .iter()
        .map(|tab| {
            let state = if tab.id() == layout.active_tab() {
                TabBarItemState::Active
            } else {
                TabBarItemState::Inactive
            };

            let display_pane = display_pane(tab, state);

            SidebarTab {
                title: display_pane.map_or("", |pane| pane.title.as_str()),
                state,
                tracked_process_state: display_pane.map_or_default(|pane| pane.tracked_process_state),
                cmd_label: cmd_label(display_pane),
                path_label: path_label(tab, display_pane, home),
            }
        })
        .collect()
}

fn display_pane(tab: &TabSnapshot, state: TabBarItemState) -> Option<&PaneSnapshot> {
    if state == TabBarItemState::Active && tab.panes().len() > 1 {
        return unfocused_unseen_tracked_process_pane(tab).or_else(|| active_pane(tab));
    }

    inactive_tab_display_pane(tab)
}

fn unfocused_unseen_tracked_process_pane(tab: &TabSnapshot) -> Option<&PaneSnapshot> {
    tab.panes()
        .iter()
        .find(|pane| &pane.id != tab.active_pane() && pane.tracked_process_state == TrackedProcessState::Unseen)
}

fn inactive_tab_display_pane(tab: &TabSnapshot) -> Option<&PaneSnapshot> {
    // Inactive tabs need one representative pane: attention/running state wins, while
    // idle tracked processes still keep their label and no dot. Ties use focus recency.
    focused_pane_with_tracked_process_state(tab, TrackedProcessState::Unseen)
        .or_else(|| focused_pane_with_tracked_process_state(tab, TrackedProcessState::Busy))
        .or_else(|| focused_pane_with_tracked_process_state(tab, TrackedProcessState::Seen))
        .or_else(|| active_pane(tab))
}

fn focused_pane_with_tracked_process_state(
    tab: &TabSnapshot,
    tracked_process_state: TrackedProcessState,
) -> Option<&PaneSnapshot> {
    tab.panes()
        .iter()
        .filter(|pane| pane.tracked_process_state == tracked_process_state)
        .max_by_key(|pane| pane.focus_seq)
}

fn title_label(title: &str, width: usize) -> String {
    if width == 0 || terminal_cell_width(title) <= width {
        return take_terminal_cells(title, width);
    }

    let mut label = take_terminal_cells(title, width.saturating_sub(1));
    label.push('…');

    label
}

fn cmd_label(pane: Option<&PaneSnapshot>) -> Option<String> {
    pane.and_then(|pane| pane.cmd_label.as_deref())
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty())
        .map(ToOwned::to_owned)
}

fn path_label(tab: &TabSnapshot, pane: Option<&PaneSnapshot>, home: Option<&str>) -> String {
    let cwd = pane.map_or("", |pane| pane.cwd.trim());

    if cwd.is_empty() {
        tab.title().to_owned()
    } else {
        short_cwd_with_home(cwd, home)
    }
}

fn active_pane(tab: &TabSnapshot) -> Option<&PaneSnapshot> {
    tab.panes().iter().find(|pane| &pane.id == tab.active_pane())
}

fn short_cwd_with_home(cwd: &str, home: Option<&str>) -> String {
    let cwd = cwd.trim();

    if cwd.is_empty() {
        return String::new();
    }

    let (prefix, rest) = strip_home_or_root(cwd, home);

    let components = rest
        .split('/')
        .filter(|component| !component.is_empty())
        .collect::<Vec<_>>();

    if components.is_empty() {
        return prefix;
    }

    let mut out = prefix;

    for (index, component) in components.iter().enumerate() {
        let segment = if index.saturating_add(1) == components.len() {
            (*component).to_owned()
        } else {
            component.chars().next().map_or_else(String::new, |ch| ch.to_string())
        };

        push_path_segment(&mut out, &segment);
    }

    out
}

fn strip_home_or_root<'a>(cwd: &'a str, home: Option<&str>) -> (String, &'a str) {
    if let Some(home) = home.filter(|home| !home.is_empty())
        && (cwd == home || cwd.strip_prefix(home).is_some_and(|rest| rest.starts_with('/')))
    {
        let rest = cwd.strip_prefix(home).unwrap_or(cwd).trim_start_matches('/');

        return ("~".to_owned(), rest);
    }

    cwd.strip_prefix('/')
        .map_or_else(|| (String::new(), cwd), |rest| ("/".to_owned(), rest))
}

fn push_path_segment(out: &mut String, segment: &str) {
    if !out.is_empty() && out != "/" {
        out.push('/');
    }

    out.push_str(segment);
}

fn pad(text: &str, width: usize) -> String {
    let mut out = take_terminal_cells(text, width);
    let used_width = terminal_cell_width(&out);

    for _ in used_width..width {
        out.push(' ');
    }

    out
}

fn take_terminal_cells(text: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut width = 0_usize;
    let mut pending_zero_width = String::new();

    for character in text.chars() {
        let character_width = character.width().unwrap_or(0);

        if character_width == 0 {
            pending_zero_width.push(character);
            continue;
        }

        let Some(next_width) = width.checked_add(character_width) else {
            pending_zero_width.clear();
            break;
        };

        if next_width > max_width {
            // Dropping pending characters avoids a dangling emoji joiner. We accept that this
            // can also drop a combining accent from the last visible letter at the cutoff.
            pending_zero_width.clear();
            break;
        }

        out.push_str(&pending_zero_width);
        pending_zero_width.clear();
        out.push(character);
        width = next_width;
    }

    // Do not leave a zero-width suffix dangling when truncation dropped its following base.
    if !out.is_empty() {
        out.push_str(&pending_zero_width);
    }

    out
}

fn terminal_cell_width(text: &str) -> usize {
    text.chars().map(|character| character.width().unwrap_or(0)).sum()
}

fn queue_cmd<W, C>(stdout: &mut W, cmd: C) -> rootcause::Result<()>
where
    W: Write,
    C: Command,
{
    Ok(stdout.queue(cmd).map(|_| ()).context("failed to write muxr tab bar")?)
}

#[cfg(test)]
mod tests {
    use muxr_config::MuxrConfig;
    use muxr_core::PaneId;
    use rootcause::report;
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;

    #[test]
    fn test_sidebar_tabs_when_second_tab_is_active_uses_active_pane_cwd() -> rootcause::Result<()> {
        let layout = layout_snapshot(
            2,
            vec![
                self::tab_snapshot(
                    1,
                    "default",
                    1,
                    vec![self::pane_snapshot(
                        1,
                        "/Users/me/work/default",
                        None,
                        TrackedProcessState::None,
                    )?],
                )?,
                self::tab_snapshot(
                    2,
                    "tab 2",
                    2,
                    vec![self::pane_snapshot(
                        2,
                        "/Users/me/src/muxr",
                        Some("nvim"),
                        TrackedProcessState::None,
                    )?],
                )?,
            ],
        )?;

        assert_that!(
            sidebar_tabs_with_home(&layout, Some("/Users/me")),
            eq(vec![
                SidebarTab {
                    title: "",
                    state: TabBarItemState::Inactive,
                    tracked_process_state: TrackedProcessState::None,
                    cmd_label: None,
                    path_label: "~/w/default".to_owned(),
                },
                SidebarTab {
                    title: "",
                    state: TabBarItemState::Active,
                    tracked_process_state: TrackedProcessState::None,
                    cmd_label: Some("nvim".to_owned()),
                    path_label: "~/s/muxr".to_owned(),
                },
            ])
        );

        Ok(())
    }

    #[test]
    fn test_sidebar_tabs_when_inactive_tab_has_unseen_tracked_process_pane_uses_unseen_pane() -> rootcause::Result<()> {
        let layout = layout_snapshot(
            1,
            vec![
                self::tab_snapshot(
                    1,
                    "active",
                    1,
                    vec![self::pane_snapshot(1, "/tmp/active", None, TrackedProcessState::None)?],
                )?,
                self::tab_snapshot(
                    2,
                    "inactive",
                    2,
                    vec![
                        self::pane_snapshot(2, "/tmp/shell", Some("zsh"), TrackedProcessState::None)?,
                        self::pane_snapshot(4, "/tmp/cargo", Some("cargo test"), TrackedProcessState::Busy)?,
                        self::pane_snapshot(3, "/tmp/codex", Some("codex"), TrackedProcessState::Unseen)?,
                    ],
                )?,
            ],
        )?;

        assert_that!(
            sidebar_tabs_with_home(&layout, None),
            eq(vec![
                SidebarTab {
                    title: "",
                    state: TabBarItemState::Active,
                    tracked_process_state: TrackedProcessState::None,
                    cmd_label: None,
                    path_label: "/t/active".to_owned(),
                },
                SidebarTab {
                    title: "",
                    state: TabBarItemState::Inactive,
                    tracked_process_state: TrackedProcessState::Unseen,
                    cmd_label: Some("codex".to_owned()),
                    path_label: "/t/codex".to_owned(),
                },
            ])
        );

        Ok(())
    }

    #[rstest]
    #[case::unseen(
        TrackedProcessState::Unseen,
        "/tmp/unseen-old",
        "codex-old",
        "/tmp/unseen-recent",
        "codex-recent",
        "/t/unseen-recent",
        "codex-recent"
    )]
    #[case::busy(
        TrackedProcessState::Busy,
        "/tmp/busy-old",
        "claude-old",
        "/tmp/busy-recent",
        "claude-recent",
        "/t/busy-recent",
        "claude-recent"
    )]
    #[case::seen(
        TrackedProcessState::Seen,
        "/tmp/seen-old",
        "cursor-old",
        "/tmp/seen-recent",
        "cursor-recent",
        "/t/seen-recent",
        "cursor-recent"
    )]
    fn test_sidebar_tabs_when_inactive_tab_has_multiple_tracked_processes_in_same_state_uses_last_focused(
        #[case] tracked_process_state: TrackedProcessState,
        #[case] first_cwd: &str,
        #[case] first_cmd_label: &str,
        #[case] second_cwd: &str,
        #[case] second_cmd_label: &str,
        #[case] expected_path_label: &str,
        #[case] expected_cmd_label: &str,
    ) -> rootcause::Result<()> {
        let mut older_tracked_process_pane = pane_snapshot(4, first_cwd, Some(first_cmd_label), tracked_process_state)?;
        older_tracked_process_pane.focus_seq = 10;

        let mut recent_tracked_process_pane =
            pane_snapshot(3, second_cwd, Some(second_cmd_label), tracked_process_state)?;

        recent_tracked_process_pane.focus_seq = 20;
        recent_tracked_process_pane.title = "Recent task".to_owned();

        let layout = layout_snapshot(
            1,
            vec![
                self::tab_snapshot(
                    1,
                    "active",
                    1,
                    vec![self::pane_snapshot(1, "/tmp/active", None, TrackedProcessState::None)?],
                )?,
                self::tab_snapshot(
                    2,
                    "inactive",
                    2,
                    vec![
                        self::pane_snapshot(2, "/tmp/shell", Some("zsh"), TrackedProcessState::None)?,
                        older_tracked_process_pane,
                        recent_tracked_process_pane,
                    ],
                )?,
            ],
        )?;

        let tabs = sidebar_tabs_with_home(&layout, None);

        assert_that!(
            tabs[1],
            eq(SidebarTab {
                title: "Recent task",
                state: TabBarItemState::Inactive,
                tracked_process_state,
                cmd_label: Some(expected_cmd_label.to_owned()),
                path_label: expected_path_label.to_owned(),
            })
        );

        Ok(())
    }

    #[test]
    fn test_sidebar_tabs_when_inactive_tab_has_seen_tracked_process_uses_tracked_process_pane_without_dot_state()
    -> rootcause::Result<()> {
        let layout = layout_snapshot(
            1,
            vec![
                self::tab_snapshot(
                    1,
                    "active",
                    1,
                    vec![self::pane_snapshot(1, "/tmp/active", None, TrackedProcessState::None)?],
                )?,
                self::tab_snapshot(
                    2,
                    "inactive",
                    2,
                    vec![
                        self::pane_snapshot(2, "/tmp/shell", Some("zsh"), TrackedProcessState::None)?,
                        self::pane_snapshot(3, "/tmp/codex", Some("codex"), TrackedProcessState::Seen)?,
                    ],
                )?,
            ],
        )?;

        let tabs = sidebar_tabs_with_home(&layout, None);

        assert_that!(
            tabs[1],
            eq(SidebarTab {
                title: "",
                state: TabBarItemState::Inactive,
                tracked_process_state: TrackedProcessState::Seen,
                cmd_label: Some("codex".to_owned()),
                path_label: "/t/codex".to_owned(),
            })
        );

        Ok(())
    }

    #[test]
    fn test_sidebar_tabs_when_active_tab_has_unfocused_unseen_tracked_process_uses_tracked_process_pane()
    -> rootcause::Result<()> {
        let layout = layout_snapshot(
            1,
            vec![self::tab_snapshot(
                1,
                "default",
                1,
                vec![
                    self::pane_snapshot(1, "/tmp/shell", Some("zsh"), TrackedProcessState::None)?,
                    self::pane_snapshot(2, "/tmp/codex", Some("codex"), TrackedProcessState::Unseen)?,
                ],
            )?],
        )?;

        assert_that!(
            sidebar_tabs_with_home(&layout, None),
            eq(vec![SidebarTab {
                title: "",
                state: TabBarItemState::Active,
                tracked_process_state: TrackedProcessState::Unseen,
                cmd_label: Some("codex".to_owned()),
                path_label: "/t/codex".to_owned(),
            }])
        );

        Ok(())
    }

    #[rstest]
    #[case::home_project("/Users/me/project", Some("/Users/me"), "~/project")]
    #[case::home_nested("/Users/me/src/pkg/project", Some("/Users/me"), "~/s/p/project")]
    #[case::root_nested("/usr/local/bin", Some("/Users/me"), "/u/l/bin")]
    #[case::relative("target/debug", Some("/Users/me"), "t/debug")]
    fn test_short_cwd_with_home_returns_compact_path(
        #[case] cwd: &str,
        #[case] home: Option<&str>,
        #[case] expected: &str,
    ) {
        assert_that!(short_cwd_with_home(cwd, home), eq(expected));
    }

    #[test]
    fn test_take_terminal_cells_when_text_contains_zwj_emoji_uses_alacritty_codepoint_width() {
        let text = "👩‍🌾X";

        assert_that!(terminal_cell_width(text), eq(5));
        assert_that!(take_terminal_cells(text, 2), eq("👩"));
        assert_that!(take_terminal_cells(text, 3), eq("👩"));
        assert_that!(take_terminal_cells(text, 4), eq("👩‍🌾"));
        assert_that!(take_terminal_cells(text, 5), eq(text));
    }

    #[test]
    fn test_pad_when_text_contains_wide_codepoints_fills_remaining_terminal_cells() {
        assert_that!(pad("👩‍🌾", 6), eq("👩‍🌾  "));
    }

    #[test]
    fn test_queue_sidebar_row_when_path_contains_zwj_emoji_keeps_label_flush_after_rail() -> rootcause::Result<()> {
        let mut output = CountingWriter::default();
        let config = MuxrConfig::new()?.tab_bar;

        queue_sidebar_row(
            &mut output,
            config,
            0,
            TabBarItemState::Active,
            TrackedProcessState::None,
            "/t/👩‍🌾",
        )?;

        let visible = strip_ansi(&output.rendered_string()?);

        assert_that!(visible, starts_with("\u{258e}/t/👩‍🌾"));

        let Some((before_separator, _)) = visible.split_once(SEPARATOR) else {
            return Err(report!("Expected tab-bar separator"));
        };

        assert_that!(
            self::terminal_cell_width(before_separator),
            eq(usize::from(config.width.saturating_sub(1)))
        );
        assert_that!(self::terminal_cell_width(&visible), eq(usize::from(config.width)));

        Ok(())
    }

    #[test]
    fn test_queue_when_layout_is_rendered_writes_sidebar_without_flushing() -> rootcause::Result<()> {
        let layout = layout_snapshot(
            1,
            vec![self::tab_snapshot(
                1,
                "default",
                1,
                vec![self::pane_snapshot(
                    1,
                    "project",
                    Some("codex"),
                    TrackedProcessState::Busy,
                )?],
            )?],
        )?;

        let mut output = CountingWriter::default();

        queue(&mut output, MuxrConfig::new()?.tab_bar, &layout, 3)?;

        let rendered = output.rendered_string()?;

        assert_that!(rendered, contains_substring("project"));
        assert_that!(rendered, contains_substring("codex"));
        assert_that!(rendered, contains_substring("\u{2022}"));
        assert_that!(rendered, contains_substring(SEPARATOR));
        assert_that!(output.flushes, eq(0));

        Ok(())
    }

    #[test]
    fn test_queue_when_seen_tracked_process_is_rendered_shows_label_without_marker() -> rootcause::Result<()> {
        let layout = layout_snapshot(
            1,
            vec![self::tab_snapshot(
                1,
                "default",
                1,
                vec![self::pane_snapshot(
                    1,
                    "project",
                    Some("cx"),
                    TrackedProcessState::Seen,
                )?],
            )?],
        )?;

        let mut output = CountingWriter::default();

        queue(&mut output, MuxrConfig::new()?.tab_bar, &layout, 3)?;

        let visible = strip_ansi(&output.rendered_string()?);

        assert_that!(visible, contains_substring("\u{258e}cx"));
        assert_that!(visible, not(contains_substring("\u{2022} cx")));

        Ok(())
    }

    #[test]
    fn test_queue_when_tracked_process_marker_is_rendered_keeps_labels_flush_and_spaces_marker() -> rootcause::Result<()>
    {
        let layout = layout_snapshot(
            1,
            vec![self::tab_snapshot(
                1,
                "default",
                1,
                vec![self::pane_snapshot(
                    1,
                    "project",
                    Some("cx"),
                    TrackedProcessState::Busy,
                )?],
            )?],
        )?;

        let mut output = CountingWriter::default();

        queue(&mut output, MuxrConfig::new()?.tab_bar, &layout, 3)?;

        let visible = strip_ansi(&output.rendered_string()?);

        assert_that!(visible, contains_substring("\u{258e}project"));
        assert_that!(visible, contains_substring("\u{258e}\u{2022} cx"));
        assert_that!(visible, not(contains_substring("\u{258e} project")));
        assert_that!(visible, not(contains_substring("\u{258e} cx")));
        assert_that!(visible, not(contains_substring("\u{258e}cx \u{2022}")));

        Ok(())
    }

    #[test]
    fn test_queue_when_tab_is_rendered_adds_spacer_row_after_cmd_row() -> rootcause::Result<()> {
        let mut pane = pane_snapshot(1, "project", Some("cx"), TrackedProcessState::Busy)?;
        pane.title = "Fix login".to_owned();
        let layout = layout_snapshot(1, vec![tab_snapshot(1, "default", 1, vec![pane])?])?;
        let mut output = CountingWriter::default();

        queue(&mut output, MuxrConfig::new()?.tab_bar, &layout, 4)?;

        let visible = strip_ansi(&output.rendered_string()?);
        let rows = visible.split(SEPARATOR).map(str::trim_end).collect::<Vec<_>>();

        assert_that!(rows, eq(vec!["▎Fix login", "▎project", "▎• cx", "▎", ""]));

        Ok(())
    }

    #[rstest::rstest]
    #[case::fits("界ab", 4, "界ab")]
    #[case::wide("ab界x", 4, "ab…")]
    #[case::full("12345678901234567890", 19, "123456789012345678…")]
    #[case::empty("abc", 0, "")]
    fn test_title_label_when_width_is_limited_clips_at_cell_boundary(
        #[case] title: &str,
        #[case] width: usize,
        #[case] expected: &str,
    ) {
        let label = title_label(title, width);

        assert_that!(label, eq(expected));
    }

    #[rstest]
    #[case::first_title_row(0, Some(1))]
    #[case::first_path_row(1, Some(1))]
    #[case::first_cmd_row(2, Some(1))]
    #[case::first_spacer_row(3, Some(1))]
    #[case::second_title_row(4, Some(2))]
    #[case::second_path_row(5, Some(2))]
    #[case::second_cmd_row(6, Some(2))]
    #[case::second_spacer_row(7, Some(2))]
    #[case::below_tabs(8, None)]
    fn test_tab_id_at_row_when_row_varies_returns_clicked_tab(
        #[case] row: u16,
        #[case] expected: Option<u32>,
    ) -> rootcause::Result<()> {
        let layout = layout_snapshot(
            1,
            vec![
                self::tab_snapshot(
                    1,
                    "default",
                    1,
                    vec![self::pane_snapshot(1, "default", None, TrackedProcessState::None)?],
                )?,
                self::tab_snapshot(
                    2,
                    "tab 2",
                    2,
                    vec![self::pane_snapshot(2, "tab-2", None, TrackedProcessState::None)?],
                )?,
            ],
        )?;

        assert_that!(tab_id_at_row(&layout, row).map(TabId::get), eq(expected));

        Ok(())
    }

    #[derive(Default)]
    struct CountingWriter {
        bytes: Vec<u8>,
        flushes: usize,
    }

    impl CountingWriter {
        fn rendered_string(&self) -> rootcause::Result<String> {
            Ok(String::from_utf8(self.bytes.clone()).context("Tab bar test output was not UTF-8")?)
        }
    }

    impl std::io::Write for CountingWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.bytes.extend_from_slice(buf);

            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.flushes = self.flushes.saturating_add(1);

            Ok(())
        }
    }

    fn layout_snapshot(active_tab: u32, tabs: Vec<TabSnapshot>) -> rootcause::Result<LayoutSnapshot> {
        LayoutSnapshot::new(TabId::new(active_tab)?, tabs)
    }

    fn tab_snapshot(
        id: u32,
        title: &str,
        active_pane: u32,
        panes: Vec<PaneSnapshot>,
    ) -> rootcause::Result<TabSnapshot> {
        TabSnapshot::new(TabId::new(id)?, title, PaneId::new(active_pane)?, panes)
    }

    fn pane_snapshot(
        id: u32,
        cwd: &str,
        cmd_label: Option<&str>,
        tracked_process_state: TrackedProcessState,
    ) -> rootcause::Result<PaneSnapshot> {
        Ok(PaneSnapshot {
            tracked_process_state,
            cwd: cwd.to_owned(),
            cmd_label: cmd_label.map(str::to_owned),
            focus_seq: u64::from(id),
            id: PaneId::new(id)?,
            title: String::new(),
        })
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();

        while let Some(ch) = chars.next() {
            if ch != '\x1b' {
                out.push(ch);
                continue;
            }

            for escaped in chars.by_ref() {
                if escaped.is_ascii_alphabetic() {
                    break;
                }
            }
        }

        out
    }
}
