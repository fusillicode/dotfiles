#![feature(default_field_values, rustc_private)]

extern crate rustc_attr_ir;
extern crate rustc_errors;
extern crate rustc_hir;
extern crate rustc_lint;
extern crate rustc_session;
extern crate rustc_span;

#[path = "rules/item_qualification_rule.rs"]
mod item_qualification_rule;

dylint_linting::dylint_library!();

// Dylint loads this symbol with the pinned compiler's lint registration signature.
#[unsafe(no_mangle)]
pub extern "Rust" fn register_lints(session: &rustc_session::Session, store: &mut rustc_lint::LintStore) {
    dylint_linting::init_config(session);
    item_qualification_rule::register(store);
}
