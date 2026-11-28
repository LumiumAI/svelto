# Lua v1 compiler/runtime contract

The Lua frontend and generator are native Rust crates and compile to `wasm32-unknown-unknown`. The browser playground executes generated Lua with Fengari; no Lua VM is embedded in the Rust WASM module.

## Script surface

Lua 5.4 scripts use compiler-reserved builtins:

```lua
local count = _state(0)
local doubled = _derived(function()
  return count:get() * 2
end)
_effect(function()
  print(doubled:get())
end)
local props = _props()
```

Supported builtins are `_state`, `_derived`, `_effect`, `_props`, `_untrack`, and `_on_dispose`. User rebinding/shadowing of these names is a frontend diagnostic.

## Payload

`LuaScriptPayload` version 1 is JSON in `ScriptInfo::host_data`:

- module source/items and component `require` plans;
- typed props with nil-only defaults;
- ordered instance plans: props, state, derived, effect, raw;
- one expression plan per `ExprId`, with exact Lua source, reads/writes, and each-scope rewrites;
- each plans with item/index signal symbols and a raw-item key plan.

Each bodies rewrite `item`/`index` reads to `item:get()`/`index:get()`. Key callbacks receive the raw item and use a separate rewrite. Template indices are zero-based.

## Generated module

```lua
local M = {}

function M.mount(svelto, parent, props)
  local scope = svelto.root_scope()
  local _props = function() return props end
  local _state, _derived, _effect = svelto.state, svelto.derived, svelto.effect
  local _untrack, _on_dispose = svelto.untrack, svelto.on_dispose

  -- instance plans
  local nodes = {}
  local roots = {}
  -- static DOM, effects, listeners, regions
  return svelto.component(scope), roots
end

return M
```

Generated files are module bodies named `<module>.lua`. CSS is returned unchanged in `GeneratedOutput.css`.

## Runtime API

Nodes are opaque numeric handles. Creation helpers return detached nodes; generated code appends them or returns fragment roots to a region helper.

- `svelto.root_scope()`, `svelto.component(scope, roots)`, `component:dispose()`, `component:roots()`
- `svelto.state(value)`, `signal:get()`, `signal:set(value)`, `signal:update(fn)`
- `svelto.derived(fn)`, `derived:get()`
- `svelto.effect(fn)`, `effect:dispose()`, teardown returns
- `svelto.untrack(fn)`, `svelto.on_dispose(fn)`
- `svelto.element(tag, attrs?)`, `svelto.text(text)`, `svelto.anchor()`, `svelto.comment(text)`
- `svelto.append(parent, node)`, `svelto.before(parent, node, anchor)`
- `svelto.set_text(node, text)`, `svelto.attr(node, name, value_or_nil)`
- `svelto.render_text(node, fn)`, `svelto.render_attr(node, name, fn)`
- `svelto.render_class_expr(node, base_class, fn)`, `svelto.render_class_toggle(node, class_name, fn)`
- `svelto.listen(node, event, handler)`
- `svelto.style(scope, id, css)`
- `svelto.truthy(value)`, `svelto.to_text(value)`, `svelto.default(value, fallback)`
- `svelto.render_if(parent, anchor, condition_fn, render_fn)`
- `svelto.render_each(parent, anchor, items_fn, render_fn, fallback_fn?)`
- `svelto.render_keyed_each(parent, anchor, items_fn, key_fn, render_fn, fallback_fn?)`

`condition_fn` returns a Lua value interpreted with Svelte truthiness. `render_fn(scope)` returns an array of fragment roots. Each callbacks receive `(item_signal, index_signal, scope)` and return an array of roots. Key callbacks receive the raw item. Region helpers create child scopes, insert roots before the anchor, dispose old scopes, and move keyed roots without rebuilding them.

Component nodes mount through `local child, roots = Child.mount(svelto, parent, props)`. The parent registers disposal with `svelto.on_dispose(function() child:dispose() end)`. At component top level the parent appends the returned roots normally; inside if/each callbacks the roots are returned as the fragment roots. `M.mount` always returns `(component, roots)`.

## Browser bridge

The playground loads a Lua runtime prelude and exposes a `__svelto_dom` JavaScript bridge for real DOM operations and event dispatch. Lua owns reactive scheduling; JavaScript owns DOM nodes and listener storage. Generated Lua never sees JavaScript objects directly.
