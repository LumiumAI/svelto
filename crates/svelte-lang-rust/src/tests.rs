use svelte_ast::{ExprContext, ExprId, LanguageFrontend, ReactiveKind, ScriptInfo, SymbolId};
use svelte_parser::{ParsedComponent, parse};

use crate::{
    RustAccessKind, RustFrontend, RustInstanceItemPlan, RustScriptPayload, rust_lexer_spec,
};

fn analyze(source: &str) -> (ParsedComponent, ScriptInfo, RustScriptPayload) {
    let frontend = RustFrontend::new();
    let parsed = parse(source, &frontend).unwrap();
    let script = frontend
        .analyze_source(
            source,
            "Test.svelte",
            parsed
                .ast
                .module_script
                .as_ref()
                .map(|block| block.content.as_str()),
            parsed
                .ast
                .instance_script
                .as_ref()
                .map(|block| block.content.as_str()),
            &parsed.exprs,
        )
        .unwrap();
    script.validate(&parsed.exprs).unwrap();
    let payload = RustScriptPayload::from_script_info(&script).unwrap();
    (parsed, script, payload)
}

fn symbol(script: &ScriptInfo, name: &str) -> SymbolId {
    script
        .reactive_symbols
        .iter()
        .find(|symbol| symbol.name == name)
        .unwrap_or_else(|| panic!("missing symbol {name}: {:?}", script.reactive_symbols))
        .id
}

fn expr(parsed: &ParsedComponent, source: &str) -> ExprId {
    parsed
        .exprs
        .iter()
        .find(|expression| expression.source.trim() == source)
        .unwrap_or_else(|| {
            panic!(
                "missing expression {source}: {:?}",
                parsed.exprs.expressions
            )
        })
        .id
}

fn deps(script: &ScriptInfo, id: ExprId, writes: bool) -> &[SymbolId] {
    if writes {
        script
            .expr_writes
            .iter()
            .find(|(expr, _)| *expr == id)
            .map(|(_, deps)| deps.as_slice())
            .unwrap()
    } else {
        script
            .expr_reads
            .iter()
            .find(|(expr, _)| *expr == id)
            .map(|(_, deps)| deps.as_slice())
            .unwrap()
    }
}

#[test]
fn counter_script_produces_ordered_plans_and_rewrites() {
    let source = r#"
<script lang="rs">
props! { initial: i32 = 0, label: String }
let mut count = state!(initial);
let doubled = derived!(count * 2);
</script>
<button onclick={|| count += 1}>{count} x 2 = {doubled}</button>
"#;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(script.lang_id, "rs");
    assert_eq!(payload.module_source, "");
    assert_eq!(payload.props.len(), 2);
    assert_eq!(payload.props[0].type_name, "i32");
    assert_eq!(payload.props[0].default.as_ref().unwrap().source, "0");
    assert_eq!(payload.props[1].type_name, "String");
    assert!(payload.props[1].default.is_none());

    let count = symbol(&script, "count");
    let doubled = symbol(&script, "doubled");
    let initial = symbol(&script, "initial");
    assert!(
        script
            .reactive_symbols
            .iter()
            .find(|s| s.id == count)
            .unwrap()
            .mutable
    );
    assert_eq!(
        script
            .reactive_symbols
            .iter()
            .find(|s| s.id == doubled)
            .unwrap()
            .kind,
        ReactiveKind::Derived
    );
    assert!(matches!(
        payload.instance_items[0],
        RustInstanceItemPlan::Props { .. }
    ));
    assert!(matches!(
        payload.instance_items[1],
        RustInstanceItemPlan::State(_)
    ));
    assert!(matches!(
        payload.instance_items[2],
        RustInstanceItemPlan::Derived(_)
    ));

    let count_expr = expr(&parsed, "count");
    let doubled_expr = expr(&parsed, "doubled");
    let event_expr = expr(&parsed, "|| count += 1");
    assert_eq!(deps(&script, count_expr, false), &[count]);
    assert_eq!(deps(&script, doubled_expr, false), &[doubled]);
    assert_eq!(deps(&script, event_expr, false), &[count]);
    assert_eq!(deps(&script, event_expr, true), &[count]);
    assert!(script.warnings.is_empty());

    let event_plan = payload.expression(event_expr).unwrap();
    let write = event_plan
        .accesses
        .iter()
        .find(|access| access.kind == RustAccessKind::CompoundWrite)
        .unwrap();
    assert_eq!(write.symbol, count);
    assert_eq!(write.operator.as_deref(), Some("+="));
    assert_eq!(
        &event_plan.source[write.span.start..write.span.end],
        "count"
    );

    if let RustInstanceItemPlan::State(state) = &payload.instance_items[1] {
        assert_eq!(state.initial.reads, vec![initial]);
    } else {
        panic!("expected state plan");
    }
    if let RustInstanceItemPlan::Derived(derived) = &payload.instance_items[2] {
        assert_eq!(derived.expression.reads, vec![count]);
    } else {
        panic!("expected derived plan");
    }
}

#[test]
fn props_defaults_effects_imports_and_components_are_preserved() {
    let module = "use crate::Child;\npub const LIMIT: i32 = 3;\n";
    let source = format!(
        r#"<script module lang="rs">{module}</script>
<script lang="rs">
use crate::TodoList;
props! {{ label: String = "Todos".to_string(), limit: i32 = LIMIT }}
let mut draft = state!(String::new());
let remaining = derived!(label.len() + limit);
effect! {{ log(&label, remaining); }}
fn helper(value: i32) -> i32 {{ value + 1 }}
</script>
<Child />
<TodoList {{label}} />
"#
    );
    let (_parsed, script, payload) = analyze(&source);
    assert_eq!(payload.module_source, module);
    assert_eq!(payload.module_items.len(), 2);
    assert_eq!(payload.imports.len(), 2);
    assert_eq!(payload.imports[0].path, "crate::Child");
    assert_eq!(payload.components.len(), 2);
    assert_eq!(
        payload.components[0].import_path.as_deref(),
        Some("crate::Child")
    );
    assert_eq!(
        payload.components[1].import_path.as_deref(),
        Some("crate::TodoList")
    );

    let label = symbol(&script, "label");
    let remaining = symbol(&script, "remaining");
    assert!(matches!(
        payload.instance_items[0],
        RustInstanceItemPlan::Raw(_)
    ));
    assert!(matches!(
        payload.instance_items[1],
        RustInstanceItemPlan::Props { .. }
    ));
    assert!(matches!(
        payload.instance_items[4],
        RustInstanceItemPlan::Effect(_)
    ));
    assert!(matches!(
        payload.instance_items[5],
        RustInstanceItemPlan::Raw(_)
    ));
    if let RustInstanceItemPlan::Effect(effect) = &payload.instance_items[4] {
        assert!(effect.body.reads.contains(&label));
        assert!(effect.body.reads.contains(&remaining));
    }
    if let RustInstanceItemPlan::Derived(derived) = &payload.instance_items[3] {
        assert!(derived.expression.reads.contains(&label));
        assert!(derived.expression.reads.contains(&symbol(&script, "limit")));
    }
}

#[test]
fn lexical_scopes_and_shadowing_are_respected() {
    let source = r#"
<script lang="rs">
let mut count = state!(0);
{
    let count = 10;
    count += 1;
}
let closure = |count: i32| count += 1;
let captured = closure(count);
</script>
<button onclick={|| count += 1}>{count}</button>
"#;
    let (parsed, script, payload) = analyze(source);
    let count = symbol(&script, "count");
    assert_eq!(deps(&script, expr(&parsed, "count"), false), &[count]);
    assert_eq!(
        deps(&script, expr(&parsed, "|| count += 1"), true),
        &[count]
    );
    assert!(script.warnings.is_empty(), "{:?}", script.warnings);
    assert!(payload.scopes.iter().any(|scope| {
        scope
            .bindings
            .iter()
            .any(|binding| binding.name == "count" && binding.symbol == Some(count))
    }));
}

#[test]
fn later_ordinary_binding_shadows_state_in_template() {
    let source = r#"<script lang="rs">let mut count = state!(0); let count = 5;</script>{count}"#;
    let (parsed, script, _) = analyze(source);
    assert_eq!(script.reactive_symbols.len(), 1);
    assert!(deps(&script, expr(&parsed, "count"), false).is_empty());
}

#[test]
fn immutable_state_and_derived_writes_emit_diagnostics() {
    let source = r#"<script lang="rs">
let count = state!(0);
let fixed = derived!(count + 1);
effect! { count += 1; fixed = 3; }
</script>
{count = 2}
<button onclick={|| count += 1}></button>
"#;
    let (parsed, script, _) = analyze(source);
    let count = symbol(&script, "count");
    let _fixed = symbol(&script, "fixed");
    assert_eq!(deps(&script, expr(&parsed, "count = 2"), true), &[count]);
    assert_eq!(
        deps(&script, expr(&parsed, "|| count += 1"), true),
        &[count]
    );
    assert!(script.warnings.iter().any(|warning| {
        warning.code.as_deref() == Some("immutable_reactive_write")
            && warning.message.contains("count")
    }));
    assert!(
        script
            .warnings
            .iter()
            .any(|warning| warning.message.contains("fixed"))
    );
}

#[test]
fn raw_strings_lifetimes_chars_and_nested_comments_parse() {
    let source = r#####"<script lang="rs">
let mut count = state!(0);
const TEXT: &'static str = r###" } /* not a comment */ "###;
const BYTES: &[u8] = b"}";
fn borrow<'a>(value: &'a str) -> &'a str { value }
</script>
{r###"}"###}
{'}'}
{|value: &'static str| value.len()}
{count /* outer /* } */ still */ + 1}
"#####;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(parsed.exprs.expressions.len(), 4);
    assert_eq!(payload.module_items.len(), 0);
    assert!(payload.instance_items.iter().any(|item| {
        matches!(item, RustInstanceItemPlan::Raw(raw) if raw.source.contains("const TEXT"))
    }));
    assert_eq!(
        deps(
            &script,
            expr(&parsed, "count /* outer /* } */ still */ + 1"),
            false
        ),
        &[symbol(&script, "count")]
    );
    assert!(deps(&script, expr(&parsed, "r###\"}\"###"), false).is_empty());
}

#[test]
fn each_tuple_key_uses_raw_item_plan_and_body_uses_signals() {
    let source = r#"<script lang="rs">
let mut rows = state!(Vec::<(i32, String)>::new());
</script>
{#each rows as item, index (item.0)}{item.0}:{index}{/each}
"#;
    let (parsed, script, payload) = analyze(source);
    let each = &payload.each_bindings[0];
    assert_eq!(each.item_pattern, "item");
    assert_eq!(each.index_binding.as_deref(), Some("index"));
    assert_eq!(each.bindings.len(), 2);
    assert_eq!(each.bindings[0].symbol, Some(each.item_signal));
    assert_eq!(each.bindings[1].symbol, Some(each.index_signal.unwrap()));

    let iterable = expr(&parsed, "rows");
    let item_field = expr(&parsed, "item.0");
    let index = expr(&parsed, "index");
    let key = each.key.unwrap();
    assert_eq!(deps(&script, iterable, false), &[symbol(&script, "rows")]);
    assert_eq!(deps(&script, item_field, false), &[each.item_signal]);
    assert_eq!(deps(&script, index, false), &[each.index_signal.unwrap()]);
    assert_eq!(deps(&script, key, false), &[each.item_signal]);

    let key_plan = each.key_plan.as_ref().unwrap();
    assert_eq!(key_plan.source, "item.0");
    assert_eq!(key_plan.item_accesses.len(), 1);
    assert_eq!(key_plan.item_accesses[0].symbol, each.item_signal);
    assert_eq!(key_plan.item_accesses[0].field_path, vec!["#0"]);
    assert_eq!(
        &key_plan.source[key_plan.item_accesses[0].target_span.start
            ..key_plan.item_accesses[0].target_span.end],
        "item.0"
    );

    let body_plan = payload.expression(item_field).unwrap();
    assert_eq!(body_plan.accesses[0].kind, RustAccessKind::Read);
    assert_eq!(
        &body_plan.source
            [body_plan.accesses[0].target_span.start..body_plan.accesses[0].target_span.end],
        "item.0"
    );
}

#[test]
fn unkeyed_each_index_alias_is_a_signal_read() {
    let source = r#"<script lang="rs">let todos = Vec::<String>::new();</script>{#each todos as todo, i}{i}:{todo}{/each}"#;
    let (parsed, script, payload) = analyze(source);
    let each = &payload.each_bindings[0];
    assert!(each.key.is_none());
    assert!(each.key_plan.is_none());
    assert_eq!(
        deps(&script, expr(&parsed, "i"), false),
        &[each.index_signal.unwrap()]
    );
    assert_eq!(
        deps(&script, expr(&parsed, "todo"), false),
        &[each.item_signal]
    );
}

#[test]
fn each_item_can_shadow_outer_state() {
    let source = r#"<script lang="rs">let mut count = state!(0); let items = vec![count];</script>{#each items as count}{count}{/each}{count}"#;
    let (parsed, script, payload) = analyze(source);
    let outer = symbol(&script, "count");
    let inner = payload.each_bindings[0].item_signal;
    assert_ne!(outer, inner);
    let inner_expr = parsed
        .exprs
        .iter()
        .find(|expression| expression.source == "count")
        .unwrap()
        .id;
    let outer_expr = parsed
        .exprs
        .iter()
        .filter(|expression| expression.source == "count")
        .nth(1)
        .unwrap()
        .id;
    assert_eq!(deps(&script, inner_expr, false), &[inner]);
    assert_eq!(deps(&script, outer_expr, false), &[outer]);
}

#[test]
fn utf8_expression_spans_and_rewrite_offsets_are_byte_based() {
    let source =
        r#"<script lang="rs">props! { label: String = "é".to_string() }</script>{ "象" + label }"#;
    let (parsed, script, payload) = analyze(source);
    let expression = expr(&parsed, r#""象" + label"#);
    let label = symbol(&script, "label");
    assert_eq!(deps(&script, expression, false), &[label]);
    let plan = payload.expression(expression).unwrap();
    let access = &plan.accesses[0];
    assert_eq!(&plan.source[access.span.start..access.span.end], "label");
    assert!(parsed.exprs.get(expression).unwrap().span.end <= source.len());
}

#[test]
fn every_expression_has_entries_and_host_data_round_trips_json() {
    let source = r#"<script lang="rs">let mut count = state!(0);</script>{42}{count}{count + 1}"#;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(script.expr_reads.len(), parsed.exprs.expressions.len());
    assert_eq!(script.expr_writes.len(), parsed.exprs.expressions.len());
    assert!(deps(&script, expr(&parsed, "42"), false).is_empty());
    assert!(deps(&script, expr(&parsed, "42"), true).is_empty());

    let json = serde_json::to_string_pretty(&payload).unwrap();
    assert!(json.contains(&format!(
        "\"version\": {}",
        crate::RUST_SCRIPT_PAYLOAD_VERSION
    )));
    assert!(!json.contains("ExprPath"));
    let decoded: RustScriptPayload = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, payload);
    assert_eq!(
        RustFrontend::decode_host_data(&script.host_data).unwrap(),
        payload
    );

    let mut wrong_version = payload.clone();
    wrong_version.version += 1;
    let bytes = serde_json::to_vec(&wrong_version).unwrap();
    assert!(RustScriptPayload::from_bytes(&bytes).is_err());
}

#[test]
fn rust_fixtures_use_raw_keys_and_unkeyed_index_signals() {
    let keyed = include_str!("../../../tests/rust/KeyedList.svelte");
    let (parsed, script, payload) = analyze(keyed);
    let each = &payload.each_bindings[0];
    let key = each.key.unwrap();
    assert_eq!(deps(&script, key, false), &[each.item_signal]);
    assert_eq!(each.key_plan.as_ref().unwrap().source, "item.0");
    assert_eq!(
        deps(&script, expr(&parsed, "index"), false),
        &[each.index_signal.unwrap()]
    );

    let todo = include_str!("../../../tests/rust/TodoList.svelte");
    let (parsed, script, payload) = analyze(todo);
    let each = &payload.each_bindings[0];
    assert!(each.key_plan.is_none());
    assert_eq!(
        deps(&script, expr(&parsed, "index"), false),
        &[each.index_signal.unwrap()]
    );
    let effect = payload
        .instance_items
        .iter()
        .find_map(|item| match item {
            RustInstanceItemPlan::Effect(effect) => Some(effect),
            _ => None,
        })
        .unwrap();
    assert!(effect.body.reads.contains(&symbol(&script, "item_count")));
    assert_eq!(
        deps(&script, expr(&parsed, "item_count > 0"), false),
        &[symbol(&script, "item_count")]
    );
    assert_eq!(
        deps(
            &script,
            expr(
                &parsed,
                "|| items.update(|items| items.push(\"new item\".into()))"
            ),
            true
        ),
        &[symbol(&script, "items")]
    );
}

#[test]
fn rust_lexer_hints_and_frontend_identity_are_public() {
    let frontend = RustFrontend::default();
    assert_eq!(frontend.lang_id(), "rs");
    assert_eq!(frontend.spec(), &rust_lexer_spec());
    assert!(frontend.spec().supports_rust_raw_strings);
    assert!(frontend.lexer_spec().is_none());
}

#[test]
fn non_reactive_expression_contexts_are_retained() {
    let source = r#"<script lang="rs">let value = 1;</script><div title={value} {...value} bind:value={value}></div>"#;
    let (parsed, _, payload) = analyze(source);
    assert!(
        parsed
            .exprs
            .iter()
            .any(|expression| expression.context == ExprContext::Attribute)
    );
    assert!(
        payload
            .expressions
            .iter()
            .all(|plan| plan.reads.is_empty() && plan.writes.is_empty())
    );
}
