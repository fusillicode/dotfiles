use rustc_hir::def::DefKind;
use rustc_hir::def::Res;
use rustc_lint::LateContext;
use rustc_span::Span;

use crate::ModuleContext;
use crate::scope;
use crate::suggest;

rustc_lint::declare_lint! {
    pub RSL_IMPORT_ALIASING,
    Warn,
    "remove unnecessary aliases of resolved imports",
}

pub fn check(cx: &LateContext<'_>, context: &ModuleContext<'_, '_>) {
    for binding in context.imports.iter().flat_map(|decl| &decl.bindings) {
        let alias = binding.ident.name.as_str();
        let name = binding.original.name.as_str();

        if name != alias
            && let Some(edits) = replacements(context, binding, alias, name)
        {
            let message = format!("Replace alias `{alias}` with `{name}`");
            suggest(cx, context, RSL_IMPORT_ALIASING, message, edits);
        }
    }
}

fn replacements(
    context: &ModuleContext<'_, '_>,
    binding: &crate::Binding,
    alias: &str,
    name: &str,
) -> Option<Vec<(Span, String)>> {
    let source = context.source;
    let definition = binding.res.opt_def_id()?;

    if alias == "_"
        || matches!(name, "crate" | "self" | "super")
        || (scope::protected(name) && !matches!(binding.res, Res::Def(DefKind::Variant, _)))
        || !context.scope.can_rename(alias, name)
        || context
            .imports
            .iter()
            .flat_map(|decl| &decl.bindings)
            .any(|other| other.ident != binding.ident && other.original.name == binding.original.name)
        || !context
            .scope
            .imported_names(definition)
            .iter()
            .any(|imported| imported == alias)
    {
        return None;
    }

    let suffix = binding.written.shrink_to_hi().to(binding.ident.span);
    let start = context.offset(suffix)?;
    let end = context.offset(suffix.shrink_to_hi())?;

    if source.get(start..end)?.trim() != format!("as {alias}") {
        return None;
    }

    let mut edits = vec![(suffix, String::new())];

    for (ident, def) in &context.references.paths {
        if *def == definition && ident.name.as_str() == alias {
            let offset = context.offset(ident.span)?;

            if !context.scope.can_reference(name, name, offset)
                || context.scope.in_macro(offset)
                || context.scope.is_conditional(offset)
                || !source.get(offset..)?.starts_with(alias)
            {
                return None;
            }

            edits.push((ident.span, name.to_owned()));
        }
    }

    // Reject any unaccounted occurrence rather than guessing what a macro,
    // a shadowed name or an inactive branch refers to.
    (edits.len() > 1 && context.scope.uses(alias) == edits.len().saturating_sub(1)).then_some(edits)
}
