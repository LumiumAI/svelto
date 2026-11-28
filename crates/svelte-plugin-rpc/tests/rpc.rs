use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use svelte_ast::{
    CodeGenerator, CompileError, ComponentIr, DomNodeIr, EmitOptions, ExprContext, ExprId,
    ExprTable, FragmentIr, LanguageFrontend, LexerSpec, NodeId, ParseError, ReactiveKind,
    ReactiveSymbol, RenderMode, ScriptInfo, Severity, Span, SymbolId,
};
use svelte_plugin_rpc::{ExternalPlugin, PluginConfig, RpcCodeGenerator, RpcLanguageFrontend};

const MOCK_PLUGIN: &str = env!("CARGO_BIN_EXE_svelte-plugin-rpc-mock");
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct TestDir {
    path: PathBuf,
}

impl TestDir {
    fn new() -> Self {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "svelte-plugin-rpc-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn config() -> PluginConfig {
    PluginConfig::new(MOCK_PLUGIN).shutdown_timeout(Duration::from_secs(2))
}

fn read_trace(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn minimal_ir() -> ComponentIr {
    ComponentIr {
        name: "Counter".into(),
        scope_class: Some("counter".into()),
        scoped_css: Some(".counter {}".into()),
        root: FragmentIr {
            nodes: vec![DomNodeIr::Text {
                id: NodeId(0),
                initial: "hello".into(),
            }],
            ..FragmentIr::default()
        },
    }
}

#[test]
fn one_process_is_reused_and_concurrent_calls_get_monotonic_ids() {
    let temp = TestDir::new();
    let trace = temp.file("trace.jsonl");
    let plugin = ExternalPlugin::launch(config().env("MOCK_PLUGIN_TRACE", &trace)).unwrap();

    assert_eq!(plugin.metadata().lang_id.as_deref(), Some("mock"));
    let frontend = Arc::new(plugin.language_frontend());
    let mut workers = Vec::new();
    for value in 0..16_u32 {
        let frontend = Arc::clone(&frontend);
        workers.push(thread::spawn(move || {
            let src = format!("{{ value: {{ nested: {value} }} }}");
            let end = frontend.scan_balanced_expr(&src, 1).unwrap();
            assert_eq!(end, src.len() - 1);
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }

    let generator: &dyn CodeGenerator = &plugin;
    assert_eq!(generator.target_id(), "mock-target");
    assert_eq!(generator.supported_frontends(), ["mock", "js"]);
    plugin.shutdown().unwrap();

    let events = read_trace(&trace);
    let starts: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "start")
        .collect();
    assert_eq!(starts.len(), 1, "the adapters must share one child process");
    let pid = starts[0]["pid"].as_u64().unwrap();

    let requests: Vec<_> = events
        .iter()
        .filter(|event| event["event"] == "request")
        .collect();
    assert_eq!(requests.len(), 17);
    assert_eq!(requests[0]["method"], "initialize");
    assert!(
        requests[1..]
            .iter()
            .all(|event| event["method"] == "scan_balanced_expr")
    );
    for (index, request) in requests.iter().enumerate() {
        assert_eq!(request["id"].as_u64(), Some(index as u64 + 1));
        assert_eq!(request["pid"].as_u64(), Some(pid));
    }
}

#[test]
fn dual_capability_metadata_and_both_lexer_scan_paths_work() {
    let temp = TestDir::new();
    let plugin = ExternalPlugin::launch(
        config()
            .args(["--lang", "arg-lang"])
            .env("MOCK_PLUGIN_TARGET_ID", "env-target")
            .current_dir(temp.path()),
    )
    .unwrap();

    let frontend: &dyn LanguageFrontend = &plugin;
    let generator: &dyn CodeGenerator = &plugin;
    assert_eq!(frontend.lang_id(), "arg-lang");
    assert_eq!(generator.target_id(), "env-target");
    assert_eq!(generator.supported_frontends(), ["arg-lang", "js"]);
    assert_eq!(
        frontend.lexer_spec(),
        Some(&LexerSpec {
            line_comments: vec!["//".into()],
            block_comments: vec![("/*".into(), "*/".into())],
            string_delimiters: vec!['\'', '"'],
            supports_rust_raw_strings: true,
            supports_js_template_literals: true,
        })
    );

    let ordinary = "{ fn(value: { nested: '}' }) { value } }";
    assert_eq!(
        frontend.scan_balanced_expr(ordinary, 1).unwrap(),
        ordinary.len() - 1
    );

    // Rust raw strings and JavaScript template interpolation exercise the two
    // syntax-specific scanning paths advertised by lexer_spec.
    let raw = "{ r##\" } { \"## + value }";
    assert_eq!(frontend.scan_balanced_expr(raw, 1).unwrap(), raw.len() - 1);
    let template = "{ `hello ${name} }` + value }";
    assert_eq!(
        frontend.scan_balanced_expr(template, 1).unwrap(),
        template.len() - 1
    );
}

#[test]
fn each_header_response_is_allocated_into_the_host_expression_table() {
    let frontend = RpcLanguageFrontend::launch(config()).unwrap();
    let src = "λ items as item, index (item.id)";
    let header_span = Span::new("λ ".len(), src.len());
    let mut exprs = ExprTable::default();
    exprs.alloc(Span::new(0, 1), "existing-0", ExprContext::Other);
    exprs.alloc(Span::new(1, 2), "existing-1", ExprContext::Other);

    let header = frontend
        .parse_each_header(src, header_span, &mut exprs)
        .unwrap();

    assert_eq!(header.iterable, ExprId(2));
    assert_eq!(header.key, Some(ExprId(3)));
    assert_eq!(
        &src[header.item_pattern.start..header.item_pattern.end],
        "item"
    );
    let index = header.index_binding.unwrap();
    assert_eq!(&src[index.start..index.end], "index");
    assert_eq!(exprs.expressions.len(), 4);
    assert_eq!(exprs.expressions[0].source, "existing-0");
    assert_eq!(exprs.expressions[1].source, "existing-1");
    assert_eq!(exprs.expressions[2].id, ExprId(2));
    assert_eq!(exprs.expressions[2].source, "items");
    assert_eq!(exprs.expressions[2].context, ExprContext::EachIterable);
    assert_eq!(
        &src[exprs.expressions[2].span.start..exprs.expressions[2].span.end],
        "items"
    );
    assert_eq!(exprs.expressions[3].id, ExprId(3));
    assert_eq!(exprs.expressions[3].source, "item.id");
    assert_eq!(exprs.expressions[3].context, ExprContext::EachKey);
    assert_eq!(
        &src[exprs.expressions[3].span.start..exprs.expressions[3].span.end],
        "item.id"
    );
}

#[test]
fn analyze_and_generate_round_trip_including_arbitrary_host_data() {
    let module = "export let count: i32 = 0;";
    let instance = "$: doubled = count * 2;";
    let plugin = ExternalPlugin::launch(config().envs([
        ("MOCK_PLUGIN_EXPECT_MODULE", module),
        ("MOCK_PLUGIN_EXPECT_INSTANCE", instance),
        ("MOCK_PLUGIN_EXPECT_EXPR_COUNT", "2"),
    ]))
    .unwrap();
    let mut exprs = ExprTable::default();
    exprs.alloc(Span::new(0, 5), "count", ExprContext::Text);
    exprs.alloc(Span::new(6, 17), "count + 1", ExprContext::Attribute);

    let frontend: &dyn LanguageFrontend = &plugin;
    let script = frontend
        .analyze(Some(module), Some(instance), &exprs)
        .unwrap();
    let host_data = vec![0, 1, 2, 127, 128, 254, 255, 0, 10, 13];
    assert_eq!(
        script,
        ScriptInfo {
            lang_id: "mock".into(),
            reactive_symbols: vec![ReactiveSymbol {
                id: SymbolId(0),
                name: "count".into(),
                kind: ReactiveKind::Signal,
                mutable: true,
                type_name: Some("i32".into()),
                declaration_span: Some(Span::new(0, 5)),
            }],
            expr_reads: vec![
                (ExprId(0), vec![SymbolId(0)]),
                (ExprId(1), vec![SymbolId(0)])
            ],
            expr_writes: Vec::new(),
            host_data: host_data.clone(),
            warnings: vec![svelte_ast::Diagnostic::warning("mock analysis warning")],
        }
    );

    let ir = minimal_ir();
    let options = EmitOptions {
        mode: RenderMode::Hydrate,
        module_name: "counter-module".into(),
        emit_source_maps: true,
    };
    let generator: &dyn CodeGenerator = &plugin;
    let output = generator.generate(&ir, &script, &options).unwrap();
    assert_eq!(output.files.len(), 1);
    assert_eq!(output.files[0].relative_path, "Counter.js");
    assert_eq!(
        output.files[0].contents,
        "target=mock-target lang=mock mode=Hydrate module=counter-module nodes=1 scoped=Some(\".counter {}\")\nhost_data=0001027f80feff000a0d\n"
    );
    assert_eq!(
        output.files[0].source_map.as_deref(),
        Some("{\"version\":3,\"sources\":[]}")
    );
    assert_eq!(output.css.as_deref(), Some(".mock { color: red; }\n"));

    // The separate adapter uses the same initialized process and sees the
    // exact same ScriptInfo, including non-UTF-8 host_data bytes.
    let adapter = plugin.code_generator();
    assert_eq!(adapter.generate(&ir, &script, &options).unwrap(), output);
}

#[test]
fn expression_aware_generation_sends_the_shared_table() {
    let plugin =
        ExternalPlugin::launch(config().env("MOCK_PLUGIN_EXPECT_GENERATE_EXPR_COUNT", "1"))
            .unwrap();
    let mut exprs = ExprTable::default();
    exprs.alloc(Span::new(0, 5), "count", ExprContext::Text);
    let generator: &dyn CodeGenerator = &plugin;
    let output = generator
        .generate_with_exprs(
            &minimal_ir(),
            &ScriptInfo::default(),
            &exprs,
            &EmitOptions::default(),
        )
        .unwrap();
    assert_eq!(output.files[0].relative_path, "Counter.js");
}

#[test]
fn source_aware_analysis_sends_the_complete_component() {
    let source = "<button>{count}</button>";
    let plugin = ExternalPlugin::launch(config().envs([
        ("MOCK_PLUGIN_EXPECT_SOURCE", source),
        ("MOCK_PLUGIN_EXPECT_SOURCE_NAME", "Counter.svelte"),
    ]))
    .unwrap();
    let frontend: &dyn LanguageFrontend = &plugin;
    let script = frontend
        .analyze_source(source, "Counter.svelte", None, None, &ExprTable::default())
        .unwrap();
    assert_eq!(script.lang_id, "mock");
}

#[test]
fn json_rpc_errors_surface_as_parse_and_compile_diagnostics() {
    let frontend = RpcLanguageFrontend::launch(
        config().env("MOCK_PLUGIN_RPC_ERROR_METHOD", "scan_balanced_expr"),
    )
    .unwrap();
    let error = frontend.scan_balanced_expr("{ value }", 1).unwrap_err();
    assert_eq!(error.diagnostics.len(), 1);
    assert_eq!(error.diagnostics[0].severity, Severity::Error);
    assert_eq!(error.diagnostics[0].code.as_deref(), Some("RPC_-32042"));
    assert!(error.diagnostics[0].message.contains("mock plugin failure"));
    assert!(
        error.diagnostics[0]
            .message
            .contains("intentional test error")
    );
    // A valid JSON-RPC error does not desynchronize or close the connection.
    assert!(frontend.analyze(None, None, &ExprTable::default()).is_ok());

    let generator =
        RpcCodeGenerator::launch(config().env("MOCK_PLUGIN_RPC_ERROR_METHOD", "generate")).unwrap();
    let error: CompileError = generator
        .generate(
            &minimal_ir(),
            &ScriptInfo::default(),
            &EmitOptions::default(),
        )
        .unwrap_err();
    assert_eq!(error.diagnostics[0].code.as_deref(), Some("RPC_-32042"));
    assert!(error.diagnostics[0].message.contains("mock plugin failure"));
}

#[test]
fn structured_rpc_diagnostics_are_preserved() {
    let frontend = RpcLanguageFrontend::launch(config().envs([
        ("MOCK_PLUGIN_RPC_ERROR_METHOD", "scan_balanced_expr"),
        ("MOCK_PLUGIN_STRUCTURED_ERROR", "1"),
    ]))
    .unwrap();
    let error = frontend.scan_balanced_expr("{ value }", 1).unwrap_err();
    assert_eq!(error.diagnostics.len(), 1);
    assert_eq!(
        error.diagnostics[0].code.as_deref(),
        Some("mock_structured")
    );
    assert_eq!(error.diagnostics[0].span, Some(Span::new(1, 2)));
    assert_eq!(error.diagnostics[0].message, "structured plugin diagnostic");
}

#[test]
fn malformed_responses_are_protocol_errors_and_close_the_connection() {
    for mode in [
        "bad-json",
        "bad-version",
        "wrong-id",
        "missing-result",
        "invalid-result",
    ] {
        let plugin = ExternalPlugin::launch(
            config()
                .env("MOCK_PLUGIN_MALFORMED_METHOD", "scan_balanced_expr")
                .env("MOCK_PLUGIN_MALFORMED_MODE", mode),
        )
        .unwrap();
        let error: ParseError = plugin.scan_balanced_expr("{ value }", 1).unwrap_err();
        assert!(
            error.to_string().contains("plugin protocol error"),
            "{mode}: {error}"
        );
        let closed: ParseError = plugin.scan_balanced_expr("{ value }", 1).unwrap_err();
        assert!(closed.to_string().contains("closed"), "{mode}: {closed}");
    }

    let plugin = ExternalPlugin::launch(config().env("MOCK_PLUGIN_MODE", "exit-early")).unwrap();
    let error: ParseError = plugin.scan_balanced_expr("{ value }", 1).unwrap_err();
    assert!(error.to_string().contains("closed stdout"));
}

#[test]
fn stderr_is_drained_and_eof_shutdown_is_clean() {
    let temp = TestDir::new();
    let trace = temp.file("trace.jsonl");
    let marker = temp.file("exited.txt");
    let plugin = ExternalPlugin::launch(
        config()
            .env("MOCK_PLUGIN_TRACE", &trace)
            .env("MOCK_PLUGIN_EXIT_MARKER", &marker)
            .env("MOCK_PLUGIN_STDERR_REPEAT", "131072"),
    )
    .unwrap();

    // This would block the child if stderr were not drained concurrently.
    assert_eq!(plugin.scan_balanced_expr("{ value }", 1).unwrap(), 8);
    plugin.shutdown().unwrap();

    let mut expected_stderr = b"mock-stderr\n".to_vec();
    expected_stderr.extend(std::iter::repeat_n(0xa5, 131072));
    assert_eq!(plugin.client().stderr(), expected_stderr);
    assert!(plugin.client().stderr_text().contains("mock-stderr"));
    assert_eq!(plugin.client().stderr_error(), None);

    let marker_pid = fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse::<u64>()
        .unwrap();
    let events = read_trace(&trace);
    assert_eq!(events[0]["event"], "start");
    assert_eq!(events[0]["pid"].as_u64(), Some(marker_pid));

    let closed = plugin
        .client()
        .call::<Value>("initialize", None)
        .unwrap_err();
    assert!(matches!(closed, svelte_plugin_rpc::PluginError::Closed));
    // Dropping after explicit shutdown is idempotent.
    drop(plugin);
    assert!(marker.is_file());
}

#[test]
fn dropping_the_last_connection_clone_shuts_down_the_child() {
    let temp = TestDir::new();
    let marker = temp.file("drop-exited.txt");
    let frontend = {
        let plugin =
            ExternalPlugin::launch(config().env("MOCK_PLUGIN_EXIT_MARKER", &marker)).unwrap();
        plugin.language_frontend()
    };

    // The adapter is the last owner of the shared session at this point.
    drop(frontend);
    assert!(marker.is_file());
}

#[test]
fn shutdown_kills_a_child_that_ignores_eof() {
    let plugin = ExternalPlugin::launch(
        config()
            .shutdown_timeout(Duration::from_millis(50))
            .env("MOCK_PLUGIN_MODE", "ignore-eof"),
    )
    .unwrap();
    let started = Instant::now();
    plugin.shutdown().unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    plugin.shutdown().unwrap();
}

#[test]
fn config_and_spawn_errors_are_ergonomic() {
    let config = PluginConfig::new("definitely-not-a-real-svelte-plugin-executable")
        .arg("--version")
        .env("KEY", "VALUE")
        .env_remove("REMOVE_ME");
    assert_eq!(
        config.program(),
        std::ffi::OsStr::new("definitely-not-a-real-svelte-plugin-executable")
    );
    assert_eq!(config.arguments(), [std::ffi::OsString::from("--version")]);
    assert!(ExternalPlugin::launch(config).is_err());
}
