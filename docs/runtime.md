# Reactive runtime model

The runtime is backend-agnostic. Generated components receive a `Runtime<B>` and a parent `B::Node`; all DOM operations go through `DomBackend`.

## Handles and ownership

- `Signal<T>`, `Derived<T>`, `Effect`, and scope handles are `Copy`.
- The runtime is thread-affine; handles carry runtime/scope generation identifiers and are validated on use.
- The runtime owns arena storage. Copying a handle never copies `T`, but copied handles are not owning references and must not be used after their runtime/scope is disposed.
- Reads register the current effect as a dependent.
- Writes mark dependent effects dirty and schedule a batched flush.
- Event handlers may own copied handles because they remain valid for the runtime lifetime.

## Scopes and disposal

Every mounted component, `{#if}` branch, and `{#each}` item receives a `ScopeId`. Disposing a scope:

1. removes its effects from the scheduler;
2. drops event-listener registrations and backend closures;
3. disposes child scopes;
4. releases arena values that are no longer referenced.

The backend remains responsible for removing DOM nodes and styles when the generated component calls the corresponding operations.

## Batching

A runtime batch has an explicit depth. `set` and `update` notify immediately but effects flush only when the outermost batch ends. `Runtime::dispatch_with` and registered event listeners run inside a batch so multiple writes cause one DOM/layout update pass; low-level `MockDomBackend::dispatch` requires an explicit `Runtime::flush`.

## Regions

- `render_if` mounts a child-scoped branch before an anchor and disposes it on condition changes.
- `render_each`/`render_unkeyed_each` reconcile blocks by position.
- `render_keyed_each`/`render_each_keyed` preserve keyed scope/node identity and update per-item/index signals in place.
- Each helpers own their returned roots; static component roots use `Runtime::own_node`.

## Backends

- `svelte-backend-blitz` maps nodes to Blitz DOM IDs and uses the native shell/event loop.
- `svelte-backend-web` maps nodes to `web-sys` nodes and supports both ordinary mount elements and Shadow Roots.

Generated code must not depend on backend-specific node types or event types.
