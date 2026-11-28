<img src="assets/icon.svg" width="64" height="64" alt="">

# svelto

A language-agnostic Svelte 5 compiler written in Rust. Host languages plug into a serializable `LanguageFrontend` seam; target runtimes plug into a separate `CodeGenerator` seam. Built-in plugins use native Rust traits, while external plugins in any language use the same contracts over a persistent stdio JSON-RPC 2.0 bridge.

## Design invariants

- `.svelte` templates use standard Svelte 5 syntax. The core does not introduce custom template blocks.
- Host-language syntax never leaks into `ComponentIr`. Frontend-specific data remains opaque in `ScriptInfo::host_data`.
- Every compiler boundary type is `serde`-serializable, so the same contracts work in-process and over RPC.
- Template parsing, CSS scoping, and IR lowering are independent of the source and target languages.
- Client rendering uses fine-grained DOM mutations rather than a virtual DOM.
- Native targets use Blitz; browser targets use `web-sys` and the real browser DOM.

## Workspace

| Crate | Responsibility |
| --- | --- |
| `svelte-ast` | Serializable spans, AST/IR types, and frontend/generator traits |
| `svelte-parser` | Language-agnostic recursive-descent `.svelte` parser |
| `svelte-css` | Lightning CSS parsing, validation, and selector scoping |
| `svelte-ir` | Static DOM blueprint and reactive-region lowering |
| `svelte-plugin-rpc` | Persistent newline-delimited JSON-RPC plugin bridge |
| `svelte-runtime` | Fine-grained reactive runtime and `DomBackend` |
| `svelte-lang-rust` | Rust rune-macro frontend and reactive analysis |
| `svelte-gen-rust` | Rust client code generation |
| `svelte-lang-lua` | Native Rust Lua 5.4 frontend (in progress) |
| `svelte-gen-lua` | Lua code generation (in progress) |
| `svelte-wasm-lua` | Dual-language browser WASM bridge |
| `svelte-backend-web` | `web-sys` DOM and Shadow DOM backend |
| `svelte-cli` | Compiler driver and registry |
| `examples/counter-web` | Live precompiled Rust Counter WASM example |

## Status

- **Complete:** serializable core contracts, standard template parser, Lightning CSS scoping, IR lowering/validation, persistent JSON-RPC bridge, Rust frontend/generator/runtime, native Lua frontend/generator, dual-language WASM bridge, Fengari playground, `web-sys` DOM/Shadow DOM backend, and the live precompiled Rust Counter.
- **Planned:** Blitz native backend, arbitrary edited-Rust execution through a build/server pipeline, then JS/TS RPC.

## Development

```sh
cargo fmt --all
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Playground deployment

The [deploy playground](.github/workflows/pages.yml) workflow builds `web/` and publishes `web/dist` to GitHub Pages on every push to `main`. Enable **Settings → Pages → Source: GitHub Actions** in the repository.

## Documentation

- [Roadmap](docs/roadmap.md)
- [IR invariants](docs/ir.md)
- [RPC protocol](docs/rpc.md)
- [Rust frontend](docs/rust-frontend.md)
- [Rust code generation](docs/codegen-rust.md)
- [Lua frontend](docs/lua-frontend.md)
- [Lua runtime contract](docs/lua-runtime-contract.md)
- [Browser playground](docs/playground.md)
- [Web backend](docs/web-backend.md)
- [Runtime model](docs/runtime.md)
- [Testing strategy](docs/testing.md)
- [Configuration](docs/configuration.md)

Phase 1 is green. Rust codegen and the Lua/WASM playground are now active in parallel. Lua is implemented natively in Rust with reserved `_state`, `_derived`, `_effect`, and `_props` builtins; the browser playground runs Lua through Fengari and exposes both Rust and Lua compiler modes from one WASM package. JavaScript/TypeScript remains deferred to a later RPC plugin. See [docs/roadmap.md](docs/roadmap.md) and [docs/lua-frontend.md](docs/lua-frontend.md).
