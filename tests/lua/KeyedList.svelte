<script lang="lua">
  local items = _state({
    { id = 1, label = "one" },
    { id = 2, label = "two" },
  })

  local function rotate()
    local values = items:get()
    table.insert(values, table.remove(values, 1))
    items:set(values)
  end
</script>

<button onclick={rotate}>Rotate</button>
<ul>
  {#each items:get() as item, index (item.id)}
    <li data-key={item.id} data-index={index}>{item.label}</li>
  {/each}
</ul>
