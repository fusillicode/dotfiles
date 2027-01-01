//! Order declarations from their written syntax, including inactive macro bindings.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use rustc_ast::Block;
use rustc_ast::Crate;
use rustc_ast::Inline;
use rustc_ast::Item;
use rustc_ast::ItemKind;
use rustc_ast::ModKind;
use rustc_ast::NodeId;
use rustc_ast::visit;
use rustc_ast::visit::Visitor;
use rustc_errors::DiagDecorator;
use rustc_lint::EarlyContext;
use rustc_lint::EarlyLintPass;
use rustc_lint::LintContext;
use rustc_lint::LintStore;
use rustc_span::BytePos;
use rustc_span::Span;
use syntax::ItemGroup;
use syntax::OrderingItem;
use syntax::OrderingSection;
use syntax::VisibilityClass;

use crate::local_span;

#[path = "item_ordering_rule/fn_references.rs"]
mod fn_references;
#[path = "item_ordering_rule/item_ordering.rs"]
mod item_ordering;
#[path = "item_ordering_rule/layout.rs"]
mod layout;
#[path = "item_ordering_rule/syntax.rs"]
mod syntax;

type Files = BTreeMap<BytePos, BTreeMap<BytePos, OrderingItem>>;

type SharedFiles = Arc<Mutex<Files>>;
rustc_lint::declare_lint! {
    pub RSL_ITEM_ORDERING,
    Warn,
    "order written declarations",
}

rustc_lint::impl_lint_pass!(Written => []);

rustc_lint::impl_lint_pass!(Active => [RSL_ITEM_ORDERING]);

pub fn register(store: &mut LintStore) {
    let files = SharedFiles::default();
    let written = Arc::clone(&files);
    store.register_lints(&[RSL_ITEM_ORDERING]);

    store.register_pre_expansion_lint_pass(Box::new(move || {
        Box::new(Written {
            files: Arc::clone(&written),
            depth: 0,
        })
    }));

    store.register_early_lint_pass(Box::new(move || Box::new(Active(Arc::clone(&files)))));
}
struct Written {
    files: SharedFiles,
    depth: usize,
}

impl EarlyLintPass for Written {
    fn check_item(&mut self, cx: &EarlyContext<'_>, item: &Item) {
        if self.depth == 0 && !cx.get_lint_level_spec(RSL_ITEM_ORDERING).is_allow() && local_span(cx, item.span) {
            // External module callbacks supply individual items instead of a crate node.
            let file = cx.sess().source_map().lookup_source_file(item.span.lo());

            self.files
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(file.start_pos)
                .or_default()
                .entry(item.span.lo())
                .or_insert_with(|| OrderingItem::module(item));
        }

        self.depth = self.depth.saturating_add(1);
    }

    fn check_item_post(&mut self, _: &EarlyContext<'_>, _: &Item) {
        self.depth = self.depth.saturating_sub(1);
    }
}

struct Active(SharedFiles);

impl EarlyLintPass for Active {
    fn check_crate(&mut self, cx: &EarlyContext<'_>, krate: &Crate) {
        if cx.get_lint_level_spec(RSL_ITEM_ORDERING).is_allow() {
            return;
        }

        let files = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));

        let mut placements = Placements {
            cx,
            files: &files,
            body: krate.spans.inner_span,
            expanded: false,
            includes: HashSet::new(),
        };

        placements.module(krate.spans.inner_span, krate.id);
        visit::walk_crate(&mut placements, krate);
    }
}

struct Placements<'a, 'cx> {
    cx: &'a EarlyContext<'cx>,
    files: &'a Files,
    body: Span,
    expanded: bool,
    includes: HashSet<(BytePos, BytePos)>,
}

impl Placements<'_, '_> {
    fn module(&self, body: Span, id: NodeId) {
        if !local_span(self.cx, body) {
            return;
        }

        self.cover(body, id);

        if self.expanded {
            return;
        }

        let file = self.cx.sess().source_map().lookup_source_file(body.lo());

        let Some(items) = self.files.get(&file.start_pos) else {
            return;
        };

        let name = file.name.prefer_local_unconditionally().to_string();
        layout::inspect(self.cx, id, &file, items.values(), test_file(Path::new(&name)));
    }

    fn cover(&self, span: Span, id: NodeId) {
        self.cx.emit_span_lint(
            RSL_ITEM_ORDERING,
            span,
            DiagDecorator(|diag| {
                diag.primary_message("rsl source coverage");
                diag.note(format!("rsl module {}", id.as_u32()));
            }),
        );
    }

    fn include(&mut self, span: Span, id: NodeId) {
        if self.body.contains(span) || !local_span(self.cx, span) {
            return;
        }

        let file = self.cx.sess().source_map().lookup_source_file(span.lo());

        // An include is a coverage-only vote. Its sibling set may differ from
        // an ordinary module that loads the same file.
        if self.includes.insert((self.body.lo(), file.start_pos)) {
            self.cover(span, id);
        }
    }
}

impl<'ast> Visitor<'ast> for Placements<'_, '_> {
    fn visit_item(&mut self, item: &'ast Item) {
        self.include(item.span, item.id);

        let previous_expanded = self.expanded;
        self.expanded |= item.span.from_expansion();

        if let ItemKind::Mod(_, _, ModKind::Loaded(items, Inline::No { .. }, spans)) = &item.kind {
            let previous_body = std::mem::replace(&mut self.body, spans.inner_span);

            self.module(self.body, item.id);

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
}

fn test_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
        && path.file_stem().and_then(|name| name.to_str()).is_some_and(|name| {
            name == "tests" || name.starts_with("test_") || name.ends_with("_test") || name.ends_with("_tests")
        })
}

#[derive(Debug)]
struct ItemOrderingConstraint {
    before_item_index: usize,
    after_item_index: usize,
    kind: ItemOrderingConstraintKind,
}

#[derive(Clone, Copy, Debug)]
enum ItemOrderingConstraintKind {
    PreferredOrder,
    InlineModuleOrder,
    Adjacency,
    MacroBindingPreservation,
}

/// A complete permutation that satisfies every computed ordering constraint.
struct ItemOrder(Vec<usize>);

impl ItemOrder {
    fn new(item_count: usize, indices: Vec<usize>, constraints: &[ItemOrderingConstraint]) -> Result<Self, String> {
        let mut positions = vec![None; item_count];

        for (index, &item) in indices.iter().enumerate() {
            let position = positions.get_mut(item).ok_or("incomplete item permutation")?;

            if position.replace(index).is_some() {
                return Err("incomplete item permutation".to_owned());
            }
        }

        if positions.iter().any(Option::is_none) {
            return Err("incomplete item permutation".to_owned());
        }

        for constraint in constraints {
            let before = positions.get(constraint.before_item_index).copied().flatten();
            let after = positions.get(constraint.after_item_index).copied().flatten();

            let valid = match (before, after) {
                (Some(before), Some(after)) if matches!(constraint.kind, ItemOrderingConstraintKind::Adjacency) => {
                    before.saturating_add(1) == after
                }
                (Some(before), Some(after)) => before < after,
                _ => false,
            };

            if !valid {
                return Err("invalid item identity or ordering constraint".to_owned());
            }
        }

        Ok(Self(indices))
    }

    fn is_identity(&self) -> bool {
        self.0.iter().copied().eq(0..self.0.len())
    }
}
