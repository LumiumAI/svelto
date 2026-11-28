use std::env;
use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::process;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use svelte_ast::{
    ComponentIr, Diagnostic, EmitOptions, ExprContext, ExprId, ExprTable, Expression,
    GeneratedFile, GeneratedOutput, LexerSpec, ReactiveKind, ReactiveSymbol, ScriptInfo, Span,
    SymbolId,
};

fn main() {
    if let Err(error) = run() {
        let _ = writeln!(io::stderr().lock(), "mock plugin failed: {error}");
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    emit_stderr()?;
    trace(json!({ "event": "start", "pid": process::id() }));

    let stdin = io::stdin();
    let mut input = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut output = BufWriter::new(stdout.lock());

    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            break;
        }
        let request: Value = serde_json::from_str(&line)?;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        trace(json!({ "event": "request", "pid": process::id(), "id": id, "method": method }));

        match handle(&request, &method)? {
            Response::Value(response) => {
                serde_json::to_writer(&mut output, &response)?;
                output.write_all(b"\n")?;
            }
            Response::Raw(response) => {
                output.write_all(response.as_bytes())?;
            }
        }
        output.flush()?;

        if method == "initialize" && env::var("MOCK_PLUGIN_MODE").as_deref() == Ok("exit-early") {
            return Ok(());
        }
    }

    if env::var("MOCK_PLUGIN_MODE").as_deref() == Ok("ignore-eof") {
        loop {
            thread::sleep(Duration::from_secs(1));
        }
    }

    if let Some(path) = env::var_os("MOCK_PLUGIN_EXIT_MARKER") {
        fs::write(path, format!("{}\n", process::id()))?;
    }
    Ok(())
}

enum Response {
    Value(Value),
    Raw(&'static str),
}

fn handle(request: &Value, method: &str) -> Result<Response, Box<dyn Error>> {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let params = request.get("params").cloned().unwrap_or(Value::Null);

    if env::var("MOCK_PLUGIN_MALFORMED_METHOD").as_deref() == Ok(method) {
        let mode = env::var("MOCK_PLUGIN_MALFORMED_MODE").unwrap_or_default();
        return Ok(match mode.as_str() {
            "bad-json" => Response::Raw("{not valid json}\n"),
            "bad-version" => Response::Value(json!({
                "jsonrpc": "1.0", "id": id, "result": { "end": 0 }
            })),
            "wrong-id" => Response::Value(json!({
                "jsonrpc": "2.0", "id": 9999, "result": { "end": 0 }
            })),
            "missing-result" => Response::Value(json!({ "jsonrpc": "2.0", "id": id })),
            "invalid-result" => Response::Value(json!({
                "jsonrpc": "2.0", "id": id, "result": { "end": "not-a-number" }
            })),
            _ => return Err(format!("unknown malformed mode {mode}").into()),
        });
    }

    if env::var("MOCK_PLUGIN_RPC_ERROR_METHOD").as_deref() == Ok(method) {
        let data = if env::var("MOCK_PLUGIN_STRUCTURED_ERROR").is_ok() {
            json!({
                "diagnostics": [{
                    "severity": "Error",
                    "code": "mock_structured",
                    "message": "structured plugin diagnostic",
                    "span": { "start": 1, "end": 2 }
                }]
            })
        } else {
            json!({ "detail": "intentional test error" })
        };
        return Ok(Response::Value(error_response(
            id,
            -32042,
            "mock plugin failure",
            Some(data),
        )));
    }

    let result = match method {
        "initialize" => initialize(),
        "scan_balanced_expr" => scan(&params),
        "parse_each_header" => parse_each_header(&params),
        "analyze" => analyze(&params),
        "generate" => generate(&params),
        _ => {
            return Ok(Response::Value(error_response(
                id,
                -32601,
                "method not found",
                None,
            )));
        }
    };
    Ok(Response::Value(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(message) => error_response(id, -32002, &message.to_string(), None),
    }))
}

fn initialize() -> Result<Value, Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let arg_lang = args
        .windows(2)
        .find(|pair| pair[0] == "--lang")
        .map(|pair| pair[1].clone());
    let lang_id = arg_lang
        .or_else(|| env::var("MOCK_PLUGIN_LANG_ID").ok())
        .unwrap_or_else(|| "mock".into());
    let target_id = env::var("MOCK_PLUGIN_TARGET_ID").unwrap_or_else(|_| "mock-target".into());
    let lexer_spec = LexerSpec {
        line_comments: vec!["//".into()],
        block_comments: vec![("/*".into(), "*/".into())],
        string_delimiters: vec!['\'', '"'],
        supports_rust_raw_strings: true,
        supports_js_template_literals: true,
    };
    Ok(json!({
        "lang_id": lang_id,
        "target_id": target_id,
        "supported_frontends": [lang_id, "js"],
        "lexer_spec": lexer_spec,
    }))
}

fn scan(params: &Value) -> Result<Value, Box<dyn Error>> {
    let src = params
        .get("src")
        .and_then(Value::as_str)
        .ok_or("scan src must be a string")?;
    let start = params
        .get("start")
        .and_then(Value::as_u64)
        .ok_or("scan start must be an integer")? as usize;
    let end = balanced_end(src, start)?;
    Ok(json!({ "end": end }))
}

fn parse_each_header(params: &Value) -> Result<Value, Box<dyn Error>> {
    let src = params
        .get("src")
        .and_then(Value::as_str)
        .ok_or("header src must be a string")?;
    let span: Span = serde_json::from_value(
        params
            .get("header_span")
            .cloned()
            .ok_or("missing header_span")?,
    )?;
    let next = params
        .get("next_expr_id")
        .and_then(Value::as_u64)
        .ok_or("missing next_expr_id")? as u32;
    if span.start > span.end || !src.is_char_boundary(span.start) || !src.is_char_boundary(span.end)
    {
        return Err("invalid header span".into());
    }

    let header = &src[span.start..span.end];
    let as_at = header
        .find(" as ")
        .ok_or("mock each header expects '<iterable> as <pattern>'")?;
    let iterable = trim_range(header, 0, as_at);
    let right_start = as_at + 4;
    let right = &header[right_start..];
    let (item, rest) = right
        .split_once(',')
        .ok_or("mock each header expects an index binding")?;
    let item_raw_len = item.len();
    let item = trim_range(right, 0, item_raw_len);
    let item_start = find_text(header, right_start, &right[item.0..item.1])?;
    let item_span = Span::new(
        span.start + item_start,
        span.start + item_start + (item.1 - item.0),
    );

    let open = rest
        .find('(')
        .ok_or("mock each header expects a key expression")?;
    let close = rest.rfind(')').ok_or("unclosed each key expression")?;
    let index = trim_range(rest, 0, open);
    let rest_start = right_start + item_raw_len + 1;
    let index_start = find_text(header, rest_start, &rest[index.0..index.1])?;
    let index_span = Span::new(
        span.start + index_start,
        span.start + index_start + (index.1 - index.0),
    );

    let key = trim_range(rest, open + 1, close);
    let key_start = rest_start + find_text(rest, open + 1, &rest[key.0..key.1])? + span.start;
    let key_span = Span::new(key_start, key_start + (key.1 - key.0));

    let iterable_start = span.start + iterable.0;
    let iterable_span = Span::new(iterable_start, iterable_start + (iterable.1 - iterable.0));
    let new_exprs = vec![
        Expression {
            id: ExprId(next),
            span: iterable_span,
            source: header[iterable.0..iterable.1].to_owned(),
            context: ExprContext::EachIterable,
        },
        Expression {
            id: ExprId(next + 1),
            span: key_span,
            source: rest[key.0..key.1].to_owned(),
            context: ExprContext::EachKey,
        },
    ];
    Ok(json!({
        "header": {
            "iterable": ExprId(next),
            "item_pattern": item_span,
            "index_binding": index_span,
            "key": ExprId(next + 1),
        },
        "new_exprs": new_exprs,
    }))
}

fn analyze(params: &Value) -> Result<Value, Box<dyn Error>> {
    expect_param(params, "source", "MOCK_PLUGIN_EXPECT_SOURCE")?;
    expect_param(params, "source_name", "MOCK_PLUGIN_EXPECT_SOURCE_NAME")?;
    expect_param(params, "module_script", "MOCK_PLUGIN_EXPECT_MODULE")?;
    expect_param(params, "instance_script", "MOCK_PLUGIN_EXPECT_INSTANCE")?;
    if let Ok(expected) = env::var("MOCK_PLUGIN_EXPECT_EXPR_COUNT") {
        let exprs: ExprTable =
            serde_json::from_value(params.get("exprs").cloned().ok_or("missing exprs")?)?;
        if exprs.expressions.len() != expected.parse::<usize>()? {
            return Err("unexpected expression count".into());
        }
    }
    let exprs: ExprTable =
        serde_json::from_value(params.get("exprs").cloned().ok_or("missing exprs")?)?;
    let lang_id = env::var("MOCK_PLUGIN_LANG_ID").unwrap_or_else(|_| "mock".into());
    let info = ScriptInfo {
        lang_id,
        reactive_symbols: vec![ReactiveSymbol {
            id: SymbolId(0),
            name: "count".into(),
            kind: ReactiveKind::Signal,
            mutable: true,
            type_name: Some("i32".into()),
            declaration_span: Some(Span::new(0, 5)),
        }],
        expr_reads: exprs
            .expressions
            .iter()
            .map(|expression| (expression.id, vec![SymbolId(0)]))
            .collect(),
        expr_writes: Vec::new(),
        host_data: vec![0, 1, 2, 127, 128, 254, 255, 0, 10, 13],
        warnings: vec![Diagnostic::warning("mock analysis warning")],
    };
    Ok(serde_json::to_value(info)?)
}

fn generate(params: &Value) -> Result<Value, Box<dyn Error>> {
    if let Ok(expected) = env::var("MOCK_PLUGIN_EXPECT_GENERATE_EXPR_COUNT") {
        let exprs: ExprTable =
            serde_json::from_value(params.get("exprs").cloned().ok_or("missing exprs")?)?;
        if exprs.expressions.len() != expected.parse::<usize>()? {
            return Err("unexpected generate expression count".into());
        }
    }
    let ir: ComponentIr = serde_json::from_value(params.get("ir").cloned().ok_or("missing ir")?)?;
    let script: ScriptInfo =
        serde_json::from_value(params.get("script").cloned().ok_or("missing script")?)?;
    let options: EmitOptions =
        serde_json::from_value(params.get("options").cloned().ok_or("missing options")?)?;
    let target_id = env::var("MOCK_PLUGIN_TARGET_ID").unwrap_or_else(|_| "mock-target".into());
    let mode = serde_json::to_value(options.mode)?;
    let host_hex = script
        .host_data
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let contents = format!(
        "target={target_id} lang={} mode={} module={} nodes={} scoped={:?}\nhost_data={host_hex}\n",
        script.lang_id,
        mode.as_str().unwrap_or("unknown"),
        options.module_name,
        ir.root.nodes.len(),
        ir.scoped_css,
    );
    let output = GeneratedOutput {
        files: vec![GeneratedFile {
            relative_path: format!("{}.js", ir.name),
            contents,
            source_map: options
                .emit_source_maps
                .then(|| "{\"version\":3,\"sources\":[]}".to_owned()),
        }],
        css: Some(".mock { color: red; }\n".into()),
    };
    Ok(serde_json::to_value(output)?)
}

fn expect_param(params: &Value, key: &str, env_key: &str) -> Result<(), Box<dyn Error>> {
    if let Ok(expected) = env::var(env_key) {
        let actual = params.get(key).and_then(Value::as_str);
        if actual != Some(expected.as_str()) {
            return Err(format!("unexpected {key}").into());
        }
    }
    Ok(())
}

fn error_response(id: Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

fn emit_stderr() -> Result<(), Box<dyn Error>> {
    let mut stderr = io::stderr().lock();
    if let Ok(repeat) = env::var("MOCK_PLUGIN_STDERR_REPEAT") {
        stderr.write_all(b"mock-stderr\n")?;
        let count = repeat.parse::<usize>()?;
        let chunk = vec![0xa5; 8192];
        let mut remaining = count;
        while remaining > 0 {
            let write = remaining.min(chunk.len());
            stderr.write_all(&chunk[..write])?;
            remaining -= write;
        }
        stderr.flush()?;
    }
    Ok(())
}

fn trace(event: Value) {
    let Some(path) = env::var_os("MOCK_PLUGIN_TRACE") else {
        return;
    };
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = serde_json::to_writer(&mut file, &event);
    let _ = file.write_all(b"\n");
}

fn trim_range(text: &str, mut start: usize, mut end: usize) -> (usize, usize) {
    while start < end && text.as_bytes()[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && text.as_bytes()[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    (start, end)
}

fn find_text(text: &str, start: usize, needle: &str) -> Result<usize, Box<dyn Error>> {
    text[start..]
        .find(needle)
        .map(|offset| start + offset)
        .ok_or_else(|| format!("could not locate {needle:?}").into())
}

fn balanced_end(src: &str, start: usize) -> Result<usize, Box<dyn Error>> {
    if start > src.len() || !src.is_char_boundary(start) {
        return Err("invalid expression start".into());
    }
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Context {
        Code,
        TemplateInterpolation,
    }
    enum Mode {
        Code,
        Template,
        SingleQuote,
        DoubleQuote,
        LineComment,
        BlockComment,
    }

    let mut contexts = vec![Context::Code];
    let mut mode = Mode::Code;
    let mut i = start;
    while i < src.len() {
        match mode {
            Mode::Code => match src.as_bytes()[i] {
                b'/' if src.as_bytes().get(i + 1) == Some(&b'/') => {
                    mode = Mode::LineComment;
                    i += 2;
                }
                b'/' if src.as_bytes().get(i + 1) == Some(&b'*') => {
                    mode = Mode::BlockComment;
                    i += 2;
                }
                b'\'' => {
                    mode = Mode::SingleQuote;
                    i += 1;
                }
                b'"' => {
                    mode = Mode::DoubleQuote;
                    i += 1;
                }
                b'`' => {
                    mode = Mode::Template;
                    i += 1;
                }
                b'{' => {
                    contexts.push(Context::Code);
                    i += 1;
                }
                b'}' => {
                    let context = contexts.pop().ok_or("unbalanced expression")?;
                    if contexts.is_empty() {
                        return Ok(i);
                    }
                    if context == Context::TemplateInterpolation {
                        mode = Mode::Template;
                    }
                    i += 1;
                }
                b'r' | b'b' => {
                    if let Some(end) = raw_string_end(src, i) {
                        i = end;
                    } else {
                        i += next_char_len(src, i);
                    }
                }
                _ => i += next_char_len(src, i),
            },
            Mode::Template => match src.as_bytes()[i] {
                b'\\' => i = skip_escape(src, i),
                b'`' => {
                    mode = Mode::Code;
                    i += 1;
                }
                b'$' if src.as_bytes().get(i + 1) == Some(&b'{') => {
                    contexts.push(Context::TemplateInterpolation);
                    mode = Mode::Code;
                    i += 2;
                }
                _ => i += next_char_len(src, i),
            },
            Mode::SingleQuote | Mode::DoubleQuote => {
                let quote = if matches!(mode, Mode::SingleQuote) {
                    b'\''
                } else {
                    b'"'
                };
                if src.as_bytes()[i] == b'\\' {
                    i = skip_escape(src, i);
                } else if src.as_bytes()[i] == quote {
                    mode = Mode::Code;
                    i += 1;
                } else {
                    i += next_char_len(src, i);
                }
            }
            Mode::LineComment => {
                if src.as_bytes()[i] == b'\n' {
                    mode = Mode::Code;
                }
                i += next_char_len(src, i);
            }
            Mode::BlockComment => {
                if src.as_bytes().get(i..i + 2) == Some(b"*/") {
                    mode = Mode::Code;
                    i += 2;
                } else {
                    i += next_char_len(src, i);
                }
            }
        }
    }
    Err("unbalanced expression".into())
}

fn raw_string_end(src: &str, start: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = start;
    if bytes[i] == b'b' {
        i += 1;
    }
    if bytes.get(i) != Some(&b'r') {
        return None;
    }
    i += 1;
    let hashes_start = i;
    while bytes.get(i) == Some(&b'#') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    let hashes = i - hashes_start - 1;
    while i + hashes < bytes.len() {
        if bytes[i] == b'"'
            && bytes[i + 1..i + 1 + hashes]
                .iter()
                .all(|byte| *byte == b'#')
        {
            return Some(i + hashes + 1);
        }
        i += 1;
    }
    None
}

fn skip_escape(src: &str, start: usize) -> usize {
    let next = start + 1;
    if next < src.len() {
        next + next_char_len(src, next)
    } else {
        next
    }
}

fn next_char_len(src: &str, start: usize) -> usize {
    src[start..].chars().next().map_or(1, char::len_utf8)
}
