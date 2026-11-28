use svelte_ast::{ParseError, Span};

#[derive(Debug)]
struct Delimiter {
    expected: u8,
    start: usize,
}

#[derive(Debug)]
enum Mode {
    Code,
    Quoted { quote: u8, start: usize },
    LineComment,
    Long { equals: usize, start: usize },
}

/// Finds the `}` matching the opening brace immediately before `start`.
pub(crate) fn scan_balanced_expr(source: &str, start: usize) -> Result<usize, ParseError> {
    if start == 0 || start > source.len() || !source.is_char_boundary(start) {
        let mut offset = start.min(source.len());
        while !source.is_char_boundary(offset) {
            offset -= 1;
        }
        return Err(ParseError::at(
            "expression start is not a valid UTF-8 byte offset",
            Span::new(offset, offset),
        )
        .with_code("invalid_expression_start"));
    }
    if source.as_bytes()[start - 1] != b'{' {
        return Err(ParseError::at(
            "expression start must immediately follow an opening brace",
            Span::new(start - 1, start),
        )
        .with_code("invalid_expression_start"));
    }

    let mut scanner = Scanner {
        source,
        pos: start,
        delimiters: vec![Delimiter {
            expected: b'}',
            start: start - 1,
        }],
        mode: Mode::Code,
    };
    scanner.run()
}

struct Scanner<'a> {
    source: &'a str,
    pos: usize,
    delimiters: Vec<Delimiter>,
    mode: Mode,
}

impl Scanner<'_> {
    fn run(&mut self) -> Result<usize, ParseError> {
        while self.pos < self.source.len() {
            match self.mode {
                Mode::Code => self.scan_code()?,
                Mode::Quoted { quote, .. } => self.scan_quoted(quote),
                Mode::LineComment => self.scan_line_comment(),
                Mode::Long { equals, .. } => self.scan_long(equals),
            }
            if self.delimiters.is_empty() {
                return Ok(self.pos - 1);
            }
        }
        let (message, start) = match self.mode {
            Mode::Quoted { start, .. } => ("unclosed string in expression", start),
            Mode::Long { start, .. } => ("unclosed long string or comment in expression", start),
            Mode::LineComment => (
                "unclosed expression after line comment",
                self.delimiters.last().expect("outer delimiter").start,
            ),
            Mode::Code => {
                let delimiter = self.delimiters.last().expect("outer delimiter");
                (
                    "unclosed expression: expected a closing delimiter",
                    delimiter.start,
                )
            }
        };
        Err(ParseError::at(message, Span::new(start, self.source.len()))
            .with_code("unclosed_expression"))
    }

    fn scan_code(&mut self) -> Result<(), ParseError> {
        let bytes = self.source.as_bytes();
        if bytes[self.pos..].starts_with(b"--") {
            let start = self.pos;
            self.pos += 2;
            if let Some((equals, content)) = long_bracket_at(self.source, self.pos) {
                self.pos = content;
                self.mode = Mode::Long { equals, start };
            } else {
                self.mode = Mode::LineComment;
            }
            return Ok(());
        }
        if self.source[self.pos..].starts_with(['\'', '"']) {
            self.mode = Mode::Quoted {
                quote: bytes[self.pos],
                start: self.pos,
            };
            self.bump();
            return Ok(());
        }
        if let Some((equals, content)) = long_bracket_at(self.source, self.pos) {
            self.pos = content;
            self.mode = Mode::Long {
                equals,
                start: self.pos - equals - 2,
            };
            return Ok(());
        }

        let ch = self.peek_char().expect("non-empty input");
        match ch {
            '(' | '[' | '{' => {
                self.delimiters.push(Delimiter {
                    expected: match ch {
                        '(' => b')',
                        '[' => b']',
                        '{' => b'}',
                        _ => unreachable!(),
                    },
                    start: self.pos,
                });
                self.bump();
            }
            ')' | ']' | '}' => {
                let delimiter = self.delimiters.last().expect("outer delimiter");
                if delimiter.expected != ch as u8 {
                    return Err(ParseError::at(
                        format!(
                            "mismatched delimiter in expression: expected `{}`, found `{ch}`",
                            char::from(delimiter.expected)
                        ),
                        Span::new(self.pos, self.pos + ch.len_utf8()),
                    )
                    .with_code("mismatched_delimiter"));
                }
                self.delimiters.pop();
                self.bump();
            }
            _ => self.bump(),
        }
        Ok(())
    }

    fn scan_quoted(&mut self, quote: u8) {
        let ch = self.peek_char().expect("quoted string has input");
        self.bump();
        if ch == '\\' {
            if self.pos < self.source.len() {
                self.bump();
            }
        } else if ch as u32 == quote as u32 {
            self.mode = Mode::Code;
        }
    }

    fn scan_line_comment(&mut self) {
        let ch = self.peek_char().expect("line comment has input");
        self.bump();
        if matches!(ch, '\n' | '\r') {
            self.mode = Mode::Code;
        }
    }

    fn scan_long(&mut self, equals: usize) {
        if long_close_at(self.source, self.pos, equals) {
            self.pos += equals + 2;
            self.mode = Mode::Code;
        } else {
            self.bump();
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn bump(&mut self) {
        self.pos += self
            .peek_char()
            .expect("cannot advance past the end of the source")
            .len_utf8();
    }
}

/// Returns `(equals_count, content_start)` for `[=*[` at `start`.
pub(crate) fn long_bracket_at(source: &str, start: usize) -> Option<(usize, usize)> {
    let bytes = source.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut equals = 0;
    while bytes.get(start + 1 + equals) == Some(&b'=') {
        equals += 1;
    }
    (bytes.get(start + 1 + equals) == Some(&b'[')).then_some((equals, start + equals + 2))
}

pub(crate) fn long_close_at(source: &str, start: usize, equals: usize) -> bool {
    let bytes = source.as_bytes();
    if bytes.get(start) != Some(&b']') {
        return false;
    }
    (0..equals).all(|offset| bytes.get(start + 1 + offset) == Some(&b'='))
        && bytes.get(start + 1 + equals) == Some(&b']')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(source: &str) -> usize {
        scan_balanced_expr(source, 1).unwrap()
    }

    #[test]
    fn scans_lua_comments_strings_and_nested_delimiters() {
        let source = r#"{ call([1, (2)], { value = 3 }) --[==[ } ]=] still ]==] -- }
"é\"}" + [=[ ] } ]=] } tail"#;
        let end = close(source);
        assert_eq!(&source[end..], "} tail");
        assert!(source.is_char_boundary(end));
    }

    #[test]
    fn quoted_strings_only_close_on_the_matching_quote() {
        let source = r#"{ "it's } still a string" + 'say "hi" }' } tail"#;
        let end = close(source);
        assert_eq!(&source[end..], "} tail");
    }

    #[test]
    fn line_comments_support_crlf_and_quoted_escaped_newlines() {
        let source = "{ -- ignored }\r\n \"line\\\n}\" }";
        let end = close(source);
        assert_eq!(&source[end..], "}");
    }

    #[test]
    fn rejects_mismatched_and_unclosed_input() {
        let mismatch = scan_balanced_expr("{ (x] }", 1).unwrap_err();
        assert_eq!(
            mismatch.diagnostics[0].code.as_deref(),
            Some("mismatched_delimiter")
        );
        let unclosed = scan_balanced_expr("{ value --[=[ } ]=]", 1).unwrap_err();
        assert_eq!(
            unclosed.diagnostics[0].code.as_deref(),
            Some("unclosed_expression")
        );
    }
}
