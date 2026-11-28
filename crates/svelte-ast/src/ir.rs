use serde::{Deserialize, Serialize};

use crate::{EachHeader, ExprId, NodeId, SymbolId};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ComponentIr {
    pub name: String,
    pub scope_class: Option<String>,
    pub scoped_css: Option<String>,
    pub root: FragmentIr,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct FragmentIr {
    pub nodes: Vec<DomNodeIr>,
    pub bindings: Vec<BindingIr>,
    pub events: Vec<EventIr>,
    pub regions: Vec<RegionIr>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DomNodeIr {
    Element {
        id: NodeId,
        tag: String,
        static_attrs: Vec<(String, String)>,
        children: Vec<NodeId>,
    },
    Text {
        id: NodeId,
        initial: String,
    },
    Comment {
        id: NodeId,
        value: String,
    },
    Anchor {
        id: NodeId,
    },
    Component {
        id: NodeId,
        name: String,
        props: Vec<(String, PropValueIr)>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum PropValueIr {
    Static(String),
    Expr(ExprId),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum BindingIr {
    Text {
        target: NodeId,
        expr: ExprId,
        deps: Vec<SymbolId>,
    },
    Attr {
        target: NodeId,
        name: String,
        expr: ExprId,
        deps: Vec<SymbolId>,
    },
    ClassToggle {
        target: NodeId,
        class_name: String,
        expr: ExprId,
        deps: Vec<SymbolId>,
    },
    /// Dynamic class expression plus the static/scoped classes that must be
    /// preserved when the expression is applied.
    ClassExpr {
        target: NodeId,
        expr: ExprId,
        deps: Vec<SymbolId>,
        base_class: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventIr {
    pub target: NodeId,
    pub event_name: String,
    pub handler: ExprId,
}

// The inline shape is part of the stable serialized IR contract.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RegionIr {
    If {
        anchor: NodeId,
        /// `None` marks the final `{:else}` branch.
        branches: Vec<(Option<ExprId>, Vec<SymbolId>, FragmentIr)>,
    },
    Each {
        anchor: NodeId,
        header: EachHeader,
        deps: Vec<SymbolId>,
        body: FragmentIr,
        fallback: Option<FragmentIr>,
    },
}
