# Rust code generation

`svelte-gen-rust` implements `CodeGenerator::generate_with_exprs`. It consumes:

- `ComponentIr` for DOM hierarchy, bindings, events, and regions;
- the shared `ExprTable` for exact expression source and spans;
- `RustScriptPayload` from `ScriptInfo::host_data` for declarations and host-specific rewrites;
- `EmitOptions` for client/SSR mode, module name, and source maps.

## Module shape

```rust
pub struct Props { /* typed fields */ }

pub fn mount<B: svelte_runtime::DomBackend>(
    rt: &svelte_runtime::Runtime<B>,
    parent: B::Node,
    props: Props,
) {
    // component scope, stylesheet, instance setup, static DOM, effects, events
}
```

The generator emits a component root scope and disposes it through the runtime's normal ownership rules. Branch and list callbacks create child scopes.

## Static DOM

- Emit elements, text, comments, anchors, and component mount calls in IR preorder.
- Use `Element.children` for direct hierarchy; never infer parentage from vector position.
- Apply all static attributes before appending the node.
- Preserve component CSS unchanged and inject it with the scope ID.

## Reactive updates

- `BindingIr::Text` becomes an effect that sets text.
- `BindingIr::Attr` sets or removes the attribute.
- `BindingIr::ClassExpr` combines the dynamic value with `base_class`.
- `BindingIr::ClassToggle` toggles only the named class.
- `EventIr` registers a batched handler using the rewritten Rust handler expression.

## Regions

- `If` regions use a runtime region handle and `render_if`; only the selected branch creates DOM and child scopes.
- `Each` regions use `render_each`; keyed loops retain item scope/node identity, while unkeyed loops reconcile by position.
- Loop bodies receive per-item `Signal<Item>` and `Signal<usize>` handles at the correct lexical level; keyed reordering updates those signals in place while preserving scope/node identity. The key callback receives the raw item before scope creation, so key expressions use a separate raw-item rewrite.
- Empty-loop fallback rendering follows the runtime's region API.

## Component limitation

The first slice supports component composition with mount-time prop snapshots. Direct props and immutable locals are allowed; expressions reading signals or derived values are rejected until reactive component-prop updates are implemented.

## Mode support

Client emission is the first acceptance target. SSR uses a separate string-building path and must not call `DomBackend`. Hydration and source maps should return explicit unsupported diagnostics until implemented rather than silently ignoring options.
