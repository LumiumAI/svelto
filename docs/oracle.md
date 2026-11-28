# Official Svelte JS oracle (deferred)

> Status: the JS plugin is deferred. The Rust frontend/generator/runtime slice is being validated against curated official Svelte test semantics first. This document records the later oracle architecture.

The JS plugin is an independent oracle for the Rust parser, CSS scoper, and IR lowerer. It is not a second implementation of Svelte's emitter.

## Why the plugin keeps source and analysis server-side

Svelte 5's emitter consumes an official `AST.Root` plus a live `ComponentAnalysis`. That analysis contains maps, sets, scopes, metadata, and cyclic references; it cannot be reconstructed from the deliberately reduced `ComponentIr`.

The plugin therefore pins the official Svelte version, vendors the corresponding compiler source, and keeps a process-local cache keyed by an opaque `analysis_id`. `ScriptInfo::host_data` carries that ID and any JSON-safe projection needed by verification. The cache is bounded and cleared on shutdown.

## Pipeline

1. Rust parses the component and allocates the shared `ExprTable`.
2. The source-aware frontend hook sends the complete source and filename to the JS plugin.
3. The plugin runs official `parse` -> `analyze_component` and returns `ScriptInfo`.
4. Rust scopes CSS and lowers `ComponentIr`.
5. Verification compares the Rust IR with a JSON-safe projection of the official AST/analysis.
6. The plugin emits client/server JS from its cached official analysis for runtime parity tests.

Compiler work is serialized because Svelte's compiler state is process-global.

## Version and positions

- Pin `svelte` exactly to `5.59.2` and record the upstream tag `svelte@5.59.2`.
- JavaScript/Acorn spans are UTF-16 code units. Convert explicitly at the RPC boundary; Rust spans are UTF-8 byte offsets.
- Vendor source remains unmodified. Adapter code lives outside the vendored tree and the upstream MIT license is retained.

## Comparison strategy

- Vendored pipeline vs installed `svelte/compiler`: exact output after normalizing only EOL, version comments, trailing whitespace, and source-map filenames.
- Rust IR vs official projection: structural signature covering elements, attributes, expressions, dependencies, events, branches, loop keys, and scoped classes.
- CSS: normalize both outputs through Lightning CSS before comparing active rules; also compare scope hashes, keyframe renaming, global selectors, and unused-selector diagnostics.
- Runtime: bundle variants and run identical event sequences in separate Playwright browser contexts. Compare canonical DOM snapshots and selected computed styles after `tick()`/`flushSync()`.

Textual equality between Rust-generated JS and official Svelte JS is not a valid acceptance gate.
