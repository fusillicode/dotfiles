//! Compare written paths with the active AST so macro arguments never become edits.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use rustc_ast::Attribute;
use rustc_ast::Block;
use rustc_ast::Crate;
use rustc_ast::Inline;
use rustc_ast::Item;
use rustc_ast::ItemKind;
use rustc_ast::MacCall;
use rustc_ast::ModKind;
use rustc_ast::NodeId;
use rustc_ast::Path;
use rustc_ast::UseTree;
use rustc_ast::UseTreeKind;
use rustc_ast::Visibility;
use rustc_ast::VisibilityKind;
use rustc_ast::visit;
use rustc_ast::visit::Visitor;
use rustc_errors::Applicability;
use rustc_errors::DiagDecorator;
use rustc_lint::EarlyContext;
use rustc_lint::EarlyLintPass;
use rustc_lint::LintContext;
use rustc_lint::LintStore;
use rustc_span::BytePos;
use rustc_span::Ident;
use rustc_span::Span;
use rustc_span::kw;

use crate::local_span;

rustc_lint::declare_lint! {
    pub RSL_PATH_ANCHORING,
    Warn,
    "anchor relative paths at the crate root",
}

type WrittenPaths = HashSet<(BytePos, BytePos)>;
type SharedPaths = Arc<Mutex<WrittenPaths>>;

struct Written {
    paths: SharedPaths,
    in_item: usize,
}

struct Active(SharedPaths);

rustc_lint::impl_lint_pass!(Written => []);
rustc_lint::impl_lint_pass!(Active => [RSL_PATH_ANCHORING]);

pub fn register(store: &mut LintStore) {
    let paths = SharedPaths::default();
    let written = Arc::clone(&paths);
    store.register_lints(&[RSL_PATH_ANCHORING]);

    store.register_pre_expansion_lint_pass(Box::new(move || {
        Box::new(Written {
            paths: Arc::clone(&written),
            in_item: 0,
        })
    }));

    store.register_early_lint_pass(Box::new(move || Box::new(Active(Arc::clone(&paths)))));
}

impl EarlyLintPass for Written {
    fn check_item(&mut self, cx: &EarlyContext<'_>, item: &Item) {
        // External modules are linted separately when rustc loads their source.
        if self.in_item == 0 && !cx.get_lint_level_spec(RSL_PATH_ANCHORING).is_allow() {
            let mut paths = self.paths.lock().unwrap_or_else(PoisonError::into_inner);
            Paths::new(Phase::Written(&mut paths), item.id, item.span).visit_item(item);
        }

        self.in_item = self.in_item.saturating_add(1);
    }

    fn check_item_post(&mut self, _: &EarlyContext<'_>, _: &Item) {
        self.in_item = self.in_item.saturating_sub(1);
    }
}

impl EarlyLintPass for Active {
    // ACK:A A rewrite can change a binding in a macro-hidden placement under an inactive feature.
    // WHY: This is uncommon and the rule is scoped to active builds. Building alternate
    // feature combinations costs more than covering this case is worth.
    fn check_crate(&mut self, cx: &EarlyContext<'_>, krate: &Crate) {
        if cx.get_lint_level_spec(RSL_PATH_ANCHORING).is_allow() {
            return;
        }

        let written = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let body = krate.spans.inner_span;
        let mut paths = Paths::new(Phase::Active { cx, written: &written }, krate.id, body);

        paths.cover(body, krate.id);
        visit::walk_crate(&mut paths, krate);
    }
}

enum Phase<'a, 'cx> {
    Written(&'a mut WrittenPaths),
    Active {
        cx: &'a EarlyContext<'cx>,
        written: &'a WrittenPaths,
    },
}

struct Paths<'a, 'cx> {
    phase: Phase<'a, 'cx>,
    modules: Vec<Ident>,
    placement: NodeId,
    file_body: Span,
    included_files: HashSet<usize>,
    in_block: bool,
    in_expanded_item: bool,
    addressable_depth: Option<usize>,
    in_tests: bool,
}

impl<'a, 'cx> Paths<'a, 'cx> {
    fn new(phase: Phase<'a, 'cx>, placement: NodeId, file_body: Span) -> Self {
        Self {
            phase,
            modules: Vec::new(),
            placement,
            file_body,
            included_files: HashSet::new(),
            in_block: false,
            in_expanded_item: false,
            addressable_depth: None,
            in_tests: false,
        }
    }

    fn cover(&self, span: Span, placement: NodeId) {
        if let Phase::Active { cx, .. } = self.phase
            && local_span(cx, span)
        {
            cx.emit_span_lint(
                RSL_PATH_ANCHORING,
                span,
                DiagDecorator(|diag| {
                    diag.primary_message("rsl source coverage");
                    diag.note(format!("rsl module {}", placement.as_u32()));
                }),
            );
        }
    }

    fn cover_included_source(&mut self, span: Span, id: NodeId) {
        let Phase::Active { cx, .. } = self.phase else {
            return;
        };

        // ACK:A A macro-hidden self-include can make anchoring change the nested module's binding.
        // WHY: Deliberate nested self-inclusion has no known production use in yog. Tracking
        // repeated occurrences of the same source span adds complexity for this rare case.
        if self.file_body.contains(span) || span.is_dummy() || span.from_expansion() {
            return;
        }

        let map = cx.sess().source_map();
        let file = map.lookup_source_file_idx(span.lo());

        // An include can place real source in this scope without loading a
        // module. Give that file a coverage-only vote to veto rewrites.
        if file != map.lookup_source_file_idx(self.file_body.lo()) && self.included_files.insert(file) {
            self.cover(span, id);
        }
    }

    fn prefix(&mut self, path: &Path) {
        if self.in_expanded_item {
            return;
        }

        let mut segments = path.segments.iter().peekable();

        let Some(first) = segments.peek().map(|segment| segment.ident) else {
            return;
        };

        let current = first.name == kw::SelfLower;

        if current {
            segments.next();
        }

        let mut last = first;
        let mut parents = 0_usize;

        for segment in segments.take_while(|segment| segment.ident.name == kw::Super) {
            last = segment.ident;
            parents = parents.saturating_add(1);
        }

        if (!current && parents == 0)
            || path.span.from_expansion()
            || first.span.from_expansion()
            || last.span.from_expansion()
        {
            return;
        }

        let span = first.span.to(last.span);
        let key = (span.lo(), span.hi());

        match &mut self.phase {
            Phase::Written(paths) => {
                paths.insert(key);
            }
            Phase::Active { cx, written } if written.contains(&key) => {
                if let Some(depth) = self.modules.len().checked_sub(parents)
                    && self.addressable_depth.is_none_or(|limit| depth <= limit)
                {
                    suggest(cx, span, self.placement, self.modules.iter().take(depth));
                }
            }
            Phase::Active { .. } => {}
        }
    }

    fn visit_item_contents(&mut self, item: &Item) {
        if let ItemKind::Mod(_, name, ModKind::Loaded(items, inline, spans)) = &item.kind {
            self.visit_vis(&item.vis);

            let (previous_placement, previous_body) = (self.placement, self.file_body);

            if matches!(inline, Inline::No { .. }) {
                self.placement = item.id;
                self.file_body = spans.inner_span;
                self.cover(self.file_body, self.placement);
            }

            let previous_depth = self.addressable_depth;

            if self.in_block {
                self.addressable_depth.get_or_insert(self.modules.len());
            }

            let previous_tests = self.in_tests;
            self.in_tests |= name.name.as_str() == "tests";
            self.modules.push(*name);

            for child in items {
                self.visit_item(child);
            }

            self.modules.pop();
            self.in_tests = previous_tests;
            self.addressable_depth = previous_depth;
            self.placement = previous_placement;
            self.file_body = previous_body;

            return;
        }

        if let ItemKind::Use(tree) = &item.kind {
            // Expansion removes cfg attributes. Preserve this import convention
            // in test targets even when the module's cfg is no longer visible.
            let test_glob = matches!(self.phase, Phase::Active { cx, .. } if cx.sess().opts.test)
                && self.in_tests
                && matches!(item.vis.kind, VisibilityKind::Inherited)
                && matches!(tree.kind, UseTreeKind::Glob(_))
                && matches!(tree.prefix.segments.as_slice(), [seg] if seg.ident.name == kw::Super);

            if test_glob {
                return;
            }
        }

        visit::walk_item(self, item);
    }
}

impl<'ast> Visitor<'ast> for Paths<'_, '_> {
    fn visit_item(&mut self, item: &'ast Item) {
        self.cover_included_source(item.span, item.id);

        // Expanded items can load real source files. Count their placements
        // so an unexpanded placement cannot authorize a conflicting edit.
        let previous = self.in_expanded_item;
        self.in_expanded_item |= item.span.from_expansion();
        self.visit_item_contents(item);
        self.in_expanded_item = previous;
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.cover_included_source(block.span, block.id);

        let previous = std::mem::replace(&mut self.in_block, true);
        visit::walk_block(self, block);
        self.in_block = previous;
    }

    fn visit_use_tree(&mut self, tree: &'ast UseTree) {
        if let UseTreeKind::Nested { items, .. } = &tree.kind {
            if tree.prefix.segments.is_empty() {
                for child in items {
                    self.visit_use_tree(&child.inner);
                }

                return;
            }

            // Anchoring the common prefix would strand a `super` in the group.
            if items.iter().any(|child| starts_with_super(&child.inner)) {
                return;
            }
        }

        self.prefix(&tree.prefix);
    }

    fn visit_path(&mut self, path: &'ast Path) {
        // A single lowercase `self` in an expression is the receiver value.
        if path.segments.len() > 1 {
            self.prefix(path);
        }

        visit::walk_path(self, path);
    }

    fn visit_vis(&mut self, visibility: &'ast Visibility) {
        if let VisibilityKind::Restricted {
            path, shorthand: false, ..
        } = &visibility.kind
        {
            self.prefix(path);
        }
    }

    fn visit_attribute(&mut self, _: &'ast Attribute) {}

    fn visit_mac_call(&mut self, _: &'ast MacCall) {}
}

fn starts_with_super(tree: &UseTree) -> bool {
    if let Some(first) = tree.prefix.segments.first() {
        return first.ident.name == kw::Super;
    }

    matches!(&tree.kind, UseTreeKind::Nested { items, .. } if items.iter().any(|child| starts_with_super(&child.inner)))
}

fn suggest<'a>(cx: &EarlyContext<'_>, span: Span, placement: NodeId, modules: impl Iterator<Item = &'a Ident>) {
    if !local_span(cx, span) {
        return;
    }

    let map = cx.sess().source_map();

    let Ok(source) = map.span_to_snippet(span) else {
        return;
    };

    let mut replacement = String::from("crate");

    for name in modules {
        let Ok(written) = map.span_to_snippet(name.span) else {
            return;
        };

        replacement.push_str("::");
        replacement.push_str(&written);
    }

    // ACK:A Prefix comments suppress the finding in verbose reports.
    // WHY: The omission only affects report detail and the docs explain the skip.
    // A separate blocked diagnostic adds reporting code for an uncommon case.
    if source.contains("/*") || source.contains("//") {
        return;
    }

    cx.emit_span_lint(
        RSL_PATH_ANCHORING,
        span,
        DiagDecorator(move |diag| {
            diag.primary_message("anchor the relative path at the crate root");
            diag.note(format!("rsl module {}", placement.as_u32()));
            diag.note("rsl safety ordinary");

            diag.span_suggestion(
                span,
                "Use a crate-root path",
                replacement,
                Applicability::MachineApplicable,
            );
        }),
    );
}
