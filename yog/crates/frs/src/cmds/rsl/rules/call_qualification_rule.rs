use std::collections::BTreeMap;
use std::collections::HashSet;

use rustc_hir::ItemKind;
use rustc_hir::Node;
use rustc_hir::Path;
use rustc_hir::UseKind;
use rustc_hir::def::DefKind;
use rustc_hir::def::Res;
use rustc_lint::LateContext;
use rustc_lint::LintContext;
use rustc_span::Span;
use rustc_span::def_id::DefId;

use crate::Binding;
use crate::ModuleContext;
use crate::import_insertion;
use crate::scope::conditional_path;
use crate::suggest;

rustc_lint::declare_lint! {
    pub RSL_CALL_QUALIFICATION,
    Warn,
    "qualify calls through their resolved module",
}

pub fn check(cx: &LateContext<'_>, context: &ModuleContext<'_, '_>) {
    let mut imports = BTreeMap::new();
    let mut edits = Vec::new();

    for call in &context.references.calls {
        let Some(rewrite) = rewrite(cx, context, call) else {
            continue;
        };

        if let Some((name, path)) = rewrite.import
            && let Some(previous) = imports.insert(name, path.clone())
            && previous != path
        {
            // Different modules need the same short name.
            return;
        }

        edits.push((rewrite.span, rewrite.replacement));
    }

    if imported_calls(cx, context, &mut imports, &mut edits).is_none() {
        return;
    }

    if edits.is_empty() {
        return;
    }

    if !imports.is_empty() {
        let Some(insertion) = import_insertion(cx, context.module, context.file, context.source) else {
            return;
        };

        let declarations: String = imports
            .values()
            .flat_map(|path| ["use ", path.as_str(), ";\n"])
            .collect();

        if let Some((_, replacement)) = edits.iter_mut().find(|(span, _)| span.lo() == insertion.lo()) {
            replacement.insert_str(0, &declarations);
        } else {
            edits.push((insertion, declarations));
        }
    }

    suggest(
        cx,
        context,
        RSL_CALL_QUALIFICATION,
        "Qualify function calls through their modules".to_owned(),
        edits,
    );
}

struct Rewrite {
    span: Span,
    replacement: String,
    import: Option<(String, String)>,
}

fn rewrite(cx: &LateContext<'_>, context: &ModuleContext<'_, '_>, call: &Path<'_>) -> Option<Rewrite> {
    let (function, prefix) = call.segments.split_last()?;
    let first = call.segments.first()?;
    let span = first.ident.span.to(function.ident.span);
    let offset = context.offset(span)?;
    let scope = &context.scope;

    if scope.in_macro(offset) || scope.is_conditional(offset) || conditional_path(cx, context.id, call.segments) {
        return None;
    }

    if !prefix.is_empty()
        && let Some(id) = call.res.opt_def_id()
        && cx.tcx.parent(id) == context.id.to_def_id()
    {
        let local = function.ident.name.as_str();
        let text = cx.sess().source_map().span_to_snippet(span).ok()?;

        if cx.tcx.item_name(id) != function.ident.name
            || scope.local_shadows(local, offset)
            || text.contains("/*")
            || text.contains("//")
        {
            return None;
        }

        return Some(Rewrite {
            span,
            replacement: function.ident.to_string(),
            import: None,
        });
    }

    if prefix.len() == 1 {
        return None;
    }

    let (segments, module) = if prefix.is_empty() {
        glob_module(cx, context, call)?
    } else {
        let Res::Def(DefKind::Mod, module) = prefix.last()?.res else {
            return None;
        };

        (prefix, module)
    };

    let name = segments.last()?.ident.to_string();

    let path = segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect::<Vec<_>>()
        .join("::");

    let written = cx.sess().source_map().span_to_snippet(span).ok()?;

    let expected = if prefix.is_empty() {
        function.ident.to_string()
    } else {
        format!("{path}::{}", function.ident)
    };

    if written != expected || matches!(name.as_str(), "self" | "super" | "crate") {
        return None;
    }

    // A single-segment glob prefix already names a module in this scope.
    if segments.len() == 1 {
        return scope.can_reference(&name, &name, offset).then(|| Rewrite {
            span,
            replacement: format!("{name}::{}", function.ident),
            import: None,
        });
    }

    let imported = scope.imported_names(module);

    let binding = match imported {
        [] if scope.needs_import(&name) => name,
        [only] => only.clone(),
        _ => return None,
    };

    let replacement = format!("{binding}::{}", function.ident);

    if replacement == written || !scope.can_shorten(&binding, &path, offset) {
        return None;
    }

    let import = scope.needs_import(&binding).then_some((binding, path));

    Some(Rewrite {
        span,
        replacement,
        import,
    })
}

// Select the actual glob that supplied this function, including re-exports.
// Keep the glob only when a non-function reference still needs it.
fn glob_module<'tcx>(
    cx: &LateContext<'tcx>,
    context: &ModuleContext<'_, '_>,
    call: &Path<'_>,
) -> Option<(&'tcx [rustc_hir::PathSegment<'tcx>], DefId)> {
    let function = call.segments.first()?.ident.name;
    let definition = call.res.opt_def_id()?;
    let children = cx.tcx.module_children_local(context.id.to_local_def_id());

    let binding = children
        .iter()
        .find(|child| child.ident.name == function && child.res.opt_def_id() == Some(definition))?;

    let import = binding.reexport_chain.first()?.id()?;

    let Node::Item(item) = cx.tcx.hir_node_by_def_id(import.as_local()?) else {
        return None;
    };

    let ItemKind::Use(tree) = item.kind else { return None };

    if !matches!(tree.kind, UseKind::Glob)
        || !context
            .scope
            .imported_names(definition)
            .iter()
            .any(|name| name == function.as_str())
        || !children.iter().any(|child| {
            child.reexport_chain.first().and_then(|export| export.id()) == Some(import)
                && !matches!(child.res, Res::Def(DefKind::Fn, _))
                && context
                    .references
                    .paths
                    .iter()
                    .any(|(ident, def)| ident.name == child.ident.name && Some(*def) == child.res.opt_def_id())
        })
    {
        return None;
    }

    let Res::Def(DefKind::Mod, module) = tree.prefix.res.type_ns? else {
        return None;
    };

    Some((tree.prefix.segments, module))
}

// Resolve each bare call through rustc, then edit its original use tree. A
// single declaration can supply multiple calls and unrelated imports.
fn imported_calls(
    cx: &LateContext<'_>,
    context: &ModuleContext<'_, '_>,
    imports: &mut BTreeMap<String, String>,
    edits: &mut Vec<(Span, String)>,
) -> Option<()> {
    for declaration in &context.imports {
        let text = cx.sess().source_map().span_to_snippet(declaration.span).ok()?;

        if text.contains("//")
            || text.contains("/*")
            || text.contains("r#")
            || declaration.bindings.iter().any(|b| b.path.ends_with("::self"))
        {
            continue;
        }

        let mut removed = HashSet::new();

        for leaf in &declaration.bindings {
            let Some(group) = direct_calls(cx, context, leaf) else {
                continue;
            };

            if let Some((qualifier, module)) = group.import
                && let Some(previous) = imports.insert(qualifier, module.clone())
                && previous != module
            {
                return None;
            }

            edits.extend(group.calls.into_iter().map(|span| (span, group.replacement.clone())));

            removed.insert(leaf.ident.name);
        }

        if !removed.is_empty() {
            let remaining = declaration
                .bindings
                .iter()
                .filter(|leaf| !removed.contains(&leaf.ident.name))
                .map(|leaf| {
                    let path = &leaf.path;

                    if leaf.ident.name == leaf.original.name {
                        format!("use {path};")
                    } else {
                        format!("use {path} as {};", leaf.ident)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");

            edits.push((declaration.span, remaining));
        }
    }

    Some(())
}

struct DirectCalls {
    calls: Vec<Span>,
    replacement: String,
    import: Option<(String, String)>,
}

fn direct_calls(cx: &LateContext<'_>, context: &ModuleContext<'_, '_>, leaf: &Binding) -> Option<DirectCalls> {
    let Res::Def(DefKind::Fn, definition) = leaf.res else {
        return None;
    };

    let binding = leaf.ident.name.as_str();

    let (module, function) = leaf.path.rsplit_once("::")?;

    if context.scope.child_may_use(binding)
        || !context
            .scope
            .imported_names(definition)
            .iter()
            .any(|name| name == binding)
    {
        return None;
    }

    let calls: Vec<_> = context
        .references
        .calls
        .iter()
        .filter_map(|call| {
            let [segment] = call.segments else { return None };

            (segment.ident.name == leaf.ident.name && call.res == leaf.res).then_some(segment.ident.span)
        })
        .collect();

    if calls.is_empty() || context.scope.uses(binding) != calls.len() {
        return None;
    }

    let name = module.rsplit("::").next()?;
    let parent = leaf.parent;

    let owner = cx.tcx.parent(definition);

    let local = owner.is_local()
        && !owner.is_crate_root()
        && cx.tcx.parent(owner) == context.id.to_def_id()
        && cx.tcx.item_name(owner).as_str() == name
        && cx.tcx.item_name(definition).as_str() == function;

    let (qualifier, add) = if !module.contains("::") {
        (module, false)
    } else if local || module.starts_with("self::") && module.matches("::").count() == 1 {
        (name, false)
    } else {
        match parent.map_or(&[][..], |id| context.scope.imported_names(id)) {
            [] if context.scope.needs_import(name) => (name, true),
            [only] => (only.as_str(), false),
            _ => return None,
        }
    };

    if qualifier == "self" || qualifier == binding {
        return None;
    }

    if calls.iter().any(|&span| {
        let Some(offset) = context.offset(span) else {
            return true;
        };

        let root = module.split("::").next().unwrap_or(module);

        context.scope.is_conditional(offset)
            || context.scope.in_macro(offset)
            || !context.scope.can_reference(qualifier, root, offset)
            || (add && !context.scope.can_shorten(qualifier, module, offset))
            || cx.sess().source_map().span_to_snippet(span).ok().as_deref() != Some(binding)
    }) {
        return None;
    }

    Some(DirectCalls {
        calls,
        replacement: format!("{qualifier}::{function}"),
        import: add.then(|| (qualifier.to_owned(), module.to_owned())),
    })
}
