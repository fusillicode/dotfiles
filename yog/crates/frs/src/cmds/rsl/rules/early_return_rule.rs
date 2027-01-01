//! Each return boundary owns its own parameter and result checks. Plan the entire
//! conditional before editing so a rejected branch cannot leave a partial rewrite.

use proc_macro2::Span;
use syn::Block;
use syn::Expr;
use syn::ExprAsync;
use syn::ExprClosure;
use syn::ExprConst;
use syn::ExprIf;
use syn::ExprReturn;
use syn::Generics;
use syn::Ident;
use syn::ImplItemFn;
use syn::Item;
use syn::ItemFn;
use syn::ItemImpl;
use syn::ItemTrait;
use syn::Lifetime;
use syn::Path;
use syn::Stmt;
use syn::TraitItemFn;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit;
use syn::visit::Visit;

use crate::cmds::rsl::analysis::FixBlockReason;
use crate::cmds::rsl::analysis::RuleChange;
use crate::cmds::rsl::analysis::RulePlan;
use crate::cmds::rsl::engine::FileContext;
use crate::cmds::rsl::rules::SourceRule;
use crate::cmds::rsl::rules::early_return_rule::bindings::Bindings;
use crate::cmds::rsl::rules::early_return_rule::render::Renderer;
use crate::cmds::rsl::source::SourceEditor;

mod bindings;
mod render;

type Rewrite = Result<String, &'static str>;

pub struct EarlyReturnRule;

impl SourceRule for EarlyReturnRule {
    fn id(&self) -> &'static str {
        "early-return"
    }

    fn documentation(&self) -> &'static str {
        include_str!("early_return_rule.md")
    }

    fn needs_module_context(&self) -> bool {
        true
    }

    fn analyze<'source>(&self, ctx: &mut FileContext<'source>) -> rootcause::Result<RulePlan<'source>> {
        let mut bodies = Bodies {
            source: SourceEditor::new(ctx.source),
            changes: Vec::new(),
            generics: Vec::new(),
        };

        bodies.visit_file(ctx.file);

        let lifts_call = bodies
            .changes
            .iter()
            .any(|(_, result)| result.as_ref().is_ok_and(|edit| edit.tail_call));

        // ACK: Undiscovered workspaces, aliases of include! or its module, and
        // indirect macro invocations can hide older consumers. Lifting a call
        // can silently change temporary drop order for those consumers.
        let block_tail_calls = lifts_call && !ctx.all_workspace_targets_use_edition("2024")?;
        let mut plan = RulePlan::new(ctx.source);

        for (change, result) in bodies.changes {
            match result {
                Ok(replacement) if replacement.tail_call && block_tail_calls => {
                    plan.record_blocked(
                        &change,
                        FixBlockReason {
                            code: "edition",
                            message:
                                "Moving a call to the end of the body can change temporary drop order before Rust 2024."
                                    .to_owned(),
                            help: "Check workspace editions and unresolved include! paths across this run.",
                        },
                    );
                }
                Ok(replacement) => plan.replace(&change, replacement.text)?,
                Err(reason) => plan.record_blocked(
                    &change,
                    FixBlockReason {
                        code: "unsupported",
                        message: reason.to_owned(),
                        help: "Keep the original conditional or simplify the branches manually.",
                    },
                ),
            }
        }

        Ok(plan)
    }
}

struct Replacement {
    text: String,
    tail_call: bool,
}

struct Change(Span);

impl RuleChange for Change {
    fn span(&self) -> Span {
        self.0
    }

    fn description(&self) -> String {
        "Flatten conditional with early returns.".to_owned()
    }
}

struct Bodies<'s> {
    source: SourceEditor<'s>,
    changes: Vec<(Change, Result<Replacement, &'static str>)>,
    generics: Vec<Ident>,
}

impl Bodies<'_> {
    fn inspect(&mut self, block: &Block, bindings: impl FnOnce(&[Ident]) -> Bindings) {
        let mut candidates = Candidates { roots: Vec::new() };
        candidates.inspect(block, Position::Tail);

        if candidates.roots.is_empty() {
            return;
        }

        let mut bindings = bindings(&self.generics);
        bindings.analyze(block);

        let renderer = Renderer {
            source: &self.source,
            bindings: &bindings,
        };

        for candidate in candidates.roots {
            let result = renderer.rewrite(&candidate);
            self.changes.push((Change(candidate.tree.span()), result));
        }
    }

    fn with_generics(&mut self, generics: &Generics, visit: impl FnOnce(&mut Self)) {
        let start = self.generics.len();
        self.generics.extend(generics.type_params().map(|p| p.ident.clone()));
        visit(self);
        self.generics.truncate(start);
    }
}

impl<'ast> Visit<'ast> for Bodies<'_> {
    fn visit_item(&mut self, item: &'ast Item) {
        // Local items start a new generic scope. Closures inherit the enclosing one.
        let outer = std::mem::take(&mut self.generics);
        visit::visit_item(self, item);
        self.generics = outer;
    }

    fn visit_item_impl(&mut self, item: &'ast ItemImpl) {
        self.with_generics(&item.generics, |v| {
            if GenericTarget::matches(item) {
                v.generics.push(Ident::new("Self", item.impl_token.span));
            }

            visit::visit_item_impl(v, item);
        });
    }

    fn visit_item_trait(&mut self, item: &'ast ItemTrait) {
        self.with_generics(&item.generics, |v| {
            v.generics.push(Ident::new("Self", item.ident.span()));
            visit::visit_item_trait(v, item);
        });
    }

    fn visit_item_fn(&mut self, item: &'ast ItemFn) {
        self.with_generics(&item.sig.generics, |v| {
            v.inspect(&item.block, |types| Bindings::function(&item.sig, types));
            visit::visit_item_fn(v, item);
        });
    }

    fn visit_impl_item_fn(&mut self, item: &'ast ImplItemFn) {
        self.with_generics(&item.sig.generics, |v| {
            v.inspect(&item.block, |types| Bindings::function(&item.sig, types));
            visit::visit_impl_item_fn(v, item);
        });
    }

    fn visit_trait_item_fn(&mut self, item: &'ast TraitItemFn) {
        self.with_generics(&item.sig.generics, |v| {
            if let Some(block) = &item.default {
                v.inspect(block, |types| Bindings::function(&item.sig, types));
            }

            visit::visit_trait_item_fn(v, item);
        });
    }

    fn visit_expr_closure(&mut self, closure: &'ast ExprClosure) {
        if let Expr::Block(body) = &*closure.body
            && body.label.is_none()
        {
            self.inspect(&body.block, |types| Bindings::closure(closure, types));
        }

        visit::visit_expr_closure(self, closure);
    }

    fn visit_expr_async(&mut self, expression: &'ast ExprAsync) {
        self.inspect(&expression.block, |_| Bindings::default());
        visit::visit_expr_async(self, expression);
    }
}

// In `impl<T> Trait<T> for Error`, Self is concrete. Only parameters
// used by the target type make Self generic.
struct GenericTarget<'a> {
    params: &'a Generics,
    found: bool,
}

impl GenericTarget<'_> {
    fn matches(item: &ItemImpl) -> bool {
        let mut target = GenericTarget {
            params: &item.generics,
            found: false,
        };

        target.visit_type(&item.self_ty);

        target.found
    }
}

impl<'ast> Visit<'ast> for GenericTarget<'_> {
    fn visit_path(&mut self, path: &'ast Path) {
        if path.leading_colon.is_none()
            && let Some(first) = path.segments.first()
        {
            let name = first.ident.unraw();

            self.found |= self.params.type_params().any(|p| p.ident.unraw() == name)
                || self.params.const_params().any(|p| p.ident.unraw() == name);
        }

        visit::visit_path(self, path);
    }

    fn visit_lifetime(&mut self, lifetime: &'ast Lifetime) {
        // An anonymous lifetime needs no declaration on the impl.
        let name = lifetime.ident.unraw();
        self.found |= name == "_" || self.params.lifetimes().any(|p| p.lifetime.ident.unraw() == name);
    }
}

struct Candidate<'a> {
    tree: &'a ExprIf,
    position: Position,
    terminated: bool,
}

struct Candidates<'a> {
    roots: Vec<Candidate<'a>>,
}

impl<'ast> Candidates<'ast> {
    fn inspect(&mut self, block: &'ast Block, end: Position) {
        // Item declarations do not run, but a macro can expand to statements.
        let last = block.stmts.iter().rposition(|stmt| match stmt {
            Stmt::Item(item) => matches!(item, Item::Macro(_) | Item::Verbatim(_)),
            Stmt::Local(_) | Stmt::Expr(..) | Stmt::Macro(_) => true,
        });

        for (index, statement) in block.stmts.iter().enumerate() {
            let Stmt::Expr(expr, semi) = statement else {
                self.visit_stmt(statement);
                continue;
            };

            let position = if Some(index) != last || end == Position::Statement {
                Position::Statement
            } else if end == Position::Tail && semi.is_none() && Some(index) == block.stmts.len().checked_sub(1) {
                Position::Tail
            } else {
                Position::FinalStatement
            };

            if let Expr::If(tree) = expr
                && tree.else_branch.is_some()
            {
                self.roots.push(Candidate {
                    tree,
                    position,
                    terminated: semi.is_some(),
                });
            } else {
                self.descend(expr, position);
            }
        }
    }

    // Falling through a final branch exits the body, but the branch is not
    // itself a return boundary. Only remove redundant exits there.
    fn descend(&mut self, expr: &'ast Expr, position: Position) {
        let end = if position == Position::Statement {
            Position::Statement
        } else {
            Position::FinalStatement
        };

        if let Expr::If(tree) = expr
            && tree.else_branch.is_none()
        {
            self.visit_expr(&tree.cond);
            self.inspect(&tree.then_branch, end);
        } else if let Expr::Paren(paren) = expr {
            self.descend(&paren.expr, end);
        } else if let Expr::Block(block) = expr {
            self.inspect(&block.block, end);
        } else if let Expr::Unsafe(block) = expr {
            self.inspect(&block.block, end);
        } else if let Expr::Match(tree) = expr {
            self.visit_expr(&tree.expr);

            for arm in &tree.arms {
                self.visit_pat(&arm.pat);
                self.descend(&arm.body, end);
            }
        } else {
            self.visit_expr(expr);
        }
    }
}

impl<'ast> Visit<'ast> for Candidates<'ast> {
    fn visit_expr_return(&mut self, exit: &'ast ExprReturn) {
        if let Some(value) = &exit.expr {
            self.descend(value, Position::FinalStatement);
        }
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.inspect(block, Position::Statement);
    }

    // These are inspected separately by Bodies. Never treat an initializer as a return position.
    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_expr_async(&mut self, _: &'ast ExprAsync) {}

    fn visit_expr_closure(&mut self, _: &'ast ExprClosure) {}

    fn visit_expr_if(&mut self, _: &'ast ExprIf) {}

    fn visit_expr_const(&mut self, _: &'ast ExprConst) {}
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Position {
    Statement,
    FinalStatement,
    Tail,
    Branch,
    Chain,
}
