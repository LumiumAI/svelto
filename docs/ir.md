# `ComponentIr` invariants

`ComponentIr` is the only template representation consumed by code generators. It intentionally contains no universal host-language expression AST.

## Identity and references

- `NodeId` values are unique across the component, including nested branch and loop fragments.
- `Element.children` lists direct child node IDs in source order.
- Descendant nodes and their bindings/events live in the same `FragmentIr` as the element unless they belong to a control-flow region.
- Every binding/event target resolves to a node in the same fragment.
- `ExprId` values refer to the parser's shared `ExprTable`. Generators override `CodeGenerator::generate_with_exprs` to receive that standard table; `host_data` remains reserved for host-specific rewrites and metadata.

## Fragments and anchors

- The root fragment represents static component content.
- An `If` or `Each` region inserts one `Anchor` node into its parent fragment.
- Branch and loop-body nodes live in nested fragments and are mounted relative to the region anchor.
- The final `If` branch may have `None` as its condition; no earlier branch may do so.

## Reactivity

- `ScriptInfo::expr_reads` projects reactive dependencies onto each expression.
- Bindings and region conditions carry deduplicated `Vec<SymbolId>` dependencies.
- Event handlers are expressions, but their writes are described by `ScriptInfo::expr_writes` and host data.
- Generators must not infer dependencies by scanning emitted target-language text.

## CSS scoping

- `scope_class` is present when the component has styles.
- Scoped CSS uses that class in local selectors.
- Lowering adds the class to static element class attributes, or creates a class attribute for otherwise unclassed elements.
- Dynamic classes use `BindingIr::ClassExpr`, whose `base_class` carries the static/scoped classes that must be preserved.

## Host data

`host_data` is opaque to the parser, CSS scoper, and IR lowerer. A frontend/generator pair owns its format and version. Cross-language generators can use the standard `ExprTable` and ignore `host_data`; generators that need host-specific rewrites must use a compatible frontend payload.
