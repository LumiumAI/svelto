<script lang="rs">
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
