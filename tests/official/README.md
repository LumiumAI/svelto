# Official Svelte 5 reference fixtures

This directory contains a focused semantic corpus for the svelto Rust port. It
has **12 unmodified samples** from Svelte's official `runtime-runes` suite at
**`svelte@5.59.2`**. The samples cover text and expressions, attributes, events,
conditional branches, keyed and unkeyed lists, component props, and scoped CSS.

This is **not a runnable test harness**. The upstream `_config.js` files are
retained as executable semantic documentation, but their imports resolve only
inside Svelte's repository. No JS harness was run, and no sample has been
translated into Rust or adapted to svelto yet.

## Provenance

- Upstream project: <https://github.com/sveltejs/svelte>
- Release tag: [`svelte@5.59.2`](https://github.com/sveltejs/svelte/releases/tag/svelte%405.59.2)
- Annotated tag object: `aa99286284c8eb2865db3cbf10c7b7b77b65f5a8`
- Tagged commit: `fbd5b0f4631814691134052c214c91d0d4315a9d`
- Upstream suite root: [`packages/svelte/tests/runtime-runes/samples`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples)
- Upstream license: [`LICENSE.md`](https://github.com/sveltejs/svelte/blob/svelte@5.59.2/LICENSE.md), copied here as [`LICENSE`](LICENSE)

Each source link in the manifest below is an exact, tag-pinned upstream
directory URL. Individual files use this URL pattern:

```text
https://raw.githubusercontent.com/sveltejs/svelte/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/<sample>/<file>
```

All 25 files inside the 12 sample directories were copied byte-for-byte from
the tagged source and verified against the tag archive. Original filenames,
formatting, assertions, and upstream spelling are intentional; in particular,
`attribute-spread-reactivitiy` is the upstream sample name. [`NOTICE`](NOTICE)
records attribution.

## Manifest

`main.svelte` and `_config.js` are present in every sample unless noted. The
config's initial `html`/`ssrHtml` and its `test(...)` sequence are the upstream
oracle; the final column states what a future Rust port should validate.

| Local sample | Coverage | Rust semantics to validate | Exact upstream source |
| --- | --- | --- | --- |
| [`inline-expressions/`](inline-expressions/) | Text and expressions | Distinguish literal text from `{expression}`; evaluate and stringify numeric, property-access, and chained-call expressions; preserve surrounding text; expose the correct reactive tracking context (`$effect.tracking()` is true during client rendering and false during SSR). | [`inline-expressions`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/inline-expressions) |
| [`text-effect-multi-deps/`](text-effect-multi-deps/) | Reactive text updates | Track both `x.a` and `x.b` reads, replace a `$state` object from an event, and update both dynamic text segments after one flushed batch. | [`text-effect-multi-deps`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/text-effect-multi-deps) |
| [`attribute-parts/`](attribute-parts/) | Attributes | Concatenate static and dynamic attribute parts in source order, stringify numeric values, and apply the result to `class` and `src`. | [`attribute-parts`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/attribute-parts) |
| [`attribute-spread-reactivitiy/`](attribute-spread-reactivitiy/) | Reactive attributes | Track reads inside `class:`/`style:` directives and spread functions/getters; update ordinary elements and `<svelte:element>` after an event; preserve the expected directive/spread result. | [`attribute-spread-reactivitiy`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/attribute-spread-reactivitiy) |
| [`event-attribute/`](event-attribute/) | Events | Lower both `onclick={handler}` and `{onclick}` to event listeners; invoke handlers with the event; batch state writes and refresh dependent text for both buttons. | [`event-attribute`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/event-attribute) |
| [`guard-if-nested/`](guard-if-nested/) | `{#if}` / `{:else}` | Evaluate optional-chain guards, select the nested `if` or `else` branch, and dispose/remove the whole nested branch when its outer condition becomes undefined. | [`guard-if-nested`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/guard-if-nested) |
| [`guard-else-effect/`](guard-else-effect/) | `{:else if}` / `{:else}` | Evaluate an `if`/`else if`/`else` chain in order; run expressions only in the selected branch; react to effect-driven condition changes and produce the upstream log sequence `two, one, two, one, two`. The upstream `lang="ts"` script contains no TypeScript-only syntax and is preserved. | [`guard-else-effect`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/guard-else-effect) |
| [`each-updates-2/`](each-updates-2/) | Unkeyed `{#each}` | Create rows from an empty list, expose the current index alias, remove rows via `splice`, keep per-row event closures correct after index shifts, and return to an empty list. | [`each-updates-2`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/each-updates-2) |
| [`each-updates-10/`](each-updates-10/) | Keyed and unkeyed `{#each}` | Render the same state through keyed `(item)` and unkeyed loops; handle repeated `unshift`, update item data, and recompute index aliases. The HTML oracle checks visible values; a Rust runtime test should additionally check that keyed rows retain node identity while unkeyed rows reconcile by position. | [`each-updates-10`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/each-updates-10) |
| [`props/`](props/) | Component props | Destructure `$props()`, apply defaults only where values are absent/`undefined`, collect rest props, and react when the parent reassigns a prop. | [`props`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/props) |
| [`props-spread-fallback/`](props-spread-fallback/) | Reactive component props | Pass a reactive spread object to `Component.svelte`; retain the child's default while a prop is undefined, replace it when defined, and restore the fallback when it becomes undefined again. | [`props-spread-fallback`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/props-spread-fallback) |
| [`class-directive/`](class-directive/) | Scoped CSS and classes | Add scope markers only to elements matched by scoped selectors: all `div` elements and direct `div > span` children, but not standalone spans. Preserve the marker while `class:` directives add, remove, and reorder user classes. Compare selector placement after normalizing the compiler-specific hash `svelte-tza1s0`. | [`class-directive`](https://github.com/sveltejs/svelte/tree/svelte@5.59.2/packages/svelte/tests/runtime-runes/samples/class-directive) |

## Using the corpus

- Keep these upstream files unchanged. Add Rust adapters, generated-code tests,
  and canonical DOM assertions outside the vendored sample directories.
- Treat `_config.js` as the semantic specification, not as svelto infrastructure.
  Its `html`, `ssrHtml`, event order, and expected logs define the reference
  behavior.
- Flush the runtime's equivalent of Svelte's `flushSync()` before comparing DOM
  or log snapshots.
- Normalize generated CSS scope hashes before comparison; the selector-to-node
  mapping and marker stability are the semantic contract, not Svelte's literal
  hash spelling.
- The set deliberately excludes async/await, transitions, stores, snippets,
  bindings, hydration-specific behavior, and compiler-diagnostic-only samples
  so the first Rust runtime slice stays small.
