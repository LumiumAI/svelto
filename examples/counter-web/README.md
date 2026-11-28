# counter-web

A live browser Counter compiled from the shared Rust fixture
[`tests/rust/Counter.svelte`](../../tests/rust/Counter.svelte).

The page mounts the real generated component with `svelte-runtime` and
`svelte-backend-web`. Clicking the generated button updates the count and its
derived double; the fixture's scoped `.btn` CSS is injected by the generated
`mount()` function through the runtime backend.

## Prerequisites

- Rust 1.85+ with the `wasm32-unknown-unknown` target:
  `rustup target add wasm32-unknown-unknown`
- `wasm-pack` 0.15.1 (tested) with a `wasm-bindgen-cli` matching the pinned
  `wasm-bindgen = 0.2.130` workspace dependency. `wasm-pack` locates or installs
  the matching CLI automatically.
- Node 18+ for the bundled static server (any static server works).

## Build

From this directory:

```sh
wasm-pack build --target web --out-dir pkg --out-name counter_web
```

On Windows PowerShell the same command is available as:

```powershell
./scripts/build.ps1
```

The build runs `build.rs`, which compiles
`../../tests/rust/Counter.svelte` through `RustFrontend`, IR lowering, and
`RustGenerator`. It writes `Counter.rs` and `Counter.css` into Cargo's
`OUT_DIR`; `wasm-pack` then emits the browser package to `pkg/`, including
`pkg/counter_web.js` and `pkg/counter_web_bg.wasm` loaded by `index.html`.

## Run

Serve this directory over HTTP. ES modules and streaming `WebAssembly` fetches
do not work from a `file://` URL.

```sh
node scripts/serve.mjs
```

Open <http://localhost:8080>. Use `PORT=3000 node scripts/serve.mjs` to change
the port. Python's `python -m http.server 8080` or `npx serve .` are equivalent
alternatives.

The page starts at `initial = 0`. The toolbar can remount at 0 or 100, and
unmount disposes the runtime, removing generated DOM roots and scoped CSS.

## How it works

- `build.rs` calls `compile_file_to_with_css_path` with `RustFrontend` and
  `RustGenerator`, using module name `Counter`. It emits
  `rerun-if-changed` for the fixture and build script, plus
  `rerun-if-env-changed=COUNTER_WEB_COMPONENT`.
- `src/lib.rs` includes `$OUT_DIR/Counter.rs` inside `mod counter`, then exposes
  `#[wasm_bindgen] mount_counter(element, initial)` and `unmount_counter()`.
- `mount_counter` disposes any prior instance, creates a `WebBackend` with
  `mount_to_element`, keeps the `Runtime<WebBackend>` alive in thread-local
  storage, and calls `counter::mount` with `counter::Props { initial }`.
- `#[wasm_bindgen(start)]` installs `console_error_panic_hook`, so Rust panics
  appear as readable browser console errors.

Set `COUNTER_WEB_COMPONENT` to compile a different `Counter`-compatible
`.svelte` fixture for local experiments (the module is still emitted as
`Counter.rs`, and the wrapper still passes `Props { initial }`):

```powershell
$env:COUNTER_WEB_COMPONENT = "../../tests/rust/Counter.svelte"
wasm-pack build --target web --out-dir pkg --out-name counter_web
```

Only use fixtures with a compatible `initial: i32` prop; other components need
their own wrapper props and mount function.

## Checks

```sh
cargo check -p counter-web --target wasm32-unknown-unknown
cargo clippy -p counter-web --target wasm32-unknown-unknown -- -D warnings
```

These require `svelte-backend-web` to expose the expected `WebBackend` API:
`mount_to_element(&Element) -> Result<WebBackend, JsValue>`,
`mount_to_shadow_root(&Element) -> Result<WebBackend, JsValue>`, `root() -> u32`,
and `impl DomBackend` with `Node = u32`.
