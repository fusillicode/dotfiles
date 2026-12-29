use std::env;
use std::io::Write;
use std::iter;
use std::ops::RangeInclusive;
use std::time::Duration;

use crossterm::cursor::MoveTo;
use crossterm::cursor::RestorePosition;
use crossterm::cursor::SavePosition;
use crossterm::style::Attribute;
use crossterm::style::Print;
use crossterm::style::SetAttribute;
use crossterm::style::SetBackgroundColor;
use crossterm::style::SetForegroundColor;
use muxr_config::TabBarConfig;
use muxr_core::ClientMouseEvent;
use muxr_core::ClientMousePosition;
use muxr_core::LayoutSnapshot;
use muxr_core::PaneSnapshot;
use muxr_core::RenderColor;
use muxr_core::TabId;
use muxr_core::TabSnapshot;
use muxr_core::TerminalSize;
use tab_bar::ACTIVITY_PREFIX;
use tokio::time::Instant;
use unicode_width::UnicodeWidthChar;

use crate::pane::mouse;
use crate::tab_bar;

const DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Default)]
#[cfg_attr(test, derive(Debug, Eq, PartialEq))]
pub enum Hover {
    #[default]
    Idle,
    Pending(Target, Instant),
    Visible(Target),
    Suppressed(Target),
}

impl Hover {
    pub(crate) fn has_visible_change_since(self, previous: Self) -> bool {
        self.visible_target() != previous.visible_target()
    }

    pub(crate) fn retain(&mut self, layout: &LayoutSnapshot) {
        if let Some(target) = self.target()
            && tab_bar::tab_id_at_row(layout, target.position.row) != Some(target.tab)
        {
            *self = Self::Idle;
        }
    }

    pub(crate) fn observe(&mut self, event: ClientMouseEvent, tab: Option<TabId>, now: Instant) {
        let Some(tab) = tab else {
            *self = Self::Idle;

            return;
        };

        let target = Target {
            tab,
            position: event.position,
        };

        if !mouse::is_passive_motion(event) {
            *self = Self::Suppressed(target);
        } else if self.target().is_none_or(|old| old.tab != tab) {
            *self = Self::Pending(target, now.checked_add(DELAY).unwrap_or(now));
        } else if let Self::Pending(old, _) = self {
            *old = target;
        }
    }

    pub(crate) const fn dismiss(&mut self) {
        if let Some(target) = self.target() {
            *self = Self::Suppressed(target);
        }
    }

    pub(crate) const fn deadline(self) -> Option<Instant> {
        match self {
            Self::Pending(_, deadline) => Some(deadline),
            Self::Idle | Self::Visible(_) | Self::Suppressed(_) => None,
        }
    }

    pub(crate) fn expire(&mut self, now: Instant) {
        if let Self::Pending(target, deadline) = *self
            && now >= deadline
        {
            *self = Self::Visible(target);
        }
    }

    pub(crate) fn tooltip(self, layout: &LayoutSnapshot, size: &TerminalSize, config: TabBarConfig) -> Option<Tooltip> {
        let target = self.visible_target()?;
        let tab = layout.tabs().iter().find(|tab| *tab.id() == target.tab)?;
        let pane = tab_bar::display_pane(tab, tab_bar::tab_state(layout, tab));
        let lines = details(tab, pane, env::var("HOME").ok().as_deref());

        let dot = pane.and_then(|pane| tab_bar::tracked_process_state_dot_color(config, pane.tracked_process_state));

        Tooltip::new(lines, target.position, size, dot)
    }

    const fn visible_target(self) -> Option<Target> {
        match self {
            Self::Visible(target) => Some(target),
            Self::Idle | Self::Pending(_, _) | Self::Suppressed(_) => None,
        }
    }

    const fn target(self) -> Option<Target> {
        match self {
            Self::Idle => None,
            Self::Pending(target, _) | Self::Visible(target) | Self::Suppressed(target) => Some(target),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
#[cfg_attr(test, derive(Debug))]
pub struct Target {
    tab: TabId,
    position: ClientMousePosition,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tooltip {
    col: u16,
    top: u16,
    bottom: u16,
    width: usize,
    lines: Vec<TooltipLine>,
}

impl Tooltip {
    pub(crate) const fn rows(&self) -> RangeInclusive<u16> {
        self.top..=self.bottom
    }

    pub(crate) fn queue(&self, out: &mut impl Write, config: TabBarConfig) -> rootcause::Result<()> {
        let border = SetForegroundColor(crate::frame_buffer::crossterm_color(config.separator_fg));
        let rule = "─".repeat(self.width.saturating_add(2));

        tab_bar::queue_cmd(out, SavePosition)?;
        tab_bar::queue_cmd(out, SetBackgroundColor(crate::frame_buffer::crossterm_color(config.bg)))?;
        tab_bar::queue_cmd(out, border)?;
        tab_bar::queue_cmd(out, MoveTo(self.col, self.top))?;
        tab_bar::queue_cmd(out, Print(format!("╭{rule}╮")))?;

        for (row, line) in (self.top.saturating_add(1)..self.bottom).zip(&self.lines) {
            tab_bar::queue_cmd(out, MoveTo(self.col, row))?;
            tab_bar::queue_cmd(out, Print("│ "))?;
            line.queue(out, self.width)?;
            tab_bar::queue_cmd(out, border)?;
            tab_bar::queue_cmd(out, Print(" │"))?;
        }

        tab_bar::queue_cmd(out, MoveTo(self.col, self.bottom))?;
        tab_bar::queue_cmd(out, Print(format!("╰{rule}╯")))?;
        tab_bar::queue_cmd(out, SetAttribute(Attribute::Reset))?;

        tab_bar::queue_cmd(out, RestorePosition)
    }

    fn new(
        details: [String; 2],
        position: ClientMousePosition,
        size: &TerminalSize,
        dot: Option<RenderColor>,
    ) -> Option<Self> {
        if size.cols() < 6 || size.rows() < 4 {
            return None;
        }

        let max_width = usize::from(size.cols().saturating_sub(4));
        let lines = wrap(details, dot, max_width, usize::from(size.rows().saturating_sub(2)));
        let width = lines.iter().map(TooltipLine::width).max()?.max(2);

        let cols = u16::try_from(width).ok()?.saturating_add(4);
        let rows = u16::try_from(lines.len()).ok()?.saturating_add(2);
        let col = position.col.saturating_add(1).min(size.cols().saturating_sub(cols));
        let top = position.row.saturating_add(1).min(size.rows().saturating_sub(rows));

        Some(Self {
            col,
            top,
            bottom: top.saturating_add(rows).saturating_sub(1),
            width,
            lines,
        })
    }
}

fn details(tab: &TabSnapshot, pane: Option<&PaneSnapshot>, home: Option<&str>) -> [String; 2] {
    let cwd = pane.map_or("", |pane| pane.cwd.trim());

    let path = if cwd.is_empty() {
        tab.title().to_owned()
    } else {
        let (mut path, rest) = tab_bar::strip_home_or_root(cwd, home);

        if !rest.is_empty() {
            tab_bar::push_path_segment(&mut path, rest);
        }

        path
    };

    let mut command = tab_bar::cmd_label(pane).unwrap_or_default();

    if let Some(title) = pane.map(|pane| pane.title.as_str()).filter(|title| !title.is_empty()) {
        if !command.is_empty() {
            command.push(' ');
        }

        command.push_str(title);
    }

    [path, command]
}

const fn safe_char(c: char) -> char {
    if c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    {
        return ' ';
    }

    c
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TooltipLine {
    dot: Option<RenderColor>,
    text: String,
}

impl TooltipLine {
    fn dot_width(&self) -> usize {
        self.dot
            .map_or(0, |_| tab_bar::terminal_cell_width(ACTIVITY_PREFIX.trim_end()))
    }

    fn width(&self) -> usize {
        self.dot_width()
            .saturating_add(tab_bar::terminal_cell_width(&self.text))
    }

    fn ellipsize(&mut self, width: usize) {
        let available = width.saturating_sub(self.dot_width()).saturating_sub(1);
        self.text = tab_bar::take_terminal_cells(&self.text, available);
        self.text.push('…');
    }

    fn queue(&self, out: &mut impl Write, width: usize) -> rootcause::Result<()> {
        if let Some(color) = self.dot {
            tab_bar::queue_cmd(out, SetAttribute(Attribute::Bold))?;
            tab_bar::queue_cmd(out, SetForegroundColor(crate::frame_buffer::crossterm_color(color)))?;
            tab_bar::queue_cmd(out, Print(ACTIVITY_PREFIX.trim_end()))?;
            tab_bar::queue_cmd(out, SetAttribute(Attribute::NormalIntensity))?;
        }

        let available = width.saturating_sub(self.dot_width());
        tab_bar::queue_cmd(out, SetForegroundColor(crossterm::style::Color::White))?;

        tab_bar::queue_cmd(out, Print(tab_bar::pad(&self.text, available)))
    }
}

fn wrap([path, command]: [String; 2], dot: Option<RenderColor>, width: usize, height: usize) -> Vec<TooltipLine> {
    let mut wrapped = wrap_field(&path, None, width).chain(wrap_field(&command, dot, width));
    let mut lines = wrapped.by_ref().take(height).collect::<Vec<_>>();

    if wrapped.next().is_some()
        && let Some(last) = lines.last_mut()
    {
        last.ellipsize(width);
    }

    lines
}

fn wrap_field(field: &str, mut dot: Option<RenderColor>, width: usize) -> impl Iterator<Item = TooltipLine> {
    let mut chars = field
        .chars()
        .map(safe_char)
        .map(move |c| {
            let cells = c.width().unwrap_or(0);

            if cells > width {
                return (char::REPLACEMENT_CHARACTER, 1);
            }

            (c, cells)
        })
        .peekable();

    iter::from_fn(move || {
        let dot = dot.take();

        // Keep the space in the text so an ellipsis can replace it in a two-cell box.
        let mut line = TooltipLine {
            dot,
            text: dot.map_or_else(String::new, |_| " ".to_owned()),
        };

        let mut used = line.width();

        while let Some(&(c, cells)) = chars.peek() {
            let next = used.saturating_add(cells);

            if next > width {
                break;
            }

            line.text.push(c);
            chars.next();
            used = next;
        }

        (used > 0).then_some(line)
    })
}

#[cfg(test)]
mod tests {
    use muxr_core::ClientMouseEventPhase;
    use muxr_core::PaneId;
    use muxr_core::TrackedProcessState;
    use rootcause::report;
    use test_that::prelude::*;

    use super::*;

    #[rstest::rstest]
    fn test_hover_when_moving_within_tab_keeps_deadline_then_anchor(
        #[values(0, 1, 2)] row: u16,
    ) -> rootcause::Result<()> {
        let start = Instant::now();
        let tab = Some(TabId::new(1)?);
        let mut hover = Hover::Idle;
        let latest = motion(row, 15);

        hover.observe(motion(0, 0), tab, start);
        hover.observe(latest, tab, after(start, 250)?);
        hover.expire(after(start, 299)?);

        assert_that!(hover.deadline(), eq(Some(after(start, 300)?)));

        hover.expire(after(start, 300)?);
        hover.observe(motion(1, 2), tab, after(start, 310)?);
        hover.expire(after(start, 60_000)?);

        assert_that!(
            matches!(hover,Hover::Visible(target) if target.position==latest.position),
            eq(true)
        );
        assert_that!(hover.deadline(), eq(None));

        Ok(())
    }

    #[test]
    fn test_hover_when_pointer_moves_only_redraws_on_visible_change() -> rootcause::Result<()> {
        let now = Instant::now();
        let tab = Some(TabId::new(1)?);
        let mut hover = Hover::Idle;
        hover.observe(motion(0, 1), tab, now);
        let pending = hover;
        hover.expire(after(now, 300)?);
        let visible = hover;

        hover.observe(motion(2, 5), tab, after(now, 350)?);
        let moved = hover;
        hover.observe(motion(2, 25), None, after(now, 400)?);

        assert_that!(pending.has_visible_change_since(Hover::Idle), eq(false));
        assert_that!(visible.has_visible_change_since(pending), eq(true));
        assert_that!(moved.has_visible_change_since(visible), eq(false));
        assert_that!(hover.has_visible_change_since(moved), eq(true));

        Ok(())
    }

    #[test]
    fn test_hover_when_switching_or_leaving_restarts_or_cancels_delay() -> rootcause::Result<()> {
        let start = Instant::now();
        let mut hover = Hover::Idle;

        hover.observe(motion(1, 3), Some(TabId::new(1)?), start);
        hover.observe(motion(3, 3), Some(TabId::new(2)?), after(start, 250)?);
        hover.expire(after(start, 300)?);

        assert_that!(hover.deadline(), eq(Some(after(start, 550)?)));

        hover.observe(motion(3, 22), None, after(start, 400)?);
        hover.expire(after(start, 550)?);

        assert_that!(matches!(hover, Hover::Idle), eq(true));

        Ok(())
    }

    #[test]
    fn test_details_when_home_and_long_title_uses_unabridged_fields() -> rootcause::Result<()> {
        let id = PaneId::new(1)?;

        let pane = PaneSnapshot {
            id,
            cwd: "/home/me/development/worktrees/login".to_owned(),
            cmd_label: Some("cx".to_owned()),
            title: "Fix login flow on mobile devices".to_owned(),
            focus_seq: 1,
            tracked_process_state: TrackedProcessState::Seen,
        };

        let tab = TabSnapshot::new(TabId::new(1)?, "fallback", id, vec![pane.clone()])?;

        let full = details(&tab, Some(&pane), Some("/home/me"));
        let missing = details(&tab, None, None);

        assert_that!(
            full,
            eq([
                "~/development/worktrees/login".to_owned(),
                "cx Fix login flow on mobile devices".to_owned()
            ])
        );
        assert_that!(missing, eq(["fallback".to_owned(), String::new()]));

        Ok(())
    }

    #[test]
    fn test_wrap_when_text_contains_controls_and_bidi_overrides_replaces_them_with_spaces() {
        let fields = ["a\x1b\n\u{202e}b\u{2069}c".to_owned(), String::new()];

        let lines = wrap(fields, None, 12, 2);

        assert_eq!(lines, [plain("a   b c")]);
    }

    #[test]
    fn test_wrap_when_glyph_exceeds_line_width_replaces_it_and_keeps_suffix() {
        let fields = ["\u{17d8}ab".to_owned(), String::new()];

        let lines = wrap(fields, None, 2, 2);

        assert_eq!(lines, [plain("�a"), plain("b")]);
    }

    #[test]
    fn test_wrap_when_wide_text_overflows_ellipsizes_by_cell() {
        let fields = ["ab界cdefg".to_owned(), "more".to_owned()];

        let lines = wrap(fields, None, 3, 2);

        assert_eq!(lines, [plain("ab"), plain("界…")]);
    }

    #[test]
    fn test_wrap_when_only_two_command_cells_fit_preserves_dot_and_ellipsis() {
        let dot = Some(TabBarConfig::default().tracked_process.busy_fg);
        let fields = ["/".to_owned(), "cx".to_owned()];

        let lines = wrap(fields, dot, 2, 2);

        assert_eq!(
            lines,
            [
                plain("/"),
                TooltipLine {
                    dot,
                    text: "…".to_owned()
                }
            ]
        );
    }

    #[rstest::rstest]
    fn test_tooltip_when_near_edges_fits_window(
        #[values(0, 5, 11)] row: u16,
        #[values(0, 8, 19)] col: u16,
    ) -> rootcause::Result<()> {
        let size = TerminalSize::new(20, 12)?;
        let lines = ["path".to_owned(), "cx".to_owned()];

        let tooltip = Tooltip::new(lines, ClientMousePosition { row, col }, &size, None)
            .ok_or_else(|| report!("Expected tooltip"))?;

        assert_that!(tooltip.col, eq(col.saturating_add(1).min(12)));
        assert_that!(tooltip.top, eq(row.saturating_add(1).min(8)));
        assert_that!(tooltip.bottom, eq(tooltip.top.saturating_add(3)));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_path_and_command_wrap_colors_only_the_activity_dot() -> rootcause::Result<()> {
        let config = TabBarConfig::default();
        let fields = ["/long/path".to_owned(), "cx Fix".to_owned()];

        let tooltip = Tooltip::new(
            fields,
            motion(0, 0).position,
            &TerminalSize::new(9, 8)?,
            Some(config.tracked_process.busy_fg),
        )
        .ok_or_else(|| report!("Expected tooltip"))?;

        let mut bytes = Vec::new();

        tooltip.queue(&mut bytes, config)?;
        let output = String::from_utf8(bytes)?;

        assert_that!(
            tooltip.lines,
            eq(vec![
                plain("/long"),
                plain("/path"),
                TooltipLine {
                    dot: Some(config.tracked_process.busy_fg),
                    text: " cx ".to_owned()
                },
                plain("Fix")
            ])
        );
        assert_that!(
            output,
            contains_substring("│ \x1b[1m\x1b[38;2;140;228;121m•\x1b[22m\x1b[38;5;15m cx ")
        );
        assert_that!(output.matches('•').count(), eq(1));

        Ok(())
    }

    #[test]
    fn test_tooltip_when_window_is_tiny_obeys_minimum_size() -> rootcause::Result<()> {
        let lines = ["界a".to_owned(), "cx".to_owned()];
        let position = motion(3, 5).position;

        let narrow = Tooltip::new(lines.clone(), position, &TerminalSize::new(5, 4)?, None);
        let short = Tooltip::new(lines.clone(), position, &TerminalSize::new(6, 3)?, None);
        let minimum = Tooltip::new(lines, position, &TerminalSize::new(6, 4)?, None);

        assert_that!(narrow, eq(None));
        assert_that!(short, eq(None));
        assert_that!(
            minimum,
            eq(Some(Tooltip {
                col: 0,
                top: 0,
                bottom: 3,
                width: 2,
                lines: vec![plain("界"), plain("a…")]
            }))
        );

        Ok(())
    }

    fn plain(text: &str) -> TooltipLine {
        TooltipLine {
            dot: None,
            text: text.to_owned(),
        }
    }

    fn motion(row: u16, col: u16) -> ClientMouseEvent {
        ClientMouseEvent {
            phase: ClientMouseEventPhase::Press,
            button: 35,
            position: ClientMousePosition { row, col },
        }
    }

    fn after(start: Instant, millis: u64) -> rootcause::Result<Instant> {
        start
            .checked_add(Duration::from_millis(millis))
            .ok_or_else(|| report!("Test time overflow"))
    }
}
