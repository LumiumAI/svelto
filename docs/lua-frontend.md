# Lua frontend

Lua is the first additional language plugin and is implemented natively in Rust. It uses standard Svelte 5 template syntax and Lua 5.4 scripts.

## Reactive builtins

The compiler reserves a small set of underscore-prefixed Lua builtins:

| Svelte concept | Lua API |
| --- | --- |
| Reactive state | `_state(value)` |
| Derived value | `_derived(function() ... end)` |
| Effect | `_effect(function() ... end)` |
| Component props | `_props()` |
| Untracked read | `_untrack(function() ... end)` |
| Disposal callback | `_on_dispose(function() ... end)` |

These are ordinary Lua functions injected into the component environment. User declarations that shadow or rebind the reserved names produce diagnostics. The runtime implementation remains behind the `svelto` host table; generated components see the shorter compiler-owned names.

Example:

```svelte
<script lang="lua">
  local count = _state(0)

  local doubled = _derived(function()
    return count:get() * 2
  end)

  _effect(function()
    print(doubled:get())
  end)
</script>

<button onclick={function()
  count:update(function(value)
    return value + 1
  end)
end}>
  {count:get()} x 2 = {doubled:get()}
</button>
```

## Frontend implementation

- Parse with `full_moon = 3.0.0`, pinned to Lua 5.4.
- Implement Lua-aware balanced expression scanning for long comments/strings, quoted strings, escapes, nested delimiters, and UTF-8 byte offsets.
- Recognize `_state`, `_derived`, `_effect`, and `_props` declarations with lexical scope and shadowing analysis.
- Record `:get()` reads and `:set()`/`:update()` writes, while treating direct Lua variable assignment as rebinding.
- Store versioned lowering plans and expression rewrites in `ScriptInfo::host_data`.
- Implement `CodeGenerator::generate_with_exprs` consumers using the standard shared `ExprTable`; do not duplicate expression source into an incompatible private protocol.

## Runtime adapter

The frontend and generator remain pure Rust, `Send + Sync`, and compile to `wasm32-unknown-unknown`. The browser playground executes generated Lua with Fengari and a small real-DOM bridge; it does not embed a Lua VM in the Rust WASM module. A future native adapter can use `mlua = 0.11.6` with Lua 5.4, but that is not required for the playground.

The first slice supports scalar replacement signals, read-only derived values/props, effects with teardown, and sequence-based `{#each}`. Deep table reactivity, bindings, snippets, transitions, hydration, and module-level shared state are later work.
