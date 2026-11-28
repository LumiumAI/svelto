# Configuration

`svelte-cli` reads `svelte.config.toml` from the working directory.

```toml
default_lang = "rs"
default_target = "rust"
plugins = []
```

- `default_lang` selects the registered `LanguageFrontend`.
- `default_target` selects the registered `CodeGenerator`.
- `plugins` configures persistent external executables. A plugin may advertise a frontend, a generator, or both.

External plugin entries may override executable resolution:

```toml
plugins = [
  { name = "svelte-plugin-js", command = "node", args = ["tools/plugin.mjs"], env = { NODE_ENV = "production" } }
]
```

Without an explicit `command`, the CLI resolves `svelte-plugin-<name>` from `PATH`. External processes are spawned once per build and reused across component files.

Built-in Rust plugins do not need a process entry. Lua is planned as a native in-process plugin; JavaScript/TypeScript is deferred to RPC.

```sh
svelto build path/to/Component.svelte --out-dir target/generated
svelto inspect path/to/Component.svelte
```

`inspect` prints lowered `ComponentIr` JSON without writing files. `build` uses the hardened output writer and selects frontend/generator IDs from the config unless `--lang`/`--target` override them.
