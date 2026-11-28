use full_moon::{LuaVersion, ast::LastStmt, parse_fallible};

use svelte_ast::{EachHeader, ExprContext, ExprTable, ParseError, Span};

use crate::scanner::{long_bracket_at, long_close_at};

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
    let base = header_span.start + raw.len() - raw.trim_start().len();
    let tokens = lex(trimmed).map_err(invalid)?;

    for as_index in (0..tokens.len()).rev() {
        let token = &tokens[as_index];
        if token.depth != 0 || token.text != "as" || !token.identifier {
            continue;
        }
        if tokens
            .get(as_index.wrapping_sub(1))
            .is_some_and(|previous| matches!(previous.text.as_str(), "." | ":"))
        {
            continue;
        }
        let iterable = trimmed[..token.span.start].trim();
        let binding_raw = &trimmed[token.span.end..];
        let binding = binding_raw.trim();
        if iterable.is_empty() || binding.is_empty() || !valid_expression(iterable) {
            continue;
        }
        let binding_base =
            base + token.span.end + binding_raw.len() - binding_raw.trim_start().len();
        let Ok(parsed) = parse_binding(binding, binding_base) else {
            continue;
        };
        if parsed
            .key_source
            .as_deref()
            .is_some_and(|key| !valid_expression(key))
        {
            continue;
        }
        let iterable_leading = trimmed[..token.span.start].len() - iterable.len();
        let iterable_span = Span::new(
            base + iterable_leading,
            base + iterable_leading + iterable.len(),
        );
        let key_span = parsed.key_span;
        let key_source = parsed.key_source;
        if u32::try_from(expr_table.expressions.len()).is_err() {
            return Err(invalid(
                "expression table contains too many expressions".to_owned(),
            ));
        }
        let iterable_id = expr_table.alloc(iterable_span, iterable, ExprContext::EachIterable);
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
            iterable: iterable_id,
            item_pattern: parsed.item_span,
            index_binding: parsed.index_span,
            key,
        });
    }

    Err(invalid(
        "expected a Lua each header of the form `items as item, index (key)`".to_owned(),
    ))
}

struct ParsedBinding {
    item_span: Span,
    index_span: Option<Span>,
    key_source: Option<String>,
    key_span: Option<Span>,
}

fn parse_binding(source: &str, base: usize) -> Result<ParsedBinding, String> {
    let tokens = lex(source).map_err(|error| error.to_string())?;
    let mut binding_end = source.len();
    let mut key_source = None;
    let mut key_span = None;
    if tokens
        .last()
        .is_some_and(|token| token.text == ")" && token.depth == 0)
    {
        let mut stack = Vec::new();
        let mut open = None;
        for (index, token) in tokens.iter().enumerate() {
            match token.text.as_str() {
                "(" => stack.push(index),
                ")" => {
                    let start = stack.pop().ok_or("unmatched each key parenthesis")?;
                    if stack.is_empty() && index + 1 == tokens.len() {
                        open = Some(start);
                    }
                }
                _ => {}
            }
        }
        if !stack.is_empty() {
            return Err("unclosed each key parenthesis".to_owned());
        }
        if let Some(open) = open {
            let key_raw =
                &source[tokens[open].span.end..tokens.last().expect("closing").span.start];
            let key = key_raw.trim();
            if key.is_empty() {
                return Err("each key expression cannot be empty".to_owned());
            }
            let leading = key_raw.len() - key_raw.trim_start().len();
            key_source = Some(key.to_owned());
            key_span = Some(Span::new(
                base + tokens[open].span.end + leading,
                base + tokens[open].span.end + leading + key.len(),
            ));
            binding_end = tokens[open].span.start;
        }
    }

    let binding = &source[..binding_end];
    let binding_tokens: Vec<_> = tokens
        .iter()
        .filter(|token| token.span.start < binding_end)
        .collect();
    let commas: Vec<_> = binding_tokens
        .iter()
        .filter(|token| token.depth == 0 && token.text == ",")
        .collect();
    let (item_end, index_start) = match commas.as_slice() {
        [] => (binding.len(), None),
        [comma] => (comma.span.start, Some(comma.span.end)),
        _ => return Err("an each header has at most one index binding".to_owned()),
    };
    let item = binding[..item_end].trim();
    if !simple_identifier(item) {
        return Err("the each item must be one Lua identifier".to_owned());
    }
    if crate::scope::BUILTINS.contains(&item) || item.starts_with("__svelto_") {
        return Err("the each item uses a reserved Lua frontend name".to_owned());
    }
    let item_leading = binding[..item_end].len() - binding[..item_end].trim_start().len();
    let item_span = Span::new(base + item_leading, base + item_leading + item.len());

    let index_span = if let Some(start) = index_start {
        let suffix = &binding[start..];
        let index = suffix.trim();
        if !simple_identifier(index) {
            return Err("the each index must be one Lua identifier".to_owned());
        }
        if index == item {
            return Err("the each item and index must have different names".to_owned());
        }
        if crate::scope::BUILTINS.contains(&index) || index.starts_with("__svelto_") {
            return Err("the each index uses a reserved Lua frontend name".to_owned());
        }
        let leading = suffix.len() - suffix.trim_start().len();
        Some(Span::new(
            base + start + leading,
            base + start + leading + index.len(),
        ))
    } else {
        None
    };
    Ok(ParsedBinding {
        item_span,
        index_span,
        key_source,
        key_span,
    })
}

fn simple_identifier(source: &str) -> bool {
    let mut chars = source.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
        && !is_keyword(source)
}

fn valid_expression(source: &str) -> bool {
    let wrapped = format!("return {source}");
    let parsed = parse_fallible(&wrapped, LuaVersion::lua54());
    if !parsed.errors().is_empty() {
        return false;
    }
    let Some(LastStmt::Return(result)) = parsed.ast().nodes().last_stmt() else {
        return false;
    };
    result.returns().len() == 1 && parsed.ast().nodes().stmts().next().is_none()
}

fn is_keyword(source: &str) -> bool {
    matches!(
        source,
        "and"
            | "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "false"
            | "for"
            | "function"
            | "goto"
            | "if"
            | "in"
            | "local"
            | "nil"
            | "not"
            | "or"
            | "repeat"
            | "return"
            | "then"
            | "true"
            | "until"
            | "while"
    )
}

#[derive(Debug)]
struct Token {
    text: String,
    span: Span,
    depth: usize,
    identifier: bool,
}

fn lex(source: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut pos = 0;
    let mut depth = 0usize;
    while pos < source.len() {
        let ch = source[pos..].chars().next().expect("non-empty input");
        if ch.is_whitespace() {
            pos += ch.len_utf8();
            continue;
        }
        if source[pos..].starts_with("--") {
            let mut cursor = pos + 2;
            if let Some((equals, content)) = long_bracket_at(source, cursor) {
                cursor = content;
                loop {
                    if long_close_at(source, cursor, equals) {
                        cursor += equals + 2;
                        break;
                    }
                    if cursor == source.len() {
                        return Err("unclosed long comment in each header".to_owned());
                    }
                    cursor += source[cursor..].chars().next().expect("input").len_utf8();
                }
            } else {
                while cursor < source.len()
                    && !matches!(source[cursor..].chars().next(), Some('\n' | '\r'))
                {
                    cursor += source[cursor..].chars().next().expect("input").len_utf8();
                }
            }
            pos = cursor;
            continue;
        }
        if let Some((equals, content)) = long_bracket_at(source, pos) {
            let start = pos;
            let mut cursor = content;
            loop {
                if long_close_at(source, cursor, equals) {
                    cursor += equals + 2;
                    break;
                }
                if cursor == source.len() {
                    return Err("unclosed long string in each header".to_owned());
                }
                cursor += source[cursor..].chars().next().expect("input").len_utf8();
            }
            tokens.push(Token {
                text: source[start..cursor].to_owned(),
                span: Span::new(start, cursor),
                depth,
                identifier: false,
            });
            pos = cursor;
            continue;
        }
        if matches!(ch, '\'' | '"') {
            let start = pos;
            let quote = ch;
            pos += ch.len_utf8();
            let mut closed = false;
            while pos < source.len() {
                let current = source[pos..].chars().next().expect("input");
                pos += current.len_utf8();
                if current == '\\' {
                    if pos < source.len() {
                        pos += source[pos..].chars().next().expect("input").len_utf8();
                    }
                } else if current == quote {
                    closed = true;
                    break;
                }
            }
            if !closed {
                return Err("unclosed string in each header".to_owned());
            }
            tokens.push(Token {
                text: source[start..pos].to_owned(),
                span: Span::new(start, pos),
                depth,
                identifier: false,
            });
            continue;
        }

        let start = pos;
        let identifier = ch == '_' || ch.is_ascii_alphabetic();
        if identifier {
            pos += ch.len_utf8();
            while pos < source.len() {
                let current = source[pos..].chars().next().expect("input");
                if current != '_' && !current.is_ascii_alphanumeric() {
                    break;
                }
                pos += current.len_utf8();
            }
        } else {
            pos += ch.len_utf8();
        }
        let text = &source[start..pos];
        if matches!(text, "(" | "[" | "{") {
            tokens.push(Token {
                text: text.to_owned(),
                span: Span::new(start, pos),
                depth,
                identifier: false,
            });
            depth += 1;
        } else {
            if matches!(text, ")" | "]" | "}") {
                depth = depth.saturating_sub(1);
            }
            tokens.push(Token {
                text: text.to_owned(),
                span: Span::new(start, pos),
                depth,
                identifier,
            });
        }
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keyed_header_and_preserves_shared_ids() {
        let source = "items as item, position (item.id)";
        let mut table = ExprTable::default();
        let header = parse_each_header(source, Span::new(0, source.len()), &mut table).unwrap();
        assert_eq!(table.source(header.iterable), Some("items"));
        assert_eq!(
            &source[header.item_pattern.start..header.item_pattern.end],
            "item"
        );
        assert_eq!(
            &source[header.index_binding.unwrap().start..header.index_binding.unwrap().end],
            "position"
        );
        assert_eq!(table.source(header.key.unwrap()), Some("item.id"));
        assert_eq!(table.expressions.len(), 2);
    }

    #[test]
    fn rejects_invalid_headers_without_allocating() {
        for source in [
            "items as item, (a, b)",
            "items as item, index ()",
            "items as item.key",
        ] {
            let mut table = ExprTable::default();
            assert!(parse_each_header(source, Span::new(0, source.len()), &mut table).is_err());
            assert!(table.expressions.is_empty());
        }
    }
}
