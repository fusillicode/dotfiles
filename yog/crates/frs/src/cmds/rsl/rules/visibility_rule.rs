//! Check entire selected files, including unchanged declarations. Widen non-self
//! restrictions to `pub`, which can expand public APIs or invalidate re-exports.
//! Remove `pub(self)` and `pub(in self)` unless a derive or unknown attribute might
//! depend on explicit visibility. Report those cases as violations for manual review.

use proc_macro2::Span;
use syn::Attribute;
use syn::Field;
use syn::File;
use syn::ForeignItem;
use syn::ImplItem;
use syn::Item;
use syn::Meta;
use syn::Token;
use syn::TraitItem;
use syn::Visibility;
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit;
use syn::visit::Visit;

use crate::cmds::rsl::analysis::RuleChange;
use crate::cmds::rsl::analysis::RulePlan;
use crate::cmds::rsl::engine::FileContext;
use crate::cmds::rsl::rules::SourceRule;
use crate::cmds::rsl::source;

pub struct VisibilityRule;

impl SourceRule for VisibilityRule {
    fn id(&self) -> &'static str {
        "visibility"
    }

    fn documentation(&self) -> &'static str {
        include_str!("visibility_rule.md")
    }

    fn analyze<'source>(&self, ctx: &mut FileContext<'source>) -> rootcause::Result<RulePlan<'source>> {
        let mut plan = RulePlan::new(ctx.source);
        let mut visitor = VisibilityVisitor::default();
        visitor.visit_file(ctx.file);

        for change in visitor.restricted {
            if matches!(change.action, Action::Review) {
                plan.record_violation(&change);
                continue;
            }

            let range = plan.edits.span_range(change.span);
            let mut replacement = comments(plan.edits.source_range(range.clone()));

            if matches!(change.action, Action::MakePublic) {
                replacement.push_str("pub");

                if ctx
                    .source
                    .get(range.end..)
                    .is_some_and(|tail| !tail.starts_with(char::is_whitespace))
                {
                    replacement.push(' ');
                }
            }

            plan.replace(&change, replacement)?;
        }

        Ok(plan)
    }
}

struct Change {
    span: Span,
    action: Action,
}

impl RuleChange for Change {
    fn span(&self) -> Span {
        self.span
    }

    fn description(&self) -> String {
        match self.action {
            Action::MakePrivate => "Remove redundant self visibility.",
            Action::MakePublic => "Replace restricted visibility with pub.",
            Action::Review => "Review attributes before removing self visibility.",
        }
        .to_owned()
    }
}

enum Action {
    MakePrivate,
    MakePublic,
    Review,
}

#[derive(Default)]
struct VisibilityVisitor {
    preserve_self: bool,
    restricted: Vec<Change>,
}

impl VisibilityVisitor {
    fn scoped(&mut self, attrs: &[Attribute], visit: impl FnOnce(&mut Self)) {
        let protected = self.preserve_self;
        self.preserve_self |= attrs.iter().any(|attr| requires_explicit_visibility(&attr.meta));
        visit(self);
        self.preserve_self = protected;
    }
}

impl<'ast> Visit<'ast> for VisibilityVisitor {
    fn visit_file(&mut self, file: &'ast File) {
        self.scoped(&file.attrs, |this| visit::visit_file(this, file));
    }

    fn visit_item(&mut self, item: &'ast Item) {
        let attrs = match item {
            Item::Const(i) => &i.attrs,
            Item::Enum(i) => &i.attrs,
            Item::ExternCrate(i) => &i.attrs,
            Item::Fn(i) => &i.attrs,
            Item::ForeignMod(i) => &i.attrs,
            Item::Impl(i) => &i.attrs,
            Item::Macro(i) => &i.attrs,
            Item::Mod(i) => &i.attrs,
            Item::Static(i) => &i.attrs,
            Item::Struct(i) => &i.attrs,
            Item::Trait(i) => &i.attrs,
            Item::TraitAlias(i) => &i.attrs,
            Item::Type(i) => &i.attrs,
            Item::Union(i) => &i.attrs,
            Item::Use(i) => &i.attrs,
            Item::Verbatim(_) | _ => return,
        };

        self.scoped(attrs, |this| visit::visit_item(this, item));
    }

    fn visit_impl_item(&mut self, item: &'ast ImplItem) {
        let attrs = match item {
            ImplItem::Fn(i) => &i.attrs,
            ImplItem::Const(i) => &i.attrs,
            ImplItem::Type(i) => &i.attrs,
            ImplItem::Macro(_) | ImplItem::Verbatim(_) | _ => return,
        };

        self.scoped(attrs, |this| visit::visit_impl_item(this, item));
    }

    fn visit_trait_item(&mut self, item: &'ast TraitItem) {
        let attrs = match item {
            TraitItem::Fn(i) => &i.attrs,
            TraitItem::Const(i) => &i.attrs,
            TraitItem::Type(i) => &i.attrs,
            TraitItem::Macro(_) | TraitItem::Verbatim(_) | _ => return,
        };

        self.scoped(attrs, |this| visit::visit_trait_item(this, item));
    }

    fn visit_foreign_item(&mut self, item: &'ast ForeignItem) {
        let attrs = match item {
            ForeignItem::Fn(i) => &i.attrs,
            ForeignItem::Static(i) => &i.attrs,
            ForeignItem::Type(i) => &i.attrs,
            ForeignItem::Macro(_) | ForeignItem::Verbatim(_) | _ => return,
        };

        self.scoped(attrs, |this| visit::visit_foreign_item(this, item));
    }

    fn visit_field(&mut self, field: &'ast Field) {
        self.scoped(&field.attrs, |this| visit::visit_field(this, field));
    }

    fn visit_attribute(&mut self, _: &'ast Attribute) {}

    fn visit_visibility(&mut self, visibility: &'ast Visibility) {
        if let Visibility::Restricted(restricted) = visibility {
            let action = if !restricted.path.is_ident("self") {
                Action::MakePublic
            } else if self.preserve_self {
                Action::Review
            } else {
                Action::MakePrivate
            };

            self.restricted.push(Change {
                span: restricted.span(),
                action,
            });
        }
    }
}

// Derives and unknown attributes can distinguish explicit visibility from inherited visibility.
fn requires_explicit_visibility(meta: &Meta) -> bool {
    if let Meta::List(list) = meta
        && list.path.is_ident("cfg_attr")
        && let Ok(args) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
    {
        return args.iter().skip(1).any(requires_explicit_visibility);
    }

    ![
        "cfg",
        "doc",
        "allow",
        "warn",
        "deny",
        "forbid",
        "expect",
        "inline",
        "cold",
        "must_use",
        "repr",
        "test",
        "path",
        "deprecated",
        "non_exhaustive",
    ]
    .iter()
    .any(|name| meta.path().is_ident(name))
}

// Keep comments from inside the visibility restriction.
fn comments(mut original: &str) -> String {
    let mut result = String::new();

    while let Some(offset) = original.find('/')
        && let Some(rest) = original.get(offset..)
        && let Some(length) = source::comment_length(rest)
    {
        let (comment, tail) = rest.split_at(length);
        result.push_str(comment);
        result.push('\n');
        original = tail;
    }

    result
}
