use svelte_ast::{ExprId, LanguageFrontend, ParseError, ReactiveKind, ScriptInfo, Span, SymbolId};
use svelte_parser::{ParsedComponent, parse, parse_named};

use crate::{
    LuaAccessKind, LuaEachBindingPlan, LuaFrontend, LuaInstanceItemPlan, LuaItemKind,
    LuaKeyExpressionPlan, LuaScriptPayload,
};

fn analyze(source: &str) -> (ParsedComponent, ScriptInfo, LuaScriptPayload) {
    let frontend = LuaFrontend;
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
    let payload = LuaScriptPayload::from_script_info(&script).unwrap_or_else(|error| {
        panic!(
            "payload decode failed: {error}; json={}",
            String::from_utf8_lossy(&script.host_data)
        )
    });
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

fn expression(parsed: &ParsedComponent, source: &str) -> ExprId {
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

fn each(payload: &LuaScriptPayload, iterable: ExprId) -> &LuaEachBindingPlan {
    payload
        .each_bindings
        .iter()
        .find(|each| each.iterable == iterable)
        .unwrap()
}

fn rewrite_reads(
    source: &str,
    plan: &crate::LuaExpressionPlan,
    names: &std::collections::HashMap<SymbolId, String>,
) -> String {
    let mut output = source.to_owned();
    let mut replacements: Vec<_> = plan
        .accesses
        .iter()
        .filter(|access| access.kind == LuaAccessKind::Read)
        .map(|access| {
            (
                access.span.start,
                access.span.end,
                format!("{}:get()", names[&access.symbol]),
            )
        })
        .collect();
    replacements.sort_by_key(|(start, _, _)| *start);
    for (start, end, replacement) in replacements.into_iter().rev() {
        output.replace_range(start..end, &replacement);
    }
    output
}

#[test]
fn counter_script_has_complete_ordered_plans_and_method_analysis() {
    let source = r#"<script lang="lua">
_props({ initial = 0, enabled = false, note = nil })
local count = _state(initial)
local doubled = _derived(function() return count:get() * 2 end)
_effect(function() print(doubled:get()) end)
</script>
<button onclick={function() count:update(function(value) return value + 1 end) end}>
  {count:get()} x 2 = {doubled:get()} / {(count):get()}
</button>"#;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(script.lang_id, "lua");
    assert_eq!(payload.props.len(), 3);
    assert_eq!(payload.props[0].default.as_ref().unwrap().source, "0");
    assert_eq!(payload.props[1].default.as_ref().unwrap().source, "false");
    assert_eq!(payload.props[2].default.as_ref().unwrap().source, "nil");
    assert!(payload.props.iter().all(|prop| prop.type_name == "any"));

    let count = symbol(&script, "count");
    let doubled = symbol(&script, "doubled");
    assert_eq!(
        script
            .reactive_symbols
            .iter()
            .find(|symbol| symbol.id == count)
            .unwrap()
            .kind,
        ReactiveKind::Signal
    );
    assert_eq!(
        script
            .reactive_symbols
            .iter()
            .find(|symbol| symbol.id == doubled)
            .unwrap()
            .kind,
        ReactiveKind::Derived
    );
    assert!(matches!(
        payload.instance_items[0],
        LuaInstanceItemPlan::Props { .. }
    ));
    assert!(matches!(
        payload.instance_items[1],
        LuaInstanceItemPlan::State(_)
    ));
    assert!(matches!(
        payload.instance_items[2],
        LuaInstanceItemPlan::Derived(_)
    ));
    assert!(matches!(
        payload.instance_items[3],
        LuaInstanceItemPlan::Effect(_)
    ));
    if let LuaInstanceItemPlan::Derived(derived) = &payload.instance_items[2] {
        assert_eq!(derived.expression.source, "count:get() * 2");
        assert_eq!(derived.expression.reads, vec![count]);
    }
    if let LuaInstanceItemPlan::Effect(effect) = &payload.instance_items[3] {
        assert_eq!(effect.body.reads, vec![doubled]);
    }

    let event = expression(
        &parsed,
        "function() count:update(function(value) return value + 1 end) end",
    );
    assert!(deps(&script, event, false).is_empty());
    assert_eq!(deps(&script, event, true), &[count]);
    let event_plan = payload.expression(event).unwrap();
    let method = event_plan
        .accesses
        .iter()
        .find(|access| access.kind == LuaAccessKind::SignalMethod)
        .unwrap();
    assert_eq!(method.symbol, count);
    assert_eq!(method.operator.as_deref(), Some("update"));
    assert_eq!(
        &event_plan.source[method.span.start..method.span.end],
        "count"
    );
    let parenthesized = payload
        .expression(expression(&parsed, "(count):get()"))
        .unwrap();
    assert_eq!(parenthesized.reads, vec![count]);
    assert_eq!(parenthesized.accesses[0].kind, LuaAccessKind::SignalMethod);
    assert_eq!(parenthesized.accesses[0].operator.as_deref(), Some("get"));
    assert_eq!(script.expr_reads.len(), parsed.exprs.expressions.len());
    assert_eq!(script.expr_writes.len(), parsed.exprs.expressions.len());
}

#[test]
fn todo_list_preserves_require_components_and_ordinary_lua() {
    let source = r#"<script module lang="lua">
local Child = require("components.Child")
local LIMIT = 3
</script>
<script lang="lua">
local Todo = require("components.Todo")
_props({ title = "Todos", done = false, note = nil })
local todos = _state({})
local draft = _state("")
local remaining = _derived(function() return #todos:get() end)
local function add(text)
  todos:update(function(items)
    table.insert(items, text)
    return items
  end)
end
_on_dispose(function() print("dispose") end)
_untrack(function() return draft:get() end)
</script>
<Child />
<Todo {title} />
{#each todos:get() as todo, index (todo.id)}
  {index}: {todo.text}
{/each}"#;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(payload.module_items.len(), 2);
    assert_eq!(payload.module_items[0].kind, LuaItemKind::Require);
    assert_eq!(payload.module_items[0].name.as_deref(), Some("Child"));
    assert_eq!(
        payload.components[0].require_path.as_deref(),
        Some("components.Child")
    );
    assert_eq!(
        payload.components[1].require_path.as_deref(),
        Some("components.Todo")
    );
    assert!(payload.instance_items.iter().any(
        |item| matches!(item, LuaInstanceItemPlan::Raw(raw) if raw.kind == LuaItemKind::Require)
    ));
    assert_eq!(
        symbol(&script, "remaining"),
        script
            .reactive_symbols
            .iter()
            .find(|symbol| symbol.name == "remaining")
            .unwrap()
            .id
    );
    let iterable = expression(&parsed, "todos:get()");
    assert_eq!(deps(&script, iterable, false), &[symbol(&script, "todos")]);
    let each = each(&payload, iterable);
    assert_eq!(each.index_base, 0);
    assert_eq!(each.item_pattern, "todo");
    assert_eq!(each.index_binding.as_deref(), Some("index"));
    assert_eq!(each.bindings.len(), 2);
}

#[test]
fn lexical_shadowing_and_closures_resolve_the_correct_symbol() {
    let source = r#"<script lang="lua">
local count = _state(0)
do
  local count = 10
  count = count + 1
end
local callback = function(count)
  count = count + 1
  return count
end
local captured = function()
  return count
end
local shadowed = _derived(function(count)
  return count + 1
end)
</script>
<button onclick={function() return count end}>{count}</button>"#;
    let (parsed, script, payload) = analyze(source);
    let count = symbol(&script, "count");
    assert_eq!(deps(&script, expression(&parsed, "count"), false), &[count]);
    assert_eq!(
        deps(
            &script,
            expression(&parsed, "function() return count end"),
            false
        ),
        &[count]
    );
    assert!(script.warnings.is_empty(), "{:?}", script.warnings);
    assert_eq!(
        payload
            .expression(expression(&parsed, "count"))
            .unwrap()
            .reads,
        vec![count]
    );
    if let LuaInstanceItemPlan::Derived(derived) = payload
        .instance_items
        .iter()
        .find(|item| matches!(item, LuaInstanceItemPlan::Derived(_)))
        .unwrap()
    {
        assert_eq!(derived.name, "shadowed");
        assert!(derived.expression.reads.is_empty());
    }

    let source = r#"<script lang="lua">local count = _state(0); local count = 5</script>{count}"#;
    let (parsed, script, _) = analyze(source);
    assert_eq!(script.reactive_symbols.len(), 1);
    assert!(deps(&script, expression(&parsed, "count"), false).is_empty());
}

#[test]
fn each_item_index_and_raw_key_rewrites_are_distinct() {
    let source = r#"<script lang="lua">
_props({ prefix = "" })
local todos = _state({})
</script>
{#each todos:get() as todo, index (todo.id .. prefix)}
  <button onclick={function() return todo.text end}>{index}: {todo.text}</button>
{/each}"#;
    let (parsed, script, payload) = analyze(source);
    let todos = symbol(&script, "todos");
    let prefix = symbol(&script, "prefix");
    let iterable = expression(&parsed, "todos:get()");
    let each = each(&payload, iterable);
    let item = each.item_signal;
    let index = each.index_signal.unwrap();
    assert_eq!(deps(&script, expression(&parsed, "index"), false), &[index]);
    assert_eq!(
        deps(&script, expression(&parsed, "todo.text"), false),
        &[item]
    );
    assert_eq!(
        deps(&script, expression(&parsed, "todo.id .. prefix"), false),
        &[prefix, item]
    );

    let mut names = std::collections::HashMap::new();
    for symbol in &script.reactive_symbols {
        names.insert(symbol.id, symbol.name.clone());
    }
    let item_plan = payload
        .expression(expression(&parsed, "todo.text"))
        .unwrap();
    assert_eq!(
        rewrite_reads(&item_plan.source, &item_plan.expression, &names),
        "todo:get().text"
    );
    let index_plan = payload.expression(expression(&parsed, "index")).unwrap();
    assert_eq!(
        rewrite_reads(&index_plan.source, &index_plan.expression, &names),
        "index:get()"
    );

    let key: &LuaKeyExpressionPlan = each.key_plan.as_ref().unwrap();
    assert_eq!(key.outer_reads, vec![prefix]);
    assert_eq!(key.item_accesses.len(), 1);
    let access = &key.item_accesses[0];
    assert_eq!(access.symbol, item);
    assert_eq!(&key.source[access.span.start..access.span.end], "todo");
    assert_eq!(
        &key.source[access.target_span.start..access.target_span.end],
        "todo.id"
    );
    assert_eq!(deps(&script, iterable, false), &[todos]);
}

#[test]
fn nested_each_scopes_and_fallbacks_use_their_outer_scope() {
    let source = r#"<script lang="lua">local groups = _state({})</script>
{#each groups:get() as group, group_index (group.id)}
  {#each group.items as item, item_index (item.id)}
    {group_index}:{item_index}:{item.name}
  {/each}
{/each}"#;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(payload.each_bindings.len(), 2);
    let inner_iterable = expression(&parsed, "group.items");
    let inner = each(&payload, inner_iterable);
    assert_eq!(inner.item_pattern, "item");
    assert_eq!(
        deps(&script, inner_iterable, false),
        &[symbol(&script, "group")]
    );
    assert_eq!(
        deps(&script, expression(&parsed, "group_index"), false),
        &[symbol(&script, "group_index")]
    );
    assert_eq!(
        deps(&script, expression(&parsed, "item_index"), false),
        &[symbol(&script, "item_index")]
    );
    assert_eq!(
        deps(&script, expression(&parsed, "item.name"), false),
        &[symbol(&script, "item")]
    );
}

#[test]
fn invalid_each_headers_are_rejected_without_mutating_the_table() {
    let frontend = LuaFrontend;
    for header in [
        "items as item, (a, b)",
        "items as { id, text }",
        "items as item, index ()",
        "items as item, index (item.id",
        "items as end",
        "items as item, index, extra",
        "items as item, item",
        "items as _state",
        "items as item, __svelto_index",
    ] {
        let mut table = svelte_ast::ExprTable::default();
        let error = frontend
            .parse_each_header(header, Span::new(0, header.len()), &mut table)
            .unwrap_err();
        assert_eq!(
            error.diagnostics[0].code.as_deref(),
            Some("invalid_each_header")
        );
        assert!(table.expressions.is_empty());
    }
    let source = "{#each items as item, (a, b)}{item}{/each}";
    assert!(parse(source, &frontend).is_err());
}

#[test]
fn reserved_builtins_cannot_be_shadowed_or_rebound() {
    for source in [
        "<script lang=\"lua\">local _state = 1</script>",
        "<script lang=\"lua\">local function _derived() end</script>",
        "<script lang=\"lua\">local f = function(_props) return _props end</script>",
        "<script lang=\"lua\">_effect = function() end</script>",
        "<script lang=\"lua\">local __svelto_item = 1</script>",
    ] {
        let parsed = parse_named(source, "Reserved.svelte", &LuaFrontend).unwrap();
        let error = LuaFrontend
            .analyze_source(
                source,
                "Reserved.svelte",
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
            .unwrap_err();
        assert!(
            error
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code.as_deref() == Some("lua_reserved_builtin")),
            "{error:?}"
        );
    }
}

#[test]
fn host_data_round_trip_is_versioned_and_contains_no_full_moon_ast() {
    let (_, script, payload) =
        analyze(r#"<script lang="lua">local count = _state(0)</script>{count}"#);
    let bytes = LuaScriptPayload::to_bytes(&payload).unwrap();
    assert_eq!(bytes, script.host_data);
    assert_eq!(LuaScriptPayload::from_bytes(&bytes).unwrap(), payload);
    let json = String::from_utf8(bytes).unwrap();
    assert!(json.contains("\"version\":1"));
    assert!(!json.contains("full_moon"));
    let value = serde_json::to_value(&payload).unwrap();
    assert_eq!(value["instance_items"][0]["state"]["name"], "count");
    assert_eq!(
        value["instance_items"][0]["state"]["initial"]["source"],
        "0"
    );
    let mut unknown = serde_json::to_value(&payload).unwrap();
    unknown["version"] = serde_json::json!(2);
    assert!(LuaScriptPayload::from_bytes(&serde_json::to_vec(&unknown).unwrap()).is_err());
}

#[test]
fn long_lua_syntax_and_utf8_offsets_work_in_scripts_and_templates() {
    let source = r#"<script lang="lua">
--[==[ ignored } and " quotes ]==]
local text = [=[héllo } 世界]=]
local count = _state(0)
</script>
{text .. [==[ } ]==]}
{count}"#;
    let (parsed, script, payload) = analyze(source);
    assert_eq!(
        deps(&script, expression(&parsed, "count"), false),
        &[symbol(&script, "count")]
    );
    let text = payload
        .expression(expression(&parsed, "text .. [==[ } ]==]"))
        .unwrap();
    assert!(text.reads.is_empty());
    assert!(source.is_char_boundary(text.span.start));
    assert!(source.is_char_boundary(text.span.end));
    let scanned = "{ [=[é } 世界]=] }";
    assert_eq!(
        LuaFrontend.scan_balanced_expr(scanned, 1).unwrap(),
        scanned.rfind('}').unwrap()
    );
}

#[test]
fn plain_analyze_uses_script_relative_spans_and_empty_expression_entries() {
    let frontend = LuaFrontend;
    let mut exprs = svelte_ast::ExprTable::default();
    let id = exprs.alloc(Span::new(0, 5), "count", svelte_ast::ExprContext::Text);
    let script = frontend
        .analyze(None, Some("local count = _state(0)"), &exprs)
        .unwrap();
    assert_eq!(deps(&script, id, false), &[symbol(&script, "count")]);
    assert_eq!(
        script.expr_reads,
        vec![(id, vec![symbol(&script, "count")])]
    );
    assert_eq!(script.expr_writes, vec![(id, vec![])]);
    let payload = LuaScriptPayload::from_script_info(&script).unwrap();
    assert_eq!(payload.expressions.len(), 1);
}

#[test]
fn frontend_is_default_clone_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<LuaFrontend>();
    let frontend = LuaFrontend;
    let cloned = frontend.clone();
    assert_eq!(frontend.lang_id(), "lua");
    assert_eq!(cloned.lang_id(), "lua");
    assert!(frontend.lexer_spec().is_none());
}

#[test]
fn invalid_lua_scripts_and_template_expressions_have_coded_diagnostics() {
    let frontend = LuaFrontend;
    let error = frontend
        .analyze(
            None,
            Some("local count = _state("),
            &svelte_ast::ExprTable::default(),
        )
        .unwrap_err();
    assert!(
        error
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_deref() == Some("lua_syntax"))
    );

    let source = "<script lang=\"lua\">local count = _state(0)</script>{count +}";
    let parsed = parse(source, &frontend).unwrap();
    let error = frontend
        .analyze_source(
            source,
            "Invalid.svelte",
            None,
            parsed
                .ast
                .instance_script
                .as_ref()
                .map(|block| block.content.as_str()),
            &parsed.exprs,
        )
        .unwrap_err();
    assert!(
        error
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_deref() == Some("lua_syntax"))
    );
}

#[test]
fn scanner_reports_invalid_utf8_start_and_mismatched_delimiters() {
    let source = "{é }";
    let split = 2;
    let error: ParseError = LuaFrontend.scan_balanced_expr(source, split).unwrap_err();
    assert_eq!(
        error.diagnostics[0].code.as_deref(),
        Some("invalid_expression_start")
    );
    let error = LuaFrontend.scan_balanced_expr("{ (x] }", 1).unwrap_err();
    assert_eq!(
        error.diagnostics[0].code.as_deref(),
        Some("mismatched_delimiter")
    );
}
