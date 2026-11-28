# Rust frontend and generator

## Script surface

`<script lang="rs">` is ordinary Rust token syntax. Reactive declarations use compiler-recognized macros:

```rust
props! { initial: i32 = 0, label: String }
let mut count = state!(initial);
let doubled = derived!(count * 2);
effect! { log(doubled); }
```

The parser treats script contents as opaque Rust. `svelte-lang-rust` uses `proc_macro2` and `syn` for tokenization, declarations, expression parsing, and scope-aware identifier analysis.

## Analysis rules

- `state!` creates a signal symbol. Mutation requires `mut`; writes to immutable signals produce a diagnostic.
- `derived!` creates a derived symbol and records reactive reads in its expression.
- `effect!` records reads in its block but does not declare a reactive value.
- `props!` declares typed component fields and default expressions.
- Lexical scopes and shadowing must be respected in scripts, closures, blocks, and template expressions.
- Every template expression receives exact read/write projections in `ScriptInfo`.
- `{#each}` plans identify item/index bindings and rewrite body reads through the runtime's per-item `Signal<Item>`/`Signal<usize>` handles. Key expressions also carry a raw-item rewrite because keyed reconciliation computes keys before creating the item scope.
- `RustScriptPayload` in `host_data` carries declarations, expression token streams, scopes, and generator-specific metadata.

## Expression rewriting

- Reactive read `x` becomes `x.get()`.
- Reactive field read `user.name` becomes `user.with(|value| value.name.clone())`.
- Reactive write `x = value` becomes `x.set(value)`.
- Compound write `x += value` becomes `x.update(|current| *current += value)`.
- Field writes update through the owning signal.
- Non-reactive Rust expressions retain normal Rust semantics.

## Lexer

The Rust `LexerSpec` handles `//`, nested `/* ... */`, normal strings, characters, raw strings, byte strings, lifetimes, and nested template delimiters. `scan_balanced_expr` must distinguish lifetimes from character literals and preserve UTF-8 byte offsets.

## Emission

`Svelte-gen-rust` consumes `ComponentIr` and `RustScriptPayload`. It emits a module with public `Props` and a backend-generic `mount` function. Client and SSR modes share analysis but use separate emission paths. Generated code must compile without warnings and preserve scope cleanup for branches and list items.
