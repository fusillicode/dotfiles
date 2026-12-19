//! Shared name resolution and supporting edit plans for rule analysis.
//!
//! Rules use names and references written in source. Macro and attribute expansions
//! are assumed to preserve surrounding name lookup and explicit module declarations.
//! Hidden generated bindings or uses can therefore change the meaning of a rewrite;
//! this is an accepted limitation, not a reason to skip otherwise supported edits.
//! Identifiers actually present in macro and attribute tokens still count as uses.

use std::collections::HashSet;

pub(super) use fn_call_analysis::analyze_calls;
pub(super) use fn_path_resolution::expected_fn_path;
pub(super) use import_cleanup::plan_import_removals;
pub(super) use import_cleanup::removable_imports;
pub(super) use import_edits::ImportEdits;
pub(super) use import_edits::ImportError;
pub(super) use import_edits::local_names;
pub(super) use import_resolution::has_name_clash_parts;
pub(super) use module_idx::module_idx;
pub(super) use path_resolution::is_import_style_path;
use proc_macro2::Span;
use proc_macro2::TokenStream;
use proc_macro2::TokenTree;
use syn::Attribute;
use syn::Item;
use syn::visit::Visit;

use crate::cmds::rsl::analysis::FixBlockReason;
use crate::cmds::rsl::source::SourceEditor;

pub(super) mod fn_call_analysis;
pub(super) mod fn_path_resolution;
mod import_cleanup;
mod import_edits;
pub(super) mod import_resolution;
pub(super) mod module_idx;
pub(super) mod path_resolution;

pub(super) fn has_conditional_attributes(attributes: &[Attribute]) -> bool {
    attributes.iter().any(is_conditional_attribute)
}

pub(super) fn contains_conditional_code(item: &Item) -> bool {
    let mut conditions = ConditionalAttributes { found: false };
    conditions.visit_item(item);

    conditions.found
}

pub(super) fn token_names(tokens: TokenStream) -> HashSet<String> {
    let mut pending = vec![tokens.into_iter()];
    let mut names = HashSet::new();

    while let Some(tokens) = pending.last_mut() {
        match tokens.next() {
            Some(TokenTree::Ident(name)) => {
                names.insert(name.to_string());
            }
            Some(TokenTree::Group(group)) => pending.push(group.stream().into_iter()),
            Some(TokenTree::Punct(_) | TokenTree::Literal(_)) => {}
            None => {
                pending.pop();
            }
        }
    }

    names
}

pub(super) fn ensure_no_comments(edits: &SourceEditor<'_>, span: Span) -> Result<(), FixBlockReason> {
    let text = edits.source_range(edits.span_range(span));

    if text.contains("/*") || text.contains("//") {
        Err(comments_reason())
    } else {
        Ok(())
    }
}

pub(super) fn comments_reason() -> FixBlockReason {
    FixBlockReason {
        code: "comments",
        message: "The change could remove comments inside the affected code.".to_owned(),
        help: "Move or preserve the comments before making this change manually.",
    }
}

pub(super) fn conditional_code_reason() -> FixBlockReason {
    FixBlockReason {
        code: "conditional-code",
        message: "Conditional code may need different imports in different builds.".to_owned(),
        help: "Check the paths and imports in each supported configuration before changing them together.",
    }
}

struct ConditionalAttributes {
    found: bool,
}

impl<'ast> Visit<'ast> for ConditionalAttributes {
    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        // Nested statements, arms, and expressions can also make a new module import conditional.
        self.found |= is_conditional_attribute(attribute);
    }
}

fn is_conditional_attribute(attribute: &Attribute) -> bool {
    attribute.path().is_ident("cfg") || attribute.path().is_ident("cfg_attr")
}
