use proc_macro2::{LineColumn, Span, TokenStream, TokenTree};
use quote::ToTokens;
use syn::{GenericArgument, Item, Macro, Pat, Path, PathArguments, Stmt, Type};

use crate::payload::{RustBindingPlan, RustItemKind, RustItemPlan};
use svelte_ast::Span as AstSpan;

/// Converts `proc_macro2`'s one-based line and Unicode-character column into a
/// UTF-8 byte offset. Token locations are local to the string passed to
/// `TokenStream::from_str`.
#[derive(Clone, Debug)]
pub(crate) struct SourceMap {
    source: String,
    line_starts: Vec<usize>,
}

impl SourceMap {
    pub(crate) fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (offset, ch) in source.char_indices() {
            if ch == '\n' {
                line_starts.push(offset + ch.len_utf8());
            }
        }
        Self {
            source: source.to_owned(),
            line_starts,
        }
    }

    pub(crate) fn offset(&self, location: LineColumn) -> usize {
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

    pub(crate) fn span(&self, span: Span) -> AstSpan {
        AstSpan::new(self.offset(span.start()), self.offset(span.end()))
    }

    pub(crate) fn slice(&self, span: AstSpan) -> Option<&str> {
        self.source.get(span.start..span.end)
    }

    pub(crate) fn exact(&self, span: AstSpan) -> String {
        self.slice(span).unwrap_or_default().to_owned()
    }
}

pub(crate) fn token_stream_span(tokens: &TokenStream) -> Option<Span> {
    fn visit(tokens: &TokenStream, start: &mut Option<Span>, end: &mut Option<Span>) {
        for token in tokens.clone() {
            let token_span = token.span();
            if !token_span.start().eq(&LineColumn { line: 0, column: 0 }) {
                *start = Some(start.map_or(token_span, |current| {
                    if token_span.start() < current.start() {
                        token_span
                    } else {
                        current
                    }
                }));
                *end = Some(end.map_or(token_span, |current| {
                    if token_span.end() > current.end() {
                        token_span
                    } else {
                        current
                    }
                }));
            }
            if let TokenTree::Group(group) = token {
                let group_span = group.span();
                if !group_span.start().eq(&LineColumn { line: 0, column: 0 }) {
                    *start = Some(start.map_or(group_span, |current| {
                        if group_span.start() < current.start() {
                            group_span
                        } else {
                            current
                        }
                    }));
                    *end = Some(end.map_or(group_span, |current| {
                        if group_span.end() > current.end() {
                            group_span
                        } else {
                            current
                        }
                    }));
                }
                visit(&group.stream(), start, end);
            }
        }
    }

    let mut start = None;
    let mut end = None;
    visit(tokens, &mut start, &mut end);
    start.zip(end).and_then(|(start, end)| start.join(end))
}

pub(crate) fn without_trailing_comma(tokens: TokenStream) -> TokenStream {
    let mut tokens: Vec<_> = tokens.into_iter().collect();
    if matches!(tokens.last(), Some(TokenTree::Punct(punct)) if punct.as_char() == ',') {
        tokens.pop();
    }
    tokens.into_iter().collect()
}

pub(crate) fn macro_name(mac: &Macro) -> Option<String> {
    mac.path
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
}

pub(crate) fn macro_tokens(mac: &Macro) -> TokenStream {
    mac.tokens.clone()
}

pub(crate) fn item_plan(item: &Item, map: &SourceMap, base: usize) -> RustItemPlan {
    let span = token_stream_span(&item.to_token_stream())
        .map(|span| offset_span(map, span, base))
        .unwrap_or(AstSpan::new(base, base));
    RustItemPlan {
        kind: item_kind(item),
        name: item_name(item),
        source: map
            .slice(relative_span(span, base))
            .unwrap_or("")
            .to_owned(),
        span,
    }
}

pub(crate) fn stmt_plan(stmt: &Stmt, map: &SourceMap, base: usize) -> RustItemPlan {
    let span = token_stream_span(&stmt.to_token_stream())
        .map(|span| offset_span(map, span, base))
        .unwrap_or(AstSpan::new(base, base));
    RustItemPlan {
        kind: match stmt {
            Stmt::Item(item) => item_kind(item),
            Stmt::Local(_) => RustItemKind::Other,
            Stmt::Expr(_, _) => RustItemKind::Other,
            Stmt::Macro(_) => RustItemKind::Macro,
        },
        name: match stmt {
            Stmt::Item(item) => item_name(item),
            Stmt::Local(local) => pattern_bindings(&local.pat)
                .into_iter()
                .map(|binding| binding.name)
                .collect::<Vec<_>>()
                .first()
                .cloned(),
            _ => None,
        },
        source: map
            .slice(relative_span(span, base))
            .unwrap_or("")
            .to_owned(),
        span,
    }
}

fn offset_span(map: &SourceMap, span: Span, base: usize) -> AstSpan {
    let local = map.span(span);
    AstSpan::new(base + local.start, base + local.end)
}

fn relative_span(span: AstSpan, base: usize) -> AstSpan {
    AstSpan::new(
        span.start.saturating_sub(base),
        span.end.saturating_sub(base),
    )
}

pub(crate) fn item_kind(item: &Item) -> RustItemKind {
    match item {
        Item::Use(_) => RustItemKind::Use,
        Item::Const(_) => RustItemKind::Const,
        Item::Static(_) => RustItemKind::Static,
        Item::Fn(_) => RustItemKind::Fn,
        Item::Struct(_) => RustItemKind::Struct,
        Item::Enum(_) => RustItemKind::Enum,
        Item::Union(_) => RustItemKind::Union,
        Item::Trait(_) => RustItemKind::Trait,
        Item::Impl(_) => RustItemKind::Impl,
        Item::Mod(_) => RustItemKind::Mod,
        Item::Type(_) => RustItemKind::Type,
        Item::Macro(_) => RustItemKind::Macro,
        _ => RustItemKind::Other,
    }
}

pub(crate) fn item_name(item: &Item) -> Option<String> {
    match item {
        Item::Use(_) => None,
        Item::Const(item) => Some(item.ident.to_string()),
        Item::Static(item) => Some(item.ident.to_string()),
        Item::Fn(item) => Some(item.sig.ident.to_string()),
        Item::Struct(item) => Some(item.ident.to_string()),
        Item::Enum(item) => Some(item.ident.to_string()),
        Item::Union(item) => Some(item.ident.to_string()),
        Item::Trait(item) => Some(item.ident.to_string()),
        Item::Mod(item) => Some(item.ident.to_string()),
        Item::Type(item) => Some(item.ident.to_string()),
        Item::Macro(item) => mac_ident(&item.mac),
        Item::TraitAlias(item) => Some(item.ident.to_string()),
        _ => None,
    }
}

fn mac_ident(mac: &Macro) -> Option<String> {
    mac.path
        .segments
        .last()
        .map(|segment| segment.ident.to_string())
}

pub(crate) fn path_name(path: &Path) -> String {
    path.segments
        .iter()
        .map(|segment| {
            let mut name = segment.ident.to_string();
            if let PathArguments::AngleBracketed(arguments) = &segment.arguments {
                name.push_str(&angle_arguments(arguments));
            }
            name
        })
        .collect::<Vec<_>>()
        .join("::")
}

fn angle_arguments(arguments: &syn::AngleBracketedGenericArguments) -> String {
    let mut result = String::from("<");
    for (index, argument) in arguments.args.iter().enumerate() {
        if index != 0 {
            result.push_str(", ");
        }
        match argument {
            GenericArgument::Type(ty) => result.push_str(&type_name(ty)),
            GenericArgument::Lifetime(lifetime) => result.push_str(&lifetime.to_string()),
            GenericArgument::Const(expr) => result.push_str(&expr.to_token_stream().to_string()),
            GenericArgument::AssocType(assoc) => {
                result.push_str(&assoc.ident.to_string());
                if let Some(generics) = &assoc.generics {
                    result.push_str(&angle_arguments(generics));
                }
                result.push_str(" = ");
                result.push_str(&type_name(&assoc.ty));
            }
            GenericArgument::AssocConst(assoc) => {
                result.push_str(&assoc.ident.to_string());
                if let Some(generics) = &assoc.generics {
                    result.push_str(&angle_arguments(generics));
                }
                result.push_str(" = ");
                result.push_str(&assoc.value.to_token_stream().to_string());
            }
            _ => result.push('_'),
        }
    }
    result.push('>');
    result
}

pub(crate) fn type_name(ty: &Type) -> String {
    match ty {
        Type::Path(path) => path_name(&path.path),
        Type::Reference(reference) => {
            let mut result = String::from("&");
            if let Some(lifetime) = &reference.lifetime {
                result.push_str(&lifetime.to_string());
                result.push(' ');
            }
            if reference.mutability.is_some() {
                result.push_str("mut ");
            }
            result.push_str(&type_name(&reference.elem));
            result
        }
        Type::Array(array) => format!(
            "[{}; {}]",
            type_name(&array.elem),
            array.len.to_token_stream()
        ),
        Type::Slice(slice) => format!("[{}]", type_name(&slice.elem)),
        Type::Tuple(tuple) => tuple
            .elems
            .iter()
            .map(type_name)
            .collect::<Vec<_>>()
            .join(", "),
        Type::Paren(paren) => format!("({})", type_name(&paren.elem)),
        Type::Group(group) => type_name(&group.elem),
        Type::Ptr(ptr) => format!(
            "*{} {}",
            if ptr.mutability.is_some() {
                "mut"
            } else {
                "const"
            },
            type_name(&ptr.elem)
        ),
        _ => ty.to_token_stream().to_string(),
    }
}

#[derive(Clone, Debug)]
pub(crate) struct PatternBinding {
    pub name: String,
    pub span: Span,
    pub mutable: bool,
}

pub(crate) fn parse_pattern(source: &str) -> Result<Pat, syn::Error> {
    let tokens = source.parse::<TokenStream>().map_err(syn::Error::from)?;
    syn::parse::Parser::parse2(Pat::parse_single, tokens)
}

pub(crate) fn pattern_bindings(pat: &Pat) -> Vec<PatternBinding> {
    fn visit(pat: &Pat, output: &mut Vec<PatternBinding>) {
        match pat {
            Pat::Ident(ident) => {
                if ident.ident != "_" {
                    output.push(PatternBinding {
                        name: ident.ident.to_string(),
                        span: ident.ident.span(),
                        mutable: ident.mutability.is_some()
                            || ident
                                .subpat
                                .as_ref()
                                .is_some_and(|(_, pat)| pat_is_mut_ref(pat)),
                    });
                }
                if let Some((_, subpat)) = &ident.subpat {
                    visit(subpat, output);
                }
            }
            Pat::Reference(reference) => {
                let before = output.len();
                visit(&reference.pat, output);
                if reference.mutability.is_some() {
                    for binding in &mut output[before..] {
                        binding.mutable = true;
                    }
                }
            }
            Pat::Type(typed) => visit(&typed.pat, output),
            Pat::Paren(paren) => visit(&paren.pat, output),
            Pat::Tuple(tuple) => {
                for element in &tuple.elems {
                    visit(element, output);
                }
            }
            Pat::TupleStruct(tuple) => {
                for element in &tuple.elems {
                    visit(element, output);
                }
            }
            Pat::Struct(structure) => {
                for field in &structure.fields {
                    visit(&field.pat, output);
                }
            }
            Pat::Slice(slice) => {
                for element in &slice.elems {
                    visit(element, output);
                }
            }
            Pat::Or(or) => {
                for case in &or.cases {
                    visit(case, output);
                }
            }
            Pat::Wild(_)
            | Pat::Lit(_)
            | Pat::Path(_)
            | Pat::Range(_)
            | Pat::Macro(_)
            | Pat::Verbatim(_) => {}
            _ => {}
        }
    }

    let mut output = Vec::new();
    visit(pat, &mut output);
    let mut seen = std::collections::BTreeSet::new();
    output.retain(|binding| seen.insert(binding.name.clone()));
    output
}

fn pat_is_mut_ref(pat: &Pat) -> bool {
    matches!(pat, Pat::Reference(reference) if reference.mutability.is_some())
}

pub(crate) fn binding_plans(
    pat: &Pat,
    map: &SourceMap,
    base: usize,
    symbol: Option<svelte_ast::SymbolId>,
) -> Vec<RustBindingPlan> {
    pattern_bindings(pat)
        .into_iter()
        .map(|binding| RustBindingPlan {
            name: binding.name,
            symbol,
            mutable: binding.mutable,
            span: offset_span(map, binding.span, base),
        })
        .collect()
}

pub(crate) fn local_type(local: &syn::Local) -> Option<&Type> {
    match &local.pat {
        Pat::Type(typed) => Some(&typed.ty),
        Pat::Paren(paren) => local_type_for_pattern(&paren.pat),
        _ => None,
    }
}

fn local_type_for_pattern(pat: &Pat) -> Option<&Type> {
    match pat {
        Pat::Type(typed) => Some(&typed.ty),
        Pat::Paren(paren) => local_type_for_pattern(&paren.pat),
        _ => None,
    }
}

pub(crate) fn local_mutable(local: &syn::Local) -> bool {
    pattern_is_mutable(&local.pat)
}

fn pattern_is_mutable(pat: &Pat) -> bool {
    match pat {
        Pat::Ident(ident) => ident.mutability.is_some(),
        Pat::Type(typed) => pattern_is_mutable(&typed.pat),
        Pat::Paren(paren) => pattern_is_mutable(&paren.pat),
        _ => false,
    }
}
