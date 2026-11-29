use svelte_ast::{
    CodeGenerator, CompileError, ComponentIr, EmitOptions, ExprTable, GeneratedOutput,
    LanguageFrontend, RenderMode, ScriptInfo,
};
use svelte_gen_rust::RustGenerator;
use svelte_ir::lower;
use svelte_lang_rust::{RustFrontend, RustScriptPayload};
use svelte_parser::parse_named;

struct Pipeline {
    ir: ComponentIr,
    script: ScriptInfo,
    exprs: ExprTable,
}

impl Pipeline {
    fn generate(&self, options: &EmitOptions) -> Result<GeneratedOutput, CompileError> {
        RustGenerator::default().generate_with_exprs(&self.ir, &self.script, &self.exprs, options)
    }

    fn code(&self) -> String {
        self.generate(&EmitOptions::default()).unwrap().files[0]
            .contents
            .clone()
    }
}

fn pipeline(source: &str, name: &str) -> Pipeline {
    let frontend = RustFrontend::new();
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
        "Counter" => include_str!("../../../tests/rust/Counter.svelte"),
        "TodoList" => include_str!("../../../tests/rust/TodoList.svelte"),
        "DynamicAttrs" => include_str!("../../../tests/rust/DynamicAttrs.svelte"),
        "NestedIf" => include_str!("../../../tests/rust/NestedIf.svelte"),
        "KeyedList" => include_str!("../../../tests/rust/KeyedList.svelte"),
        _ => panic!("unknown fixture {name}"),
    };
    pipeline(source, name)
}

fn error_code(error: CompileError) -> String {
    error.diagnostics[0].code.clone().unwrap()
}

fn edit_payload(script: &mut ScriptInfo, edit: impl FnOnce(&mut RustScriptPayload)) {
    let mut payload: RustScriptPayload = serde_json::from_slice(&script.host_data).unwrap();
    edit(&mut payload);
    script.host_data = payload.to_bytes().unwrap();
}

#[test]
fn generator_advertises_rust_and_legacy_entry_point_requires_expressions() {
    let generator = RustGenerator::default();
    assert_eq!(generator.target_id(), "rust");
    assert_eq!(generator.supported_frontends(), &["rs".to_owned()]);

    let compiled = fixture("Counter");
    let error = generator
        .generate(&compiled.ir, &compiled.script, &EmitOptions::default())
        .unwrap_err();
    assert_eq!(error_code(error), "rust_expression_table_required");
}

#[test]
fn counter_emits_props_state_derived_bindings_and_batched_event() {
    let compiled = fixture("Counter");
    let output = compiled.generate(&EmitOptions::default()).unwrap();
    assert_eq!(output.files.len(), 1);
    assert_eq!(output.files[0].relative_path, "Component.rs");
    assert!(output.files[0].source_map.is_none());
    assert_eq!(output.css, compiled.ir.scoped_css);

    let code = &output.files[0].contents;
    syn::parse_file(code).unwrap();
    assert!(code.contains("pub struct Props"));
    assert!(code.contains("pub initial: i32"));
    assert!(code.contains("impl Default for Props"));
    assert!(code.contains("rt.signal(props.initial)"));
    assert!(code.contains("rt.derived(move || count.get() * 2)"));
    assert!(code.contains("count.get()"));
    assert!(code.contains("doubled.get()"));
    assert!(code.contains("count.update(|__svelte_current| *__svelte_current += 1)"));
    assert!(code.contains("rt.add_event_listener"));
    assert!(code.matches("rt.own_node(").count() >= 1);
    assert!(code.contains("rt.inject_stylesheet"));
}

#[test]
fn todo_list_uses_region_helpers_item_signals_and_fallback() {
    let compiled = fixture("TodoList");
    let code = compiled.code();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("render_unkeyed_each"));
    assert!(code.contains("let item = __each.item()"));
    assert!(code.contains("let index = __each.index()"));
    assert!(code.contains("index.get()"));
    assert!(code.contains("render_if"));
    assert!(code.contains("Have items"));
    assert!(code.contains("No items"));
    assert!(code.contains("Empty"));
    assert!(code.contains("Some(move |"), "{code}");
    assert!(code.contains("_scope: svelte_runtime::Scope"));
    assert!(code.contains("items.update(|items| items.push"));
    assert!(code.matches("rt.own_node(").count() >= 1);
}

#[test]
fn keyed_whole_item_keys_clone_the_raw_reference_directly() {
    let source = r#"
<script lang="rs">
let mut items = state!(Vec::<String>::new());
</script>
<ul>{#each items as item, index (item)}<li>{item}{index}</li>{/each}</ul>
"#;
    let code = pipeline(source, "KeyedItems").code();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("render_keyed_each"), "{code}");
    assert!(code.contains("::std::clone::Clone::clone"), "{code}");
    assert!(!code.contains("__svelte_raw_item"), "{code}");
}

#[test]
fn dynamic_attrs_preserve_the_scoped_base_class() {
    let compiled = fixture("DynamicAttrs");
    let output = compiled.generate(&EmitOptions::default()).unwrap();
    let code = &output.files[0].contents;
    let scope = compiled.ir.scope_class.as_deref().unwrap();
    assert_eq!(output.css, compiled.ir.scoped_css);
    assert!(code.contains(scope));
    assert!(code.contains("String::from("));
    assert!(code.contains("rt.toggle_class"));
    assert!(code.contains("title.get()"));
    assert!(code.contains("active.set(!active.get())"), "{code}");
}

#[test]
fn nested_if_and_keyed_each_use_scoped_region_callbacks() {
    let nested = fixture("NestedIf").code();
    assert_eq!(nested.matches("render_if(").count(), 4);
    assert!(nested.contains("move |"), "{nested}");
    assert!(nested.contains("_scope: svelte_runtime::Scope"));

    let keyed = fixture("KeyedList").code();
    syn::parse_file(&keyed).unwrap();
    assert!(keyed.contains("render_keyed_each"));
    assert!(keyed.contains("move |__svelte_raw_item|"));
    assert!(keyed.contains("(*__svelte_raw_item).0"));
    assert!(keyed.contains("let item = __each.item()"));
    assert!(keyed.contains("let index = __each.index()"));
    assert!(keyed.contains("(rotate)();"));
}

#[test]
fn destructured_each_bindings_get_per_item_signals_and_reactive_updates() {
    let source = r#"
<script lang="rs">
let mut items = state!(vec![(1_i32, "one".to_string())]);
</script>
<ul>{#each items as (id, name), index}<li>{id}:{name}:{index}</li>{/each}</ul>
"#;
    let code = pipeline(source, "Destructured").code();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("__svelte_extract"));
    assert!(code.contains("rt.signal(__svelte_binding_values.0)"));
    assert!(code.contains("rt.signal(__svelte_binding_values.1)"));
    assert!(code.contains("id.set(__svelte_binding_values.0)"));
    assert!(code.contains("name.set(__svelte_binding_values.1)"));
}

#[test]
fn keyed_destructured_bindings_project_raw_item_keys() {
    let source = r#"
<script lang="rs">
let mut items = state!(vec![(1_i32, "one".to_string())]);
</script>
<ul>{#each items as (id, name) (id)}<li>{name}</li>{/each}</ul>
"#;
    let code = pipeline(source, "Destructured").code();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("render_keyed_each"));
    assert!(code.contains("move |__svelte_raw_item|"));
    assert!(code.contains("__svelte_raw_item)).0"), "{code}");
    assert!(code.contains("let id = rt.signal(__svelte_binding_values.0)"));
    assert!(code.contains("let name = rt.signal(__svelte_binding_values.1)"));
}

#[test]
fn static_dom_preserves_preorder_comments_direct_children_and_root_ownership() {
    let source = r#"<main><!--keep--><span>child</span>{#if true}<b>branch</b>{/if}</main>"#;
    let code = pipeline(source, "StaticDom").code();
    syn::parse_file(&code).unwrap();

    let main = code.find("create_element(\"main\")").unwrap();
    let comment = code.find("create_comment()").unwrap();
    let span = code.find("create_element(\"span\")").unwrap();
    let anchor = code.find("create_anchor()").unwrap();
    assert!(main < comment && comment < span && span < anchor);
    assert!(code.contains("append_child(__svelte_node_0, __svelte_node_1)"));
    assert!(code.contains("append_child(__svelte_node_0, __svelte_node_2)"));
    assert!(code.contains("append_child(__svelte_node_0, __svelte_node_4)"));
    assert!(code.contains("set_text(__svelte_node_1, \"keep\")"));
    assert_eq!(code.matches("rt.own_node(").count(), 1);
    let region = &code[code.find("render_if(").unwrap()..];
    let parent = region.find("__svelte_node_0").unwrap();
    let anchor = region.find("__svelte_node_4").unwrap();
    assert!(parent < anchor);
}

#[test]
fn mixed_props_generate_new_with_defaults_after_required_parameters() {
    let source = r#"
<script lang="rs">
props! {
    base: String,
    count: i32 = base.len() as i32,
    label: String = "default".to_string(),
}
</script>
<p>{count}:{label}</p>
"#;
    let code = pipeline(source, "MixedProps").code();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("pub fn new(base: String) -> Self"));
    assert!(code.contains("let count = base.len() as i32;"));
    assert!(!code.contains("impl Default for Props"));
}

#[test]
fn keyed_struct_bindings_project_fields_and_keep_outer_reactive_key_reads() {
    let source = r#"
<script lang="rs">
struct Row { id: i32 }
let mut prefix = state!(10);
let mut rows = state!(vec![Row { id: 1 }]);
</script>
<ul>{#each rows as Row { id } (prefix + id)}<li>{id}</li>{/each}</ul>
"#;
    let code = pipeline(source, "KeyedStruct").code();
    syn::parse_file(&code).unwrap();
    assert!(code.contains("render_keyed_each"));
    assert!(code.contains("prefix.get()"));
    assert!(code.contains("__svelte_raw_item)).id"));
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
            "rust_hydrate_unsupported",
        ),
        (
            EmitOptions {
                mode: RenderMode::Ssr,
                ..EmitOptions::default()
            },
            "rust_ssr_unsupported",
        ),
        (
            EmitOptions {
                emit_source_maps: true,
                ..EmitOptions::default()
            },
            "rust_source_maps_unsupported",
        ),
        (
            EmitOptions {
                module_name: "../counter".into(),
                ..EmitOptions::default()
            },
            "rust_module_name",
        ),
        (
            EmitOptions {
                module_name: "match".into(),
                ..EmitOptions::default()
            },
            "rust_module_name",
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
        "counter_module.rs"
    );
}

#[test]
fn payload_version_coverage_and_language_are_validated() {
    let mut compiled = fixture("Counter");
    compiled.script.host_data = b"not json".to_vec();
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_payload_invalid"
    );

    compiled = fixture("Counter");
    edit_payload(&mut compiled.script, |payload| payload.version += 1);
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_payload_version"
    );

    compiled = fixture("Counter");
    edit_payload(&mut compiled.script, |payload| {
        payload.expressions.remove(0);
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_payload_coverage"
    );

    compiled = fixture("Counter");
    edit_payload(&mut compiled.script, |payload| {
        payload.expressions[0].expression.source.push('!');
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_payload_coverage"
    );

    compiled = fixture("Counter");
    compiled.script.lang_id = "js".into();
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_frontend_language"
    );

    compiled = fixture("TodoList");
    edit_payload(&mut compiled.script, |payload| {
        payload.each_bindings.remove(0);
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_payload_coverage"
    );

    compiled = fixture("KeyedList");
    edit_payload(&mut compiled.script, |payload| {
        payload.each_bindings[0].key_plan = None
    });
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "rust_payload_coverage"
    );
}

#[test]
fn component_props_allow_snapshots_but_reject_signal_dependencies_and_events() {
    let source = r#"
<script module lang="rs">
pub mod child {}
</script>
<script lang="rs">
use crate::child as Child;
props! { title: String }
let label = String::from("snapshot");
let mut count = state!(0);
</script>
<Child value={title} label={label} fixed="static" />
"#;
    let compiled = pipeline(source, "Parent");
    let code = compiled.code();
    assert!(code.contains("Child::mount"));
    assert!(code.contains("use crate::child as Child;"));
    assert!(code.contains("title.get()"));
    assert!(code.contains("Clone::clone(&(label))"));
    assert!(code.contains("Into::into(\"static\")"));

    let source = r#"
<script module lang="rs">
pub mod child {}
</script>
<script lang="rs">
use crate::child::Child;
let mut count = state!(0);
</script>
<Child value={count} />
"#;
    let compiled = pipeline(source, "Parent");
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "unsupported_reactive_component_prop"
    );

    let source = r#"
<script module lang="rs">
pub mod child {}
</script>
<script lang="rs">
use crate::child::Child;
</script>
<Child onclick={|| {}} />
"#;
    let compiled = pipeline(source, "Parent");
    assert_eq!(
        error_code(compiled.generate(&EmitOptions::default()).unwrap_err()),
        "unsupported_component_event"
    );
}

#[test]
fn formatting_is_deterministic_and_every_fixture_emits_one_parseable_module() {
    let generator = RustGenerator::default();
    for name in [
        "Counter",
        "TodoList",
        "DynamicAttrs",
        "NestedIf",
        "KeyedList",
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
        assert!(first.files[0].contents.ends_with('\n'));
        syn::parse_file(&first.files[0].contents).unwrap();
    }
}

#[test]
fn payload_access_spans_are_checked_at_utf8_boundaries() {
    let mut compiled = fixture("DynamicAttrs");
    let original = compiled.script.host_data.clone();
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
        "rust_payload_invalid"
    );
    assert_ne!(compiled.script.host_data, original);
}

#[test]
fn each_binding_coverage_rejects_duplicate_or_stale_plans() {
    let mut compiled = fixture("TodoList");
    let duplicate = {
        let payload: RustScriptPayload =
            serde_json::from_slice(&compiled.script.host_data).unwrap();
        payload.each_bindings[0].clone()
    };
    edit_payload(&mut compiled.script, |payload| {
        payload.each_bindings.push(duplicate)
    });
    let error = compiled.generate(&EmitOptions::default()).unwrap_err();
    assert_eq!(error_code(error), "rust_payload_coverage");
}
