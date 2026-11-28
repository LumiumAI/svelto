use svelte_ast::{
    Attribute, ComponentNode, DirectiveKind, EachNode, ElementNode, ExprContext, ExprId, IfBranch,
    IfNode, LanguageFrontend, Node, NodeId, ParseError, ParsedComponent, ScriptBlock, Span,
    StyleBlock, TemplateAst,
};

use crate::scanner::scan_balanced;

pub(crate) fn parse_component(
    source: &str,
    name: String,
    frontend: &dyn LanguageFrontend,
) -> Result<ParsedComponent, ParseError> {
    let mut parser = Parser {
        source,
        frontend,
        pos: 0,
        exprs: Default::default(),
        next_node_id: 0,
    };
    let mut module_script = None;
    let mut instance_script = None;
    let mut styles = Vec::new();
    let mut body = Vec::new();

    while !parser.eof() {
        if let Some(tag_name) = parser.top_level_raw_tag() {
            let open = parser.parse_open_tag()?;
            let open_span = open.span;
            match tag_name {
                "script" => {
                    let script = parser.parse_script_block(open)?;
                    if script.module {
                        if module_script.is_some() {
                            return Err(parser.error(
                                "duplicate_script",
                                "a component may contain only one module `<script>` block",
                                open_span,
                            ));
                        }
                        module_script = Some(script);
                    } else {
                        if instance_script.is_some() {
                            return Err(parser.error(
                                "duplicate_script",
                                "a component may contain only one instance `<script>` block",
                                open_span,
                            ));
                        }
                        instance_script = Some(script);
                    }
                }
                "style" => styles.push(parser.parse_style_block(open)?),
                _ => unreachable!("only script and style are raw top-level tags"),
            }
        } else {
            body.push(parser.parse_node()?);
        }
    }

    Ok(ParsedComponent {
        ast: TemplateAst {
            name,
            source: source.to_owned(),
            span: Span::new(0, source.len()),
            module_script,
            instance_script,
            styles,
            body,
        },
        exprs: parser.exprs,
    })
}

struct Parser<'a> {
    source: &'a str,
    frontend: &'a dyn LanguageFrontend,
    pos: usize,
    exprs: svelte_ast::ExprTable,
    next_node_id: u32,
}

#[derive(Debug)]
struct Mustache {
    /// Full span, including `{` and `}`.
    span: Span,
    /// Exact source between the braces.
    content_span: Span,
}

#[derive(Debug)]
struct OpenTag {
    name: String,
    attributes: Vec<Attribute>,
    /// Full opening-tag span, including `<` and `>`.
    span: Span,
    self_closing: bool,
}

#[derive(Debug)]
struct ClosingTag {
    name: String,
    span: Span,
}

#[derive(Clone, Debug)]
enum ChildContext {
    Element { name: String },
    If,
    Each,
}

#[derive(Debug)]
enum ChildExit {
    Eof,
    ClosingTag(ClosingTag),
    Boundary(BlockBoundary),
}

#[derive(Debug)]
struct Children {
    nodes: Vec<Node>,
    exit: ChildExit,
}

#[derive(Debug)]
struct BlockBoundary {
    kind: BoundaryKind,
    span: Span,
}

#[derive(Debug)]
enum BoundaryKind {
    Else,
    ElseIf { condition_span: Span },
    Close { name: String },
}

#[derive(Debug)]
enum AttributeValue {
    None,
    Expression {
        expression_span: Span,
        attribute_span: Span,
    },
    Static(String),
}

impl Parser<'_> {
    fn parse_node(&mut self) -> Result<Node, ParseError> {
        if self.source[self.pos..].starts_with("<!--") {
            return self.parse_comment();
        }

        match self.peek_char().expect("parse_node requires input") {
            '<' => self.parse_element(),
            '{' => self.parse_mustache_node(),
            _ => self.parse_text(),
        }
    }

    fn parse_comment(&mut self) -> Result<Node, ParseError> {
        let start = self.pos;
        let content_start = start + 4;
        let Some(relative_end) = self.source[content_start..].find("-->") else {
            self.pos = self.source.len();
            return Err(self.error(
                "unclosed_comment",
                "unclosed HTML comment; expected `-->`",
                Span::new(start, self.source.len()),
            ));
        };
        let content_end = content_start + relative_end;
        let end = content_end + 3;
        self.pos = end;
        Ok(Node::Comment {
            span: Span::new(start, end),
            value: self.source[content_start..content_end].to_owned(),
        })
    }

    fn parse_text(&mut self) -> Result<Node, ParseError> {
        let start = self.pos;
        let relative_end = self.source[self.pos..]
            .find(|ch| ['<', '{'].contains(&ch))
            .unwrap_or(self.source.len() - self.pos);
        let end = self.pos + relative_end;
        self.pos = end;
        Ok(Node::Text {
            span: Span::new(start, end),
            value: self.source[start..end].to_owned(),
        })
    }

    fn parse_mustache_node(&mut self) -> Result<Node, ParseError> {
        if self.source[self.pos..].starts_with("{/") {
            let mustache = self.scan_mustache()?;
            return Err(self.error(
                "unexpected_block_close",
                "unexpected closing block outside a matching `{#if}` or `{#each}` block",
                mustache.span,
            ));
        }
        if self.source[self.pos..].starts_with("{:") {
            let mustache = self.scan_mustache()?;
            return Err(self.error(
                "unexpected_block_continuation",
                "`{:else}` and `{:else if ...}` must belong to an `{#if}` or `{#each}` block",
                mustache.span,
            ));
        }
        if self.source[self.pos..].starts_with("{#") {
            return self.parse_block();
        }
        if self.source[self.pos..].starts_with("{@") {
            let mustache = self.scan_mustache()?;
            let tag = self
                .slice(mustache.content_span)
                .split_whitespace()
                .next()
                .unwrap_or("@");
            return Err(self.error(
                "unsupported_svelte_tag",
                format!("unsupported Svelte tag `{tag}` in Phase 1"),
                mustache.span,
            ));
        }

        let mustache = self.scan_mustache()?;
        self.require_nonempty_expression(mustache.content_span, "template expression")?;
        let expr = self.alloc_expr(mustache.content_span, ExprContext::Text)?;
        Ok(Node::Expression {
            span: mustache.span,
            expr,
        })
    }

    fn parse_block(&mut self) -> Result<Node, ParseError> {
        let mustache = self.scan_mustache()?;
        let (keyword, rest_span) = self.block_keyword(mustache.content_span)?;
        match keyword.as_str() {
            "if" => self.parse_if(mustache.span, rest_span),
            "each" => self.parse_each(mustache.span, rest_span),
            other => Err(self.error(
                "unsupported_block",
                format!("unsupported block `{other}` in Phase 1"),
                mustache.span,
            )),
        }
    }

    fn parse_if(&mut self, open_span: Span, condition_span: Span) -> Result<Node, ParseError> {
        self.require_nonempty_expression(condition_span, "`{#if}` condition")?;
        let condition = self.alloc_expr(condition_span, ExprContext::IfCondition)?;
        let id = self.alloc_node_id()?;
        let mut branches = Vec::new();
        let mut branch = IfBranch {
            condition: Some(condition),
            span: open_span,
            body: Vec::new(),
        };
        let mut can_have_condition = true;

        loop {
            let children = self.parse_children(ChildContext::If)?;
            branch.body = children.nodes;
            match children.exit {
                ChildExit::Eof => return Err(self.unclosed_block("if", open_span)),
                ChildExit::ClosingTag(closing) => {
                    return Err(self.error(
                        "unexpected_closing_tag",
                        format!(
                            "unexpected closing tag `</{}>` inside an `{{#if}}` block",
                            closing.name
                        ),
                        closing.span,
                    ));
                }
                ChildExit::Boundary(boundary) => match boundary.kind {
                    BoundaryKind::Close { name } if name == "if" => {
                        branch.span.end = boundary.span.end;
                        branches.push(branch);
                        return Ok(Node::If(IfNode {
                            id,
                            span: Span::new(open_span.start, boundary.span.end),
                            branches,
                        }));
                    }
                    BoundaryKind::Close { name } => {
                        return Err(self.error(
                            "mismatched_block",
                            format!("expected `{{/if}}`, found `{{/{name}}}`"),
                            boundary.span,
                        ));
                    }
                    BoundaryKind::Else => {
                        if !can_have_condition {
                            return Err(self.error(
                                "duplicate_else",
                                "an `{#if}` block may contain only one final `{:else}` branch",
                                boundary.span,
                            ));
                        }
                        branch.span.end = boundary.span.start;
                        branches.push(branch);
                        branch = IfBranch {
                            condition: None,
                            span: boundary.span,
                            body: Vec::new(),
                        };
                        can_have_condition = false;
                    }
                    BoundaryKind::ElseIf { condition_span } => {
                        if !can_have_condition {
                            return Err(self.error(
                                "else_after_else",
                                "`{:else if ...}` cannot follow a final `{:else}` branch",
                                boundary.span,
                            ));
                        }
                        self.require_nonempty_expression(condition_span, "`{:else if}` condition")?;
                        let condition =
                            self.alloc_expr(condition_span, ExprContext::IfCondition)?;
                        branch.span.end = boundary.span.start;
                        branches.push(branch);
                        branch = IfBranch {
                            condition: Some(condition),
                            span: boundary.span,
                            body: Vec::new(),
                        };
                    }
                },
            }
        }
    }

    fn parse_each(&mut self, open_span: Span, header_span: Span) -> Result<Node, ParseError> {
        let raw_header = self.slice(header_span);
        let leading = raw_header.len() - raw_header.trim_start().len();
        let trimmed_header = raw_header.trim();
        let header_span = Span::new(
            header_span.start + leading,
            header_span.start + leading + trimmed_header.len(),
        );
        let header = self
            .frontend
            .parse_each_header(self.source, header_span, &mut self.exprs)
            .map_err(|error| parser_error_with_code(error, "each_header"))?;
        self.validate_header_expr(header.iterable, header_span, "iterable")?;
        if let Some(key) = header.key {
            self.validate_header_expr(key, header_span, "key")?;
        }
        let id = self.alloc_node_id()?;
        let children = self.parse_children(ChildContext::Each)?;
        match children.exit {
            ChildExit::Eof => Err(self.unclosed_block("each", open_span)),
            ChildExit::ClosingTag(closing) => Err(self.error(
                "unexpected_closing_tag",
                format!(
                    "unexpected closing tag `</{}>` inside an `{{#each}}` block",
                    closing.name
                ),
                closing.span,
            )),
            ChildExit::Boundary(boundary) => match boundary.kind {
                BoundaryKind::Close { name } if name == "each" => Ok(Node::Each(EachNode {
                    id,
                    span: Span::new(open_span.start, boundary.span.end),
                    header,
                    body: children.nodes,
                    fallback: None,
                })),
                BoundaryKind::Close { name } => Err(self.error(
                    "mismatched_block",
                    format!("expected `{{/each}}`, found `{{/{name}}}`"),
                    boundary.span,
                )),
                BoundaryKind::Else => {
                    let fallback_children = self.parse_children(ChildContext::Each)?;
                    match fallback_children.exit {
                        ChildExit::Eof => Err(self.unclosed_block("each", open_span)),
                        ChildExit::ClosingTag(closing) => Err(self.error(
                            "unexpected_closing_tag",
                            format!(
                                "unexpected closing tag `</{}>` inside an `{{#each}}` fallback",
                                closing.name
                            ),
                            closing.span,
                        )),
                        ChildExit::Boundary(boundary) => match boundary.kind {
                            BoundaryKind::Close { name } if name == "each" => {
                                Ok(Node::Each(EachNode {
                                    id,
                                    span: Span::new(open_span.start, boundary.span.end),
                                    header,
                                    body: children.nodes,
                                    fallback: Some(fallback_children.nodes),
                                }))
                            }
                            BoundaryKind::Close { name } => Err(self.error(
                                "mismatched_block",
                                format!("expected `{{/each}}`, found `{{/{name}}}`"),
                                boundary.span,
                            )),
                            BoundaryKind::Else => Err(self.error(
                                "duplicate_else",
                                "an `{#each}` block may contain only one `{:else}` fallback",
                                boundary.span,
                            )),
                            BoundaryKind::ElseIf { .. } => Err(self.error(
                                "invalid_each_continuation",
                                "`{:else if ...}` is not valid inside an `{#each}` block",
                                boundary.span,
                            )),
                        },
                    }
                }
                BoundaryKind::ElseIf { .. } => Err(self.error(
                    "invalid_each_continuation",
                    "`{:else if ...}` is not valid inside an `{#each}` block",
                    boundary.span,
                )),
            },
        }
    }

    fn parse_children(&mut self, context: ChildContext) -> Result<Children, ParseError> {
        let mut nodes = Vec::new();
        loop {
            if self.eof() {
                return Ok(Children {
                    nodes,
                    exit: ChildExit::Eof,
                });
            }

            if self.source[self.pos..].starts_with("</") {
                match &context {
                    ChildContext::Element { .. } => {
                        let closing = ClosingTag::parse(self.source, self.pos)?;
                        self.pos = closing.span.end;
                        return Ok(Children {
                            nodes,
                            exit: ChildExit::ClosingTag(closing),
                        });
                    }
                    _ => {
                        let closing = ClosingTag::parse(self.source, self.pos)?;
                        self.pos = closing.span.end;
                        return Err(self.error(
                            "unexpected_closing_tag",
                            format!(
                                "unexpected closing tag `</{}>` in this context",
                                closing.name
                            ),
                            closing.span,
                        ));
                    }
                }
            }

            if self.source[self.pos..].starts_with("{:")
                || self.source[self.pos..].starts_with("{/")
            {
                let boundary = self.parse_block_boundary()?;
                let allowed = match (&context, &boundary.kind) {
                    (ChildContext::If, BoundaryKind::Else | BoundaryKind::ElseIf { .. }) => true,
                    (ChildContext::If, BoundaryKind::Close { name }) => name == "if",
                    (ChildContext::Each, BoundaryKind::Else) => true,
                    (ChildContext::Each, BoundaryKind::Close { name }) => name == "each",
                    _ => false,
                };
                if !allowed {
                    let message = match (&context, &boundary.kind) {
                        (ChildContext::If, BoundaryKind::Close { name }) => {
                            format!("expected `{{/if}}`, found `{{/{name}}}`")
                        }
                        (ChildContext::Each, BoundaryKind::Close { name }) => {
                            format!("expected `{{/each}}`, found `{{/{name}}}`")
                        }
                        (ChildContext::Each, BoundaryKind::ElseIf { .. }) => {
                            "`{:else if ...}` is not valid inside an `{#each}` block".to_owned()
                        }
                        (ChildContext::Element { name, .. }, _) => {
                            format!("unexpected block boundary inside `<{name}>`")
                        }
                        _ => "unexpected block boundary outside a matching block".to_owned(),
                    };
                    return Err(self.error("unexpected_block_boundary", message, boundary.span));
                }
                return Ok(Children {
                    nodes,
                    exit: ChildExit::Boundary(boundary),
                });
            }

            nodes.push(self.parse_node()?);
        }
    }

    fn parse_block_boundary(&mut self) -> Result<BlockBoundary, ParseError> {
        let mustache = self.scan_mustache()?;
        let content = self.slice(mustache.content_span).trim();
        if let Some(closing) = content.strip_prefix('/') {
            let name = closing.trim();
            if !is_block_name(name) {
                return Err(self.error(
                    "invalid_block_close",
                    "expected a block name such as `{/if}` or `{/each}`",
                    mustache.span,
                ));
            }
            return Ok(BlockBoundary {
                kind: BoundaryKind::Close {
                    name: name.to_owned(),
                },
                span: mustache.span,
            });
        }

        let Some(continuation) = content.strip_prefix(':') else {
            return Err(self.error(
                "invalid_block_continuation",
                "expected `{:else}`, `{:else if ...}`, or a closing block",
                mustache.span,
            ));
        };
        let continuation = continuation.trim_start();
        if continuation == "else" {
            return Ok(BlockBoundary {
                kind: BoundaryKind::Else,
                span: mustache.span,
            });
        }
        if let Some(after_else) = keyword_remainder(continuation, "else") {
            let after_else = after_else.trim_start();
            if let Some(_after_if) = keyword_remainder(after_else, "if") {
                let leading = self.slice(mustache.content_span).len()
                    - self.slice(mustache.content_span).trim_start().len();
                let condition_start = mustache.content_span.start
                    + leading
                    + self.slice(mustache.content_span).find("if").unwrap()
                    + 2;
                let condition_span = Span::new(condition_start, mustache.content_span.end);
                self.require_nonempty_expression(condition_span, "`{:else if}` condition")?;
                return Ok(BlockBoundary {
                    kind: BoundaryKind::ElseIf { condition_span },
                    span: mustache.span,
                });
            }
        }

        Err(self.error(
            "unsupported_block_continuation",
            "unsupported block continuation; expected `{:else}` or `{:else if ...}`",
            mustache.span,
        ))
    }

    fn parse_element(&mut self) -> Result<Node, ParseError> {
        if self.source[self.pos..].starts_with("</") {
            let closing = ClosingTag::parse(self.source, self.pos)?;
            self.pos = closing.span.end;
            return Err(self.error(
                "unexpected_closing_tag",
                format!("unexpected closing tag `</{}>`", closing.name),
                closing.span,
            ));
        }
        if self.source[self.pos..].starts_with("<!") {
            let end = self.source[self.pos..]
                .find('>')
                .map(|offset| self.pos + offset + 1)
                .unwrap_or(self.source.len());
            let span = Span::new(self.pos, end);
            self.pos = end;
            return Err(self.error(
                "unsupported_declaration",
                "unsupported markup declaration in Phase 1",
                span,
            ));
        }

        let open = self.parse_open_tag()?;
        let id = self.alloc_node_id()?;
        if open.self_closing {
            return Ok(make_element_node(id, open, Vec::new(), true));
        }
        if is_void_element(&open.name) {
            return Ok(make_element_node(id, open, Vec::new(), false));
        }

        if is_raw_text_element(&open.name) {
            let closing = self
                .find_raw_closing(open.span.end, &open.name)?
                .ok_or_else(|| {
                    self.error(
                        "unclosed_tag",
                        format!("unclosed `<{}>` element; expected a closing tag", open.name),
                        open.span,
                    )
                })?;
            if !closing.name.eq_ignore_ascii_case(&open.name) {
                return Err(self.error(
                    "mismatched_tag",
                    format!(
                        "mismatched closing tag: expected `</{}>`, found `</{}>`",
                        open.name, closing.name
                    ),
                    closing.span,
                ));
            }
            let content_span = Span::new(open.span.end, closing.span.start);
            self.pos = closing.span.end;
            let children = if content_span.is_empty() {
                Vec::new()
            } else {
                vec![Node::Text {
                    span: content_span,
                    value: self.slice(content_span).to_owned(),
                }]
            };
            let mut node = make_element_node(id, open, children, false);
            set_node_span_end(&mut node, closing.span.end);
            return Ok(node);
        }

        let children = self.parse_children(ChildContext::Element {
            name: open.name.clone(),
        })?;
        let closing = match children.exit {
            ChildExit::ClosingTag(closing) => closing,
            ChildExit::Eof => {
                return Err(self.error(
                    "unclosed_tag",
                    format!(
                        "unclosed `<{}>` element; expected `</{}>`",
                        open.name, open.name
                    ),
                    open.span,
                ));
            }
            ChildExit::Boundary(boundary) => {
                return Err(self.error(
                    "unexpected_block_boundary",
                    "unexpected block boundary inside an element",
                    boundary.span,
                ));
            }
        };
        if closing.name != open.name {
            return Err(self.error(
                "mismatched_tag",
                format!(
                    "mismatched closing tag: expected `</{}>`, found `</{}>`",
                    open.name, closing.name
                ),
                closing.span,
            ));
        }
        let mut node = make_element_node(id, open, children.nodes, false);
        set_node_span_end(&mut node, closing.span.end);
        Ok(node)
    }

    fn parse_open_tag(&mut self) -> Result<OpenTag, ParseError> {
        let start = self.pos;
        debug_assert!(self.source[self.pos..].starts_with('<'));
        self.bump();
        let name = self.read_tag_name()?;
        let mut attributes = Vec::new();

        loop {
            self.skip_whitespace();
            if self.eof() {
                return Err(self.error(
                    "unclosed_tag",
                    format!("unclosed `<{name}>` opening tag; expected `>`"),
                    Span::new(start, self.source.len()),
                ));
            }
            if self.source[self.pos..].starts_with("/>") {
                self.pos += 2;
                return Ok(OpenTag {
                    name,
                    attributes,
                    span: Span::new(start, self.pos),
                    self_closing: true,
                });
            }
            if self.peek_char() == Some('>') {
                self.bump();
                return Ok(OpenTag {
                    name,
                    attributes,
                    span: Span::new(start, self.pos),
                    self_closing: false,
                });
            }
            if self.peek_char() == Some('/') {
                return Err(self.error(
                    "invalid_tag",
                    "expected `>` after `/` in a self-closing tag",
                    Span::new(self.pos, self.pos + 1),
                ));
            }
            attributes.push(self.parse_attribute()?);
        }
    }

    fn parse_attribute(&mut self) -> Result<Attribute, ParseError> {
        if self.peek_char() == Some('{') {
            return self.parse_braced_attribute();
        }

        let start = self.pos;
        let name = self.read_attribute_name()?;
        self.skip_whitespace();
        let value = if self.peek_char() == Some('=') {
            self.bump();
            self.skip_whitespace();
            self.parse_attribute_value()?
        } else {
            AttributeValue::None
        };
        let end = match &value {
            AttributeValue::None => start + self.source[start..self.pos].trim_end().len(),
            AttributeValue::Expression { attribute_span, .. } => attribute_span.end,
            AttributeValue::Static(_) => self.pos,
        };
        let span = Span::new(start, end);
        self.classify_attribute(name, value, span)
    }

    fn parse_braced_attribute(&mut self) -> Result<Attribute, ParseError> {
        let mustache = self.scan_mustache()?;
        let raw = &self.slice(mustache.content_span);
        let trimmed = raw.trim();
        let leading = raw.len() - raw.trim_start().len();
        let trimmed_span = Span::new(
            mustache.content_span.start + leading,
            mustache.content_span.start + leading + trimmed.len(),
        );

        if let Some(spread) = trimmed.strip_prefix("...") {
            let spread_leading = spread.len() - spread.trim_start().len();
            let expression_span =
                Span::new(trimmed_span.start + 3 + spread_leading, trimmed_span.end);
            let expression = self.slice(expression_span).trim();
            if expression.is_empty() || !is_identifier(expression) {
                return Err(self.error(
                    "invalid_spread",
                    "expected an identifier after `...` in a spread attribute",
                    mustache.span,
                ));
            }
            let value = self.alloc_expr(expression_span, ExprContext::Attribute)?;
            return Ok(Attribute::Spread {
                value,
                span: mustache.span,
            });
        }

        if !is_identifier(trimmed) {
            return Err(self.error(
                "invalid_shorthand",
                "a braced attribute must be an identifier shorthand or `{...props}` spread",
                mustache.span,
            ));
        }
        let name = trimmed.to_owned();
        let value = self.alloc_expr(mustache.content_span, ExprContext::ShorthandAttribute)?;
        Ok(Attribute::Shorthand {
            name,
            value,
            span: mustache.span,
        })
    }

    fn parse_attribute_value(&mut self) -> Result<AttributeValue, ParseError> {
        match self.peek_char() {
            Some('{') => {
                let mustache = self.scan_mustache()?;
                self.require_nonempty_expression(mustache.content_span, "attribute expression")?;
                Ok(AttributeValue::Expression {
                    expression_span: mustache.content_span,
                    attribute_span: mustache.span,
                })
            }
            Some(quote @ ('\'' | '"')) => {
                let start = self.pos;
                self.bump();
                let content_start = self.pos;
                while !self.eof() && self.peek_char() != Some(quote) {
                    self.bump();
                }
                if self.eof() {
                    return Err(self.error(
                        "unclosed_attribute",
                        format!("unclosed quoted attribute value; expected `{quote}`"),
                        Span::new(start, self.source.len()),
                    ));
                }
                let value = self.source[content_start..self.pos].to_owned();
                self.bump();
                Ok(AttributeValue::Static(value))
            }
            Some('>') => Err(self.error(
                "missing_attribute_value",
                "expected a value after `=`",
                Span::new(self.pos, self.pos + 1),
            )),
            Some(_) => {
                let start = self.pos;
                while !self.eof()
                    && !self.peek_char().is_some_and(char::is_whitespace)
                    && self.peek_char() != Some('>')
                {
                    self.bump();
                }
                Ok(AttributeValue::Static(
                    self.source[start..self.pos].to_owned(),
                ))
            }
            None => Err(self.error(
                "missing_attribute_value",
                "expected a value after `=` before the end of the opening tag",
                Span::new(self.pos, self.pos),
            )),
        }
    }

    fn classify_attribute(
        &mut self,
        name: String,
        value: AttributeValue,
        span: Span,
    ) -> Result<Attribute, ParseError> {
        if let Some((prefix, directive_name)) = name.split_once(':') {
            let kind = match prefix {
                "bind" => Some(DirectiveKind::Bind),
                "class" => Some(DirectiveKind::Class),
                "style" => Some(DirectiveKind::Style),
                "use" => Some(DirectiveKind::Use),
                "transition" => Some(DirectiveKind::Transition),
                "animate" => Some(DirectiveKind::Animate),
                "in" => Some(DirectiveKind::In),
                "out" => Some(DirectiveKind::Out),
                _ => None,
            };
            if let Some(kind) = kind {
                if directive_name.is_empty() {
                    return Err(self.error(
                        "invalid_directive",
                        format!("directive `{prefix}:` requires a name"),
                        span,
                    ));
                }
                let value = match value {
                    AttributeValue::Expression {
                        expression_span, ..
                    } => Some(self.alloc_expr(expression_span, ExprContext::Directive)?),
                    AttributeValue::None => None,
                    AttributeValue::Static(_) => {
                        return Err(self.error(
                            "invalid_directive_value",
                            "directive values must be expressions, not static strings",
                            span,
                        ));
                    }
                };
                return Ok(Attribute::Directive {
                    kind,
                    name: directive_name.to_owned(),
                    value,
                    span,
                });
            }
        }

        if let Some(event_name) = name.strip_prefix("on") {
            if !event_name.is_empty()
                && event_name
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_alphabetic())
                && event_name
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '-')
            {
                let AttributeValue::Expression {
                    expression_span, ..
                } = value
                else {
                    return Err(self.error(
                        "invalid_event",
                        format!("event attribute `{name}` requires an expression handler"),
                        span,
                    ));
                };
                let handler = self.alloc_expr(expression_span, ExprContext::EventHandler)?;
                return Ok(Attribute::Event {
                    event: event_name.to_owned(),
                    handler,
                    span,
                });
            }
        }

        match value {
            AttributeValue::None => Ok(Attribute::Static {
                name,
                value: String::new(),
                span,
            }),
            AttributeValue::Expression {
                expression_span, ..
            } => {
                let value = self.alloc_expr(expression_span, ExprContext::Attribute)?;
                Ok(Attribute::Expression { name, value, span })
            }
            AttributeValue::Static(value) => Ok(Attribute::Static { name, value, span }),
        }
    }

    fn parse_script_block(&mut self, open: OpenTag) -> Result<ScriptBlock, ParseError> {
        if open.self_closing {
            return Err(self.error(
                "unclosed_script",
                "a `<script>` block requires content and a closing `</script>` tag",
                open.span,
            ));
        }
        let mut module = false;
        let mut lang = None;
        for attribute in &open.attributes {
            match attribute {
                Attribute::Static { name, value, span } if name == "module" => {
                    if module {
                        return Err(self.error(
                            "duplicate_attribute",
                            "duplicate `module` attribute",
                            *span,
                        ));
                    }
                    module = true;
                }
                Attribute::Static { name, value, span } if name == "lang" => {
                    if lang.is_some() {
                        return Err(self.error(
                            "duplicate_attribute",
                            "duplicate `lang` attribute",
                            *span,
                        ));
                    }
                    lang = Some(value.clone());
                }
                _ => {
                    return Err(self.error(
                        "unsupported_script_attribute",
                        "Phase 1 supports only static `lang` and `module` attributes on `<script>`",
                        open.span,
                    ));
                }
            }
        }
        let closing = self
            .find_raw_closing(open.span.end, "script")?
            .ok_or_else(|| {
                self.error(
                    "unclosed_script",
                    "unclosed `<script>` block; expected `</script>`",
                    open.span,
                )
            })?;
        self.pos = closing.span.end;
        let content_span = Span::new(open.span.end, closing.span.start);
        Ok(ScriptBlock {
            span: Span::new(open.span.start, closing.span.end),
            content_span,
            content: self.slice(content_span).to_owned(),
            lang,
            module,
        })
    }

    fn parse_style_block(&mut self, open: OpenTag) -> Result<StyleBlock, ParseError> {
        if open.self_closing {
            return Err(self.error(
                "unclosed_style",
                "a `<style>` block requires content and a closing `</style>` tag",
                open.span,
            ));
        }
        let mut lang = None;
        for attribute in &open.attributes {
            match attribute {
                Attribute::Static { name, value, span } if name == "lang" => {
                    if lang.is_some() {
                        return Err(self.error(
                            "duplicate_attribute",
                            "duplicate `lang` attribute",
                            *span,
                        ));
                    }
                    lang = Some(value.clone());
                }
                _ => {
                    return Err(self.error(
                        "unsupported_style_attribute",
                        "Phase 1 supports only a static `lang` attribute on `<style>`",
                        open.span,
                    ));
                }
            }
        }
        let closing = self
            .find_raw_closing(open.span.end, "style")?
            .ok_or_else(|| {
                self.error(
                    "unclosed_style",
                    "unclosed `<style>` block; expected `</style>`",
                    open.span,
                )
            })?;
        self.pos = closing.span.end;
        let content_span = Span::new(open.span.end, closing.span.start);
        Ok(StyleBlock {
            span: Span::new(open.span.start, closing.span.end),
            content_span,
            content: self.slice(content_span).to_owned(),
            lang,
        })
    }

    fn find_raw_closing(
        &self,
        from: usize,
        expected: &str,
    ) -> Result<Option<ClosingTag>, ParseError> {
        let mut cursor = from;
        while let Some(relative) = self.source[cursor..].find("</") {
            let start = cursor + relative;
            let after = &self.source[start + 2..];
            if after
                .get(..expected.len())
                .is_some_and(|name| name.eq_ignore_ascii_case(expected))
            {
                let next = after[expected.len()..].chars().next();
                if next.is_some_and(|ch| ch == '>' || ch.is_whitespace()) {
                    return ClosingTag::parse(self.source, start).map(Some);
                }
            }
            cursor = start + 2;
        }
        Ok(None)
    }

    fn top_level_raw_tag(&self) -> Option<&'static str> {
        if !self.source[self.pos..].starts_with('<')
            || self.source[self.pos..].starts_with("</")
            || self.source[self.pos..].starts_with("<!--")
        {
            return None;
        }
        let name = read_tag_name_at(self.source, self.pos + 1).ok()?;
        match name {
            "script" => Some("script"),
            "style" => Some("style"),
            _ => None,
        }
    }

    fn read_tag_name(&mut self) -> Result<String, ParseError> {
        let name = read_tag_name_at(self.source, self.pos)?;
        self.pos += name.len();
        Ok(name.to_owned())
    }

    fn read_attribute_name(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        let Some(first) = self.peek_char() else {
            return Err(self.error(
                "missing_attribute_name",
                "expected an attribute name",
                Span::new(start, start),
            ));
        };
        if first.is_whitespace() || matches!(first, '=' | '>' | '/' | '<' | '{' | '}' | '\'' | '"')
        {
            return Err(self.error(
                "invalid_attribute_name",
                format!("invalid attribute name starting with `{first}`"),
                Span::new(start, start + first.len_utf8()),
            ));
        }
        self.bump();
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() || matches!(ch, '=' | '>' | '/' | '<' | '{' | '}') {
                break;
            }
            self.bump();
        }
        Ok(self.source[start..self.pos].to_owned())
    }

    fn block_keyword(&self, content_span: Span) -> Result<(String, Span), ParseError> {
        let raw = self.slice(content_span);
        let content = raw.strip_prefix('#').unwrap_or(raw).trim_start();
        let leading = raw.len() - content.len();
        let keyword_len = content.find(char::is_whitespace).unwrap_or(content.len());
        let keyword = &content[..keyword_len];
        if keyword.is_empty() {
            return Err(self.error(
                "invalid_block",
                "expected a block name after `{#`",
                content_span,
            ));
        }
        Ok((
            keyword.to_owned(),
            Span::new(content_span.start + leading + keyword_len, content_span.end),
        ))
    }

    fn scan_mustache(&mut self) -> Result<Mustache, ParseError> {
        let start = self.pos;
        debug_assert_eq!(self.peek_char(), Some('{'));
        let content_start = start + 1;
        let close = self.scan_expression_offset(content_start)?;
        let end = close + 1;
        self.pos = end;
        Ok(Mustache {
            span: Span::new(start, end),
            content_span: Span::new(content_start, close),
        })
    }

    fn scan_expression_offset(&self, start: usize) -> Result<usize, ParseError> {
        if let Some(spec) = self.frontend.lexer_spec() {
            return scan_balanced(self.source, start, spec);
        }

        let close = self
            .frontend
            .scan_balanced_expr(self.source, start)
            .map_err(|error| parser_error_with_code(error, "frontend_expression_scan"))?;
        if close < start
            || close >= self.source.len()
            || !self.source.is_char_boundary(close)
            || self.source.as_bytes()[close] != b'}'
        {
            let mut diagnostic_offset = close.min(self.source.len());
            while !self.source.is_char_boundary(diagnostic_offset) {
                diagnostic_offset -= 1;
            }
            return Err(self.error(
                "invalid_frontend_scan",
                "frontend.scan_balanced_expr must return the UTF-8 offset of the matching `}`",
                Span::new(diagnostic_offset, diagnostic_offset),
            ));
        }
        Ok(close)
    }

    fn require_nonempty_expression(&self, span: Span, description: &str) -> Result<(), ParseError> {
        if self.slice(span).trim().is_empty() {
            Err(self.error(
                "empty_expression",
                format!("expected a non-empty {description}"),
                span,
            ))
        } else {
            Ok(())
        }
    }

    fn alloc_expr(&mut self, span: Span, context: ExprContext) -> Result<ExprId, ParseError> {
        if span.start > span.end
            || span.end > self.source.len()
            || !self.source.is_char_boundary(span.start)
            || !self.source.is_char_boundary(span.end)
        {
            return Err(self.error(
                "invalid_expression_span",
                "expression span is outside the source or splits a UTF-8 character",
                span,
            ));
        }
        let source = self.slice(span).to_owned();
        Ok(self.exprs.alloc(span, source, context))
    }

    fn alloc_node_id(&mut self) -> Result<NodeId, ParseError> {
        let id = NodeId(self.next_node_id);
        self.next_node_id = self
            .next_node_id
            .checked_add(1)
            .ok_or_else(|| ParseError::new("component contains too many AST nodes"))?;
        Ok(id)
    }

    fn validate_header_expr(
        &self,
        id: ExprId,
        header_span: Span,
        description: &str,
    ) -> Result<(), ParseError> {
        if self.exprs.get(id).is_none() {
            Err(self.error(
                "invalid_each_header",
                format!("frontend returned an unallocated {description} expression ID"),
                header_span,
            ))
        } else {
            Ok(())
        }
    }

    fn unclosed_block(&self, block: &str, open_span: Span) -> ParseError {
        self.error(
            "unclosed_block",
            format!("unclosed `{{#{block}}}` block; expected `{{/{block}}}`"),
            open_span,
        )
    }

    fn error(&self, code: &str, message: impl Into<String>, span: Span) -> ParseError {
        error_at(code, message, span)
    }

    fn slice(&self, span: Span) -> &str {
        &self.source[span.start..span.end]
    }

    fn eof(&self) -> bool {
        self.pos >= self.source.len()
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

    fn skip_whitespace(&mut self) {
        while self.peek_char().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }
}

impl ClosingTag {
    fn parse(source: &str, start: usize) -> Result<Self, ParseError> {
        if !source[start..].starts_with("</") {
            return Err(error_at(
                "invalid_closing_tag",
                "expected a closing tag",
                Span::new(start, start),
            ));
        }
        let name = read_tag_name_at(source, start + 2).map_err(|_| {
            error_at(
                "invalid_closing_tag",
                "expected a tag name after `</`",
                Span::new(start, source.len().min(start + 2)),
            )
        })?;
        let mut pos = start + 2 + name.len();
        while source[pos..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace)
        {
            pos += source[pos..].chars().next().expect("whitespace").len_utf8();
        }
        if !source[pos..].starts_with('>') {
            return Err(error_at(
                "invalid_closing_tag",
                format!("expected `>` after `</{name}>`"),
                Span::new(pos, source.len().min(pos + 1)),
            ));
        }
        let end = pos + 1;
        Ok(Self {
            name: name.to_owned(),
            span: Span::new(start, end),
        })
    }
}

fn read_tag_name_at(source: &str, start: usize) -> Result<&str, ParseError> {
    let Some(first) = source[start..].chars().next() else {
        return Err(error_at(
            "invalid_tag_name",
            "expected a tag name",
            Span::new(start, start),
        ));
    };
    if !first.is_alphabetic() {
        return Err(error_at(
            "invalid_tag_name",
            "tag names must begin with an alphabetic character",
            Span::new(start, start + first.len_utf8()),
        ));
    }
    let mut end = start + first.len_utf8();
    for ch in source[end..].chars() {
        if ch.is_whitespace() || matches!(ch, '/' | '>' | '=' | '<') {
            break;
        }
        end += ch.len_utf8();
    }
    Ok(&source[start..end])
}

fn make_element_node(id: NodeId, open: OpenTag, children: Vec<Node>, self_closing: bool) -> Node {
    let component = open.name.chars().next().is_some_and(char::is_uppercase);
    if component {
        Node::Component(ComponentNode {
            id,
            name: open.name,
            span: open.span,
            attributes: open.attributes,
            children,
            self_closing,
        })
    } else {
        Node::Element(ElementNode {
            id,
            tag: open.name,
            span: open.span,
            attributes: open.attributes,
            children,
            self_closing,
        })
    }
}

fn set_node_span_end(node: &mut Node, end: usize) {
    match node {
        Node::Element(element) => element.span.end = end,
        Node::Component(component) => component.span.end = end,
        _ => unreachable!("only elements have mutable closing-tag spans"),
    }
}

fn is_void_element(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_text_element(name: &str) -> bool {
    matches!(name, "script" | "style")
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first == '$' || first.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch == '$' || ch.is_alphanumeric())
}

fn is_block_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn keyword_remainder<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let remainder = text.strip_prefix(keyword)?;
    (remainder.is_empty() || remainder.chars().next().is_some_and(char::is_whitespace))
        .then_some(remainder)
}

pub(super) fn error_at(code: &str, message: impl Into<String>, span: Span) -> ParseError {
    let mut error = ParseError::at(message, span);
    error.diagnostics[0].code = Some(code.to_owned());
    error
}

fn parser_error_with_code(mut error: ParseError, code: &str) -> ParseError {
    if error.diagnostics.is_empty() {
        error
            .diagnostics
            .push(svelte_ast::Diagnostic::error("frontend parse error"));
    }
    for diagnostic in &mut error.diagnostics {
        if diagnostic.code.is_none() {
            diagnostic.code = Some(code.to_owned());
        }
    }
    error
}
