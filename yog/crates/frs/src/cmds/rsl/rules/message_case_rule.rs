//! Capitalize the first letter of literal error and log messages, including format! templates.
//! Only #\[error\] and error macros identify errors. Methods like expect can also match parser tokens.
//! Leave dynamic messages, leading placeholders, structured fields and format arguments alone.

use proc_macro2::Span;
use proc_macro2::TokenStream;
use proc_macro2::TokenTree;
use syn::Attribute;
use syn::Expr;
use syn::Lit;
use syn::LitStr;
use syn::Macro;
use syn::Meta;
use syn::Stmt;
use syn::visit::Visit;

use crate::cmds::rsl::analysis::RuleChange;
use crate::cmds::rsl::analysis::RulePlan;
use crate::cmds::rsl::engine::FileContext;
use crate::cmds::rsl::rules::Rule;
use crate::cmds::rsl::source::SourceEditor;

#[derive(Clone, Copy)]
pub(super) enum MessageCaseRule {
    Error,
    Log,
}

impl MessageCaseRule {
    fn matches_macro(self, name: &str) -> bool {
        match self {
            Self::Error => matches!(name, "report" | "bail" | "anyhow"),
            Self::Log => matches!(name, "trace" | "debug" | "info" | "warn" | "error"),
        }
    }

    // Groups keep nested commas together. Only standalone arguments can be messages.
    fn macro_message(self, mac: &Macro) -> Option<LitStr> {
        let name = &mac.path.segments.last()?.ident;

        if !self.matches_macro(&name.to_string()) {
            return None;
        }

        let tokens: Vec<_> = mac.tokens.clone().into_iter().collect();

        for argument in tokens.split(|token| matches!(token, TokenTree::Punct(p) if matches!(p.as_char(), ',' | ';'))) {
            let expr = syn::parse2::<Expr>(argument.iter().cloned().collect()).ok();

            // A computed template such as concat!(...) still consumes the following arguments.
            if matches!(self, Self::Error) || matches!(expr, Some(Expr::Macro(_) | Expr::Lit(_))) {
                return message(&expr?);
            }
        }

        None
    }
}

impl Rule for MessageCaseRule {
    fn id(&self) -> &'static str {
        match self {
            Self::Error => "error-message-case",
            Self::Log => "log-message-case",
        }
    }

    fn analyze<'source>(&self, ctx: &mut FileContext<'source>) -> rootcause::Result<RulePlan<'source>> {
        let mut messages = Messages {
            rule: *self,
            literals: Vec::new(),
        };

        messages.visit_file(ctx.file);

        let mut plan = RulePlan::new(ctx.source);

        for literal in messages.literals {
            if let Some(replacement) = capitalize(&literal, &plan.edits) {
                plan.replace(&Capitalization(literal.span()), replacement)?;
            }
        }

        Ok(plan)
    }
}

fn capitalize(literal: &LitStr, edits: &SourceEditor<'_>) -> Option<String> {
    let value = literal.value();
    let first = value.chars().next().filter(|ch| ch.is_lowercase())?;
    let uppercase = first.to_uppercase().to_string();

    if uppercase == first.to_string() {
        return None;
    }

    // Preserve raw delimiters and escape spelling unless the initial itself is escaped.
    let span = literal.span();
    let original = edits.source_range(edits.span_range(span));
    let (prefix, body) = original.split_once('"')?;

    if let Some(rest) = body.strip_prefix(first) {
        return Some(format!("{prefix}\"{uppercase}{rest}"));
    }

    let text = value.replacen(first, &uppercase, 1);

    Some(LitStr::new(&text, span).token().to_string())
}

struct Capitalization(Span);

impl RuleChange for Capitalization {
    fn span(&self) -> Span {
        self.0
    }

    fn description(&self) -> String {
        "capitalize the message".to_owned()
    }
}

struct Messages {
    rule: MessageCaseRule,
    literals: Vec<LitStr>,
}

impl<'ast> Visit<'ast> for Messages {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if matches!(self.rule, MessageCaseRule::Error)
            && attr.path().is_ident("error")
            && let Meta::List(list) = &attr.meta
        {
            self.literals.extend(first_literal(list.tokens.clone()));
        }
    }

    fn visit_macro(&mut self, mac: &'ast Macro) {
        self.literals.extend(self.rule.macro_message(mac));
    }
}

fn message(expr: &Expr) -> Option<LitStr> {
    if let Expr::Lit(literal) = expr
        && let Lit::Str(text) = &literal.lit
    {
        return Some(text.clone());
    }

    if let Expr::Macro(expr) = expr
        && expr.mac.path.segments.last()?.ident == "format"
    {
        return first_literal(expr.mac.tokens.clone());
    }

    if let Expr::Block(block) = expr
        && let Stmt::Expr(tail, None) = block.block.stmts.last()?
    {
        return message(tail);
    }

    if let Expr::Paren(expr) = expr {
        return message(&expr.expr);
    }

    if let Expr::Reference(expr) = expr {
        return message(&expr.expr);
    }

    None
}

fn first_literal(tokens: TokenStream) -> Option<LitStr> {
    syn::parse2(tokens.into_iter().next()?.into()).ok()
}
