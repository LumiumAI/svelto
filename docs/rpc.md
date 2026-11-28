# `svelte-plugin-rpc`

External frontends and generators communicate over newline-delimited JSON-RPC 2.0. A plugin process is spawned once per build and reused for every component. Requests use monotonically increasing numeric IDs; responses may arrive in any order, although the Rust bridge currently serializes calls.

## Lifecycle

1. The compiler starts the configured executable with its configured arguments.
2. It sends `initialize` and caches the advertised capabilities.
3. It reuses the process for expression scanning, `{#each}` headers, script analysis, and code generation.
4. On build completion it sends `shutdown`, waits briefly for a clean exit, and terminates a non-responsive child.

Plugin diagnostics must be written to stderr. Stdout is reserved for JSON-RPC frames.

## Methods

### `initialize`

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}
```

Response result:

```json
{
  "lang_id": "js",
  "target_id": "js",
  "supported_frontends": ["js", "ts"],
  "lexer_spec": {
    "line_comments": ["//"],
    "block_comments": [["/*", "*/"]],
    "string_delimiters": ["\"", "'"],
    "supports_rust_raw_strings": false,
    "supports_js_template_literals": true
  }
}
```

`lang_id` and `target_id` are optional so one executable may provide only one side of a seam.

### `scan_balanced_expr`

Parameters contain the full component source and the byte offset immediately after `{`. The result `end` points at the matching `}`. This method is unnecessary when `lexer_spec` is supplied.

### `parse_each_header`

Parameters contain `src`, `header_span`, and `next_expr_id`. The result contains a serialized `EachHeader` plus `new_exprs`, the exact `Expression` records allocated by the plugin. The bridge appends those records to the shared `ExprTable` and validates their IDs.

### `analyze`

Parameters contain `source`, `source_name`, `module_script`, `instance_script`, and the serialized `ExprTable`. The result is a `ScriptInfo`. `host_data` is an opaque byte array and is passed unchanged to a compatible generator. Source-aware fields are ignored by legacy frontends that only implement script/expression analysis.

### `generate`

Parameters contain `ir`, `script`, `exprs`, and `options`. The result is a `GeneratedOutput`. Legacy direct `generate` calls may omit `exprs`; the compiler driver uses the expression-aware form.

### `shutdown`

The bridge sends this notification/request during cleanup. A plugin should flush pending work, close its stdio loop, and exit with status zero.

## Errors

Use standard JSON-RPC errors:

```json
{
  "jsonrpc": "2.0",
  "id": 7,
  "error": {
    "code": -32000,
    "message": "invalid Rust expression",
    "data": {
      "diagnostics": [
        {
          "severity": "Error",
          "code": "invalid-expression",
          "message": "expected expression",
          "span": { "start": 12, "end": 18 }
        }
      ]
    }
  }
}
```

When `data.diagnostics` is present, the bridge preserves it in `ParseError` or `CompileError` instead of replacing it with a transport-only message.
