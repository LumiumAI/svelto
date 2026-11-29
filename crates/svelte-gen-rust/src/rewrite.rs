use std::collections::{HashMap, HashSet};

use proc_macro2::{Ident, LineColumn, TokenStream};
use quote::{ToTokens, format_ident, quote};
use syn::fold::{self, Fold};
use syn::spanned::Spanned;
use syn::{BinOp, Expr, Macro, Token, punctuated::Punctuated};

use svelte_ast::{CompileError, SymbolId};
use svelte_lang_rust::{
    RustAccessKind, RustAccessPlan, RustEachBindingPlan, RustExpressionPlan, RustKeyAccessPlan,
    RustKeyExpressionPlan, RustTemplateExprPlan,
};

#[derive(Clone, Copy)]
enum Access<'a> {
    Reactive(&'a RustAccessPlan),
    RawItem,
}

struct RawItem<'a> {
    accesses: &'a [RustKeyAccessPlan],
    projections: HashMap<SymbolId, TokenStream>,
    whole_item_symbols: HashSet<SymbolId>,
}

struct Rewriter<'a> {
    map: SourceMap,
    accesses: &'a [RustAccessPlan],
    names: &'a HashMap<SymbolId, Ident>,
    plain_symbols: Option<&'a HashSet<SymbolId>>,
    raw_item: Option<RawItem<'a>>,
}

impl<'a> Rewriter<'a> {
    fn new(
        source: &str,
        accesses: &'a [RustAccessPlan],
        names: &'a HashMap<SymbolId, Ident>,
        plain_symbols: Option<&'a HashSet<SymbolId>>,
        raw_item: Option<RawItem<'a>>,
    ) -> Self {
        Self {
            map: SourceMap::new(source),
            accesses,
            names,
            plain_symbols,
            raw_item,
        }
    }

    fn access_at(&self, start: usize, end: usize) -> Option<Access<'a>> {
        if let Some(raw) = &self.raw_item {
            if raw.accesses.iter().any(|access| {
                access.span.start == start
                    && access.target_span.end == end
                    && raw.projections.contains_key(&access.symbol)
            }) {
                return Some(Access::RawItem);
            }
        }

        self.accesses
            .iter()
            .filter(|access| access.span.start == start && access.target_span.end == end)
            .max_by_key(|access| match access.kind {
                RustAccessKind::Read => 0,
                RustAccessKind::Write => 1,
                RustAccessKind::CompoundWrite => 2,
                RustAccessKind::SignalMethod => 3,
            })
            .map(Access::Reactive)
    }

    fn expr_access(&self, expr: &Expr) -> Option<Access<'a>> {
        let span = expr.span();
        self.access_at(self.map.offset(span.start()), self.map.offset(span.end()))
    }

    fn raw_access(&self, expr: &Expr) -> Option<&'a RustKeyAccessPlan> {
        let span = expr.span();
        let start = self.map.offset(span.start());
        let end = self.map.offset(span.end());
        let raw = self.raw_item.as_ref()?;
        raw.accesses.iter().find(|access| {
            access.span.start == start
                && access.target_span.end == end
                && raw.projections.contains_key(&access.symbol)
        })
    }

    fn reactive_root(&self, access: &RustAccessPlan) -> TokenStream {
        self.names
            .get(&access.symbol)
            .cloned()
            .unwrap_or_else(|| format_ident!("__svelte_unknown_symbol_{}", access.symbol.0))
            .to_token_stream()
    }

    fn is_plain(&self, access: &RustAccessPlan) -> bool {
        self.plain_symbols
            .is_some_and(|symbols| symbols.contains(&access.symbol))
    }

    fn place(&mut self, expr: &Expr, root: TokenStream) -> TokenStream {
        match expr {
            Expr::Path(_) => root,
            Expr::Field(field) => {
                let base = self.place(&field.base, root);
                let member = &field.member;
                quote!(#base.#member)
            }
            Expr::Index(index) => {
                let base = self.place(&index.expr, root);
                let index = self.rewrite(&index.index);
                quote!(#base[#index])
            }
            Expr::Paren(paren) => {
                let inner = self.place(&paren.expr, root);
                quote!((#inner))
            }
            Expr::Group(group) => {
                let inner = self.place(&group.expr, root);
                quote!(#inner)
            }
            Expr::Unary(unary) => {
                let inner = self.place(&unary.expr, root);
                let op = unary.op;
                quote!(#op #inner)
            }
            Expr::Reference(reference) => {
                let inner = self.place(&reference.expr, root);
                let mutability = reference.mutability;
                quote!(&#mutability #inner)
            }
            _ => expr.to_token_stream(),
        }
    }

    fn read(&mut self, expr: &Expr, access: Access<'_>) -> TokenStream {
        match access {
            Access::RawItem => {
                let access = self.raw_access(expr).expect("raw item access has metadata");
                let root = self
                    .raw_item
                    .as_ref()
                    .and_then(|raw| raw.projections.get(&access.symbol))
                    .cloned()
                    .expect("raw item access has a pattern projection");
                if matches!(expr, Expr::Path(_))
                    && self
                        .raw_item
                        .as_ref()
                        .is_some_and(|raw| raw.whole_item_symbols.contains(&access.symbol))
                {
                    return quote!(::std::clone::Clone::clone(__svelte_raw_item));
                }
                let place = if matches!(expr, Expr::Path(_)) {
                    root
                } else {
                    self.place(expr, root)
                };
                quote!(::std::clone::Clone::clone(&(#place)))
            }
            Access::Reactive(access) => {
                if access.kind == RustAccessKind::SignalMethod {
                    return expr.to_token_stream();
                }
                let root = self.reactive_root(access);
                if self.is_plain(access) {
                    if matches!(expr, Expr::Path(_)) {
                        root
                    } else {
                        self.place(expr, root)
                    }
                } else if matches!(expr, Expr::Path(_)) {
                    quote!(#root.get())
                } else {
                    let place = self.place(expr, quote!(__svelte_value));
                    quote!(#root.with(|__svelte_value| ::std::clone::Clone::clone(&(#place))))
                }
            }
        }
    }

    fn write(
        &mut self,
        left: &Expr,
        access: &RustAccessPlan,
        right: &Expr,
        operator: Option<&str>,
    ) -> TokenStream {
        let root = self.reactive_root(access);
        let right = self.rewrite(right);
        let scalar = matches!(left, Expr::Path(_));
        match (access.kind, operator) {
            (RustAccessKind::Write, _) if scalar => quote!(#root.set(#right)),
            (RustAccessKind::Write, _) => {
                let place = self.place(left, quote!(__svelte_value));
                quote!(#root.update(|__svelte_value| #place = #right))
            }
            (RustAccessKind::CompoundWrite, Some(operator)) if scalar => {
                let operator = binary_operator(operator);
                quote!(#root.update(|__svelte_current| *__svelte_current #operator #right))
            }
            (RustAccessKind::CompoundWrite, Some(operator)) => {
                let operator = binary_operator(operator);
                let place = self.place(left, quote!(__svelte_value));
                quote!(#root.update(|__svelte_value| #place #operator #right))
            }
            _ => quote!(#root.set(#right)),
        }
    }

    fn rewrite(&mut self, expr: &Expr) -> TokenStream {
        self.fold_expr(expr.clone()).to_token_stream()
    }
}

impl Fold for Rewriter<'_> {
    fn fold_expr(&mut self, expr: Expr) -> Expr {
        match &expr {
            Expr::Assign(assign) => {
                let span = assign.left.span();
                let access =
                    self.access_at(self.map.offset(span.start()), self.map.offset(span.end()));
                if let Some(Access::Reactive(access)) = access {
                    if access.kind == RustAccessKind::SignalMethod {
                        return expr;
                    }
                    return syn::parse2(self.write(&assign.left, access, &assign.right, None))
                        .expect("generated assignment must parse");
                }
            }
            Expr::Binary(binary) => {
                let operator = assignment_operator(&binary.op);
                if let Some(operator) = operator {
                    let span = binary.left.span();
                    let access =
                        self.access_at(self.map.offset(span.start()), self.map.offset(span.end()));
                    if let Some(Access::Reactive(access)) = access {
                        if access.kind == RustAccessKind::SignalMethod {
                            return expr;
                        }
                        return syn::parse2(self.write(
                            &binary.left,
                            access,
                            &binary.right,
                            Some(operator),
                        ))
                        .expect("generated compound assignment must parse");
                    }
                }
            }
            Expr::Path(_) | Expr::Field(_) | Expr::Index(_) => {
                if let Some(access) = self.expr_access(&expr) {
                    let tokens = self.read(&expr, access);
                    return syn::parse2(tokens.clone()).unwrap_or_else(|parse_error| {
                        panic!(
                            "failed to rewrite `{}` as `{}`: {parse_error}",
                            expr.to_token_stream(),
                            tokens
                        )
                    });
                }
            }
            _ => {}
        }
        fold::fold_expr(self, expr)
    }

    fn fold_macro(&mut self, macro_: Macro) -> Macro {
        let mut macro_ = macro_;
        if let Ok(expressions) = syn::parse::Parser::parse2(
            Punctuated::<Expr, Token![,]>::parse_terminated,
            macro_.tokens.clone(),
        ) {
            let expressions: Vec<_> = expressions
                .into_iter()
                .map(|expression| self.fold_expr(expression))
                .collect();
            macro_.tokens = quote!(#(#expressions),*);
        }
        macro_
    }
}

fn assignment_operator(operator: &BinOp) -> Option<&'static str> {
    match operator {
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
    }
}

fn binary_operator(operator: &str) -> TokenStream {
    match operator {
        "+=" => quote!(+=),
        "-=" => quote!(-=),
        "*=" => quote!(*=),
        "/=" => quote!(/=),
        "%=" => quote!(%=),
        "&=" => quote!(&=),
        "|=" => quote!(|=),
        "^=" => quote!(^=),
        "<<=" => quote!(<<=),
        ">>=" => quote!(>>=),
        _ => quote!(=),
    }
}

pub(crate) fn rewrite_expression(
    source: &str,
    plan: &RustExpressionPlan,
    names: &HashMap<SymbolId, Ident>,
    plain_symbols: Option<&HashSet<SymbolId>>,
) -> Result<TokenStream, CompileError> {
    let expr = syn::parse_str::<Expr>(source).map_err(|error| {
        CompileError::new(format!("invalid Rust expression: {error}"))
            .with_code("rust_expression_syntax")
    })?;
    let mut rewriter = Rewriter::new(source, &plan.accesses, names, plain_symbols, None);
    Ok(rewriter.rewrite(&expr))
}

pub(crate) fn rewrite_template_expression(
    plan: &RustTemplateExprPlan,
    names: &HashMap<SymbolId, Ident>,
) -> Result<TokenStream, CompileError> {
    rewrite_expression(&plan.source, plan, names, None)
}

pub(crate) fn rewrite_block(
    source: &str,
    plan: &RustExpressionPlan,
    names: &HashMap<SymbolId, Ident>,
) -> Result<TokenStream, CompileError> {
    let tokens = source.parse::<TokenStream>().map_err(|error| {
        CompileError::new(format!("invalid Rust effect body: {error}"))
            .with_code("rust_effect_syntax")
    })?;
    let block = syn::parse2::<syn::Block>(quote!({ #tokens })).map_err(|error| {
        CompileError::new(format!("invalid Rust effect body: {error}"))
            .with_code("rust_effect_syntax")
    })?;
    let mut rewriter = Rewriter::new(source, &plan.accesses, names, None, None);
    Ok(rewriter.fold_block(block).to_token_stream())
}

pub(crate) enum RewrittenKey {
    CloneItem,
    Expression(TokenStream),
}

pub(crate) fn rewrite_key_expression(
    key: &RustKeyExpressionPlan,
    expression: &RustTemplateExprPlan,
    names: &HashMap<SymbolId, Ident>,
    each: &RustEachBindingPlan,
) -> Result<RewrittenKey, CompileError> {
    let expr = syn::parse_str::<Expr>(&key.source).map_err(|error| {
        CompileError::new(format!("invalid Rust each key: {error}"))
            .with_code("rust_each_key_syntax")
    })?;
    let outer_reads: HashSet<_> = key.outer_reads.iter().copied().collect();
    let outer: Vec<_> = expression
        .accesses
        .iter()
        .filter(|access| outer_reads.contains(&access.symbol))
        .cloned()
        .collect();
    let (projections, whole_item_symbols) = raw_item_projections(each)?;
    if matches!(expr, Expr::Path(_))
        && key
            .item_accesses
            .iter()
            .any(|access| whole_item_symbols.contains(&access.symbol))
    {
        return Ok(RewrittenKey::CloneItem);
    }
    let raw = RawItem {
        accesses: &key.item_accesses,
        projections,
        whole_item_symbols,
    };
    let mut rewriter = Rewriter::new(&key.source, &outer, names, None, Some(raw));
    Ok(RewrittenKey::Expression(rewriter.rewrite(&expr)))
}

fn raw_item_projections(
    each: &RustEachBindingPlan,
) -> Result<(HashMap<SymbolId, TokenStream>, HashSet<SymbolId>), CompileError> {
    if each
        .key_plan
        .as_ref()
        .is_some_and(|key| key.item_accesses.is_empty())
    {
        return Ok((HashMap::new(), HashSet::new()));
    }
    let pattern = syn::parse::Parser::parse2(
        syn::Pat::parse_single,
        each.item_pattern.parse::<TokenStream>().map_err(|error| {
            CompileError::new(format!("invalid Rust each item pattern: {error}"))
                .with_code("rust_each_pattern")
        })?,
    )
    .map_err(|error| {
        CompileError::new(format!("invalid Rust each item pattern: {error}"))
            .with_code("rust_each_pattern")
    })?;
    let ident = format_ident!("__svelte_raw_item");
    let mut bindings = HashMap::new();
    project_pattern(&pattern, quote!((*#ident)), &mut bindings)?;
    let whole_item_names = whole_item_bindings(&pattern);

    let mut projections = HashMap::new();
    let mut whole_item_symbols = HashSet::new();
    for binding in &each.bindings {
        let Some(symbol) = binding.symbol else {
            continue;
        };
        if each.index_signal == Some(symbol) {
            continue;
        }
        if let Some(root) = bindings.get(&binding.name) {
            projections.insert(symbol, root.clone());
            if whole_item_names.contains(&binding.name) {
                whole_item_symbols.insert(symbol);
            }
        }
    }
    if let Some(key) = &each.key_plan {
        for access in &key.item_accesses {
            if !projections.contains_key(&access.symbol) {
                let name = each
                    .bindings
                    .iter()
                    .find(|binding| binding.symbol == Some(access.symbol))
                    .map_or_else(
                        || access.symbol.0.to_string(),
                        |binding| binding.name.clone(),
                    );
                return Err(projection_error(format!(
                    "cannot project key binding `{name}` from the each item pattern"
                )));
            }
        }
    }
    Ok((projections, whole_item_symbols))
}

fn project_pattern(
    pattern: &syn::Pat,
    root: TokenStream,
    output: &mut HashMap<String, TokenStream>,
) -> Result<(), CompileError> {
    match pattern {
        syn::Pat::Ident(ident) => {
            if ident.ident != "_" {
                output.insert(ident.ident.to_string(), root.clone());
            }
            if let Some((_, subpattern)) = &ident.subpat {
                project_pattern(subpattern, root, output)?;
            }
        }
        syn::Pat::Reference(reference) => {
            project_pattern(&reference.pat, quote!((*#root)), output)?;
        }
        syn::Pat::Type(typed) => project_pattern(&typed.pat, root, output)?,
        syn::Pat::Paren(paren) => project_pattern(&paren.pat, root, output)?,
        syn::Pat::Tuple(tuple) => {
            for (index, element) in tuple.elems.iter().enumerate() {
                let index = syn::Index::from(index);
                project_pattern(element, quote!((#root).#index), output)?;
            }
        }
        syn::Pat::TupleStruct(tuple) => {
            for (index, element) in tuple.elems.iter().enumerate() {
                let index = syn::Index::from(index);
                project_pattern(element, quote!((#root).#index), output)?;
            }
        }
        syn::Pat::Struct(structure) => {
            for field in &structure.fields {
                let member = &field.member;
                project_pattern(&field.pat, quote!((#root).#member), output)?;
            }
        }
        syn::Pat::Slice(slice) => {
            let mut index = Some(0_usize);
            for element in &slice.elems {
                if matches!(element, syn::Pat::Rest(_)) {
                    index = None;
                    continue;
                }
                let Some(position) = index else {
                    return Err(projection_error(
                        "keyed each slice patterns cannot project bindings after `..`",
                    ));
                };
                let member = syn::Index::from(position);
                project_pattern(element, quote!((#root).#member), output)?;
                index = position.checked_add(1);
            }
        }
        syn::Pat::Or(or) => {
            let mut alternatives = HashMap::new();
            for case in &or.cases {
                let mut projected = HashMap::new();
                project_pattern(case, root.clone(), &mut projected)?;
                for (name, projection) in projected {
                    if alternatives
                        .insert(name.clone(), projection.clone())
                        .is_some_and(|previous| previous.to_string() != projection.to_string())
                    {
                        return Err(projection_error(format!(
                            "keyed each pattern projects `{name}` from different alternatives"
                        )));
                    }
                }
            }
            output.extend(alternatives);
        }
        _ => {}
    }
    Ok(())
}

fn whole_item_bindings(pattern: &syn::Pat) -> HashSet<String> {
    let mut names = HashSet::new();
    collect_whole_item_bindings(pattern, &mut names);
    names
}

fn collect_whole_item_bindings(pattern: &syn::Pat, names: &mut HashSet<String>) {
    match pattern {
        syn::Pat::Ident(ident) => {
            if ident.ident != "_" {
                names.insert(ident.ident.to_string());
            }
        }
        syn::Pat::Type(typed) => collect_whole_item_bindings(&typed.pat, names),
        syn::Pat::Paren(paren) => collect_whole_item_bindings(&paren.pat, names),
        syn::Pat::Or(or) => {
            for case in &or.cases {
                collect_whole_item_bindings(case, names);
            }
        }
        _ => {}
    }
}

fn projection_error(message: impl Into<String>) -> CompileError {
    CompileError::new(message).with_code("unsupported_destructured_each_key")
}

struct SourceMap {
    line_starts: Vec<usize>,
    source: String,
}

impl SourceMap {
    fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (offset, ch) in source.char_indices() {
            if ch == '\n' {
                line_starts.push(offset + ch.len_utf8());
            }
        }
        Self {
            line_starts,
            source: source.to_owned(),
        }
    }

    fn offset(&self, location: LineColumn) -> usize {
        if location.line == 0 {
            return 0;
        }
        let Some(line_start) = self.line_starts.get(location.line - 1).copied() else {
            return self.source.len();
        };
        line_start
            + self.source[line_start..]
                .chars()
                .take(location.column)
                .map(char::len_utf8)
                .sum::<usize>()
    }
}
