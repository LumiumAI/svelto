use std::collections::HashMap;

use proc_macro2::{TokenStream, TokenTree};
use quote::{ToTokens, quote};
use syn::spanned::Spanned;
use syn::visit::Visit;
use syn::{Block, Expr, File, Item, Local, Macro, Pat, PatType, Stmt, UseTree};

use svelte_ast::{
    CompileError, Diagnostic, ExprId, ExprTable, Node, ReactiveKind, ReactiveSymbol, ScriptInfo,
    Span, SymbolId, TemplateAst,
};

use crate::RustFrontend;
use crate::imports::collect_imports;
use crate::payload::{
    ExpressionProjection, RustComponentPlan, RustDerivedPlan, RustEachBindingPlan, RustEffectPlan,
    RustExpressionPlan, RustInstanceItemPlan, RustItemPlan, RustKeyAccessPlan,
    RustKeyExpressionPlan, RustPropPlan, RustScopeKind, RustScopePlan, RustScriptPayload,
    RustStatePlan, RustTemplateExprPlan,
};
use crate::scope::{Binding, Scope, ScopeVisitor, SymbolTable};
use crate::source::{
    SourceMap, binding_plans, item_plan, local_mutable, local_type, macro_name, macro_tokens,
    parse_pattern, pattern_bindings, stmt_plan, token_stream_span, type_name,
    without_trailing_comma,
};

pub(crate) fn analyze(
    frontend: &RustFrontend,
    module_script: Option<&str>,
    instance_script: Option<&str>,
    exprs: &ExprTable,
) -> Result<ScriptInfo, CompileError> {
    exprs.validate()?;
    let mut analyzer = Analyzer::new(frontend, module_script, instance_script, 0, 0);
    analyzer.analyze_scripts()?;
    analyzer.finish(exprs, None)
}

pub(crate) fn analyze_source(
    frontend: &RustFrontend,
    source: &str,
    source_name: &str,
    module_script: Option<&str>,
    instance_script: Option<&str>,
    exprs: &ExprTable,
) -> Result<ScriptInfo, CompileError> {
    exprs.validate()?;
    let parsed = svelte_parser::parse_named(source, source_name, frontend)
        .map_err(|error| CompileError::from(error).with_code("rust_template_parse"))?;
    let module_base = parsed
        .ast
        .module_script
        .as_ref()
        .filter(|block| module_script == Some(block.content.as_str()))
        .map_or(0, |block| block.content_span.start);
    let instance_base = parsed
        .ast
        .instance_script
        .as_ref()
        .filter(|block| instance_script == Some(block.content.as_str()))
        .map_or(0, |block| block.content_span.start);
    let mut analyzer = Analyzer::new(
        frontend,
        module_script,
        instance_script,
        module_base,
        instance_base,
    );
    analyzer.analyze_scripts()?;
    analyzer.finish(exprs, Some(&parsed.ast))
}

struct TemplateProjection {
    expression: RustExpressionPlan,
    reads: Vec<SymbolId>,
    writes: Vec<SymbolId>,
    warnings: Vec<Diagnostic>,
}

struct Analyzer<'a> {
    _frontend: &'a RustFrontend,
    module_source: &'a str,
    instance_source: &'a str,
    module_map: SourceMap,
    instance_map: SourceMap,
    module_base: usize,
    instance_base: usize,
    module_scope: Scope,
    root_scope: Scope,
    symbols: SymbolTable,
    module_items: Vec<RustItemPlan>,
    imports: Vec<crate::payload::RustImportPlan>,
    props: Vec<RustPropPlan>,
    instance_items: Vec<RustInstanceItemPlan>,
    warnings: Vec<Diagnostic>,
    components: Vec<RustComponentPlan>,
    each_bindings: Vec<RustEachBindingPlan>,
    scopes: Vec<RustScopePlan>,
    next_scope_id: u32,
}

impl<'a> Analyzer<'a> {
    fn new(
        frontend: &'a RustFrontend,
        module_script: Option<&'a str>,
        instance_script: Option<&'a str>,
        module_base: usize,
        instance_base: usize,
    ) -> Self {
        let module_source = module_script.unwrap_or("");
        let instance_source = instance_script.unwrap_or("");
        Self {
            _frontend: frontend,
            module_source,
            instance_source,
            module_map: SourceMap::new(module_source),
            instance_map: SourceMap::new(instance_source),
            module_base,
            instance_base,
            module_scope: Scope::new(),
            root_scope: Scope::new(),
            symbols: SymbolTable::new(),
            module_items: Vec::new(),
            imports: Vec::new(),
            props: Vec::new(),
            instance_items: Vec::new(),
            warnings: Vec::new(),
            components: Vec::new(),
            each_bindings: Vec::new(),
            scopes: Vec::new(),
            next_scope_id: 2,
        }
    }

    fn analyze_scripts(&mut self) -> Result<(), CompileError> {
        if !self.module_source.is_empty() {
            let tokens = self.module_source.parse::<TokenStream>().map_err(|error| {
                self.syn_error(error, &self.module_map, self.module_base, "module")
            })?;
            let file = syn::parse2::<File>(tokens).map_err(|error| {
                self.syn_error(error, &self.module_map, self.module_base, "module")
            })?;
            self.predeclare_module(&file);
            self.module_items = file
                .items
                .iter()
                .map(|item| item_plan(item, &self.module_map, self.module_base))
                .collect();
        }

        self.root_scope = self.module_scope.clone();
        if !self.instance_source.is_empty() {
            let tokens = self
                .instance_source
                .parse::<TokenStream>()
                .map_err(|error| {
                    self.syn_error(error, &self.instance_map, self.instance_base, "instance")
                })?;
            let block = syn::parse2::<Block>(quote!({ #tokens })).map_err(|error| {
                self.syn_error(error, &self.instance_map, self.instance_base, "instance")
            })?;
            self.predeclare_instance(&block);
            for stmt in &block.stmts {
                self.analyze_instance_stmt(stmt)?;
            }
        }
        Ok(())
    }

    fn predeclare_module(&mut self, file: &File) {
        for item in &file.items {
            if let Some(name) = crate::source::item_name(item) {
                self.module_scope.declare(Binding {
                    name,
                    symbol: None,
                    mutable: matches!(item, Item::Static(static_item) if matches!(static_item.mutability, syn::StaticMutability::Mut(_))),
                    span: self.map_item_span(item, &self.module_map, self.module_base),
                });
            }
        }
        for item in &file.items {
            if let Item::Use(use_item) = item {
                self.collect_item_imports(
                    &use_item.tree,
                    item_plan(item, &self.module_map, self.module_base),
                    true,
                );
            }
        }
    }

    fn predeclare_instance(&mut self, block: &Block) {
        for stmt in &block.stmts {
            if let Stmt::Item(item) = stmt {
                if let Some(name) = crate::source::item_name(item) {
                    self.root_scope.declare(Binding {
                        name,
                        symbol: None,
                        mutable: matches!(item, Item::Static(static_item) if matches!(static_item.mutability, syn::StaticMutability::Mut(_))),
                        span: self.map_stmt_span(stmt),
                    });
                }
            }
        }
        for stmt in &block.stmts {
            if let Stmt::Item(Item::Use(use_item)) = stmt {
                self.collect_item_imports(
                    &use_item.tree,
                    stmt_plan(stmt, &self.instance_map, self.instance_base),
                    false,
                );
            }
        }
    }

    fn collect_item_imports(&mut self, tree: &UseTree, item: RustItemPlan, module: bool) {
        let collected = collect_imports(tree, item.source, item.span);
        for import in collected {
            if import.kind == crate::payload::RustImportKind::Named
                && import.name != "_"
                && import.name != "*"
            {
                let binding = Binding {
                    name: import.name.clone(),
                    symbol: None,
                    mutable: false,
                    span: import.span,
                };
                if module {
                    self.module_scope.declare(binding);
                } else {
                    self.root_scope.declare(binding);
                }
            }
            self.imports.push(import);
        }
    }

    fn analyze_instance_stmt(&mut self, stmt: &Stmt) -> Result<(), CompileError> {
        let raw = stmt_plan(stmt, &self.instance_map, self.instance_base);
        match stmt {
            Stmt::Local(local) => self.analyze_local(local, raw)?,
            Stmt::Item(Item::Macro(mac)) if macro_name(&mac.mac).as_deref() == Some("props") => {
                self.analyze_props(&mac.mac, raw)?;
            }
            Stmt::Item(Item::Macro(mac)) if macro_name(&mac.mac).as_deref() == Some("effect") => {
                self.analyze_effect(&mac.mac, raw)?;
            }
            Stmt::Macro(mac) if macro_name(&mac.mac).as_deref() == Some("props") => {
                self.analyze_props(&mac.mac, raw)?;
            }
            Stmt::Macro(mac) if macro_name(&mac.mac).as_deref() == Some("effect") => {
                self.analyze_effect(&mac.mac, raw)?;
            }
            Stmt::Item(item) => {
                self.analyze_ordinary_item(item, raw.span.start)?;
                self.instance_items.push(RustInstanceItemPlan::Raw(raw));
            }
            Stmt::Expr(expr, _) => {
                let (source, start) = self.expr_source(expr);
                let (_details, warnings) =
                    self.analyze_expr_source(&source, start, self.root_scope.clone())?;
                self.warnings.extend(warnings);
                self.instance_items.push(RustInstanceItemPlan::Raw(raw));
            }
            Stmt::Macro(_) => {
                self.instance_items.push(RustInstanceItemPlan::Raw(raw));
            }
        }
        Ok(())
    }

    fn analyze_local(&mut self, local: &Local, raw: RustItemPlan) -> Result<(), CompileError> {
        let Some(init) = &local.init else {
            self.declare_ordinary_pattern(&local.pat);
            self.instance_items.push(RustInstanceItemPlan::Raw(raw));
            return Ok(());
        };
        if let Expr::Macro(mac) = init.expr.as_ref() {
            let name = macro_name(&mac.mac).unwrap_or_default();
            if name == "state" || name == "derived" {
                let bindings = pattern_bindings(&local.pat);
                if bindings.len() != 1 {
                    return Err(self.error(
                        "invalid_reactive_binding",
                        format!("`{name}!` requires one named Rust binding"),
                        raw.span,
                    ));
                }
                let binding = &bindings[0];
                let argument_tokens = without_trailing_comma(macro_tokens(&mac.mac));
                let (argument_source, argument_start) =
                    self.token_source(&argument_tokens, &self.instance_map, self.instance_base);
                let (expression, warnings) = self.analyze_expr_source(
                    &argument_source,
                    argument_start,
                    self.root_scope.clone(),
                )?;
                self.warnings.extend(warnings);
                let type_name = local_type(local).map(type_name);
                let declaration_span =
                    self.offset_proc_span(binding.span, &self.instance_map, self.instance_base);
                let mutable = name == "state" && local_mutable(local);
                let kind = if name == "state" {
                    ReactiveKind::Signal
                } else {
                    ReactiveKind::Derived
                };
                let symbol = self.allocate_symbol(
                    binding.name.clone(),
                    kind,
                    mutable,
                    type_name.clone(),
                    declaration_span,
                );
                self.root_scope.declare(Binding {
                    name: binding.name.clone(),
                    symbol: Some(symbol),
                    mutable,
                    span: declaration_span,
                });
                if name == "state" {
                    self.instance_items
                        .push(RustInstanceItemPlan::State(RustStatePlan {
                            name: binding.name.clone(),
                            symbol,
                            mutable,
                            type_name,
                            initial: expression,
                            source: raw.source,
                            span: raw.span,
                        }));
                } else {
                    self.instance_items
                        .push(RustInstanceItemPlan::Derived(RustDerivedPlan {
                            name: binding.name.clone(),
                            symbol,
                            type_name,
                            expression,
                            source: raw.source,
                            span: raw.span,
                        }));
                }
                return Ok(());
            }
        }

        let (source, start) = self.expr_source(&init.expr);
        let (_details, warnings) =
            self.analyze_expr_source(&source, start, self.root_scope.clone())?;
        self.warnings.extend(warnings);
        self.declare_ordinary_pattern(&local.pat);
        self.instance_items.push(RustInstanceItemPlan::Raw(raw));
        Ok(())
    }

    fn analyze_props(&mut self, mac: &Macro, raw: RustItemPlan) -> Result<(), CompileError> {
        let tokens = macro_tokens(mac);
        let mut declarations = Vec::new();
        for field_tokens in split_top_level(tokens, ',') {
            let field_tokens = without_trailing_comma(field_tokens);
            if field_tokens.is_empty() {
                continue;
            }
            let equals = top_level_punct(&field_tokens, '=');
            if equals.len() > 1 {
                return Err(self.error(
                    "invalid_prop_default",
                    "a prop declaration can contain at most one default expression",
                    raw.span,
                ));
            }
            let (left, default_tokens) = if let Some(index) = equals.first().copied() {
                let all: Vec<_> = field_tokens.clone().into_iter().collect();
                (
                    all[..index].iter().cloned().collect::<TokenStream>(),
                    without_trailing_comma(all[index + 1..].iter().cloned().collect()),
                )
            } else {
                (field_tokens.clone(), TokenStream::new())
            };
            let field = syn::parse2::<PatType>(left).map_err(|error| {
                self.syn_error(error, &self.instance_map, self.instance_base, "prop")
            })?;
            let Pat::Ident(ident) = field.pat.as_ref() else {
                return Err(self.error(
                    "invalid_prop_name",
                    "props require simple named fields",
                    raw.span,
                ));
            };
            if ident.mutability.is_some() || ident.subpat.is_some() {
                return Err(self.error(
                    "invalid_prop_name",
                    "props cannot use `mut` or `@` patterns",
                    raw.span,
                ));
            }
            let name = ident.ident.to_string();
            let ty_span =
                self.offset_proc_span(field.ty.span(), &self.instance_map, self.instance_base);
            let exact_type = self
                .instance_map
                .exact(relative_span(ty_span, self.instance_base));
            let default = if !equals.is_empty() {
                let (source, start) =
                    self.token_source(&default_tokens, &self.instance_map, self.instance_base);
                if source.trim().is_empty() {
                    return Err(self.error(
                        "invalid_prop_default",
                        format!("prop `{name}` has an empty default expression"),
                        raw.span,
                    ));
                }
                Some({
                    let (expression, warnings) =
                        self.analyze_expr_source(&source, start, self.root_scope.clone())?;
                    self.warnings.extend(warnings);
                    expression
                })
            } else {
                None
            };
            let field_end = default_tokens_span(&default_tokens)
                .map(|span| {
                    self.offset_proc_span(span, &self.instance_map, self.instance_base)
                        .end
                })
                .unwrap_or(ty_span.end);
            let field_start = self
                .offset_proc_span(ident.span(), &self.instance_map, self.instance_base)
                .start;
            let span = Span::new(field_start, field_end);
            let symbol = self.allocate_symbol(
                name.clone(),
                ReactiveKind::Prop,
                false,
                Some(exact_type.clone()),
                span,
            );
            self.root_scope.declare(Binding {
                name: name.clone(),
                symbol: Some(symbol),
                mutable: false,
                span,
            });
            declarations.push(RustPropPlan {
                name,
                type_name: exact_type,
                default,
                symbol,
                span,
            });
        }
        self.props.extend(declarations.iter().cloned());
        self.instance_items.push(RustInstanceItemPlan::Props {
            source: raw.source,
            declarations,
            span: raw.span,
        });
        Ok(())
    }

    fn analyze_effect(&mut self, mac: &Macro, raw: RustItemPlan) -> Result<(), CompileError> {
        let tokens = without_trailing_comma(macro_tokens(mac));
        let (source, start) = self.token_source(&tokens, &self.instance_map, self.instance_base);
        let (body, warnings) =
            self.analyze_statement_source(&source, start, self.root_scope.clone())?;
        self.warnings.extend(warnings);
        self.instance_items
            .push(RustInstanceItemPlan::Effect(RustEffectPlan {
                source: raw.source,
                body,
                span: raw.span,
            }));
        Ok(())
    }

    fn analyze_ordinary_item(&mut self, item: &Item, _base: usize) -> Result<(), CompileError> {
        let mut visitor = ScopeVisitor::new(
            self.module_scope.clone(),
            self.module_scope.clone(),
            &self.instance_map,
            self.instance_base,
            &self.symbols,
        );
        visitor.visit_item(item);
        self.warnings.extend(visitor.finish().warnings);
        Ok(())
    }

    fn declare_ordinary_pattern(&mut self, pat: &Pat) {
        for binding in pattern_bindings(pat) {
            self.root_scope.declare(Binding {
                name: binding.name,
                symbol: None,
                mutable: binding.mutable,
                span: self.offset_proc_span(binding.span, &self.instance_map, self.instance_base),
            });
        }
    }

    fn analyze_expr_source(
        &self,
        source: &str,
        base: usize,
        scope: Scope,
    ) -> Result<(RustExpressionPlan, Vec<Diagnostic>), CompileError> {
        let map = SourceMap::new(source);
        let tokens = source
            .parse::<TokenStream>()
            .map_err(|error| self.syn_error(error, &map, base, "expression"))?;
        let expr = syn::parse2::<Expr>(without_trailing_comma(tokens))
            .map_err(|error| self.syn_error(error, &map, base, "expression"))?;
        let projection = self.project_expr(&expr, &map, base, scope);
        let warnings = projection.warnings.clone();
        Ok((
            RustExpressionPlan::from_projection(source.to_owned(), projection),
            warnings,
        ))
    }

    fn analyze_statement_source(
        &self,
        source: &str,
        base: usize,
        scope: Scope,
    ) -> Result<(RustExpressionPlan, Vec<Diagnostic>), CompileError> {
        let map = SourceMap::new(source);
        let tokens = source
            .parse::<TokenStream>()
            .map_err(|error| self.syn_error(error, &map, base, "effect"))?;
        let block = syn::parse2::<Block>(quote!({ #tokens }))
            .map_err(|error| self.syn_error(error, &map, base, "effect"))?;
        let mut visitor =
            ScopeVisitor::new(scope, self.module_scope.clone(), &map, base, &self.symbols);
        visitor.visit_block(&block);
        let projection = visitor.finish();
        let warnings = projection.warnings.clone();
        Ok((
            RustExpressionPlan::from_projection(source.to_owned(), projection),
            warnings,
        ))
    }

    fn project_expr(
        &self,
        expr: &Expr,
        map: &SourceMap,
        base: usize,
        scope: Scope,
    ) -> ExpressionProjection {
        let mut visitor =
            ScopeVisitor::new(scope, self.module_scope.clone(), map, base, &self.symbols);
        visitor.visit_expr(expr);
        visitor.finish()
    }

    fn finish(
        mut self,
        exprs: &ExprTable,
        template: Option<&TemplateAst>,
    ) -> Result<ScriptInfo, CompileError> {
        self.scopes.push(RustScopePlan {
            id: 0,
            parent: None,
            kind: RustScopeKind::Module,
            bindings: self.module_scope.declarations(),
        });
        self.scopes.push(RustScopePlan {
            id: 1,
            parent: Some(0),
            kind: RustScopeKind::Instance,
            bindings: self.root_scope.declarations(),
        });

        let mut expr_scopes = HashMap::new();
        if let Some(template) = template {
            self.collect_template_scopes(
                &template.body,
                self.root_scope.clone(),
                1,
                &template.source,
                &mut expr_scopes,
            )?;
        }

        let mut expressions = Vec::with_capacity(exprs.expressions.len());
        let mut reads = Vec::with_capacity(exprs.expressions.len());
        let mut writes = Vec::with_capacity(exprs.expressions.len());
        for expression in exprs.iter() {
            let scope = expr_scopes
                .get(&expression.id)
                .cloned()
                .unwrap_or_else(|| self.root_scope.clone());
            let projection =
                self.project_expr_plan(&expression.source, expression.span.start, scope)?;
            self.warnings.extend(projection.warnings);
            expressions.push(RustTemplateExprPlan {
                expr_id: expression.id,
                span: expression.span,
                context: expression.context,
                expression: projection.expression,
            });
            reads.push((expression.id, projection.reads));
            writes.push((expression.id, projection.writes));
        }

        for each in &mut self.each_bindings {
            let Some(key_id) = each.key else {
                continue;
            };
            let Some(expression) = expressions.iter().find(|plan| plan.expr_id == key_id) else {
                continue;
            };
            if !expression.writes.is_empty() {
                return Err(CompileError::at(
                    "an each key callback cannot write reactive values",
                    expression.span,
                )
                .with_code("invalid_each_key_write"));
            }
            let mut item_symbols = std::collections::BTreeSet::new();
            item_symbols.insert(each.item_signal.0);
            if let Some(index) = each.index_signal {
                item_symbols.insert(index.0);
            }
            for binding in &each.bindings {
                if let Some(symbol) = binding.symbol {
                    item_symbols.insert(symbol.0);
                }
            }
            let outer_reads = expression
                .reads
                .iter()
                .copied()
                .filter(|symbol| !item_symbols.contains(&symbol.0))
                .collect();
            let mut item_accesses = Vec::new();
            for access in &expression.accesses {
                if !item_symbols.contains(&access.symbol.0) {
                    continue;
                }
                if each.index_signal == Some(access.symbol) {
                    return Err(CompileError::at(
                        "an each key callback runs before the index signal exists",
                        expression.span,
                    )
                    .with_code("invalid_each_key_index"));
                }
                if access.kind != crate::payload::RustAccessKind::Read {
                    return Err(CompileError::at(
                        "an each key callback can only read the raw item",
                        expression.span,
                    )
                    .with_code("invalid_each_key_write"));
                }
                item_accesses.push(RustKeyAccessPlan {
                    symbol: access.symbol,
                    span: access.span,
                    target_span: access.target_span,
                    field_path: access.field_path.clone(),
                });
            }
            each.key_plan = Some(RustKeyExpressionPlan {
                expr_id: key_id,
                source: expression.source.clone(),
                outer_reads,
                item_accesses,
            });
        }

        self.scopes.sort_by_key(|scope| scope.id);
        self.warnings.sort_by(|left, right| {
            left.span
                .map(|span| (span.start, span.end))
                .cmp(&right.span.map(|span| (span.start, span.end)))
                .then(left.code.cmp(&right.code))
                .then(left.message.cmp(&right.message))
        });
        let payload = RustScriptPayload {
            version: crate::payload::RUST_SCRIPT_PAYLOAD_VERSION,
            module_source: self.module_source.to_owned(),
            module_items: self.module_items,
            imports: self.imports,
            components: self.components,
            props: self.props,
            instance_items: self.instance_items,
            expressions,
            each_bindings: self.each_bindings,
            scopes: self.scopes,
        };
        let host_data = payload
            .to_bytes()
            .map_err(|error| CompileError::new(error.to_string()))?;
        let info = ScriptInfo {
            lang_id: "rs".to_owned(),
            reactive_symbols: self.symbols.symbols,
            expr_reads: reads,
            expr_writes: writes,
            host_data,
            warnings: self.warnings,
        };
        info.validate(exprs)?;
        Ok(info)
    }

    fn project_expr_plan(
        &self,
        source: &str,
        base: usize,
        scope: Scope,
    ) -> Result<TemplateProjection, CompileError> {
        let map = SourceMap::new(source);
        let tokens = source
            .parse::<TokenStream>()
            .map_err(|error| self.syn_error(error, &map, base, "template expression"))?;
        let expr = syn::parse2::<Expr>(without_trailing_comma(tokens))
            .map_err(|error| self.syn_error(error, &map, base, "template expression"))?;
        let projection = self.project_expr(&expr, &map, base, scope);
        let expression = RustExpressionPlan::from_projection(source.to_owned(), projection.clone());
        let reads = expression.reads.clone();
        let writes = expression.writes.clone();
        Ok(TemplateProjection {
            expression,
            reads,
            writes,
            warnings: projection.warnings,
        })
    }

    fn collect_template_scopes(
        &mut self,
        nodes: &[Node],
        scope: Scope,
        parent_scope: u32,
        source: &str,
        output: &mut HashMap<ExprId, Scope>,
    ) -> Result<(), CompileError> {
        for node in nodes {
            match node {
                Node::Expression { expr, .. } => {
                    output.insert(*expr, scope.clone());
                }
                Node::Element(element) => {
                    for attribute in &element.attributes {
                        self.map_attribute(attribute, &scope, output);
                    }
                    self.collect_template_scopes(
                        &element.children,
                        scope.clone(),
                        parent_scope,
                        source,
                        output,
                    )?;
                }
                Node::Component(component) => {
                    for attribute in &component.attributes {
                        self.map_attribute(attribute, &scope, output);
                    }
                    self.components.push(RustComponentPlan {
                        name: component.name.clone(),
                        import_path: self
                            .imports
                            .iter()
                            .find(|import| {
                                import.name == component.name
                                    && import.kind == crate::payload::RustImportKind::Named
                            })
                            .map(|import| import.path.clone()),
                        span: component.span,
                    });
                    self.collect_template_scopes(
                        &component.children,
                        scope.clone(),
                        parent_scope,
                        source,
                        output,
                    )?;
                }
                Node::If(if_node) => {
                    for branch in &if_node.branches {
                        if let Some(condition) = branch.condition {
                            output.insert(condition, scope.clone());
                        }
                        self.collect_template_scopes(
                            &branch.body,
                            scope.clone(),
                            parent_scope,
                            source,
                            output,
                        )?;
                    }
                }
                Node::Each(each) => {
                    output.insert(each.header.iterable, scope.clone());
                    let pattern_source = slice_source(source, each.header.item_pattern);
                    let pattern = parse_pattern(pattern_source).map_err(|error| {
                        CompileError::at(
                            format!("invalid Rust each item pattern: {error}"),
                            each.header.item_pattern,
                        )
                        .with_code("invalid_each_pattern")
                    })?;
                    let pattern_map = SourceMap::new(pattern_source);
                    let mut bindings =
                        binding_plans(&pattern, &pattern_map, each.header.item_pattern.start, None);
                    let simple_item_pattern = matches!(pattern, Pat::Ident(_));
                    let item_signal_name = bindings
                        .first()
                        .map(|binding| binding.name.clone())
                        .unwrap_or_else(|| format!("__svelte_each_item_{}", self.next_scope_id));
                    let item_signal = self.allocate_symbol(
                        item_signal_name,
                        ReactiveKind::Signal,
                        false,
                        None,
                        each.header.item_pattern,
                    );
                    if simple_item_pattern {
                        for binding in &mut bindings {
                            binding.symbol = Some(item_signal);
                        }
                    } else {
                        for binding in &mut bindings {
                            let symbol = self.allocate_symbol(
                                binding.name.clone(),
                                ReactiveKind::Signal,
                                false,
                                None,
                                binding.span,
                            );
                            binding.symbol = Some(symbol);
                        }
                    }

                    let index_binding = each
                        .header
                        .index_binding
                        .map(|span| slice_source(source, span).to_owned());
                    let mut index_signal = None;
                    if let Some(span) = each.header.index_binding {
                        let index_source = slice_source(source, span);
                        let index_pattern = parse_pattern(index_source).map_err(|error| {
                            CompileError::at(
                                format!("invalid Rust each index pattern: {error}"),
                                span,
                            )
                            .with_code("invalid_each_pattern")
                        })?;
                        let mut index_bindings = binding_plans(
                            &index_pattern,
                            &SourceMap::new(index_source),
                            span.start,
                            None,
                        );
                        let symbol = self.allocate_symbol(
                            index_bindings
                                .first()
                                .map(|binding| binding.name.clone())
                                .unwrap_or_else(|| {
                                    format!("__svelte_each_index_{}", self.next_scope_id)
                                }),
                            ReactiveKind::Signal,
                            false,
                            None,
                            span,
                        );
                        for binding in &mut index_bindings {
                            binding.symbol = Some(symbol);
                        }
                        index_signal = Some(symbol);
                        bindings.extend(index_bindings);
                    }
                    let scope_id = self.next_scope_id;
                    self.next_scope_id = self.next_scope_id.wrapping_add(1);
                    self.scopes.push(RustScopePlan {
                        id: scope_id,
                        parent: Some(parent_scope),
                        kind: RustScopeKind::Each,
                        bindings: bindings.clone(),
                    });
                    self.each_bindings.push(RustEachBindingPlan {
                        iterable: each.header.iterable,
                        item_pattern: pattern_source.to_owned(),
                        item_pattern_span: each.header.item_pattern,
                        item_signal,
                        index_binding,
                        index_binding_span: each.header.index_binding,
                        index_signal,
                        key: each.header.key,
                        key_plan: None,
                        bindings,
                        scope_id,
                    });
                    let mut child_scope = scope.clone();
                    child_scope.push();
                    for binding in &self.each_bindings.last().expect("just pushed").bindings {
                        child_scope.declare(Binding {
                            name: binding.name.clone(),
                            symbol: binding.symbol,
                            mutable: binding.mutable,
                            span: binding.span,
                        });
                    }
                    if let Some(key) = each.header.key {
                        output.insert(key, child_scope.clone());
                    }
                    self.collect_template_scopes(
                        &each.body,
                        child_scope,
                        scope_id,
                        source,
                        output,
                    )?;
                    if let Some(fallback) = &each.fallback {
                        self.collect_template_scopes(
                            fallback,
                            scope.clone(),
                            parent_scope,
                            source,
                            output,
                        )?;
                    }
                }
                Node::Text { .. } | Node::Comment { .. } => {}
            }
        }
        Ok(())
    }

    fn map_attribute(
        &self,
        attribute: &svelte_ast::Attribute,
        scope: &Scope,
        output: &mut HashMap<ExprId, Scope>,
    ) {
        let expr = match attribute {
            svelte_ast::Attribute::Static { .. } => None,
            svelte_ast::Attribute::Expression { value, .. }
            | svelte_ast::Attribute::Shorthand { value, .. }
            | svelte_ast::Attribute::Event { handler: value, .. }
            | svelte_ast::Attribute::Spread { value, .. } => Some(*value),
            svelte_ast::Attribute::Directive { value, .. } => *value,
        };
        if let Some(expr) = expr {
            output.insert(expr, scope.clone());
        }
    }

    fn allocate_symbol(
        &mut self,
        name: String,
        kind: ReactiveKind,
        mutable: bool,
        type_name: Option<String>,
        span: Span,
    ) -> SymbolId {
        let id = SymbolId(self.symbols.symbols.len() as u32);
        self.symbols.allocate(ReactiveSymbol {
            id,
            name,
            kind,
            mutable,
            type_name,
            declaration_span: Some(span),
        })
    }

    fn expr_source(&self, expr: &Expr) -> (String, usize) {
        self.token_source(
            &expr.to_token_stream(),
            &self.instance_map,
            self.instance_base,
        )
    }

    fn token_source(&self, tokens: &TokenStream, map: &SourceMap, base: usize) -> (String, usize) {
        if let Some(span) = token_stream_span(tokens) {
            let local = map.span(span);
            let source = map.slice(local).unwrap_or("").to_owned();
            if !source.is_empty() {
                return (source, base + local.start);
            }
        }
        (tokens.to_string(), base)
    }

    fn offset_proc_span(&self, span: proc_macro2::Span, map: &SourceMap, base: usize) -> Span {
        let local = map.span(span);
        Span::new(base + local.start, base + local.end)
    }

    fn map_item_span(&self, item: &Item, map: &SourceMap, base: usize) -> Span {
        token_stream_span(&item.to_token_stream())
            .map(|span| self.offset_proc_span(span, map, base))
            .unwrap_or(Span::new(base, base))
    }

    fn map_stmt_span(&self, stmt: &Stmt) -> Span {
        token_stream_span(&stmt.to_token_stream())
            .map(|span| self.offset_proc_span(span, &self.instance_map, self.instance_base))
            .unwrap_or(Span::new(self.instance_base, self.instance_base))
    }

    fn syn_error(
        &self,
        error: impl Into<syn::Error>,
        map: &SourceMap,
        base: usize,
        description: &str,
    ) -> CompileError {
        let error = error.into();
        CompileError::at(
            format!("invalid Rust {description}: {error}"),
            self.offset_proc_span(error.span(), map, base),
        )
        .with_code("rust_syntax")
    }

    fn error(&self, code: &str, message: impl Into<String>, span: Span) -> CompileError {
        CompileError::at(message, span).with_code(code)
    }
}

fn split_top_level(tokens: TokenStream, separator: char) -> Vec<TokenStream> {
    let mut output = vec![Vec::new()];
    for token in tokens {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == separator => output.push(Vec::new()),
            token => output.last_mut().expect("segment").push(token),
        }
    }
    output
        .into_iter()
        .map(|segment| segment.into_iter().collect())
        .collect()
}

fn top_level_punct(tokens: &TokenStream, punct: char) -> Vec<usize> {
    tokens
        .clone()
        .into_iter()
        .enumerate()
        .filter_map(|(index, token)| match token {
            TokenTree::Punct(token) if token.as_char() == punct => Some(index),
            _ => None,
        })
        .collect()
}

fn default_tokens_span(tokens: &TokenStream) -> Option<proc_macro2::Span> {
    token_stream_span(tokens)
}

fn relative_span(span: Span, base: usize) -> Span {
    Span::new(
        span.start.saturating_sub(base),
        span.end.saturating_sub(base),
    )
}

fn slice_source(source: &str, span: Span) -> &str {
    source.get(span.start..span.end).unwrap_or_default()
}
