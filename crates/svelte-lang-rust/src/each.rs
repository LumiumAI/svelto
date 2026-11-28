use proc_macro2::{Delimiter, TokenStream, TokenTree};
use syn::{Expr, Pat};

use svelte_ast::{EachHeader, ExprContext, ExprTable, ParseError, Span};

use crate::source::{SourceMap, parse_pattern};

pub(crate) fn parse_each_header(
    source: &str,
    header_span: Span,
    expr_table: &mut ExprTable,
) -> Result<EachHeader, ParseError> {
    let invalid =
        |message: String| ParseError::at(message, header_span).with_code("invalid_each_header");
    if header_span.start > header_span.end
        || header_span.end > source.len()
        || !source.is_char_boundary(header_span.start)
        || !source.is_char_boundary(header_span.end)
    {
        return Err(invalid("each header span is outside the source".to_owned()));
    }

    let raw = &source[header_span.start..header_span.end];
    let trimmed = raw.trim();
    let leading = raw.len() - raw.trim_start().len();
    let base = header_span.start + leading;
    let map = SourceMap::new(trimmed);
    let tokens = trimmed
        .parse::<TokenStream>()
        .map_err(|error| invalid(format!("invalid Rust tokens in each header: {error}")))?;

    let candidates: Vec<_> = tokens
        .clone()
        .into_iter()
        .filter_map(|token| match token {
            TokenTree::Ident(ident) if ident == "as" => Some(map.span(ident.span())),
            _ => None,
        })
        .collect();

    for as_span in candidates.into_iter().rev() {
        let iterable_source = trimmed[..as_span.start].trim();
        let binding_remainder = &trimmed[as_span.end..];
        let binding_leading = binding_remainder.len() - binding_remainder.trim_start().len();
        let binding_source = binding_remainder.trim();
        if iterable_source.is_empty() || binding_source.is_empty() {
            continue;
        }
        let Ok(_iterable_expr) = syn::parse_str::<Expr>(iterable_source) else {
            continue;
        };
        let binding_start = base + as_span.end + binding_leading;
        let Ok(binding) = parse_binding(binding_source, binding_start) else {
            continue;
        };
        if binding
            .key_source
            .as_deref()
            .is_some_and(|key| syn::parse_str::<Expr>(key).is_err())
        {
            continue;
        }
        let key_source = binding.key_source.as_deref();

        let iterable_leading = trimmed[..as_span.start].len() - iterable_source.len();
        let iterable_span = Span::new(
            base + iterable_leading,
            base + iterable_leading + iterable_source.len(),
        );
        let key_span = binding
            .key_span
            .map(|span| Span::new(binding_start + span.start, binding_start + span.end));
        if u32::try_from(expr_table.expressions.len()).is_err() {
            return Err(invalid(
                "expression table contains too many expressions".to_owned(),
            ));
        }
        let iterable = expr_table.alloc(iterable_span, iterable_source, ExprContext::EachIterable);
        let key = match (key_source, key_span) {
            (Some(key), Some(span)) => {
                if u32::try_from(expr_table.expressions.len()).is_err() {
                    return Err(invalid(
                        "expression table contains too many expressions".to_owned(),
                    ));
                }
                Some(expr_table.alloc(span, key, ExprContext::EachKey))
            }
            _ => None,
        };
        return Ok(EachHeader {
            iterable,
            item_pattern: binding.item_span,
            index_binding: binding.index_span,
            key,
        });
    }

    Err(invalid(
        "expected a Rust each header of the form `expression as pattern, index (key)`".to_owned(),
    ))
}

struct ParsedBinding {
    item_span: Span,
    index_span: Option<Span>,
    key_source: Option<String>,
    key_span: Option<Span>,
}

fn parse_binding(source: &str, source_base: usize) -> Result<ParsedBinding, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return Err("empty each binding pattern".to_owned());
    }
    let map = SourceMap::new(trimmed);

    let (binding, key_source, key_span) = if parse_pattern(trimmed).is_ok() {
        (trimmed, None, None)
    } else {
        let (prefix, key, span) = match split_trailing_key(trimmed, &map)? {
            Some((prefix, key, span)) => (prefix.trim(), Some(key), Some(span)),
            None => (trimmed, None, None),
        };
        if key.is_some_and(|key| syn::parse_str::<Expr>(key).is_err()) {
            return Err("each key must be a Rust expression".to_owned());
        }
        (prefix, key.map(str::to_owned), span)
    };

    let commas = top_level_commas(binding, &map)?;
    let comma_span = commas.first().copied();
    let (item, index) = match commas.as_slice() {
        [] => (binding.trim(), None),
        [comma] => {
            let comma = *comma;
            let item = binding[..comma.start].trim();
            let index = binding[comma.end..].trim();
            if item.is_empty() || index.is_empty() {
                return Err("each bindings cannot be empty".to_owned());
            }
            (item, Some(index))
        }
        _ => return Err("an each header has at most one index binding".to_owned()),
    };

    let item_pattern =
        parse_pattern(item).map_err(|error| format!("invalid Rust item pattern: {error}"))?;
    reject_non_pattern(&item_pattern)?;

    let index_span = if let Some(index) = index {
        let index_pattern =
            parse_pattern(index).map_err(|error| format!("invalid Rust index pattern: {error}"))?;
        let names = crate::source::pattern_bindings(&index_pattern);
        if names.len() != 1 {
            return Err("the each index must be a single Rust identifier".to_owned());
        }
        let comma = comma_span.expect("index implies a comma");
        let suffix = &binding[comma.end..];
        let leading = suffix.len() - suffix.trim_start().len();
        let start = source_base + comma.end + leading;
        Some(Span::new(start, start + index.len()))
    } else {
        None
    };

    let leading = binding.len() - binding.trim_start().len();
    let item_start = source_base + leading;
    Ok(ParsedBinding {
        item_span: Span::new(item_start, item_start + item.len()),
        index_span,
        key_source,
        key_span,
    })
}

fn reject_non_pattern(pat: &Pat) -> Result<(), String> {
    match pat {
        Pat::Lit(_) | Pat::Range(_) | Pat::Path(_) => {
            Err("each item must be a binding pattern".to_owned())
        }
        _ => Ok(()),
    }
}

fn split_trailing_key<'a>(
    source: &'a str,
    map: &SourceMap,
) -> Result<Option<(&'a str, &'a str, Span)>, String> {
    let tokens = source
        .parse::<TokenStream>()
        .map_err(|error| error.to_string())?;
    let Some(TokenTree::Group(group)) = tokens.into_iter().last() else {
        return Ok(None);
    };
    if group.delimiter() != Delimiter::Parenthesis {
        return Ok(None);
    }
    let span = map.span(group.span());
    if span.end != source.len() || span.start == 0 {
        return Ok(None);
    }
    let prefix = source[..span.start].trim();
    if prefix.is_empty() {
        return Ok(None);
    }
    let key = &source[span.start + 1..span.end - 1];
    if key.trim().is_empty() {
        return Err("each key expression cannot be empty".to_owned());
    }
    let key_leading = key.len() - key.trim_start().len();
    let key_source = key.trim();
    Ok(Some((
        prefix,
        key_source,
        Span::new(
            span.start + 1 + key_leading,
            span.start + 1 + key_leading + key_source.len(),
        ),
    )))
}

fn top_level_commas(source: &str, map: &SourceMap) -> Result<Vec<Span>, String> {
    let tokens = source
        .parse::<TokenStream>()
        .map_err(|error| error.to_string())?;
    Ok(tokens
        .into_iter()
        .filter_map(|token| match token {
            TokenTree::Punct(punct) if punct.as_char() == ',' => Some(map.span(punct.span())),
            _ => None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_header_with_key() {
        let source = "todos.iter() as (id, Todo { done, .. }), position (todo_key(id)) trailing";
        let span = Span::new(0, source.find(" trailing").unwrap());
        let mut table = ExprTable::default();
        let header = parse_each_header(source, span, &mut table).unwrap();
        assert_eq!(table.source(header.iterable), Some("todos.iter()"));
        assert_eq!(
            &source[header.item_pattern.start..header.item_pattern.end],
            "(id, Todo { done, .. })"
        );
        assert_eq!(
            &source[header.index_binding.unwrap().start..header.index_binding.unwrap().end],
            "position"
        );
        assert_eq!(table.source(header.key.unwrap()), Some("todo_key(id)"));
    }

    #[test]
    fn accepts_cast_in_iterable_and_parenthesized_tuple_pattern() {
        let source = "value as usize as (left, right)";
        let mut table = ExprTable::default();
        let header = parse_each_header(source, Span::new(0, source.len()), &mut table).unwrap();
        assert_eq!(table.source(header.iterable), Some("value as usize"));
        assert!(header.key.is_none());
    }

    #[test]
    fn rejects_invalid_index_without_mutating_table() {
        let source = "items as item, (a, b)";
        let mut table = ExprTable::default();
        assert!(parse_each_header(source, Span::new(0, source.len()), &mut table).is_err());
        assert!(table.expressions.is_empty());
    }
}
