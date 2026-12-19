use std::io::Write;
use std::sync::Arc;

use crossterm::Command;
use crossterm::QueueableCommand;
use crossterm::cursor::Hide;
use crossterm::cursor::MoveTo;
use crossterm::cursor::Show;
use crossterm::style::Attribute;
use crossterm::style::Color;
use crossterm::style::Print;
use crossterm::style::ResetColor;
use crossterm::style::SetAttribute;
use crossterm::style::SetBackgroundColor;
use crossterm::style::SetForegroundColor;
use muxr_core::RenderCell;
use muxr_core::RenderCellWidth;
use muxr_core::RenderColor;
use muxr_core::RenderCursor;
use muxr_core::RenderCursorShape;
use muxr_core::RenderDiff;
use muxr_core::RenderRowSpan;
use muxr_core::RenderStyle;
use muxr_core::RenderTextStyle;
use muxr_core::RenderUpdate;
use muxr_core::TerminalSize;
use rootcause::prelude::ResultExt;
use rootcause::report;

use crate::copy_selection::SelectionRange;

const OSC8_CLOSE: &[u8] = b"\x1b]8;;\x1b\\";
const OSC8_OPEN_PREFIX: &[u8] = b"\x1b]8;;";
const OSC8_TERMINATOR: &[u8] = b"\x1b\\";
const MAX_RETAINED_TEXT_RUN_BYTES: usize = 8 * 1_024;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FrameBuffer {
    cursor: Option<RenderCursor>,
    rows: Vec<Arc<[RenderCell]>>,
    seq: Option<u64>,
    size: Option<TerminalSize>,
}

impl FrameBuffer {
    pub fn apply(&mut self, update: RenderUpdate) -> rootcause::Result<ApplyOutcome> {
        match update {
            RenderUpdate::Baseline(baseline) => {
                let (seq, size, cursor, spans) = baseline.into_parts();
                // RenderBaseline construction validates ordered full-width rows; clone them directly instead of
                // allocating a blank frame and overwriting every cell.
                let rows = spans.iter().map(|span| Arc::from(span.cells().to_vec())).collect();

                self.cursor = Some(cursor.clone());
                self.rows = rows;
                self.seq = Some(seq);
                self.size = Some(size);

                Ok(ApplyOutcome::Applied(RenderFrameChanges {
                    cursor,
                    scope: RenderFrameScope::Full,
                    rows: spans,
                }))
            }
            RenderUpdate::Diff(diff) => self.apply_diff(diff),
        }
    }

    pub fn row_redraw_changes(&self, changed_rows: &[u16]) -> rootcause::Result<Option<RenderFrameChanges>> {
        let Some(cursor) = self.cursor.clone() else {
            return Ok(None);
        };

        let Some(size) = &self.size else {
            return Ok(None);
        };

        let mut rows = Vec::new();

        for row in changed_rows {
            if *row >= size.rows() {
                continue;
            }

            let Some(cells) = self.rows.get(usize::from(*row)) else {
                return Err(report!("muxr frame buffer row is missing").attach(format!("row={row}")));
            };

            rows.push(RenderRowSpan::new(*row, 0, cells.as_ref().to_vec())?);
        }

        Ok(Some(RenderFrameChanges {
            cursor,
            scope: RenderFrameScope::Partial,
            rows,
        }))
    }

    #[must_use]
    pub fn changed_rows_since(&self, previous: &Self) -> Option<Vec<u16>> {
        if self.size != previous.size {
            return None;
        }

        let rows = self
            .rows
            .iter()
            .zip(&previous.rows)
            .enumerate()
            .filter_map(|(row, (next, previous))| (!Arc::ptr_eq(next, previous)).then_some(row))
            .map(u16::try_from)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;

        (self.rows.len() == previous.rows.len()).then_some(rows)
    }

    #[must_use]
    pub fn cursor_matches(&self, previous: &Self) -> bool {
        self.cursor == previous.cursor
    }

    pub fn full_redraw_changes(&self) -> Option<RenderFrameChanges> {
        let cursor = self.cursor.clone()?;

        let rows = self
            .rows
            .iter()
            .enumerate()
            .map(|(row, cells)| RenderRowSpan::new(u16::try_from(row).ok()?, 0, cells.as_ref().to_vec()).ok())
            .collect::<Option<Vec<_>>>()?;

        Some(RenderFrameChanges {
            cursor,
            scope: RenderFrameScope::Full,
            rows,
        })
    }

    #[must_use]
    pub fn cell(&self, row: u16, col: u16) -> Option<&RenderCell> {
        self.rows.get(usize::from(row))?.get(usize::from(col))
    }

    #[must_use]
    pub const fn size(&self) -> Option<&TerminalSize> {
        self.size.as_ref()
    }

    fn apply_diff(&mut self, diff: RenderDiff) -> rootcause::Result<ApplyOutcome> {
        let (base_seq, seq, size, cursor, spans) = diff.into_parts();

        if self.seq != Some(base_seq) || self.size.as_ref() != Some(&size) {
            return Ok(ApplyOutcome::NeedsResync);
        }

        // Validate the full diff before mutating so a stale frame cannot leave a partial buffer.
        for row in &spans {
            validate_span_against_rows(&self.rows, row)?;
        }

        for row in &spans {
            apply_span_to_rows(&mut self.rows, row)?;
        }

        self.cursor = Some(cursor.clone());
        self.seq = Some(seq);
        self.size = Some(size);

        Ok(ApplyOutcome::Applied(RenderFrameChanges {
            cursor,
            scope: RenderFrameScope::Partial,
            rows: spans,
        }))
    }
}

#[derive(Debug, Default)]
pub struct TerminalUpdateEncoder {
    active_style: RenderStyle,
    text_run: String,
}

impl TerminalUpdateEncoder {
    pub fn encode(&mut self, output: &mut impl Write, render: TerminalRender<'_>) -> rootcause::Result<()> {
        self.begin_update();
        let encode_result = self.encode_update(output, render);
        self.finish_update();

        encode_result
    }

    fn encode_update(&mut self, output: &mut impl Write, render: TerminalRender<'_>) -> rootcause::Result<()> {
        if render.frame_buffer.cursor.as_ref() != Some(&render.changes.cursor) {
            return Err(report!("muxr render changes do not match current frame buffer cursor"));
        }

        // Diffs still move the real terminal cursor while repainting dirty rows; hide it until the final pane cursor
        // position is restored so intermediate write positions cannot flash across panes.
        queue_cmd(output, Hide)?;
        reset_style(output)?;

        for row in &render.changes.rows {
            self.encode_row(output, row, render.origin, render.selection)?;
        }

        reset_style(output)?;
        render_cursor(output, &render.changes.cursor, render.origin.row, render.origin.col)?;

        Ok(())
    }

    fn encode_row(
        &mut self,
        output: &mut impl Write,
        row: &RenderRowSpan,
        origin: TerminalOrigin,
        selection: Option<SelectionHighlight<'_>>,
    ) -> rootcause::Result<()> {
        let rendered_row = row
            .row()
            .checked_add(origin.row)
            .ok_or_else(|| report!("muxr render row offset overflowed"))?;

        let rendered_col = row
            .col()
            .checked_add(origin.col)
            .ok_or_else(|| report!("muxr render column offset overflowed"))?;

        queue_cmd(output, MoveTo(rendered_col, rendered_row))?;
        let mut run_style = None;
        self.text_run.clear();

        for (index, cell) in row.cells().iter().enumerate() {
            if matches!(cell.width(), RenderCellWidth::WideContinuation) {
                continue;
            }

            let cell_col = row
                .col()
                .checked_add(u16::try_from(index).context("muxr render cell index overflowed")?)
                .ok_or_else(|| report!("muxr render cell column overflowed"))?;

            let cell_style = Self::selected_style(cell.style(), selection, row.row(), cell_col);

            let cell_run_style = RenderRunStyle {
                hyperlink_uri: cell.hyperlink().map(muxr_core::RenderHyperlink::uri),
                style: cell_style,
            };

            if run_style != Some(cell_run_style) {
                self.flush_text_run(output, run_style)?;
                run_style = Some(cell_run_style);
            }

            if cell.text().is_empty() {
                self.text_run.push(' ');
            } else {
                self.text_run.push_str(cell.text());
            }
        }

        self.flush_text_run(output, run_style)
    }

    fn flush_text_run(
        &mut self,
        output: &mut impl Write,
        run_style: Option<RenderRunStyle<'_>>,
    ) -> rootcause::Result<()> {
        if self.text_run.is_empty() {
            return Ok(());
        }

        let Some(style) = run_style else {
            return Err(report!("muxr render text run is missing style"));
        };

        apply_style_transition(output, &mut self.active_style, style.style)?;

        if let Some(uri) = style.hyperlink_uri {
            queue_hyperlink_start(output, uri)?;
        }

        queue_cmd(output, Print(self.text_run.as_str()))?;

        if style.hyperlink_uri.is_some() {
            queue_hyperlink_end(output)?;
        }

        self.text_run.clear();

        Ok(())
    }

    fn begin_update(&mut self) {
        self.active_style = RenderStyle::default();
        self.text_run.clear();
    }

    fn finish_update(&mut self) {
        self.active_style = RenderStyle::default();
        self.text_run.clear();

        // Reuse normal text runs without retaining a one-off oversized row for the rest of the client session.
        if self.text_run.capacity() > MAX_RETAINED_TEXT_RUN_BYTES {
            self.text_run = String::new();
        }
    }

    fn selected_style(
        style: RenderStyle,
        selection: Option<SelectionHighlight<'_>>,
        row: u16,
        col: u16,
    ) -> RenderStyle {
        let Some(selection) = selection else {
            return style;
        };

        SelectionVisual::for_cell(Some(selection.range), row, col).apply(style, selection.background)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalOrigin {
    pub col: u16,
    pub row: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct SelectionHighlight<'a> {
    pub background: RenderColor,
    pub range: &'a SelectionRange,
}

#[derive(Clone, Copy, Debug)]
pub struct TerminalRender<'a> {
    pub changes: &'a RenderFrameChanges,
    pub frame_buffer: &'a FrameBuffer,
    pub origin: TerminalOrigin,
    pub selection: Option<SelectionHighlight<'a>>,
}

pub fn queue_full_redraw_start(stdout: &mut impl Write) -> rootcause::Result<()> {
    // A complete redraw writes every cell, including trailing spaces. Clearing first creates a visible blank frame
    // whenever an encoded render is superseded, even inside terminals that do not honor synchronized output.
    queue_cmd(stdout, Hide)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyOutcome {
    Applied(RenderFrameChanges),
    NeedsResync,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderFrameChanges {
    cursor: RenderCursor,
    scope: RenderFrameScope,
    rows: Vec<RenderRowSpan>,
}

impl RenderFrameChanges {
    #[must_use]
    pub const fn scope(&self) -> RenderFrameScope {
        self.scope
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenderFrameScope {
    Full,
    Partial,
}

pub const fn crossterm_color(color: RenderColor) -> Color {
    match color {
        RenderColor::Default => Color::Reset,
        RenderColor::Indexed(index) => Color::AnsiValue(index),
        RenderColor::Rgb { r, g, b } => Color::Rgb { r, g, b },
    }
}

fn apply_span_to_rows(rows: &mut [Arc<[RenderCell]>], span: &RenderRowSpan) -> rootcause::Result<()> {
    validate_span_against_rows(rows, span)?;

    let Some(row) = rows.get_mut(usize::from(span.row())) else {
        return Err(report!("muxr render row outside frame").attach(format!("row={}", span.row())));
    };

    let row = Arc::make_mut(row);
    let col = usize::from(span.col());

    for (target, cell) in row.iter_mut().skip(col).zip(span.cells().iter()) {
        *target = cell.clone();
    }

    Ok(())
}

fn validate_span_against_rows(rows: &[Arc<[RenderCell]>], span: &RenderRowSpan) -> rootcause::Result<()> {
    let Some(row) = rows.get(usize::from(span.row())) else {
        return Err(report!("muxr render row outside frame").attach(format!("row={}", span.row())));
    };

    let col = usize::from(span.col());

    let end = col
        .checked_add(span.cells().len())
        .ok_or_else(|| report!("muxr render span column overflowed"))?;

    if end > row.len() {
        return Err(report!("muxr render span outside frame")
            .attach(format!("row={}", span.row()))
            .attach(format!("col={}", span.col()))
            .attach(format!("cells={}", span.cells().len()))
            .attach(format!("cols={}", row.len())));
    }

    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SelectionVisual {
    Selected,
    Unselected,
}

impl SelectionVisual {
    fn for_cell(selection: Option<&SelectionRange>, row: u16, col: u16) -> Self {
        if selection.is_some_and(|selection| selection.contains(row, col)) {
            Self::Selected
        } else {
            Self::Unselected
        }
    }

    const fn apply(self, mut style: RenderStyle, selection_bg: RenderColor) -> RenderStyle {
        match self {
            Self::Selected => {
                style.attrs = style.attrs.set_inverse(false);
                style.bg = selection_bg;

                style
            }
            Self::Unselected => style,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RenderRunStyle<'a> {
    hyperlink_uri: Option<&'a str>,
    style: RenderStyle,
}

fn queue_hyperlink_start(stdout: &mut impl Write, uri: &str) -> rootcause::Result<()> {
    queue_bytes(stdout, OSC8_OPEN_PREFIX)?;
    queue_bytes(stdout, uri.as_bytes())?;

    queue_bytes(stdout, OSC8_TERMINATOR)
}

fn queue_hyperlink_end(stdout: &mut impl Write) -> rootcause::Result<()> {
    queue_bytes(stdout, OSC8_CLOSE)
}

fn apply_style_transition(
    stdout: &mut impl Write,
    active_style: &mut RenderStyle,
    next_style: RenderStyle,
) -> rootcause::Result<()> {
    if *active_style == next_style {
        return Ok(());
    }

    let attrs_changed = active_style.attrs != next_style.attrs;

    if attrs_changed {
        reset_style(stdout)?;
        *active_style = RenderStyle::default();
    }

    if active_style.fg != next_style.fg {
        queue_cmd(stdout, SetForegroundColor(crossterm_color(next_style.fg)))?;
    }

    if active_style.bg != next_style.bg {
        queue_cmd(stdout, SetBackgroundColor(crossterm_color(next_style.bg)))?;
    }

    if attrs_changed {
        apply_enabled_attrs(stdout, next_style.attrs)?;
    }

    *active_style = next_style;

    Ok(())
}

fn reset_style(stdout: &mut impl Write) -> rootcause::Result<()> {
    queue_cmd(stdout, ResetColor)?;

    queue_cmd(stdout, SetAttribute(Attribute::Reset))
}

fn apply_enabled_attrs(stdout: &mut impl Write, attrs: RenderTextStyle) -> rootcause::Result<()> {
    if attrs.bold() {
        queue_cmd(stdout, SetAttribute(Attribute::Bold))?;
    }

    if attrs.dim() {
        queue_cmd(stdout, SetAttribute(Attribute::Dim))?;
    }

    if attrs.italic() {
        queue_cmd(stdout, SetAttribute(Attribute::Italic))?;
    }

    if attrs.underline() {
        queue_cmd(stdout, SetAttribute(Attribute::Underlined))?;
    }

    if attrs.inverse() {
        queue_cmd(stdout, SetAttribute(Attribute::Reverse))?;
    }

    Ok(())
}

fn render_cursor(
    stdout: &mut impl Write,
    cursor: &RenderCursor,
    row_offset: u16,
    col_offset: u16,
) -> rootcause::Result<()> {
    if cursor.visibility == muxr_core::RenderCursorVisibility::Visible {
        queue_cursor_shape(stdout, cursor.shape)?;

        let row = cursor
            .row
            .checked_add(row_offset)
            .ok_or_else(|| report!("muxr render cursor row offset overflowed"))?;

        let col = cursor
            .col
            .checked_add(col_offset)
            .ok_or_else(|| report!("muxr render cursor column offset overflowed"))?;

        queue_cmd(stdout, MoveTo(col, row))?;

        queue_cmd(stdout, Show)
    } else {
        queue_cmd(stdout, Hide)
    }
}

fn queue_cursor_shape(stdout: &mut impl Write, shape: RenderCursorShape) -> rootcause::Result<()> {
    queue_bytes(stdout, cursor_shape_sequence(shape))
}

const fn cursor_shape_sequence(shape: RenderCursorShape) -> &'static [u8] {
    match shape {
        RenderCursorShape::Default => b"\x1b[0 q",
        RenderCursorShape::BlinkingBlock => b"\x1b[1 q",
        RenderCursorShape::SteadyBlock => b"\x1b[2 q",
        RenderCursorShape::BlinkingUnderline => b"\x1b[3 q",
        RenderCursorShape::SteadyUnderline => b"\x1b[4 q",
        RenderCursorShape::BlinkingBar => b"\x1b[5 q",
        RenderCursorShape::SteadyBar => b"\x1b[6 q",
    }
}

fn queue_cmd<W, C>(stdout: &mut W, cmd: C) -> rootcause::Result<()>
where
    W: Write,
    C: Command,
{
    Ok(stdout
        .queue(cmd)
        .map(|_| ())
        .context("failed to write muxr render frame")?)
}

fn queue_bytes(stdout: &mut impl Write, bytes: &[u8]) -> rootcause::Result<()> {
    stdout
        .write_all(bytes)
        .context("failed to write muxr render escape sequence")?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use muxr_config::MuxrConfig;
    use muxr_core::ClientMousePosition;
    use muxr_core::PaneId;
    use muxr_core::PaneMouseMode;
    use muxr_core::PaneRegionSnapshot;
    use muxr_core::PaneRegionsSnapshot;
    use muxr_core::RenderTextStyle;
    use rstest::rstest;
    use test_that::prelude::*;

    use super::*;
    use crate::copy_selection::SelectionInput;
    use crate::copy_selection::SelectionState;

    #[test]
    fn test_frame_buffer_apply_when_baseline_arrives_stores_frame() -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(report!("expected applied baseline"));
        };

        assert_that!(changes.scope, eq(RenderFrameScope::Full));
        assert_that!(changes.rows.len(), eq(2));
        assert_that!(frame_buffer.seq, eq(Some(1)));

        Ok(())
    }

    #[rstest]
    #[case::missing_baseline(FrameBuffer::default())]
    #[case::wrong_base(applied_frame_buffer()?)]
    fn test_frame_buffer_apply_when_diff_base_is_missing_requests_resync(
        #[case] mut frame_buffer: FrameBuffer,
    ) -> rootcause::Result<()> {
        let outcome = frame_buffer.apply(RenderUpdate::Diff(RenderDiff::new(
            9,
            10,
            terminal_size()?,
            RenderCursor {
                row: 0,
                col: 0,
                shape: RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![RenderRowSpan::new(0, 0, vec![render_cell("x")])?],
        )?))?;

        assert_that!(outcome, eq(ApplyOutcome::NeedsResync));

        Ok(())
    }

    #[test]
    fn test_frame_buffer_apply_when_diff_arrives_updates_dirty_cells() -> rootcause::Result<()> {
        let mut frame_buffer = applied_frame_buffer()?;

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Diff(render_diff()?))? else {
            return Err(report!("expected applied diff"));
        };

        assert_that!(changes.scope, eq(RenderFrameScope::Partial));
        assert_that!(changes.rows.len(), eq(1));
        assert_that!(frame_buffer.seq, eq(Some(2)));

        Ok(())
    }

    #[test]
    fn test_frame_buffer_clone_when_diff_changes_one_row_shares_unchanged_rows() -> rootcause::Result<()> {
        let frame_buffer = applied_frame_buffer()?;
        let mut successor = frame_buffer.clone();

        let ApplyOutcome::Applied(_) = successor.apply(RenderUpdate::Diff(render_diff()?))? else {
            return Err(report!("expected applied diff"));
        };

        assert_that!(Arc::ptr_eq(&frame_buffer.rows[0], &successor.rows[0]), eq(true));
        assert_that!(Arc::ptr_eq(&frame_buffer.rows[1], &successor.rows[1]), eq(false));

        Ok(())
    }

    #[test]
    fn test_frame_buffer_full_redraw_after_diff_contains_complete_successor_frame() -> rootcause::Result<()> {
        let mut frame_buffer = applied_frame_buffer()?;

        let ApplyOutcome::Applied(_) = frame_buffer.apply(RenderUpdate::Diff(render_diff()?))? else {
            return Err(report!("expected applied diff"));
        };

        let changes = frame_buffer
            .full_redraw_changes()
            .ok_or_else(|| report!("expected full redraw changes"))?;

        assert_that!(changes.scope, eq(RenderFrameScope::Full));
        assert_that!(changes.rows.len(), eq(2));
        assert_that!(changes.rows[1].cells()[1].text(), eq("x"));

        Ok(())
    }

    #[test]
    fn test_frame_buffer_row_redraw_changes_when_rows_are_supplied_returns_only_requested_rows() -> rootcause::Result<()>
    {
        let frame_buffer = applied_frame_buffer()?;

        let changes = frame_buffer
            .row_redraw_changes(&[1])?
            .ok_or_else(|| report!("expected row redraw changes"))?;

        assert_that!(changes.scope, eq(RenderFrameScope::Partial));
        assert_that!(changes.rows.len(), eq(1));
        assert_that!(changes.rows[0].row(), eq(1));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_changes_arrive_writes_commands_without_flushing() -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = CountingWriter::default();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = output.rendered_string()?;
        assert_that!(rendered, contains_substring("a"));
        assert_that!(rendered, contains_substring("d"));
        assert_that!(output.flushes, eq(0));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_text_run_capacity_is_outlier_discards_it() -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(report!("expected applied baseline"));
        };

        let mut encoder = TerminalUpdateEncoder::default();
        encoder.text_run.reserve(MAX_RETAINED_TEXT_RUN_BYTES + 1);
        let mut output = Vec::new();

        encoder.encode(&mut output, terminal_render(&frame_buffer, &changes))?;

        assert_that!(encoder.text_run.capacity(), le(MAX_RETAINED_TEXT_RUN_BYTES));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_previous_attempt_failed_does_not_reuse_stale_text() -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(report!("expected applied baseline"));
        };

        let mut encoder = TerminalUpdateEncoder::default();
        let mut failed_output = FailOnTextWriter::default();

        assert_that!(
            encoder
                .encode(&mut failed_output, terminal_render(&frame_buffer, &changes))
                .is_err(),
            eq(true)
        );
        assert_that!(failed_output.failed_on_text, eq(true));
        assert_that!(encoder.text_run, eq(String::new()));
        assert_that!(encoder.text_run.capacity(), le(MAX_RETAINED_TEXT_RUN_BYTES));

        let mut retry_output = Vec::new();
        encoder.encode(&mut retry_output, terminal_render(&frame_buffer, &changes))?;
        let mut fresh_output = Vec::new();
        TerminalUpdateEncoder::default().encode(&mut fresh_output, terminal_render(&frame_buffer, &changes))?;

        assert_that!(retry_output, eq(fresh_output));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_diff_arrives_hides_cursor_before_dirty_row_moves() -> rootcause::Result<()> {
        let mut frame_buffer = applied_frame_buffer()?;

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Diff(render_diff()?))? else {
            return Err(report!("expected applied diff"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;

        let hide_index = rendered
            .find("\x1b[?25l")
            .ok_or_else(|| report!("expected cursor hide"))?;

        let dirty_row_move_index = rendered
            .find("\x1b[2;2H")
            .ok_or_else(|| report!("expected dirty row cursor move"))?;

        let final_cursor_move_index = rendered
            .rfind("\x1b[2;2H")
            .ok_or_else(|| report!("expected final cursor move"))?;

        assert_that!(hide_index, lt(dirty_row_move_index));
        assert_that!(dirty_row_move_index, lt(final_cursor_move_index));
        assert_that!(rendered, ends_with("\x1b[?25h"));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_origin_is_offset_moves_rows_columns_and_cursor() -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        encode_terminal_render(
            &mut output,
            TerminalRender {
                changes: &changes,
                frame_buffer: &frame_buffer,
                origin: TerminalOrigin { col: 2, row: 1 },
                selection: None,
            },
        )?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        assert_that!(rendered, contains_substring("\x1b[2;3H"));
        assert_that!(rendered, contains_substring("\x1b[3;3H"));
        assert_that!(occurrence_count(&rendered, "\x1b[2;3H"), eq(2));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_legacy_wide_cells_are_followed_by_text_preserves_logical_order()
    -> rootcause::Result<()> {
        let baseline = muxr_core::RenderBaseline::new(
            1,
            TerminalSize::new(6, 1)?,
            RenderCursor {
                row: 0,
                col: 0,
                shape: RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Hidden,
            },
            vec![RenderRowSpan::new(
                0,
                0,
                vec![
                    RenderCell::wide("👩‍", RenderStyle::default()),
                    RenderCell::wide_continuation(RenderStyle::default()),
                    RenderCell::wide("🌾", RenderStyle::default()),
                    RenderCell::wide_continuation(RenderStyle::default()),
                    render_cell("X"),
                    render_cell("|"),
                ],
            )?],
        )?;

        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(baseline))? else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        assert_that!(rendered, contains_substring("👩‍🌾"));
        assert_that!(rendered, contains_substring("X|"));
        assert_that!(rendered, not(contains_substring("\x1b[1;3H")));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_cursor_shape_is_bar_emits_shape() -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Baseline(
            render_baseline_with_cursor_shape(RenderCursorShape::SteadyBar)?,
        ))?
        else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        assert_that!(rendered, contains_substring("\x1b[6 q"));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_adjacent_cells_share_style_emits_one_color_transition() -> rootcause::Result<()>
    {
        let style = render_style(RenderColor::Indexed(1), RenderColor::Default, RenderTextStyle::empty());
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) =
            frame_buffer.apply(RenderUpdate::Baseline(styled_render_baseline(style)?))?
        else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        let foreground_escape = expected_escape(ExpectedEscape::Foreground(RenderColor::Indexed(1)))?;
        assert_that!(occurrence_count(&rendered, &foreground_escape), eq(1));
        assert_that!(rendered, contains_substring("abc"));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_linked_cells_arrive_emits_osc8_around_run() -> rootcause::Result<()> {
        let uri = "https://example.com";
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) =
            frame_buffer.apply(RenderUpdate::Baseline(linked_render_baseline(uri)?))?
        else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        let open = osc8_open(uri);
        let close = osc8_close()?;
        assert_that!(rendered, contains_substring(format!("{open}ab{close}c")));
        assert_that!(occurrence_count(&rendered, &open), eq(1));
        assert_that!(occurrence_count(&rendered, &close), eq(1));
        let close_index = rendered.find(&close).ok_or_else(|| report!("expected OSC 8 close"))?;

        let reset_index = rendered
            .rfind("\x1b[0m")
            .ok_or_else(|| report!("expected terminal style reset"))?;

        assert_that!(close_index, lt(reset_index));

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_linked_diff_starts_mid_row_emits_osc8_start() -> rootcause::Result<()> {
        let uri = "https://example.com/diff";
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(_) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(report!("expected applied baseline"));
        };

        let diff = RenderDiff::new(
            1,
            2,
            terminal_size()?,
            RenderCursor {
                row: 1,
                col: 1,
                shape: RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![RenderRowSpan::new(1, 1, vec![linked_render_cell("x", uri)?])?],
        )?;

        let ApplyOutcome::Applied(changes) = frame_buffer.apply(RenderUpdate::Diff(diff))? else {
            return Err(report!("expected applied diff"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;

        assert_that!(
            rendered,
            contains_substring(format!("{}x{}", osc8_open(uri), osc8_close()?))
        );

        Ok(())
    }

    #[test]
    fn test_terminal_update_encoder_when_linked_cell_is_selected_preserves_osc8() -> rootcause::Result<()> {
        let uri = "https://example.com/selected";
        let (selection, _) = selection_range_and_style()?;
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) =
            frame_buffer.apply(RenderUpdate::Baseline(linked_render_baseline(uri)?))?
        else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        let highlight = SelectionHighlight {
            background: MuxrConfig::new()?.selection.bg,
            range: &selection,
        };

        encode_terminal_render(
            &mut output,
            TerminalRender {
                changes: &changes,
                frame_buffer: &frame_buffer,
                origin: TerminalOrigin { col: 0, row: 0 },
                selection: Some(highlight),
            },
        )?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        assert_that!(rendered, contains_substring(osc8_open(uri)));

        Ok(())
    }

    #[test]
    fn test_selection_visual_when_cell_is_selected_marks_only_selected_cells() -> rootcause::Result<()> {
        let (selection, unselected_style) = selection_range_and_style()?;
        let selection_bg = MuxrConfig::new()?.selection.bg;

        assert_that!(
            SelectionVisual::for_cell(Some(&selection), 0, 0),
            eq(SelectionVisual::Selected)
        );
        assert_that!(
            SelectionVisual::for_cell(Some(&selection), 0, 2),
            eq(SelectionVisual::Unselected)
        );
        assert_that!(SelectionVisual::for_cell(None, 0, 0), eq(SelectionVisual::Unselected));

        let highlight = SelectionHighlight {
            background: selection_bg,
            range: &selection,
        };

        let selected_style = TerminalUpdateEncoder::selected_style(unselected_style, Some(highlight), 0, 0);

        // Selection colors are tunable; this only gates the invariant that selected cells stay visibly distinct.
        assert_that!(selected_style.bg, not(eq(unselected_style.bg)));
        assert_that!(selected_style.attrs.inverse(), eq(false));
        assert_that!(
            TerminalUpdateEncoder::selected_style(unselected_style, Some(highlight), 0, 2),
            eq(unselected_style)
        );

        Ok(())
    }

    #[rstest]
    #[case::foreground(
        render_style(RenderColor::Indexed(1), RenderColor::Default, RenderTextStyle::empty()),
        ExpectedEscape::Foreground(RenderColor::Indexed(1))
    )]
    #[case::background(
        render_style(RenderColor::Default, RenderColor::Indexed(2), RenderTextStyle::empty()),
        ExpectedEscape::Background(RenderColor::Indexed(2))
    )]
    #[case::bold(
        render_style(
            RenderColor::Default,
            RenderColor::Default,
            RenderTextStyle::empty().set_bold(true),
        ),
        ExpectedEscape::Attribute(Attribute::Bold)
    )]
    fn test_terminal_update_encoder_when_style_changes_emits_expected_transition(
        #[case] style: RenderStyle,
        #[case] expected: ExpectedEscape,
    ) -> rootcause::Result<()> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(changes) =
            frame_buffer.apply(RenderUpdate::Baseline(styled_render_baseline(style)?))?
        else {
            return Err(report!("expected applied baseline"));
        };

        let mut output = Vec::new();

        encode_terminal_render(&mut output, terminal_render(&frame_buffer, &changes))?;

        let rendered = String::from_utf8(output).context("muxr render test output was not utf8")?;
        let expected_escape = expected_escape(expected)?;
        assert_that!(rendered, contains_substring(expected_escape));

        Ok(())
    }

    #[test]
    fn test_queue_full_redraw_start_hides_cursor_without_clearing_or_flushing() -> rootcause::Result<()> {
        let mut output = CountingWriter::default();

        queue_full_redraw_start(&mut output)?;

        let rendered = output.rendered_string()?;
        assert_that!(rendered, contains_substring("\x1b[?25l"));
        assert_that!(rendered.contains("\x1b[2J"), eq(false));
        assert_that!(output.flushes, eq(0));

        Ok(())
    }

    #[derive(Default)]
    struct CountingWriter {
        bytes: Vec<u8>,
        flushes: usize,
    }

    impl CountingWriter {
        fn rendered_string(&self) -> rootcause::Result<String> {
            Ok(String::from_utf8(self.bytes.clone()).context("muxr render test output was not utf8")?)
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

    #[derive(Default)]
    struct FailOnTextWriter {
        failed_on_text: bool,
    }

    impl Write for FailOnTextWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if buf.contains(&b'a') {
                self.failed_on_text = true;

                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "injected muxr text-run write failure",
                ));
            }

            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Copy)]
    enum ExpectedEscape {
        Attribute(Attribute),
        Background(RenderColor),
        Foreground(RenderColor),
    }

    fn encode_terminal_render(output: &mut impl Write, render: TerminalRender<'_>) -> rootcause::Result<()> {
        TerminalUpdateEncoder::default().encode(output, render)
    }

    const fn terminal_render<'a>(frame_buffer: &'a FrameBuffer, changes: &'a RenderFrameChanges) -> TerminalRender<'a> {
        TerminalRender {
            changes,
            frame_buffer,
            origin: TerminalOrigin { col: 0, row: 0 },
            selection: None,
        }
    }

    fn applied_frame_buffer() -> rootcause::Result<FrameBuffer> {
        let mut frame_buffer = FrameBuffer::default();

        let ApplyOutcome::Applied(_) = frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))? else {
            return Err(rootcause::report!("expected applied muxr render baseline"));
        };

        Ok(frame_buffer)
    }

    fn render_baseline() -> rootcause::Result<muxr_core::RenderBaseline> {
        render_baseline_with_cursor_shape(RenderCursorShape::Default)
    }

    fn render_baseline_with_cursor_shape(shape: RenderCursorShape) -> rootcause::Result<muxr_core::RenderBaseline> {
        muxr_core::RenderBaseline::new(
            1,
            terminal_size()?,
            RenderCursor {
                row: 0,
                col: 0,
                shape,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![
                RenderRowSpan::new(0, 0, vec![render_cell("a"), render_cell("b")])?,
                RenderRowSpan::new(1, 0, vec![render_cell("c"), render_cell("d")])?,
            ],
        )
    }

    fn render_diff() -> rootcause::Result<RenderDiff> {
        RenderDiff::new(
            1,
            2,
            terminal_size()?,
            RenderCursor {
                row: 1,
                col: 1,
                shape: RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![RenderRowSpan::new(1, 1, vec![render_cell("x")])?],
        )
    }

    fn styled_render_baseline(style: RenderStyle) -> rootcause::Result<muxr_core::RenderBaseline> {
        muxr_core::RenderBaseline::new(
            1,
            TerminalSize::new(3, 1)?,
            RenderCursor {
                row: 0,
                col: 0,
                shape: RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![RenderRowSpan::new(
                0,
                0,
                vec![
                    RenderCell::narrow("a", style),
                    RenderCell::narrow("b", style),
                    RenderCell::narrow("c", style),
                ],
            )?],
        )
    }

    fn linked_render_baseline(uri: &str) -> rootcause::Result<muxr_core::RenderBaseline> {
        muxr_core::RenderBaseline::new(
            1,
            TerminalSize::new(3, 1)?,
            RenderCursor {
                row: 0,
                col: 0,
                shape: RenderCursorShape::Default,
                visibility: muxr_core::RenderCursorVisibility::Visible,
            },
            vec![RenderRowSpan::new(
                0,
                0,
                vec![
                    linked_render_cell("a", uri)?,
                    linked_render_cell("b", uri)?,
                    render_cell("c"),
                ],
            )?],
        )
    }

    fn render_style(fg: RenderColor, bg: RenderColor, attrs: RenderTextStyle) -> RenderStyle {
        RenderStyle { attrs, bg, fg }
    }

    fn linked_render_cell(text: &str, uri: &str) -> rootcause::Result<RenderCell> {
        render_cell(text).with_hyperlink_uri(uri)
    }

    fn render_cell(text: &str) -> RenderCell {
        RenderCell::narrow(text, RenderStyle::default())
    }

    fn osc8_open(uri: &str) -> String {
        format!("\x1b]8;;{uri}\x1b\\")
    }

    fn osc8_close() -> rootcause::Result<String> {
        Ok(String::from_utf8(OSC8_CLOSE.to_vec()).context("muxr OSC 8 close was not utf8")?)
    }

    fn terminal_size() -> rootcause::Result<TerminalSize> {
        TerminalSize::new(2, 2)
    }

    fn selection_range_and_style() -> rootcause::Result<(SelectionRange, RenderStyle)> {
        let mut frame_buffer = FrameBuffer::default();
        frame_buffer.apply(RenderUpdate::Baseline(render_baseline()?))?;

        let regions = PaneRegionsSnapshot::new(vec![PaneRegionSnapshot::new(
            PaneId::new(1)?,
            0,
            0,
            2,
            1,
            PaneMouseMode::None,
            0,
        )?])?;

        let mut selection = SelectionState::default();

        selection.apply(
            SelectionInput::Start(ClientMousePosition { row: 0, col: 0 }),
            &regions,
            &frame_buffer,
        )?;

        selection.apply(
            SelectionInput::Update(ClientMousePosition { row: 0, col: 1 }),
            &regions,
            &frame_buffer,
        )?;

        let range = selection
            .range()
            .cloned()
            .ok_or_else(|| report!("expected muxr selection range"))?;

        Ok((range, RenderStyle::default()))
    }

    fn occurrence_count(haystack: &str, needle: &str) -> usize {
        haystack.matches(needle).count()
    }

    fn expected_escape(expected: ExpectedEscape) -> rootcause::Result<String> {
        let mut output = Vec::new();

        match expected {
            ExpectedEscape::Attribute(attribute) => queue_cmd(&mut output, SetAttribute(attribute))?,
            ExpectedEscape::Background(color) => {
                queue_cmd(&mut output, SetBackgroundColor(crossterm_color(color)))?;
            }
            ExpectedEscape::Foreground(color) => {
                queue_cmd(&mut output, SetForegroundColor(crossterm_color(color)))?;
            }
        }

        Ok(String::from_utf8(output).context("muxr render test output was not utf8")?)
    }
}
