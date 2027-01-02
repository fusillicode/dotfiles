#![feature(default_field_values, rustc_private)]

extern crate rustc_ast;
extern crate rustc_attr_ir;
extern crate rustc_errors;
extern crate rustc_feature;
extern crate rustc_hir;
extern crate rustc_lexer;
extern crate rustc_lint;
extern crate rustc_middle;
extern crate rustc_parse;
extern crate rustc_session;
extern crate rustc_span;

use std::collections::HashMap;
use std::collections::HashSet;

use rustc_errors::Applicability;
use rustc_errors::DiagDecorator;
use rustc_hir::Expr;
use rustc_hir::ExprKind;
use rustc_hir::HirId;
use rustc_hir::ItemKind;
use rustc_hir::Mod;
use rustc_hir::Node;
use rustc_hir::Path;
use rustc_hir::QPath;
use rustc_hir::UseKind;
use rustc_hir::UseTree;
use rustc_hir::def::DefKind;
use rustc_hir::def::Res;
use rustc_lint::LateContext;
use rustc_lint::LateLintPass;
use rustc_lint::Lint;
use rustc_lint::LintContext;
use rustc_span::BytePos;
use rustc_span::Ident;
use rustc_span::Span;
use rustc_span::def_id::CRATE_DEF_ID;
use rustc_span::def_id::DefId;
use rustc_span::def_id::LocalModId;
use syn::spanned::Spanned;

use crate::call_qualification_rule::RSL_CALL_QUALIFICATION;
use crate::early_return_rule::RSL_EARLY_RETURN;
use crate::import_aliasing_rule::RSL_IMPORT_ALIASING;
use crate::item_qualification_rule::RSL_ITEM_QUALIFICATION;
use crate::scope::Scope;

#[path = "rules/call_qualification_rule.rs"]
mod call_qualification_rule;
#[path = "rules/early_return_rule.rs"]
mod early_return_rule;
#[path = "rules/import_aliasing_rule.rs"]
mod import_aliasing_rule;
#[path = "rules/item_ordering_rule.rs"]
mod item_ordering_rule;
#[path = "rules/item_qualification_rule.rs"]
mod item_qualification_rule;
#[path = "rules/message_case_rule.rs"]
mod message_case_rule;
#[path = "rules/item_qualification_rule/scope.rs"]
mod scope;
mod source_placements;

#[path = "rules/path_anchoring_rule.rs"]
mod path_anchoring_rule;

dylint_linting::dylint_library!();

// Dylint loads this symbol with the pinned compiler's lint registration signature.
#[unsafe(no_mangle)]
pub extern "Rust" fn register_lints(session: &rustc_session::Session, store: &mut rustc_lint::LintStore) {
    dylint_linting::init_config(session);
    store.register_lints(&ResolvedRules::lint_vec());
    early_return_rule::register(store);
    item_ordering_rule::register(store);
    message_case_rule::register(store);
    path_anchoring_rule::register(store);
    store.register_late_lint_pass(Box::new(|_| Box::new(ResolvedRules::default())));
}

#[derive(Default)]
struct ResolvedRules<'tcx> {
    modules: HashMap<LocalModId, References<'tcx>>,
}

rustc_lint::impl_lint_pass!(ResolvedRules<'_> => [RSL_ITEM_QUALIFICATION, RSL_CALL_QUALIFICATION, RSL_IMPORT_ALIASING, RSL_EARLY_RETURN]);

#[derive(Default)]
struct References<'tcx> {
    items: Vec<item_qualification_rule::Candidate>,
    calls: Vec<&'tcx Path<'tcx>>,
    paths: Vec<(Ident, DefId)>,
    expanded: HashSet<String>,
}

impl<'tcx> LateLintPass<'tcx> for ResolvedRules<'tcx> {
    fn check_crate(&mut self, cx: &LateContext<'tcx>) {
        cover(cx, cx.tcx.hir_root_module(), LocalModId::new_unchecked(CRATE_DEF_ID));
    }

    fn check_mod(&mut self, cx: &LateContext<'tcx>, module: &'tcx Mod<'tcx>, id: LocalModId) {
        cover(cx, module, id);
    }

    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx Expr<'tcx>) {
        if let ExprKind::Call(callee, _) = expr.kind
            && let ExprKind::Path(QPath::Resolved(None, path)) = callee.kind
            && matches!(path.res, Res::Def(DefKind::Fn, _))
            && !path.is_global()
            && local_span(cx, path.span)
        {
            self.modules
                .entry(cx.tcx.parent_module(expr.hir_id))
                .or_default()
                .calls
                .push(path);
        }
    }

    fn check_path(&mut self, cx: &LateContext<'tcx>, path: &Path<'tcx>, id: HirId) {
        let Some(first) = path.segments.first() else { return };
        let module = cx.tcx.parent_module(id);
        let refs = self.modules.entry(module).or_default();

        if path.span.from_expansion() {
            refs.expanded.insert(first.ident.name.to_string());

            return;
        }

        if matches!(cx.tcx.hir_node(id), Node::Item(item) if matches!(item.kind, ItemKind::Use(..))) {
            return;
        }

        if let Some(def) = first.res.opt_def_id() {
            let definition = if matches!(first.res, Res::Def(DefKind::Ctor(..), _)) {
                cx.tcx.parent(def)
            } else {
                def
            };

            refs.paths.push((first.ident, definition));
        }

        if let Some(candidate) = item_qualification_rule::candidate(cx, module, path) {
            refs.items.push(candidate);
        }
    }

    fn check_crate_post(&mut self, cx: &LateContext<'tcx>) {
        for (id, mut references) in self.modules.drain() {
            let (module, _) = cx.tcx.hir_get_module(id);
            let body = module.spans.inner_span;

            let Ok(source) = cx.sess().source_map().span_to_snippet(body) else {
                continue;
            };

            // Rustc includes the closing brace in an inline module's inner span.
            let Ok(file) =
                syn::parse_file(&source).or_else(|error| source.strip_suffix('}').map_or(Err(error), syn::parse_file))
            else {
                continue;
            };

            let candidates = std::mem::take(&mut references.items);

            if candidates.is_empty()
                && references.calls.is_empty()
                && !file.items.iter().any(|item| matches!(item, syn::Item::Use(_)))
            {
                continue;
            }

            let scope = Scope::new(cx, id, &file, std::mem::take(&mut references.expanded));

            let imports = private_imports(cx, module, &file);

            let context = ModuleContext {
                placement: placement(cx, id),
                imports,
                id,
                module,
                source: &source,
                file: &file,
                scope,
                references,
            };

            if !candidates.is_empty() {
                item_qualification_rule::check(cx, &context, candidates);
            }

            call_qualification_rule::check(cx, &context);
            import_aliasing_rule::check(cx, &context);
        }
    }
}

struct Declaration {
    span: Span,
    bindings: Vec<Binding>,
}

struct Binding {
    ident: Ident,
    original: Ident,
    written: Span,
    path: String,
    parent: Option<DefId>,
    res: Res,
}

// HIR supplies the binding and namespace. Check the original declaration
// for attributes and comments which may disappear during expansion.
fn private_imports(cx: &LateContext<'_>, module: &Mod<'_>, file: &syn::File) -> Vec<Declaration> {
    let mut imports = Vec::new();
    let body = module.spans.inner_span;

    let private: HashSet<_> = file
        .items
        .iter()
        .filter_map(|item| {
            let syn::Item::Use(import) = item else { return None };

            (matches!(import.vis, syn::Visibility::Inherited)
                && import.attrs.is_empty()
                && import.leading_colon.is_none())
            .then(|| import.span().byte_range().start)
        })
        .collect();

    for &id in module.item_ids {
        let item = cx.tcx.hir_item(id);
        let ItemKind::Use(tree) = item.kind else { continue };

        if !body.contains(item.span)
            || item.span.from_expansion()
            || !private.contains(&(item.span.lo().0.saturating_sub(body.lo().0) as usize))
        {
            continue;
        }

        let mut bindings = Vec::new();

        if collect_bindings(&tree, "", None, None, &mut bindings).is_some() {
            imports.push(Declaration {
                span: item.span,
                bindings,
            });
        }
    }

    imports
}

fn collect_bindings(
    tree: &UseTree<'_>,
    prefix: &str,
    prefix_name: Option<Ident>,
    parent: Option<DefId>,
    bindings: &mut Vec<Binding>,
) -> Option<()> {
    let mut path = prefix.to_owned();

    for segment in tree.prefix.segments {
        if !path.is_empty() {
            path.push_str("::");
        }

        path.push_str(&segment.ident.to_string());
    }

    let res = tree.prefix.res;

    match tree.kind {
        UseKind::Nested { items } => {
            for (child, _, _) in items {
                collect_bindings(
                    child,
                    &path,
                    tree.prefix.segments.last().map(|seg| seg.ident),
                    res.type_ns.and_then(|r| r.opt_def_id()),
                    bindings,
                )?;
            }
        }
        UseKind::Single(ident) => {
            let (last, ancestors) = tree.prefix.segments.split_last()?;
            let parent = ancestors.last().map_or(parent, |module| module.res.opt_def_id());
            let resolution = res.type_ns.or(res.value_ns)?;

            bindings.push(Binding {
                ident,
                written: last.ident.span,
                original: if last.ident.name.as_str() == "self" {
                    prefix_name?
                } else {
                    last.ident
                },
                path,
                parent,
                res: resolution,
            });
        }
        UseKind::Glob => return None,
    }

    Some(())
}

struct ModuleContext<'a, 'tcx> {
    placement: String,
    imports: Vec<Declaration>,
    id: LocalModId,
    module: &'tcx Mod<'tcx>,
    source: &'a str,
    file: &'a syn::File,
    scope: Scope,
    references: References<'tcx>,
}

impl ModuleContext<'_, '_> {
    fn offset(&self, span: Span) -> Option<usize> {
        let body = self.module.spans.inner_span;

        body.contains(span)
            .then(|| span.lo().0.saturating_sub(body.lo().0) as usize)
    }
}

// Rustc deduplicates identical diagnostics. Identify the out-of-line
// module that owns the file so inline modules share the same placement.
fn placement(cx: &LateContext<'_>, mut id: LocalModId) -> String {
    while !id.is_top_level_module() {
        let (module, declaration) = cx.tcx.hir_get_module(id);

        if !declaration.contains(module.spans.inner_span) {
            break;
        }

        id = cx.tcx.parent_module_from_def_id(id.to_local_def_id());
    }

    format!("rsl module {}", id.to_local_def_id().local_def_index.as_u32())
}

fn cover(cx: &LateContext<'_>, module: &Mod<'_>, id: LocalModId) {
    let span = module.spans.inner_span;

    if !local_span(cx, span) {
        return;
    }

    let placement = placement(cx, id);

    for lint in ResolvedRules::lint_vec() {
        cx.emit_span_lint(
            lint,
            span,
            DiagDecorator(|diag| {
                diag.primary_message("rsl source coverage");
                diag.note(placement.clone());
            }),
        );
    }
}

fn suggest(
    cx: &LateContext<'_>,
    context: &ModuleContext<'_, '_>,
    lint: &'static Lint,
    message: String,
    edits: Vec<(Span, String)>,
) {
    let Some(&(primary, _)) = edits.first() else { return };

    cx.emit_span_lint(
        lint,
        primary,
        DiagDecorator(move |diag| {
            diag.primary_message(message);
            diag.note(context.placement.clone());

            diag.multipart_suggestion(
                "Update the import and its references",
                edits,
                Applicability::MachineApplicable,
            );
        }),
    );
}

fn local_span(cx: &impl LintContext, span: Span) -> bool {
    if span.is_dummy() || span.from_expansion() {
        return false;
    }

    let map = cx.sess().source_map();
    let file = map.span_to_filename(span);

    file.is_real() && map.filename_for_diagnostics(&file).to_string() == file.prefer_local_unconditionally().to_string()
}

fn import_insertion(cx: &LateContext<'_>, module: &Mod<'_>, file: &syn::File, source: &str) -> Option<Span> {
    let body = module.spans.inner_span;

    // Keep leading extern crates ahead of imports, as required by item-ordering.
    let insertion = if let Some(item) = file
        .items
        .iter()
        .take_while(|item| matches!(item, syn::Item::ExternCrate(_)))
        .last()
    {
        let end = item.span().byte_range().end;
        let line = source.get(end..)?.split_inclusive('\n').next()?;

        let offset = if line.trim().is_empty() || line.trim_start().starts_with("//") {
            end.checked_add(line.len())?
        } else {
            end
        };

        let pos = BytePos(body.lo().0.checked_add(u32::try_from(offset).ok()?)?);

        body.with_lo(pos).shrink_to_lo()
    } else {
        module.spans.inject_use_span.shrink_to_lo()
    };

    // Rustc considers an empty insertion span at byte zero dummy, so validate the body.
    (local_span(cx, body) && body.contains(insertion) && !insertion.from_expansion()).then_some(insertion)
}
