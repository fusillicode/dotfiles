//! Plan from rustc's unexpanded syntax, then validate each active conditional
//! against its resolved binding and result type before suggesting an edit.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use rustc_ast::Block;
use rustc_ast::CoroutineKind;
use rustc_ast::Expr;
use rustc_ast::ExprKind;
use rustc_ast::Item;
use rustc_ast::ItemKind;
use rustc_ast::NodeId;
use rustc_ast::StmtKind;
use rustc_ast::visit;
use rustc_ast::visit::FnKind;
use rustc_ast::visit::Visitor;
use rustc_errors::Applicability;
use rustc_errors::DiagDecorator;
use rustc_hir as hir;
use rustc_hir::Node;
use rustc_hir::PrimTy;
use rustc_hir::QPath;
use rustc_hir::def::Res;
use rustc_lint::EarlyContext;
use rustc_lint::EarlyLintPass;
use rustc_lint::LateContext;
use rustc_lint::LateLintPass;
use rustc_lint::LintContext;
use rustc_lint::LintStore;
use rustc_middle::ty::TypeVisitableExt;
use rustc_span::BytePos;
use rustc_span::Span;

use crate::early_return_rule::bindings::Bindings;
use crate::early_return_rule::bindings::Output;
use crate::early_return_rule::render::Renderer;
use crate::placement;

#[path = "early_return_rule/bindings.rs"]
mod bindings;
#[path = "early_return_rule/render.rs"]
mod render;

rustc_lint::declare_lint! {
    pub RSL_EARLY_RETURN,
    Warn,
    "flatten conditional branches into early returns",
}

type Rewrite = Result<String, &'static str>;

struct Replacement {
    text: String,
    tail_call: bool,
    inversion: Option<BoolBinding>,
}

type Plans = HashMap<(BytePos, BytePos), Result<Replacement, &'static str>>;

struct Syntax(Arc<Mutex<Plans>>);
struct Resolved(Plans);

rustc_lint::impl_lint_pass!(Syntax => []);
rustc_lint::impl_lint_pass!(Resolved => []);

pub fn register(store: &mut LintStore) {
    // Rustc creates a fresh pre-expansion pass for each external module
    // and one late pass for the crate. Transfer the plans once expansion ends.
    let plans = Arc::new(Mutex::new(Plans::new()));
    let syntax = Arc::clone(&plans);
    store.register_pre_expansion_lint_pass(Box::new(move || Box::new(Syntax(Arc::clone(&syntax)))));
    store.register_late_lint_pass(Box::new(move |_| {
        let mut plans = plans.lock().unwrap_or_else(PoisonError::into_inner);
        Box::new(Resolved(std::mem::take(&mut *plans)))
    }));
}

impl EarlyLintPass for Syntax {
    fn check_fn(&mut self, cx: &EarlyContext<'_>, kind: FnKind<'_>, _: Span, _: NodeId) {
        match kind {
            FnKind::Fn(_, _, function) => {
                if let Some(body) = &function.body {
                    self.inspect(cx, body, || Bindings::new(&function.sig.decl, Output::Unit));
                }
            }
            FnKind::Closure(_, _, decl, expression) => {
                if let ExprKind::Block(body, None) = &expression.kind {
                    self.inspect(cx, body, || Bindings::new(decl, Output::Inferred));
                }
            }
        }
    }

    fn check_expr(&mut self, cx: &EarlyContext<'_>, expr: &Expr) {
        if let ExprKind::Gen(_, body, CoroutineKind::Async, _) = &expr.kind {
            self.inspect(cx, body, Bindings::default);
        }
    }
}

impl Syntax {
    fn inspect(&self, cx: &EarlyContext<'_>, block: &Block, bindings: impl FnOnce() -> Bindings) {
        let mut candidates = Candidates { roots: Vec::new() };
        candidates.inspect(block, Position::Tail);
        if candidates.roots.is_empty() {
            return;
        }

        let mut bindings = bindings();
        bindings.analyze(block);
        let mut plans = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for candidate in candidates.roots {
            let span = candidate.tree.span;
            let plan = Renderer::rewrite(cx.sess().source_map(), &bindings, &candidate);
            plans.insert((span.lo(), span.hi()), plan);
        }
    }
}

impl<'tcx> LateLintPass<'tcx> for Resolved {
    fn check_expr(&mut self, cx: &LateContext<'tcx>, expr: &'tcx hir::Expr<'tcx>) {
        let hir::ExprKind::If(condition, _, Some(_)) = expr.kind else {
            return;
        };
        let span = expr.span;
        if !crate::local_span(cx, span) {
            return;
        }
        let Some(plan) = self.0.get(&(span.lo(), span.hi())) else {
            return;
        };
        let id = cx.tcx.parent_module(expr.hir_id);
        let change = plan.as_ref().map_err(|reason| *reason).and_then(|edit| {
            if let Some(binding) = edit.inversion
                && bool_binding(cx, condition) != Some(binding)
            {
                return Err(render::INVERSION);
            }
            let ty = cx.typeck_results().expr_ty_adjusted(expr);
            // Type checking erases lifetimes. Inspect the impl before erasure
            // to distinguish Self in Wrapper<'static> from Wrapper<'a>.
            let generic_impl = ty.has_regions()
                && cx
                    .tcx
                    .impl_of_assoc(expr.hir_id.owner.to_def_id())
                    .is_some_and(|owner| cx.tcx.type_of(owner).instantiate_identity().skip_norm_wip().has_param());
            if ty.has_param() || generic_impl {
                return Err("The result depends on generic parameters or lifetimes.");
            }
            Ok(edit)
        });
        cx.emit_span_lint(
            RSL_EARLY_RETURN,
            span,
            DiagDecorator(|diag| {
                diag.primary_message("Flatten conditional with early returns.");
                diag.note(placement(cx, id));
                match change {
                    Ok(edit) => {
                        diag.note(if edit.tail_call {
                            "rsl safety tail-call"
                        } else {
                            "rsl safety ordinary"
                        });
                        diag.span_suggestion(
                            span,
                            "Flatten the conditional",
                            edit.text.clone(),
                            Applicability::MachineApplicable,
                        );
                    }
                    Err(reason) => {
                        diag.note(format!("rsl safety unsupported {reason}"));
                    }
                }
            }),
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
enum BoolBinding {
    Parameter,
    TypedLocal,
}

// An inferred local may rely on the condition to infer bool. Follow the
// resolved binding even when a macro shadows an explicitly typed parameter.
fn bool_binding<'tcx>(cx: &LateContext<'tcx>, condition: &'tcx rustc_hir::Expr<'tcx>) -> Option<BoolBinding> {
    let hir::ExprKind::Path(QPath::Resolved(None, path)) = condition.kind else {
        return None;
    };
    let Res::Local(binding) = path.res else { return None };
    if !cx.typeck_results().expr_ty(condition).is_bool() {
        return None;
    }

    let parent = cx.tcx.parent_hir_node(binding);
    if matches!(parent, Node::Param(_)) {
        return Some(BoolBinding::Parameter);
    }

    let Node::LetStmt(local) = parent else { return None };
    // Rustc rebinds async parameters inside the generated future.
    if matches!(local.source, hir::LocalSource::AsyncFn) {
        return Some(BoolBinding::Parameter);
    }

    // A type alias such as Identity<_> can still depend on the condition.
    let rustc_hir::TyKind::Path(QPath::Resolved(None, ty)) = local.ty?.kind else {
        return None;
    };
    matches!(ty.res, Res::PrimTy(PrimTy::Bool)).then_some(BoolBinding::TypedLocal)
}

struct Candidate<'a> {
    tree: &'a Expr,
    position: Position,
    terminated: bool,
}

struct Candidates<'a> {
    roots: Vec<Candidate<'a>>,
}

impl<'ast> Candidates<'ast> {
    fn inspect(&mut self, block: &'ast Block, end: Position) {
        let last = block.stmts.iter().rposition(|stmt| match &stmt.kind {
            StmtKind::Item(item) => matches!(item.kind, ItemKind::MacCall(_) | ItemKind::MacroDef(..)),
            StmtKind::Let(_) | StmtKind::Expr(_) | StmtKind::Semi(_) | StmtKind::Empty | StmtKind::MacCall(_) => true,
        });

        for (index, statement) in block.stmts.iter().enumerate() {
            let (expr, terminated) = match &statement.kind {
                StmtKind::Expr(expr) => (expr, false),
                StmtKind::Semi(expr) => (expr, true),
                StmtKind::Let(_) | StmtKind::Item(_) | StmtKind::Empty | StmtKind::MacCall(_) => {
                    self.visit_stmt(statement);
                    continue;
                }
            };
            let position = if Some(index) != last || end == Position::Statement {
                Position::Statement
            } else if end == Position::Tail && !terminated && Some(index) == block.stmts.len().checked_sub(1) {
                Position::Tail
            } else {
                Position::FinalStatement
            };

            if matches!(expr.kind, ExprKind::If(_, _, Some(_))) {
                self.roots.push(Candidate {
                    tree: expr,
                    position,
                    terminated,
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
        if let ExprKind::If(cond, body, None) = &expr.kind {
            self.visit_expr(cond);
            self.inspect(body, end);
        } else if let ExprKind::Paren(inner) = &expr.kind {
            self.descend(inner, end);
        } else if let ExprKind::Block(block, _) = &expr.kind {
            self.inspect(block, end);
        } else if let ExprKind::Match(input, arms, _) = &expr.kind {
            self.visit_expr(input);
            for arm in arms {
                self.visit_pat(&arm.pat);
                if let Some(body) = &arm.body {
                    self.descend(body, end);
                }
            }
        } else {
            self.visit_expr(expr);
        }
    }
}

impl<'ast> Visitor<'ast> for Candidates<'ast> {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let ExprKind::Ret(Some(value)) = &expr.kind {
            self.descend(value, Position::FinalStatement);
        } else if !matches!(
            expr.kind,
            ExprKind::Closure(_) | ExprKind::Gen(..) | ExprKind::If(..) | ExprKind::ConstBlock(_)
        ) {
            visit::walk_expr(self, expr);
        }
    }

    fn visit_block(&mut self, block: &'ast Block) {
        self.inspect(block, Position::Statement);
    }

    fn visit_item(&mut self, _: &'ast Item) {}
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Position {
    Statement,
    FinalStatement,
    Tail,
    Branch,
    Chain,
}
