use std::collections::{BTreeSet, HashMap};

use full_moon::{
    LuaVersion,
    ast::{
        AnonymousFunction, Ast, Expression, Field, FunctionArgs, FunctionCall, LastStmt,
        LocalAssignment, Parameter, Stmt,
    },
    node::Node as FullMoonNode,
    parse_fallible,
    tokenizer::TokenReference,
};
use svelte_ast::{
    Attribute, CompileError, Diagnostic, ExprId, ExprTable, Node, ReactiveKind, ScriptInfo, Span,
    SymbolId, TemplateAst,
};

use crate::LuaFrontend;
use crate::payload::{
    LuaAccessKind, LuaComponentPlan, LuaDerivedPlan, LuaEffectPlan, LuaExpressionPlan,
    LuaInstanceItemPlan, LuaItemKind, LuaItemPlan, LuaPropPlan, LuaScriptPayload, LuaStatePlan,
    LuaTemplateExprPlan,
};
use crate::scope::{Binding, Projection, Scope, SymbolTable, Walker};

pub(crate) fn analyze(
    module_script: Option<&str>,
    instance_script: Option<&str>,
    exprs: &ExprTable,
) -> Result<ScriptInfo, CompileError> {
    exprs.validate()?;
    let mut analyzer = Analyzer::new(module_script, instance_script, 0, 0);
    analyzer.analyze_scripts()?;
    analyzer.finish(exprs, None)
}

pub(crate) fn analyze_source(
    source: &str,
    source_name: &str,
    module_script: Option<&str>,
    instance_script: Option<&str>,
    exprs: &ExprTable,
) -> Result<ScriptInfo, CompileError> {
    exprs.validate()?;
    let parsed = svelte_parser::parse_named(source, source_name, &LuaFrontend)
        .map_err(|error| CompileError::from(error).with_code("lua_template_parse"))?;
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
    let mut analyzer = Analyzer::new(module_script, instance_script, module_base, instance_base);
    analyzer.analyze_scripts()?;
    analyzer.finish(exprs, Some(&parsed.ast))
}

struct Analyzer<'a> {
    module_source: &'a str,
    instance_source: &'a str,
    module_base: usize,
    instance_base: usize,
    module_scope: Scope,
    root_scope: Scope,
    symbols: SymbolTable,
    module_items: Vec<LuaItemPlan>,
    components: Vec<LuaComponentPlan>,
    props: Vec<LuaPropPlan>,
    instance_items: Vec<LuaInstanceItemPlan>,
    warnings: Vec<Diagnostic>,
    require_paths: HashMap<String, String>,
    each_bindings: Vec<crate::payload::LuaEachBindingPlan>,
}

impl<'a> Analyzer<'a> {
    fn new(
        module_script: Option<&'a str>,
        instance_script: Option<&'a str>,
        module_base: usize,
        instance_base: usize,
    ) -> Self {
        Self {
            module_source: module_script.unwrap_or(""),
            instance_source: instance_script.unwrap_or(""),
            module_base,
            instance_base,
            module_scope: Scope::new(),
            root_scope: Scope::new(),
            symbols: SymbolTable::default(),
            module_items: Vec::new(),
            components: Vec::new(),
            props: Vec::new(),
            instance_items: Vec::new(),
            warnings: Vec::new(),
            require_paths: HashMap::new(),
            each_bindings: Vec::new(),
        }
    }

    fn analyze_scripts(&mut self) -> Result<(), CompileError> {
        if !self.module_source.is_empty() {
            let ast = parse_script(self.module_source, self.module_base, "module")?;
            for statement in ast.nodes().stmts() {
                self.module_statement(statement)?;
            }
            if let Some(LastStmt::Return(result)) = ast.nodes().last_stmt() {
                let raw = item_plan(
                    &LastStmt::Return(result.clone()),
                    self.module_source,
                    self.module_base,
                    LuaItemKind::Raw,
                    None,
                );
                self.check_module_last(
                    &LastStmt::Return(result.clone()),
                    self.module_scope.clone(),
                )?;
                self.module_items.push(raw);
            }
        }

        self.root_scope = self.module_scope.clone();
        self.root_scope.push();
        if !self.instance_source.is_empty() {
            let ast = parse_script(self.instance_source, self.instance_base, "instance")?;
            for statement in ast.nodes().stmts() {
                self.instance_statement(statement)?;
            }
            if let Some(last) = ast.nodes().last_stmt() {
                let raw = item_plan(
                    last,
                    self.instance_source,
                    self.instance_base,
                    LuaItemKind::Raw,
                    None,
                );
                self.check_instance_last(last, self.root_scope.clone())?;
                self.instance_items.push(LuaInstanceItemPlan::Raw(raw));
            }
        }
        Ok(())
    }

    fn module_statement(&mut self, statement: &Stmt) -> Result<(), CompileError> {
        let (kind, name) = require_plan(statement);
        let raw = item_plan(statement, self.module_source, self.module_base, kind, name);
        self.check_module_statement(statement, self.module_scope.clone())?;
        if raw.kind == LuaItemKind::Require
            && let Some(name) = &raw.name
            && let Some(path) = require_path(statement)
        {
            self.require_paths.insert(name.clone(), path);
        }
        self.module_items.push(raw);
        Ok(())
    }

    fn instance_statement(&mut self, statement: &Stmt) -> Result<(), CompileError> {
        if let Stmt::FunctionCall(call) = statement
            && let Some((builtin, args)) = builtin_call(call)
        {
            match builtin {
                "_props" => {
                    let raw = item_plan(
                        statement,
                        self.instance_source,
                        self.instance_base,
                        LuaItemKind::Raw,
                        None,
                    );
                    self.analyze_props(args, &raw)?;
                    return Ok(());
                }
                "_effect" => {
                    let raw = item_plan(
                        statement,
                        self.instance_source,
                        self.instance_base,
                        LuaItemKind::Raw,
                        None,
                    );
                    let body = self.single_argument(args, &raw.span, "_effect")?;
                    let expression = self.expression_plan(body, self.root_scope.clone())?;
                    self.instance_items
                        .push(LuaInstanceItemPlan::Effect(LuaEffectPlan {
                            source: raw.source,
                            body: expression,
                            span: raw.span,
                        }));
                    return Ok(());
                }
                _ => {}
            }
        }

        if let Stmt::LocalAssignment(local) = statement
            && local.expressions().len() == 1
            && let Some((builtin, args)) =
                builtin_expression(local.expressions().iter().next().expect("one expression"))
        {
            let raw = item_plan(
                statement,
                self.instance_source,
                self.instance_base,
                LuaItemKind::Raw,
                None,
            );
            match builtin {
                "_state" | "_derived" | "_props" if local.names().len() != 1 => {
                    return Err(self.error(
                        "invalid_lua_builtin",
                        format!("`{builtin}` requires exactly one local binding"),
                        raw.span,
                    ));
                }
                "_state" | "_derived" => {
                    self.analyze_reactive_local(local, builtin, args, raw)?;
                    return Ok(());
                }
                "_props" => {
                    self.analyze_props(args, &raw)?;
                    self.check_statement(statement, self.root_scope.clone(), self.instance_base)?;
                    self.instance_items.push(LuaInstanceItemPlan::Raw(raw));
                    return Ok(());
                }
                _ => {}
            }
        }

        let (kind, name) = require_plan(statement);
        let raw = item_plan(
            statement,
            self.instance_source,
            self.instance_base,
            kind,
            name,
        );
        self.check_statement(statement, self.root_scope.clone(), self.instance_base)?;
        if raw.kind == LuaItemKind::Require
            && let Some(name) = &raw.name
            && let Some(path) = require_path(statement)
        {
            self.require_paths.insert(name.clone(), path);
        }
        self.instance_items.push(LuaInstanceItemPlan::Raw(raw));
        Ok(())
    }

    fn analyze_reactive_local(
        &mut self,
        local: &LocalAssignment,
        builtin: &str,
        args: &FunctionArgs,
        raw: LuaItemPlan,
    ) -> Result<(), CompileError> {
        let name = local.names().iter().next().expect("one name").clone();
        self.check_binding_name(&name, raw.span)?;
        let argument = self.single_argument(args, &raw.span, builtin)?;
        let expression = if builtin == "_derived" {
            let Expression::Function(function) = argument else {
                return Err(self.error(
                    "invalid_lua_derived",
                    "`_derived` requires a function",
                    raw.span,
                ));
            };
            let value = simple_return(function).ok_or_else(|| {
                self.error(
                    "invalid_lua_derived",
                    "`_derived` currently requires a function with one final return expression",
                    raw.span,
                )
            })?;
            let scope = self.derived_scope(function, self.root_scope.clone(), raw.span)?;
            self.expression_plan(value, scope)?
        } else {
            self.expression_plan(argument, self.root_scope.clone())?
        };
        let symbol = self.symbols.allocate(
            name.token().to_string(),
            if builtin == "_state" {
                ReactiveKind::Signal
            } else {
                ReactiveKind::Derived
            },
            builtin == "_state",
            None,
            self.token_span(&name, self.instance_base),
        );
        self.root_scope.declare(Binding {
            name: name.token().to_string(),
            symbol: Some(symbol),
        });
        if builtin == "_state" {
            self.instance_items
                .push(LuaInstanceItemPlan::State(LuaStatePlan {
                    name: name.token().to_string(),
                    symbol,
                    mutable: true,
                    type_name: None,
                    initial: expression,
                    source: raw.source,
                    span: raw.span,
                }));
        } else {
            self.instance_items
                .push(LuaInstanceItemPlan::Derived(LuaDerivedPlan {
                    name: name.token().to_string(),
                    symbol,
                    type_name: None,
                    expression,
                    source: raw.source,
                    span: raw.span,
                }));
        }
        Ok(())
    }

    fn derived_scope(
        &self,
        function: &AnonymousFunction,
        mut scope: Scope,
        fallback: Span,
    ) -> Result<Scope, CompileError> {
        scope.push();
        for parameter in function.body().parameters() {
            if let Parameter::Name(name) = parameter {
                self.check_binding_name(name, fallback)?;
                scope.declare(Binding {
                    name: name.token().to_string(),
                    symbol: None,
                });
            }
        }
        Ok(scope)
    }

    fn analyze_props(
        &mut self,
        args: &FunctionArgs,
        raw: &LuaItemPlan,
    ) -> Result<(), CompileError> {
        let table = match args {
            FunctionArgs::Parentheses { arguments, .. } if arguments.is_empty() => None,
            FunctionArgs::Parentheses { arguments, .. } if arguments.len() == 1 => {
                let Some(Expression::TableConstructor(table)) = arguments.iter().next() else {
                    return Err(self.error(
                        "invalid_lua_props",
                        "`_props` defaults must be a table constructor",
                        raw.span,
                    ));
                };
                Some(table)
            }
            FunctionArgs::TableConstructor(table) => Some(table),
            _ => {
                return Err(self.error(
                    "invalid_lua_props",
                    "`_props` accepts an optional defaults table",
                    raw.span,
                ));
            }
        };
        let mut declarations = Vec::new();
        for field in table.into_iter().flat_map(|table| table.fields()) {
            let Field::NameKey {
                key: name, value, ..
            } = field
            else {
                return Err(self.error(
                    "invalid_lua_props",
                    "props require simple name = default fields",
                    raw.span,
                ));
            };
            self.check_binding_name(name, raw.span)?;
            let default = self.expression_plan(value, self.root_scope.clone())?;
            let span = self.token_span(name, self.instance_base);
            let symbol = self.symbols.allocate(
                name.token().to_string(),
                ReactiveKind::Prop,
                false,
                Some("any".to_owned()),
                span,
            );
            self.root_scope.declare(Binding {
                name: name.token().to_string(),
                symbol: Some(symbol),
            });
            let prop = LuaPropPlan {
                name: name.token().to_string(),
                type_name: "any".to_owned(),
                default: Some(default),
                symbol,
                span,
            };
            self.props.push(prop.clone());
            declarations.push(prop);
        }
        self.instance_items.push(LuaInstanceItemPlan::Props {
            source: raw.source.clone(),
            declarations,
            span: raw.span,
        });
        Ok(())
    }

    fn single_argument<'b>(
        &self,
        args: &'b FunctionArgs,
        span: &Span,
        builtin: &str,
    ) -> Result<&'b Expression, CompileError> {
        let FunctionArgs::Parentheses { arguments, .. } = args else {
            return Err(self.error(
                "invalid_lua_builtin",
                format!("`{builtin}` requires one parenthesized argument"),
                *span,
            ));
        };
        if arguments.len() != 1 {
            return Err(self.error(
                "invalid_lua_builtin",
                format!("`{builtin}` requires exactly one argument"),
                *span,
            ));
        }
        Ok(arguments.iter().next().expect("one argument"))
    }

    fn expression_plan(
        &mut self,
        expression: &Expression,
        scope: Scope,
    ) -> Result<LuaExpressionPlan, CompileError> {
        let span = byte_span(expression);
        let source = self
            .instance_source
            .get(span.start..span.end)
            .unwrap_or("")
            .to_owned();
        let mut walker = Walker::new(&source, span.start, scope, &self.symbols);
        walker.expression(expression);
        let projection = walker.finish();
        self.absorb(projection.clone(), self.instance_base + span.start)?;
        Ok(expression_plan_from_projection(source, projection))
    }

    fn check_module_statement(
        &mut self,
        statement: &Stmt,
        scope: Scope,
    ) -> Result<(), CompileError> {
        let span = byte_span(statement);
        let source = self.module_source.get(span.start..span.end).unwrap_or("");
        let mut walker = Walker::new(source, span.start, scope, &self.symbols);
        walker.statement(statement);
        let scopes = walker.scopes.clone();
        self.absorb(walker.finish(), self.module_base + span.start)?;
        self.module_scope = scopes;
        Ok(())
    }

    fn check_module_last(
        &mut self,
        statement: &LastStmt,
        scope: Scope,
    ) -> Result<(), CompileError> {
        let span = byte_span(statement);
        let source = self.module_source.get(span.start..span.end).unwrap_or("");
        let mut walker = Walker::new(source, span.start, scope, &self.symbols);
        if let LastStmt::Return(result) = statement {
            for expression in result.returns() {
                walker.expression(expression);
            }
        }
        self.absorb(walker.finish(), self.module_base + span.start)
    }

    fn check_statement(
        &mut self,
        statement: &Stmt,
        scope: Scope,
        base: usize,
    ) -> Result<(), CompileError> {
        let span = byte_span(statement);
        let source = self.instance_source.get(span.start..span.end).unwrap_or("");
        let mut walker = Walker::new(source, span.start, scope, &self.symbols);
        walker.statement(statement);
        let scopes = walker.scopes.clone();
        self.absorb(walker.finish(), base + span.start)?;
        self.root_scope = scopes;
        Ok(())
    }

    fn check_instance_last(
        &mut self,
        statement: &LastStmt,
        scope: Scope,
    ) -> Result<(), CompileError> {
        let span = byte_span(statement);
        let source = self.instance_source.get(span.start..span.end).unwrap_or("");
        let mut walker = Walker::new(source, span.start, scope, &self.symbols);
        if let LastStmt::Return(result) = statement {
            for expression in result.returns() {
                walker.expression(expression);
            }
        }
        self.absorb(walker.finish(), self.instance_base + span.start)
    }

    fn absorb(&mut self, projection: Projection, offset: usize) -> Result<(), CompileError> {
        if !projection.errors.is_empty() {
            let diagnostics = projection
                .errors
                .into_iter()
                .flat_map(|error| {
                    error.diagnostics.into_iter().map(|mut diagnostic| {
                        diagnostic.span = diagnostic.span.map(|span| shift_span(span, offset));
                        diagnostic
                    })
                })
                .collect();
            return Err(CompileError { diagnostics });
        }
        self.warnings
            .extend(projection.warnings.into_iter().map(|mut warning| {
                warning.span = warning.span.map(|span| shift_span(span, offset));
                warning
            }));
        Ok(())
    }

    fn check_binding_name(
        &self,
        name: &TokenReference,
        fallback: Span,
    ) -> Result<(), CompileError> {
        let name = name.token().to_string();
        if crate::scope::BUILTINS.contains(&name.as_str()) || name.starts_with("__svelto_") {
            return Err(self.error(
                "lua_reserved_builtin",
                format!("`{name}` is reserved by the Lua frontend and cannot be rebound"),
                fallback,
            ));
        }
        Ok(())
    }

    fn token_span(&self, token: &TokenReference, base: usize) -> Span {
        shift_span(
            Span::new(
                token.start_position().unwrap_or_default().bytes(),
                token.end_position().unwrap_or_default().bytes(),
            ),
            base,
        )
    }

    fn allocate_symbol(
        &mut self,
        name: String,
        kind: ReactiveKind,
        mutable: bool,
        span: Span,
    ) -> SymbolId {
        self.symbols.allocate(name, kind, mutable, None, span)
    }

    fn error(&self, code: &str, message: impl Into<String>, span: Span) -> CompileError {
        CompileError::at(message, span).with_code(code)
    }
}

fn simple_return(function: &AnonymousFunction) -> Option<&Expression> {
    if function.body().block().stmts().next().is_some() {
        return None;
    }
    let Some(LastStmt::Return(result)) = function.body().block().last_stmt() else {
        return None;
    };
    if result.returns().len() != 1 {
        return None;
    }
    result.returns().iter().next()
}

fn builtin_expression(expression: &Expression) -> Option<(&str, &FunctionArgs)> {
    let Expression::FunctionCall(call) = expression else {
        return None;
    };
    builtin_call(call)
}

fn builtin_call(call: &FunctionCall) -> Option<(&str, &FunctionArgs)> {
    let full_moon::ast::Prefix::Name(name) = call.prefix() else {
        return None;
    };
    let builtin = match name.token().to_string().as_str() {
        "_state" => "_state",
        "_derived" => "_derived",
        "_effect" => "_effect",
        "_props" => "_props",
        "_untrack" => "_untrack",
        "_on_dispose" => "_on_dispose",
        _ => return None,
    };
    let mut suffixes = call.suffixes();
    let Some(full_moon::ast::Suffix::Call(full_moon::ast::Call::AnonymousCall(args))) =
        suffixes.next()
    else {
        return None;
    };
    suffixes.next().is_none().then_some((builtin, &**args))
}

fn require_plan(statement: &Stmt) -> (LuaItemKind, Option<String>) {
    if require_path(statement).is_some() {
        if let Stmt::LocalAssignment(local) = statement {
            return (
                LuaItemKind::Require,
                local
                    .names()
                    .iter()
                    .next()
                    .map(|name| name.token().to_string()),
            );
        }
    }
    let name = match statement {
        Stmt::LocalAssignment(local) => local
            .names()
            .iter()
            .next()
            .map(|name| name.token().to_string()),
        Stmt::LocalFunction(function) => Some(function.name().token().to_string()),
        Stmt::FunctionDeclaration(function) => function
            .name()
            .names()
            .iter()
            .next()
            .map(|name| name.token().to_string()),
        _ => None,
    };
    (LuaItemKind::Raw, name)
}

fn require_path(statement: &Stmt) -> Option<String> {
    let Stmt::LocalAssignment(local) = statement else {
        return None;
    };
    if local.names().len() != 1 || local.expressions().len() != 1 {
        return None;
    }
    let Expression::FunctionCall(call) = local.expressions().iter().next().expect("one expression")
    else {
        return None;
    };
    if !matches!(call.prefix(), full_moon::ast::Prefix::Name(name) if name.token().to_string() == "require")
    {
        return None;
    }
    let mut suffixes = call.suffixes();
    let Some(full_moon::ast::Suffix::Call(full_moon::ast::Call::AnonymousCall(args))) =
        suffixes.next()
    else {
        return None;
    };
    if suffixes.next().is_some() {
        return None;
    }
    match &**args {
        FunctionArgs::Parentheses { arguments, .. } if arguments.len() == 1 => {
            let Expression::String(token) = arguments.iter().next().expect("one argument") else {
                return None;
            };
            Some(string_value(&token.token().to_string()))
        }
        FunctionArgs::String(token) => Some(string_value(&token.token().to_string())),
        _ => None,
    }
}

fn string_value(source: &str) -> String {
    if source.starts_with('\'') || source.starts_with('"') {
        return source[1..source.len().saturating_sub(1)].to_owned();
    }
    if let Some((equals, content)) = crate::scanner::long_bracket_at(source, 0) {
        let end = content
            + source[content..]
                .find(&format!("]{}]", "=".repeat(equals)))
                .unwrap_or(source.len() - content);
        return source[content..end].to_owned();
    }
    source.to_owned()
}

fn item_plan<T: FullMoonNode>(
    node: &T,
    source: &str,
    base: usize,
    kind: LuaItemKind,
    name: Option<String>,
) -> LuaItemPlan {
    let span = node.range().map_or(Span::new(base, base), |(start, end)| {
        Span::new(base + start.bytes(), base + end.bytes())
    });
    LuaItemPlan {
        kind,
        name,
        source: source
            .get(span.start.saturating_sub(base)..span.end.saturating_sub(base))
            .unwrap_or("")
            .to_owned(),
        span,
    }
}

fn byte_span<T: FullMoonNode>(node: &T) -> Span {
    node.range().map_or(Span::new(0, 0), |(start, end)| {
        Span::new(start.bytes(), end.bytes())
    })
}

fn expression_plan_from_projection(source: String, projection: Projection) -> LuaExpressionPlan {
    let mut accesses = projection.accesses;
    accesses.sort_by(|left, right| {
        left.span
            .start
            .cmp(&right.span.start)
            .then(left.span.end.cmp(&right.span.end))
            .then(access_rank(left.kind).cmp(&access_rank(right.kind)))
            .then(left.operator.cmp(&right.operator))
    });
    accesses.dedup();
    LuaExpressionPlan {
        source,
        reads: projection.reads.into_iter().collect(),
        writes: projection.writes.into_iter().collect(),
        accesses,
    }
}

fn access_rank(kind: LuaAccessKind) -> u8 {
    match kind {
        LuaAccessKind::Read => 0,
        LuaAccessKind::Write => 1,
        LuaAccessKind::CompoundWrite => 2,
        LuaAccessKind::SignalMethod => 3,
    }
}

fn shift_span(span: Span, offset: usize) -> Span {
    Span::new(span.start + offset, span.end + offset)
}

fn parse_script(source: &str, base: usize, label: &str) -> Result<Ast, CompileError> {
    let parsed = parse_fallible(source, LuaVersion::lua54());
    if parsed.errors().is_empty() {
        return Ok(parsed.into_ast());
    }
    let diagnostics = parsed
        .errors()
        .iter()
        .map(|error| {
            let (start, end) = error.range();
            Diagnostic::error(format!("invalid Lua {label}: {}", error.error_message()))
                .with_code("lua_syntax")
                .at(Span::new(base + start.bytes(), base + end.bytes()))
        })
        .collect();
    Err(CompileError { diagnostics })
}

impl<'a> Analyzer<'a> {
    fn finish(
        mut self,
        exprs: &ExprTable,
        template: Option<&TemplateAst>,
    ) -> Result<ScriptInfo, CompileError> {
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
            let plan = self.template_expression_plan(expression, scope)?;
            reads.push((expression.id, plan.reads.clone()));
            writes.push((expression.id, plan.writes.clone()));
            expressions.push(plan);
        }

        for each in &mut self.each_bindings {
            let Some(key_id) = each.key else {
                continue;
            };
            let Some(expression) = expressions.iter().find(|plan| plan.expr_id == key_id) else {
                return Err(self.error(
                    "invalid_each_key",
                    "each key has no expression plan",
                    Span::new(0, 0),
                ));
            };
            if !expression.writes.is_empty() {
                return Err(CompileError::at(
                    "an each key callback cannot write reactive values",
                    expression.span,
                )
                .with_code("invalid_each_key_write"));
            }
            let mut item_symbols = BTreeSet::new();
            item_symbols.insert(each.item_signal);
            if let Some(index) = each.index_signal {
                item_symbols.insert(index);
            }
            let outer_reads = expression
                .reads
                .iter()
                .copied()
                .filter(|symbol| !item_symbols.contains(symbol))
                .collect();
            let mut item_accesses = Vec::new();
            for access in &expression.accesses {
                if !item_symbols.contains(&access.symbol) {
                    continue;
                }
                if each.index_signal == Some(access.symbol) {
                    return Err(CompileError::at(
                        "an each key callback runs before the index signal exists",
                        expression.span,
                    )
                    .with_code("invalid_each_key_index"));
                }
                if access.kind != LuaAccessKind::Read {
                    return Err(CompileError::at(
                        "an each key callback can only read the raw item",
                        expression.span,
                    )
                    .with_code("invalid_each_key_write"));
                }
                item_accesses.push(crate::payload::LuaKeyAccessPlan {
                    symbol: access.symbol,
                    span: access.span,
                    target_span: access.target_span,
                    field_path: access.field_path.clone(),
                });
            }
            each.key_plan = Some(crate::payload::LuaKeyExpressionPlan {
                expr_id: key_id,
                source: expression.source.clone(),
                outer_reads,
                item_accesses,
            });
        }

        self.warnings.sort_by(|left, right| {
            left.span
                .map(|span| (span.start, span.end))
                .cmp(&right.span.map(|span| (span.start, span.end)))
                .then(left.code.cmp(&right.code))
                .then(left.message.cmp(&right.message))
        });
        let payload = LuaScriptPayload {
            version: crate::payload::LUA_SCRIPT_PAYLOAD_VERSION,
            module_items: self.module_items,
            components: self.components,
            props: self.props,
            instance_items: self.instance_items,
            expressions,
            each_bindings: self.each_bindings,
        };
        let host_data = payload
            .to_bytes()
            .map_err(|error| CompileError::new(error.to_string()))?;
        let info = ScriptInfo {
            lang_id: "lua".to_owned(),
            reactive_symbols: self.symbols.symbols,
            expr_reads: reads,
            expr_writes: writes,
            host_data,
            warnings: self.warnings,
        };
        info.validate(exprs)?;
        Ok(info)
    }

    fn template_expression_plan(
        &mut self,
        expression: &svelte_ast::Expression,
        scope: Scope,
    ) -> Result<LuaTemplateExprPlan, CompileError> {
        let wrapped = format!("return {}", expression.source);
        let parsed = parse_fallible(&wrapped, LuaVersion::lua54());
        if !parsed.errors().is_empty() {
            let diagnostics = parsed
                .errors()
                .iter()
                .map(|error| {
                    let (start, end) = error.range();
                    Diagnostic::error(format!(
                        "invalid Lua template expression: {}",
                        error.error_message()
                    ))
                    .with_code("lua_syntax")
                    .at(Span::new(
                        expression.span.start + start.bytes().saturating_sub(7),
                        expression.span.start + end.bytes().saturating_sub(7),
                    ))
                })
                .collect();
            return Err(CompileError { diagnostics });
        }
        let Some(LastStmt::Return(result)) = parsed.ast().nodes().last_stmt() else {
            return Err(
                CompileError::at("expected a Lua expression", expression.span)
                    .with_code("lua_syntax"),
            );
        };
        if result.returns().len() != 1 || parsed.ast().nodes().stmts().next().is_some() {
            return Err(
                CompileError::at("expected exactly one Lua expression", expression.span)
                    .with_code("lua_syntax"),
            );
        }
        let ast_expression = result.returns().iter().next().expect("one expression");
        let mut walker = Walker::new(&expression.source, 7, scope, &self.symbols);
        walker.expression(ast_expression);
        let projection = walker.finish();
        self.absorb(projection.clone(), expression.span.start)?;
        Ok(LuaTemplateExprPlan {
            expr_id: expression.id,
            span: expression.span,
            context: expression.context,
            expression: expression_plan_from_projection(expression.source.clone(), projection),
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
                    self.components.push(LuaComponentPlan {
                        name: component.name.clone(),
                        require_path: self.require_paths.get(&component.name).cloned(),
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
                    self.collect_each(each, scope.clone(), parent_scope, source, output)?
                }
                Node::Text { .. } | Node::Comment { .. } => {}
            }
        }
        Ok(())
    }

    fn collect_each(
        &mut self,
        each: &svelte_ast::EachNode,
        scope: Scope,
        parent_scope: u32,
        source: &str,
        output: &mut HashMap<ExprId, Scope>,
    ) -> Result<(), CompileError> {
        output.insert(each.header.iterable, scope.clone());
        let item_pattern = slice_source(source, each.header.item_pattern).to_owned();
        let item_span = self.allocate_symbol(
            item_pattern.clone(),
            ReactiveKind::Signal,
            false,
            each.header.item_pattern,
        );
        let index_binding = each
            .header
            .index_binding
            .map(|span| slice_source(source, span).to_owned());
        let index_signal = each.header.index_binding.map(|span| {
            let name = slice_source(source, span).to_owned();
            self.allocate_symbol(name, ReactiveKind::Signal, false, span)
        });
        let mut bindings = vec![crate::payload::LuaBindingPlan {
            name: item_pattern.clone(),
            symbol: Some(item_span),
            span: each.header.item_pattern,
        }];
        if let (Some(name), Some(span)) = (&index_binding, each.header.index_binding) {
            bindings.push(crate::payload::LuaBindingPlan {
                name: name.clone(),
                symbol: index_signal,
                span,
            });
        }
        let scope_id = 2 + self.each_bindings.len() as u32;
        self.each_bindings.push(crate::payload::LuaEachBindingPlan {
            iterable: each.header.iterable,
            item_pattern,
            item_pattern_span: each.header.item_pattern,
            item_signal: item_span,
            index_binding,
            index_binding_span: each.header.index_binding,
            index_signal,
            key: each.header.key,
            key_plan: None,
            bindings: bindings.clone(),
            index_base: 0,
        });
        let mut child_scope = scope.clone();
        child_scope.push();
        for binding in bindings {
            if let Some(symbol) = binding.symbol {
                child_scope.declare(Binding {
                    name: binding.name,
                    symbol: Some(symbol),
                });
            }
        }
        if let Some(key) = each.header.key {
            output.insert(key, child_scope.clone());
        }
        self.collect_template_scopes(&each.body, child_scope, scope_id, source, output)?;
        if let Some(fallback) = &each.fallback {
            self.collect_template_scopes(fallback, scope, parent_scope, source, output)?;
        }
        Ok(())
    }

    fn map_attribute(
        &self,
        attribute: &Attribute,
        scope: &Scope,
        output: &mut HashMap<ExprId, Scope>,
    ) {
        let expr = match attribute {
            Attribute::Static { .. } => None,
            Attribute::Expression { value, .. }
            | Attribute::Shorthand { value, .. }
            | Attribute::Event { handler: value, .. }
            | Attribute::Spread { value, .. } => Some(*value),
            Attribute::Directive { value, .. } => *value,
        };
        if let Some(expr) = expr {
            output.insert(expr, scope.clone());
        }
    }
}

fn slice_source(source: &str, span: Span) -> &str {
    source.get(span.start..span.end).unwrap_or("")
}
