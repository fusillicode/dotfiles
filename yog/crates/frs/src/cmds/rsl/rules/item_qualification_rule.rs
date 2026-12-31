use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use rustc_errors::Applicability;
use rustc_errors::DiagDecorator;
use rustc_hir::HirId;
use rustc_hir::ItemKind;
use rustc_hir::Mod;
use rustc_hir::Node;
use rustc_hir::Path;
use rustc_hir::def::CtorOf;
use rustc_hir::def::DefKind;
use rustc_hir::def::Res;
use rustc_lint::LateContext;
use rustc_lint::LateLintPass;
use rustc_lint::LintContext;
use rustc_lint::LintStore;
use rustc_span::BytePos;
use rustc_span::Span;
use rustc_span::Symbol;
use rustc_span::def_id::DefId;
use rustc_span::def_id::LocalModId;
use syn::spanned::Spanned;

#[path = "item_qualification_rule/scope.rs"]
mod scope;

rustc_lint::declare_lint! {
    pub RSL_ITEM_QUALIFICATION,
    Warn,
    "shorten qualified item paths when the imported name is unambiguous",
}

pub fn register(store: &mut LintStore) {
    store.register_lints(&[RSL_ITEM_QUALIFICATION]);
    store.register_late_lint_pass(Box::new(|_| Box::new(RslItemQualification::default())));
}

#[derive(Default)]
struct RslItemQualification {
    candidates: HashMap<LocalModId, Vec<Candidate>>,
    expanded_references: HashMap<LocalModId, HashSet<String>>,
}

rustc_lint::impl_lint_pass!(RslItemQualification => [RSL_ITEM_QUALIFICATION]);

struct Candidate {
    span: Span,
    definition: DefId,
    import: String,
    name: String,
    commented: bool,
    conditional_source: bool,
    reuse_only: bool,
}

impl<'tcx> LateLintPass<'tcx> for RslItemQualification {
    fn check_crate(&mut self, cx: &LateContext<'tcx>) {
        coverage(cx, cx.tcx.hir_root_module().spans.inner_span);
    }

    fn check_mod(&mut self, cx: &LateContext<'tcx>, module: &'tcx Mod<'tcx>, _: LocalModId) {
        coverage(cx, module.spans.inner_span);
    }

    fn check_path(&mut self, cx: &LateContext<'tcx>, path: &Path<'tcx>, id: HirId) {
        let module = cx.tcx.parent_module(id);

        if path.span.from_expansion()
            && let Some(first) = path.segments.first()
        {
            self.expanded_references
                .entry(module)
                .or_default()
                .insert(first.ident.name.to_string());
        }

        if matches!(cx.tcx.hir_node(id), Node::Item(item) if matches!(item.kind, ItemKind::Use(..))) {
            return;
        }

        if let Some(candidate) = candidate(cx, module, path) {
            self.candidates.entry(module).or_default().push(candidate);
        }
    }

    fn check_crate_post(&mut self, cx: &LateContext<'tcx>) {
        for (module, candidates) in self.candidates.drain() {
            let references = self.expanded_references.remove(&module).unwrap_or_default();
            plan_module(cx, module, candidates, references);
        }
    }
}

fn candidate(cx: &LateContext<'_>, module: LocalModId, path: &Path<'_>) -> Option<Candidate> {
    if path.is_global() || !local_span(cx, path.span) {
        return None;
    }

    let Res::Def(kind, item) = path.res else { return None };

    let trait_member = matches!(kind, DefKind::AssocConst | DefKind::AssocFn | DefKind::AssocTy)
        && cx.tcx.def_kind(cx.tcx.parent(item)) == DefKind::Trait;

    let segments = if trait_member || matches!(kind, DefKind::Variant | DefKind::Ctor(CtorOf::Variant, _)) {
        path.segments.split_last()?.1
    } else if matches!(
        kind,
        DefKind::Struct
            | DefKind::Union
            | DefKind::Enum
            | DefKind::TyAlias
            | DefKind::Trait
            | DefKind::TraitAlias
            | DefKind::Ctor(CtorOf::Struct, _)
            | DefKind::Const
            | DefKind::Static { .. }
    ) {
        path.segments
    } else {
        return None;
    };

    let (last, prefix) = segments.split_last()?;
    let first = prefix.first()?;
    let root = first.ident.name.as_str();
    let name = last.ident.name.to_string();

    if matches!(root, "crate" | "super" | "Self")
        || !name.starts_with(char::is_uppercase)
        || scope::protected(&name)
        || prefix.iter().any(|segment| segment.args.is_some())
    {
        return None;
    }

    let span = first.ident.span.to(last.ident.span);
    let original = cx.sess().source_map().span_to_snippet(span).ok()?;

    let import = segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");

    // Expanded, desugared and qualified-self paths need not match the written tokens.
    let written = syn::parse_str::<syn::Path>(&original).ok()?;

    if written.leading_colon.is_some()
        || written
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .ne(import.split("::"))
    {
        return None;
    }

    Some(Candidate {
        span,
        definition: last.res.opt_def_id()?,
        import,
        name,
        commented: original.contains("/*") || original.contains("//"),
        conditional_source: scope::conditional_path(cx, module, segments),
        reuse_only: trait_member
            || matches!(kind, DefKind::Trait | DefKind::TraitAlias)
            || (matches!(kind, DefKind::Const | DefKind::Static { .. })
                && imports_trait(cx, prefix.last()?.res, last.ident.name)),
    })
}

// A use declaration imports both the value and type namespaces. Look up the
// written module because it can re-export the value under a different name.
fn imports_trait(cx: &LateContext<'_>, parent: Res, name: Symbol) -> bool {
    let Res::Def(DefKind::Mod, module) = parent else {
        return true;
    };

    let children = module.as_local().map_or_else(
        || cx.tcx.module_children(module),
        |local| cx.tcx.module_children_local(local),
    );

    children
        .iter()
        .any(|child| child.ident.name == name && matches!(child.res, Res::Def(DefKind::Trait | DefKind::TraitAlias, _)))
}

fn plan_module(cx: &LateContext<'_>, id: LocalModId, mut candidates: Vec<Candidate>, references: HashSet<String>) {
    let (module, _) = cx.tcx.hir_get_module(id);
    let map = cx.sess().source_map();

    let Ok(source) = map.span_to_snippet(module.spans.inner_span) else {
        return;
    };

    // Rustc includes the closing brace in an inline module's inner span.
    let file = syn::parse_file(&source).or_else(|error| source.strip_suffix('}').map_or(Err(error), syn::parse_file));

    let Ok(file) = file else { return };
    let scope = scope::Scope::new(cx, id, &file, references);
    let offset = |candidate: &Candidate| candidate.span.lo().0.saturating_sub(module.spans.inner_span.lo().0) as usize;

    candidates.retain_mut(|candidate| {
        if scope.in_macro(offset(candidate)) {
            return false;
        }

        if let Some(relative) = scope.relative_import(&candidate.import) {
            candidate.import = relative.to_owned();
        }

        match scope.imported_names(candidate.definition) {
            [] if candidate.reuse_only || !scope.needs_import(&candidate.name) => return false,
            [_, ..] if candidate.conditional_source => return false,
            [only] => candidate.name.clone_from(only),
            names @ [_, _, ..] if !names.contains(&candidate.name) => return false,
            _ => {}
        }

        scope.can_shorten(&candidate.name, &candidate.import, offset(candidate))
    });

    let mut imports = BTreeMap::new();
    let mut edits = Vec::new();

    let conditional = |candidate: &Candidate| scope.is_conditional(offset(candidate));

    candidates.sort_by_key(|candidate| (conditional(candidate), candidate.span.lo(), candidate.span.hi()));
    candidates.dedup_by_key(|candidate| candidate.span);

    let mut requested = HashMap::new();

    for candidate in &candidates {
        if scope.needs_import(&candidate.name) && !conditional(candidate) {
            requested
                .entry(candidate.name.as_str())
                .and_modify(|previous| {
                    if *previous != Some(candidate.import.as_str()) {
                        *previous = None;
                    }
                })
                .or_insert(Some(candidate.import.as_str()));
        }
    }

    for candidate in &candidates {
        let name = candidate.name.as_str();
        let import = imports.get(name);

        if requested.get(name).is_some_and(Option::is_none)
            || import.is_some_and(|&path| path != candidate.import)
            || (conditional(candidate) && scope.needs_import(name) && import.is_none())
        {
            continue;
        }

        if candidate.commented {
            cx.emit_span_lint(
                RSL_ITEM_QUALIFICATION,
                candidate.span,
                DiagDecorator(|diag| {
                    diag.primary_message("Shorten the qualified item path");
                    diag.help("Import the item and move the comment so it is preserved");
                }),
            );

            continue;
        }

        if scope.needs_import(name) {
            imports.insert(name, candidate.import.as_str());
        }

        edits.push((candidate.span, candidate.name.clone()));
    }

    let Some(&(primary, _)) = edits.first() else { return };

    if !imports.is_empty() {
        let Some(insertion) = import_insertion(cx, module, &file, &source) else {
            return;
        };

        let declarations = imports.into_values().flat_map(|path| ["use ", path, ";\n"]).collect();
        edits.push((insertion, declarations));
    }

    cx.emit_span_lint(
        RSL_ITEM_QUALIFICATION,
        primary,
        DiagDecorator(move |diag| {
            diag.primary_message("Shorten the qualified item paths");

            diag.multipart_suggestion(
                "Import the items and use their short names",
                edits,
                Applicability::MachineApplicable,
            );
        }),
    );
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

fn coverage(cx: &LateContext<'_>, span: Span) {
    if local_span(cx, span) {
        cx.emit_span_lint(
            RSL_ITEM_QUALIFICATION,
            span,
            DiagDecorator(|diag| {
                diag.primary_message("rsl source coverage");
            }),
        );
    }
}

fn local_span(cx: &LateContext<'_>, span: Span) -> bool {
    if span.is_dummy() || span.from_expansion() {
        return false;
    }

    let map = cx.sess().source_map();
    let file = map.span_to_filename(span);

    file.is_real() && map.filename_for_diagnostics(&file).to_string() == file.prefer_local_unconditionally().to_string()
}
