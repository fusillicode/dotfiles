//! Visit each expanded crate's placements of written Rust files.

use std::collections::HashSet;
use std::mem;

use rustc_ast::Block;
use rustc_ast::Crate;
use rustc_ast::Expr;
use rustc_ast::Inline;
use rustc_ast::Item;
use rustc_ast::ItemKind;
use rustc_ast::ModKind;
use rustc_ast::NodeId;
use rustc_ast::visit;
use rustc_ast::visit::Visitor;
use rustc_lint::EarlyContext;
use rustc_lint::LintContext;
use rustc_span::BytePos;
use rustc_span::Span;
use rustc_span::hygiene::ExpnKind;
use rustc_span::hygiene::MacroKind;

pub fn for_each(cx: &EarlyContext<'_>, krate: &Crate, mut inspect: impl FnMut(Span, NodeId, bool)) {
    let body = krate.spans.inner_span;

    if crate::local_span(cx, body) {
        inspect(body, krate.id, true);
    }

    visit::walk_crate(
        &mut Placements {
            cx,
            inspect,
            body,
            expanded: false,
            includes: HashSet::new(),
        },
        krate,
    );
}

struct Placements<'a, 'cx, F> {
    cx: &'a EarlyContext<'cx>,
    inspect: F,
    body: Span,
    expanded: bool,
    includes: HashSet<(BytePos, BytePos)>,
}

impl<F: FnMut(Span, NodeId, bool)> Placements<'_, '_, F> {
    fn include(&mut self, span: Span, id: NodeId) {
        if self.body.contains(span) || !crate::local_span(self.cx, span) {
            return;
        }

        let file = self.cx.sess().source_map().lookup_source_file(span.lo());

        // An include is a coverage-only vote. Calling code cannot infer its
        // contents or scope from an ordinary module that loads the same file.
        if self.includes.insert((self.body.lo(), file.start_pos)) {
            (self.inspect)(span, id, false);
        }
    }
}

impl<'ast, F: FnMut(Span, NodeId, bool)> Visitor<'ast> for Placements<'_, '_, F> {
    fn visit_item(&mut self, item: &'ast Item) {
        self.include(item.span, item.id);

        let previous_expanded = self.expanded;
        self.expanded |= item.span.from_expansion();

        if let ItemKind::Mod(_, _, ModKind::Loaded(items, Inline::No { .. }, spans)) = &item.kind {
            let previous_body = mem::replace(&mut self.body, spans.inner_span);

            if crate::local_span(self.cx, self.body) {
                (self.inspect)(self.body, item.id, !self.expanded);
            }

            for item in items {
                self.visit_item(item);
            }

            self.body = previous_body;
        } else {
            visit::walk_item(self, item);
        }

        self.expanded = previous_expanded;
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.include(block.span, block.id);
        visit::walk_block(self, block);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        // A function-like macro can lose the included file's span. Generated test
        // harness references also point at other modules and should keep their expansion context.
        let span = expr.span;

        let span = if span.from_expansion()
            && matches!(span.ctxt().outer_expn_data().kind, ExpnKind::Macro(MacroKind::Bang, _))
        {
            span.source_callsite()
        } else {
            span
        };

        self.include(span, expr.id);
        visit::walk_expr(self, expr);
    }
}
