<script lang="lua">
  local Child = require("components.Child")
  local show = _state(true)
</script>

<button onclick={function() show:set(not show:get()) end}>Toggle</button>
{#if show:get()}
  <Child label="shown" />
{:else}
  <p>hidden</p>
{/if}
