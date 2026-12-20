//! Separate multiline statements from their neighbors with blank lines.
//! Leave a blank line between a `use` and a following `mod`, before its comments and attributes.
//! Preserve spacing between `match` arms. Format statements inside arm bodies as usual.
//! Surround assertion macros and standalone `assert_*` calls with blank lines as a group.
//! Preserve spacing within each group.
//!
//! In every block, separate the final expression or final `return` from the preceding statement,
//! even when both fit on one line each. For example, leave a blank line between `save(value)?;`
//! and the final `Ok(value)`.
//!
//! Keep other single-line statements together. Never split a line or remove existing
//! blank lines. Keep leading comments with the following code and trailing comments with their line.

use proc_macro2::Span;
use syn::Block;
use syn::Expr;
use syn::ExprAwait;
use syn::ExprTry;
use syn::File;
use syn::Ident;
use syn::Item;
use syn::ItemMod;
use syn::Path;
use syn::Stmt;
use syn::StmtMacro;
use syn::spanned::Spanned;
use syn::visit;
use syn::visit::Visit;

use crate::cmds::rsl::analysis::RuleChange;
use crate::cmds::rsl::analysis::RulePlan;
use crate::cmds::rsl::engine::FileContext;
use crate::cmds::rsl::rules::Rule;
use crate::cmds::rsl::source;

pub(super) struct BlankLinesRule;

impl Rule for BlankLinesRule {
    fn id(&self) -> &'static str {
        "blank-lines"
    }

    fn analyze<'source>(&self, ctx: &mut FileContext<'source>) -> rootcause::Result<RulePlan<'source>> {
        let mut plan = RulePlan::new(ctx.source);

        let mut visitor = Spacing::default();

        visitor.visit_file(ctx.file);

        for gap in visitor.gaps {
            let start = plan.edits.offset(gap.previous.end());
            let end = plan.edits.offset(gap.next.start());
            let trailing = source::attached_end_offset(ctx.source, start, end);
            let between = plan.edits.source_range(trailing..end);

            let Some((line_end, rest)) = between.split_once('\n') else {
                continue;
            };

            // Insert before leading comments and leave existing whitespace intact.
            if rest
                .split_inclusive('\n')
                .any(|line| line.ends_with('\n') && line.trim().is_empty())
            {
                continue;
            }

            let newline = if line_end.ends_with('\r') { "\r\n" } else { "\n" };
            let offset = end.saturating_sub(rest.len());
            plan.edits.replace(offset..offset, newline.to_owned())?;
            plan.record_fixable(&gap);
        }

        Ok(plan)
    }
}

struct Gap {
    previous: Span,
    next: Span,
}

impl RuleChange for Gap {
    fn span(&self) -> Span {
        self.next
    }

    fn description(&self) -> String {
        "insert a blank line".to_owned()
    }
}

#[derive(Default)]
struct Spacing {
    gaps: Vec<Gap>,
}

impl Spacing {
    fn separate_imports(&mut self, items: &[Item]) {
        for [previous, next] in items.array_windows() {
            if matches!((previous, next), (Item::Use(_), Item::Mod(_))) {
                self.separate(previous.span(), next.span());
            }
        }
    }

    fn separate(&mut self, previous: Span, next: Span) {
        if previous.end().line < next.start().line {
            self.gaps.push(Gap { previous, next });
        }
    }
}

impl<'ast> Visit<'ast> for Spacing {
    fn visit_file(&mut self, file: &'ast File) {
        self.separate_imports(&file.items);
        visit::visit_file(self, file);
    }

    fn visit_item_mod(&mut self, module: &'ast ItemMod) {
        if let Some((_, items)) = &module.content {
            self.separate_imports(items);
        }

        visit::visit_item_mod(self, module);
    }

    fn visit_block(&mut self, block: &'ast Block) {
        for (index, [previous, next]) in block.stmts.array_windows().rev().enumerate() {
            let previous_assertion = is_assertion(previous);
            let next_assertion = is_assertion(next);

            if previous_assertion && next_assertion {
                continue;
            }

            let final_value = index == 0
                && matches!(
                    next,
                    Stmt::Expr(_, None)
                        | Stmt::Expr(Expr::Return(_), _)
                        | Stmt::Macro(StmtMacro { semi_token: None, .. })
                );

            let before_module = matches!((previous, next), (Stmt::Item(Item::Use(_)), Stmt::Item(Item::Mod(_))));
            let previous = previous.span();
            let next = next.span();

            if previous_assertion
                || next_assertion
                || final_value
                || before_module
                || previous.start().line != previous.end().line
                || next.start().line != next.end().line
            {
                self.separate(previous, next);
            }
        }

        visit::visit_block(self, block);
    }
}

fn is_assertion(statement: &Stmt) -> bool {
    let mut expression = match statement {
        Stmt::Macro(statement) => return is_assertion_macro(&statement.mac.path),
        Stmt::Expr(expression, _) => expression,
        Stmt::Local(_) | Stmt::Item(_) => return false,
    };

    while let Expr::Try(ExprTry { expr: inner, .. }) | Expr::Await(ExprAwait { base: inner, .. }) = expression {
        expression = inner;
    }

    if let Expr::Macro(expr) = expression {
        return is_assertion_macro(&expr.mac.path);
    }

    if let Expr::MethodCall(call) = expression {
        return is_assertion_helper(&call.method);
    }

    if let Expr::Call(call) = expression
        && let Expr::Path(function) = call.func.as_ref()
        && let Some(segment) = function.path.segments.last()
    {
        return is_assertion_helper(&segment.ident);
    }

    false
}

fn is_assertion_macro(path: &Path) -> bool {
    path.segments.last().is_some_and(|segment| {
        let name = segment.ident.to_string();
        let name = name.strip_prefix("debug_").unwrap_or(&name);

        name == "assert" || name.starts_with("assert_")
    })
}

fn is_assertion_helper(name: &Ident) -> bool {
    name.to_string().starts_with("assert_")
}
