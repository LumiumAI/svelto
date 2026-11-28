# svelte-wasm-lua

Browser entrypoint for the Svelte compiler. It exports three `wasm-bindgen` functions:

- `compile_lua(source, name)` uses `LuaFrontend` and `LuaGenerator`.
- `compile_rust(source, name)` uses `RustFrontend` and `RustGenerator`.
- `inspect_component(source, name, lang)` uses the selected frontend and `IrDumper`; `lang` is `lua`, `rs`, or `rust`.

Each function returns a JSON string:

```json
{
  "files": [{ "relative_path": "Counter.lua", "contents": "...", "source_map": null }],
  "css": ".btn.svelte-... { ... }",
  "warnings": []
}
```

Inspection also includes an `ir` field containing the serializable `ComponentIr`. Its `files` array contains the same IR as `<name>.ir.json`.

Failures throw a JSON string with a summary and structured diagnostics:

```json
{
  "error": "expected expression at 12..13",
  "diagnostics": [
    {
      "severity": "Error",
      "code": "parse_error",
      "message": "expected expression",
      "span": { "start": 12, "end": 13 }
    }
  ]
}
```

## Build

Install Rust with the `wasm32-unknown-unknown` target and the `wasm-bindgen` CLI:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130
```

From the repository root, run either script:

```sh
sh ./crates/svelte-wasm-lua/scripts/build-wasm.sh
```

```powershell
.\crates\svelte-wasm-lua\scripts\build-wasm.ps1
```

Both scripts build the release WASM module and emit `svelte_wasm_lua.js`, `svelte_wasm_lua_bg.wasm`, and TypeScript declarations into `crates/svelte-wasm-lua/web/`. Pass an output directory to override it:

```sh
sh ./crates/svelte-wasm-lua/scripts/build-wasm.sh path/to/playground/assets
```

```powershell
.\crates\svelte-wasm-lua\scripts\build-wasm.ps1 -OutDir path/to/playground/assets
```

The generated files are ignored by Git; copy the whole output directory together so the JavaScript loader can find its WASM sidecar. Serve it over HTTP, then initialize it from the playground:

```js
import init from "./assets/svelte_wasm_lua.js";

const { compile_lua, compile_rust, inspect_component } = await init();
const result = JSON.parse(compile_lua(source, "Counter"));
```

## Native checks

```sh
cargo test -p svelte-wasm-lua
cargo clippy -p svelte-wasm-lua --all-targets -- -D warnings
RUSTFLAGS='--cfg getrandom_backend="wasm_js"' cargo build -p svelte-wasm-lua --target wasm32-unknown-unknown
```

The cfg enables the `getrandom` WASM JS backend required transitively by Lightning CSS. The build scripts set it automatically and preserve existing `RUSTFLAGS`.
