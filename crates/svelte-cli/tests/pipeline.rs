use svelte_ast::{
    CompileError, EachHeader, EmitOptions, ExprContext, ExprTable, LanguageFrontend, LexerSpec,
    ParseError, ScriptInfo, Span,
};
use svelte_cli::{IrDumper, compile_file, compile_file_to_with_css_path, compile_source};

struct ReferenceFrontend;

impl ReferenceFrontend {
    fn spec() -> &'static LexerSpec {
        static SPEC: std::sync::OnceLock<LexerSpec> = std::sync::OnceLock::new();
        SPEC.get_or_init(|| LexerSpec {
            line_comments: vec!["//".into()],
            block_comments: vec![("/*".into(), "*/".into())],
            string_delimiters: vec!['\'', '"'],
            supports_rust_raw_strings: true,
            supports_js_template_literals: true,
        })
    }
}

impl LanguageFrontend for ReferenceFrontend {
    fn lang_id(&self) -> &str {
        "reference"
    }

    fn lexer_spec(&self) -> Option<&LexerSpec> {
        Some(Self::spec())
    }

    fn scan_balanced_expr(&self, _src: &str, _start: usize) -> Result<usize, ParseError> {
        Err(ParseError::new(
            "the reference frontend expects the parser's in-process scanner",
        ))
    }

    fn parse_each_header(
        &self,
        src: &str,
        header_span: Span,
        exprs: &mut ExprTable,
    ) -> Result<EachHeader, ParseError> {
        let raw = &src[header_span.start..header_span.end];
        let trimmed = raw.trim();
        let leading = raw.len() - raw.trim_start().len();
        let base = header_span.start + leading;
        let (iterable, binding) = trimmed
            .split_once(" as ")
            .ok_or_else(|| ParseError::at("expected `as` in each header", header_span))?;
        let iterable = iterable.trim();
        let iterable_start = base + trimmed.find(iterable).unwrap();
        let iterable_id = exprs.alloc(
            Span::new(iterable_start, iterable_start + iterable.len()),
            iterable,
            ExprContext::EachIterable,
        );

        let binding_offset = trimmed.find(binding).unwrap();
        let binding_start = base + binding_offset;
        let (pattern, key) = if let Some(open) = binding.rfind('(') {
            let key = binding[open + 1..binding.len() - 1].trim();
            let key_start =
                binding_start + open + 1 + binding[open + 1..binding.len() - 1].find(key).unwrap();
            (
                &binding[..open],
                Some(exprs.alloc(
                    Span::new(key_start, key_start + key.len()),
                    key,
                    ExprContext::EachKey,
                )),
            )
        } else {
            (binding, None)
        };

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
            let item = pattern.trim();
            let item_start = binding_start + binding.find(item).unwrap();
            (Span::new(item_start, item_start + item.len()), None)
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
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        Ok(ScriptInfo {
            lang_id: self.lang_id().into(),
            expr_reads: exprs.iter().map(|expr| (expr.id, vec![])).collect(),
            host_data: b"reference-host-data".to_vec(),
            ..ScriptInfo::default()
        })
    }
}

#[test]
fn counter_fixture_compiles_through_the_full_pipeline() {
    let source = include_str!("../../../tests/fixtures/Counter.svelte");
    let compiled = compile_source(
        source,
        "Counter",
        &ReferenceFrontend,
        &IrDumper,
        &EmitOptions::default(),
    )
    .unwrap();

    assert_eq!(compiled.ir.name, "Counter");
    assert_eq!(compiled.script.host_data, b"reference-host-data");
    assert!(
        compiled
            .ir
            .scope_class
            .as_deref()
            .unwrap()
            .starts_with("svelte-")
    );
    assert!(
        compiled
            .ir
            .scoped_css
            .as_ref()
            .unwrap()
            .contains(".btn.svelte-")
    );
    assert_eq!(compiled.output.files.len(), 1);
    assert!(
        compiled.output.files[0]
            .contents
            .contains("\"name\": \"Counter\"")
    );
    assert!(compiled.output.css.is_some());
}

#[test]
fn flow_fixture_lowers_nested_if_and_each_regions() {
    let source = include_str!("../../../tests/fixtures/Flow.svelte");
    let compiled = compile_source(
        source,
        "Flow",
        &ReferenceFrontend,
        &IrDumper,
        &EmitOptions::default(),
    )
    .unwrap();
    assert_eq!(compiled.ir.root.regions.len(), 1);
    assert!(matches!(
        compiled.ir.root.regions[0],
        svelte_ast::RegionIr::If { .. }
    ));
}

#[test]
fn unicode_and_malformed_fixtures_are_handled_safely() {
    let source = include_str!("../../../tests/fixtures/Unicode.svelte");
    let compiled = compile_source(
        source,
        "Unicode",
        &ReferenceFrontend,
        &IrDumper,
        &EmitOptions::default(),
    )
    .unwrap();
    assert_eq!(compiled.ir.name, "Unicode");

    for fixture in [
        include_str!("../../../tests/fixtures/UnclosedIf.svelte"),
        include_str!("../../../tests/fixtures/MismatchedTag.svelte"),
    ] {
        let error = compile_source(
            fixture,
            "Invalid",
            &ReferenceFrontend,
            &IrDumper,
            &EmitOptions::default(),
        )
        .unwrap_err();
        assert!(!error.diagnostics.is_empty());
    }
}

#[test]
fn applicable_official_svelte_samples_parse_without_grammar_fork() {
    let samples = [
        (
            "event-attribute",
            include_str!("../../../tests/official/event-attribute/main.svelte"),
        ),
        (
            "guard-if-nested",
            include_str!("../../../tests/official/guard-if-nested/main.svelte"),
        ),
        (
            "guard-else-effect",
            include_str!("../../../tests/official/guard-else-effect/main.svelte"),
        ),
        (
            "each-updates-2",
            include_str!("../../../tests/official/each-updates-2/main.svelte"),
        ),
        (
            "each-updates-10",
            include_str!("../../../tests/official/each-updates-10/main.svelte"),
        ),
        (
            "class-directive",
            include_str!("../../../tests/official/class-directive/main.svelte"),
        ),
    ];

    for (name, source) in samples {
        let parsed = svelte_parser::parse_named(source, name, &ReferenceFrontend)
            .unwrap_or_else(|error| panic!("official sample {name} failed to parse: {error}"));
        assert_eq!(parsed.ast.name, name);
        assert!(!parsed.ast.body.is_empty());
    }
}

#[test]
fn compile_file_uses_the_file_stem_as_component_name() {
    let compiled = compile_file(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/Counter.svelte"),
        &ReferenceFrontend,
        &IrDumper,
        &EmitOptions::default(),
    )
    .unwrap();
    assert_eq!(compiled.ir.name, "Counter");

    let output_dir = std::env::temp_dir().join(format!("svelto-pipeline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&output_dir);
    let (compiled, written) = compile_file_to_with_css_path(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/Counter.svelte"),
        &ReferenceFrontend,
        &IrDumper,
        &EmitOptions::default(),
        &output_dir,
        "assets/Counter.css",
    )
    .unwrap();
    assert_eq!(compiled.ir.name, "Counter");
    assert!(written.iter().all(|path| path.is_file()));
    assert!(
        written
            .iter()
            .any(|path| path.ends_with("assets/Counter.css"))
    );
    let _ = std::fs::remove_dir_all(output_dir);
}
