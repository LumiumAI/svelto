<script lang="rs">
  props! {
    title: String,
  }

  let mut active = state!(false);
  let extra = "extra";
</script>

<div class={extra} class:active={active} title={title}>
  {extra}
</div>
<button onclick={|| active = !active}>Toggle</button>

<style>
  div { padding: 4px; }
  .active { color: green; }
</style>
