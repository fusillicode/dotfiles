use std::collections::HashMap;
use std::iter;
use std::ops::Range;
use std::str;

use muxr_config::ScrollbackDumpStyle;
use muxr_core::RenderCell;
use muxr_core::RenderCellWidth;
use muxr_core::RenderColor;
use muxr_core::RenderCursor;
use muxr_core::RenderCursorShape;
use muxr_core::RenderHyperlink;
use muxr_core::RenderRowSpan;
use muxr_core::RenderStyle;
use muxr_core::RenderTextStyle;
use muxr_core::RowWrap;
use muxr_core::TerminalSize;
use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::AnsiColor;
use rio_vt::config::colors::NamedColor;
use rio_vt::crosswords::Crosswords;
use rio_vt::crosswords::grid::Dimensions;
use rio_vt::crosswords::grid::Grid;
use rio_vt::crosswords::grid::row::Row;
use rio_vt::crosswords::grid::view::RowRef;
use rio_vt::crosswords::pos::Line;
use rio_vt::crosswords::square::CellFlags;
use rio_vt::crosswords::square::ExtrasId;
use rio_vt::crosswords::square::Square;
use rio_vt::crosswords::square::Wide;
use rio_vt::crosswords::style::Style;
use rio_vt::crosswords::style::StyleFlags;
use rio_vt::event::EventListener;
use rio_vt::event::TerminalDamage;
use rootcause::prelude::ResultExt;
use smallvec::SmallVec;

use crate::terminal::CursorShapeSource;
use crate::terminal::TerminalSnapshot;
use crate::terminal::TerminalSnapshotScope;

const RENDER_CELL_TEXT_INLINE_BYTES: usize = 24;

#[derive(Default)]
pub(super) struct VisibleRows {
    rows: Vec<Row<Square>>,
    styles: Vec<Vec<Style>>,
}

impl VisibleRows {
    pub(super) fn snapshot<U: EventListener>(
        &mut self,
        terminal: &mut Crosswords<U>,
        scope: TerminalSnapshotScope,
        cursor_shape_source: CursorShapeSource,
    ) -> rootcause::Result<TerminalSnapshot> {
        let screen_rows = u16::try_from(terminal.screen_lines()).context("Terminal row count overflowed")?;
        let screen_cols = u16::try_from(terminal.columns()).context("Terminal column count overflowed")?;
        let size = TerminalSize::new(screen_cols, screen_rows)?;
        let cursor = render_cursor(terminal, &size, cursor_shape_source)?;

        let damage = match scope {
            TerminalSnapshotScope::Full => TerminalDamage::Full,
            // Rio 0.6 reads pending scrolls and dirty rows internally, so no second damage scan is needed.
            TerminalSnapshotScope::ChangedRows => TerminalDamage::Partial,
        };

        terminal.reset_damage();

        // Let Rio track scrolls across writes, even when it needs a full snapshot to reconcile them.
        // Discard Rio's temporary extras map to avoid maintaining a second hyperlink cache.
        // The live grid resolves links even for rows Rio rotates without copying.
        let scroll = terminal.snapshot_visible(&damage, &mut self.rows, &mut self.styles, &mut HashMap::default());

        // Muxr sends absolute row positions, so moved rows must be sent even when their cells are clean.
        let moved = scroll
            .filter(|scroll| scroll.delta != 0)
            .map_or(0..0, |scroll| scroll.start..scroll.end);

        let row_wraps = self.rows.iter().map(|row| row_wrap(&row.inner)).collect();
        let mut hyperlink_cache = HashMap::new();
        let mut rows = Vec::new();

        for (index, (row, styles)) in self.rows.iter_mut().zip(&self.styles).enumerate() {
            if !row.dirty() && !moved.contains(&index) {
                continue;
            }

            let cells = render_row(&terminal.grid, row.as_ref(), styles, &mut hyperlink_cache);

            rows.push(RenderRowSpan::new(
                u16::try_from(index).context("Terminal snapshot row index overflowed")?,
                0,
                cells,
            )?);

            row.set_dirty(false);
        }

        Ok(TerminalSnapshot {
            cursor,
            row_wraps,
            rows,
            scope,
            size,
        })
    }
}

pub(super) fn visible_line<U: EventListener>(terminal: &Crosswords<U>, row: usize) -> Line {
    let row = i32::try_from(row).unwrap_or(i32::MAX);
    let offset = i32::try_from(terminal.display_offset()).unwrap_or(i32::MAX);

    Line(row.saturating_sub(offset))
}

pub(super) fn scrollback_grid_dump<U: EventListener>(
    terminal: &Crosswords<U>,
    lines: Range<i32>,
    style: ScrollbackDumpStyle,
) -> Vec<u8> {
    let mut dump = Vec::new();
    let mut hyperlink_cache = HashMap::new();
    let mut styles = Vec::new();

    for line in lines {
        let source = terminal.grid.row(Line(line));
        terminal.grid.resolve_row_styles(source, &mut styles);

        let row = render_row(&terminal.grid, source, &styles, &mut hyperlink_cache);

        append_scrollback_dump_row(&row, style, &mut dump);
    }

    dump
}

pub(super) fn row_wrap(row: &[Square]) -> RowWrap {
    if row
        .last()
        .is_some_and(|square| square.contains_cell_flag(CellFlags::WRAPLINE))
    {
        RowWrap::EndsWithSoftWrap
    } else {
        RowWrap::EndsBeforeSoftWrap
    }
}

fn render_cursor<U: EventListener>(
    terminal: &Crosswords<U>,
    size: &TerminalSize,
    cursor_shape_source: CursorShapeSource,
) -> rootcause::Result<RenderCursor> {
    let rio_cursor = terminal.cursor();
    let cursor_row = u16::try_from(rio_cursor.pos.row.0).context("Terminal cursor row overflowed")?;
    let cursor_col = u16::try_from(rio_cursor.pos.col.0).context("Terminal cursor column overflowed")?;

    let cursor_visible = terminal.display_offset() == 0
        && rio_cursor.is_visible()
        && cursor_row < size.rows()
        && cursor_col < size.cols();

    Ok(RenderCursor {
        row: cursor_row,
        col: cursor_col,
        shape: render_cursor_shape(rio_cursor.content, terminal.blinking_cursor, cursor_shape_source),
        visibility: if cursor_visible {
            muxr_core::RenderCursorVisibility::Visible
        } else {
            muxr_core::RenderCursorVisibility::Hidden
        },
    })
}

fn render_row(
    grid: &Grid<Square>,
    row: RowRef<'_, Square>,
    styles: &[Style],
    hyperlink_cache: &mut HashMap<ExtrasId, Option<RenderHyperlink>>,
) -> Vec<RenderCell> {
    let columns = grid.columns();

    let mut cells = row
        .cells()
        .iter()
        .zip(styles)
        .take(columns)
        .enumerate()
        .map(|(col, (&square, &style))| {
            let marks = if square.has_grapheme() {
                row.marks().get(col)
            } else {
                &[]
            };

            render_cell(grid, square, style, marks, hyperlink_cache)
        })
        .collect::<Vec<_>>();

    cells.resize_with(columns, || RenderCell::narrow(" ", RenderStyle::default()));

    cells
}

fn render_cell(
    grid: &Grid<Square>,
    square: Square,
    style: Style,
    marks: &[char],
    hyperlink_cache: &mut HashMap<ExtrasId, Option<RenderHyperlink>>,
) -> RenderCell {
    // Rio stores background-only colors in the square, outside the resolved row styles.
    let style = render_style(if square.is_bg_only() {
        grid.style_of(&square)
    } else {
        style
    });

    let cell = render_text_cell(square, marks, style);

    let Some(id) = square.extras_id_checked() else {
        return cell;
    };

    let hyperlink = hyperlink_cache.entry(id).or_insert_with(|| {
        let link = grid.extras_table.get(id)?.hyperlink.as_ref()?;

        RenderHyperlink::new(link.uri().to_owned()).ok()
    });

    match hyperlink {
        Some(link) => cell.with_hyperlink(link.clone()),
        None => cell,
    }
}

fn render_text_cell(square: Square, marks: &[char], style: RenderStyle) -> RenderCell {
    let mut encoded = [0_u8; char::MAX_LEN_UTF8];
    let mut combined;

    let text: &str = if square.is_bg_only() {
        " "
    } else if marks.is_empty() {
        normalized_render_character(square.c()).encode_utf8(&mut encoded)
    } else {
        combined = SmallVec::<u8, RENDER_CELL_TEXT_INLINE_BYTES>::new();

        for character in iter::once(square.c()).chain(marks.iter().copied()) {
            let character = normalized_render_character(character);
            combined.extend(character.encode_utf8(&mut encoded).as_bytes());
        }

        str::from_utf8(&combined).unwrap_or(" ")
    };

    match square.wide() {
        Wide::Wide => RenderCell::wide(text, style),
        Wide::Spacer => RenderCell::wide_continuation(style),
        Wide::LeadingSpacer | Wide::Narrow => RenderCell::narrow(text, style),
    }
}

const fn normalized_render_character(character: char) -> char {
    if matches!(character, '\0' | '\t') {
        ' '
    } else {
        character
    }
}

fn render_style(style: Style) -> RenderStyle {
    RenderStyle {
        attrs: RenderTextStyle::empty()
            .set_bold(style.flags.contains(StyleFlags::BOLD))
            .set_dim(style.flags.contains(StyleFlags::DIM))
            .set_italic(style.flags.contains(StyleFlags::ITALIC))
            .set_underline(style.flags.intersects(StyleFlags::ALL_UNDERLINES))
            .set_inverse(style.flags.contains(StyleFlags::INVERSE)),
        bg: render_color(style.bg),
        fg: render_color(style.fg),
    }
}

fn render_color(color: AnsiColor) -> RenderColor {
    match color {
        AnsiColor::Indexed(index) => RenderColor::Indexed(index),
        AnsiColor::Spec(rgb) => RenderColor::Rgb {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
        },
        AnsiColor::Named(named) => render_named_color(named),
    }
}

fn render_named_color(color: NamedColor) -> RenderColor {
    let index = color as u16;

    u8::try_from(index)
        .ok()
        .filter(|index| *index <= 15)
        .map_or(RenderColor::Default, RenderColor::Indexed)
}

const fn render_cursor_shape(shape: CursorShape, blinking: bool, source: CursorShapeSource) -> RenderCursorShape {
    match source {
        CursorShapeSource::Default => RenderCursorShape::Default,
        CursorShapeSource::Explicit => match (shape, blinking) {
            (CursorShape::Beam, false) => RenderCursorShape::SteadyBar,
            (CursorShape::Beam, true) => RenderCursorShape::BlinkingBar,
            (CursorShape::Block, false) => RenderCursorShape::SteadyBlock,
            (CursorShape::Block, true) => RenderCursorShape::BlinkingBlock,
            (CursorShape::Underline, false) => RenderCursorShape::SteadyUnderline,
            (CursorShape::Underline, true) => RenderCursorShape::BlinkingUnderline,
            (CursorShape::Hidden, _) => RenderCursorShape::Default,
        },
    }
}

fn append_scrollback_dump_row(row: &[RenderCell], style: ScrollbackDumpStyle, bytes: &mut Vec<u8>) {
    match style {
        ScrollbackDumpStyle::PlainText => encode_plain_scrollback_dump_row(row, bytes),
        ScrollbackDumpStyle::Ansi => encode_ansi_scrollback_dump_row(row, bytes),
    }

    bytes.push(b'\n');
}

fn encode_plain_scrollback_dump_row(row: &[RenderCell], bytes: &mut Vec<u8>) {
    for cell in trimmed_dump_cells(row) {
        if cell.width() == RenderCellWidth::WideContinuation {
            continue;
        }

        bytes.extend_from_slice(cell.text().as_bytes());
    }
}

fn encode_ansi_scrollback_dump_row(row: &[RenderCell], bytes: &mut Vec<u8>) {
    let mut active_style = RenderStyle::default();

    for cell in trimmed_dump_cells(row) {
        if cell.width() == RenderCellWidth::WideContinuation {
            continue;
        }

        if cell.style() != active_style {
            push_sgr(cell.style(), bytes);
            active_style = cell.style();
        }

        bytes.extend_from_slice(cell.text().as_bytes());
    }

    if active_style != RenderStyle::default() {
        bytes.extend_from_slice(b"\x1b[0m");
    }
}

fn trimmed_dump_cells(row: &[RenderCell]) -> &[RenderCell] {
    let mut cells = row;

    while let Some((last, rest)) = cells.split_last() {
        if last.width() == RenderCellWidth::WideContinuation || last.text() != " " {
            break;
        }

        cells = rest;
    }

    cells
}

fn push_sgr(style: RenderStyle, bytes: &mut Vec<u8>) {
    bytes.extend_from_slice(b"\x1b[0");
    push_text_style_sgr(style.attrs, bytes);
    push_color_sgr(38, style.fg, bytes);
    push_color_sgr(48, style.bg, bytes);
    bytes.push(b'm');
}

fn push_text_style_sgr(attrs: RenderTextStyle, bytes: &mut Vec<u8>) {
    for (enabled, code) in [
        (attrs.bold(), "1"),
        (attrs.dim(), "2"),
        (attrs.italic(), "3"),
        (attrs.underline(), "4"),
        (attrs.inverse(), "7"),
    ] {
        if enabled {
            bytes.push(b';');
            bytes.extend_from_slice(code.as_bytes());
        }
    }
}

fn push_color_sgr(prefix: u8, color: RenderColor, bytes: &mut Vec<u8>) {
    match color {
        RenderColor::Default => {}
        RenderColor::Indexed(index) => {
            bytes.push(b';');
            bytes.extend_from_slice(prefix.to_string().as_bytes());
            bytes.extend_from_slice(b";5;");
            bytes.extend_from_slice(index.to_string().as_bytes());
        }
        RenderColor::Rgb { r, g, b } => {
            bytes.push(b';');
            bytes.extend_from_slice(prefix.to_string().as_bytes());
            bytes.extend_from_slice(b";2;");
            bytes.extend_from_slice(r.to_string().as_bytes());
            bytes.push(b';');
            bytes.extend_from_slice(g.to_string().as_bytes());
            bytes.push(b';');
            bytes.extend_from_slice(b.to_string().as_bytes());
        }
    }
}
