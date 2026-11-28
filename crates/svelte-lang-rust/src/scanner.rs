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
    RawString { hashes: usize, start: usize },
    LineComment,
    BlockComment { depth: usize, start: usize },
}

/// Finds the `}` belonging to the `{` immediately before `start`.
///
/// This scanner intentionally lives in the Rust frontend instead of using the
/// shared, hint-only scanner. Rust needs two pieces of context that a list of
/// string delimiters cannot express: block comments nest, and an apostrophe can
/// introduce either a lifetime or a character literal.
pub(crate) fn scan_balanced_expr(source: &str, start: usize) -> Result<usize, ParseError> {
    if start == 0 || start > source.len() || !source.is_char_boundary(start) {
        let offset = start.min(source.len());
        let mut offset = offset;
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
        modes: vec![Mode::Code],
    };
    scanner.run()
}

struct Scanner<'a> {
    source: &'a str,
    pos: usize,
    delimiters: Vec<Delimiter>,
    modes: Vec<Mode>,
}

impl Scanner<'_> {
    fn run(&mut self) -> Result<usize, ParseError> {
        while self.pos < self.source.len() {
            match self.modes.last_mut() {
                Some(Mode::Code) => self.scan_code()?,
                Some(Mode::Quoted { quote, .. }) => {
                    let quote = *quote;
                    self.scan_quoted(quote);
                }
                Some(Mode::RawString { .. }) => self.scan_raw_string(),
                Some(Mode::LineComment) => self.scan_line_comment(),
                Some(Mode::BlockComment { .. }) => self.scan_block_comment(),
                None => unreachable!("scanner always has a mode"),
            }
            if self.delimiters.is_empty() {
                return Ok(self.pos - 1);
            }
        }

        let (message, start) = match self.modes.last() {
            Some(Mode::Quoted { start, .. }) => ("unclosed string in expression", *start),
            Some(Mode::RawString { start, .. }) => ("unclosed raw string in expression", *start),
            Some(Mode::BlockComment { start, .. }) => {
                ("unclosed block comment in expression", *start)
            }
            Some(Mode::LineComment | Mode::Code) => {
                let delimiter = self.delimiters.last().expect("outer delimiter");
                (
                    "unclosed expression: expected a closing delimiter",
                    delimiter.start,
                )
            }
            None => unreachable!("scanner always has a mode"),
        };
        Err(ParseError::at(message, Span::new(start, self.source.len()))
            .with_code("unclosed_expression"))
    }

    fn scan_code(&mut self) -> Result<(), ParseError> {
        let bytes = self.source.as_bytes();
        if bytes[self.pos..].starts_with(b"//") {
            self.pos += 2;
            self.modes.push(Mode::LineComment);
            return Ok(());
        }
        if bytes[self.pos..].starts_with(b"/*") {
            let start = self.pos;
            self.pos += 2;
            self.modes.push(Mode::BlockComment { depth: 1, start });
            return Ok(());
        }

        if let Some((content_start, hashes, start)) = self.raw_string_at(self.pos) {
            self.pos = content_start;
            self.modes.push(Mode::RawString { hashes, start });
            return Ok(());
        }

        let ch = self.peek_char().expect("non-empty input");
        match ch {
            '"' | 'b' if self.quoted_string_at(self.pos) => {
                let start = self.pos;
                self.pos += if ch == 'b' { 2 } else { 1 };
                self.modes.push(Mode::Quoted { quote: b'"', start });
                return Ok(());
            }
            'b' => {
                if let Some(end) = self.byte_char_literal_end(self.pos) {
                    self.pos = end;
                    return Ok(());
                }
            }
            '\'' => {
                if let Some(end) = self.char_literal_end(self.pos) {
                    self.pos = end;
                    return Ok(());
                }
            }
            _ => {}
        }

        match ch {
            '{' | '(' | '[' => {
                self.delimiters.push(Delimiter {
                    expected: match ch {
                        '{' => b'}',
                        '(' => b')',
                        '[' => b']',
                        _ => unreachable!(),
                    },
                    start: self.pos,
                });
                self.bump();
            }
            '}' | ')' | ']' => {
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
        let bytes = self.source.as_bytes();
        if bytes[self.pos] == b'\\' {
            self.pos += 1;
            if self.pos < self.source.len() {
                self.bump();
            }
            return;
        }
        let ch = self.peek_char().expect("quoted string has input");
        self.bump();
        if ch as u32 == quote as u32 {
            self.modes.pop();
        }
    }

    fn scan_raw_string(&mut self) {
        let hashes = match self.modes.last() {
            Some(Mode::RawString { hashes, .. }) => *hashes,
            _ => unreachable!("raw string mode"),
        };
        let remainder = &self.source.as_bytes()[self.pos..];
        if remainder.len() > hashes
            && remainder.starts_with(b"\"")
            && remainder[1..].iter().take(hashes).all(|byte| *byte == b'#')
        {
            self.pos += 1 + hashes;
            self.modes.pop();
        } else {
            self.bump();
        }
    }

    fn scan_line_comment(&mut self) {
        let ch = self.peek_char().expect("line comment has input");
        self.bump();
        if ch == '\n' || ch == '\r' {
            self.modes.pop();
        }
    }

    fn scan_block_comment(&mut self) {
        let bytes = self.source.as_bytes();
        if bytes[self.pos..].starts_with(b"/*") {
            if let Some(Mode::BlockComment { depth, .. }) = self.modes.last_mut() {
                *depth += 1;
            }
            self.pos += 2;
        } else if bytes[self.pos..].starts_with(b"*/") {
            let finished = match self.modes.last_mut() {
                Some(Mode::BlockComment { depth, .. }) => {
                    *depth -= 1;
                    *depth == 0
                }
                _ => unreachable!("block comment mode"),
            };
            self.pos += 2;
            if finished {
                self.modes.pop();
            }
        } else {
            self.bump();
        }
    }

    fn raw_string_at(&self, start: usize) -> Option<(usize, usize, usize)> {
        if self.identifier_before(start) {
            return None;
        }
        let remainder = &self.source[start..];
        let prefix_len = if remainder.starts_with("br") || remainder.starts_with("cr") {
            2
        } else if remainder.starts_with('r') {
            1
        } else {
            return None;
        };
        let after_prefix = &remainder[prefix_len..];
        let hashes = after_prefix
            .bytes()
            .take_while(|byte| *byte == b'#')
            .count();
        if !after_prefix[hashes..].starts_with('"') {
            return None;
        }
        Some((start + prefix_len + hashes + 1, hashes, start))
    }

    fn quoted_string_at(&self, start: usize) -> bool {
        let remainder = &self.source[start..];
        if remainder.starts_with('"') {
            return true;
        }
        remainder.starts_with("b\"") && !self.identifier_before(start)
    }

    fn char_literal_end(&self, start: usize) -> Option<usize> {
        let remainder = &self.source[start..];
        let mut chars = remainder.chars();
        chars.next()?;
        let first = chars.next()?;
        if first == '\\' {
            let escaped = chars.next()?;
            match escaped {
                'x' => {
                    let hex1 = chars.next()?;
                    let hex2 = chars.next()?;
                    if !hex1.is_ascii_hexdigit() || !hex2.is_ascii_hexdigit() {
                        return None;
                    }
                }
                'u' => {
                    if chars.next()? != '{' {
                        return None;
                    }
                    let mut digits = 0;
                    loop {
                        let ch = chars.next()?;
                        if ch == '}' {
                            break;
                        }
                        if !ch.is_ascii_hexdigit() {
                            return None;
                        }
                        digits += 1;
                    }
                    if digits == 0 {
                        return None;
                    }
                }
                _ => {}
            };
            if chars.next()? != '\'' {
                return None;
            }
        } else if chars.next()? != '\'' {
            return None;
        }
        Some(start + remainder.len() - chars.as_str().len())
    }

    fn byte_char_literal_end(&self, start: usize) -> Option<usize> {
        let remainder = self.source.get(start..)?;
        if !remainder.starts_with("b'") || self.identifier_before(start) {
            return None;
        }
        self.char_literal_end(start + 1)
    }

    fn identifier_before(&self, start: usize) -> bool {
        self.source[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch == '_' || ch.is_alphanumeric())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn close(source: &str) -> usize {
        scan_balanced_expr(source, 1).unwrap()
    }

    #[test]
    fn scans_nested_delimiters_and_nested_comments() {
        let source = "{ call([1, (2)], { value: 3 }) /* outer /* } */ still */ } tail";
        let end = close(source);
        assert_eq!(&source[end..], "} tail");
    }

    #[test]
    fn scans_line_comments_strings_bytes_and_raw_strings() {
        let source = "{ // }\r\n b\"}\" + br###\" } \"### + r#\"/* } */\"# }";
        let end = close(source);
        assert_eq!(&source[end..], "}");
    }

    #[test]
    fn distinguishes_lifetimes_from_characters() {
        let source = "{ fn f<'a>(x: &'a str) -> &'a str { x } let c = '}'; c }";
        let end = close(source);
        assert_eq!(&source[end..], "}");
    }

    #[test]
    fn offsets_are_utf8_byte_offsets() {
        let source = "{ \"é象\" + b'}' + 'é' + cr##\"}é\"## }";
        let end = close(source);
        assert!(source.is_char_boundary(end));
        assert_eq!(&source[end..], "}");
    }

    #[test]
    fn rejects_mismatched_and_unclosed_input() {
        let mismatch = scan_balanced_expr("{ (x] }", 1).unwrap_err();
        assert_eq!(
            mismatch.diagnostics[0].code.as_deref(),
            Some("mismatched_delimiter")
        );
        let unclosed = scan_balanced_expr("{ value /* /* } */", 1).unwrap_err();
        assert_eq!(
            unclosed.diagnostics[0].code.as_deref(),
            Some("unclosed_expression")
        );
    }
}
