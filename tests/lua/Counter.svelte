<script lang="lua">
  local props = _props()
  local initial = props.initial
  if initial == nil then initial = 0 end

  local count = _state(initial)
  local doubled = _derived(function()
    return count:get() * 2
  end)
</script>

<button class="btn" onclick={function()
  count:update(function(value)
    return value + 1
  end)
end}>
  {count:get()} x 2 = {doubled:get()}
</button>

<style>
  .btn { padding: 8px 16px; border-radius: 6px; }
</style>
