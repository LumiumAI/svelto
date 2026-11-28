<script lang="lua">
  local props = _props()
  local items = _state({})
  local item_count = _derived(function()
    return #items:get()
  end)

  _effect(function()
    print("items: " .. tostring(item_count:get()))
  end)
</script>

<section>
  <h1>{props.title}</h1>
  <ul>
    {#each items:get() as item, index}
      <li data-index={index}>{item}</li>
    {:else}
      <li>Empty</li>
    {/each}
  </ul>
  {#if item_count:get() > 0}
    <p>Have items</p>
  {:else}
    <p>No items</p>
  {/if}
  <button onclick={function()
    local values = items:get()
    table.insert(values, "new item")
    items:set(values)
  end}>Add</button>
  <button onclick={function()
    items:set({})
  end}>Clear</button>
</section>

<style>
  section { padding: 1rem; }
  li { margin: 0.25rem; }
</style>
