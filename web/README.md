# Svelto browser playground

A Vite + TypeScript playground for the native Svelto compiler. Lua mode executes
compiler-generated Lua in Fengari and mounts real DOM nodes. Rust mode compiles
and displays generated Rust/IR, and the canonical Counter runs live from a
precompiled Rust WASM module through `svelte-backend-web`. There is no live
`rustc` execution in the browser.

## Run

Node 18 is supported and all package versions are pinned.

```sh
cd web
npm install
npm run dev
```

Open the URL printed by Vite. The editor has separate Lua and Rust samples, a
Run button (also `Ctrl+Enter`), generated code, warnings/errors, and a live DOM
preview. The Lua and Rust script blocks in the source editor and the generated
code panel are syntax-highlighted with Shiki; the grammars and highlighter load
on demand.

```sh
npm test          # Vitest + jsdom
npm run build     # TypeScript check + production Vite build
npm run preview   # serve dist/
npm run test:e2e  # Playwright smoke tests
```

For Playwright, install a browser once with `npx playwright install chromium`.

## Load the real compiler

Build the compiler WASM crate from the repository root and copy its glue into
the bundled compiler directory:

```sh
powershell -File crates/svelte-wasm-lua/scripts/build-wasm.ps1 -OutDir web/src/compiler-wasm
```

For the live Rust Counter, rebuild the example and copy its package:

```sh
wasm-pack build examples/counter-web --target web --out-dir pkg --out-name counter_web
xcopy /E /I /Y examples\counter-web\pkg web\src\counter-web
```

The adapter in `src/compiler.ts` expects the wasm-bindgen exports from
`crates/svelte-wasm-lua`:

- `compile_lua(source, name)` returns JSON containing `files`, `css`, and
  `warnings`;
- `compile_rust(source, name)` returns the same shape with a `.rs` file;
- `inspect_component(source, name, "rust")` adds serialized `ir`.

Both JSON strings and already-decoded objects are accepted. A later precompiled
or server compiler can replace `loadCompiler()` without changing the UI or Lua
runtime.

### Development fallback

When the WASM module is absent, Vite development mode can run only the exact,
unedited bundled counter sample. Its generated Lua/Rust/IR are clearly labelled
**Development sample**. Editing the source disables the fallback and produces a
compiler-unavailable error. Production builds never silently use the sample.

## Live Rust Counter

The canonical Rust Counter is precompiled from `tests/rust/Counter.svelte` by
`examples/counter-web` and bundled from `src/counter-web/`. It combines the
counter with a task list. Rust mode compiles the source for generated-code/IR
display, then mounts that precompiled component through the real `svelte-runtime`
and `svelte-backend-web`. Counter clicks and task add/clear actions update the
real DOM and scoped styles.

Editing the Rust source disables live mounting and falls back to inspection-only
output because rustc does not run in this browser.

## Runtime contract

`src/runtime/prelude.lua` implements the API from
`docs/lua-runtime-contract.md`:

- signals, lazy derived values, effects, teardowns, `untrack`, batching, scopes,
  and idempotent disposal;
- detached element/text/anchor/comment nodes, append/before, text, attributes,
  class expressions/toggles, listeners, and scoped styles;
- `render_text`, `render_attr`, `render_if`, unkeyed `render_each`, and keyed
  `render_keyed_each` with zero-based item/index signals and empty fallbacks;
- child component disposal and roots.

Generated modules use the current mount boundary:

```lua
function M.mount(svelto, parent, props)
  local scope = svelto.root_scope()
  -- create nodes and append top-level roots to parent
  local roots = { button }
  return svelto.component(scope, roots), roots
end
```

`component:roots()` exposes the same root array. A child mount returns
`(child, roots)`; the parent registers `child:dispose()` with `on_dispose`, then
appends top-level child roots or returns them from an if/each callback.

`signal:update(fn)` uses the callback's return value as the replacement value.
`default(value, fallback)` substitutes only Lua `nil`, preserving `false`.

`src/dom-bridge.ts` owns numeric DOM handles, listener closures, and styles.
Generated Lua never receives a JavaScript DOM object. DOM events cross into Lua
as a small table containing `type`, `target.id`, `target.value`,
`target.checked`, and `key`. The Lua dispatcher wraps the callback in a batch and
flushes before returning; callback errors are reported without escaping the DOM
event dispatch.

## Fengari compatibility and limitations

- The pinned `fengari@0.1.5` package embeds **Lua 5.3.4**, not Lua 5.4. The
  playground runs the generated 5.3/5.4-compatible subset. Lua 5.4-only syntax
  and semantics are not available with this dependency.
- Fengari publishes no TypeScript declarations. `src/fengari-api.d.ts`
  declares only the C API subset used here.
- A missing C-function argument is `LUA_TNONE`, not `LUA_TNIL`. Optional bridge
  arguments use `lua_isnoneornil`; anchors have a dedicated zero-argument bridge
  function.
- `lua_tolstring` returns `false` for non-string values. Lua errors are formatted
  with `luaL_tolstring`, and JavaScript bridge exceptions are converted to Lua
  string errors with `lua_error` so diagnostics remain readable.
- Fengari's full entrypoint accesses Node globals while loading. The playground
  imports its core modules directly and opens only base, math, string, table,
  and utf8 libraries. A small Vite alias replaces the string/table libraries'
  unnecessary import of all I/O libraries with their `lua_assert` helper, and
  `process` is defined as `undefined` for browser builds. Vite can still warn
  about the core's unused `fs`/`os` references.

## Tests

Vitest covers detached DOM operations, derived/effect batching, event dispatch,
untracked reads, teardown/disposal, component roots inside if regions, unkeyed
and keyed reconciliation, zero-based indices, fallback rendering, duplicate-key
errors, class/attribute render helpers, styles, and compiler normalization.

Playwright smoke tests compile and mount the Lua Counter with the real Rust WASM
compiler, click through updates, then run and click the precompiled Rust Counter
while verifying generated Rust/IR output.
