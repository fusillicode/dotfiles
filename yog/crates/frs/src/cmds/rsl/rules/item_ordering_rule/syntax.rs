use kw::SelfLower;
use rustc_ast::AssocItem;
use rustc_ast::AssocItemKind;
use rustc_ast::AttrKind;
use rustc_ast::AttrStyle;
use rustc_ast::Attribute;
use rustc_ast::Impl;
use rustc_ast::Item;
use rustc_ast::ItemKind;
use rustc_ast::MacCall;
use rustc_ast::MetaItemInner;
use rustc_ast::ModKind;
use rustc_ast::TyKind;
use rustc_ast::UseTree;
use rustc_ast::UseTreeKind;
use rustc_ast::Visibility;
use rustc_ast::VisibilityKind;
use rustc_ast::visit;
use rustc_ast::visit::AssocCtxt;
use rustc_ast::visit::Visitor;
use rustc_span::Span;
use rustc_span::Symbol;
use rustc_span::kw;
use rustc_span::sym;

use crate::item_ordering_rule::fn_references;
use crate::item_ordering_rule::fn_references::FnPathScope;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub enum ItemGroup {
    ExternCrate,
    Use,
    Modules,
    GlobalAsm,
    Constants,
    Aliases,
    Items,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub enum VisibilityClass {
    Public,
    Crate,
    Restricted,
    Private,
}

impl From<&Visibility> for VisibilityClass {
    fn from(visibility: &Visibility) -> Self {
        match &visibility.kind {
            VisibilityKind::Public => Self::Public,
            VisibilityKind::Restricted { path, .. } if **path == kw::Crate => Self::Crate,
            VisibilityKind::Restricted { path, .. } if **path != SelfLower => Self::Restricted,
            VisibilityKind::Restricted { .. } | VisibilityKind::Inherited => Self::Private,
        }
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub enum OrderingSection {
    LeadingItems,
    TrailingFns,
    InlineModules,
    TestsModule,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub enum MacroRole {
    Unrelated,
    Consumer,
    Source,
}

impl MacroRole {
    pub const fn must_keep_order(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Source, Self::Source | Self::Consumer) | (Self::Consumer, Self::Source)
        )
    }
}

pub enum Children {
    Module(Vec<OrderingItem>),
    Impl(Vec<OrderingItem>),
}

pub struct OrderingItem {
    pub span: Span,
    pub group: ItemGroup,
    pub visibility: Option<VisibilityClass>,
    pub fn_name: Option<Symbol>,
    pub calls: Vec<Symbol>,
    pub inline_module: Option<Symbol>,
    pub type_name: Option<Symbol>,
    pub impl_target: Option<(Symbol, bool)>,
    pub macro_role: MacroRole,
    pub children: Option<Children>,
    pub label: String,
    is_test: bool,
    cfg_test: bool,
    is_external_module: bool,
}

impl OrderingItem {
    pub fn module(item: &Item) -> Self {
        let group = match &item.kind {
            ItemKind::ExternCrate(..) => ItemGroup::ExternCrate,
            ItemKind::Use(_) => ItemGroup::Use,
            ItemKind::Mod(_, _, ModKind::Unloaded) | ItemKind::ForeignMod(_) => ItemGroup::Modules,
            ItemKind::GlobalAsm(_) => ItemGroup::GlobalAsm,
            ItemKind::MacCall(mac)
                if mac
                    .path
                    .segments
                    .last()
                    .is_some_and(|seg| seg.ident.name == sym::global_asm) =>
            {
                ItemGroup::GlobalAsm
            }
            ItemKind::Const(_) | ItemKind::Static(_) => ItemGroup::Constants,
            ItemKind::TyAlias(_) => ItemGroup::Aliases,
            ItemKind::ConstBlock(_)
            | ItemKind::Fn(_)
            | ItemKind::Mod(..)
            | ItemKind::Enum(..)
            | ItemKind::Struct(..)
            | ItemKind::Union(..)
            | ItemKind::Trait(_)
            | ItemKind::TraitAlias(_)
            | ItemKind::Impl(_)
            | ItemKind::MacCall(_)
            | ItemKind::MacroDef(..)
            | ItemKind::Delegation(_)
            | ItemKind::DelegationMac(_)
            | ItemKind::TestBinderConstraints(_) => ItemGroup::Items,
        };

        let macro_role = macro_role_for(
            &item.attrs,
            matches!(
                item.kind,
                ItemKind::MacroDef(..) | ItemKind::MacCall(_) | ItemKind::DelegationMac(_)
            ),
            |visitor| visitor.visit_item(item),
        );

        let mut data = Self::new(item.span, &item.attrs, group, macro_role);
        data.label.push_str(item.kind.descr());

        if let Some(ident) = item.kind.ident() {
            data.label.push(' ');
            data.label.push_str(ident.name.as_str());
        }

        data.visibility = match &item.kind {
            ItemKind::ConstBlock(_)
            | ItemKind::Impl(_)
            | ItemKind::ForeignMod(_)
            | ItemKind::GlobalAsm(_)
            | ItemKind::MacroDef(..)
            | ItemKind::MacCall(_)
            | ItemKind::Delegation(_)
            | ItemKind::DelegationMac(_)
            | ItemKind::TestBinderConstraints(_) => None,
            ItemKind::ExternCrate(..)
            | ItemKind::Use(_)
            | ItemKind::Static(_)
            | ItemKind::Const(_)
            | ItemKind::Fn(_)
            | ItemKind::Mod(..)
            | ItemKind::TyAlias(_)
            | ItemKind::Enum(..)
            | ItemKind::Struct(..)
            | ItemKind::Union(..)
            | ItemKind::Trait(_)
            | ItemKind::TraitAlias(_) => Some((&item.vis).into()),
        };

        data.record_module_details(item);

        data
    }

    pub const fn section(&self, in_tests: bool) -> OrderingSection {
        if self.inline_module.is_some() {
            return if self.cfg_test {
                OrderingSection::TestsModule
            } else {
                OrderingSection::InlineModules
            };
        }

        if self.fn_name.is_some() && self.is_test != in_tests {
            OrderingSection::TrailingFns
        } else {
            OrderingSection::LeadingItems
        }
    }

    pub const fn is_cfg_test(&self) -> bool {
        self.cfg_test
    }

    pub const fn group_key(&self) -> (ItemGroup, bool) {
        (self.group, self.is_external_test_module())
    }

    pub const fn is_external_test_module(&self) -> bool {
        self.is_external_module && self.cfg_test
    }

    pub const fn starts_test_module_group(&self, previous: &Self) -> bool {
        self.cfg_test
            && !previous.cfg_test
            && ((self.is_external_module && previous.is_external_module)
                || (self.inline_module.is_some() && previous.inline_module.is_some()))
    }

    pub const fn needs_macro_separator(&self, other: &Self) -> bool {
        self.is_external_module && other.is_external_module && self.macro_role.must_keep_order(other.macro_role)
    }

    pub const fn allows_visibility_order(&self) -> bool {
        !self.is_external_module && !matches!(self.group, ItemGroup::Use)
    }

    fn record_module_details(&mut self, item: &Item) {
        let opaque = item.attrs.iter().any(attribute_can_expand_item);

        match &item.kind {
            ItemKind::Fn(fun) => {
                self.fn_name = Some(fun.ident.name);
                self.calls = fn_references::collect(fun, &item.attrs, FnPathScope::Module);
            }
            ItemKind::Mod(_, name, ModKind::Loaded(items, ..)) => {
                self.inline_module = Some(name.name);

                if !opaque {
                    self.children = Some(Children::Module(items.iter().map(|item| Self::module(item)).collect()));
                }
            }
            ItemKind::Mod(_, _, ModKind::Unloaded) => {
                self.is_external_module = true;
            }
            ItemKind::Enum(name, ..) | ItemKind::Struct(name, ..) | ItemKind::Union(name, ..) => {
                self.type_name = Some(name.name);
            }
            ItemKind::Impl(block) => {
                self.record_impl(block, opaque);
            }
            ItemKind::ExternCrate(..)
            | ItemKind::Use(_)
            | ItemKind::Static(_)
            | ItemKind::Const(_)
            | ItemKind::ConstBlock(_)
            | ItemKind::ForeignMod(_)
            | ItemKind::GlobalAsm(_)
            | ItemKind::TyAlias(_)
            | ItemKind::Trait(_)
            | ItemKind::TraitAlias(_)
            | ItemKind::MacCall(_)
            | ItemKind::MacroDef(..)
            | ItemKind::Delegation(_)
            | ItemKind::DelegationMac(_)
            | ItemKind::TestBinderConstraints(_) => {}
        }
    }

    fn record_impl(&mut self, block: &Impl, opaque: bool) {
        let trait_impl = block.of_trait.is_some();

        if let TyKind::Path(None, path) = &block.self_ty.kind
            && let [segment] = path.segments.as_slice()
        {
            self.impl_target = Some((segment.ident.name, trait_impl));
        }

        for method in &block.items {
            if let AssocItemKind::Fn(fun) = &method.kind {
                self.calls
                    .extend(fn_references::collect(fun, &method.attrs, FnPathScope::Module));
            }
        }

        if !trait_impl && !opaque {
            self.children = Some(Children::Impl(
                block.items.iter().map(|item| Self::associated(item)).collect(),
            ));
        }
    }

    fn associated(item: &AssocItem) -> Self {
        let macro_role = macro_role_for(
            &item.attrs,
            matches!(item.kind, AssocItemKind::MacCall(_) | AssocItemKind::DelegationMac(_)),
            |visitor| visitor.visit_assoc_item(item, AssocCtxt::Impl { of_trait: false }),
        );

        let mut data = Self::new(item.span, &item.attrs, ItemGroup::Items, macro_role);
        data.label.push_str("associated item");

        match &item.kind {
            AssocItemKind::Fn(fun) => {
                data.fn_name = Some(fun.ident.name);
                data.visibility = Some((&item.vis).into());
                data.calls = fn_references::collect(fun, &item.attrs, FnPathScope::Impl);
                data.label = format!("fn {}", fun.ident.name);
            }
            AssocItemKind::Const(_)
            | AssocItemKind::Type(_)
            | AssocItemKind::MacCall(_)
            | AssocItemKind::Delegation(_)
            | AssocItemKind::DelegationMac(_) => {}
        }

        data
    }

    fn new(span: Span, attrs: &[Attribute], group: ItemGroup, macro_role: MacroRole) -> Self {
        let is_test = attrs.iter().any(|attr| {
            matches!(&attr.kind, AttrKind::Normal(attr) if attr.item.path.segments.iter()
            .any(|seg| {
                let name = seg.ident.name.as_str();
                name == "rstest" || name.split('_').any(|part| part == "test")
            }))
        });

        let cfg_test = attrs.iter().any(|attr| {
            matches!(&attr.kind, AttrKind::Normal(normal) if normal.item.name() == Some(sym::cfg))
                && attr.meta_item_list().is_some_and(|items| {
                    matches!(items.as_slice(), [MetaItemInner::MetaItem(meta)] if meta.has_name(sym::test) && meta.is_word())
                })
        });

        let span = attrs
            .iter()
            .filter(|attr| attr.style == AttrStyle::Outer)
            .fold(span, |span, attr| span.to(attr.span));

        Self {
            span,
            group,
            visibility: None,
            fn_name: None,
            calls: Vec::new(),
            inline_module: None,
            type_name: None,
            impl_target: None,
            macro_role,
            children: None,
            label: String::new(),
            is_test,
            cfg_test,
            is_external_module: false,
        }
    }
}

fn macro_role_for(attrs: &[Attribute], is_source: bool, inspect: impl FnOnce(&mut MacroConsumer)) -> MacroRole {
    if is_source
        || attrs.iter().any(|attr| {
            attribute_can_expand_item(attr)
                || matches!(&attr.kind, AttrKind::Normal(normal) if normal.item.name() == Some(sym::macro_use))
        })
    {
        return MacroRole::Source;
    }

    let mut consumer = MacroConsumer(false);
    inspect(&mut consumer);

    if consumer.0 {
        MacroRole::Consumer
    } else {
        MacroRole::Unrelated
    }
}

fn attribute_can_expand_item(attr: &Attribute) -> bool {
    let AttrKind::Normal(normal) = &attr.kind else {
        return false;
    };

    let name = normal.item.name();

    if name == Some(sym::cfg_attr) {
        return attr
            .meta_item_list()
            .is_none_or(|items| items.iter().skip(1).any(meta_can_expand_item));
    }

    may_define_macro(name)
}

fn meta_can_expand_item(inner: &MetaItemInner) -> bool {
    let MetaItemInner::MetaItem(meta) = inner else {
        return true;
    };

    if meta.has_name(sym::cfg_attr) {
        return meta
            .meta_item_list()
            .is_none_or(|items| items.iter().skip(1).any(meta_can_expand_item));
    }

    meta.has_name(sym::macro_use) || may_define_macro(meta.name())
}

// ACK:A Treating `#[test]` as a potential macro source can block otherwise safe item ordering.
// WHY: The missed move is cosmetic. Resolving attribute macros through imports and inactive configurations
// would cost more than recovering those moves.
// IF: Conflicts around ordinary `#[test]` attributes repeatedly block useful reorders in yog.
fn may_define_macro(name: Option<Symbol>) -> bool {
    name.is_none_or(|name| name == sym::derive || !rustc_feature::is_builtin_attr_name(name))
}

struct MacroConsumer(bool);

impl<'ast> Visitor<'ast> for MacroConsumer {
    fn visit_item(&mut self, item: &'ast Item) {
        // ACK:A Moving an out-of-line module with inner `macro_use` can silently rebind a macro call.
        // WHY: Yog has no such inner attributes. Treating every out-of-line module as a macro source
        // would prevent safe moves, and checking conditional child files is disproportionate here.
        // IF: Yog adds an out-of-line module that imports macros through an inner attribute.
        self.0 |= matches!(item.kind, ItemKind::Mod(_, _, ModKind::Unloaded));

        if !self.0 {
            visit::walk_item(self, item);
        }
    }

    fn visit_use_tree(&mut self, tree: &'ast UseTree) {
        if let UseTreeKind::Nested { items, .. } = &tree.kind {
            if tree.prefix.segments.is_empty() {
                for item in items {
                    self.visit_use_tree(&item.inner);
                }
            }
        } else if matches!(tree.kind, UseTreeKind::Simple(_)) && tree.prefix.segments.len() == 1 {
            self.0 = true;
        }
    }

    fn visit_mac_call(&mut self, _: &'ast MacCall) {
        self.0 = true;
    }

    fn visit_attribute(&mut self, _: &'ast Attribute) {
        self.0 = true;
    }
}
