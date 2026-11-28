<script lang="rs">
  let mut items = state!(vec![(1_i32, "one"), (2_i32, "two")]);

  let rotate = move || {
    items.update(|items| items.rotate_left(1));
  };
</script>

<button onclick={rotate}>Rotate</button>
<ul>
  {#each items as item, index (item.0)}
    <li data-key={item.0} data-index={index}>{item.1}</li>
  {/each}
</ul>
