<script>
  let items = ['one', 'two'];
</script>

{#if items.length > 0}
  <ul>
    {#each items as item, index (item)}
      <li data-index={index}>{item}</li>
    {:else}
      <li>empty</li>
    {/each}
  </ul>
{:else}
  <p>No items</p>
{/if}
