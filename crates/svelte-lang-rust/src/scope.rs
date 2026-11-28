use std::collections::{BTreeMap, HashMap};

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{BinOp, Expr, FnArg, Item, Local, Pat, ReturnType, Stmt, Type};

use svelte_ast::{Diagnostic, ReactiveKind, ReactiveSymbol, Span as AstSpan, SymbolId};

use crate::payload::{ExpressionProjection, RustAccessKind, RustAccessPlan, RustBindingPlan};
use crate::source::SourceMap;

#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub name: String,
    pub symbol: Option<SymbolId>,
    pub mutable: bool,
    pub span: AstSpan,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Scope {
    frames: Vec<HashMap<String, Binding>>,
}

impl Scope {
    pub(crate) fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    pub(crate) fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    pub(crate) fn pop(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    pub(crate) fn declare(&mut self, binding: Binding) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(binding.name.clone(), binding);
        }
    }

    pub(crate) fn lookup(&self, name: &str) -> Option<&Binding> {
        self.frames.iter().rev().find_map(|frame| frame.get(name))
    }

    pub(crate) fn declarations(&self) -> Vec<RustBindingPlan> {
        let mut visible = BTreeMap::new();
        for frame in &self.frames {
            for binding in frame.values() {
                visible.insert(binding.name.clone(), binding);
            }
        }
        visible
            .into_values()
            .map(|binding| RustBindingPlan {
                name: binding.name.clone(),
                symbol: binding.symbol,
                mutable: binding.mutable,
                span: binding.span,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SymbolTable {
    pub symbols: Vec<ReactiveSymbol>,
}

impl SymbolTable {
    pub(crate) fn new() -> Self {
        Self {
            symbols: Vec::new(),
        }
    }

    pub(crate) fn get(&self, id: SymbolId) -> Option<&ReactiveSymbol> {
        self.symbols.iter().find(|symbol| symbol.id == id)
    }

    pub(crate) fn allocate(&mut self, symbol: ReactiveSymbol) -> SymbolId {
        let id = SymbolId(self.symbols.len() as u32);
        debug_assert_eq!(symbol.id, id);
        self.symbols.push(symbol);
        id
    }
}

pub(crate) struct ScopeVisitor<'a> {
    scopes: Scope,
    module_scope: Scope,
    map: &'a SourceMap,
    base: usize,
    symbols: &'a SymbolTable,
    pub projection: ExpressionProjection,
}

impl<'a> ScopeVisitor<'a> {
    pub(crate) fn new(
        scope: Scope,
        module_scope: Scope,
        map: &'a SourceMap,
        base: usize,
        symbols: &'a SymbolTable,
    ) -> Self {
        Self {
            scopes: scope,
            module_scope,
            map,
            base,
            symbols,
            projection: ExpressionProjection::default(),
        }
    }

    pub(crate) fn finish(self) -> ExpressionProjection {
        self.projection
    }

    fn visit_macro_tokens(&mut self, tokens: &TokenStream) {
        let tokens: Vec<_> = tokens.clone().into_iter().collect();
        for (index, token) in tokens.iter().enumerate() {
            match token {
                TokenTree::Ident(ident) => {
                    let in_path = adjacent_colon(&tokens, index);
                    if !in_path {
                        if let Some(binding) = self.scopes.lookup(&ident.to_string()) {
                            if let Some(symbol) = binding.symbol {
                                self.record_access(
                                    &Place {
                                        symbol: Some(symbol),
                                        span: ident.span(),
                                        target_span: ident.span(),
                                        fields: Vec::new(),
                                    },
                                    RustAccessKind::Read,
                                    None,
                                );
                            }
                        }
                    }
                }
                TokenTree::Literal(literal) => {
                    if let Some(format) = syn::parse_str::<syn::LitStr>(&literal.to_string())
                        .ok()
                        .map(|literal| literal.value())
                    {
                        for name in format_capture_names(&format) {
                            if let Some(binding) = self.scopes.lookup(&name) {
                                if let Some(symbol) = binding.symbol {
                                    self.projection.reads.insert(symbol);
                                }
                            }
                        }
                    }
                }
                TokenTree::Group(group) => self.visit_macro_tokens(&group.stream()),
                TokenTree::Punct(_) => {}
            }
        }
    }

    fn declare_pattern(&mut self, pat: &Pat, symbol: Option<SymbolId>) {
        for binding in crate::source::pattern_bindings(pat) {
            self.scopes.declare(Binding {
                name: binding.name,
                symbol,
                mutable: binding.mutable,
                span: self.absolute_span(binding.span),
            });
        }
    }

    fn absolute_span(&self, span: Span) -> AstSpan {
        let local = self.map.span(span);
        AstSpan::new(self.base + local.start, self.base + local.end)
    }

    fn record_access(&mut self, place: &Place, kind: RustAccessKind, operator: Option<String>) {
        let Some(symbol) = place.symbol else {
            return;
        };
        if matches!(kind, RustAccessKind::Read | RustAccessKind::CompoundWrite) {
            self.projection.reads.insert(symbol);
        }
        if matches!(
            kind,
            RustAccessKind::Write | RustAccessKind::CompoundWrite | RustAccessKind::SignalMethod
        ) {
            self.projection.writes.insert(symbol);
            if let Some(meta) = self.symbols.get(symbol) {
                if !meta.mutable {
                    let label = match meta.kind {
                        ReactiveKind::Signal => "reactive state",
                        ReactiveKind::Prop => "component prop",
                        ReactiveKind::Derived => "derived value",
                        _ => "reactive value",
                    };
                    self.projection.warnings.push(
                        Diagnostic::warning(format!(
                            "cannot write to immutable {label} `{}`",
                            meta.name
                        ))
                        .with_code("immutable_reactive_write")
                        .at(self.absolute_span(place.span)),
                    );
                }
            }
        }
        self.projection.accesses.push(RustAccessPlan {
            symbol,
            kind,
            span: self.map.span(place.span),
            target_span: self.map.span(place.target_span),
            field_path: place.fields.clone(),
            operator,
        });
    }

    fn write_place(&mut self, place_expr: &Expr, operator: Option<String>, compound: bool) {
        if let Some(place) = self.place(place_expr) {
            if compound {
                self.record_access(&place, RustAccessKind::Read, None);
                self.record_access(&place, RustAccessKind::CompoundWrite, operator);
            } else {
                self.record_access(&place, RustAccessKind::Write, operator);
            }
            self.visit_place_indices(place_expr);
        } else {
            self.visit_expr(place_expr);
        }
    }

    fn place(&self, expr: &Expr) -> Option<Place> {
        match expr {
            Expr::Path(path) => {
                if path.qself.is_some()
                    || path.path.leading_colon.is_some()
                    || path.path.segments.len() != 1
                {
                    return None;
                }
                let ident = path.path.get_ident()?;
                let binding = self.scopes.lookup(&ident.to_string())?;
                Some(Place {
                    symbol: binding.symbol,
                    span: ident.span(),
                    target_span: expr.span(),
                    fields: Vec::new(),
                })
            }
            Expr::Field(field) => {
                let mut place = self.place(&field.base)?;
                place.fields.push(member_name(&field.member));
                place.target_span = expr.span();
                Some(place)
            }
            Expr::Index(index) => {
                let mut place = self.place(&index.expr)?;
                place.target_span = expr.span();
                Some(place)
            }
            Expr::Paren(paren) => {
                let mut place = self.place(&paren.expr)?;
                place.target_span = expr.span();
                Some(place)
            }
            Expr::Group(group) => {
                let mut place = self.place(&group.expr)?;
                place.target_span = expr.span();
                Some(place)
            }
            Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
                let mut place = self.place(&unary.expr)?;
                place.target_span = expr.span();
                Some(place)
            }
            Expr::Reference(reference) => {
                let mut place = self.place(&reference.expr)?;
                place.target_span = expr.span();
                Some(place)
            }
            _ => None,
        }
    }

    fn visit_place_indices(&mut self, expr: &Expr) {
        match expr {
            Expr::Field(field) => self.visit_place_indices(&field.base),
            Expr::Index(index) => {
                self.visit_place_indices(&index.expr);
                self.visit_expr(&index.index);
            }
            Expr::Paren(paren) => self.visit_place_indices(&paren.expr),
            Expr::Group(group) => self.visit_place_indices(&group.expr),
            Expr::Reference(reference) => self.visit_place_indices(&reference.expr),
            Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Deref(_)) => {
                self.visit_place_indices(&unary.expr)
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug)]
struct Place {
    symbol: Option<SymbolId>,
    span: Span,
    target_span: Span,
    fields: Vec<String>,
}

fn member_name(member: &syn::Member) -> String {
    match member {
        syn::Member::Named(ident) => ident.to_string(),
        syn::Member::Unnamed(index) => format!("#{}", index.index),
    }
}

fn adjacent_colon(tokens: &[TokenTree], index: usize) -> bool {
    let is_colon =
        |token: &TokenTree| matches!(token, TokenTree::Punct(punct) if punct.as_char() == ':');
    index > 0 && is_colon(&tokens[index - 1]) || tokens.get(index + 1).is_some_and(is_colon)
}

fn format_capture_names(format: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut chars = format.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '{' {
            if chars.peek() == Some(&'{') {
                chars.next();
                continue;
            }
            let mut capture = String::new();
            for ch in chars.by_ref() {
                if ch == '}' || ch == ':' {
                    break;
                }
                capture.push(ch);
            }
            let capture = capture.trim();
            if is_plain_identifier(capture) {
                names.push(capture.to_owned());
            }
        }
    }
    names
}

fn is_plain_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_alphabetic()) && chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

impl<'ast> Visit<'ast> for ScopeVisitor<'_> {
    fn visit_expr_path(&mut self, expr: &'ast syn::ExprPath) {
        if expr.qself.is_none()
            && expr.path.leading_colon.is_none()
            && expr.path.segments.len() == 1
            && expr.path.get_ident().is_some()
            && let Some(place) = self.place(&Expr::Path(expr.clone()))
        {
            self.record_access(&place, RustAccessKind::Read, None);
        }
        visit::visit_expr_path(self, expr);
    }

    fn visit_expr_field(&mut self, expr: &'ast syn::ExprField) {
        if let Some(place) = self.place(&Expr::Field(expr.clone())) {
            self.record_access(&place, RustAccessKind::Read, None);
            self.visit_place_indices(&expr.base);
        } else {
            visit::visit_expr_field(self, expr);
        }
    }

    fn visit_expr_method_call(&mut self, expr: &'ast syn::ExprMethodCall) {
        if matches!(expr.method.to_string().as_str(), "set" | "update")
            && let Some(place) = self.place(&expr.receiver)
            && place.symbol.is_some()
        {
            self.record_access(
                &place,
                RustAccessKind::SignalMethod,
                Some(expr.method.to_string()),
            );
            self.visit_place_indices(&expr.receiver);
            for argument in &expr.args {
                self.visit_expr(argument);
            }
            return;
        }
        visit::visit_expr_method_call(self, expr);
    }

    fn visit_expr_assign(&mut self, expr: &'ast syn::ExprAssign) {
        self.visit_expr(&expr.right);
        self.write_place(&expr.left, Some("=".to_owned()), false);
    }

    fn visit_expr_binary(&mut self, expr: &'ast syn::ExprBinary) {
        let operator = match expr.op {
            BinOp::AddAssign(_) => Some("+="),
            BinOp::SubAssign(_) => Some("-="),
            BinOp::MulAssign(_) => Some("*="),
            BinOp::DivAssign(_) => Some("/="),
            BinOp::RemAssign(_) => Some("%="),
            BinOp::BitAndAssign(_) => Some("&="),
            BinOp::BitOrAssign(_) => Some("|="),
            BinOp::BitXorAssign(_) => Some("^="),
            BinOp::ShlAssign(_) => Some("<<="),
            BinOp::ShrAssign(_) => Some(">>="),
            _ => None,
        };
        if let Some(operator) = operator {
            self.visit_expr(&expr.right);
            self.write_place(&expr.left, Some(operator.to_owned()), true);
        } else {
            visit::visit_expr_binary(self, expr);
        }
    }

    fn visit_local(&mut self, local: &'ast Local) {
        if let Some(ty) = crate::source::local_type(local) {
            self.visit_type(ty);
        }
        if let Some(init) = &local.init {
            self.visit_expr(&init.expr);
            if let Some((_, diverge)) = &init.diverge {
                self.visit_expr(diverge);
            }
        }
        // A binding shadows only after its initializer (and let-else block) has
        // been analyzed, matching Rust's lexical scope rules.
        self.declare_pattern(&local.pat, None);
    }

    fn visit_expr_closure(&mut self, expr: &'ast syn::ExprClosure) {
        self.scopes.push();
        for input in &expr.inputs {
            self.declare_pattern(input, None);
        }
        if let ReturnType::Type(_, ty) = &expr.output {
            self.visit_type(ty);
        }
        self.visit_expr(&expr.body);
        self.scopes.pop();
    }

    fn visit_block(&mut self, block: &'ast syn::Block) {
        self.scopes.push();
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        self.scopes.pop();
    }

    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        if let Stmt::Item(item) = stmt {
            self.visit_item(item);
        } else {
            visit::visit_stmt(self, stmt);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        // Function items never capture instance locals. Analyze them against a
        // fresh module scope so a same-named state signal is not a false dep.
        let saved = std::mem::replace(&mut self.scopes, self.module_scope.clone());
        self.scopes.push();
        for input in &item.sig.inputs {
            match input {
                FnArg::Typed(typed) => self.declare_pattern(&typed.pat, None),
                FnArg::Receiver(_) => self.scopes.declare(Binding {
                    name: "self".to_owned(),
                    symbol: None,
                    mutable: false,
                    span: AstSpan::new(self.base, self.base),
                }),
            }
        }
        self.visit_block(&item.block);
        self.scopes = saved;
    }

    fn visit_item(&mut self, item: &'ast Item) {
        match item {
            Item::Fn(function) => self.visit_item_fn(function),
            _ => visit::visit_item(self, item),
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.visit_macro_tokens(&mac.tokens);
    }

    fn visit_expr_let(&mut self, expr: &'ast syn::ExprLet) {
        self.scopes.push();
        self.declare_pattern(&expr.pat, None);
        self.visit_expr(&expr.expr);
        self.scopes.pop();
    }

    fn visit_expr_for_loop(&mut self, expr: &'ast syn::ExprForLoop) {
        self.visit_expr(&expr.expr);
        self.scopes.push();
        self.declare_pattern(&expr.pat, None);
        self.visit_block(&expr.body);
        self.scopes.pop();
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.scopes.push();
        self.declare_pattern(&arm.pat, None);
        if let Some((_, guard)) = &arm.guard {
            self.visit_expr(guard);
        }
        self.visit_expr(&arm.body);
        self.scopes.pop();
    }

    fn visit_type(&mut self, ty: &'ast Type) {
        // Const generic expressions are ordinary Rust expressions. Let syn's
        // visitor find them without assigning reactive meaning to type names.
        visit::visit_type(self, ty);
    }
}
