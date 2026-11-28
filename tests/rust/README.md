# Rust vertical-slice fixtures

- `Counter.svelte` combines a counter with an interactive todo list, covering props/defaults, mutable state, derived values, effects, events, `{#if}`, keyed `{#each}`, text bindings, and scoped CSS.
- `TodoList.svelte` covers props, state, derived values, effects, `{#if}`, unkeyed `{#each}`, index aliases, reachable fallback content, event writes, and cleanup.
- `KeyedList.svelte` covers keyed reconciliation, tuple item field reads, index updates, and node identity across reordering.
- `NestedIf.svelte` covers nested branch switching and listener/scope cleanup.
- `DynamicAttrs.svelte` covers dynamic class/attribute updates while preserving static and scoped classes.
- `Parent.svelte` and `components/Child.svelte` cover Rust `use` imports and mount-time component prop snapshots.

Generated modules are compiled and mounted against `svelte_runtime::mock::MockDomBackend`. Tests assert initial DOM, event-driven updates, keyed node identity, scope/listener cleanup, and zero Rust compiler warnings.
