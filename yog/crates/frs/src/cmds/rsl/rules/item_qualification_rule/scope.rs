use std::collections::HashMap;
use std::collections::HashSet;
use std::mem;
use std::ops::Range;

use rustc_hir::ItemKind;
use rustc_hir::Mod;
use rustc_hir::PathSegment;
use rustc_hir::def::DefKind;
use rustc_hir::def::Res;
use rustc_lint::LateContext;
use rustc_lint::LintContext;
use rustc_span::def_id::DefId;
use rustc_span::def_id::LocalModId;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit;
use syn::visit::Visit;

pub fn protected(name: &str) -> bool {
    matches!(
        name,
        "AsMut"
            | "AsRef"
            | "AsyncFn"
            | "AsyncFnMut"
            | "AsyncFnOnce"
            | "Box"
            | "Clone"
            | "Copy"
            | "Default"
            | "DoubleEndedIterator"
            | "Drop"
            | "Eq"
            | "Err"
            | "Error"
            | "ExactSizeIterator"
            | "Extend"
            | "Fn"
            | "FnMut"
            | "FnOnce"
            | "From"
            | "FromIterator"
            | "Future"
            | "Into"
            | "IntoFuture"
            | "IntoIterator"
            | "Iterator"
            | "None"
            | "Ok"
            | "Option"
            | "Ord"
            | "PartialEq"
            | "PartialOrd"
            | "Result"
            | "Send"
            | "Sized"
            | "Some"
            | "String"
            | "Sync"
            | "ToOwned"
            | "ToString"
            | "TryFrom"
            | "TryInto"
            | "Unpin"
            | "Vec"
    )
}

#[derive(Default)]
struct LocalScope {
    range: Range<usize>,
    bindings: HashSet<String>,
    opaque: bool,
}

impl LocalScope {
    fn blocks(&self, name: &str, root: &str) -> bool {
        self.opaque || self.bindings.contains(name) || self.bindings.contains(root)
    }
}

#[derive(Default)]
pub struct Scope {
    current: LocalScope,
    modules: HashSet<String>,
    generated: HashSet<String>,
    references: HashSet<String>,
    uses: HashMap<String, usize>,
    imports: HashSet<String>,
    resolved: HashMap<DefId, Vec<String>>,
    has_glob: bool,
    uninspected_child: bool,
    child_names: HashSet<String>,
    locals: Vec<LocalScope>,
    type_params: Vec<String>,
    conditional: bool,
    conditional_items: Vec<Range<usize>>,
    macro_arguments: Vec<Range<usize>>,
}

impl Scope {
    pub fn new(cx: &LateContext<'_>, module: LocalModId, file: &syn::File, references: HashSet<String>) -> Self {
        let mut scope = Self {
            references,
            ..Self::default()
        };

        let mut conditional_imports = false;

        for item in &file.items {
            scope.conditional = false;

            if let syn::Item::Use(item) = item
                && item.attrs.is_empty()
            {
                scope.imports(None, &item.tree);
            } else if let syn::Item::ExternCrate(item) = item
                && item.attrs.is_empty()
            {
                let name = item.rename.as_ref().map_or(&item.ident, |(_, alias)| alias);
                scope.modules.insert(name.unraw().to_string());
            } else if let syn::Item::Mod(child) = item {
                let name = child.ident.unraw().to_string();

                if child.attrs.is_empty() && child.content.is_some() {
                    scope.modules.insert(name);
                } else {
                    scope.current.bindings.insert(name);
                }

                let (parent, _) = cx.tcx.hir_get_module(module);

                if !scope.inspect_child(cx, Some(parent), child) {
                    scope.uninspected_child = true;
                }
            } else if let syn::Item::Macro(mac) = item
                && mac.attrs.is_empty()
            {
                // Active item expansions contribute bindings through the resolver below.
                scope.visit_macro(&mac.mac);
            } else {
                scope.visit_item(item);
            }

            if scope.conditional {
                conditional_imports |= matches!(item, syn::Item::Use(_));
                scope.conditional_items.push(item.span().byte_range());
            }
        }

        scope.resolve(cx, module, conditional_imports);

        scope
    }

    fn resolve(&mut self, cx: &LateContext<'_>, module: LocalModId, conditional_imports: bool) {
        let id = module.to_local_def_id();

        if let Some(ambiguous) = cx.tcx.resolutions(()).ambig_module_children.get(&id) {
            self.current
                .bindings
                .extend(ambiguous.iter().map(|child| child.main.ident.name.to_string()));
        }

        for child in cx.tcx.module_children_local(id) {
            let name = child.ident.name.as_str();

            if name == "_"
                || child.ident.span.from_expansion()
                || child
                    .reexport_chain
                    .first()
                    .and_then(|export| export.id())
                    .is_some_and(|id| cx.tcx.def_span(id).from_expansion())
            {
                self.generated.insert(name.to_owned());
            } else if !child.reexport_chain.is_empty()
                && (self.imports.contains(name) || self.has_glob)
                && let Some(definition) = child.res.opt_def_id()
            {
                self.imports.insert(name.to_owned());

                // A conditional module alias can change the meaning of other imports.
                if conditional_imports
                    || child
                        .reexport_chain
                        .iter()
                        .filter_map(|export| export.id())
                        .any(|export| conditional_export(cx, module, export))
                {
                    continue;
                }

                self.resolved.entry(definition).or_default().push(name.to_owned());
            }
        }
    }

    fn inspect_child(&mut self, cx: &LateContext<'_>, parent: Option<&Mod<'_>>, child: &syn::ItemMod) -> bool {
        if child.content.is_none()
            && child
                .attrs
                .iter()
                .any(|attr| attr.path().is_ident("cfg_attr") || attr.path().is_ident("cfg"))
        {
            return false;
        }

        let module = parent.and_then(|parent| {
            parent.item_ids.iter().find_map(|&id| {
                if let ItemKind::Mod(name, module) = cx.tcx.hir_item(id).kind
                    && child.ident.unraw() == name.name.as_str()
                {
                    Some(module)
                } else {
                    None
                }
            })
        });

        // Keep inactive inline modules visible. For separate files only follow
        // rustc's chosen source, including #[path] overrides.
        let file;

        let items = if let Some((_, items)) = &child.content {
            items
        } else {
            let Some(module) = module else { return false };

            let Ok(source) = cx.sess().source_map().span_to_snippet(module.spans.inner_span) else {
                return false;
            };

            let Ok(parsed) = syn::parse_file(&source) else {
                return false;
            };

            file = parsed;

            &file.items
        };

        let mut uses = ChildUses::default();

        for item in items {
            if let syn::Item::Mod(nested) = item {
                if !self.inspect_child(cx, module, nested) {
                    return false;
                }
            } else {
                uses.visit_item(item);
            }
        }

        if uses.glob {
            self.references.extend(uses.names.iter().cloned());
        }

        if uses.glob || uses.names.contains("super") || uses.names.contains("crate") {
            self.child_names.extend(uses.names);
        }

        true
    }

    fn record_type_params(&mut self, signature: &syn::Signature) {
        self.type_params.extend(
            signature
                .generics
                .type_params()
                .map(|param| param.ident.unraw().to_string()),
        );
    }

    fn local(&mut self, range: Range<usize>, visit: impl FnOnce(&mut Self)) {
        let outer = mem::take(&mut self.current);
        let params = self.type_params.len();
        visit(self);
        self.type_params.truncate(params);

        let mut local = mem::replace(&mut self.current, outer);

        if local.opaque || !local.bindings.is_empty() {
            local.range = range;
            self.locals.push(local);
        }
    }

    pub fn needs_import(&self, name: &str) -> bool {
        !self.imports.contains(name)
    }

    fn record_use(&mut self, name: String) {
        let count = self.uses.entry(name.clone()).or_default();
        *count = count.saturating_add(1);
        self.references.insert(name);
    }

    fn record_opaque(&mut self, tokens: &proc_macro2::TokenStream) {
        for word in tokens
            .to_string()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|s| !s.is_empty())
        {
            let count = self.uses.entry(word.to_owned()).or_default();
            *count = count.saturating_add(1);
        }
    }

    pub fn uses(&self, name: &str) -> usize {
        self.uses.get(name).copied().unwrap_or_default()
    }

    pub fn child_may_use(&self, name: &str) -> bool {
        self.uninspected_child || self.child_names.contains(name)
    }

    pub fn local_shadows(&self, name: &str, offset: usize) -> bool {
        self.locals
            .iter()
            .any(|local| local.range.contains(&offset) && (local.opaque || local.bindings.contains(name)))
    }

    pub fn can_rename(&self, alias: &str, name: &str) -> bool {
        !self.child_may_use(alias)
            && !self.child_names.contains(name)
            && self.needs_import(name)
            && self.uses(name) == 0
            && self.can_shorten(name, name, 0)
    }

    pub fn imported_names(&self, definition: DefId) -> &[String] {
        self.resolved.get(&definition).map_or(&[], Vec::as_slice)
    }

    pub fn can_reference(&self, name: &str, root: &str, offset: usize) -> bool {
        !self.generated.contains(name)
            && !self.current.blocks(name, root)
            && !self
                .locals
                .iter()
                .any(|local| local.range.contains(&offset) && local.blocks(name, root))
    }

    pub fn can_shorten(&self, name: &str, path: &str, offset: usize) -> bool {
        let root = path.split("::").next().unwrap_or(path);

        root != "self"
            && !self.modules.contains(name)
            && self.can_reference(name, root, offset)
            && (self.imports.contains(name) || (!self.uninspected_child && !self.references.contains(name)))
    }

    pub fn relative_import<'a>(&self, path: &'a str) -> Option<&'a str> {
        let relative = path.strip_prefix("self::")?;
        let (root, _) = relative.split_once("::")?;

        self.modules.contains(root).then_some(relative)
    }

    pub fn is_conditional(&self, offset: usize) -> bool {
        self.conditional_items.iter().any(|range| range.contains(&offset))
    }

    pub fn in_macro(&self, offset: usize) -> bool {
        self.macro_arguments.iter().any(|range| range.contains(&offset))
    }

    fn imports(&mut self, parent: Option<&syn::Ident>, tree: &syn::UseTree) {
        match tree {
            syn::UseTree::Path(path) => {
                if parent.is_none() {
                    let name = path.ident.unraw().to_string();
                    self.record_use(name);
                }

                self.imports(Some(&path.ident), &path.tree);
            }
            syn::UseTree::Name(name) if name.ident == "self" => {
                if let Some(parent) = parent {
                    self.bind_import(parent);
                }
            }
            syn::UseTree::Name(name) => self.bind_import(&name.ident),
            syn::UseTree::Rename(rename) => self.bind_import(&rename.rename),
            syn::UseTree::Group(group) => {
                for tree in &group.items {
                    self.imports(parent, tree);
                }
            }
            syn::UseTree::Glob(_) => self.has_glob = true,
        }
    }

    fn bind_import(&mut self, ident: &syn::Ident) {
        if ident == "_" {
            return;
        }

        let name = ident.unraw().to_string();

        // Reserve raw aliases because rustc's symbol omits the r# prefix.
        if !self.imports.insert(name.clone()) || ident != &name {
            self.current.bindings.insert(name);
        }
    }
}

pub fn conditional_path(cx: &LateContext<'_>, module: LocalModId, segments: &[PathSegment<'_>]) -> bool {
    segments.array_windows().any(|[parent, item]| {
        let Res::Def(DefKind::Mod, id) = parent.res else {
            return false;
        };

        let children = id.as_local().map_or_else(
            || cx.tcx.module_children(id),
            |local| cx.tcx.module_children_local(local),
        );

        children
            .iter()
            .filter(|child| child.ident.name == item.ident.name)
            .flat_map(|child| &child.reexport_chain)
            .filter_map(|export| export.id())
            .any(|export| conditional_export(cx, module, export))
    })
}

fn conditional_export(cx: &LateContext<'_>, module: LocalModId, mut export: DefId) -> bool {
    // Stop at the crate root or a common ancestor. Its attributes apply to
    // the whole crate or to both the use site and the export.
    while !export.is_crate_root() && !cx.tcx.is_descendant_of(module.to_local_def_id(), export) {
        if rustc_attr_ir::find_attr!(cx.tcx, export, CfgTrace(..) | CfgAttrTrace(..)) {
            return true;
        }

        export = cx.tcx.parent(export);
    }

    false
}

impl<'ast> Visit<'ast> for Scope {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.visit_ident(&item.sig.ident);

        self.local(item.span().byte_range(), |scope| {
            scope.record_type_params(&item.sig);
            visit::visit_item_fn(scope, item);
        });
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.local(item.span().byte_range(), |scope| {
            scope.record_type_params(&item.sig);
            visit::visit_impl_item_fn(scope, item);
        });
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.local(block.span().byte_range(), |scope| visit::visit_block(scope, block));
    }

    fn visit_type_path(&mut self, path: &'ast syn::TypePath) {
        if path.qself.is_none()
            && let Some(name) = path.path.get_ident()
            && self.type_params.contains(&name.unraw().to_string())
        {
            return;
        }

        visit::visit_type_path(self, path);
    }

    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        // A newly imported constant could turn a binding into a constant pattern.
        self.references.insert(pat.ident.unraw().to_string());
        visit::visit_pat_ident(self, pat);
    }

    fn visit_stmt_macro(&mut self, stmt: &'ast syn::StmtMacro) {
        self.current.opaque = true;
        visit::visit_stmt_macro(self, stmt);
    }

    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        self.conditional |= attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr");

        if let syn::Meta::List(list) = &attribute.meta {
            self.record_opaque(&list.tokens);
        }

        visit::visit_attribute(self, attribute);
    }

    fn visit_ident(&mut self, ident: &'ast syn::Ident) {
        self.current.bindings.insert(ident.unraw().to_string());
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if path.leading_colon.is_none()
            && let Some(segment) = path.segments.first()
        {
            let name = segment.ident.unraw().to_string();
            self.record_use(name);
        }

        for segment in &path.segments {
            self.visit_path_arguments(&segment.arguments);
        }
    }

    fn visit_use_glob(&mut self, _: &'ast syn::UseGlob) {
        self.current.opaque = true;
    }

    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        self.current.opaque = true;
        visit::visit_item_macro(self, item);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.record_opaque(&mac.tokens);
        let delimiter = mac.delimiter.span();

        self.macro_arguments
            .push(delimiter.open().byte_range().start..delimiter.close().byte_range().end);

        visit::visit_macro(self, mac);
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        self.uninspected_child |= module.content.is_none();
        visit::visit_item_mod(self, module);
    }
}

#[derive(Default)]
struct ChildUses {
    glob: bool,
    names: HashSet<String>,
}

impl<'ast> Visit<'ast> for ChildUses {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        // Only the root of a qualified path can come from the parent scope.
        if let Some(first) = path.segments.first()
            && !matches!(first.ident.to_string().as_str(), "super" | "crate" | "self")
        {
            self.visit_ident(&first.ident);

            for segment in &path.segments {
                self.visit_path_arguments(&segment.arguments);
            }
        } else {
            visit::visit_path(self, path);
        }
    }

    fn visit_use_glob(&mut self, _: &'ast syn::UseGlob) {
        self.glob = true;
    }

    fn visit_ident(&mut self, ident: &'ast syn::Ident) {
        self.names.insert(ident.unraw().to_string());
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.names.extend(
            mac.tokens
                .to_string()
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .map(str::to_owned),
        );
    }
}
