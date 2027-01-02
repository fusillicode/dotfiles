//! Capitalize messages using the macro and attribute tokens written in the source.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;

use rustc_ast::AttrArgs;
use rustc_ast::AttrKind;
use rustc_ast::Attribute;
use rustc_ast::BlockCheckMode;
use rustc_ast::BorrowKind;
use rustc_ast::Crate;
use rustc_ast::Expr;
use rustc_ast::ExprKind;
use rustc_ast::LitKind;
use rustc_ast::MacCall;
use rustc_ast::NodeId;
use rustc_ast::StmtKind;
use rustc_ast::StrStyle;
use rustc_ast::token;
use rustc_ast::tokenstream::TokenStream;
use rustc_ast::tokenstream::TokenTree;
use rustc_errors::Applicability;
use rustc_errors::DiagCtxt;
use rustc_errors::DiagDecorator;
use rustc_errors::emitter::SilentEmitter;
use rustc_lint::EarlyContext;
use rustc_lint::EarlyLintPass;
use rustc_lint::Lint;
use rustc_lint::LintContext;
use rustc_lint::LintStore;
use rustc_parse::parser::Parser;
use rustc_parse::parser::Recovery;
use rustc_session::parse::ParseSess;
use rustc_span::BytePos;
use rustc_span::Span;

use crate::local_span;
use crate::source_placements;

rustc_lint::declare_lint! {
    pub RSL_ERROR_MESSAGE_CASE,
    Warn,
    "capitalize written error messages",
}

rustc_lint::declare_lint! {
    pub RSL_LOG_MESSAGE_CASE,
    Warn,
    "capitalize written log messages",
}

rustc_lint::impl_lint_pass!(Written => []);
rustc_lint::impl_lint_pass!(Active => [RSL_ERROR_MESSAGE_CASE, RSL_LOG_MESSAGE_CASE]);

type Files = Arc<Mutex<BTreeMap<BytePos, BTreeMap<BytePos, Capitalization>>>>;

pub fn register(store: &mut LintStore) {
    let files = Files::default();
    let written = Arc::clone(&files);

    store.register_lints(&Active::lint_vec());

    store.register_pre_expansion_lint_pass(Box::new(move || {
        Box::new(Written {
            files: Arc::clone(&written),
            attribute: None,
        })
    }));

    store.register_early_lint_pass(Box::new(move || Box::new(Active(Arc::clone(&files)))));
}

struct Written {
    files: Files,
    attribute: Option<Span>,
}

impl EarlyLintPass for Written {
    fn check_mac(&mut self, cx: &EarlyContext<'_>, mac: &MacCall) {
        let Some(segment) = mac.path.segments.last() else {
            return;
        };

        let name = segment.ident.name.as_str();

        let lint = match name {
            "report" | "bail" | "anyhow" => RSL_ERROR_MESSAGE_CASE,
            "trace" | "debug" | "info" | "warn" | "error" => RSL_LOG_MESSAGE_CASE,
            _ => return,
        };

        if self.attribute.is_some_and(|attr| attr.contains(mac.path.span))
            || cx.get_lint_level_spec(lint).is_allow()
            || !local_span(cx, mac.path.span)
            || !spells(cx, segment.ident.span, name)
        {
            return;
        }

        if let Some((literal, span)) = macro_message(cx, lint, &mac.args.tokens) {
            self.collect(cx, lint, literal, span);
        }
    }

    fn check_attribute(&mut self, cx: &EarlyContext<'_>, attr: &Attribute) {
        if !local_span(cx, attr.span) || self.attribute.is_some_and(|outer| outer.contains(attr.span)) {
            return;
        }

        // The visitor enters the attribute before walking any expressions in it.
        // Message macros in attribute values are outside both rules.
        self.attribute = Some(attr.span);

        if cx.get_lint_level_spec(RSL_ERROR_MESSAGE_CASE).is_allow() {
            return;
        }

        if let AttrKind::Normal(attr) = &attr.kind
            && let [segment] = attr.item.path.segments.as_slice()
            && segment.ident.name.as_str() == "error"
            && spells(cx, segment.ident.span, "error")
            && let AttrArgs::Delimited(args) = &attr.item.args
            && let Some((literal, span)) = first_literal(&args.tokens)
        {
            self.collect(cx, RSL_ERROR_MESSAGE_CASE, literal, span);
        }
    }
}

impl Written {
    fn collect(&self, cx: &EarlyContext<'_>, lint: &'static Lint, literal: token::Lit, span: Span) {
        if !local_span(cx, span) {
            return;
        }

        let Some((initial, replacement)) = capitalize(cx, literal, span) else {
            return;
        };

        let file = cx.sess().source_map().lookup_source_file(span.lo());

        self.files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(file.start_pos)
            .or_default()
            .insert(
                span.lo(),
                Capitalization {
                    lint,
                    span,
                    initial,
                    replacement,
                },
            );
    }
}

struct Active(Files);

impl EarlyLintPass for Active {
    fn check_crate(&mut self, cx: &EarlyContext<'_>, krate: &Crate) {
        let enabled = Self::lint_vec()
            .into_iter()
            .filter(|lint| !cx.get_lint_level_spec(lint).is_allow())
            .collect::<Vec<_>>();

        if enabled.is_empty() {
            return;
        }

        let files = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));

        source_placements::for_each(cx, krate, |span, id, written| {
            for &lint in &enabled {
                cover(cx, lint, span, id);
            }

            if written {
                let file = cx.sess().source_map().lookup_source_file(span.lo());

                if let Some(messages) = files.get(&file.start_pos) {
                    for message in messages.values() {
                        message.emit(cx, id);
                    }
                }
            }
        });
    }
}

fn cover(cx: &EarlyContext<'_>, lint: &'static Lint, span: Span, id: NodeId) {
    cx.emit_span_lint(
        lint,
        span,
        DiagDecorator(|diag| {
            diag.primary_message("rsl source coverage");
            diag.note(format!("rsl module {}", id.as_u32()));
        }),
    );
}

struct Capitalization {
    lint: &'static Lint,
    span: Span,
    initial: Span,
    replacement: String,
}

impl Capitalization {
    fn emit(&self, cx: &EarlyContext<'_>, id: NodeId) {
        cx.emit_span_lint(
            self.lint,
            self.span,
            DiagDecorator(|diag| {
                diag.primary_message("capitalize the message");
                diag.note(format!("rsl module {}", id.as_u32()));
                diag.note("rsl safety ordinary");

                diag.span_suggestion(
                    self.initial,
                    "Capitalize the initial character",
                    self.replacement.clone(),
                    Applicability::MachineApplicable,
                );
            }),
        );
    }
}

fn macro_message(cx: &EarlyContext<'_>, lint: &'static Lint, tokens: &TokenStream) -> Option<(token::Lit, Span)> {
    let tokens = tokens.iter().cloned().collect::<Vec<_>>();

    // Field syntax need not parse as Rust. Isolate speculative diagnostics
    // from the real session and require the whole argument to parse.
    let parse_session = ParseSess::with_dcx(
        DiagCtxt::new(Box::new(SilentEmitter)),
        cx.sess().psess.clone_source_map(),
    );

    let mut args =
        tokens.split(|tree| matches!(tree, TokenTree::Token(t, _) if matches!(t.kind, token::Comma | token::Semi)));

    if std::ptr::eq(lint, RSL_ERROR_MESSAGE_CASE) {
        let first = parse_argument(&parse_session, args.next()?)?;

        return message(cx, &first);
    }

    // A computed template or non-string literal consumes the message slot.
    let template = args
        .filter_map(|arg| parse_argument(&parse_session, arg))
        .find(|expr| matches!(expr.kind, ExprKind::MacCall(_) | ExprKind::Lit(_)))?;

    message(cx, &template)
}

fn parse_argument(session: &ParseSess, tokens: &[TokenTree]) -> Option<Box<Expr>> {
    if tokens.is_empty() {
        return None;
    }

    let mut parser = Parser::new(session, TokenStream::new(tokens.to_vec()), None).recovery(Recovery::Forbidden);

    let parsed = match parser.parse_expr() {
        Ok(expr) => Some(expr),
        Err(error) => {
            error.cancel();

            None
        }
    };

    if session.dcx().has_errors().is_some() {
        session.dcx().reset_err_count();

        return None;
    }

    parsed.filter(|_| parser.token.kind == token::Eof)
}

fn message(cx: &EarlyContext<'_>, mut expr: &Expr) -> Option<(token::Lit, Span)> {
    loop {
        if let ExprKind::Lit(literal) = expr.kind {
            return Some((literal, expr.span));
        }

        if let ExprKind::MacCall(mac) = &expr.kind {
            let ident = mac.path.segments.last()?.ident;

            return (ident.name.as_str() == "format" && spells(cx, ident.span, "format"))
                .then(|| first_literal(&mac.args.tokens))?;
        }

        if let ExprKind::Paren(inner) | ExprKind::AddrOf(BorrowKind::Ref, _, inner) = &expr.kind {
            expr = inner;
        } else if let ExprKind::Block(block, _) = &expr.kind
            && matches!(block.rules, BlockCheckMode::Default)
            && let StmtKind::Expr(tail) = &block.stmts.last()?.kind
        {
            expr = tail;
        } else {
            return None;
        }
    }
}

fn first_literal(tokens: &TokenStream) -> Option<(token::Lit, Span)> {
    let TokenTree::Token(token, _) = tokens.iter().next()? else {
        return None;
    };

    let token::Literal(literal) = token.kind else {
        return None;
    };

    Some((literal, token.span))
}

fn spells(cx: &EarlyContext<'_>, span: Span, spelling: &str) -> bool {
    cx.sess()
        .source_map()
        .span_to_snippet(span)
        .is_ok_and(|source| source == spelling)
}

fn capitalize(cx: &EarlyContext<'_>, literal: token::Lit, span: Span) -> Option<(Span, String)> {
    if !matches!(literal.kind, token::Str | token::StrRaw(_)) {
        return None;
    }

    let LitKind::Str(value, style) = LitKind::from_token_lit(literal).ok()? else {
        return None;
    };

    let first = value.as_str().chars().next().filter(|ch| ch.is_lowercase())?;
    let uppercase = first.to_uppercase();

    if uppercase.clone().eq(std::iter::once(first)) {
        return None;
    }

    let body = literal.symbol.as_str();

    let (opening, spelling) = match style {
        StrStyle::Cooked => {
            let mut initial = body;

            while let Some(rest) = initial.strip_prefix("\\\n") {
                initial = rest.trim_start_matches([' ', '\t', '\r', '\n']);
            }

            (1, initial)
        }
        StrStyle::Raw(hashes) => (usize::from(hashes).checked_add(2)?, body),
    };

    let snippet = cx.sess().source_map().span_to_snippet(span).ok()?;

    if snippet.get(opening..opening.checked_add(body.len())?)? != body {
        return None;
    }

    // Rustc decoded the character. Replace only the bytes that spell it.
    let width = if spelling.starts_with(first) {
        first.len_utf8()
    } else if let Some(hex) = spelling.strip_prefix("\\x") {
        hex.get(..2)?.len().checked_add(2)?
    } else {
        spelling.strip_prefix("\\u{")?.find('}')?.checked_add(4)?
    };

    let start = opening.checked_add(body.len().checked_sub(spelling.len())?)?;
    let lo = span.lo().0.checked_add(u32::try_from(start).ok()?)?;
    let hi = lo.checked_add(u32::try_from(width).ok()?)?;

    Some((span.with_lo(BytePos(lo)).with_hi(BytePos(hi)), uppercase.to_string()))
}
