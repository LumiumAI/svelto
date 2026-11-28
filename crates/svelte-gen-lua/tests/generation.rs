use svelte_ast::{
    CodeGenerator, CompileError, ComponentIr, EmitOptions, ExprTable, LanguageFrontend,
    ReactiveKind, ReactiveSymbol, RenderMode, ScriptInfo, Span, SymbolId,
};
use svelte_gen_lua::LuaGenerator;
use svelte_ir::lower;
use svelte_lang_lua::{LuaFrontend, LuaScriptPayload};
use svelte_parser::parse_named;

struct Pipeline {
    ir: ComponentIr,
    script: ScriptInfo,
    exprs: ExprTable,
}

impl Pipeline {
    fn generate(&self, options: &EmitOptions) -> Result<svelte_ast::GeneratedOutput, CompileError> {
        LuaGenerator::default().generate_with_exprs(&self.ir, &self.script, &self.exprs, options)
    }

    fn code(&self) -> String {
        self.generate(&EmitOptions::default()).unwrap().files[0]
            .contents
            .clone()
    }
}

fn pipeline(source: &str, name: &str) -> Pipeline {
    let frontend = LuaFrontend::new();
    let parsed = parse_named(source, name, &frontend).unwrap();
    let module_script = parsed
        .ast
        .module_script
        .as_ref()
        .map(|script| script.content.as_str());
    let instance_script = parsed
        .ast
        .instance_script
        .as_ref()
        .map(|script| script.content.as_str());
    let script = frontend
        .analyze_source(
            &parsed.ast.source,
            &parsed.ast.name,
            module_script,
            instance_script,
            &parsed.exprs,
        )
        .unwrap();
    script.validate(&parsed.exprs).unwrap();
    let ir = lower(&parsed.ast, &script).unwrap();
    Pipeline {
        ir,
        script,
        exprs: parsed.exprs,
    }
}

fn fixture(name: &str) -> Pipeline {
    let source = match name {
        "Counter" => {
            r#"
<script lang="lua">
  local count = _state(0)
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
"#
        }
        "TodoList" => {
            r#"
<script lang="lua">
  local items = _state({})
  local item_count = _derived(function()
    return #items:get()
  end)

  _effect(function()
    print(item_count:get())
  end)
</script>

<section>
  <h1>Todo</h1>
  <ul>
    {#each items:get() as item, index}
      <li data-index={index}>{item}</li>
    {:else}
      <li>Empty</li>
    {/each}
  </ul>
  {#if item_count:get() > 0}
    <p>Have items</p>
  {:else}
    <p>No items</p>
  {/if}
  <button onclick={function()
    items:update(function(value)
      table.insert(value, "new item")
      return value
    end)
  end}>Add</button>
  <button onclick={function()
    items:set({})
  end}>Clear</button>
</section>

<style>
  section { padding: 1rem; }
  li { margin: 0.25rem; }
</style>
"#
        }
        "DynamicAttrs" => {
            r#"
<script lang="lua">
  local active = _state(false)
  local extra = "extra"
</script>

<div class={extra} class:active={active} title="dynamic" data-extra={extra}>
  {extra}
</div>
<button onclick={function()
  active:set(not active:get())
end}>Toggle</button>

<style>
  div { padding: 4px; }
  .active { color: green; }
</style>
"#
        }
        "NestedIf" => {
            r#"
<script lang="lua">
  local outer = _state(true)
  local inner = _state(true)
</script>

<button onclick={function() outer:set(not outer:get()) end}>Toggle outer</button>
{#if outer}
  <button onclick={function() inner:set(not inner:get()) end}>Toggle inner</button>
  {#if inner}
    <span>inner on</span>
  {:else}
    <span>inner off</span>
  {/if}
{:else}
  <p>outer off</p>
{/if}
"#
        }
        "KeyedList" => {
            r#"
<script lang="lua">
  local items = _state({ { 1, "one" }, { 2, "two" } })
  local rotate = function()
    items:update(function(value)
      local first = table.remove(value, 1)
      table.insert(value, first)
      return value
    end)
  end
</script>

<button onclick={rotate}>Rotate</button>
<ul>
  {#each items:get() as item, index (item[1])}
    <li data-key={item[1]} data-index={index}>{item[2]}</li>
  {/each}
</ul>
"#
        }
        "Parent" => {
            r#"
<script module lang="lua">
  local Child = require("./Child")
</script>
<script lang="lua">
  local label = "snapshot"
</script>

<Child label={label} />
"#
        }
        "ComponentRegions" => {
            r#"
<script module lang="lua">
  local Child = require("./Child")
</script>
<script lang="lua">
  local show = _state(true)
  local items = _state({ "one", "two" })
</script>

{#if show}
  <Child label="if" />
{/if}
{#each items:get() as item}
  <Child label={item} />
{/each}
"#
        }
        _ => panic!("unknown fixture {name}"),
    };
    pipeline(source, name)
}

fn error_code(error: CompileError) -> String {
    error.diagnostics[0].code.clone().unwrap()
}

fn edit_payload(script: &mut ScriptInfo, edit: impl FnOnce(&mut LuaScriptPayload)) {
    let mut payload: LuaScriptPayload = serde_json::from_slice(&script.host_data).unwrap();
    edit(&mut payload);
    script.host_data = serde_json::to_vec(&payload).unwrap();
}

#[test]
fn generator_advertises_lua_and_legacy_entry_point_requires_expressions() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<LuaGenerator>();

    let generator = LuaGenerator::default();
    assert_eq!(generator.target_id(), "lua");
    assert_eq!(generator.supported_frontends(), &["lua".to_owned()]);

    let compiled = fixture("Counter");
    let error = generator
        .generate(&compiled.ir, &compiled.script, &EmitOptions::default())
        .unwrap_err();
    assert_eq!(error_code(error), "lua_expression_table_required");
}

#[test]
fn counter_emits_the_contract_mount_shape_and_reactive_setup() {
    let compiled = fixture("Counter");
    let output = compiled.generate(&EmitOptions::default()).unwrap();
    assert_eq!(output.files.len(), 1);
    assert_eq!(output.files[0].relative_path, "Component.lua");
    assert!(output.files[0].source_map.is_none());
    assert_eq!(output.css, compiled.ir.scoped_css);

    let code = &output.files[0].contents;
    assert!(code.starts_with("local M = {}\n"));
    assert!(code.contains("function M.mount(svelto, parent, props)"));
    assert!(code.contains("local scope = svelto.root_scope()"));
    assert!(code.contains("local _props = function() return props end"));
    assert!(code.contains("local count = _state(0)"));
    assert!(code.contains("local doubled = _derived(function() return count:get() * 2 end)"));
    assert!(code.contains("svelto.render_text("));
    assert!(code.contains("svelto.listen("));
    assert!(code.contains("count:update(function(value)"));
    assert!(code.contains("svelto.style(scope, \"svelte-"));
    assert!(code.contains("svelto.append(parent, __svelto_node_0)"));
    assert!(code.contains("local roots = {}"));
    assert!(code.contains("return svelto.component(scope, roots), roots"));
    assert!(code.ends_with("return M\n"));
}

#[test]
fn prop_defaults_only_replace_nil_values() {
    let mut compiled = fixture("Counter");
    let mut payload: serde_json::Value = serde_json::to_value(
        serde_json::from_slice::<LuaScriptPayload>(&compiled.script.host_data).unwrap(),
    )
    .unwrap();
    let enabled = SymbolId(compiled.script.reactive_symbols.len() as u32);
    compiled.script.reactive_symbols.push(ReactiveSymbol {
        id: enabled,
        name: "enabled".into(),
        kind: ReactiveKind::Prop,
        mutable: false,
        type_name: Some("boolean".into()),
        declaration_span: Some(Span::new(0, 0)),
    });
    payload["props"] = serde_json::json!([{
        "name": "enabled",
        "type_name": "boolean",
        "default": {
            "source": "false",
            "reads": [],
            "writes": [],
            "accesses": []
        },
        "symbol": enabled,
        "span": { "start": 0, "end": 0 }
    }]);
    compiled.script.host_data = serde_json::to_vec(&payload).unwrap();

    let code = compiled.code();
    assert!(
        code.contains("props.enabled = svelto.default(props.enabled, false)"),
        "{code}"
    );
    assert!(code.contains("local enabled = props.enabled"), "{code}");
    assert!(!code.contains("props.enabled or false"), "{code}");
}

#[test]
fn todo_list_uses_each_signals_fallback_and_if_regions() {
    let compiled = fixture("TodoList");
    let code = compiled.code();
    assert!(code.contains("svelto.render_each("), "{code}");
    assert!(
        code.contains("function(__svelto_item, __svelto_index, __svelto_scope)"),
        "{code}"
    );
    assert!(code.contains("local item = __svelto_item"), "{code}");
    assert!(code.contains("local index = __svelto_index"), "{code}");
    assert!(code.contains("index:get()"), "{code}");
    assert!(code.contains("item:get()"), "{code}");
    assert!(code.contains("svelto.render_if("), "{code}");
    assert!(code.contains("Have items"), "{code}");
    assert!(code.contains("No items"), "{code}");
    assert!(code.contains("Empty"), "{code}");
    assert!(code.contains("_effect(function()"), "{code}");
}

#[test]
fn dynamic_attrs_preserve_scoped_classes_and_render_helpers() {
    let compiled = fixture("DynamicAttrs");
    let output = compiled.generate(&EmitOptions::default()).unwrap();
    let code = &output.files[0].contents;
    let scope = compiled.ir.scope_class.as_deref().unwrap();
    assert_eq!(output.css, compiled.ir.scoped_css);
    assert!(code.contains("svelto.render_class_expr("), "{code}");
    assert!(code.contains("svelto.render_class_toggle("), "{code}");
    assert!(code.contains("svelto.render_attr("), "{code}");
    assert!(code.contains(scope), "{code}");
    assert!(code.contains("active:get()"), "{code}");
}

#[test]
fn nested_if_and_keyed_each_use_raw_key_callbacks() {
    let nested = fixture("NestedIf").code();
    assert_eq!(nested.matches("svelto.render_if(").count(), 4, "{nested}");
    assert!(nested.contains("not (outer:get())"), "{nested}");

    let keyed = fixture("KeyedList").code();
    assert!(keyed.contains("svelto.render_keyed_each("), "{keyed}");
    assert!(
        keyed.contains("function(__svelto_raw_item) return __svelto_raw_item[1] end"),
        "{keyed}"
    );
    assert!(keyed.contains("local item = __svelto_item"), "{keyed}");
    assert!(keyed.contains("local index = __svelto_index"), "{keyed}");
    assert!(keyed.contains("data-index"), "{keyed}");
}

#[test]
fn parent_emits_require_and_mount_time_prop_snapshots() {
    let code = fixture("Parent").code();
    assert!(
        code.contains("local Child = require(\"./Child\")"),
        "{code}"
    );
    assert!(code.contains("Child.mount(svelto, parent, {"), "{code}");
    assert!(code.contains("[\"label\"] = label"), "{code}");
    assert!(code.contains("local __svelto_children = {}"), "{code}");
    assert!(
        code.contains("svelto.on_dispose(function() __svelto_children["),
        "{code}"
    );
    assert!(
        code.contains("svelto.append(parent, __svelto_root)"),
        "{code}"
    );
}

#[test]
fn components_in_regions_return_roots_and_register_disposal() {
    let code = fixture("ComponentRegions").code();
    assert!(code.contains("svelto.render_if("), "{code}");
    assert!(code.contains("svelto.render_each("), "{code}");
    assert!(code.contains("return __svelto_roots"), "{code}");
    assert!(code.contains("[\"label\"] = item:get()"), "{code}");
    assert!(
        code.contains("svelto.on_dispose(function() __svelto_children["),
        "{code}"
    );
}

#[test]
fn quoting_handles_control_bytes_and_long_bracket_edge_cases() {
    let source = r#"<div title='quote " slash \ ]]=] =]==]'>]]=] text
next</div>"#;
    let code = pipeline(source, "Quoting").code();
    assert!(code.contains("\\\""), "{code}");
    assert!(code.contains("\\\\"), "{code}");
    assert!(code.contains("\\nnext"), "{code}");
    assert!(code.contains("]]=]"), "{code}");
    assert!(!code.contains("=[=["), "{code}");
}

#[test]
fn options_are_validated_with_coded_diagnostics() {
    let compiled = fixture("Counter");
    let cases = [
        (
            EmitOptions {
                mode: RenderMode::Hydrate,
                ..EmitOptions::default()
            },
            "lua_hydrate_unsupported",
        ),
        (
            EmitOptions {
                mode: RenderMode::Ssr,
                ..EmitOptions::default()
            },
            "lua_ssr_unsupported",
        ),
        (
            EmitOptions {
                emit_source_maps: true,
                ..EmitOptions::default()
            },
            "lua_source_maps_unsupported",
        ),
        (
            EmitOptions {
                module_name: "../counter".into(),
                ..EmitOptions::default()
            },
            "lua_module_name",
        ),
        (
            EmitOptions {
                module_name: "repeat".into(),
                ..EmitOptions::default()
            },
            "lua_module_name",
        ),
        (
            EmitOptions {
                module_name: "__svelto_generated".into(),
                ..EmitOptions::default()
            },
            "lua_module_name",
        ),
    ];
    for (options, expected) in cases {
        assert_eq!(
            error_code(compiled.generate(&options).unwrap_err()),
            expected
        );
    }

    let options = EmitOptions {
        module_name: "counter_module".into(),
        ..EmitOptions::default()
    };
    assert_eq!(
        compiled.generate(&options).unwrap().files[0].relative_path,
        "counter_module.lua"
    );
}

#[test]
fn payload_version_coverage_and_language_are_validated() {
    let mut compiled = fixture("Counter");
    compiled.script.host_data = b"not json".to_vec();
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_invalid"
    );

    compiled = fixture("Counter");
    edit_payload(&mut compiled.script, |payload| payload.version += 1);
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_version"
    );

    compiled = fixture("Counter");
    edit_payload(&mut compiled.script, |payload| {
        payload.expressions.remove(0);
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_coverage"
    );

    compiled = fixture("Counter");
    edit_payload(&mut compiled.script, |payload| {
        payload.expressions[0].expression.source.push('!');
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_coverage"
    );

    compiled = fixture("Counter");
    compiled.script.lang_id = "js".into();
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_frontend_language"
    );

    compiled = fixture("TodoList");
    edit_payload(&mut compiled.script, |payload| {
        payload.each_bindings.remove(0);
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_coverage"
    );

    compiled = fixture("KeyedList");
    edit_payload(&mut compiled.script, |payload| {
        payload.each_bindings[0].key_plan = None;
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_coverage"
    );
}

#[test]
fn reserved_names_and_invalid_utf8_access_spans_are_rejected() {
    let mut compiled = fixture("Counter");
    compiled.script.reactive_symbols[0].name = "__svelto_count".into();
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_reserved_binding"
    );

    compiled = fixture("DynamicAttrs");
    edit_payload(&mut compiled.script, |payload| {
        let expression = payload
            .expressions
            .iter_mut()
            .find(|expression| !expression.expression.accesses.is_empty())
            .unwrap();
        expression.expression.accesses[0].span.start = usize::MAX;
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "lua_payload_invalid"
    );
}

#[test]
fn formatting_is_deterministic_and_every_fixture_emits_one_module() {
    let generator = LuaGenerator::default();
    for name in [
        "Counter",
        "TodoList",
        "DynamicAttrs",
        "NestedIf",
        "KeyedList",
        "Parent",
        "ComponentRegions",
    ] {
        let compiled = fixture(name);
        let first = generator
            .generate_with_exprs(
                &compiled.ir,
                &compiled.script,
                &compiled.exprs,
                &EmitOptions::default(),
            )
            .unwrap();
        let second = generator
            .generate_with_exprs(
                &compiled.ir,
                &compiled.script,
                &compiled.exprs,
                &EmitOptions::default(),
            )
            .unwrap();
        assert_eq!(first, second, "non-deterministic output for {name}");
        assert_eq!(first.files.len(), 1);
        assert!(first.files[0].relative_path.ends_with(".lua"));
        assert!(first.files[0].contents.ends_with('\n'));
    }
}
