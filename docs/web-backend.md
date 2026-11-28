# Web backend and live Counter

`svelte-backend-web` implements `DomBackend` with `web-sys`. Node handles are numeric slab IDs; JavaScript DOM objects never cross into generated component code. Events are registered as `Closure<dyn FnMut(web_sys::Event)>` values owned by the backend and removed with their node/scope.

Two mount modes are provided:

- `mount_to_element` mounts directly into an existing element for web apps and extension pages.
- `mount_to_shadow_root` creates an isolated Shadow Root for extension content scripts, with component styles appended inside the root.

## Live Counter

`examples/counter-web` compiles `tests/rust/Counter.svelte` during `build.rs` using the real Rust frontend/generator, includes the generated module, and exposes `mount_counter(element, initial)` through wasm-bindgen. The demo combines a counter with a task list, exercising state, derived values, effects, conditionals, keyed lists, events, and scoped CSS. The runtime is retained in thread-local storage so browser event callbacks remain valid; remounting disposes the previous runtime.

This is a precompiled component WASM example, not live rustc. The playground can execute this exact canonical Counter in Rust mode while arbitrary edited Rust sources remain inspection-only. Rebuilding the example regenerates the Counter module and wasm-pack artifacts.
