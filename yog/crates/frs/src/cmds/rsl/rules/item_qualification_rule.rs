use std::collections::BTreeMap;
use std::collections::HashMap;

use rustc_errors::Applicability;
use rustc_errors::DiagDecorator;
use rustc_hir::Path;
use rustc_hir::def::CtorOf;
use rustc_hir::def::DefKind;
use rustc_hir::def::Res;
use rustc_lint::LateContext;
use rustc_lint::LintContext;
use rustc_span::Span;
use rustc_span::Symbol;
use rustc_span::def_id::DefId;
use rustc_span::def_id::LocalModId;

use crate::ModuleContext;
use crate::import_insertion;
use crate::local_span;
use crate::scope;

rustc_lint::declare_lint! {
    pub RSL_ITEM_QUALIFICATION,
    Warn,
    "shorten qualified item paths when the imported name is unambiguous",
}

pub struct Candidate {
    span: Span,
    definition: DefId,
    import: String,
    name: String,
    commented: bool,
    conditional_source: bool,
    reuse_only: bool,
}

pub fn candidate(cx: &LateContext<'_>, module: LocalModId, path: &Path<'_>) -> Option<Candidate> {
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

pub fn check(cx: &LateContext<'_>, context: &ModuleContext<'_, '_>, mut candidates: Vec<Candidate>) {
    let scope = &context.scope;
    let module = context.module;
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
                    diag.note(context.placement.clone());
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
        let Some(insertion) = import_insertion(cx, module, context.file, context.source) else {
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
            diag.note(context.placement.clone());

            diag.multipart_suggestion(
                "Import the items and use their short names",
                edits,
                Applicability::MachineApplicable,
            );
        }),
    );
}
