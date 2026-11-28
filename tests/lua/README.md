# Lua vertical-slice fixtures

These fixtures use standard Svelte 5 templates and Lua 5.4 scripts with reserved `_state`, `_derived`, `_effect`, and `_props` builtins.

- `Counter.svelte`: props/defaults, state, derived, events, text, scoped CSS.
- `TodoList.svelte`: unkeyed each, zero-based index, reachable fallback, if/else, list updates.
- `KeyedList.svelte`: keyed reorder, raw key extraction, per-item/index updates, node identity.
- `DynamicAttrs.svelte`: dynamic class/attribute updates with scoped class preservation.
- `NestedIf.svelte`: nested branch cleanup.
- `Parent.svelte` + `components/Child.svelte`: Lua `require` component composition.
- `ComponentRegion.svelte`: component mount inside `{#if}`, exercising returned roots and child disposal.

The browser playground executes these through the Rust-compiled Lua frontend/generator WASM and Fengari.
