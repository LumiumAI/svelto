<script lang="rs">
  use crate::components::Child;

  props! {
    title: String,
  }
</script>

<Child label={title} />
