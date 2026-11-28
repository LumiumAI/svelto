use serde::{Deserialize, Serialize};

use crate::{EachHeader, ExprId, ExprTable};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub const fn is_empty(self) -> bool {
        self.end <= self.start
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct NodeId(pub u32);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ScriptBlock {
    pub span: Span,
    pub content_span: Span,
    pub content: String,
    pub lang: Option<String>,
    pub module: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct StyleBlock {
    pub span: Span,
    pub content_span: Span,
    pub content: String,
    pub lang: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TemplateAst {
    pub name: String,
    pub source: String,
    pub span: Span,
    pub module_script: Option<ScriptBlock>,
    pub instance_script: Option<ScriptBlock>,
    pub styles: Vec<StyleBlock>,
    pub body: Vec<Node>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Element(ElementNode),
    Component(ComponentNode),
    Text { span: Span, value: String },
    Comment { span: Span, value: String },
    Expression { span: Span, expr: ExprId },
    If(IfNode),
    Each(EachNode),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ElementNode {
    pub id: NodeId,
    pub tag: String,
    pub span: Span,
    pub attributes: Vec<Attribute>,
    pub children: Vec<Node>,
    pub self_closing: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ComponentNode {
    pub id: NodeId,
    pub name: String,
    pub span: Span,
    pub attributes: Vec<Attribute>,
    pub children: Vec<Node>,
    pub self_closing: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Attribute {
    Static {
        name: String,
        value: String,
        span: Span,
    },
    Expression {
        name: String,
        value: ExprId,
        span: Span,
    },
    Shorthand {
        name: String,
        value: ExprId,
        span: Span,
    },
    Event {
        event: String,
        handler: ExprId,
        span: Span,
    },
    Directive {
        kind: DirectiveKind,
        name: String,
        value: Option<ExprId>,
        span: Span,
    },
    Spread {
        value: ExprId,
        span: Span,
    },
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum DirectiveKind {
    Bind,
    Class,
    Style,
    Use,
    Transition,
    Animate,
    In,
    Out,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IfNode {
    pub id: NodeId,
    pub span: Span,
    pub branches: Vec<IfBranch>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct IfBranch {
    /// `None` is the final `{:else}` branch.
    pub condition: Option<ExprId>,
    pub span: Span,
    pub body: Vec<Node>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EachNode {
    pub id: NodeId,
    pub span: Span,
    pub header: EachHeader,
    pub body: Vec<Node>,
    pub fallback: Option<Vec<Node>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ParsedComponent {
    pub ast: TemplateAst,
    pub exprs: ExprTable,
}
