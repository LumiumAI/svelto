# Roadmap

Status: Phase 1 is green. Rust codegen and the Lua/WASM playground slice are in progress in parallel.

## 1. Core compiler and RPC contract

- Serializable AST/IR and frontend/generator traits.
- Standard Svelte 5 template parser.
- Lightning CSS scoping.
- IR lowering.
- Persistent stdio JSON-RPC bridge with mock-plugin conformance tests.

## 2. Rust vertical slice (complete)

- `svelte-lang-rust`: complete and verified.
- `svelte-runtime`: complete and verified.
- `svelte-gen-rust`: complete and verified.
- Warning-denied generated-code tests against `MockDomBackend`.

## 3. Lua + browser playground (complete)

- `svelte-lang-lua`: native Rust Lua 5.4 frontend using `_state`, `_derived`, `_effect`, and `_props`.
- `svelte-gen-lua`: Lua module emission from `ComponentIr` plus opaque Lua frontend data.
- `svelte-wasm-lua`: dual Rust/Lua compiler WASM bridge.
- Vite/Fengari playground with real DOM execution for Lua.
- Canonical Rust Counter runs live from precompiled WASM through `svelte-backend-web`; arbitrary Rust edits are inspection-only. Server-driven or build-time Rust execution remains future work.

## 4. Platform backends

- `svelte-backend-web`: complete, including Shadow Root mounting and a live precompiled Counter.
- Blitz native desktop/mobile backend: planned.

## 5. JavaScript/TypeScript RPC plugin

- `svelte-plugin-js` over `svelte-plugin-rpc`.
- Official Svelte source oracle and differential runtime tests.

Lua is implemented natively in Rust and does not require an RPC process. JavaScript/TypeScript remains deferred.
