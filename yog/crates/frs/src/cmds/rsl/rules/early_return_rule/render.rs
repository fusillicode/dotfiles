use rustc_ast::Block;
use rustc_ast::Expr;
use rustc_ast::ExprKind;
use rustc_ast::PatKind;
use rustc_ast::StmtKind;
use rustc_ast::UnOp;
use rustc_ast::token::LitKind;
use rustc_lexer::FrontmatterAllowed;
use rustc_lexer::TokenKind;
use rustc_span::Symbol;
use rustc_span::source_map::SourceMap;

use crate::early_return_rule::BoolBinding;
use crate::early_return_rule::Candidate;
use crate::early_return_rule::Position;
use crate::early_return_rule::Replacement;
use crate::early_return_rule::Rewrite;
use crate::early_return_rule::bindings::Bindings;
use crate::early_return_rule::bindings::Output;
use crate::early_return_rule::bindings::identifier;
use crate::early_return_rule::bindings::plain;

const UNSUPPORTED: &str = "Branch syntax or result type is outside the supported subset.";

pub const INVERSION: &str = "Negating this condition could change type inference.";

pub struct Renderer<'a> {
    source: &'a SourceMap,
    bindings: &'a Bindings,
    inversion: Option<BoolBinding>,
    tail_call: bool,
}

impl<'a> Renderer<'a> {
    pub fn rewrite(
        source: &'a SourceMap,
        bindings: &'a Bindings,
        candidate: &Candidate<'_>,
    ) -> Result<Replacement, &'static str> {
        let mut renderer = Self {
            source,
            bindings,
            inversion: None,
            tail_call: false,
        };
        let tree = candidate.tree;
        let original = renderer.text(tree)?;
        if !tree.attrs.is_empty()
            || rustc_lexer::tokenize(&original, FrontmatterAllowed::No).any(|token| {
                matches!(
                    token.kind,
                    TokenKind::LineComment { .. } | TokenKind::BlockComment { .. } | TokenKind::Pound
                )
            })
        {
            return Err("The conditional contains comments or attributes.");
        }
        let mut text = renderer.flatten(tree, candidate.position, Finish::Keep)?;
        // An existing statement semicolon lies outside the expression span.
        if candidate.terminated && text.ends_with(';') {
            text.pop();
        }
        Ok(Replacement {
            text,
            tail_call: renderer.tail_call,
            inversion: renderer.inversion,
        })
    }

    fn text(&self, expr: &Expr) -> Rewrite {
        self.source.span_to_snippet(expr.span).map_err(|_| UNSUPPORTED)
    }

    fn flatten(&mut self, tree: &Expr, position: Position, finish: Finish) -> Rewrite {
        let ExprKind::If(cond, then_branch, Some(other)) = &tree.kind else {
            return Err(UNSUPPORTED);
        };
        let first = Arm::parse(then_branch)?;
        let last = if let ExprKind::Block(block, None) = &other.kind {
            Arm::parse(block)?
        } else if matches!(other.kind, ExprKind::If(..)) {
            Arm::Tree(other, Position::Chain)
        } else {
            return Err(UNSUPPORTED);
        };

        let has_continuation = position == Position::Statement;

        if (has_continuation || position == Position::FinalStatement)
            && !matches!(
                (first, last),
                (Arm::Exit(_), Arm::Work(_)) | (Arm::Work(_), Arm::Exit(_))
            )
        {
            return Err("Shared code must still run after this statement.");
        }

        if matches!(cond.kind, ExprKind::Let(..)) {
            if position != Position::Tail {
                return Err(UNSUPPORTED);
            }

            return self.pattern(then_branch, cond, first, last);
        }

        if !self.condition(cond) {
            return Err("The condition contains unsupported expressions.");
        }

        if position != Position::Chain && first.simple() && last.simple() {
            return Err("Keep a simple value selection compact.");
        }

        if matches!(self.bindings.output, Output::Custom(_))
            && !matches!(last, Arm::Tree(_, Position::Chain))
            && !first.is_result_pair(last)
        {
            return Err(UNSUPPORTED);
        }

        if !has_continuation
            && matches!(first, Arm::Work(_))
            && matches!(last, Arm::Exit(exit) if matches!(exit.kind, ExprKind::Ret(None)))
        {
            let work = self.arm(first, Finish::Keep)?;
            // Both paths must exit before a parent guard's fallback.
            let end = if finish == Finish::Return { "\nreturn;" } else { "" };

            return Ok(format!("if {} {{ {work} }}{end}", self.text(cond)?));
        }

        let invert = has_continuation && matches!(last, Arm::Exit(_));

        let (guard, rest) = if invert { (last, first) } else { (first, last) };
        let condition = self.guard(cond, invert)?;
        let early = self.arm(guard, Finish::Return)?;
        let tail = self.arm(rest, finish)?;

        Ok(format!("if {condition} {{ {early} }}\n{tail}"))
    }

    fn pattern(&mut self, success_block: &Block, test: &Expr, success: Arm<'_>, failure: Arm<'_>) -> Rewrite {
        let ExprKind::Let(pat, expr, ..) = &test.kind else {
            return Err(UNSUPPORTED);
        };
        let PatKind::TupleStruct(None, path, elems) = &pat.kind else {
            return Err(UNSUPPORTED);
        };
        if path
            .as_single_argless_ident()
            .is_none_or(|id| id.name.as_str() != "Some")
            || elems.len() != 1
        {
            return Err(UNSUPPORTED);
        }
        let binding = elems.first().and_then(plain).ok_or(UNSUPPORTED)?;
        let input = identifier(expr).ok_or("A temporary scrutinee could change drop timing.")?;
        if !self.bindings.scrutinee(input) || !self.bindings.fresh(binding, success_block) {
            return Err("The input or pattern binding is not unique in this body.");
        }

        if !matches!(
            (success, failure),
            (Arm::Work(_) | Arm::Value(_), Arm::Exit(_)) | (Arm::Value(_), Arm::Value(_))
        ) || matches!(self.bindings.output, Output::Custom(_))
        {
            return Err(UNSUPPORTED);
        }

        let exit = self.arm(failure, Finish::Return)?;
        let body = self.arm(success, Finish::Keep)?;

        Ok(format!("{} else {{ {exit} }};\n{body}", self.text(test)?))
    }

    fn guard(&mut self, expr: &Expr, invert: bool) -> Rewrite {
        let text = self.text(expr)?;
        if !invert {
            return Ok(text);
        }
        if !matches!(&expr.kind, ExprKind::Lit(lit) if lit.kind == LitKind::Bool) {
            let id = identifier(expr)
                .filter(|id| self.bindings.unique(*id))
                .ok_or(INVERSION)?;
            self.inversion = Some(if self.bindings.typed(id, Symbol::intern("bool")) {
                BoolBinding::Parameter
            } else {
                BoolBinding::TypedLocal
            });
        }
        Ok(format!("!{text}"))
    }

    fn condition(&self, expr: &Expr) -> bool {
        if let ExprKind::Field(base, _) | ExprKind::Unary(UnOp::Not, base) | ExprKind::Paren(base) = &expr.kind {
            return self.condition(base);
        }
        if let ExprKind::MethodCall(call) = &expr.kind {
            return call.seg.args.is_none()
                && self.condition(&call.receiver)
                && call.args.iter().all(|arg| self.condition(arg));
        }
        if let ExprKind::Binary(_, left, right) = &expr.kind {
            return self.condition(left) && self.condition(right);
        }

        matches!(expr.kind, ExprKind::Lit(_)) || plain_path(expr) || self.direct_call(expr)
    }

    fn arm(&mut self, arm: Arm<'_>, finish: Finish) -> Rewrite {
        // ACK: Syntax alone cannot tell whether f() returns !. Leave unreachable
        // code warnings for otherwise valid returns to rustc.
        match arm {
            Arm::Tree(nested, position) => self.flatten(nested, position, finish),
            Arm::Exit(exit) => {
                if let ExprKind::Ret(Some(value)) = &exit.kind {
                    self.value(value)?;
                }

                Ok(format!("{};", self.text(exit)?))
            }
            Arm::Work(expr) if self.direct_call(expr) => {
                let call = self.text(expr)?;

                if finish == Finish::Keep {
                    return Ok(format!("{call};"));
                }

                // A closure or async block can infer a non-unit output if the
                // call diverges. Preserve the original block's coercion site.
                match self.bindings.output {
                    Output::Unit => Ok(format!("{call}; return;")),
                    Output::Inferred => Ok(format!("return {{ {call}; }};")),
                    Output::SelfType
                    | Output::OptionalSelf
                    | Output::Scalar
                    | Output::Option
                    | Output::Result
                    | Output::Custom(_)
                    | Output::Unsupported => Err("A bare return requires a unit return type."),
                }
            }
            Arm::Work(_) => Err(UNSUPPORTED),
            Arm::Value(expr) => {
                self.value(expr)?;
                let text = self.text(expr)?;

                match finish {
                    Finish::Return => Ok(format!("return {text};")),
                    Finish::Keep => {
                        self.tail_call = matches!(expr.kind, ExprKind::Call(..));
                        Ok(text)
                    }
                }
            }
        }
    }

    fn argument(&self, expr: &Expr) -> bool {
        matches!(expr.kind, ExprKind::Lit(_)) || identifier(expr).is_some_and(|id| self.bindings.unique(id))
    }

    fn direct_call(&self, expr: &Expr) -> bool {
        matches!(&expr.kind, ExprKind::Call(func, args) if plain_path(func) && args.iter().all(|arg| self.argument(arg)))
    }

    fn value(&self, expr: &Expr) -> Result<(), &'static str> {
        match &self.bindings.output {
            Output::Unit | Output::Inferred | Output::Unsupported => {
                return Err("The return type is inferred or unsupported.");
            }
            Output::SelfType => return Self::qualified_value(expr, "Self"),
            Output::OptionalSelf => {
                if identifier(expr).is_some_and(|id| id.as_str() == "None") {
                    return Ok(());
                }

                let arg = Arm::Value(expr).constructor("Some").ok_or(UNSUPPORTED)?;

                return Self::qualified_value(arg, "Self");
            }
            Output::Custom(name) => {
                let arm = Arm::Value(expr);

                if let Some(arg) = arm.constructor("Err") {
                    if identifier(arg).is_some_and(|id| self.bindings.typed(id, *name)) {
                        return Ok(());
                    }

                    return Self::qualified_value(arg, name.as_str());
                }

                if arm.constructor("Ok").is_none() {
                    return Err(UNSUPPORTED);
                }
            }
            Output::Scalar | Output::Option | Output::Result => {}
        }

        if self.argument(expr) || identifier(expr).is_some_and(|id| id.as_str() == "None") || self.direct_call(expr) {
            return Ok(());
        }

        Err(UNSUPPORTED)
    }

    fn qualified_value(arg: &Expr, name: &str) -> Result<(), &'static str> {
        let ExprKind::Path(None, path) = &arg.kind else {
            return Err(UNSUPPORTED);
        };
        if path.segments.len() == 2
            && path.segments.first().is_some_and(|s| s.ident.name.as_str() == name)
            && plain_path(arg)
        {
            return Ok(());
        }
        Err(UNSUPPORTED)
    }
}

fn plain_path(expr: &Expr) -> bool {
    matches!(&expr.kind, ExprKind::Path(None, path) if path.segments.iter().all(|s| s.args.is_none()))
}

#[derive(Clone, Copy)]
enum Arm<'a> {
    Exit(&'a Expr),
    Work(&'a Expr),
    Value(&'a Expr),
    Tree(&'a Expr, Position),
}

impl<'a> Arm<'a> {
    fn parse(block: &'a Block) -> Result<Self, &'static str> {
        let [stmt] = block.stmts.as_slice() else {
            return Err("Each arm must contain one expression or statement.");
        };
        match &stmt.kind {
            StmtKind::Expr(expr) | StmtKind::Semi(expr) if matches!(expr.kind, ExprKind::Ret(_)) => {
                Ok(Self::Exit(expr))
            }
            StmtKind::Semi(expr) if matches!(expr.kind, ExprKind::Call(..)) => Ok(Self::Work(expr)),
            StmtKind::Expr(expr) if matches!(expr.kind, ExprKind::If(..)) => Ok(Self::Tree(expr, Position::Branch)),
            StmtKind::Expr(expr) => Ok(Self::Value(expr)),
            StmtKind::Let(_) | StmtKind::Item(_) | StmtKind::Semi(_) | StmtKind::Empty | StmtKind::MacCall(_) => {
                Err(UNSUPPORTED)
            }
        }
    }

    const fn simple(self) -> bool {
        matches!(self, Self::Value(expr) if matches!(expr.kind, ExprKind::Lit(_) | ExprKind::Path(..) | ExprKind::Field(..)))
    }

    fn constructor(self, name: &str) -> Option<&'a Expr> {
        let Self::Value(expr) = self else { return None };
        let ExprKind::Call(func, args) = &expr.kind else {
            return None;
        };
        if args.len() != 1 || identifier(func)?.as_str() != name {
            return None;
        }
        args.first().map(Box::as_ref)
    }

    fn is_result_pair(self, second: Self) -> bool {
        (self.constructor("Ok").is_some() && second.constructor("Err").is_some())
            || (self.constructor("Err").is_some() && second.constructor("Ok").is_some())
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Finish {
    Return,
    Keep,
}
