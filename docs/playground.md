# Browser playground architecture

The playground hosts both compiler frontends in one Rust WASM package:

```text
.svelte source -> Rust WASM (parser + frontend + IR + generator)
             -> Lua source -> Fengari -> real DOM
             -> Rust source -> generated-code panel
```

## Lua mode

Lua is executable live in the browser. The Rust WASM module compiles the component, and Fengari runs the generated Lua against the documented `svelto` runtime contract. Reactive scheduling lives in the Lua prelude; DOM operations and listener storage live in a small TypeScript bridge.

## Rust mode

Rust compilation and generated-code viewing run live in the same WASM module. The canonical Counter also runs live from a precompiled component WASM built by `examples/counter-web` and mounted through `svelte-backend-web`. Edits to Rust source use the live compiler for Rust/IR display but fall back to inspection-only output because rustc is not embedded.

Arbitrary live Rust execution still requires:

1. rebuilding a component WASM artifact produced by a build step; or
2. a server-side compile endpoint returning WASM.

This keeps one language picker and one editor without pretending the full rustc toolchain runs client-side.

## Build

The WASM crate exports `compile_lua`, `compile_rust`, and `inspect_component`. The web app loads bundled JS/WASM artifacts. In development, a load/init failure for the exact unedited sample falls back to that sample; production always reports the error.
