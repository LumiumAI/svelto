# Testing strategy

## Phase gates

1. Core: parser, CSS, IR serialization, and RPC conformance tests all pass.
2. Rust: generated counter/list components compile and execute against `MockDomBackend`.
3. Lua: generated Lua executes through the native Rust-hosted Lua runtime against the same DOM assertions.
4. Platforms: native Blitz and WASM/web backends pass their target-specific smoke tests.

Do not mark a phase complete because code exists; mark it complete only when its acceptance tests pass.

## Official semantic references

`tests/official/` contains unmodified Svelte 5.59.2 runtime-runes samples and their original assertions. Keep those files unchanged. Rust/Lua adapters and canonical DOM assertions belong outside the vendored directories.

For each adapted sample:

1. Compile the component through the real frontend and generator.
2. Mount it with `MockDomBackend`.
3. Dispatch the same logical events as the upstream `_config.js`.
4. Flush the runtime batch.
5. Compare canonical DOM structure, text, attributes, and relevant logs.
6. For keyed lists, additionally assert node identity and scope disposal.

Normalize compiler-specific CSS hashes before comparing CSS. Compare selector-to-node mapping and class stability, not the literal hash.

## Generated-code tests

Generated Rust must be compiled, not only string-snapshotted. Use a temporary crate or `trybuild`-style harness so type errors, warnings, and macro expansion failures fail CI. Snapshot tests may cover formatting and SSR output, but runtime behavior is authoritative. Keep keyed and unkeyed list fixtures separate: keyed tests use unique keys and assert node identity; unkeyed tests assert positional reconciliation and reachable fallback behavior.

## RPC tests

The mock plugin is a real child process. Tests must prove process reuse, monotonic request IDs, both scanner paths, opaque byte round trips, structured errors, stderr draining, malformed response handling, and bounded shutdown on Windows and Unix.
