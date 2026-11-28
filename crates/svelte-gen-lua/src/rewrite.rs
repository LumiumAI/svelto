use std::collections::{BTreeMap, HashMap, HashSet};

use svelte_ast::{CompileError, SymbolId};
use svelte_lang_lua::{
    LuaAccessKind, LuaAccessPlan, LuaExpressionPlan, LuaKeyAccessPlan, LuaKeyExpressionPlan,
    LuaTemplateExprPlan,
};

pub(crate) fn rewrite_expression(
    source: &str,
    plan: &LuaExpressionPlan,
    names: &std::collections::HashMap<SymbolId, String>,
    plain_names: Option<&HashMap<SymbolId, String>>,
) -> Result<String, CompileError> {
    rewrite_accesses(source, &plan.accesses, names, plain_names, &[])
}

pub(crate) fn rewrite_template_expression(
    plan: &LuaTemplateExprPlan,
    names: &std::collections::HashMap<SymbolId, String>,
    plain_names: Option<&HashMap<SymbolId, String>>,
) -> Result<String, CompileError> {
    rewrite_expression(&plan.source, &plan.expression, names, plain_names)
}

pub(crate) fn rewrite_key_expression(
    key: &LuaKeyExpressionPlan,
    expression: &LuaTemplateExprPlan,
    names: &std::collections::HashMap<SymbolId, String>,
    plain_names: Option<&HashMap<SymbolId, String>>,
) -> Result<String, CompileError> {
    let outer_reads: HashSet<_> = key.outer_reads.iter().copied().collect();
    let outer: Vec<_> = expression
        .expression
        .accesses
        .iter()
        .filter(|access| outer_reads.contains(&access.symbol))
        .cloned()
        .collect();
    rewrite_accesses(&key.source, &outer, names, plain_names, &key.item_accesses)
}

fn rewrite_accesses(
    source: &str,
    accesses: &[LuaAccessPlan],
    names: &std::collections::HashMap<SymbolId, String>,
    plain_names: Option<&HashMap<SymbolId, String>>,
    raw_accesses: &[LuaKeyAccessPlan],
) -> Result<String, CompileError> {
    let mut replacements = BTreeMap::<usize, (usize, String)>::new();
    let mut method_roots = HashSet::new();

    for access in accesses {
        validate_span(source, access.span, "access")?;
        validate_span(source, access.target_span, "access target")?;
        if access.target_span.start > access.span.start || access.target_span.end < access.span.end
        {
            return Err(error(
                "lua_payload_invalid",
                "an access target span must contain its root identifier span",
            ));
        }
        let Some(symbol) = names.get(&access.symbol) else {
            return Err(error(
                "lua_payload_invalid",
                format!("access references unknown symbol {}", access.symbol.0),
            ));
        };
        if &source[access.span.start..access.span.end] != symbol {
            return Err(error(
                "lua_payload_invalid",
                format!("access span for symbol `{symbol}` does not contain that identifier"),
            ));
        }
        if access.kind == LuaAccessKind::SignalMethod
            || access.operator.as_deref() == Some("get")
            || source[access.span.end..].trim_start().starts_with(':')
        {
            method_roots.insert(access.span.start);
            continue;
        }
        if matches!(
            access.kind,
            LuaAccessKind::Write | LuaAccessKind::CompoundWrite
        ) {
            return Err(error(
                "lua_unsupported_reactive_write",
                "Lua reactive writes must use :set() or :update(); direct assignment is rebinding",
            ));
        }
        let replacement = if let Some(root) = plain_names
            .as_ref()
            .and_then(|plain| plain.get(&access.symbol))
        {
            root.clone()
        } else {
            format!("{symbol}:get()")
        };
        insert_replacement(
            &mut replacements,
            access.span.start,
            access.span.end,
            replacement,
        )?;
    }

    for access in raw_accesses {
        validate_span(source, access.span, "raw item access")?;
        validate_span(source, access.target_span, "raw item access target")?;
        if access.target_span.start > access.span.start || access.target_span.end < access.span.end
        {
            return Err(error(
                "lua_payload_invalid",
                "a raw item access target span must contain its root identifier span",
            ));
        }
        let Some(symbol) = names.get(&access.symbol) else {
            return Err(error(
                "lua_payload_invalid",
                "raw item access has an unknown symbol",
            ));
        };
        if &source[access.span.start..access.span.end] != symbol {
            return Err(error(
                "lua_payload_invalid",
                format!(
                    "raw item access span for symbol `{symbol}` does not contain that identifier"
                ),
            ));
        }
        insert_replacement(
            &mut replacements,
            access.span.start,
            access.span.end,
            "__svelto_raw_item".to_owned(),
        )?;
    }

    for start in method_roots {
        replacements.remove(&start);
    }

    let mut output = source.to_owned();
    let mut previous_start = source.len();
    for (start, (end, replacement)) in replacements.into_iter().rev() {
        if end > previous_start {
            return Err(error(
                "lua_payload_invalid",
                "reactive access spans overlap",
            ));
        }
        output.replace_range(start..end, &replacement);
        previous_start = start;
    }
    Ok(output)
}

fn insert_replacement(
    replacements: &mut BTreeMap<usize, (usize, String)>,
    start: usize,
    end: usize,
    replacement: String,
) -> Result<(), CompileError> {
    if let Some((previous_end, previous)) = replacements.get(&start) {
        if (*previous_end, previous.as_str()) != (end, replacement.as_str()) {
            return Err(error(
                "lua_payload_invalid",
                "conflicting rewrites start at the same source offset",
            ));
        }
        return Ok(());
    }
    replacements.insert(start, (end, replacement));
    Ok(())
}

fn validate_span(source: &str, span: svelte_ast::Span, label: &str) -> Result<(), CompileError> {
    if span.start > span.end
        || span.end > source.len()
        || !source.is_char_boundary(span.start)
        || !source.is_char_boundary(span.end)
    {
        return Err(error(
            "lua_payload_invalid",
            format!("{label} span is outside the expression or splits UTF-8"),
        ));
    }
    Ok(())
}

fn error(code: &str, message: impl Into<String>) -> CompileError {
    CompileError::new(message).with_code(code)
}
