<script lang="rs">
  let mut outer = state!(true);
  let mut inner = state!(true);
</script>

<button onclick={|| outer = !outer}>Toggle outer</button>
{#if outer}
  <button onclick={|| inner = !inner}>Toggle inner</button>
  {#if inner}
    <span>inner on</span>
  {:else}
    <span>inner off</span>
  {/if}
{:else}
  <p>outer off</p>
{/if}
