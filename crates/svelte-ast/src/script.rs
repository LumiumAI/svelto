use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{CompileError, ExprId, ExprTable, Span};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct SymbolId(pub u32);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum ReactiveKind {
    Signal,
    Derived,
    Prop,
    Effect,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReactiveSymbol {
    pub id: SymbolId,
    pub name: String,
    pub kind: ReactiveKind,
    pub mutable: bool,
    pub type_name: Option<String>,
    pub declaration_span: Option<Span>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScriptInfo {
    /// Language ID that produced this analysis (`rs`, `js`, `ts`, ...).
    pub lang_id: String,
    pub reactive_symbols: Vec<ReactiveSymbol>,
    /// Reactive reads for every template expression.
    pub expr_reads: Vec<(ExprId, Vec<SymbolId>)>,
    /// Reactive writes for every template expression.
    pub expr_writes: Vec<(ExprId, Vec<SymbolId>)>,
    /// Opaque frontend-owned bytes passed verbatim to a compatible generator.
    pub host_data: Vec<u8>,
    pub warnings: Vec<crate::Diagnostic>,
}

impl ScriptInfo {
    /// Validate references received from an in-process or external frontend.
    pub fn validate(&self, exprs: &ExprTable) -> Result<(), CompileError> {
        if self.lang_id.is_empty() {
            return Err(CompileError::new("ScriptInfo lang_id must not be empty"));
        }
        exprs.validate()?;

        let mut symbols = HashSet::new();
        for symbol in &self.reactive_symbols {
            if symbol.name.is_empty() {
                return Err(CompileError::new(format!(
                    "reactive symbol {} has an empty name",
                    symbol.id.0
                )));
            }
            if !symbols.insert(symbol.id) {
                return Err(CompileError::new(format!(
                    "duplicate reactive symbol id {}",
                    symbol.id.0
                )));
            }
        }

        let mut reads = HashSet::new();
        for (expr, deps) in &self.expr_reads {
            if exprs.get(*expr).is_none() {
                return Err(CompileError::new(format!(
                    "expr_reads references unknown expression {}",
                    expr.0
                )));
            }
            if !reads.insert(*expr) {
                return Err(CompileError::new(format!(
                    "duplicate expr_reads entry for expression {}",
                    expr.0
                )));
            }
            for dep in deps {
                if !symbols.contains(dep) {
                    return Err(CompileError::new(format!(
                        "expression {} reads unknown reactive symbol {}",
                        expr.0, dep.0
                    )));
                }
            }
        }

        let mut writes = HashSet::new();
        for (expr, deps) in &self.expr_writes {
            if exprs.get(*expr).is_none() {
                return Err(CompileError::new(format!(
                    "expr_writes references unknown expression {}",
                    expr.0
                )));
            }
            if !writes.insert(*expr) {
                return Err(CompileError::new(format!(
                    "duplicate expr_writes entry for expression {}",
                    expr.0
                )));
            }
            for dep in deps {
                if !symbols.contains(dep) {
                    return Err(CompileError::new(format!(
                        "expression {} writes unknown reactive symbol {}",
                        expr.0, dep.0
                    )));
                }
            }
        }

        for expression in exprs.iter() {
            if !reads.contains(&expression.id) && !writes.contains(&expression.id) {
                return Err(CompileError::new(format!(
                    "expression {} has no reactive read/write analysis entry",
                    expression.id.0
                )));
            }
        }
        Ok(())
    }
}
