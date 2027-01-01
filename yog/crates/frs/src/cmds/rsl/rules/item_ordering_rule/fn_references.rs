//! Syntactic local references, including unexpanded macro arguments.

use rustc_ast::AttrArgs;
use rustc_ast::AttrKind;
use rustc_ast::Attribute;
use rustc_ast::Expr;
use rustc_ast::ExprKind;
use rustc_ast::Fn;
use rustc_ast::Item;
use rustc_ast::MacCall;
use rustc_ast::token::Delimiter;
use rustc_ast::token::TokenKind;
use rustc_ast::tokenstream::TokenStream;
use rustc_ast::tokenstream::TokenTree;
use rustc_ast::visit;
use rustc_ast::visit::Visitor;
use rustc_span::Symbol;
use rustc_span::kw;

#[derive(Clone, Copy)]
pub enum FnPathScope {
    Module,
    Impl,
}

pub fn collect(fun: &Fn, attrs: &[Attribute], scope: FnPathScope) -> Vec<Symbol> {
    let mut references = References {
        scope,
        names: Vec::new(),
    };

    for attr in attrs {
        let AttrKind::Normal(attr) = &attr.kind else { continue };
        let mut path = attr.item.path.segments.iter().map(|seg| seg.ident.name);

        let is_case = match path.next().as_ref().map(Symbol::as_str) {
            Some("case") => true,
            Some("rstest") => path.next().is_some_and(|name| name.as_str() == "case"),
            _ => false,
        };

        if is_case && let AttrArgs::Delimited(args) = &attr.item.args {
            references.scan_tokens(&args.tokens, TokenReferences::Calls);
        }
    }

    if let Some(body) = &fun.body {
        references.visit_block(body);
    }

    references.names
}

#[derive(Clone, Copy)]
enum TokenReferences {
    Calls,
    Names,
}

struct References {
    scope: FnPathScope,
    names: Vec<Symbol>,
}

impl References {
    fn record(&mut self, mut path: impl Iterator<Item = Symbol>) {
        let Some(first) = path.next() else { return };

        let name = match (self.scope, first, path.next()) {
            (FnPathScope::Module, kw::SelfLower, Some(name)) | (FnPathScope::Impl, kw::SelfUpper, Some(name))
                if path.next().is_none() =>
            {
                name
            }
            (FnPathScope::Module, first, None) => first,
            (FnPathScope::Module | FnPathScope::Impl, _, _) => return,
        };

        self.names.push(name);
    }

    fn scan_tokens(&mut self, tokens: &TokenStream, mode: TokenReferences) {
        let mut tokens = tokens.iter().peekable();

        while let Some(tree) = tokens.next() {
            if let TokenTree::Delimited(_, _, _, nested) = tree {
                self.scan_tokens(nested, mode);
                continue;
            }

            let Some(first) = token_kind(tree) else { continue };

            let absolute = first == TokenKind::PathSep;

            let name = if absolute {
                tokens.next_if(|tree| identifier(tree).is_some()).and_then(identifier)
            } else if first == TokenKind::Dollar || (first == TokenKind::Dot && matches!(mode, TokenReferences::Calls))
            {
                let _ = tokens.next_if(|tree| identifier(tree).is_some());
                continue;
            } else {
                identifier(tree)
            };

            let Some(name) = name else { continue };

            let mut path = vec![name];

            while tokens
                .next_if(|tree| token_kind(tree) == Some(TokenKind::PathSep))
                .is_some()
            {
                let Some(next) = tokens.next_if(|tree| identifier(tree).is_some()).and_then(identifier) else {
                    break;
                };

                path.push(next);
            }

            let next = tokens.peek().copied();

            let is_reference = match mode {
                TokenReferences::Names => next.and_then(token_kind) != Some(TokenKind::Bang),
                // ACK:A A generic call in `#[case]` can leave a private helper before its caller.
                // WHY: The missed move is cosmetic. Parsing expressions in these attribute arguments
                // costs more than covering this uncommon form.
                // IF: Explicit generic calls in `#[case]` routinely miss useful reorders in yog.
                TokenReferences::Calls => matches!(next, Some(TokenTree::Delimited(_, _, Delimiter::Parenthesis, _))),
            };

            if !absolute && is_reference {
                self.record(path.into_iter());
            }
        }
    }
}

impl<'ast> Visitor<'ast> for References {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let ExprKind::Call(callee, _) = &expr.kind
            && let ExprKind::Path(None, path) = &callee.kind
            && !path.is_global()
        {
            self.record(path.segments.iter().map(|segment| segment.ident.name));
        }

        visit::walk_expr(self, expr);
    }

    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_mac_call(&mut self, mac: &'ast MacCall) {
        self.scan_tokens(&mac.args.tokens, TokenReferences::Names);
    }
}

const fn token_kind(tree: &TokenTree) -> Option<TokenKind> {
    match tree {
        TokenTree::Token(token, _) => Some(token.kind),
        TokenTree::Delimited(..) => None,
    }
}

const fn identifier(tree: &TokenTree) -> Option<Symbol> {
    if let Some(TokenKind::Ident(name, _)) = token_kind(tree) {
        Some(name)
    } else {
        None
    }
}
