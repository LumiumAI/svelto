use std::collections::{HashMap, HashSet};

use svelte_ast::{
    BindingIr, CodeGenerator, CompileError, ComponentIr, DomNodeIr, EmitOptions, EventIr, ExprId,
    ExprTable, FragmentIr, GeneratedFile, GeneratedOutput, NodeId, PropValueIr, ReactiveKind,
    RegionIr, RenderMode, ScriptInfo, SymbolId,
};
use svelte_lang_lua::{
    LUA_SCRIPT_PAYLOAD_VERSION, LuaComponentPlan, LuaEachBindingPlan, LuaInstanceItemPlan,
    LuaItemKind, LuaItemPlan, LuaScriptPayload, LuaStatePlan, LuaTemplateExprPlan,
};

use crate::rewrite::{rewrite_expression, rewrite_key_expression, rewrite_template_expression};

/// Client-side Lua 5.4 code generator for the native Lua frontend.
#[derive(Clone, Debug)]
pub struct LuaGenerator {
    supported_frontends: Vec<String>,
}

impl Default for LuaGenerator {
    fn default() -> Self {
        Self {
            supported_frontends: vec!["lua".to_owned()],
        }
    }
}

impl CodeGenerator for LuaGenerator {
    fn target_id(&self) -> &str {
        "lua"
    }

    fn supported_frontends(&self) -> &[String] {
        &self.supported_frontends
    }

    fn generate(
        &self,
        _ir: &ComponentIr,
        _script: &ScriptInfo,
        _options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        Err(error(
            "lua_expression_table_required",
            "the Lua generator requires CodeGenerator::generate_with_exprs and its ExprTable",
        ))
    }

    fn generate_with_exprs(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        exprs: &ExprTable,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        Generator::new(ir, script, exprs, options)?.generate()
    }
}

struct Generator<'a> {
    ir: &'a ComponentIr,
    script: &'a ScriptInfo,
    exprs: &'a ExprTable,
    options: &'a EmitOptions,
    payload: LuaScriptPayload,
    names: HashMap<SymbolId, String>,
    plain_names: HashMap<SymbolId, String>,
    used_each: HashSet<usize>,
}

impl<'a> Generator<'a> {
    fn new(
        ir: &'a ComponentIr,
        script: &'a ScriptInfo,
        exprs: &'a ExprTable,
        options: &'a EmitOptions,
    ) -> Result<Self, CompileError> {
        validate_options(options)?;
        exprs.validate().map_err(|error| {
            CompileError::new(format!("invalid expression table: {error}"))
                .with_code("lua_expression_table_invalid")
        })?;
        if script.lang_id != "lua" {
            return Err(error(
                "lua_frontend_language",
                format!(
                    "the Lua generator requires frontend language `lua`, got `{}`",
                    script.lang_id
                ),
            ));
        }
        script.validate(exprs).map_err(|error| {
            CompileError::new(format!("invalid Lua script analysis: {error}"))
                .with_code("lua_script_invalid")
        })?;

        let payload: LuaScriptPayload =
            serde_json::from_slice(&script.host_data).map_err(|error| {
                CompileError::new(format!("invalid LuaScriptPayload: {error}"))
                    .with_code("lua_payload_invalid")
            })?;
        if payload.version != LUA_SCRIPT_PAYLOAD_VERSION {
            return Err(error(
                "lua_payload_version",
                format!(
                    "unsupported LuaScriptPayload version {}; expected {LUA_SCRIPT_PAYLOAD_VERSION}",
                    payload.version
                ),
            ));
        }

        let mut names = HashMap::new();
        for symbol in &script.reactive_symbols {
            validate_binding_name(&symbol.name)?;
            names.insert(symbol.id, symbol.name.clone());
        }

        let mut generator = Self {
            ir,
            script,
            exprs,
            options,
            payload,
            names,
            plain_names: HashMap::new(),
            used_each: HashSet::new(),
        };
        generator.validate_payload()?;
        Ok(generator)
    }

    fn generate(self) -> Result<GeneratedOutput, CompileError> {
        let mut emitter = Emitter::new();
        for item in &self.payload.module_items {
            emitter.line(&item.source);
        }

        let mut required = HashSet::new();
        for item in &self.payload.module_items {
            if item.kind == LuaItemKind::Require
                && let Some(name) = &item.name
            {
                required.insert(name.clone());
            }
        }
        for component in &self.payload.components {
            if required.contains(&component.name) {
                continue;
            }
            if let Some(path) = &component.require_path {
                emitter.line(&format!(
                    "local {} = require({})",
                    component.name,
                    quote(path)
                ));
                required.insert(component.name.clone());
            }
        }

        emitter.line("local M = {}");
        emitter.line("");
        emitter.line("function M.mount(svelto, parent, props)");
        emitter.indent();
        emitter.line("local scope = svelto.root_scope()");
        emitter.line("props = props or {}");
        for prop in &self.payload.props {
            if let Some(default) = &prop.default {
                let value = rewrite_expression(
                    &default.source,
                    default,
                    &self.names,
                    Some(&self.plain_names),
                )?;
                emitter.line(&format!(
                    "props.{} = svelto.default(props.{}, {value})",
                    prop.name, prop.name
                ));
            }
            emitter.line(&format!("local {} = props.{}", prop.name, prop.name));
        }
        emitter.line("local _props = function() return props end");
        emitter
            .line("local _state, _derived, _effect = svelto.state, svelto.derived, svelto.effect");
        emitter.line("local _untrack, _on_dispose = svelto.untrack, svelto.on_dispose");
        if let (Some(scope), Some(css)) = (&self.ir.scope_class, &self.ir.scoped_css) {
            emitter.line(&format!(
                "svelto.style(scope, {}, {})",
                quote(scope),
                quote(css)
            ));
        }

        for item in &self.payload.instance_items {
            match item {
                LuaInstanceItemPlan::Props { .. } => {}
                LuaInstanceItemPlan::State(state) => {
                    let initial = rewrite_expression(
                        &state.initial.source,
                        &state.initial,
                        &self.names,
                        Some(&self.plain_names),
                    )?;
                    emitter.line(&format!("local {} = _state({initial})", state.name));
                }
                LuaInstanceItemPlan::Derived(derived) => {
                    let expression = rewrite_expression(
                        &derived.expression.source,
                        &derived.expression,
                        &self.names,
                        Some(&self.plain_names),
                    )?;
                    emitter.line(&format!(
                        "local {} = _derived(function() return {expression} end)",
                        derived.name
                    ));
                }
                LuaInstanceItemPlan::Effect(effect) => {
                    let body = rewrite_expression(
                        &effect.body.source,
                        &effect.body,
                        &self.names,
                        Some(&self.plain_names),
                    )?;
                    if body
                        .trim_start()
                        .strip_prefix("function")
                        .is_some_and(|rest| rest.trim_start().starts_with('('))
                    {
                        emitter.line(&format!("_effect({body})"));
                    } else {
                        emitter.line("_effect(function()");
                        emitter.indent();
                        emitter.raw_body(&body);
                        emitter.dedent();
                        emitter.line("end)");
                    }
                }
                LuaInstanceItemPlan::Raw(raw) => {
                    emitter.raw_body(&raw.source);
                }
            }
        }

        emitter.line("local nodes = {}");
        self.fragment(&mut emitter, &self.ir.root, "parent", false)?;
        emitter.line("return svelto.component(scope, roots), roots");
        emitter.dedent();
        emitter.line("end");
        emitter.line("");
        emitter.line("return M");

        Ok(GeneratedOutput {
            files: vec![GeneratedFile {
                relative_path: format!("{}.lua", self.options.module_name),
                contents: emitter.output,
                source_map: None,
            }],
            css: self.ir.scoped_css.clone(),
        })
    }

    fn validate_payload(&mut self) -> Result<(), CompileError> {
        if self.ir.scoped_css.is_some() && self.ir.scope_class.is_none() {
            return Err(error(
                "lua_scope_css_invalid",
                "scoped CSS is present without a component scope class",
            ));
        }
        for item in &self.payload.module_items {
            validate_item(item)?;
            if let Some(name) = &item.name {
                validate_binding_name(name)?;
            }
        }

        let mut expression_indices = HashMap::new();
        for (index, plan) in self.payload.expressions.iter().enumerate() {
            if expression_indices.insert(plan.expr_id, index).is_some() {
                return Err(error(
                    "lua_payload_coverage",
                    format!(
                        "duplicate Lua expression plan for expression {}",
                        plan.expr_id.0
                    ),
                ));
            }
        }
        if self.payload.expressions.len() != self.exprs.expressions.len() {
            return Err(error(
                "lua_payload_coverage",
                format!(
                    "LuaScriptPayload has {} expression plans; expected {}",
                    self.payload.expressions.len(),
                    self.exprs.expressions.len()
                ),
            ));
        }

        let reads: HashMap<_, _> = self.script.expr_reads.iter().cloned().collect();
        let writes: HashMap<_, _> = self.script.expr_writes.iter().cloned().collect();
        for expression in &self.exprs.expressions {
            let Some(plan) = self.expression(expression.id) else {
                return Err(error(
                    "lua_payload_coverage",
                    format!(
                        "missing Lua expression plan for expression {}",
                        expression.id.0
                    ),
                ));
            };
            if plan.source != expression.source
                || plan.span != expression.span
                || plan.context != expression.context
            {
                return Err(error(
                    "lua_payload_coverage",
                    format!(
                        "Lua expression plan {} does not match the shared ExprTable",
                        expression.id.0
                    ),
                ));
            }
            if !same_symbols(
                &plan.reads,
                reads.get(&expression.id).map(Vec::as_slice).unwrap_or(&[]),
            ) || !same_symbols(
                &plan.writes,
                writes.get(&expression.id).map(Vec::as_slice).unwrap_or(&[]),
            ) {
                return Err(error(
                    "lua_payload_coverage",
                    format!(
                        "Lua expression plan {} has stale reactive analysis",
                        expression.id.0
                    ),
                ));
            }
            rewrite_template_expression(plan, &self.names, Some(&self.plain_names))?;
        }

        let mut prop_names = HashSet::new();
        let mut prop_symbols = HashSet::new();
        for prop in &self.payload.props {
            validate_binding_name(&prop.name)?;
            let earlier_props = prop_symbols.clone();
            if !prop_names.insert(prop.name.as_str()) || !prop_symbols.insert(prop.symbol) {
                return Err(error(
                    "lua_payload_invalid",
                    "duplicate Lua prop name or symbol",
                ));
            }
            self.validate_symbol(prop.symbol, &prop.name, ReactiveKind::Prop)?;
            self.plain_names.insert(prop.symbol, prop.name.clone());
            if let Some(default) = &prop.default {
                if !default.writes.is_empty()
                    || default.reads.iter().any(|symbol| {
                        !earlier_props.contains(symbol)
                            || self.symbol_kind(*symbol) != Some(ReactiveKind::Prop)
                    })
                {
                    return Err(error(
                        "lua_unsupported_reactive_prop_default",
                        "prop defaults may only read earlier component props and ordinary Lua values",
                    ));
                }
                rewrite_expression(
                    &default.source,
                    default,
                    &self.names,
                    Some(&self.plain_names),
                )?;
            }
        }

        for item in &self.payload.instance_items {
            match item {
                LuaInstanceItemPlan::Props { declarations, .. } => {
                    for declaration in declarations {
                        if !prop_names.contains(declaration.name.as_str())
                            || !prop_symbols.contains(&declaration.symbol)
                        {
                            return Err(error(
                                "lua_payload_coverage",
                                format!(
                                    "props plan declaration `{}` is missing from payload props",
                                    declaration.name
                                ),
                            ));
                        }
                    }
                }
                LuaInstanceItemPlan::State(state) => self.validate_state(state)?,
                LuaInstanceItemPlan::Derived(derived) => {
                    self.validate_symbol(derived.symbol, &derived.name, ReactiveKind::Derived)?;
                    rewrite_expression(
                        &derived.expression.source,
                        &derived.expression,
                        &self.names,
                        Some(&self.plain_names),
                    )?;
                }
                LuaInstanceItemPlan::Effect(effect) => {
                    rewrite_expression(
                        &effect.body.source,
                        &effect.body,
                        &self.names,
                        Some(&self.plain_names),
                    )?;
                }
                LuaInstanceItemPlan::Raw(raw) => {
                    validate_item(raw)?;
                    if let Some(name) = &raw.name {
                        validate_binding_name(name)?;
                    }
                }
            }
        }

        let mut components: Vec<LuaComponentPlan> = Vec::new();
        for component in &self.payload.components {
            validate_binding_name(&component.name)?;
            if let Some(existing) = components
                .iter_mut()
                .find(|plan| plan.name == component.name)
            {
                match (&existing.require_path, &component.require_path) {
                    (Some(left), Some(right)) if left != right => {
                        return Err(error(
                            "lua_payload_invalid",
                            format!("conflicting Lua component plans for `{}`", component.name),
                        ));
                    }
                    (None, Some(path)) => existing.require_path = Some(path.clone()),
                    _ => {}
                }
            } else {
                components.push(component.clone());
            }
        }
        self.payload.components = components;

        for component in &self.payload.components {
            if component.require_path.is_none()
                && !self
                    .payload
                    .module_items
                    .iter()
                    .any(|item| item.name.as_deref() == Some(component.name.as_str()))
            {
                return Err(error(
                    "lua_payload_coverage",
                    format!(
                        "component `{}` has neither a require path nor a module binding",
                        component.name
                    ),
                ));
            }
        }

        let mut seen_nodes = HashSet::new();
        self.validate_fragment(&self.ir.root, &mut seen_nodes)?;
        if self.used_each.len() != self.payload.each_bindings.len() {
            return Err(error(
                "lua_payload_coverage",
                "LuaScriptPayload contains each-binding plans that are not present in ComponentIr",
            ));
        }

        for each in &self.payload.each_bindings {
            self.validate_each_key(each)?;
        }
        Ok(())
    }

    fn validate_fragment(
        &mut self,
        fragment: &FragmentIr,
        seen: &mut HashSet<NodeId>,
    ) -> Result<(), CompileError> {
        let mut nodes = HashMap::new();
        for node in &fragment.nodes {
            let id = node_id(node);
            if !seen.insert(id) {
                return Err(error(
                    "lua_ir_invalid",
                    format!("duplicate node id {} in ComponentIr", id.0),
                ));
            }
            nodes.insert(id, node);
        }

        let mut parents = HashMap::new();
        for node in &fragment.nodes {
            if let DomNodeIr::Element { children, .. } = node {
                for child_id in children {
                    if !nodes.contains_key(child_id) {
                        return Err(error(
                            "lua_ir_invalid",
                            format!(
                                "element references child node {} outside its fragment",
                                child_id.0
                            ),
                        ));
                    }
                    if parents.insert(*child_id, node_id(node)).is_some() {
                        return Err(error(
                            "lua_ir_invalid",
                            format!("node {} has multiple parents", child_id.0),
                        ));
                    }
                }
            }
        }

        for binding in &fragment.bindings {
            let target = binding_target(binding);
            let Some(node) = nodes.get(&target) else {
                return Err(error(
                    "lua_ir_invalid",
                    format!("binding targets unknown node {}", target.0),
                ));
            };
            let valid = match binding {
                BindingIr::Text { .. } => matches!(node, DomNodeIr::Text { .. }),
                BindingIr::Attr { .. }
                | BindingIr::ClassToggle { .. }
                | BindingIr::ClassExpr { .. } => matches!(node, DomNodeIr::Element { .. }),
            };
            if !valid {
                return Err(error(
                    "lua_ir_invalid",
                    format!("binding target node {} has the wrong node kind", target.0),
                ));
            }
        }

        for event in &fragment.events {
            let Some(node) = nodes.get(&event.target) else {
                return Err(error(
                    "lua_ir_invalid",
                    format!("event targets unknown node {}", event.target.0),
                ));
            };
            if matches!(node, DomNodeIr::Component { .. }) {
                return Err(error(
                    "lua_unsupported_component_event",
                    "component events are not supported by the Lua runtime yet",
                ));
            }
            if !matches!(node, DomNodeIr::Element { .. }) {
                return Err(error("lua_ir_invalid", "events may only target elements"));
            }
        }

        for region in &fragment.regions {
            match region {
                RegionIr::If {
                    anchor, branches, ..
                } => {
                    if !matches!(nodes.get(anchor), Some(DomNodeIr::Anchor { .. })) {
                        return Err(error(
                            "lua_ir_invalid",
                            "if region anchor must be an anchor node",
                        ));
                    }
                    if branches.is_empty()
                        || branches
                            .iter()
                            .enumerate()
                            .any(|(index, (condition, _, _))| {
                                condition.is_none() && index + 1 != branches.len()
                            })
                    {
                        return Err(error(
                            "lua_ir_invalid",
                            "if regions require branches and an else branch may only appear last",
                        ));
                    }
                    for (condition, _, body) in branches {
                        if let Some(condition) = condition {
                            self.require_read_only_region_expression(*condition)?;
                        }
                        self.validate_fragment(body, seen)?;
                    }
                }
                RegionIr::Each {
                    anchor,
                    header,
                    body,
                    fallback,
                    ..
                } => {
                    if !matches!(nodes.get(anchor), Some(DomNodeIr::Anchor { .. })) {
                        return Err(error(
                            "lua_ir_invalid",
                            "each region anchor must be an anchor node",
                        ));
                    }
                    self.require_read_only_region_expression(header.iterable)?;
                    let matches: Vec<_> = self
                        .payload
                        .each_bindings
                        .iter()
                        .enumerate()
                        .filter(|(_, each)| {
                            each.iterable == header.iterable
                                && each.item_pattern_span == header.item_pattern
                                && each.index_binding_span == header.index_binding
                                && each.key == header.key
                        })
                        .collect();
                    if matches.len() != 1 {
                        return Err(error(
                            "lua_payload_coverage",
                            "each region does not have exactly one matching LuaEachBindingPlan",
                        ));
                    }
                    let (index, each) = matches[0];
                    if !self.used_each.insert(index) {
                        return Err(error(
                            "lua_payload_coverage",
                            "LuaEachBindingPlan is used by multiple regions",
                        ));
                    }
                    self.validate_each_binding(each)?;
                    if let Some(key) = each.key {
                        self.require_read_only_region_expression(key)?;
                    }
                    self.validate_fragment(body, seen)?;
                    if let Some(fallback) = fallback {
                        self.validate_fragment(fallback, seen)?;
                    }
                }
            }
        }

        let mut state = HashMap::new();
        for node in &fragment.nodes {
            if !parents.contains_key(&node_id(node)) {
                self.validate_node_tree(node, &nodes, &mut state)?;
            }
        }
        if state.len() != nodes.len() {
            return Err(error(
                "lua_ir_invalid",
                "ComponentIr contains disconnected or cyclic nodes",
            ));
        }
        Ok(())
    }

    fn validate_node_tree(
        &self,
        node: &DomNodeIr,
        nodes: &HashMap<NodeId, &DomNodeIr>,
        state: &mut HashMap<NodeId, u8>,
    ) -> Result<(), CompileError> {
        let id = node_id(node);
        match state.get(&id).copied().unwrap_or(0) {
            1 => return Err(error("lua_ir_invalid", format!("cycle at node {}", id.0))),
            2 => return Ok(()),
            _ => {}
        }
        state.insert(id, 1);
        if let DomNodeIr::Element { children, .. } = node {
            for child in children {
                let child = nodes.get(child).ok_or_else(|| {
                    error(
                        "lua_ir_invalid",
                        format!("element references unknown child node {}", child.0),
                    )
                })?;
                self.validate_node_tree(child, nodes, state)?;
            }
        }
        state.insert(id, 2);
        Ok(())
    }

    fn validate_each_binding(&self, each: &LuaEachBindingPlan) -> Result<(), CompileError> {
        self.validate_symbol(
            each.item_signal,
            each.item_pattern.trim(),
            ReactiveKind::Signal,
        )?;
        if !is_identifier(each.item_pattern.trim()) {
            return Err(error(
                "lua_unsupported_destructured_each",
                "Lua each items currently require one identifier; destructuring needs frontend projection plans",
            ));
        }
        if let Some(index) = each.index_signal {
            let name = each.index_binding.as_deref().ok_or_else(|| {
                error(
                    "lua_payload_invalid",
                    "each index signal is missing its binding name",
                )
            })?;
            self.validate_symbol(index, name, ReactiveKind::Signal)?;
        } else if each.index_binding.is_some() {
            return Err(error(
                "lua_payload_invalid",
                "each index binding is missing its signal",
            ));
        }
        for binding in &each.bindings {
            validate_binding_name(&binding.name)?;
            if let Some(symbol) = binding.symbol {
                if !self.names.contains_key(&symbol) {
                    return Err(error(
                        "lua_payload_invalid",
                        format!("each binding `{}` has an unknown symbol", binding.name),
                    ));
                }
                if binding.name.starts_with("__svelto_") {
                    return Err(error(
                        "lua_payload_invalid",
                        "each bindings may not use the reserved __svelto_ prefix",
                    ));
                }
            }
        }
        Ok(())
    }

    fn validate_each_key(&self, each: &LuaEachBindingPlan) -> Result<(), CompileError> {
        if let Some(key) = &each.key_plan {
            if each.key != Some(key.expr_id) {
                return Err(error(
                    "lua_payload_invalid",
                    "each key plan references the wrong expression",
                ));
            }
            let Some(expression) = self.exprs.get(key.expr_id) else {
                return Err(error(
                    "lua_payload_invalid",
                    "each key plan references an unknown expression",
                ));
            };
            if key.source != expression.source {
                return Err(error(
                    "lua_payload_invalid",
                    "each key plan source does not match ExprTable",
                ));
            }
            let Some(plan) = self.expression(key.expr_id) else {
                return Err(error(
                    "lua_payload_coverage",
                    "each key plan is missing its expression plan",
                ));
            };
            if key
                .outer_reads
                .iter()
                .any(|symbol| !plan.reads.contains(symbol))
            {
                return Err(error(
                    "lua_payload_invalid",
                    "each key outer reads are not part of its expression analysis",
                ));
            }
            rewrite_key_expression(key, plan, &self.names, Some(&self.plain_names))?;
            if key
                .item_accesses
                .iter()
                .any(|access| access.symbol != each.item_signal)
            {
                return Err(error(
                    "lua_unsupported_destructured_each_key",
                    "keyed each keys through destructured item bindings need raw-item projection metadata from the frontend",
                ));
            }
        } else if each.key.is_some() {
            return Err(error(
                "lua_payload_coverage",
                "keyed each region is missing its raw-item key expression plan",
            ));
        }
        Ok(())
    }

    fn validate_state(&self, state: &LuaStatePlan) -> Result<(), CompileError> {
        self.validate_symbol(state.symbol, &state.name, ReactiveKind::Signal)?;
        rewrite_expression(
            &state.initial.source,
            &state.initial,
            &self.names,
            Some(&self.plain_names),
        )?;
        Ok(())
    }

    fn require_read_only_region_expression(&self, expr: ExprId) -> Result<(), CompileError> {
        let plan = self.expression(expr).ok_or_else(|| {
            error(
                "lua_payload_coverage",
                format!("missing expression plan {}", expr.0),
            )
        })?;
        if !plan.writes.is_empty() {
            return Err(error(
                "lua_region_write",
                "if conditions and each iterables/keys cannot write reactive values",
            ));
        }
        Ok(())
    }

    fn validate_symbol(
        &self,
        symbol: SymbolId,
        name: &str,
        kind: ReactiveKind,
    ) -> Result<(), CompileError> {
        let Some(candidate) = self
            .script
            .reactive_symbols
            .iter()
            .find(|candidate| candidate.id == symbol)
        else {
            return Err(error(
                "lua_payload_invalid",
                format!("symbol `{name}` is missing from ScriptInfo"),
            ));
        };
        if candidate.kind != kind || candidate.name != name {
            return Err(error(
                "lua_payload_invalid",
                format!("symbol `{name}` does not match its {kind:?} declaration in ScriptInfo"),
            ));
        }
        Ok(())
    }

    fn fragment(
        &self,
        emitter: &mut Emitter,
        fragment: &FragmentIr,
        parent: &str,
        return_roots: bool,
    ) -> Result<(), CompileError> {
        let nodes: HashMap<_, _> = fragment
            .nodes
            .iter()
            .map(|node| (node_id(node), node))
            .collect();
        let mut referenced = HashSet::new();
        let mut parents = HashMap::new();
        for node in &fragment.nodes {
            if let DomNodeIr::Element { children, .. } = node {
                for child in children {
                    referenced.insert(*child);
                    parents.insert(*child, node_id(node));
                }
            }
        }
        let roots: Vec<_> = fragment
            .nodes
            .iter()
            .filter(|node| !referenced.contains(&node_id(node)))
            .map(node_id)
            .collect();
        let aggregate = if return_roots {
            "__svelto_roots"
        } else {
            "roots"
        };
        emitter.line(&format!("local {aggregate} = {{}}"));
        if fragment
            .nodes
            .iter()
            .any(|node| matches!(node, DomNodeIr::Component { .. }))
        {
            emitter.line("local __svelto_children = {}");
        }

        for root in &roots {
            self.node(emitter, &nodes, *root, parent, return_roots)?;
            if matches!(nodes.get(root), Some(DomNodeIr::Component { .. })) {
                emitter.line(&format!(
                    "for _, __svelto_root in ipairs({}) do table.insert({aggregate}, __svelto_root) end",
                    node_variable(*root)
                ));
            } else {
                emitter.line(&format!(
                    "table.insert({aggregate}, {})",
                    node_variable(*root)
                ));
            }
        }
        for binding in &fragment.bindings {
            self.binding(emitter, binding, &nodes)?;
        }
        for event in &fragment.events {
            self.event(emitter, event, &nodes)?;
        }
        for region in &fragment.regions {
            let anchor = region_anchor(region);
            let region_parent = parents
                .get(&anchor)
                .map_or_else(|| parent.to_owned(), |parent| node_variable(*parent));
            self.region(emitter, region, &region_parent, &nodes)?;
        }
        if return_roots {
            emitter.line("return __svelto_roots");
        }
        Ok(())
    }

    fn node(
        &self,
        emitter: &mut Emitter,
        nodes: &HashMap<NodeId, &DomNodeIr>,
        id: NodeId,
        parent: &str,
        detached: bool,
    ) -> Result<(), CompileError> {
        let node = nodes.get(&id).ok_or_else(|| {
            error(
                "lua_ir_invalid",
                format!("unknown node {} during emission", id.0),
            )
        })?;
        let variable = node_variable(id);
        let n = id.0;
        match node {
            DomNodeIr::Element {
                tag,
                static_attrs,
                children,
                ..
            } => {
                emitter.line(&format!(
                    "local {variable} = svelto.element({})",
                    quote(tag)
                ));
                emitter.line(&format!("nodes[{n}] = {variable}"));
                for (name, value) in static_attrs {
                    emitter.line(&format!(
                        "svelto.attr({variable}, {}, {})",
                        quote(name),
                        quote(value)
                    ));
                }
                emitter.line(&format!("svelto.append({parent}, {variable})"));
                for child in children {
                    self.node(emitter, nodes, *child, &variable, false)?;
                }
            }
            DomNodeIr::Text { initial, .. } => {
                emitter.line(&format!(
                    "local {variable} = svelto.text({})",
                    quote(initial)
                ));
                emitter.line(&format!("nodes[{n}] = {variable}"));
                emitter.line(&format!("svelto.append({parent}, {variable})"));
            }
            DomNodeIr::Comment { value, .. } => {
                emitter.line(&format!(
                    "local {variable} = svelto.comment({})",
                    quote(value)
                ));
                emitter.line(&format!("nodes[{n}] = {variable}"));
                emitter.line(&format!("svelto.append({parent}, {variable})"));
            }
            DomNodeIr::Anchor { .. } => {
                emitter.line(&format!("local {variable} = svelto.anchor()"));
                emitter.line(&format!("nodes[{n}] = {variable}"));
                emitter.line(&format!("svelto.append({parent}, {variable})"));
            }
            DomNodeIr::Component { name, props, .. } => {
                let _component = self
                    .payload
                    .components
                    .iter()
                    .find(|component| component.name == *name)
                    .ok_or_else(|| {
                        error(
                            "lua_payload_coverage",
                            format!("missing component plan for `{name}`"),
                        )
                    })?;
                let mut values = Vec::new();
                let mut seen = HashSet::new();
                for (name, value) in props {
                    if !seen.insert(name.as_str()) {
                        return Err(error(
                            "lua_ir_invalid",
                            format!("duplicate component prop `{name}`"),
                        ));
                    }
                    let value = match value {
                        PropValueIr::Static(value) => quote(value),
                        PropValueIr::Expr(expr) => {
                            let plan = self.template_plan(*expr)?;
                            if !plan.writes.is_empty() {
                                return Err(error(
                                    "lua_component_prop_write",
                                    "component prop snapshots cannot write reactive values",
                                ));
                            }
                            rewrite_template_expression(plan, &self.names, Some(&self.plain_names))?
                        }
                    };
                    values.push(format!("[{}] = {value}", quote(name)));
                }
                emitter.line(&format!("local {variable}"));
                emitter.line(&format!(
                    "__svelto_children[{n}], {variable} = {name}.mount(svelto, {parent}, {{{}}})",
                    values.join(", ")
                ));
                emitter.line(&format!("nodes[{n}] = {variable}"));
                emitter.line(&format!(
                    "svelto.on_dispose(function() __svelto_children[{n}]:dispose() end)"
                ));
                if !detached {
                    emitter.line(&format!(
                        "for _, __svelto_root in ipairs({variable}) do svelto.append({parent}, __svelto_root) end"
                    ));
                }
            }
        }
        Ok(())
    }

    fn binding(
        &self,
        emitter: &mut Emitter,
        binding: &BindingIr,
        nodes: &HashMap<NodeId, &DomNodeIr>,
    ) -> Result<(), CompileError> {
        let target = binding_target(binding);
        if !nodes.contains_key(&target) {
            return Err(error(
                "lua_ir_invalid",
                format!("binding targets unknown node {}", target.0),
            ));
        }
        let node = node_variable(target);
        match binding {
            BindingIr::Text { expr, .. } => {
                let expression = self.template_expression(*expr)?;
                emitter.line(&format!(
                    "svelto.render_text({node}, function() return svelto.to_text({expression}) end)"
                ));
            }
            BindingIr::Attr { name, expr, .. } => {
                let expression = self.template_expression(*expr)?;
                emitter.line(&format!(
                    "svelto.render_attr({node}, {}, function() return {expression} end)",
                    quote(name)
                ));
            }
            BindingIr::ClassExpr {
                expr, base_class, ..
            } => {
                let expression = self.template_expression(*expr)?;
                emitter.line(&format!(
                    "svelto.render_class_expr({node}, {}, function() return svelto.to_text({expression}) end)",
                    quote(base_class)
                ));
            }
            BindingIr::ClassToggle {
                class_name, expr, ..
            } => {
                let expression = self.template_expression(*expr)?;
                emitter.line(&format!(
                    "svelto.render_class_toggle({node}, {}, function() return {expression} end)",
                    quote(class_name)
                ));
            }
        }
        Ok(())
    }

    fn event(
        &self,
        emitter: &mut Emitter,
        event: &EventIr,
        nodes: &HashMap<NodeId, &DomNodeIr>,
    ) -> Result<(), CompileError> {
        if !nodes.contains_key(&event.target) {
            return Err(error(
                "lua_ir_invalid",
                format!("event targets unknown node {}", event.target.0),
            ));
        }
        let handler = self.template_expression(event.handler)?;
        emitter.line(&format!(
            "svelto.listen({}, {}, {handler})",
            node_variable(event.target),
            quote(&event.event_name)
        ));
        Ok(())
    }

    fn region(
        &self,
        emitter: &mut Emitter,
        region: &RegionIr,
        parent: &str,
        nodes: &HashMap<NodeId, &DomNodeIr>,
    ) -> Result<(), CompileError> {
        match region {
            RegionIr::If {
                anchor, branches, ..
            } => {
                if !matches!(nodes.get(anchor), Some(DomNodeIr::Anchor { .. })) {
                    return Err(error(
                        "lua_ir_invalid",
                        "if region anchor must be an anchor node",
                    ));
                }
                let anchor = node_variable(*anchor);
                let mut previous = Vec::new();
                for (condition, _, body) in branches {
                    let condition_code = if let Some(condition_id) = condition {
                        let current = self.template_expression(*condition_id)?.trim().to_owned();
                        let negated: Vec<_> = previous
                            .iter()
                            .map(|condition| format!("not ({condition})"))
                            .collect();
                        let prefix = if negated.is_empty() {
                            String::new()
                        } else {
                            format!("{} and ", negated.join(" and "))
                        };
                        format!("{prefix}({current})")
                    } else {
                        let negated: Vec<_> = previous
                            .iter()
                            .map(|condition| format!("not ({condition})"))
                            .collect();
                        if negated.is_empty() {
                            "true".to_owned()
                        } else {
                            negated.join(" and ")
                        }
                    };
                    emitter.line(&format!(
                        "svelto.render_if({parent}, {anchor}, function() return {condition_code} end, function(__svelto_scope)"
                    ));
                    emitter.indent();
                    self.fragment(emitter, body, parent, true)?;
                    emitter.dedent();
                    emitter.line("end)");
                    if let Some(condition) = condition {
                        previous.push(self.template_expression(*condition)?.trim().to_owned());
                    }
                }
            }
            RegionIr::Each {
                anchor,
                header,
                body,
                fallback,
                ..
            } => {
                if !matches!(nodes.get(anchor), Some(DomNodeIr::Anchor { .. })) {
                    return Err(error(
                        "lua_ir_invalid",
                        "each region anchor must be an anchor node",
                    ));
                }
                let anchor = node_variable(*anchor);
                let each = self.each_binding(header)?;
                let items = self.template_expression(header.iterable)?;
                let render = self.render_each(body, each)?;
                let fallback = fallback
                    .as_ref()
                    .map(|fragment| self.render_fragment(fragment))
                    .transpose()?;
                if header.key.is_some() {
                    let key = self.each_key(each)?;
                    let fallback = fallback
                        .as_ref()
                        .map(|callback| format!(", {callback}"))
                        .unwrap_or_default();
                    emitter.line(&format!(
                        "svelto.render_keyed_each({parent}, {anchor}, function() return {items} end, function(__svelto_raw_item) return {key} end, {render}{fallback})"
                    ));
                } else {
                    let fallback = fallback
                        .as_ref()
                        .map(|callback| format!(", {callback}"))
                        .unwrap_or_default();
                    emitter.line(&format!(
                        "svelto.render_each({parent}, {anchor}, function() return {items} end, {render}{fallback})"
                    ));
                }
            }
        }
        Ok(())
    }

    fn render_each(
        &self,
        body: &FragmentIr,
        each: &LuaEachBindingPlan,
    ) -> Result<String, CompileError> {
        let mut callback =
            String::from("function(__svelto_item, __svelto_index, __svelto_scope)\n");
        let mut emitter = Emitter::new();
        emitter.line(&format!(
            "local {} = __svelto_item",
            each.item_pattern.trim()
        ));
        if let Some(index) = &each.index_binding {
            emitter.line(&format!("local {index} = __svelto_index"));
        }
        emitter.line("local nodes = {}");
        self.fragment(&mut emitter, body, "parent", true)?;
        callback.push_str(&emitter.output);
        callback.push_str("end");
        Ok(callback)
    }

    fn render_fragment(&self, body: &FragmentIr) -> Result<String, CompileError> {
        let mut callback = String::from("function(__svelto_scope)\n");
        let mut emitter = Emitter::new();
        emitter.line("local nodes = {}");
        self.fragment(&mut emitter, body, "parent", true)?;
        callback.push_str(&emitter.output);
        callback.push_str("end");
        Ok(callback)
    }

    fn each_key(&self, each: &LuaEachBindingPlan) -> Result<String, CompileError> {
        let key = each.key_plan.as_ref().ok_or_else(|| {
            error(
                "lua_payload_coverage",
                "keyed each region is missing its key plan",
            )
        })?;
        let expression = self.template_plan(key.expr_id)?;
        rewrite_key_expression(key, expression, &self.names, Some(&self.plain_names))
    }

    fn each_binding<'b>(
        &'b self,
        header: &svelte_ast::EachHeader,
    ) -> Result<&'b LuaEachBindingPlan, CompileError> {
        self.payload
            .each_bindings
            .iter()
            .find(|each| {
                each.iterable == header.iterable
                    && each.item_pattern_span == header.item_pattern
                    && each.index_binding_span == header.index_binding
                    && each.key == header.key
            })
            .ok_or_else(|| {
                error(
                    "lua_payload_coverage",
                    "missing LuaEachBindingPlan for each region",
                )
            })
    }

    fn template_plan(&self, expr: ExprId) -> Result<&LuaTemplateExprPlan, CompileError> {
        self.expression(expr).ok_or_else(|| {
            error(
                "lua_payload_coverage",
                format!("missing Lua expression plan for expression {}", expr.0),
            )
        })
    }

    fn template_expression(&self, expr: ExprId) -> Result<String, CompileError> {
        rewrite_template_expression(
            self.template_plan(expr)?,
            &self.names,
            Some(&self.plain_names),
        )
    }

    fn expression(&self, expr: ExprId) -> Option<&LuaTemplateExprPlan> {
        self.payload
            .expressions
            .iter()
            .find(|plan| plan.expr_id == expr)
    }

    fn symbol_kind(&self, symbol: SymbolId) -> Option<ReactiveKind> {
        self.script
            .reactive_symbols
            .iter()
            .find(|candidate| candidate.id == symbol)
            .map(|candidate| candidate.kind)
    }
}

struct Emitter {
    output: String,
    indent: usize,
}

impl Emitter {
    fn new() -> Self {
        Self {
            output: String::new(),
            indent: 0,
        }
    }

    fn line(&mut self, line: &str) {
        for part in line.split('\n') {
            for _ in 0..self.indent {
                self.output.push_str("  ");
            }
            self.output.push_str(part);
            self.output.push('\n');
        }
    }

    fn raw_body(&mut self, body: &str) {
        for line in body.lines() {
            self.line(line);
        }
    }

    fn indent(&mut self) {
        self.indent += 1;
    }

    fn dedent(&mut self) {
        self.indent = self.indent.saturating_sub(1);
    }
}

fn validate_options(options: &EmitOptions) -> Result<(), CompileError> {
    match options.mode {
        RenderMode::Client => {}
        RenderMode::Ssr => {
            return Err(error(
                "lua_ssr_unsupported",
                "the Lua generator supports client rendering only",
            ));
        }
        RenderMode::Hydrate => {
            return Err(error(
                "lua_hydrate_unsupported",
                "the Lua generator does not support hydration yet",
            ));
        }
    }
    if options.emit_source_maps {
        return Err(error(
            "lua_source_maps_unsupported",
            "the Lua generator does not emit source maps yet",
        ));
    }
    if options.module_name.is_empty()
        || options.module_name == "_"
        || options.module_name.starts_with("__svelto_")
        || !is_identifier(&options.module_name)
        || is_keyword(&options.module_name)
    {
        return Err(error(
            "lua_module_name",
            "Lua module_name must be a non-keyword Lua identifier without path separators",
        ));
    }
    Ok(())
}

fn validate_item(item: &LuaItemPlan) -> Result<(), CompileError> {
    if item.source.trim().is_empty() {
        return Err(error(
            "lua_payload_invalid",
            "Lua module and instance items must have source",
        ));
    }
    if item.kind == LuaItemKind::Require && item.name.is_none() {
        return Err(error(
            "lua_payload_invalid",
            "Lua require items must name their local binding",
        ));
    }
    Ok(())
}

fn validate_binding_name(name: &str) -> Result<(), CompileError> {
    if !is_identifier(name) || is_keyword(name) {
        return Err(error(
            "lua_payload_invalid",
            format!("invalid Lua binding name `{name}`"),
        ));
    }
    if name.starts_with("__svelto_") {
        return Err(error(
            "lua_reserved_binding",
            "the __svelto_ prefix is reserved for generated Lua code",
        ));
    }
    if matches!(
        name,
        "_state" | "_derived" | "_effect" | "_props" | "_untrack" | "_on_dispose"
    ) {
        return Err(error(
            "lua_reserved_binding",
            format!("`{name}` is a reserved Lua frontend builtin"),
        ));
    }
    Ok(())
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "and"
            | "break"
            | "do"
            | "else"
            | "elseif"
            | "end"
            | "false"
            | "for"
            | "function"
            | "goto"
            | "if"
            | "in"
            | "local"
            | "nil"
            | "not"
            | "or"
            | "repeat"
            | "return"
            | "then"
            | "true"
            | "until"
            | "while"
    )
}

fn quote(value: &str) -> String {
    let mut output = String::with_capacity(value.len() + 2);
    output.push('"');
    for ch in value.chars() {
        match ch {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{7f}' => output.push_str("\\127"),
            ch if ch.is_control() => {
                let mut bytes = [0; 4];
                for byte in ch.encode_utf8(&mut bytes).bytes() {
                    output.push_str(&format!("\\{byte:03}"));
                }
            }
            ch => output.push(ch),
        }
    }
    output.push('"');
    output
}

fn node_id(node: &DomNodeIr) -> NodeId {
    match node {
        DomNodeIr::Element { id, .. }
        | DomNodeIr::Text { id, .. }
        | DomNodeIr::Comment { id, .. }
        | DomNodeIr::Anchor { id }
        | DomNodeIr::Component { id, .. } => *id,
    }
}

fn node_variable(id: NodeId) -> String {
    format!("__svelto_node_{}", id.0)
}

fn binding_target(binding: &BindingIr) -> NodeId {
    match binding {
        BindingIr::Text { target, .. }
        | BindingIr::Attr { target, .. }
        | BindingIr::ClassToggle { target, .. }
        | BindingIr::ClassExpr { target, .. } => *target,
    }
}

fn region_anchor(region: &RegionIr) -> NodeId {
    match region {
        RegionIr::If { anchor, .. } | RegionIr::Each { anchor, .. } => *anchor,
    }
}

fn same_symbols(left: &[SymbolId], right: &[SymbolId]) -> bool {
    let left: HashSet<_> = left.iter().collect();
    let right: HashSet<_> = right.iter().collect();
    left == right
}

fn error(code: &str, message: impl Into<String>) -> CompileError {
    CompileError::new(message).with_code(code)
}

#[cfg(test)]
mod tests {
    use super::{quote, validate_binding_name, validate_options};
    use svelte_ast::{EmitOptions, RenderMode};

    #[test]
    fn generated_names_and_unsupported_modes_are_rejected() {
        assert!(validate_binding_name("__svelto_node_0").is_err());
        assert!(validate_binding_name("_state").is_err());
        assert!(validate_binding_name("counter").is_ok());

        let options = EmitOptions {
            mode: RenderMode::Ssr,
            ..EmitOptions::default()
        };
        assert_eq!(
            validate_options(&options).unwrap_err().diagnostics[0]
                .code
                .as_deref(),
            Some("lua_ssr_unsupported")
        );

        let options = EmitOptions {
            module_name: "repeat".into(),
            ..EmitOptions::default()
        };
        assert_eq!(
            validate_options(&options).unwrap_err().diagnostics[0]
                .code
                .as_deref(),
            Some("lua_module_name")
        );
    }

    #[test]
    fn lua_strings_escape_delimiters_controls_and_long_bracket_edges() {
        assert_eq!(quote("plain"), "\"plain\"");
        assert_eq!(quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(quote("line\n\r\t\0"), "\"line\\n\\r\\t\\000\"");
        assert_eq!(quote("]] ]=] =]==] [=["), "\"]] ]=] =]==] [=[\"");
        assert_eq!(quote("é\u{7f}"), "\"é\\127\"");
    }
}
