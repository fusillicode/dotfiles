//! Move complete source ranges and fold nested rewrites into enclosing moves.

use std::ops::Range;

use rustc_ast::NodeId;
use rustc_errors::Applicability;
use rustc_errors::DiagDecorator;
use rustc_lexer::FrontmatterAllowed;
use rustc_lexer::TokenKind;
use rustc_lint::EarlyContext;
use rustc_lint::LintContext;
use rustc_span::BytePos;
use rustc_span::Pos;
use rustc_span::SourceFile;
use rustc_span::Span;

use crate::item_ordering_rule::RSL_ITEM_ORDERING;
use crate::item_ordering_rule::item_ordering;
use crate::item_ordering_rule::syntax::Children;
use crate::item_ordering_rule::syntax::OrderingItem;

pub fn inspect<'a>(
    cx: &EarlyContext<'_>,
    placement: NodeId,
    file: &SourceFile,
    items: impl Iterator<Item = &'a OrderingItem>,
    in_tests: bool,
) {
    let Some(source) = &file.src else { return };
    let start = file.start_pos;

    let mut layout = Layout {
        source,
        start,
        edits: Vec::new(),
        conflicts: Vec::new(),
    };

    layout.scope(&items.collect::<Vec<_>>(), Scope::Module("crate"), 0, in_tests);

    // Rustc normalizes CRLF before parsing. Preserve it in suggestions for
    // uniformly CRLF files. An offset at zero records a BOM instead.
    let crlf_count = file.normalized_pos.iter().filter(|pos| pos.pos.0 != 0).count();
    let crlf = crlf_count != 0 && crlf_count == source.bytes().filter(|&byte| byte == b'\n').count();

    for edit in layout.edits {
        let Some(lo) = start.0.checked_add(BytePos::from_usize(edit.range.start).0) else {
            continue;
        };

        let Some(hi) = start.0.checked_add(BytePos::from_usize(edit.range.end).0) else {
            continue;
        };

        let span = edit.anchor.with_lo(BytePos(lo)).with_hi(BytePos(hi));

        let replacement = if crlf {
            edit.replacement.replace('\n', "\r\n")
        } else {
            edit.replacement
        };

        cx.emit_span_lint(
            RSL_ITEM_ORDERING,
            edit.anchor,
            DiagDecorator(move |diag| {
                diag.primary_message(format!("reorder declarations in {}", edit.label));
                diag.note(format!("rsl module {}", placement.as_u32()));
                diag.note("rsl safety ordinary");

                diag.span_suggestion(
                    span,
                    "Reorder the declarations",
                    replacement,
                    Applicability::MachineApplicable,
                );
            }),
        );
    }

    for (span, label, conflict) in layout.conflicts {
        cx.emit_span_lint(
            RSL_ITEM_ORDERING,
            span,
            DiagDecorator(move |diag| {
                diag.primary_message(format!("reorder declarations in {label}"));
                diag.note(format!("rsl module {}", placement.as_u32()));
                diag.note(format!("rsl safety ordering-conflict {conflict}"));
            }),
        );
    }
}

struct Edit {
    range: Range<usize>,
    replacement: String,
    anchor: Span,
    label: String,
}

#[derive(Clone, Copy)]
enum Scope<'a> {
    Module(&'a str),
    Impl(&'a str),
}

impl Scope<'_> {
    fn label(self) -> String {
        match self {
            Self::Module(name) => format!("module {name}"),
            Self::Impl(name) => format!("impl {name}"),
        }
    }
}

struct Layout<'a> {
    source: &'a str,
    start: BytePos,
    edits: Vec<Edit>,
    conflicts: Vec<(Span, String, String)>,
}

impl Layout<'_> {
    fn scope(&mut self, items: &[&OrderingItem], scope: Scope<'_>, body_start: usize, in_tests: bool) {
        let child_edits = self.edits.len();

        if let Scope::Module(parent) = scope {
            for item in items {
                self.children(item, parent, in_tests);
            }
        }

        let [first, _, ..] = items else { return };

        let order = match item_ordering::compute_required_item_order(items, in_tests, matches!(scope, Scope::Module(_)))
        {
            Ok(order) => order,
            Err(error) => {
                self.conflicts.push((first.span, scope.label(), error));

                return;
            }
        };

        let already_ordered = order.is_identity();

        if already_ordered
            && !items
                .array_windows()
                .any(|[previous, next]| next.starts_test_module_group(previous))
        {
            return;
        }

        let Some(ranges) = self.ranges(items, body_start) else {
            return;
        };

        let Some(children) = self.edits.get(child_edits..) else {
            return;
        };

        let Some((replacement, spacing_changed)) = reorder(self.source, items, &ranges, &order.0, children) else {
            return;
        };

        if already_ordered && !spacing_changed {
            return;
        }

        let (Some(start), Some(end)) = (ranges.first(), ranges.last()) else {
            return;
        };

        self.edits.truncate(child_edits);

        self.edits.push(Edit {
            range: start.start..end.end,
            replacement,
            anchor: first.span,
            label: scope.label(),
        });
    }

    fn children(&mut self, item: &OrderingItem, parent: &str, in_tests: bool) {
        let Some(body) = self.offset(item.span.lo()) else {
            return;
        };

        match &item.children {
            Some(Children::Module(items)) => {
                let Some(name) = item.inline_module else { return };
                let name = format!("{parent}::{name}");

                self.scope(
                    &items.iter().collect::<Vec<_>>(),
                    Scope::Module(&name),
                    body,
                    in_tests || item.is_cfg_test(),
                );
            }
            Some(Children::Impl(items)) => {
                let target = item.impl_target.as_ref().map_or("type", |(name, _)| name.as_str());
                self.scope(&items.iter().collect::<Vec<_>>(), Scope::Impl(target), body, in_tests);
            }
            None => {}
        }
    }

    fn offset(&self, pos: BytePos) -> Option<usize> {
        usize::try_from(pos.0.checked_sub(self.start.0)?).ok()
    }

    fn ranges(&self, items: &[&OrderingItem], body_start: usize) -> Option<Vec<Range<usize>>> {
        let mut previous_end = body_start;
        let mut ranges = Vec::with_capacity(items.len());

        for (index, item) in items.iter().enumerate() {
            let item_start = self.offset(item.span.lo())?;
            let item_end = self.offset(item.span.hi())?;

            let next_start = match items.get(index.saturating_add(1)) {
                Some(next) => self.offset(next.span.lo())?,
                None => self.source.len(),
            };

            let gap = self.source.get(previous_end..item_start)?;
            let leading = attached_start(gap, index != 0)?;
            let trailing = attached_end(self.source.get(item_end..next_start)?);

            let start = previous_end.saturating_add(leading);
            let end = item_end.saturating_add(trailing);
            let range = whole_lines(self.source, start..end)?;

            previous_end = range.end;
            ranges.push(range);
        }

        Some(ranges)
    }
}

// ACK:A A rustfmt blank_lines_upper_bound of zero can exhaust ordering passes and make writes fail.
// WHY: Yog permits the required separator. Changing rewrite stabilization for an incompatible
// formatter setting costs more than configuring rustfmt to allow one blank line.
// IF: Yog adopts a formatter setting that removes required test-module separators.
fn reorder(
    source: &str,
    items: &[&OrderingItem],
    ranges: &[Range<usize>],
    order: &[usize],
    children: &[Edit],
) -> Option<(String, bool)> {
    let mut replacement = String::new();
    let mut spacing_changed = false;

    for (slot, &index) in order.iter().enumerate() {
        let range = ranges.get(index)?;
        let mut cursor = range.start;

        for child in children.iter().filter(|child| range.contains(&child.range.start)) {
            replacement.push_str(source.get(cursor..child.range.start)?);
            replacement.push_str(&child.replacement);
            cursor = child.range.end;
        }

        let tail = source.get(cursor..range.end)?;
        replacement.push_str(tail);

        let current = ranges.get(slot)?;

        let next_slot = slot.saturating_add(1);

        let (gap, code_on_line) = if let Some(next_index) = order.get(next_slot) {
            let next_range = ranges.get(next_slot)?;
            let original_gap = source.get(current.end..next_range.start)?;
            let before = items.get(index)?;
            let after = items.get(*next_index)?;
            let original_before = items.get(slot)?;
            let original_after = items.get(next_slot)?;

            let original_group_boundary = original_after.starts_test_module_group(original_before)
                || original_before.starts_test_module_group(original_after);

            // Rustfmt can sort declarations across a conditional macro import.
            let preserve_macro_order =
                (index != slot || *next_index != next_slot) && before.needs_macro_separator(after);

            let has_separator = has_blank_line(original_gap);

            let gap = if !original_gap.trim().is_empty() {
                original_gap
            } else if (after.starts_test_module_group(before) || preserve_macro_order) && !has_separator {
                "\n\n"
            } else if !preserve_macro_order
                && before.is_external_test_module()
                && after.is_external_test_module()
                && original_group_boundary
                && has_separator
                && !were_separated_by_blank_line(source, ranges, index, *next_index)?
            {
                // Drop a separator inherited from the old group boundary so
                // rustfmt can sort the new group together.
                "\n"
            } else {
                original_gap
            };

            spacing_changed |= gap != original_gap;

            (gap, !gap.contains('\n'))
        } else {
            ("", !source.get(current.end..)?.split('\n').next()?.trim().is_empty())
        };

        // A moved line comment must end before the next item or closing brace.
        if code_on_line
            && matches!(
                rustc_lexer::tokenize(tail, FrontmatterAllowed::No)
                    .last()
                    .map(|token| token.kind),
                Some(TokenKind::LineComment { .. }),
            )
        {
            replacement.push('\n');
        }

        replacement.push_str(gap);
    }

    Some((replacement, spacing_changed))
}

fn were_separated_by_blank_line(source: &str, ranges: &[Range<usize>], left: usize, right: usize) -> Option<bool> {
    if left.abs_diff(right) != 1 {
        return Some(false);
    }

    let first = ranges.get(left.min(right))?;
    let second = ranges.get(left.max(right))?;

    Some(has_blank_line(source.get(first.end..second.start)?))
}

fn has_blank_line(gap: &str) -> bool {
    gap.bytes().filter(|&byte| byte == b'\n').take(2).count() == 2
}

fn attached_start(gap: &str, between_items: bool) -> Option<usize> {
    let mut offset = 0_usize;
    let mut attached = None;
    let mut same_line = between_items;

    for token in rustc_lexer::tokenize(gap, FrontmatterAllowed::No) {
        let end = offset.saturating_add(token.len as usize);

        if token.kind == TokenKind::Whitespace {
            let whitespace = gap.get(offset..end)?;
            same_line &= !whitespace.contains('\n');

            if has_blank_line(whitespace) {
                attached = None;
            }
        } else if plain_comment(token.kind) && !same_line {
            attached.get_or_insert(offset);
        } else if matches!(
            token.kind,
            TokenKind::BlockComment { terminated: true, .. } | TokenKind::LineComment { .. }
        ) {
            attached = None;
        } else if !between_items {
            // Text on the same line as an inner attribute belongs to the scope.
            attached = None;
            same_line = token.kind != TokenKind::OpenBrace;
        } else {
            return None;
        }

        offset = end;
    }

    Some(attached.unwrap_or(gap.len()))
}

fn attached_end(gap: &str) -> usize {
    let mut offset = 0_usize;
    let mut end = 0_usize;

    for token in rustc_lexer::tokenize(gap, FrontmatterAllowed::No) {
        let next = offset.saturating_add(token.len as usize);

        if plain_comment(token.kind) {
            end = next;
        } else if token.kind != TokenKind::Whitespace || gap.get(offset..next).is_none_or(|space| space.contains('\n'))
        {
            break;
        }

        offset = next;
    }

    end
}

const fn plain_comment(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::LineComment { doc_style: None }
            | TokenKind::BlockComment {
                doc_style: None,
                terminated: true
            }
    )
}

fn whole_lines(source: &str, range: Range<usize>) -> Option<Range<usize>> {
    let prefix = source.get(..range.start)?.rsplit('\n').next()?;
    let suffix = source.get(range.end..)?.split('\n').next()?;

    if prefix.trim().is_empty() && suffix.trim().is_empty() {
        Some(range.start.checked_sub(prefix.len())?..range.end.checked_add(suffix.len())?)
    } else {
        Some(range)
    }
}
