use svelte_ast::{LexerSpec, ParseError, Span};

use super::parser::error_at;

#[derive(Debug)]
struct Delimiter {
    expected: char,
    start: usize,
    /// Set for the brace introduced by `${` inside a JavaScript template.
    returns_to_template: bool,
}

#[derive(Debug)]
enum Mode {
    Code,
    Quoted { delimiter: char, start: usize },
    RawString { hashes: usize, start: usize },
    Template { start: usize },
    LineComment,
    BlockComment { terminator: String, start: usize },
}

/// Finds the `}` matching an opening brace immediately before `start`.
///
/// All offsets are UTF-8 byte offsets. The scanner understands only the
/// language features described by `spec`; it deliberately does not try to
/// parse the expression itself.
pub(crate) fn scan_balanced(
    source: &str,
    start: usize,
    spec: &LexerSpec,
) -> Result<usize, ParseError> {
    if start == 0 || start > source.len() || !source.is_char_boundary(start) {
        return Err(error_at(
            "invalid_expression_start",
            "expression start is not a valid UTF-8 byte offset",
            Span::new(start.min(source.len()), start.min(source.len())),
        ));
    }
    if source.as_bytes()[start - 1] != b'{' {
        return Err(error_at(
            "invalid_expression_start",
            "expression start must immediately follow an opening brace",
            Span::new(start - 1, start),
        ));
    }

    let mut scanner = Scanner {
        source,
        spec,
        pos: start,
        delimiters: vec![Delimiter {
            expected: '}',
            start: start - 1,
            returns_to_template: false,
        }],
        modes: vec![Mode::Code],
    };
    scanner.run()
}

struct Scanner<'a> {
    source: &'a str,
    spec: &'a LexerSpec,
    pos: usize,
    delimiters: Vec<Delimiter>,
    modes: Vec<Mode>,
}

impl Scanner<'_> {
    fn run(&mut self) -> Result<usize, ParseError> {
        while self.pos < self.source.len() {
            match self.modes.last_mut() {
                Some(Mode::Code) => self.scan_code()?,
                Some(Mode::Quoted { delimiter, .. }) => {
                    let delimiter = *delimiter;
                    self.scan_quoted(delimiter)?;
                }
                Some(Mode::RawString { .. }) => self.scan_raw_string()?,
                Some(Mode::Template { .. }) => self.scan_template()?,
                Some(Mode::LineComment) => self.scan_line_comment(),
                Some(Mode::BlockComment { .. }) => self.scan_block_comment(),
                None => unreachable!("scanner always has a mode"),
            }
            if self.delimiters.is_empty() {
                return Ok(self.pos - 1);
            }
        }

        if let Some(mode) = self.modes.last() {
            let (message, start) = match mode {
                Mode::Quoted { start, .. } => ("unclosed string in expression", *start),
                Mode::RawString { start, .. } => ("unclosed raw string in expression", *start),
                Mode::Template { start } => ("unclosed template literal in expression", *start),
                Mode::BlockComment { start, .. } => {
                    ("unclosed block comment in expression", *start)
                }
                Mode::LineComment | Mode::Code => {
                    let delimiter = self.delimiters.last().expect("outer delimiter");
                    (
                        "unclosed expression: expected a closing delimiter",
                        delimiter.start,
                    )
                }
            };
            return Err(ParseError::at(message, Span::new(start, self.source.len()))
                .with_code("unclosed_expression"));
        }

        Err(ParseError::at(
            "unclosed expression: expected `}`",
            Span::new(self.delimiters.last().unwrap().start, self.source.len()),
        )
        .with_code("unclosed_expression"))
    }

    fn scan_code(&mut self) -> Result<(), ParseError> {
        if let Some(prefix) = self.matching_line_comment() {
            self.pos += prefix.len();
            self.modes.push(Mode::LineComment);
            return Ok(());
        }
        if let Some((opening, terminator)) = self.matching_block_comment() {
            let start = self.pos;
            self.pos += opening.len();
            self.modes.push(Mode::BlockComment { terminator, start });
            return Ok(());
        }

        if self.spec.supports_rust_raw_strings {
            if let Some((content_start, hashes)) = self.rust_raw_string_at(self.pos) {
                self.modes.push(Mode::RawString {
                    hashes,
                    start: self.pos,
                });
                self.pos = content_start;
                return Ok(());
            }
        }

        let ch = self.peek_char().expect("non-empty input");
        if self.spec.string_delimiters.contains(&ch) {
            let start = self.pos;
            self.bump();
            self.modes.push(Mode::Quoted {
                delimiter: ch,
                start,
            });
            return Ok(());
        }
        if ch == '`' && self.spec.supports_js_template_literals {
            let start = self.pos;
            self.bump();
            self.modes.push(Mode::Template { start });
            return Ok(());
        }

        match ch {
            '{' | '(' | '[' => {
                self.delimiters.push(Delimiter {
                    expected: match ch {
                        '{' => '}',
                        '(' => ')',
                        '[' => ']',
                        _ => unreachable!(),
                    },
                    start: self.pos,
                    returns_to_template: false,
                });
                self.bump();
            }
            '}' | ')' | ']' => {
                let delimiter = self.delimiters.last().expect("outer delimiter");
                if delimiter.expected != ch {
                    return Err(ParseError::at(
                        format!(
                            "mismatched delimiter in expression: expected `{}`, found `{}`",
                            delimiter.expected, ch
                        ),
                        Span::new(self.pos, self.pos + ch.len_utf8()),
                    )
                    .with_code("mismatched_delimiter"));
                }
                let delimiter = self.delimiters.pop().expect("outer delimiter");
                self.bump();
                if delimiter.returns_to_template {
                    self.modes.pop();
                }
                if self.delimiters.is_empty() {
                    return Ok(());
                }
            }
            _ => self.bump(),
        }
        Ok(())
    }

    fn scan_quoted(&mut self, delimiter: char) -> Result<(), ParseError> {
        let ch = self.peek_char().expect("quoted string has input");
        if ch == '\\' {
            self.bump();
            if self.pos < self.source.len() {
                self.bump();
            }
            return Ok(());
        }
        self.bump();
        if ch == delimiter {
            self.modes.pop();
        }
        Ok(())
    }

    fn scan_raw_string(&mut self) -> Result<(), ParseError> {
        let hashes = match self.modes.last() {
            Some(Mode::RawString { hashes, .. }) => *hashes,
            _ => unreachable!(),
        };
        let remainder = &self.source[self.pos..];
        if remainder.starts_with('"') && remainder[1..].starts_with(&"#".repeat(hashes)) {
            self.pos += 1 + hashes;
            self.modes.pop();
        } else {
            self.bump();
        }
        Ok(())
    }

    fn scan_template(&mut self) -> Result<(), ParseError> {
        let ch = self.peek_char().expect("template has input");
        if ch == '\\' {
            self.bump();
            if self.pos < self.source.len() {
                self.bump();
            }
            return Ok(());
        }
        if ch == '`' {
            self.bump();
            self.modes.pop();
            return Ok(());
        }
        if ch == '$' && self.source[self.pos..].starts_with("${") {
            self.delimiters.push(Delimiter {
                expected: '}',
                start: self.pos + 1,
                returns_to_template: true,
            });
            self.pos += 2;
            self.modes.push(Mode::Code);
            return Ok(());
        }
        self.bump();
        Ok(())
    }

    fn scan_line_comment(&mut self) {
        let ch = self.peek_char().expect("comment has input");
        self.bump();
        if ch == '\n' || ch == '\r' {
            self.modes.pop();
        }
    }

    fn scan_block_comment(&mut self) {
        let terminator = match self.modes.last() {
            Some(Mode::BlockComment { terminator, .. }) => terminator.clone(),
            _ => unreachable!(),
        };
        if self.source[self.pos..].starts_with(&terminator) {
            self.pos += terminator.len();
            self.modes.pop();
        } else {
            self.bump();
        }
    }

    fn matching_line_comment(&self) -> Option<&str> {
        self.spec
            .line_comments
            .iter()
            .filter(|prefix| {
                !prefix.is_empty() && self.source[self.pos..].starts_with(prefix.as_str())
            })
            .max_by_key(|prefix| prefix.len())
            .map(String::as_str)
    }

    fn matching_block_comment(&self) -> Option<(&str, String)> {
        self.spec
            .block_comments
            .iter()
            .filter(|(opening, closing)| {
                !opening.is_empty()
                    && !closing.is_empty()
                    && self.source[self.pos..].starts_with(opening.as_str())
            })
            .max_by_key(|(opening, _)| opening.len())
            .map(|(opening, closing)| (opening.as_str(), closing.clone()))
    }

    fn rust_raw_string_at(&self, start: usize) -> Option<(usize, usize)> {
        let previous_is_identifier = self.source[..start]
            .chars()
            .next_back()
            .is_some_and(|ch| ch == '_' || ch.is_alphanumeric());
        if previous_is_identifier {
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
        after_prefix[hashes..]
            .starts_with('"')
            .then_some((start + prefix_len + hashes + 1, hashes))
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
    use svelte_ast::LexerSpec;

    fn spec() -> LexerSpec {
        LexerSpec {
            line_comments: vec!["//".into()],
            block_comments: vec![("/*".into(), "*/".into())],
            string_delimiters: vec!['\'', '"'],
            supports_rust_raw_strings: true,
            supports_js_template_literals: true,
        }
    }

    #[test]
    fn scans_nested_delimiters_strings_and_comments() {
        let source = r#"{ call({ a: [1, (2)] }, "}", '}') /* } */ } trailing"#;
        assert_eq!(
            scan_balanced(source, 1, &spec()).unwrap(),
            source.find("} trailing").unwrap()
        );
    }

    #[test]
    fn scans_raw_strings_and_nested_templates() {
        let source = r#####"{ r###" } \" "### + `outer ${ { value: `inner ${x}` } } end` }"#####;
        let end = scan_balanced(source, 1, &spec()).unwrap();
        assert_eq!(&source[end..end + 1], "}");
        assert_eq!(&source[end + 1..], "");
    }

    #[test]
    fn reports_mismatched_and_unclosed_delimiters() {
        let mismatch = scan_balanced("{ (x] }", 1, &spec()).unwrap_err();
        assert_eq!(
            mismatch.diagnostics[0].code.as_deref(),
            Some("mismatched_delimiter")
        );
        let unclosed = scan_balanced("{ `oops", 1, &spec()).unwrap_err();
        assert_eq!(
            unclosed.diagnostics[0].code.as_deref(),
            Some("unclosed_expression")
        );
    }

    #[test]
    fn offsets_remain_on_utf8_boundaries() {
        let source = "{ `héllo ${象}` + \"é\" }";
        let end = scan_balanced(source, 1, &spec()).unwrap();
        assert!(source.is_char_boundary(end));
        assert_eq!(&source[end..], "}");
    }
}
