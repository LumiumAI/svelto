<script lang="lua">
  local props = _props()
  local active = _state(false)
  local extra = "extra"
</script>

<div class={extra} class:active={active:get()} title={props.title}>
  {extra}
</div>
<button onclick={function()
  active:set(not active:get())
end}>Toggle</button>

<style>
  div { padding: 4px; }
  .active { color: green; }
</style>
