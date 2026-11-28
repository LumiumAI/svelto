<script lang="lua">
  local outer = _state(true)
  local inner = _state(true)
</script>

<button onclick={function() outer:set(not outer:get()) end}>Toggle outer</button>
{#if outer:get()}
  <button onclick={function() inner:set(not inner:get()) end}>Toggle inner</button>
  {#if inner:get()}
    <span>inner on</span>
  {:else}
    <span>inner off</span>
  {/if}
{:else}
  <p>outer off</p>
{/if}
