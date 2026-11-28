use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use svelte_ast::{
    Attribute, CompileError, DirectiveKind, EachHeader, ExprContext, ExprTable, LanguageFrontend,
    LexerSpec, Node, ScriptInfo, Span,
};

use crate::{parse, parse_named, scanner};

fn js_spec() -> LexerSpec {
    LexerSpec {
        line_comments: vec!["//".into()],
        block_comments: vec![("/*".into(), "*/".into())],
        string_delimiters: vec!['\'', '"'],
        supports_rust_raw_strings: true,
        supports_js_template_literals: true,
    }
}

struct TestFrontend {
    spec: Option<LexerSpec>,
    scan_calls: AtomicUsize,
    each_calls: Mutex<Vec<Span>>,
}

impl TestFrontend {
    fn in_process() -> Self {
        Self {
            spec: Some(js_spec()),
            scan_calls: AtomicUsize::new(0),
            each_calls: Mutex::new(Vec::new()),
        }
    }

    fn delegated() -> Self {
        Self {
            spec: None,
            scan_calls: AtomicUsize::new(0),
            each_calls: Mutex::new(Vec::new()),
        }
    }
}

impl LanguageFrontend for TestFrontend {
    fn lang_id(&self) -> &str {
        "js"
    }

    fn lexer_spec(&self) -> Option<&LexerSpec> {
        self.spec.as_ref()
    }

    fn scan_balanced_expr(
        &self,
        source: &str,
        start: usize,
    ) -> Result<usize, svelte_ast::ParseError> {
        self.scan_calls.fetch_add(1, Ordering::SeqCst);
        scanner::scan_balanced(source, start, &js_spec())
    }

    fn parse_each_header(
        &self,
        source: &str,
        header_span: Span,
        exprs: &mut ExprTable,
    ) -> Result<EachHeader, svelte_ast::ParseError> {
        self.each_calls.lock().unwrap().push(header_span);
        let raw = &source[header_span.start..header_span.end];
        let leading = raw.len() - raw.trim_start().len();
        let trimmed = raw.trim();
        let trimmed_start = header_span.start + leading;

        let Some((iterable, binding)) = trimmed.split_once(" as ") else {
            return Err(svelte_ast::ParseError::at(
                "test frontend expected `items as item`",
                header_span,
            ));
        };
        let iterable = iterable.trim();
        let iterable_span = Span::new(
            trimmed_start + raw[leading..].find(iterable).unwrap(),
            trimmed_start + raw[leading..].find(iterable).unwrap() + iterable.len(),
        );
        let iterable_id = exprs.alloc(iterable_span, iterable, ExprContext::EachIterable);

        let binding_start = trimmed_start + trimmed.find(binding).unwrap();
        let binding = binding.trim();
        let (pattern, key) = if let Some(open) = binding.rfind('(') {
            if !binding.ends_with(')') {
                return Err(svelte_ast::ParseError::at("unclosed each key", header_span));
            }
            let key = binding[open + 1..binding.len() - 1].trim();
            let key_start =
                binding_start + open + 1 + binding[open + 1..binding.len() - 1].find(key).unwrap();
            let key_id = exprs.alloc(
                Span::new(key_start, key_start + key.len()),
                key,
                ExprContext::EachKey,
            );
            (&binding[..open], Some(key_id))
        } else {
            (binding, None)
        };
        let pattern = pattern.trim();
        let (item, index) = if let Some((item, index)) = pattern.split_once(',') {
            let item = item.trim();
            let index = index.trim();
            let item_start = binding_start + binding.find(item).unwrap();
            let index_start = binding_start + binding.find(index).unwrap();
            (
                Span::new(item_start, item_start + item.len()),
                Some(Span::new(index_start, index_start + index.len())),
            )
        } else {
            let item_start = binding_start + binding.find(pattern).unwrap();
            (Span::new(item_start, item_start + pattern.len()), None)
        };

        Ok(EachHeader {
            iterable: iterable_id,
            item_pattern: item,
            index_binding: index,
            key,
        })
    }

    fn analyze(
        &self,
        _module_script: Option<&str>,
        _instance_script: Option<&str>,
        _exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        Ok(ScriptInfo {
            lang_id: self.lang_id().to_owned(),
            ..ScriptInfo::default()
        })
    }
}

#[test]
fn parses_top_level_scripts_styles_whitespace_text_and_comments() {
    let source = concat!(
        "\n<script module lang=\"ts\">\nexport const answer = 42;\n</script>\n",
        "<script>let count = 0;</script>\n",
        "<style lang=\"css\">\n.card { color: red; }\n</style>\n",
        "  <!-- exact comment -->\n<h1>Hello</h1>\n"
    );
    let parsed = parse(source, &TestFrontend::in_process()).unwrap();
    assert_eq!(parsed.ast.name, "Component");
    assert_eq!(parsed.ast.source, source);
    assert_eq!(parsed.ast.span, Span::new(0, source.len()));
    assert_eq!(parsed.exprs.expressions.len(), 0);

    let module = parsed.ast.module_script.as_ref().unwrap();
    assert!(module.module);
    assert_eq!(module.lang.as_deref(), Some("ts"));
    assert_eq!(module.content, "\nexport const answer = 42;\n");
    assert_eq!(
        &source[module.content_span.start..module.content_span.end],
        module.content
    );

    let instance = parsed.ast.instance_script.as_ref().unwrap();
    assert!(!instance.module);
    assert_eq!(instance.content, "let count = 0;");
    assert_eq!(parsed.ast.styles.len(), 1);
    assert_eq!(parsed.ast.styles[0].lang.as_deref(), Some("css"));
    assert_eq!(parsed.ast.styles[0].content, "\n.card { color: red; }\n");

    assert!(
        parsed
            .ast
            .body
            .iter()
            .any(|node| matches!(node, Node::Comment { value, .. } if value == " exact comment "))
    );
    assert!(
        parsed
            .ast
            .body
            .iter()
            .any(|node| matches!(node, Node::Text { value, .. } if value == "\n  "))
    );
    assert!(
        parsed
            .ast
            .body
            .iter()
            .any(|node| matches!(node, Node::Element(element) if element.tag == "h1"))
    );
}

#[test]
fn parses_elements_components_self_closing_and_void_tags() {
    let source = "<main id=\"app\" hidden><Widget title=\"Hi\" /><img src={url}><br /></main>";
    let parsed = parse(source, &TestFrontend::in_process()).unwrap();
    let Node::Element(main) = &parsed.ast.body[0] else {
        panic!("expected main element");
    };
    assert_eq!(main.id, svelte_ast::NodeId(0));
    assert_eq!(main.tag, "main");
    assert_eq!(main.span, Span::new(0, source.len()));
    assert!(
        matches!(main.attributes[0], Attribute::Static { ref name, ref value, .. } if name == "id" && value == "app")
    );
    assert!(
        matches!(main.attributes[1], Attribute::Static { ref name, ref value, .. } if name == "hidden" && value.is_empty())
    );

    let Node::Component(component) = &main.children[0] else {
        panic!("expected component");
    };
    assert_eq!(component.name, "Widget");
    assert!(component.self_closing);
    assert!(component.children.is_empty());
    assert!(
        matches!(component.attributes[0], Attribute::Static { ref name, ref value, .. } if name == "title" && value == "Hi")
    );

    let Node::Element(image) = &main.children[1] else {
        panic!("expected img");
    };
    assert!(!image.self_closing);
    assert!(image.children.is_empty());
    assert!(matches!(image.attributes[0], Attribute::Expression { ref name, .. } if name == "src"));
    let Node::Element(br) = &main.children[2] else {
        panic!("expected br");
    };
    assert!(br.self_closing);
}

#[test]
fn parses_all_attribute_forms_events_directives_and_spreads() {
    let source = concat!(
        "<button disabled data-id={user.id} {active} ",
        "onclick={() => { invoke(); }} bind:value={value} ",
        "class:active={isActive} style:color={color} use:action={params} {...props}>Go</button>"
    );
    let parsed = parse(source, &TestFrontend::in_process()).unwrap();
    let Node::Element(button) = &parsed.ast.body[0] else {
        panic!("expected button");
    };
    assert_eq!(button.attributes.len(), 9);
    assert!(
        matches!(button.attributes[0], Attribute::Static { ref name, ref value, .. } if name == "disabled" && value.is_empty())
    );
    assert!(
        matches!(button.attributes[1], Attribute::Expression { ref name, .. } if name == "data-id")
    );
    assert!(
        matches!(button.attributes[2], Attribute::Shorthand { ref name, .. } if name == "active")
    );
    assert!(matches!(button.attributes[3], Attribute::Event { ref event, .. } if event == "click"));
    assert!(matches!(button.attributes[8], Attribute::Spread { .. }));

    let expected_directives = [
        (DirectiveKind::Bind, "Bind"),
        (DirectiveKind::Class, "Class"),
        (DirectiveKind::Style, "Style"),
        (DirectiveKind::Use, "Use"),
    ];
    for (attribute, (expected_kind, serialized_kind)) in
        button.attributes[4..8].iter().zip(expected_directives)
    {
        let Attribute::Directive {
            kind, name, value, ..
        } = attribute
        else {
            panic!("expected directive");
        };
        assert_eq!(*kind, expected_kind);
        assert!(value.is_some());
        assert!(!name.is_empty());
        assert_eq!(
            serde_json::to_value(attribute).unwrap()["Directive"]["kind"],
            serialized_kind
        );
    }

    let contexts: Vec<_> = parsed
        .exprs
        .iter()
        .map(|expression| expression.context)
        .collect();
    assert_eq!(
        contexts,
        vec![
            ExprContext::Attribute,
            ExprContext::ShorthandAttribute,
            ExprContext::EventHandler,
            ExprContext::Directive,
            ExprContext::Directive,
            ExprContext::Directive,
            ExprContext::Directive,
            ExprContext::Attribute,
        ]
    );
    let Attribute::Event { handler, .. } = &button.attributes[3] else {
        unreachable!();
    };
    assert_eq!(parsed.exprs.source(*handler), Some("() => { invoke(); }"));
}

#[test]
fn parses_if_else_if_else_with_nested_content() {
    let source = concat!(
        "{#if user}\n<p>{user.name}</p>\n",
        "{:else if guest}\n<Guest />\n",
        "{:else}\n<span>none</span>\n{/if}"
    );
    let parsed = parse(source, &TestFrontend::in_process()).unwrap();
    let Node::If(if_node) = &parsed.ast.body[0] else {
        panic!("expected if");
    };
    assert_eq!(if_node.span, Span::new(0, source.len()));
    assert_eq!(if_node.branches.len(), 3);
    assert!(if_node.branches[0].condition.is_some());
    assert!(if_node.branches[1].condition.is_some());
    assert!(if_node.branches[2].condition.is_none());
    assert!(
        if_node.branches[0]
            .body
            .iter()
            .any(|node| matches!(node, Node::Element(_)))
    );
    assert!(
        if_node.branches[1]
            .body
            .iter()
            .any(|node| matches!(node, Node::Component(_)))
    );
    assert!(
        if_node.branches[2]
            .body
            .iter()
            .any(|node| matches!(node, Node::Element(_)))
    );
    assert_eq!(
        if_node.branches[0].span.end,
        source.find("{:else if").unwrap()
    );
    assert_eq!(
        if_node.branches[1].span.end,
        source.find("{:else}").unwrap()
    );
    assert_eq!(if_node.branches[2].span.end, source.len());
    assert_eq!(
        parsed.exprs.source(if_node.branches[0].condition.unwrap()),
        Some(" user")
    );
    assert_eq!(
        parsed.exprs.source(if_node.branches[1].condition.unwrap()),
        Some(" guest")
    );
}

#[test]
fn delegates_each_headers_and_uses_the_shared_expression_table() {
    let source = "{#each items as item, idx (item.id)}\n<li>{idx}: {item.name}</li>\n{:else}\n<p>Empty</p>\n{/each}";
    let frontend = TestFrontend::in_process();
    let parsed = parse(source, &frontend).unwrap();
    let Node::Each(each) = &parsed.ast.body[0] else {
        panic!("expected each");
    };
    assert_eq!(each.span, Span::new(0, source.len()));
    assert_eq!(each.body.len(), 3);
    assert!(matches!(each.body[0], Node::Text { ref value, .. } if value == "\n"));
    assert!(matches!(each.body[1], Node::Element(_)));
    assert!(matches!(each.body[2], Node::Text { ref value, .. } if value == "\n"));
    let fallback = each.fallback.as_ref().expect("each fallback");
    assert_eq!(fallback.len(), 3);
    assert!(matches!(fallback[0], Node::Text { ref value, .. } if value == "\n"));
    assert!(matches!(fallback[1], Node::Element(_)));
    assert!(matches!(fallback[2], Node::Text { ref value, .. } if value == "\n"));
    assert_eq!(
        &source[each.header.item_pattern.start..each.header.item_pattern.end],
        "item"
    );
    assert_eq!(
        &source[each.header.index_binding.unwrap().start..each.header.index_binding.unwrap().end],
        "idx"
    );
    assert_eq!(parsed.exprs.source(each.header.iterable), Some("items"));
    assert_eq!(
        parsed.exprs.source(each.header.key.unwrap()),
        Some("item.id")
    );
    assert_eq!(frontend.each_calls.lock().unwrap().len(), 1);
    assert_eq!(
        frontend.each_calls.lock().unwrap()[0],
        Span::new(source.find("items").unwrap(), source.find('}').unwrap())
    );
    let contexts: Vec<_> = parsed
        .exprs
        .iter()
        .map(|expression| expression.context)
        .collect();
    assert_eq!(
        contexts,
        vec![
            ExprContext::EachIterable,
            ExprContext::EachKey,
            ExprContext::Text,
            ExprContext::Text,
        ]
    );
}

#[test]
fn preserves_exact_expression_source_and_utf8_safe_spans() {
    let source = "<p title={ user[\"é\"] }>こんにちは { message } 🌍</p>";
    let parsed = parse_named(source, "Utf8", &TestFrontend::in_process()).unwrap();
    assert_eq!(parsed.ast.name, "Utf8");
    let Node::Element(paragraph) = &parsed.ast.body[0] else {
        panic!("expected paragraph");
    };
    let Attribute::Expression { value, span, .. } = &paragraph.attributes[0] else {
        panic!("expected expression attribute");
    };
    assert_eq!(&source[span.start..span.end], "title={ user[\"é\"] }");
    assert_eq!(parsed.exprs.source(*value), Some(" user[\"é\"] "));
    assert_eq!(
        &source[parsed.exprs.get(*value).unwrap().span.start
            ..parsed.exprs.get(*value).unwrap().span.end],
        " user[\"é\"] "
    );
    assert!(matches!(&paragraph.children[1], Node::Expression { .. }));
    for expression in parsed.exprs.iter() {
        assert!(source.is_char_boundary(expression.span.start));
        assert!(source.is_char_boundary(expression.span.end));
        assert_eq!(
            &source[expression.span.start..expression.span.end],
            expression.source
        );
    }
}

#[test]
fn in_process_scanner_handles_nested_braces_strings_comments_raw_strings_and_templates() {
    let source = concat!(
        "<p data-value={call({ a: [1, (2)] }, \"}\", '}') /* } */} ",
        "data-raw={r##\" } \" \"##} ",
        "data-template={`hi ${name({ nested: true })}`}>",
        "{`outer ${ { value: `inner ${x}` } } end`}</p>"
    );
    let parsed = parse(source, &TestFrontend::in_process()).unwrap();
    assert_eq!(parsed.exprs.expressions.len(), 4);
    assert_eq!(
        parsed.exprs.source(svelte_ast::ExprId(0)),
        Some("call({ a: [1, (2)] }, \"}\", '}') /* } */")
    );
    assert_eq!(
        parsed.exprs.source(svelte_ast::ExprId(1)),
        Some("r##\" } \" \"##")
    );
    assert_eq!(
        parsed.exprs.source(svelte_ast::ExprId(2)),
        Some("`hi ${name({ nested: true })}`")
    );
    assert_eq!(
        parsed.exprs.source(svelte_ast::ExprId(3)),
        Some("`outer ${ { value: `inner ${x}` } } end`")
    );
}

#[test]
fn delegates_expression_scanning_when_lexer_spec_is_absent() {
    let source = "<button onclick={() => { /* } */ alert(\"}\"); }}>{value}</button>";
    let frontend = TestFrontend::delegated();
    let parsed = parse(source, &frontend).unwrap();
    assert!(frontend.scan_calls.load(Ordering::SeqCst) >= 2);
    let Node::Element(button) = &parsed.ast.body[0] else {
        panic!("expected button");
    };
    let Attribute::Event { handler, .. } = &button.attributes[0] else {
        panic!("expected event");
    };
    assert_eq!(
        parsed.exprs.source(*handler),
        Some("() => { /* } */ alert(\"}\"); }")
    );
    assert_eq!(parsed.exprs.source(svelte_ast::ExprId(1)), Some("value"));
}

#[test]
fn reports_helpful_errors_for_invalid_markup() {
    let frontend = TestFrontend::in_process();
    let cases = [
        ("<div></span>", "mismatched_tag"),
        ("<div>", "unclosed_tag"),
        ("<div title=\"oops>", "unclosed_attribute"),
        ("<!--", "unclosed_comment"),
        ("{#if}", "empty_expression"),
        ("{#if value}", "unclosed_block"),
        ("{#if value}{:else if}", "empty_expression"),
        ("{#if value}{:else if guest}", "unclosed_block"),
        ("{#if value}{:else}{:else if other}{/if}", "else_after_else"),
        ("{#each values as value}", "unclosed_block"),
        ("{#each values as value}{:else}", "unclosed_block"),
        ("{#if value}{:else}{/each}", "unexpected_block_boundary"),
        ("{#each values as value}{/if}", "unexpected_block_boundary"),
        (
            "{#each values as value}{:else}{:else}{/each}",
            "duplicate_else",
        ),
        (
            "{#each values as value}{:else if value}{/each}",
            "unexpected_block_boundary",
        ),
        ("{/if}", "unexpected_block_close"),
        ("{:else}", "unexpected_block_continuation"),
        ("{#if value}{:else}{:else}{/if}", "duplicate_else"),
        ("{#await promise}wait{/await}", "unsupported_block"),
        ("{@html html}", "unsupported_svelte_tag"),
        ("{ value ", "unclosed_expression"),
        ("<div>{:else}</div>", "unexpected_block_boundary"),
    ];
    for (source, code) in cases {
        let error = parse(source, &frontend).unwrap_err();
        assert_eq!(
            error.diagnostics[0].code.as_deref(),
            Some(code),
            "{source}: {error}"
        );
        let span = error.diagnostics[0].span.expect("diagnostic span");
        assert!(span.start <= span.end, "{source}");
        assert!(span.end <= source.len(), "{source}");
        assert!(source.is_char_boundary(span.start), "{source}");
        assert!(source.is_char_boundary(span.end), "{source}");
        assert!(!error.diagnostics[0].message.is_empty(), "{source}");
    }
}

#[test]
fn rejects_duplicate_top_level_scripts() {
    let frontend = TestFrontend::in_process();
    let error = parse("<script>one</script><script>two</script>", &frontend).unwrap_err();
    assert_eq!(
        error.diagnostics[0].code.as_deref(),
        Some("duplicate_script")
    );
}

struct InvalidScanFrontend;

impl LanguageFrontend for InvalidScanFrontend {
    fn lang_id(&self) -> &str {
        "invalid"
    }

    fn scan_balanced_expr(
        &self,
        _source: &str,
        start: usize,
    ) -> Result<usize, svelte_ast::ParseError> {
        Ok(start + 1)
    }

    fn parse_each_header(
        &self,
        _source: &str,
        span: Span,
        _exprs: &mut ExprTable,
    ) -> Result<EachHeader, svelte_ast::ParseError> {
        Err(svelte_ast::ParseError::at("unused", span))
    }

    fn analyze(
        &self,
        _module_script: Option<&str>,
        _instance_script: Option<&str>,
        _exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        unreachable!()
    }
}

#[test]
fn validates_offsets_returned_by_a_delegating_frontend() {
    let source = "{é}";
    let error = parse(source, &InvalidScanFrontend).unwrap_err();
    assert_eq!(
        error.diagnostics[0].code.as_deref(),
        Some("invalid_frontend_scan")
    );
    let span = error.diagnostics[0].span.expect("diagnostic span");
    assert!(source.is_char_boundary(span.start));
    assert!(source.is_char_boundary(span.end));
}

#[test]
fn serializes_and_deserializes_the_complete_component() {
    let source = concat!(
        "<script>let value = 1;</script>",
        "<Widget bind:value={value} onclick={() => value++}>",
        "{#each items as item, idx (item.id)}{item}{:else}Empty{/each}",
        "</Widget>"
    );
    let parsed = parse(source, &TestFrontend::in_process()).unwrap();
    let json = serde_json::to_string(&parsed).unwrap();
    assert!(json.contains("\"context\":\"EachIterable\""));
    assert!(json.contains("\"kind\":\"Bind\""));
    let round_trip: svelte_ast::ParsedComponent = serde_json::from_str(&json).unwrap();
    assert_eq!(round_trip, parsed);
}
