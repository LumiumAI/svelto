export const DEFAULT_LUA_SOURCE = `<script lang="lua">
  local count = _state(0)
  local doubled = _derived(function()
    return count:get() * 2
  end)
</script>

<button class="btn" onclick={function()
  count:update(function(value)
    return value + 1
  end)
end}>
  {count:get()} x 2 = {doubled:get()}
</button>

<style>
  .btn { padding: 8px 16px; border-radius: 6px; }
</style>
`;

export const DEFAULT_RUST_SOURCE = `<script lang="rs">
  props! {
    initial: i32 = 0,
  }

  let mut count = state!(initial);
  let doubled = derived!(count * 2);
</script>

<button class="btn" onclick={|| count += 1}>
  {count} x 2 = {doubled}
</button>

<style>
  .btn { padding: 8px 16px; border-radius: 6px; }
</style>
`;

export const LUA_FALLBACK_MODULE = `local M = {}

function M.mount(svelto, parent, props)
  local scope = svelto.root_scope()
  local _props = function() return props end
  local _state, _derived, _effect = svelto.state, svelto.derived, svelto.effect
  local _untrack, _on_dispose = svelto.untrack, svelto.on_dispose

  local count = _state(0)
  local doubled = _derived(function()
    return count:get() * 2
  end)

  svelto.style(scope, "Counter", ".btn.svelto-counter { padding: 8px 16px; border-radius: 6px; }")
  local button = svelto.element("button", { class = "btn svelte-counter", type = "button" })
  local text = svelto.text("")
  svelto.append(button, text)
  svelto.render_text(text, function()
    return svelto.to_text(count:get()) .. " x 2 = " .. svelto.to_text(doubled:get())
  end)
  svelto.listen(button, "click", function()
    count:update(function(value)
      return value + 1
    end)
  end)

  local roots = { button }
  svelto.append(parent, button)
  return svelto.component(scope, roots), roots
end

return M
`;

export const RUST_FALLBACK_CODE = `// Local development sample; not produced by a live rustc execution.
use svelte_runtime::{DomBackend, Runtime};

pub struct Props {
    pub initial: i32,
}

pub fn mount<B: DomBackend>(rt: &Runtime<B>, parent: B::Node, props: Props) -> Vec<B::Node> {
    let count = rt.signal(props.initial);
    let doubled = rt.derived(move || count.get() * 2);
    let button = rt.create_element("button");
    rt.set_attr(&button, "class", "btn");
    rt.render_text(&button, move || format!("{} x 2 = {}", count.get(), doubled.get()));
    rt.add_event_listener(&button, "click", move |_| count.update(|value| *value += 1));
    rt.insert_before(parent, button);
    vec![button]
}
`;

export const RUST_FALLBACK_IR = JSON.stringify(
  {
    name: "Counter",
    language: "rust",
    note: "Local development sample; load the Rust WASM package for real IR.",
    signals: ["count"],
    derived: ["doubled"],
    root: { tag: "button", text: ["count", " x 2 = ", "doubled"] },
  },
  null,
  2,
);
