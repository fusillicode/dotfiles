use std::collections::HashMap;

use rustc_ast::AngleBracketedArg;
use rustc_ast::BindingMode;
use rustc_ast::Block;
use rustc_ast::Expr;
use rustc_ast::ExprKind;
use rustc_ast::FnDecl;
use rustc_ast::FnRetTy;
use rustc_ast::GenericArg;
use rustc_ast::GenericArgs;
use rustc_ast::Item;
use rustc_ast::LocalKind;
use rustc_ast::Pat;
use rustc_ast::PatKind;
use rustc_ast::StmtKind;
use rustc_ast::Ty;
use rustc_ast::TyKind;
use rustc_ast::visit;
use rustc_ast::visit::Visitor;
use rustc_span::Ident;
use rustc_span::Symbol;

#[derive(Default)]
pub struct Bindings {
    pub output: Output,
    inputs: HashMap<Symbol, Option<Symbol>>,
    declarations: HashMap<Symbol, usize>,
    names: HashMap<Symbol, usize>,
}

impl Bindings {
    pub fn new(decl: &FnDecl, default: Output) -> Self {
        let mut bindings = Self {
            output: Output::parse(&decl.output, default),
            ..Self::default()
        };
        for param in &decl.inputs {
            bindings.visit_pat(&param.pat);
            if let Some(name) = plain(&param.pat) {
                bindings.inputs.insert(name, type_name(&param.ty));
            }
        }
        bindings
    }

    pub fn typed(&self, name: Symbol, ty: Symbol) -> bool {
        self.unique(name) && self.inputs.get(&name) == Some(&Some(ty))
    }

    pub fn unique(&self, name: Symbol) -> bool {
        self.declarations.get(&name) == Some(&1)
    }

    pub fn analyze(&mut self, block: &Block) {
        self.visit_block(block);
        for stmt in &block.stmts {
            if let StmtKind::Let(local) = &stmt.kind
                && let Some(name) = plain(&local.pat)
                && matches!(local.kind, LocalKind::Init(_))
            {
                self.inputs.entry(name).or_default();
            }
        }
    }

    pub fn scrutinee(&self, name: Symbol) -> bool {
        self.unique(name) && self.inputs.contains_key(&name)
    }

    pub fn fresh(&self, name: Symbol, success: &Block) -> bool {
        let mut branch = Self::default();
        branch.visit_block(success);
        self.unique(name)
            && self.names.get(&name).copied() == branch.names.get(&name).copied().unwrap_or_default().checked_add(1)
    }
}

// Count declarations before cfg expansion. A different configuration can
// depend on the condition to infer the type of a same-named local.
impl<'ast> Visitor<'ast> for Bindings {
    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if !matches!(expr.kind, ExprKind::Closure(_) | ExprKind::Gen(..)) {
            visit::walk_expr(self, expr);
        }
    }

    fn visit_ident(&mut self, name: &Ident) {
        let count = self.names.entry(name.name).or_default();
        *count = count.saturating_add(1);
    }

    fn visit_pat(&mut self, pat: &'ast Pat) {
        if let PatKind::Ident(_, name, _) = pat.kind {
            let count = self.declarations.entry(name.name).or_default();
            *count = count.saturating_add(1);
        }
        visit::walk_pat(self, pat);
    }
}

#[derive(Default)]
pub enum Output {
    #[default]
    Inferred,
    Unit,
    Unsupported,
    SelfType,
    OptionalSelf,
    Scalar,
    Option,
    Result,
    Custom(Symbol),
}

impl Output {
    // Limit rendering to explicit source forms. The late pass checks resolved types.
    fn parse(output: &FnRetTy, default: Self) -> Self {
        let FnRetTy::Ty(ty) = output else { return default };
        if matches!(&ty.kind, TyKind::Tup(fields) if fields.is_empty()) {
            return Self::Unit;
        }
        if matches!(ty.kind, TyKind::Infer) {
            return Self::Inferred;
        }
        if let Some(name) = type_name(ty) {
            return match name.as_str() {
                "Self" => Self::SelfType,
                _ if scalar(name) => Self::Scalar,
                _ => Self::Unsupported,
            };
        }
        let TyKind::Path(None, path) = &ty.kind else {
            return Self::Unsupported;
        };
        let [segment] = path.segments.as_slice() else {
            return Self::Unsupported;
        };
        let Some(GenericArgs::AngleBracketed(args)) = segment.args.as_deref() else {
            return Self::Unsupported;
        };
        let mut types = args.args.iter().map(|arg| match arg {
            AngleBracketedArg::Arg(GenericArg::Type(ty)) => type_name(ty),
            AngleBracketedArg::Arg(_) | AngleBracketedArg::Constraint(_) => None,
        });
        let Some(Some(first)) = types.next() else {
            return Self::Unsupported;
        };
        match (segment.ident.name.as_str(), first.as_str(), types.next(), types.next()) {
            ("Option", "Self", None, None) => Self::OptionalSelf,
            ("Option", _, None, None) if scalar(first) => Self::Option,
            ("Result", _, Some(Some(error)), None) if scalar(first) && scalar(error) => Self::Result,
            ("Result", _, Some(Some(error)), None) if scalar(first) => Self::Custom(error),
            _ => Self::Unsupported,
        }
    }
}

pub const fn plain(pat: &Pat) -> Option<Symbol> {
    let PatKind::Ident(BindingMode::NONE, name, None) = pat.kind else {
        return None;
    };
    Some(name.name)
}

pub fn identifier(expr: &Expr) -> Option<Symbol> {
    let ExprKind::Path(None, path) = &expr.kind else {
        return None;
    };
    Some(path.as_single_argless_ident()?.name)
}

fn type_name(ty: &Ty) -> Option<Symbol> {
    let TyKind::Path(None, path) = &ty.kind else {
        return None;
    };
    Some(path.as_single_argless_ident()?.name)
}

fn scalar(name: Symbol) -> bool {
    matches!(
        name.as_str(),
        "bool"
            | "char"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
            | "usize"
            | "f32"
            | "f64"
    )
}
