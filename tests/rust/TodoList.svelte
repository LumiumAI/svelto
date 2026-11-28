<script lang="rs">
  props! {
    title: String,
  }

  let mut items = state!(Vec::<String>::new());
  let item_count = derived!(items.len());

  effect! {
    println!("items: {}", item_count);
  }
</script>

<section>
  <h1>{title}</h1>
  <ul>
    {#each items as item, index}
      <li data-index={index}>{item}</li>
    {:else}
      <li>Empty</li>
    {/each}
  </ul>
  {#if item_count > 0}
    <p>Have items</p>
  {:else}
    <p>No items</p>
  {/if}
  <button onclick={|| items.update(|items| items.push("new item".into()))}>
    Add
  </button>
  <button onclick={|| items.update(|items| items.clear())}>
    Clear
  </button>
</section>

<style>
  section { padding: 1rem; }
  li { margin: 0.25rem; }
</style>
