<script lang="rs">
  props! {
    initial: i32 = 0,
  }

  let mut count = state!(initial);
  let doubled = derived!(count * 2);
  let mut next_task = state!(1_i32);
  let mut tasks = state!(Vec::<String>::new());
  let remaining = derived!(tasks.len());

  effect! {
    println!("remaining tasks: {}", remaining);
  }
</script>

<section class="counter">
  <h1>Counter + tasks</h1>
  <button class="btn" onclick={|| count += 1}>
    {count} x 2 = {doubled}
  </button>
</section>

<section class="todos">
  <div class="todo-actions">
    <button
      class="btn add"
      onclick={|| {
        let task = format!("Task {}", next_task);
        next_task.update(|next| *next += 1);
        tasks.update(|items| items.push(task));
      }}
    >
      Add task
    </button>
    <button class="btn" onclick={|| tasks.update(|items| items.clear())}>
      Clear tasks
    </button>
  </div>

  {#if remaining > 0}
    <ul>
      {#each tasks as task, index (task)}
        <li>{index + 1}. {task}</li>
      {/each}
    </ul>
  {:else}
    <p class="empty">No tasks yet.</p>
  {/if}
</section>

<style>
  section { display: grid; gap: 0.75rem; }
  .counter { margin-bottom: 1.25rem; }
  h1 { margin: 0; font-size: 1.4rem; }
  .btn { padding: 8px 16px; border-radius: 6px; }
  .todo-actions { display: flex; gap: 0.5rem; flex-wrap: wrap; }
  ul { margin: 0; padding-left: 1.25rem; }
  li { margin: 0.2rem 0; }
  .empty { margin: 0; color: #666; }
</style>
