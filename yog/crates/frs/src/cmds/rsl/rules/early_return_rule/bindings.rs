use std::collections::HashMap;

use syn::Block;
use syn::Expr;
use syn::ExprAsync;
use syn::ExprClosure;
use syn::FnArg;
use syn::GenericArgument;
use syn::Ident;
use syn::Item;
use syn::Pat;
use syn::PatIdent;
use syn::PathArguments;
use syn::ReturnType;
use syn::Signature;
use syn::Type;
use syn::ext::IdentExt;
use syn::visit;
use syn::visit::Visit;

#[derive(Default)]
pub struct Bindings {
    pub output: Output,
    inputs: HashMap<Ident, Option<String>>,
    declarations: HashMap<Ident, usize>,
    names: HashMap<Ident, usize>,
}

impl Bindings {
    pub fn function(sig: &Signature, generics: &[Ident]) -> Self {
        let mut bindings = Self {
            output: Output::parse(&sig.output, Output::Unit, generics),
            ..Self::default()
        };

        for arg in &sig.inputs {
            if let FnArg::Typed(input) = arg {
                bindings.parameter(&input.pat, Some(&input.ty));
            }
        }

        bindings
    }

    pub fn closure(closure: &ExprClosure, generics: &[Ident]) -> Self {
        let mut bindings = Self {
            output: Output::parse(&closure.output, Output::Inferred, generics),
            ..Self::default()
        };

        for input in &closure.inputs {
            if let Pat::Type(typed) = input {
                bindings.parameter(&typed.pat, Some(&typed.ty));
            } else {
                bindings.parameter(input, None);
            }
        }

        bindings
    }

    pub fn typed(&self, name: &Ident, ty: &str) -> bool {
        self.unique(name) && self.inputs.get(&name.unraw()).and_then(Option::as_deref) == Some(ty)
    }

    pub fn unique(&self, name: &Ident) -> bool {
        self.declarations.get(&name.unraw()) == Some(&1)
    }

    pub fn analyze(&mut self, block: &Block) {
        self.visit_block(block);

        for stmt in &block.stmts {
            if let syn::Stmt::Local(local) = stmt
                && let Some(name) = plain(&local.pat)
                && local.init.as_ref().is_some_and(|init| init.diverge.is_none())
            {
                self.inputs.entry(name.unraw()).or_default();
            }
        }
    }

    pub fn scrutinee(&self, name: &Ident) -> bool {
        self.unique(name) && self.inputs.contains_key(&name.unraw())
    }

    pub fn fresh(&self, name: &Ident, success: &Block) -> bool {
        let mut branch = Self::default();
        branch.visit_block(success);
        let key = name.unraw();

        self.unique(name)
            && self.names.get(&key).copied() == branch.names.get(&key).copied().unwrap_or_default().checked_add(1)
    }

    fn parameter(&mut self, pat: &Pat, ty: Option<&Type>) {
        self.visit_pat(pat);

        if let Some(name) = plain(pat) {
            self.inputs.insert(name.unraw(), ty.and_then(type_name));
        }
    }
}

impl<'ast> Visit<'ast> for Bindings {
    // A shadowing parameter in another return boundary does not change this body's bindings.
    fn visit_item(&mut self, _: &'ast Item) {}

    fn visit_expr_closure(&mut self, _: &'ast ExprClosure) {}

    fn visit_expr_async(&mut self, _: &'ast ExprAsync) {}

    fn visit_ident(&mut self, name: &'ast Ident) {
        let count = self.names.entry(name.unraw()).or_default();
        *count = count.saturating_add(1);
    }

    fn visit_pat_ident(&mut self, pat: &'ast PatIdent) {
        let count = self.declarations.entry(pat.ident.unraw()).or_default();
        *count = count.saturating_add(1);

        visit::visit_pat_ident(self, pat);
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
    Custom(String),
}

impl Output {
    fn parse(output: &ReturnType, default: Self, generics: &[Ident]) -> Self {
        let ReturnType::Type(_, ty) = output else {
            return default;
        };

        if matches!(&**ty, Type::Tuple(tuple) if tuple.elems.is_empty()) {
            return Self::Unit;
        }

        if matches!(&**ty, Type::Infer(_)) {
            return Self::Inferred;
        }

        // A type parameter can shadow even a primitive name such as i32.
        let generic = |ty: &Type| type_name(ty).is_some_and(|name| generics.iter().any(|id| id.unraw() == name));

        if generic(ty) {
            return Self::Unsupported;
        }

        if type_name(ty).as_deref() == Some("Self") {
            return Self::SelfType;
        }

        if scalar(ty) {
            return Self::Scalar;
        }

        let Type::Path(path) = &**ty else {
            return Self::Unsupported;
        };

        let Some(segment) = path.path.segments.first() else {
            return Self::Unsupported;
        };

        if path.qself.is_some() || path.path.leading_colon.is_some() || path.path.segments.len() != 1 {
            return Self::Unsupported;
        }

        let PathArguments::AngleBracketed(args) = &segment.arguments else {
            return Self::Unsupported;
        };

        let mut args = args.args.iter();

        let Some(GenericArgument::Type(first)) = args.next() else {
            return Self::Unsupported;
        };

        if generic(first) {
            return Self::Unsupported;
        }

        if segment.ident.unraw() == "Option" && args.len() == 0 && type_name(first).as_deref() == Some("Self") {
            return Self::OptionalSelf;
        }

        if !scalar(first) {
            return Self::Unsupported;
        }

        match (segment.ident.unraw().to_string().as_str(), args.next(), args.next()) {
            ("Option", None, None) => Self::Option,
            ("Result", Some(GenericArgument::Type(error)), None) if generic(error) => Self::Unsupported,
            ("Result", Some(GenericArgument::Type(error)), None) if scalar(error) => Self::Result,
            ("Result", Some(GenericArgument::Type(error)), None) => {
                type_name(error).map_or(Self::Unsupported, Self::Custom)
            }
            _ => Self::Unsupported,
        }
    }
}

pub fn plain(pat: &Pat) -> Option<&Ident> {
    let Pat::Ident(pat) = pat else { return None };

    (pat.by_ref.is_none() && pat.mutability.is_none() && pat.subpat.is_none()).then_some(&pat.ident)
}

pub fn identifier(expr: &Expr) -> Option<&Ident> {
    let Expr::Path(p) = expr else { return None };

    if p.qself.is_some() {
        return None;
    }

    p.path.get_ident()
}

fn type_name(ty: &Type) -> Option<String> {
    let Type::Path(path) = ty else { return None };

    if path.qself.is_some() {
        return None;
    }

    Some(path.path.get_ident()?.unraw().to_string())
}

fn scalar(ty: &Type) -> bool {
    matches!(
        type_name(ty).as_deref(),
        Some(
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
    )
}
