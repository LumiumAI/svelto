use serde::{Deserialize, Serialize};

use crate::{CompileError, Span};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct ExprId(pub u32);

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum ExprContext {
    Text,
    Attribute,
    ShorthandAttribute,
    EventHandler,
    IfCondition,
    EachIterable,
    EachKey,
    Directive,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Expression {
    pub id: ExprId,
    pub span: Span,
    /// Exact source text without the surrounding Svelte braces.
    pub source: String,
    pub context: ExprContext,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExprTable {
    pub expressions: Vec<Expression>,
}

impl ExprTable {
    pub fn alloc(&mut self, span: Span, source: impl Into<String>, context: ExprContext) -> ExprId {
        let id = ExprId(self.expressions.len() as u32);
        self.expressions.push(Expression {
            id,
            span,
            source: source.into(),
            context,
        });
        id
    }

    pub fn get(&self, id: ExprId) -> Option<&Expression> {
        self.expressions
            .get(id.0 as usize)
            .filter(|expression| expression.id == id)
    }

    pub fn source(&self, id: ExprId) -> Option<&str> {
        self.get(id).map(|expression| expression.source.as_str())
    }

    pub fn iter(&self) -> impl Iterator<Item = &Expression> {
        self.expressions.iter()
    }

    /// Validate the contiguous-id invariant relied on by every compiler stage.
    pub fn validate(&self) -> Result<(), CompileError> {
        for (index, expression) in self.expressions.iter().enumerate() {
            let expected = ExprId(u32::try_from(index).map_err(|_| {
                CompileError::new("expression table contains more than u32::MAX expressions")
            })?);
            if expression.id != expected {
                return Err(CompileError::new(format!(
                    "expression at position {index} has id {}; expected {}",
                    expression.id.0, expected.0
                )));
            }
            if expression.span.start > expression.span.end {
                return Err(CompileError::at(
                    "expression span ends before it starts",
                    expression.span,
                ));
            }
        }
        Ok(())
    }
}
