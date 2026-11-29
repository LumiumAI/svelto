use std::collections::{HashMap, HashSet};

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use syn::visit_mut::{self, VisitMut};
use syn::{Expr, Item, Path, Stmt, Type};

use svelte_ast::{
    BindingIr, CodeGenerator, CompileError, ComponentIr, DomNodeIr, EmitOptions, EventIr, ExprId,
    ExprTable, FragmentIr, GeneratedFile, GeneratedOutput, NodeId, PropValueIr, ReactiveKind,
    RegionIr, RenderMode, ScriptInfo, SymbolId,
};
use svelte_lang_rust::{
    RUST_SCRIPT_PAYLOAD_VERSION, RustAccessPlan, RustDerivedPlan, RustEachBindingPlan,
    RustEffectPlan, RustImportPlan, RustInstanceItemPlan, RustItemKind, RustKeyAccessPlan,
    RustScriptPayload, RustStatePlan, RustTemplateExprPlan,
};

use crate::rewrite::{
    RewrittenKey, rewrite_block, rewrite_expression, rewrite_key_expression,
    rewrite_template_expression,
};

/// Client-side Rust code generator for the built-in Rust frontend.
#[derive(Clone, Debug)]
pub struct RustGenerator {
    supported_frontends: Vec<String>,
}

impl Default for RustGenerator {
    fn default() -> Self {
        Self {
            supported_frontends: vec!["rs".to_owned()],
        }
    }
}

impl CodeGenerator for RustGenerator {
    fn target_id(&self) -> &str {
        "rust"
    }

    fn supported_frontends(&self) -> &[String] {
        // This target requires the versioned RustScriptPayload, not merely Rust-like source.
        &self.supported_frontends
    }

    fn generate(
        &self,
        _ir: &ComponentIr,
        _script: &ScriptInfo,
        _options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        Err(error(
            "rust_expression_table_required",
            "the Rust generator requires CodeGenerator::generate_with_exprs and its ExprTable",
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
    payload: RustScriptPayload,
    names: HashMap<SymbolId, Ident>,
    handler_arities: HashMap<String, usize>,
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
                .with_code("rust_expression_table_invalid")
        })?;
        if script.lang_id != "rs" {
            return Err(error(
                "rust_frontend_language",
                format!(
                    "the Rust generator requires frontend language `rs`, got `{}`",
                    script.lang_id
                ),
            ));
        }
        script.validate(exprs).map_err(|error| {
            CompileError::new(format!("invalid Rust script analysis: {error}"))
                .with_code("rust_script_invalid")
        })?;

        let payload: RustScriptPayload =
            serde_json::from_slice(&script.host_data).map_err(|error| {
                CompileError::new(format!("invalid RustScriptPayload: {error}"))
                    .with_code("rust_payload_invalid")
            })?;
        if payload.version != RUST_SCRIPT_PAYLOAD_VERSION {
            return Err(error(
                "rust_payload_version",
                format!(
                    "unsupported RustScriptPayload version {}; expected {RUST_SCRIPT_PAYLOAD_VERSION}",
                    payload.version
                ),
            ));
        }

        let mut names = HashMap::new();
        for symbol in &script.reactive_symbols {
            let ident = ident(&symbol.name, "rust_symbol_name")?;
            names.insert(symbol.id, ident);
        }

        let mut generator = Self {
            ir,
            script,
            exprs,
            options,
            payload,
            names,
            handler_arities: HashMap::new(),
            used_each: HashSet::new(),
        };
        generator.validate_payload()?;
        generator.collect_handler_arities()?;
        Ok(generator)
    }

    fn generate(mut self) -> Result<GeneratedOutput, CompileError> {
        let mut items: Vec<TokenStream> = Vec::new();
        let mut emitted_uses = HashSet::new();

        for item in &self.payload.module_items {
            if item.kind == RustItemKind::Use {
                if emitted_uses.insert(item.source.clone()) {
                    let item = parse_item(&item.source, "rust_module_item")?;
                    items.push(quote!(#item));
                }
            } else {
                let item = parse_item(&item.source, "rust_module_item")?;
                items.push(quote!(#item));
            }
        }
        for import in &self.payload.imports {
            if emitted_uses.insert(import.source.clone()) {
                let item = parse_import(import)?;
                items.push(quote!(#item));
            }
        }

        items.push(self.props_item()?);
        items.push(self.mount_item()?);

        let tokens = quote!(#(#items)*);
        let file: syn::File = syn::parse2(tokens.clone()).map_err(|error| {
            CompileError::new(format!(
                "generated Rust module is invalid: {error}\n{}",
                tokens
            ))
            .with_code("rust_generated_syntax")
        })?;
        let contents = prettyplease::unparse(&file);

        Ok(GeneratedOutput {
            files: vec![GeneratedFile {
                relative_path: format!("{}.rs", self.options.module_name),
                contents,
                source_map: None,
            }],
            css: self.ir.scoped_css.clone(),
        })
    }

    fn validate_payload(&mut self) -> Result<(), CompileError> {
        if self.ir.scoped_css.is_some() && self.ir.scope_class.is_none() {
            return Err(error(
                "rust_scope_css_invalid",
                "scoped CSS is present without a component scope class",
            ));
        }

        let mut expression_indices = HashMap::new();
        for (index, plan) in self.payload.expressions.iter().enumerate() {
            if expression_indices.insert(plan.expr_id, index).is_some() {
                return Err(error(
                    "rust_payload_coverage",
                    format!(
                        "duplicate Rust expression plan for expression {}",
                        plan.expr_id.0
                    ),
                ));
            }
        }
        if self.payload.expressions.len() != self.exprs.expressions.len() {
            return Err(error(
                "rust_payload_coverage",
                format!(
                    "RustScriptPayload has {} expression plans; expected {}",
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
                    "rust_payload_coverage",
                    format!(
                        "missing Rust expression plan for expression {}",
                        expression.id.0
                    ),
                ));
            };
            if plan.source != expression.source
                || plan.span != expression.span
                || plan.context != expression.context
            {
                return Err(error(
                    "rust_payload_coverage",
                    format!(
                        "Rust expression plan {} does not match the shared ExprTable",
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
                    "rust_payload_coverage",
                    format!(
                        "Rust expression plan {} has stale reactive analysis",
                        expression.id.0
                    ),
                ));
            }
            validate_accesses(&plan.source, &plan.accesses, "rust_payload_invalid")?;
        }

        let mut prop_names = HashSet::new();
        let mut prop_symbols = HashSet::new();
        let mut prop_symbol_set = HashSet::new();
        let mut earlier_props = HashSet::new();
        for prop in &self.payload.props {
            if !prop_names.insert(prop.name.as_str()) || !prop_symbols.insert(prop.symbol) {
                return Err(error(
                    "rust_payload_invalid",
                    "duplicate Rust prop name or symbol",
                ));
            }
            prop_symbol_set.insert(prop.symbol);
            syn::parse_str::<Type>(&prop.type_name).map_err(|syntax_error| {
                error(
                    "rust_payload_invalid",
                    format!("invalid type for prop `{}`: {syntax_error}", prop.name),
                )
            })?;
            self.validate_symbol(prop.symbol, &prop.name, ReactiveKind::Prop)?;
            if let Some(default) = &prop.default {
                validate_accesses(&default.source, &default.accesses, "rust_payload_invalid")?;
                if !default.writes.is_empty()
                    || default.reads.iter().any(|symbol| {
                        self.symbol_kind(*symbol) != Some(ReactiveKind::Prop)
                            || !earlier_props.contains(symbol)
                    })
                {
                    return Err(error(
                        "unsupported_reactive_prop_default",
                        "prop defaults may only read earlier component props and ordinary Rust values",
                    ));
                }
            }
            earlier_props.insert(prop.symbol);
        }

        for item in &self.payload.instance_items {
            match item {
                RustInstanceItemPlan::Props { declarations, .. } => {
                    for declaration in declarations {
                        if !prop_names.contains(declaration.name.as_str())
                            || !prop_symbols.contains(&declaration.symbol)
                        {
                            return Err(error(
                                "rust_payload_coverage",
                                format!(
                                    "props plan declaration `{}` is missing from payload props",
                                    declaration.name
                                ),
                            ));
                        }
                    }
                }
                RustInstanceItemPlan::State(state) => {
                    self.validate_state(state)?;
                }
                RustInstanceItemPlan::Derived(derived) => {
                    self.validate_derived(derived)?;
                }
                RustInstanceItemPlan::Effect(effect) => {
                    self.validate_effect(effect)?;
                }
                RustInstanceItemPlan::Raw(raw) => {
                    if raw.kind != RustItemKind::Use {
                        parse_statement(&raw.source)?;
                    }
                }
            }
        }

        self.validate_fragment(&self.ir.root)?;
        if self.used_each.len() != self.payload.each_bindings.len() {
            return Err(error(
                "rust_payload_coverage",
                "RustScriptPayload contains each-binding plans that are not present in ComponentIr",
            ));
        }

        for each in &self.payload.each_bindings {
            if let Some(key) = &each.key_plan {
                if each.key != Some(key.expr_id) {
                    return Err(error(
                        "rust_payload_invalid",
                        "each key plan references the wrong expression",
                    ));
                }
                let Some(expression) = self.exprs.get(key.expr_id) else {
                    return Err(error(
                        "rust_payload_invalid",
                        "each key plan references an unknown expression",
                    ));
                };
                if key.source != expression.source {
                    return Err(error(
                        "rust_payload_invalid",
                        "each key plan source does not match ExprTable",
                    ));
                }
                validate_key_accesses(&key.source, &key.item_accesses, "rust_payload_invalid")?;
                let item_symbols: HashSet<_> = each
                    .bindings
                    .iter()
                    .filter_map(|binding| binding.symbol)
                    .chain(std::iter::once(each.item_signal))
                    .collect();
                if key.item_accesses.iter().any(|access| {
                    !item_symbols.contains(&access.symbol)
                        || each.index_signal == Some(access.symbol)
                }) {
                    return Err(error(
                        "rust_payload_invalid",
                        "each key plan references an unknown item binding or the index signal",
                    ));
                }
            } else if each.key.is_some() {
                return Err(error(
                    "rust_payload_coverage",
                    "keyed each region is missing its raw-item key expression plan",
                ));
            }
        }

        Ok(())
    }

    fn validate_fragment(&mut self, fragment: &FragmentIr) -> Result<(), CompileError> {
        let nodes: HashMap<_, _> = fragment
            .nodes
            .iter()
            .map(|node| (node_id(node), node))
            .collect();
        for event in &fragment.events {
            let Some(node) = nodes.get(&event.target) else {
                return Err(error(
                    "rust_ir_invalid",
                    format!("event targets unknown node {}", event.target.0),
                ));
            };
            if matches!(node, DomNodeIr::Component { .. }) {
                return Err(error(
                    "unsupported_component_event",
                    "component events are not supported by the Rust runtime yet",
                ));
            }
            if !matches!(node, DomNodeIr::Element { .. }) {
                return Err(error("rust_ir_invalid", "events may only target elements"));
            }
        }
        for region in &fragment.regions {
            match region {
                RegionIr::If {
                    anchor, branches, ..
                } => {
                    if !matches!(nodes.get(anchor), Some(DomNodeIr::Anchor { .. })) {
                        return Err(error(
                            "rust_ir_invalid",
                            "if region anchor must be an anchor node",
                        ));
                    }
                    for (condition, _, body) in branches {
                        if let Some(condition) = condition {
                            self.require_read_only_region_expression(*condition)?;
                        }
                        self.validate_fragment(body)?;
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
                            "rust_ir_invalid",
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
                            "rust_payload_coverage",
                            "each region does not have exactly one matching RustEachBindingPlan",
                        ));
                    }
                    let (index, each) = matches[0];
                    if !self.used_each.insert(index) {
                        return Err(error(
                            "rust_payload_coverage",
                            "RustEachBindingPlan is used by multiple regions",
                        ));
                    }
                    if let Some(key) = each.key {
                        self.require_read_only_region_expression(key)?;
                    }
                    self.validate_fragment(body)?;
                    if let Some(fallback) = fallback {
                        self.validate_fragment(fallback)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn require_read_only_region_expression(&self, expr: ExprId) -> Result<(), CompileError> {
        let plan = self.expression(expr).ok_or_else(|| {
            error(
                "rust_payload_coverage",
                format!("missing expression plan {}", expr.0),
            )
        })?;
        if !plan.writes.is_empty() {
            return Err(error(
                "rust_region_write",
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
        if self.symbol_kind(symbol) != Some(kind) {
            return Err(error(
                "rust_payload_invalid",
                format!("symbol `{name}` is not a {kind:?} in ScriptInfo"),
            ));
        }
        Ok(())
    }

    fn validate_state(&self, state: &RustStatePlan) -> Result<(), CompileError> {
        self.validate_symbol(state.symbol, &state.name, ReactiveKind::Signal)?;
        validate_accesses(
            &state.initial.source,
            &state.initial.accesses,
            "rust_payload_invalid",
        )?;
        if let Some(type_name) = &state.type_name {
            syn::parse_str::<Type>(type_name).map_err(|syntax_error| {
                error(
                    "rust_payload_invalid",
                    format!("invalid state type for `{}`: {syntax_error}", state.name),
                )
            })?;
        }
        Ok(())
    }

    fn validate_derived(&self, derived: &RustDerivedPlan) -> Result<(), CompileError> {
        self.validate_symbol(derived.symbol, &derived.name, ReactiveKind::Derived)?;
        validate_accesses(
            &derived.expression.source,
            &derived.expression.accesses,
            "rust_payload_invalid",
        )?;
        if let Some(type_name) = &derived.type_name {
            syn::parse_str::<Type>(type_name).map_err(|syntax_error| {
                error(
                    "rust_payload_invalid",
                    format!(
                        "invalid derived type for `{}`: {syntax_error}",
                        derived.name
                    ),
                )
            })?;
        }
        Ok(())
    }

    fn validate_effect(&self, effect: &RustEffectPlan) -> Result<(), CompileError> {
        validate_accesses(
            &effect.body.source,
            &effect.body.accesses,
            "rust_payload_invalid",
        )
    }

    fn collect_handler_arities(&mut self) -> Result<(), CompileError> {
        for item in &self.payload.module_items {
            if let Item::Fn(function) = parse_item(&item.source, "rust_module_item")? {
                self.handler_arities
                    .insert(function.sig.ident.to_string(), function.sig.inputs.len());
            }
        }
        for item in &self.payload.instance_items {
            let RustInstanceItemPlan::Raw(raw) = item else {
                continue;
            };
            if raw.kind == RustItemKind::Use {
                continue;
            }
            match parse_statement(&raw.source)? {
                Stmt::Local(local) => {
                    if let Some(init) = local.init {
                        if let Expr::Closure(closure) = init.expr.as_ref() {
                            for binding in local_names(&local.pat) {
                                self.handler_arities.insert(binding, closure.inputs.len());
                            }
                        }
                    }
                }
                Stmt::Item(Item::Fn(function)) => {
                    self.handler_arities
                        .insert(function.sig.ident.to_string(), function.sig.inputs.len());
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn props_item(&self) -> Result<TokenStream, CompileError> {
        let fields: Vec<_> = self
            .payload
            .props
            .iter()
            .map(|prop| {
                let name = ident(&prop.name, "rust_prop_name")?;
                let ty = syn::parse_str::<Type>(&prop.type_name).map_err(|syntax_error| {
                    error(
                        "rust_payload_invalid",
                        format!("invalid type for prop `{}`: {syntax_error}", prop.name),
                    )
                })?;
                Ok(quote!(pub #name: #ty))
            })
            .collect::<Result<_, CompileError>>()?;

        if self.payload.props.is_empty() {
            return Ok(quote! {
                #[derive(Default)]
                pub struct Props {}
            });
        }

        let prop_symbols: HashSet<_> = self.payload.props.iter().map(|prop| prop.symbol).collect();
        let mut setup = Vec::new();
        for prop in &self.payload.props {
            let name = ident(&prop.name, "rust_prop_name")?;
            if let Some(default) = &prop.default {
                let value =
                    rewrite_expression(&default.source, default, &self.names, Some(&prop_symbols))?;
                setup.push(quote!(let #name = #value;));
            }
        }
        let names: Vec<_> = self
            .payload
            .props
            .iter()
            .map(|prop| ident(&prop.name, "rust_prop_name"))
            .collect::<Result<_, _>>()?;

        if self.payload.props.iter().all(|prop| prop.default.is_some()) {
            return Ok(quote! {
                pub struct Props { #(#fields),* }

                impl Default for Props {
                    fn default() -> Self {
                        #(#setup)*
                        Self { #(#names),* }
                    }
                }
            });
        }

        let mut parameters = Vec::new();
        for prop in &self.payload.props {
            if prop.default.is_none() {
                let name = ident(&prop.name, "rust_prop_name")?;
                let ty = syn::parse_str::<Type>(&prop.type_name).map_err(|syntax_error| {
                    error(
                        "rust_payload_invalid",
                        format!("invalid type for prop `{}`: {syntax_error}", prop.name),
                    )
                })?;
                parameters.push(quote!(#name: #ty));
            }
        }
        Ok(quote! {
            pub struct Props { #(#fields),* }

            impl Props {
                pub fn new(#(#parameters),*) -> Self {
                    #(#setup)*
                    Self { #(#names),* }
                }
            }
        })
    }

    fn mount_item(&mut self) -> Result<TokenStream, CompileError> {
        let mut body = Vec::new();

        if self.payload.props.is_empty() {
            body.push(quote!(let _ = props;));
        }

        if let (Some(scope), Some(css)) = (&self.ir.scope_class, &self.ir.scoped_css) {
            body.push(quote!(rt.inject_stylesheet(#scope, #css);));
        }

        for prop in &self.payload.props {
            let name = ident(&prop.name, "rust_prop_name")?;
            body.push(quote!(let #name = rt.signal(props.#name);));
        }

        for item in &self.payload.instance_items {
            match item {
                RustInstanceItemPlan::Props { .. } => {}
                RustInstanceItemPlan::State(state) => {
                    let name = ident(&state.name, "rust_state_name")?;
                    let initial = rewrite_expression(
                        &state.initial.source,
                        &state.initial,
                        &self.names,
                        None,
                    )?;
                    let annotation = state.type_name.as_ref().map(|type_name| {
                        let ty = syn::parse_str::<Type>(type_name).expect("validated state type");
                        quote!(: svelte_runtime::Signal<#ty>)
                    });
                    body.push(quote!(let #name #annotation = rt.signal(#initial);));
                }
                RustInstanceItemPlan::Derived(derived) => {
                    let name = ident(&derived.name, "rust_derived_name")?;
                    let expression = rewrite_expression(
                        &derived.expression.source,
                        &derived.expression,
                        &self.names,
                        None,
                    )?;
                    let annotation = derived.type_name.as_ref().map(|type_name| {
                        let ty = syn::parse_str::<Type>(type_name).expect("validated derived type");
                        quote!(: svelte_runtime::Derived<#ty>)
                    });
                    body.push(quote!(let #name #annotation = rt.derived(move || #expression);));
                }
                RustInstanceItemPlan::Effect(effect) => {
                    let block = rewrite_block(&effect.body.source, &effect.body, &self.names)?;
                    let effect = if effect_returns_unit(&effect.body.source)? {
                        quote!(move |_rt| { #block; None })
                    } else {
                        quote!(move |_rt| #block)
                    };
                    body.push(quote!(let _ = rt.effect_with(#effect);));
                }
                RustInstanceItemPlan::Raw(raw) => {
                    if raw.kind == RustItemKind::Use {
                        continue;
                    }
                    let statement = parse_statement(&raw.source)?;
                    body.push(quote!(#statement));
                }
            }
        }

        let (root, _) = self.fragment(&self.ir.root, quote!(parent), true)?;
        body.extend(root);

        Ok(quote! {
            pub fn mount<B: svelte_runtime::DomBackend>(
                rt: &svelte_runtime::Runtime<B>,
                parent: B::Node,
                props: Props,
            ) {
                let _ = rt.scope_with(|| {
                    #(#body)*
                });
            }
        })
    }

    fn fragment(
        &mut self,
        fragment: &FragmentIr,
        parent: TokenStream,
        own_roots: bool,
    ) -> Result<(Vec<TokenStream>, Vec<Ident>), CompileError> {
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
                    if !nodes.contains_key(child) {
                        return Err(error(
                            "rust_ir_invalid",
                            format!(
                                "element references child node {} outside its fragment",
                                child.0
                            ),
                        ));
                    }
                    if !referenced.insert(*child) {
                        return Err(error(
                            "rust_ir_invalid",
                            format!("node {} has multiple parents", child.0),
                        ));
                    }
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

        let mut statements = Vec::new();
        let mut state = HashMap::new();
        let mut root_variables = Vec::new();
        for root in roots {
            let (node_statements, variables) =
                self.emit_node(&nodes, root, &parent, own_roots, &mut state)?;
            statements.extend(node_statements);
            root_variables.extend(variables);
        }
        if state.len() != nodes.len() {
            return Err(error(
                "rust_ir_invalid",
                "ComponentIr contains disconnected or cyclic nodes",
            ));
        }

        for binding in &fragment.bindings {
            statements.push(self.binding(binding, &nodes)?);
        }
        for event in &fragment.events {
            statements.push(self.event(event, &nodes)?);
        }
        for region in &fragment.regions {
            let anchor = region_anchor(region);
            let region_parent = parents.get(&anchor).map_or_else(
                || parent.clone(),
                |parent| {
                    let parent = node_variable(*parent);
                    quote!(#parent)
                },
            );
            statements.push(self.region(region, &region_parent, &nodes)?);
        }
        Ok((statements, root_variables))
    }

    fn emit_node(
        &mut self,
        nodes: &HashMap<NodeId, &DomNodeIr>,
        id: NodeId,
        parent: &TokenStream,
        own: bool,
        state: &mut HashMap<NodeId, u8>,
    ) -> Result<(Vec<TokenStream>, Vec<Ident>), CompileError> {
        if state.get(&id).copied().unwrap_or(0) == 1 {
            return Err(error("rust_ir_invalid", format!("cycle at node {}", id.0)));
        }
        if state.get(&id).copied().unwrap_or(0) == 2 {
            return Err(error(
                "rust_ir_invalid",
                format!("node {} is emitted more than once", id.0),
            ));
        }
        state.insert(id, 1);
        let Some(node) = nodes.get(&id) else {
            return Err(error("rust_ir_invalid", format!("unknown node {}", id.0)));
        };
        let mut output = Vec::new();
        match node {
            DomNodeIr::Element {
                tag,
                static_attrs,
                children,
                ..
            } => {
                let variable = node_variable(id);
                output.push(quote!(let #variable = rt.create_element(#tag);));
                for (name, value) in static_attrs {
                    output.push(quote!(rt.set_attr(#variable, #name, #value);));
                }
                output.push(quote!(rt.append_child(#parent, #variable);));
                if own {
                    output.push(quote!(rt.own_node(#variable);));
                }
                for child in children {
                    let (child_statements, _) =
                        self.emit_node(nodes, *child, &quote!(#variable), false, state)?;
                    output.extend(child_statements);
                }
            }
            DomNodeIr::Text { initial, .. } => {
                let variable = node_variable(id);
                output.push(quote!(let #variable = rt.create_text(#initial);));
                output.push(quote!(rt.append_child(#parent, #variable);));
                if own {
                    output.push(quote!(rt.own_node(#variable);));
                }
            }
            DomNodeIr::Comment { value, .. } => {
                let variable = node_variable(id);
                output.push(quote!(let #variable = rt.create_comment();));
                output.push(quote!(rt.set_text(#variable, #value);));
                output.push(quote!(rt.append_child(#parent, #variable);));
                if own {
                    output.push(quote!(rt.own_node(#variable);));
                }
            }
            DomNodeIr::Anchor { .. } => {
                let variable = node_variable(id);
                output.push(quote!(let #variable = rt.create_anchor();));
                output.push(quote!(rt.append_child(#parent, #variable);));
                if own {
                    output.push(quote!(rt.own_node(#variable);));
                }
            }
            DomNodeIr::Component { name, props, .. } => {
                output.push(self.component(name, props, parent)?);
            }
        }
        state.insert(id, 2);
        let variables = match node {
            DomNodeIr::Component { .. } => Vec::new(),
            _ => vec![node_variable(id)],
        };
        Ok((output, variables))
    }

    fn binding(
        &self,
        binding: &BindingIr,
        nodes: &HashMap<NodeId, &DomNodeIr>,
    ) -> Result<TokenStream, CompileError> {
        let target = binding_target(binding);
        if !nodes.contains_key(&target) {
            return Err(error(
                "rust_ir_invalid",
                format!("binding targets unknown node {}", target.0),
            ));
        }
        let node = node_variable(target);
        match binding {
            BindingIr::Text { expr, .. } => {
                let expression = self.template_expression(*expr)?;
                Ok(quote! {
                    let _ = rt.effect_with(move |rt| {
                        rt.set_text(#node, &::std::string::ToString::to_string(&(#expression)));
                        None
                    });
                })
            }
            BindingIr::Attr { name, expr, .. } => {
                let expression = self.template_expression(*expr)?;
                Ok(quote! {
                    let _ = rt.effect_with(move |rt| {
                        rt.set_attr(#node, #name, &::std::string::ToString::to_string(&(#expression)));
                        None
                    });
                })
            }
            BindingIr::ClassExpr {
                expr, base_class, ..
            } => {
                let expression = self.template_expression(*expr)?;
                Ok(quote! {
                    let _ = rt.effect_with(move |rt| {
                        let __svelte_value = ::std::string::ToString::to_string(&(#expression));
                        let __svelte_class = if #base_class.is_empty() {
                            __svelte_value
                        } else {
                            ::std::string::String::from(#base_class) + " " + &__svelte_value
                        };
                        rt.set_attr(#node, "class", &__svelte_class);
                        None
                    });
                })
            }
            BindingIr::ClassToggle {
                class_name, expr, ..
            } => {
                let expression = self.template_expression(*expr)?;
                Ok(quote! {
                    let _ = rt.effect_with(move |rt| {
                        rt.toggle_class(#node, #class_name, #expression);
                        None
                    });
                })
            }
        }
    }

    fn event(
        &self,
        event: &EventIr,
        nodes: &HashMap<NodeId, &DomNodeIr>,
    ) -> Result<TokenStream, CompileError> {
        let Some(node) = nodes.get(&event.target) else {
            return Err(error(
                "rust_ir_invalid",
                format!("event targets unknown node {}", event.target.0),
            ));
        };
        if matches!(node, DomNodeIr::Component { .. }) {
            return Err(error(
                "unsupported_component_event",
                "component events are not supported yet",
            ));
        }
        let expression = self.template_expression(event.handler)?;
        let source = self.exprs.source(event.handler).ok_or_else(|| {
            error(
                "rust_payload_coverage",
                format!("missing event expression {}", event.handler.0),
            )
        })?;
        let handler = self.handler_tokens(source, expression)?;
        let node = node_variable(event.target);
        let event_name = &event.event_name;
        Ok(quote! {
            rt.add_event_listener(#node, #event_name, ::std::boxed::Box::new(#handler));
        })
    }

    fn handler_tokens(
        &self,
        source: &str,
        expression: TokenStream,
    ) -> Result<TokenStream, CompileError> {
        let expr = syn::parse_str::<Expr>(source).map_err(|error| {
            CompileError::new(format!("invalid Rust event handler: {error}"))
                .with_code("rust_event_syntax")
        })?;
        match expr {
            Expr::Closure(closure) => {
                let arity = closure.inputs.len();
                match arity {
                    0 => Ok(quote!(move |_event| { (#expression)(); })),
                    1 => Ok(quote!(move |__svelte_event| { (#expression)(__svelte_event); })),
                    _ => Err(error(
                        "unsupported_event_handler",
                        "event handlers may accept at most one event argument",
                    )),
                }
            }
            Expr::Path(path) => {
                let name = path
                    .path
                    .segments
                    .last()
                    .map(|segment| segment.ident.to_string());
                let arity = name
                    .as_ref()
                    .and_then(|name| self.handler_arities.get(name).copied())
                    .unwrap_or(1);
                match arity {
                    0 => Ok(quote!(move |_event| { (#expression)(); })),
                    1 => Ok(quote!(move |__svelte_event| { (#expression)(__svelte_event); })),
                    _ => Err(error(
                        "unsupported_event_handler",
                        "event handlers may accept at most one event argument",
                    )),
                }
            }
            Expr::Block(_) => Ok(quote!(move |_event| { #expression; })),
            _ => Ok(quote!(move |_event| { #expression; })),
        }
    }

    fn region(
        &mut self,
        region: &RegionIr,
        parent: &TokenStream,
        nodes: &HashMap<NodeId, &DomNodeIr>,
    ) -> Result<TokenStream, CompileError> {
        match region {
            RegionIr::If {
                anchor, branches, ..
            } => {
                if !matches!(nodes.get(anchor), Some(DomNodeIr::Anchor { .. })) {
                    return Err(error(
                        "rust_ir_invalid",
                        "if region anchor must be an anchor node",
                    ));
                }
                let anchor = node_variable(*anchor);
                let mut calls = Vec::new();
                let mut previous = Vec::new();
                for (condition, _, body) in branches {
                    let negated: Vec<_> = previous
                        .iter()
                        .map(|condition| quote!(!(#condition)))
                        .collect();
                    let condition_tokens = if let Some(condition) = condition {
                        let current = self.template_expression(*condition)?;
                        quote!(#(#negated &&)* #current)
                    } else {
                        quote!(#(#negated &&)* true)
                    };
                    let render = self.render_fragment(body)?;
                    calls.push(quote! {
                        let _ = rt.render_if(
                            #parent,
                            #anchor,
                            move || #condition_tokens,
                            #render,
                        );
                    });
                    if let Some(condition) = condition {
                        previous.push(self.template_expression(*condition)?);
                    }
                }
                Ok(quote!(#(#calls)*))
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
                        "rust_ir_invalid",
                        "each region anchor must be an anchor node",
                    ));
                }
                let anchor = node_variable(*anchor);
                let each = self.each_binding(header)?.clone();
                let items = self.template_expression(header.iterable)?;
                let render = self.render_each_fragment(body, &each)?;
                let fallback = fallback
                    .as_ref()
                    .map(|fragment| {
                        self.render_fragment(fragment)
                            .map(|render| quote!(Some(#render)))
                    })
                    .transpose()?;
                let fallback = fallback.unwrap_or_else(|| {
                    quote!(
                        None::<
                            fn(svelte_runtime::Scope, &svelte_runtime::Runtime<B>) -> Vec<B::Node>,
                        >
                    )
                });
                if header.key.is_some() {
                    let key_plan = each.key_plan.as_ref().ok_or_else(|| {
                        error(
                            "rust_payload_coverage",
                            "keyed each region is missing its key plan",
                        )
                    })?;
                    let key_expression = self.expression(key_plan.expr_id).ok_or_else(|| {
                        error(
                            "rust_payload_coverage",
                            "keyed each region is missing its expression plan",
                        )
                    })?;
                    let key =
                        match rewrite_key_expression(key_plan, key_expression, &self.names, &each)?
                        {
                            RewrittenKey::CloneItem => quote!(::std::clone::Clone::clone),
                            RewrittenKey::Expression(key) => {
                                quote!(move |__svelte_raw_item| #key)
                            }
                        };
                    Ok(quote! {
                        let _ = rt.render_keyed_each(
                            #parent,
                            #anchor,
                            move || #items,
                            #key,
                            #render,
                            #fallback,
                        );
                    })
                } else {
                    Ok(quote! {
                        let _ = rt.render_unkeyed_each(
                            #parent,
                            #anchor,
                            move || #items,
                            #render,
                            #fallback,
                        );
                    })
                }
            }
        }
    }

    fn render_fragment(&mut self, fragment: &FragmentIr) -> Result<TokenStream, CompileError> {
        let (statements, roots) = self.fragment(fragment, quote!(parent), false)?;
        Ok(quote! {
            move |_scope: svelte_runtime::Scope, rt: &svelte_runtime::Runtime<B>| {
                #(#statements)*
                let __svelte_nodes: Vec<B::Node> = vec![#(#roots),*];
                __svelte_nodes
            }
        })
    }

    fn render_each_fragment(
        &mut self,
        fragment: &FragmentIr,
        each: &RustEachBindingPlan,
    ) -> Result<TokenStream, CompileError> {
        let mut setup = Vec::new();
        let item_bindings: Vec<_> = each
            .bindings
            .iter()
            .filter(|binding| binding.symbol == Some(each.item_signal))
            .collect();
        for binding in item_bindings {
            let name = ident(&binding.name, "rust_each_binding")?;
            setup.push(quote!(let #name = __each.item();));
        }
        let index_bindings: Vec<_> = each
            .bindings
            .iter()
            .filter(|binding| {
                each.index_signal
                    .is_some_and(|symbol| binding.symbol == Some(symbol))
            })
            .collect();
        for binding in index_bindings {
            let name = ident(&binding.name, "rust_each_binding")?;
            setup.push(quote!(let #name = __each.index();));
        }

        let derived_bindings: Vec<_> = each
            .bindings
            .iter()
            .filter(|binding| {
                binding.symbol.is_some()
                    && binding.symbol != Some(each.item_signal)
                    && !each
                        .index_signal
                        .is_some_and(|symbol| binding.symbol == Some(symbol))
            })
            .collect();
        if !derived_bindings.is_empty() {
            let pattern = syn::parse::Parser::parse2(
                syn::Pat::parse_single,
                each.item_pattern.parse::<TokenStream>().map_err(|error| {
                    CompileError::new(format!("invalid Rust each item pattern: {error}"))
                        .with_code("rust_each_pattern")
                })?,
            )
            .map_err(|error| {
                CompileError::new(format!("invalid Rust each item pattern: {error}"))
                    .with_code("rust_each_pattern")
            })?;
            let mut renames = HashMap::new();
            let mut extract_names = Vec::new();
            for (index, binding) in derived_bindings.iter().enumerate() {
                renames.insert(
                    binding.name.clone(),
                    format_ident!("__svelte_extract_binding_{index}"),
                );
                extract_names.push(format_ident!("__svelte_extract_binding_{index}"));
            }
            let mut extract_pattern = pattern.clone();
            PatternRenamer { renames }.visit_pat_mut(&mut extract_pattern);
            setup.push(quote! {
                let __svelte_item_value = __each.item().get();
                let #extract_pattern = __svelte_item_value;
                let __svelte_binding_values = (#(#extract_names),*);
            });
            let mut tuple_indices = Vec::new();
            for (index, binding) in derived_bindings.iter().enumerate() {
                let name = ident(&binding.name, "rust_each_binding")?;
                let tuple_index = syn::Index::from(index);
                tuple_indices.push(tuple_index.clone());
                setup.push(quote!(let #name = rt.signal(__svelte_binding_values.#tuple_index);));
            }
            let mut updates = Vec::new();
            for (binding, tuple_index) in derived_bindings.iter().zip(&tuple_indices) {
                let name = ident(&binding.name, "rust_each_binding")?;
                updates.push(quote!(#name.set(__svelte_binding_values.#tuple_index);));
            }
            setup.push(quote! {
                let _ = rt.effect_with(move |_rt| {
                    let __svelte_item_value = __each.item().get();
                    let #extract_pattern = __svelte_item_value;
                    let __svelte_binding_values = (#(#extract_names),*);
                    #(#updates)*
                    None
                });
            });
        }

        let (statements, roots) = self.fragment(fragment, quote!(parent), false)?;
        Ok(quote! {
            move |_scope: svelte_runtime::Scope, rt: &svelte_runtime::Runtime<B>, __each| {
                #(#setup)*
                #(#statements)*
                let __svelte_nodes: Vec<B::Node> = vec![#(#roots),*];
                __svelte_nodes
            }
        })
    }

    fn each_binding(
        &self,
        header: &svelte_ast::EachHeader,
    ) -> Result<&RustEachBindingPlan, CompileError> {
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
                    "rust_payload_coverage",
                    "missing RustEachBindingPlan for each region",
                )
            })
    }

    fn component(
        &self,
        name: &str,
        props: &[(String, PropValueIr)],
        parent: &TokenStream,
    ) -> Result<TokenStream, CompileError> {
        if !self
            .payload
            .components
            .iter()
            .any(|component| component.name == name)
        {
            return Err(error(
                "rust_payload_coverage",
                format!("missing component plan for `{name}`"),
            ));
        }
        let path = parse_path(name, "rust_component_path")?;
        let mut arguments = Vec::new();
        let mut seen = HashSet::new();
        for (name, value) in props {
            if !seen.insert(name.as_str()) {
                return Err(error(
                    "rust_ir_invalid",
                    format!("duplicate component prop `{name}`"),
                ));
            }
            let field = ident(name, "rust_component_prop")?;
            let value = match value {
                PropValueIr::Static(value) => quote!(::std::convert::Into::into(#value)),
                PropValueIr::Expr(expr) => {
                    let plan = self.template_plan(*expr)?;
                    if !plan.writes.is_empty()
                        || plan.reads.iter().any(|symbol| {
                            matches!(
                                self.symbol_kind(*symbol),
                                Some(ReactiveKind::Signal | ReactiveKind::Derived)
                            )
                        })
                    {
                        return Err(error(
                            "unsupported_reactive_component_prop",
                            format!(
                                "component prop `{name}` depends on reactive signal or derived state"
                            ),
                        ));
                    }
                    let value = self.template_expression(*expr)?;
                    quote!(::std::clone::Clone::clone(&(#value)))
                }
            };
            arguments.push(quote!(#field: #value));
        }
        let props = if arguments.is_empty() {
            quote!(#path::Props::default())
        } else {
            quote!(#path::Props { #(#arguments),* })
        };
        Ok(quote!(#path::mount(rt, #parent, #props);))
    }

    fn template_plan(&self, expr: ExprId) -> Result<&RustTemplateExprPlan, CompileError> {
        self.expression(expr).ok_or_else(|| {
            error(
                "rust_payload_coverage",
                format!("missing Rust expression plan for expression {}", expr.0),
            )
        })
    }

    fn template_expression(&self, expr: ExprId) -> Result<TokenStream, CompileError> {
        rewrite_template_expression(self.template_plan(expr)?, &self.names)
    }

    fn expression(&self, expr: ExprId) -> Option<&RustTemplateExprPlan> {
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

fn validate_options(options: &EmitOptions) -> Result<(), CompileError> {
    if options.module_name.is_empty()
        || options.module_name == "_"
        || options.module_name.starts_with("r#")
        || options.module_name.contains(['/', '\\', '.', ':'])
        || syn::parse_str::<Ident>(&options.module_name).is_err()
    {
        return Err(error(
            "rust_module_name",
            "module_name must be a single non-keyword Rust identifier",
        ));
    }
    if options.emit_source_maps {
        return Err(error(
            "rust_source_maps_unsupported",
            "Rust source maps are not supported yet",
        ));
    }
    match options.mode {
        RenderMode::Client => Ok(()),
        RenderMode::Ssr => Err(error(
            "rust_ssr_unsupported",
            "Rust SSR emission is not supported yet",
        )),
        RenderMode::Hydrate => Err(error(
            "rust_hydrate_unsupported",
            "Rust hydration emission is not supported yet",
        )),
    }
}

fn validate_accesses(
    source: &str,
    accesses: &[RustAccessPlan],
    code: &str,
) -> Result<(), CompileError> {
    for access in accesses {
        validate_span(source, access.span, code)?;
        validate_span(source, access.target_span, code)?;
        if access.span.start < access.target_span.start || access.span.end > access.target_span.end
        {
            return Err(error(
                code,
                "reactive access root is outside its target span",
            ));
        }
    }
    Ok(())
}

fn validate_key_accesses(
    source: &str,
    accesses: &[RustKeyAccessPlan],
    code: &str,
) -> Result<(), CompileError> {
    for access in accesses {
        validate_span(source, access.span, code)?;
        validate_span(source, access.target_span, code)?;
        if access.span.start < access.target_span.start || access.span.end > access.target_span.end
        {
            return Err(error(
                code,
                "each key access root is outside its target span",
            ));
        }
    }
    Ok(())
}

fn validate_span(source: &str, span: svelte_ast::Span, code: &str) -> Result<(), CompileError> {
    if span.start > span.end
        || span.end > source.len()
        || !source.is_char_boundary(span.start)
        || !source.is_char_boundary(span.end)
    {
        return Err(error(
            code,
            "payload access span is outside its expression source",
        ));
    }
    Ok(())
}

fn same_symbols(left: &[SymbolId], right: &[SymbolId]) -> bool {
    let left: HashSet<_> = left.iter().collect();
    let right: HashSet<_> = right.iter().collect();
    left == right
}

fn effect_returns_unit(source: &str) -> Result<bool, CompileError> {
    let tokens = source.parse::<TokenStream>().map_err(|error| {
        CompileError::new(format!("invalid Rust effect body: {error}"))
            .with_code("rust_effect_syntax")
    })?;
    let block = syn::parse2::<syn::Block>(quote!({ #tokens })).map_err(|error| {
        CompileError::new(format!("invalid Rust effect body: {error}"))
            .with_code("rust_effect_syntax")
    })?;
    Ok(!matches!(block.stmts.last(), Some(Stmt::Expr(_, None))))
}

fn parse_item(source: &str, code: &str) -> Result<Item, CompileError> {
    syn::parse_str::<Item>(source).map_err(|error| {
        CompileError::new(format!("invalid Rust item `{source}`: {error}")).with_code(code)
    })
}

fn parse_import(import: &RustImportPlan) -> Result<Item, CompileError> {
    match parse_item(&import.source, "rust_payload_invalid")? {
        Item::Use(item) => Ok(Item::Use(item)),
        _ => Err(error(
            "rust_payload_invalid",
            "RustImportPlan source is not a use item",
        )),
    }
}

fn parse_statement(source: &str) -> Result<Stmt, CompileError> {
    let tokens = source.parse::<TokenStream>().map_err(|error| {
        CompileError::new(format!("invalid Rust statement `{source}`: {error}"))
            .with_code("rust_payload_invalid")
    })?;
    let block = syn::parse2::<syn::Block>(quote!({ #tokens })).map_err(|error| {
        CompileError::new(format!("invalid Rust statement `{source}`: {error}"))
            .with_code("rust_payload_invalid")
    })?;
    if block.stmts.len() != 1 {
        return Err(error(
            "rust_payload_invalid",
            "raw instance plan must contain exactly one statement",
        ));
    }
    Ok(block.stmts.into_iter().next().expect("one statement"))
}

fn parse_path(source: &str, code: &str) -> Result<Path, CompileError> {
    syn::parse_str::<Path>(source).map_err(|error| {
        CompileError::new(format!("invalid Rust path `{source}`: {error}")).with_code(code)
    })
}

fn ident(source: &str, code: &str) -> Result<Ident, CompileError> {
    syn::parse_str::<Ident>(source).map_err(|error| {
        CompileError::new(format!("invalid Rust identifier `{source}`: {error}")).with_code(code)
    })
}

fn node_variable(id: NodeId) -> Ident {
    format_ident!("__svelte_node_{}", id.0)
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

fn region_anchor(region: &RegionIr) -> NodeId {
    match region {
        RegionIr::If { anchor, .. } | RegionIr::Each { anchor, .. } => *anchor,
    }
}

fn binding_target(binding: &BindingIr) -> NodeId {
    match binding {
        BindingIr::Text { target, .. }
        | BindingIr::Attr { target, .. }
        | BindingIr::ClassToggle { target, .. }
        | BindingIr::ClassExpr { target, .. } => *target,
    }
}

struct PatternRenamer {
    renames: HashMap<String, Ident>,
}

impl VisitMut for PatternRenamer {
    fn visit_pat_ident_mut(&mut self, pattern: &mut syn::PatIdent) {
        if let Some(replacement) = self.renames.get(&pattern.ident.to_string()) {
            pattern.ident = replacement.clone();
        }
        visit_mut::visit_pat_ident_mut(self, pattern);
    }
}

fn local_names(pattern: &syn::Pat) -> Vec<String> {
    fn visit(pattern: &syn::Pat, output: &mut Vec<String>) {
        match pattern {
            syn::Pat::Ident(ident) => output.push(ident.ident.to_string()),
            syn::Pat::Type(typed) => visit(&typed.pat, output),
            syn::Pat::Reference(reference) => visit(&reference.pat, output),
            syn::Pat::Tuple(tuple) => tuple
                .elems
                .iter()
                .for_each(|element| visit(element, output)),
            syn::Pat::TupleStruct(tuple) => tuple
                .elems
                .iter()
                .for_each(|element| visit(element, output)),
            syn::Pat::Struct(structure) => structure
                .fields
                .iter()
                .for_each(|field| visit(&field.pat, output)),
            _ => {}
        }
    }
    let mut output = Vec::new();
    visit(pattern, &mut output);
    output
}

fn error(code: &str, message: impl Into<String>) -> CompileError {
    CompileError::new(message).with_code(code)
}
