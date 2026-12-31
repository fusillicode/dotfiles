use proc_macro2::Span;
use syn::Attribute;
use syn::Block;
use syn::Expr;
use syn::ExprCall;
use syn::ExprIf;
use syn::ExprLet;
use syn::ExprReturn;
use syn::Lit;
use syn::Pat;
use syn::Stmt;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::visit::Visit;

use crate::cmds::rsl::rules::early_return_rule::Candidate;
use crate::cmds::rsl::rules::early_return_rule::Position;
use crate::cmds::rsl::rules::early_return_rule::Replacement;
use crate::cmds::rsl::rules::early_return_rule::Rewrite;
use crate::cmds::rsl::rules::early_return_rule::bindings::Bindings;
use crate::cmds::rsl::rules::early_return_rule::bindings::Output;
use crate::cmds::rsl::rules::early_return_rule::bindings::identifier;
use crate::cmds::rsl::rules::early_return_rule::bindings::plain;
use crate::cmds::rsl::source::SourceEditor;

const UNSUPPORTED: &str = "Branch syntax or result type is outside the supported subset.";

const INVERSION: &str = "Negating this condition could change type inference.";

pub struct Renderer<'a, 's> {
    pub source: &'a SourceEditor<'s>,
    pub bindings: &'a Bindings,
}

impl<'s> Renderer<'_, 's> {
    pub fn rewrite(&self, candidate: &Candidate<'_>) -> Result<Replacement, &'static str> {
        let tree = candidate.tree;

        if self.has_comments_or_attributes(tree) {
            return Err("The conditional contains comments or attributes.");
        }

        let mut result = self.flatten(tree, candidate.position, Finish::Keep)?;

        let block =
            syn::parse_str::<Block>(&format!("{{ {result} }}")).map_err(|_| "The replacement could not be parsed.")?;

        // An existing statement semicolon lies outside the expression span.
        if candidate.terminated && result.ends_with(';') {
            result.pop();
        }

        Ok(Replacement {
            text: result,
            tail_call: matches!(block.stmts.last(), Some(Stmt::Expr(Expr::Call(_), None))),
        })
    }

    fn has_comments_or_attributes(&self, tree: &ExprIf) -> bool {
        let mut remaining = self.source.span_range(tree.span());

        let text = self.source.source_range(remaining.clone());

        if !text.contains('#') && !contains_comment_marker(text) {
            return false;
        }

        // Comments are absent from the syntax tree. Check the original source
        // between literals so escapes and raw string delimiters stay opaque.
        let mut syntax = ConditionalSyntax::default();
        syntax.visit_expr_if(tree);

        if syntax.has_attributes {
            return true;
        }

        for span in syntax.literals {
            let literal = self.source.span_range(span);

            if contains_comment_marker(self.source.source_range(remaining.start..literal.start)) {
                return true;
            }

            remaining.start = literal.end;
        }

        contains_comment_marker(self.source.source_range(remaining))
    }

    fn text(&self, node: &impl Spanned) -> &'s str {
        self.source.source_range(self.source.span_range(node.span()))
    }

    fn flatten(&self, tree: &ExprIf, position: Position, finish: Finish) -> Rewrite {
        let (_, other) = tree.else_branch.as_ref().ok_or(UNSUPPORTED)?;
        let first = Arm::parse(&tree.then_branch)?;

        let last = if let Expr::Block(block) = &**other
            && block.label.is_none()
        {
            Arm::parse(&block.block)?
        } else if let Expr::If(chain) = &**other {
            Arm::Tree(chain, Position::Chain)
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

        if let Expr::Let(pattern) = &*tree.cond {
            if position != Position::Tail {
                return Err(UNSUPPORTED);
            }

            return self.pattern(tree, pattern, first, last);
        }

        if !self.condition(&tree.cond) {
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

        if !has_continuation && matches!(first, Arm::Work(_)) && matches!(last, Arm::Exit(exit) if exit.expr.is_none())
        {
            let work = self.arm(first, Finish::Keep)?;
            // Both paths must exit before a parent guard's fallback.
            let end = if finish == Finish::Return { "\nreturn;" } else { "" };

            return Ok(format!("if {} {{ {work} }}{end}", self.text(&tree.cond)));
        }

        let invert = has_continuation && matches!(last, Arm::Exit(_));

        let (guard, rest) = if invert { (last, first) } else { (first, last) };
        let condition = self.guard(&tree.cond, invert)?;
        let early = self.arm(guard, Finish::Return)?;
        let tail = self.arm(rest, finish)?;

        Ok(format!("if {condition} {{ {early} }}\n{tail}"))
    }

    fn pattern(&self, tree: &ExprIf, test: &ExprLet, success: Arm<'_>, failure: Arm<'_>) -> Rewrite {
        let Pat::TupleStruct(tuple) = &*test.pat else {
            return Err(UNSUPPORTED);
        };

        if tuple.qself.is_some()
            || tuple.path.get_ident().is_none_or(|id| id.unraw() != "Some")
            || tuple.elems.len() != 1
        {
            return Err(UNSUPPORTED);
        }

        let binding = tuple.elems.first().and_then(plain).ok_or(UNSUPPORTED)?;
        let input = identifier(&test.expr).ok_or("A temporary scrutinee could change drop timing.")?;

        if !self.bindings.scrutinee(input) || !self.bindings.fresh(binding, &tree.then_branch) {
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

        Ok(format!("{} else {{ {exit} }};\n{body}", self.text(test)))
    }

    fn guard(&self, expr: &Expr, invert: bool) -> Rewrite {
        if !invert {
            return Ok(self.text(expr).to_owned());
        }

        // ACK: A preceding macro can shadow a bool parameter without a visible
        // declaration. Inverting that binding can break type inference (E0284).
        if matches!(expr, Expr::Lit(lit) if matches!(lit.lit, Lit::Bool(_)))
            || identifier(expr).is_some_and(|id| self.bindings.typed(id, "bool"))
        {
            return Ok(format!("!{}", self.text(expr)));
        }

        Err(INVERSION)
    }

    fn condition(&self, expr: &Expr) -> bool {
        if let Expr::Field(field) = expr {
            return self.condition(&field.base);
        }

        if let Expr::MethodCall(call) = expr {
            // A const generic argument can contain a function with its own edits.
            return call.turbofish.is_none()
                && self.condition(&call.receiver)
                && call.args.iter().all(|arg| self.condition(arg));
        }

        if let Expr::Binary(binary) = expr {
            return self.condition(&binary.left) && self.condition(&binary.right);
        }

        if let Expr::Unary(unary) = expr {
            return matches!(unary.op, syn::UnOp::Not(_)) && self.condition(&unary.expr);
        }

        if let Expr::Paren(paren) = expr {
            return self.condition(&paren.expr);
        }

        matches!(expr, Expr::Lit(_)) || plain_path(expr) || matches!(expr, Expr::Call(call) if self.direct_call(call))
    }

    fn arm(&self, arm: Arm<'_>, finish: Finish) -> Rewrite {
        // ACK: Syntax alone cannot tell whether f() returns !. Leave unreachable
        // code warnings for otherwise valid returns to rustc.
        match arm {
            Arm::Tree(nested, position) => self.flatten(nested, position, finish),
            Arm::Exit(exit) => {
                if let Some(value) = &exit.expr {
                    self.value(value)?;
                }

                Ok(format!("{};", self.text(exit)))
            }
            Arm::Work(expr) if self.direct_call(expr) => {
                let call = self.text(expr);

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
                let text = self.text(expr);

                match finish {
                    Finish::Return => Ok(format!("return {text};")),
                    Finish::Keep => Ok(text.to_owned()),
                }
            }
        }
    }

    fn argument(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Lit(_)) || identifier(expr).is_some_and(|id| self.bindings.unique(id))
    }

    fn direct_call(&self, call: &ExprCall) -> bool {
        plain_path(&call.func) && call.args.iter().all(|arg| self.argument(arg))
    }

    fn value(&self, expr: &Expr) -> Result<(), &'static str> {
        match &self.bindings.output {
            Output::Unit | Output::Inferred | Output::Unsupported => {
                return Err("The return type is inferred or unsupported.");
            }
            Output::SelfType => return Self::qualified_value(expr, "Self"),
            Output::OptionalSelf => {
                if identifier(expr).is_some_and(|id| id.unraw() == "None") {
                    return Ok(());
                }

                let arg = Arm::Value(expr).constructor("Some").ok_or(UNSUPPORTED)?;

                return Self::qualified_value(arg, "Self");
            }
            Output::Custom(name) => {
                let arm = Arm::Value(expr);

                if let Some(arg) = arm.constructor("Err") {
                    if identifier(arg).is_some_and(|id| self.bindings.typed(id, name)) {
                        return Ok(());
                    }

                    return Self::qualified_value(arg, name);
                }

                if arm.constructor("Ok").is_none() {
                    return Err(UNSUPPORTED);
                }
            }
            Output::Scalar | Output::Option | Output::Result => {}
        }

        if self.argument(expr)
            || identifier(expr).is_some_and(|id| id.unraw() == "None")
            || matches!(expr, Expr::Call(call) if self.direct_call(call))
        {
            return Ok(());
        }

        Err(UNSUPPORTED)
    }

    fn qualified_value(arg: &Expr, name: &str) -> Result<(), &'static str> {
        let Expr::Path(path) = arg else { return Err(UNSUPPORTED) };

        if path.qself.is_none()
            && path.path.leading_colon.is_none()
            && path.path.segments.len() == 2
            && path.path.segments.first().is_some_and(|s| s.ident.unraw() == name)
            && path.path.segments.iter().all(|s| s.arguments.is_none())
        {
            return Ok(());
        }

        Err(UNSUPPORTED)
    }
}

#[derive(Default)]
struct ConditionalSyntax {
    literals: Vec<Span>,
    has_attributes: bool,
}

impl Visit<'_> for ConditionalSyntax {
    fn visit_attribute(&mut self, _: &Attribute) {
        self.has_attributes = true;
    }

    fn visit_lit(&mut self, literal: &Lit) {
        self.literals.push(literal.span());
    }
}

fn plain_path(expr: &Expr) -> bool {
    matches!(expr, Expr::Path(path) if path.qself.is_none() && path.path.segments.iter().all(|s| s.arguments.is_none()))
}

fn contains_comment_marker(text: &str) -> bool {
    text.contains("//") || text.contains("/*")
}

#[derive(Clone, Copy)]
enum Arm<'a> {
    Exit(&'a ExprReturn),
    Work(&'a ExprCall),
    Value(&'a Expr),
    Tree(&'a ExprIf, Position),
}

impl<'a> Arm<'a> {
    const fn parse(block: &'a Block) -> Result<Self, &'static str> {
        let [Stmt::Expr(expr, semi)] = block.stmts.as_slice() else {
            return Err("Each arm must contain one expression or statement.");
        };

        if let Expr::Return(exit) = expr {
            return Ok(Self::Exit(exit));
        }

        if semi.is_some() {
            let Expr::Call(call) = expr else {
                return Err(UNSUPPORTED);
            };

            return Ok(Self::Work(call));
        }

        if let Expr::If(tree) = expr {
            return Ok(Self::Tree(tree, Position::Branch));
        }

        Ok(Self::Value(expr))
    }

    const fn simple(self) -> bool {
        matches!(self, Self::Value(Expr::Lit(_) | Expr::Path(_) | Expr::Field(_)))
    }

    fn constructor(self, name: &str) -> Option<&'a Expr> {
        let Self::Value(Expr::Call(call)) = self else {
            return None;
        };

        if call.args.len() != 1 || identifier(&call.func).is_none_or(|id| id.unraw() != name) {
            return None;
        }

        call.args.first()
    }

    fn is_result_pair(self, second: Self) -> bool {
        (self.constructor("Ok").is_some() && second.constructor("Err").is_some())
            || (self.constructor("Err").is_some() && second.constructor("Ok").is_some())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Finish {
    Return,
    Keep,
}
