use std::collections::{BTreeSet, HashMap};

use full_moon::{
    ast::{
        Assignment, Block, Call, Expression, Field, FunctionArgs, FunctionBody, FunctionCall,
        FunctionDeclaration, GenericFor, If, Index, LastStmt, LocalAssignment, LocalFunction,
        NumericFor, Parameter, Prefix, Repeat, Return, Stmt, Suffix, TableConstructor, Var, While,
    },
    node::Node,
    tokenizer::{Position, TokenReference},
};
use svelte_ast::{CompileError, Diagnostic, ReactiveKind, ReactiveSymbol, Span, SymbolId};

use crate::payload::{LuaAccessKind, LuaAccessPlan};

pub(crate) const BUILTINS: [&str; 6] = [
    "_state",
    "_derived",
    "_effect",
    "_props",
    "_untrack",
    "_on_dispose",
];

#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub name: String,
    pub symbol: Option<SymbolId>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Scope {
    frames: Vec<HashMap<String, Binding>>,
}

impl Scope {
    pub fn new() -> Self {
        Self {
            frames: vec![HashMap::new()],
        }
    }

    pub fn push(&mut self) {
        self.frames.push(HashMap::new());
    }

    pub fn pop(&mut self) {
        if self.frames.len() > 1 {
            self.frames.pop();
        }
    }

    pub fn declare(&mut self, binding: Binding) {
        if let Some(frame) = self.frames.last_mut() {
            frame.insert(binding.name.clone(), binding);
        }
    }

    pub fn lookup(&self, name: &str) -> Option<&Binding> {
        self.frames.iter().rev().find_map(|frame| frame.get(name))
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SymbolTable {
    pub symbols: Vec<ReactiveSymbol>,
}

impl SymbolTable {
    pub fn allocate(
        &mut self,
        name: String,
        kind: ReactiveKind,
        mutable: bool,
        type_name: Option<String>,
        span: Span,
    ) -> SymbolId {
        let id = SymbolId(self.symbols.len() as u32);
        self.symbols.push(ReactiveSymbol {
            id,
            name,
            kind,
            mutable,
            type_name,
            declaration_span: Some(span),
        });
        id
    }

    pub fn get(&self, id: SymbolId) -> Option<&ReactiveSymbol> {
        self.symbols.iter().find(|symbol| symbol.id == id)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Projection {
    pub reads: BTreeSet<SymbolId>,
    pub writes: BTreeSet<SymbolId>,
    pub accesses: Vec<LuaAccessPlan>,
    pub warnings: Vec<Diagnostic>,
    pub errors: Vec<CompileError>,
}

pub(crate) struct Walker<'a> {
    /// Byte origin of the projected source in the parsed script/wrapper.
    pub base: usize,
    pub scopes: Scope,
    pub symbols: &'a SymbolTable,
    pub projection: Projection,
}

impl<'a> Walker<'a> {
    pub fn new(_source: &'a str, base: usize, scopes: Scope, symbols: &'a SymbolTable) -> Self {
        Self {
            base,
            scopes,
            symbols,
            projection: Projection::default(),
        }
    }

    pub fn finish(self) -> Projection {
        self.projection
    }

    fn span(&self, start: Position, end: Position) -> Span {
        Span::new(
            start.bytes().saturating_sub(self.base),
            end.bytes().saturating_sub(self.base),
        )
    }

    fn token_span(&self, token: &TokenReference) -> Span {
        self.span(
            token.start_position().unwrap_or_default(),
            token.end_position().unwrap_or_default(),
        )
    }

    fn node_span<T: Node>(&self, node: &T) -> Span {
        node.range()
            .map_or(Span::new(0, 0), |(start, end)| self.span(start, end))
    }

    fn declare(&mut self, token: &TokenReference, symbol: Option<SymbolId>) {
        let name = token.token().to_string();
        let span = self.token_span(token);
        if BUILTINS.contains(&name.as_str()) || name.starts_with("__svelto_") {
            self.projection.errors.push(
                CompileError::at(
                    format!("`{name}` is reserved by the Lua frontend and cannot be rebound"),
                    span,
                )
                .with_code("lua_reserved_builtin"),
            );
        }
        self.scopes.declare(Binding { name, symbol });
    }

    fn record(
        &mut self,
        symbol: SymbolId,
        kind: LuaAccessKind,
        root: &TokenReference,
        target: Span,
        field_path: Vec<String>,
        operator: Option<String>,
    ) {
        match kind {
            LuaAccessKind::Read => {
                self.projection.reads.insert(symbol);
            }
            LuaAccessKind::Write | LuaAccessKind::CompoundWrite => {
                self.projection.writes.insert(symbol);
                if self.symbols.get(symbol).is_some_and(|meta| {
                    matches!(meta.kind, ReactiveKind::Derived | ReactiveKind::Prop)
                }) {
                    self.projection.warnings.push(
                        Diagnostic::warning(format!(
                            "cannot write to immutable reactive value `{}`; use a signal method",
                            self.symbols.get(symbol).expect("checked").name
                        ))
                        .with_code("immutable_reactive_write")
                        .at(self.token_span(root)),
                    );
                }
            }
            LuaAccessKind::SignalMethod => match operator.as_deref() {
                Some("get") => {
                    self.projection.reads.insert(symbol);
                }
                Some("set" | "update") => {
                    self.projection.writes.insert(symbol);
                    if self.symbols.get(symbol).is_some_and(|meta| {
                        matches!(meta.kind, ReactiveKind::Derived | ReactiveKind::Prop)
                    }) {
                        self.projection.warnings.push(
                            Diagnostic::warning(format!(
                                "cannot write to immutable reactive value `{}`",
                                self.symbols.get(symbol).expect("checked").name
                            ))
                            .with_code("immutable_reactive_write")
                            .at(self.token_span(root)),
                        );
                    }
                }
                _ => {}
            },
        }
        self.projection.accesses.push(LuaAccessPlan {
            symbol,
            kind,
            span: self.token_span(root),
            target_span: target,
            field_path,
            operator,
        });
    }

    fn read_name(&mut self, token: &TokenReference, target: Span, fields: Vec<String>) {
        let name = token.token().to_string();
        if let Some(binding) = self.scopes.lookup(&name)
            && let Some(symbol) = binding.symbol
        {
            self.record(symbol, LuaAccessKind::Read, token, target, fields, None);
        }
    }

    pub fn expression(&mut self, expression: &Expression) {
        match expression {
            Expression::BinaryOperator { lhs, rhs, .. } => {
                self.expression(lhs);
                self.expression(rhs);
            }
            Expression::Parentheses { expression, .. } => self.expression(expression),
            Expression::UnaryOperator { expression, .. } => self.expression(expression),
            Expression::Function(function) => self.function_body(function.body(), false),
            Expression::FunctionCall(call) => self.function_call(call),
            Expression::TableConstructor(table) => self.table(table),
            Expression::Var(var) => self.var(var),
            Expression::Number(_) | Expression::String(_) | Expression::Symbol(_) => {}
            _ => {}
        }
    }

    fn table(&mut self, table: &TableConstructor) {
        for field in table.fields() {
            match field {
                Field::ExpressionKey { key, value, .. } => {
                    self.expression(key);
                    self.expression(value);
                }
                Field::NameKey { value, .. } => self.expression(value),
                Field::NoKey(value) => self.expression(value),
                _ => {}
            }
        }
    }

    fn function_args(&mut self, args: &FunctionArgs) {
        match args {
            FunctionArgs::Parentheses { arguments, .. } => {
                for argument in arguments {
                    self.expression(argument);
                }
            }
            FunctionArgs::String(_) => {}
            FunctionArgs::TableConstructor(table) => self.table(table),
            _ => {}
        }
    }

    fn function_call(&mut self, call: &FunctionCall) {
        self.chain(call.prefix(), &call.suffixes().collect::<Vec<_>>());
    }

    fn chain(&mut self, prefix: &Prefix, suffixes: &[&Suffix]) {
        let Prefix::Name(root) = prefix else {
            if let Prefix::Expression(expression) = prefix
                && let Some(root) = parenthesized_name(expression)
                && let Some(Suffix::Call(Call::MethodCall(method))) = suffixes.first()
                && self.signal_method(root, method)
            {
                for suffix in &suffixes[1..] {
                    self.suffix(suffix);
                }
                return;
            }
            if let Prefix::Expression(expression) = prefix {
                self.expression(expression);
            }
            for suffix in suffixes {
                self.suffix(suffix);
            }
            return;
        };
        if suffixes.is_empty() {
            self.read_name(root, self.token_span(root), Vec::new());
            return;
        }

        let mut recorded = false;
        let mut fields = Vec::new();
        for suffix in suffixes {
            if !recorded
                && let Suffix::Call(Call::MethodCall(method)) = suffix
                && self.signal_method(root, method)
            {
                recorded = true;
                continue;
            }
            match suffix {
                Suffix::Index(Index::Dot { name, .. }) => {
                    fields.push(name.token().to_string());
                    if !recorded {
                        let target =
                            Span::new(self.token_span(root).start, self.node_span(*suffix).end);
                        self.read_name(root, target, fields.clone());
                        recorded = true;
                    }
                }
                Suffix::Index(Index::Brackets { expression, .. }) => {
                    self.expression(expression);
                    if !recorded {
                        let target =
                            Span::new(self.token_span(root).start, self.node_span(*suffix).end);
                        self.read_name(root, target, fields.clone());
                        recorded = true;
                    }
                }
                Suffix::Call(call) => {
                    if !recorded {
                        let target =
                            Span::new(self.token_span(root).start, self.node_span(*suffix).end);
                        self.read_name(root, target, fields.clone());
                        recorded = true;
                    }
                    match call {
                        Call::AnonymousCall(args) => self.function_args(args),
                        Call::MethodCall(method) => self.function_args(method.args()),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn signal_method(
        &mut self,
        root: &TokenReference,
        method: &full_moon::ast::MethodCall,
    ) -> bool {
        let name = method.name().token().to_string();
        if !matches!(name.as_str(), "get" | "set" | "update") {
            return false;
        }
        let target = Span::new(self.token_span(root).start, self.node_span(method).end);
        if let Some(symbol) = self
            .scopes
            .lookup(&root.token().to_string())
            .and_then(|binding| binding.symbol)
        {
            self.record(
                symbol,
                LuaAccessKind::SignalMethod,
                root,
                target,
                Vec::new(),
                Some(name),
            );
        }
        self.function_args(method.args());
        true
    }

    fn suffix(&mut self, suffix: &Suffix) {
        match suffix {
            Suffix::Call(Call::AnonymousCall(args)) => self.function_args(args),
            Suffix::Call(Call::MethodCall(method)) => self.function_args(method.args()),
            Suffix::Index(Index::Brackets { expression, .. }) => self.expression(expression),
            _ => {}
        }
    }

    fn var(&mut self, var: &Var) {
        match var {
            Var::Name(token) => self.read_name(token, self.token_span(token), Vec::new()),
            Var::Expression(expression) => {
                self.chain(
                    expression.prefix(),
                    &expression.suffixes().collect::<Vec<_>>(),
                );
            }
            _ => {}
        }
    }

    fn write_var(&mut self, var: &Var) {
        match var {
            Var::Name(token) => {
                let name = token.token().to_string();
                if BUILTINS.contains(&name.as_str()) || name.starts_with("__svelto_") {
                    self.projection.errors.push(
                        CompileError::at(
                            format!(
                                "`{name}` is reserved by the Lua frontend and cannot be rebound"
                            ),
                            self.token_span(token),
                        )
                        .with_code("lua_reserved_builtin"),
                    );
                }
                if let Some(symbol) = self.scopes.lookup(&name).and_then(|binding| binding.symbol) {
                    self.record(
                        symbol,
                        LuaAccessKind::Write,
                        token,
                        self.token_span(token),
                        Vec::new(),
                        Some("=".to_owned()),
                    );
                }
            }
            Var::Expression(expression) => {
                let Prefix::Name(root) = expression.prefix() else {
                    self.var(var);
                    return;
                };
                let mut fields = Vec::new();
                for suffix in expression.suffixes() {
                    match suffix {
                        Suffix::Index(Index::Dot { name, .. }) => {
                            fields.push(name.token().to_string())
                        }
                        Suffix::Index(Index::Brackets { expression, .. }) => {
                            self.expression(expression)
                        }
                        Suffix::Call(call) => match call {
                            Call::AnonymousCall(args) => self.function_args(args),
                            Call::MethodCall(method) => self.function_args(method.args()),
                            _ => {}
                        },
                        _ => {}
                    }
                }
                let root_name = root.token().to_string();
                if BUILTINS.contains(&root_name.as_str()) || root_name.starts_with("__svelto_") {
                    self.projection.errors.push(
                        CompileError::at(
                            format!("`{root_name}` is reserved by the Lua frontend and cannot be rebound"),
                            self.token_span(root),
                        )
                        .with_code("lua_reserved_builtin"),
                    );
                }
                if let Some(symbol) = self
                    .scopes
                    .lookup(&root_name)
                    .and_then(|binding| binding.symbol)
                {
                    self.record(
                        symbol,
                        LuaAccessKind::Write,
                        root,
                        self.node_span(expression),
                        fields,
                        Some("=".to_owned()),
                    );
                }
            }
            _ => {}
        }
    }

    pub fn block_scoped(&mut self, block: &Block) {
        self.scopes.push();
        self.block_contents(block);
        self.scopes.pop();
    }

    pub fn block_contents(&mut self, block: &Block) {
        for statement in block.stmts() {
            self.statement(statement);
        }
        if let Some(last) = block.last_stmt() {
            self.last_statement(last);
        }
    }

    pub fn statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Assignment(assignment) => self.assignment(assignment),
            Stmt::Do(block) => self.block_scoped(block.block()),
            Stmt::FunctionCall(call) => self.function_call(call),
            Stmt::FunctionDeclaration(function) => self.function_declaration(function),
            Stmt::GenericFor(loop_node) => self.generic_for(loop_node),
            Stmt::If(if_node) => self.if_statement(if_node),
            Stmt::LocalAssignment(local) => self.local_assignment(local),
            Stmt::LocalFunction(function) => self.local_function(function),
            Stmt::NumericFor(loop_node) => self.numeric_for(loop_node),
            Stmt::Repeat(loop_node) => self.repeat(loop_node),
            Stmt::While(loop_node) => self.while_loop(loop_node),
            _ => {}
        }
    }

    fn assignment(&mut self, assignment: &Assignment) {
        for expression in assignment.expressions() {
            self.expression(expression);
        }
        for var in assignment.variables() {
            self.write_var(var);
        }
    }

    fn local_assignment(&mut self, local: &LocalAssignment) {
        for expression in local.expressions() {
            self.expression(expression);
        }
        for name in local.names() {
            self.declare(name, None);
        }
    }

    fn local_function(&mut self, function: &LocalFunction) {
        self.declare(function.name(), None);
        self.function_body(function.body(), false);
    }

    fn function_declaration(&mut self, function: &FunctionDeclaration) {
        if let Some(name) = function.name().names().iter().next() {
            if BUILTINS.contains(&name.token().to_string().as_str())
                || name.token().to_string().starts_with("__svelto_")
            {
                self.projection.errors.push(
                    CompileError::at(
                        format!("`{name}` is reserved by the Lua frontend and cannot be rebound"),
                        self.token_span(name),
                    )
                    .with_code("lua_reserved_builtin"),
                );
            }
        }
        self.function_body(function.body(), function.name().method_name().is_some());
    }

    fn function_body(&mut self, body: &FunctionBody, method: bool) {
        self.scopes.push();
        for parameter in body.parameters() {
            if let Parameter::Name(name) = parameter {
                self.declare(name, None);
            }
        }
        if method {
            self.scopes.declare(Binding {
                name: "self".to_owned(),
                symbol: None,
            });
        }
        self.block_contents(body.block());
        self.scopes.pop();
    }

    fn generic_for(&mut self, loop_node: &GenericFor) {
        for expression in loop_node.expressions() {
            self.expression(expression);
        }
        self.scopes.push();
        for name in loop_node.names() {
            self.declare(name, None);
        }
        self.block_contents(loop_node.block());
        self.scopes.pop();
    }

    fn numeric_for(&mut self, loop_node: &NumericFor) {
        self.expression(loop_node.start());
        self.expression(loop_node.end());
        if let Some(step) = loop_node.step() {
            self.expression(step);
        }
        self.scopes.push();
        self.declare(loop_node.index_variable(), None);
        self.block_contents(loop_node.block());
        self.scopes.pop();
    }

    fn if_statement(&mut self, if_node: &If) {
        self.expression(if_node.condition());
        self.block_scoped(if_node.block());
        for branch in if_node.else_if().into_iter().flatten() {
            self.expression(branch.condition());
            self.block_scoped(branch.block());
        }
        if let Some(block) = if_node.else_block() {
            self.block_scoped(block);
        }
    }

    fn while_loop(&mut self, loop_node: &While) {
        self.expression(loop_node.condition());
        self.block_scoped(loop_node.block());
    }

    fn repeat(&mut self, loop_node: &Repeat) {
        self.scopes.push();
        self.block_contents(loop_node.block());
        self.expression(loop_node.until());
        self.scopes.pop();
    }

    fn last_statement(&mut self, statement: &LastStmt) {
        if let LastStmt::Return(result) = statement {
            self.return_statement(result);
        }
    }

    fn return_statement(&mut self, result: &Return) {
        for expression in result.returns() {
            self.expression(expression);
        }
    }
}

fn parenthesized_name(mut expression: &Expression) -> Option<&TokenReference> {
    loop {
        match expression {
            Expression::Parentheses {
                expression: inner, ..
            } => expression = inner,
            Expression::Var(Var::Name(token)) => return Some(token),
            _ => return None,
        }
    }
}
