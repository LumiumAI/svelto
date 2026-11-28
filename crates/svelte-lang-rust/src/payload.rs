//! Stable, serializable plans shared with the Rust generator.
//!
//! The payload deliberately contains source strings, byte spans, symbol IDs,
//! and rewrite descriptors only. No `syn` or `proc_macro2` type crosses this
//! boundary, so the JSON in [`svelte_ast::ScriptInfo::host_data`] is durable.

use std::collections::HashSet;
use std::ops::Deref;

use serde::{Deserialize, Serialize, de::Error as _};
use svelte_ast::{ExprContext, ExprId, ReactiveKind, ScriptInfo, Span, SymbolId};

/// Current JSON payload version. Consumers must reject unknown versions.
pub const RUST_SCRIPT_PAYLOAD_VERSION: u32 = 1;

/// Opaque host data produced by [`crate::RustFrontend`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustScriptPayload {
    pub version: u32,
    /// Exact module `<script>` contents (without the HTML tag).
    pub module_source: String,
    /// Ordinary module items in source order.
    pub module_items: Vec<RustItemPlan>,
    /// Flattened `use` leaves from module and instance scripts.
    pub imports: Vec<RustImportPlan>,
    /// Component tags found in the template and their resolved imports.
    pub components: Vec<RustComponentPlan>,
    /// Typed props in declaration order.
    pub props: Vec<RustPropPlan>,
    /// Instance setup in source order. Rune declarations are distinguished from
    /// ordinary Rust items instead of being flattened into raw source.
    pub instance_items: Vec<RustInstanceItemPlan>,
    /// Exactly one plan per shared [`ExprId`].
    pub expressions: Vec<RustTemplateExprPlan>,
    /// Each-block patterns, index bindings, and key expressions.
    pub each_bindings: Vec<RustEachBindingPlan>,
    /// Published module, instance, and each scopes. Nested Rust scopes are used
    /// during analysis but remain an implementation detail.
    pub scopes: Vec<RustScopePlan>,
}

impl Default for RustScriptPayload {
    fn default() -> Self {
        Self {
            version: RUST_SCRIPT_PAYLOAD_VERSION,
            module_source: String::new(),
            module_items: Vec::new(),
            imports: Vec::new(),
            components: Vec::new(),
            props: Vec::new(),
            instance_items: Vec::new(),
            expressions: Vec::new(),
            each_bindings: Vec::new(),
            scopes: Vec::new(),
        }
    }
}

impl RustScriptPayload {
    /// Encodes the payload exactly as it appears in `ScriptInfo::host_data`.
    pub fn to_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Decodes and version-checks frontend host data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let payload: Self = serde_json::from_slice(bytes)?;
        if payload.version != RUST_SCRIPT_PAYLOAD_VERSION {
            return Err(serde_json::Error::custom(format!(
                "unsupported Rust script payload version {}; expected {RUST_SCRIPT_PAYLOAD_VERSION}",
                payload.version
            )));
        }
        Ok(payload)
    }

    /// Looks up a template expression plan by its shared expression ID.
    pub fn expression(&self, expr: ExprId) -> Option<&RustTemplateExprPlan> {
        self.expressions.iter().find(|plan| plan.expr_id == expr)
    }

    /// Decodes the payload from a completed script analysis.
    pub fn from_script_info(script: &ScriptInfo) -> Result<Self, serde_json::Error> {
        Self::from_bytes(&script.host_data)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustItemPlan {
    pub kind: RustItemKind,
    pub name: Option<String>,
    /// Exact item source, excluding surrounding whitespace.
    pub source: String,
    pub span: Span,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustItemKind {
    Use,
    Const,
    Static,
    Fn,
    Struct,
    Enum,
    Union,
    Trait,
    Impl,
    Mod,
    Type,
    Macro,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustInstanceItemPlan {
    Props {
        source: String,
        declarations: Vec<RustPropPlan>,
        span: Span,
    },
    State(RustStatePlan),
    Derived(RustDerivedPlan),
    Effect(RustEffectPlan),
    Raw(RustItemPlan),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustPropPlan {
    pub name: String,
    pub type_name: String,
    pub default: Option<RustExpressionPlan>,
    pub symbol: SymbolId,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustStatePlan {
    pub name: String,
    pub symbol: SymbolId,
    pub mutable: bool,
    pub type_name: Option<String>,
    pub initial: RustExpressionPlan,
    /// Exact `let` statement source.
    pub source: String,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustDerivedPlan {
    pub name: String,
    pub symbol: SymbolId,
    pub type_name: Option<String>,
    pub expression: RustExpressionPlan,
    /// Exact `let` statement source.
    pub source: String,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustEffectPlan {
    /// Exact `effect!` statement source.
    pub source: String,
    /// Exact block source and its host-language reactive projection.
    pub body: RustExpressionPlan,
    pub span: Span,
}

/// Parsed host expression plus everything the generator needs to rewrite it.
///
/// Access spans are UTF-8 byte offsets relative to [`Self::source`], while
/// `span` fields on containing item/template plans use the component coordinate
/// space (or script-relative coordinates for plain [`svelte_ast::LanguageFrontend::analyze`]).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustExpressionPlan {
    pub source: String,
    /// Reactive symbol IDs read by this expression, deduplicated and sorted.
    pub reads: Vec<SymbolId>,
    /// Reactive symbol IDs written by this expression, deduplicated and sorted.
    pub writes: Vec<SymbolId>,
    /// Occurrence-level rewrite metadata in source order.
    pub accesses: Vec<RustAccessPlan>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustTemplateExprPlan {
    pub expr_id: ExprId,
    pub span: Span,
    pub context: ExprContext,
    #[serde(flatten)]
    pub expression: RustExpressionPlan,
}

impl Deref for RustTemplateExprPlan {
    type Target = RustExpressionPlan;

    fn deref(&self) -> &Self::Target {
        &self.expression
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustAccessKind {
    Read,
    Write,
    CompoundWrite,
    /// Existing `Signal::set` / `Signal::update` call. The call itself is the
    /// rewrite and must not be wrapped in `.get()`.
    SignalMethod,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustAccessPlan {
    pub symbol: SymbolId,
    pub kind: RustAccessKind,
    /// Span of the root reactive identifier, relative to expression source.
    pub span: Span,
    /// Span of the complete access/place expression (`user.name`, `items[0]`),
    /// relative to expression source.
    pub target_span: Span,
    /// Field/member chain rooted at the identifier. Empty for a scalar access.
    pub field_path: Vec<String>,
    /// Assignment operator for write plans (`=`, `+=`, ...).
    pub operator: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustBindingPlan {
    pub name: String,
    /// `None` denotes an ordinary Rust binding that shadows reactive names.
    pub symbol: Option<SymbolId>,
    pub mutable: bool,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustEachBindingPlan {
    pub iterable: ExprId,
    pub item_pattern: String,
    pub item_pattern_span: Span,
    /// Signal handle for the complete iterable item. Simple `as item` patterns
    /// alias this symbol directly; destructuring plans derive child signals.
    pub item_signal: SymbolId,
    pub index_binding: Option<String>,
    pub index_binding_span: Option<Span>,
    /// Signal handle for the item index, when an index binding is present.
    pub index_signal: Option<SymbolId>,
    pub key: Option<ExprId>,
    /// Raw-item key callback plan. Runtime key callbacks receive `&Item`
    /// before item/index signal handles exist.
    pub key_plan: Option<RustKeyExpressionPlan>,
    /// Pattern bindings. Each entry points at the signal handle that must be
    /// read with `.get()` in generated item-scope expressions.
    pub bindings: Vec<RustBindingPlan>,
    pub scope_id: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustKeyExpressionPlan {
    pub expr_id: ExprId,
    pub source: String,
    /// Reactive symbols outside this each scope. These keep normal `.get()`
    /// rewrites inside the raw-item key callback.
    pub outer_reads: Vec<SymbolId>,
    /// Item-pattern accesses rewritten against the callback's raw `&Item`.
    pub item_accesses: Vec<RustKeyAccessPlan>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustKeyAccessPlan {
    pub symbol: SymbolId,
    /// Root binding identifier, relative to key expression source.
    ///
    /// For destructured item patterns, project this binding from the enclosing
    /// [`RustEachBindingPlan::item_pattern`] against the raw callback item.
    pub span: Span,
    /// Complete raw item access (`item`, `item.0`, `item.name`), relative to
    /// key expression source.
    pub target_span: Span,
    pub field_path: Vec<String>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustScopeKind {
    Module,
    Instance,
    Each,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustScopePlan {
    pub id: u32,
    pub parent: Option<u32>,
    pub kind: RustScopeKind,
    pub bindings: Vec<RustBindingPlan>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RustImportKind {
    Named,
    Glob,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustImportPlan {
    /// Full imported path, including the leaf name for named imports.
    pub path: String,
    /// Local binding name, or `*` for a glob.
    pub name: String,
    pub alias: Option<String>,
    pub kind: RustImportKind,
    pub source: String,
    pub span: Span,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RustComponentPlan {
    /// Local component identifier used as the template tag.
    pub name: String,
    /// Resolved import path, if the component was introduced by `use`.
    pub import_path: Option<String>,
    pub span: Span,
}

impl RustExpressionPlan {
    pub(crate) fn from_projection(source: String, projection: ExpressionProjection) -> Self {
        let mut reads: Vec<_> = projection.reads.into_iter().collect();
        let mut writes: Vec<_> = projection.writes.into_iter().collect();
        reads.sort_by_key(|symbol| symbol.0);
        writes.sort_by_key(|symbol| symbol.0);
        let mut accesses = projection.accesses;
        accesses.sort_by(|left, right| {
            left.span
                .start
                .cmp(&right.span.start)
                .then(left.span.end.cmp(&right.span.end))
                .then(access_kind_rank(left.kind).cmp(&access_kind_rank(right.kind)))
                .then(left.field_path.cmp(&right.field_path))
                .then(left.operator.cmp(&right.operator))
        });
        accesses.dedup_by(|left, right| left == right);
        Self {
            source,
            reads,
            writes,
            accesses,
        }
    }
}

fn access_kind_rank(kind: RustAccessKind) -> u8 {
    match kind {
        RustAccessKind::Read => 0,
        RustAccessKind::Write => 1,
        RustAccessKind::CompoundWrite => 2,
        RustAccessKind::SignalMethod => 3,
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ExpressionProjection {
    pub reads: HashSet<SymbolId>,
    pub writes: HashSet<SymbolId>,
    pub accesses: Vec<RustAccessPlan>,
    pub warnings: Vec<svelte_ast::Diagnostic>,
}

/// Convenience helpers for generator implementations.
impl RustScriptPayload {
    pub fn symbol_kind(&self, symbol: SymbolId) -> Option<ReactiveKind> {
        self.props
            .iter()
            .find(|prop| prop.symbol == symbol)
            .map(|_| ReactiveKind::Prop)
            .or_else(|| {
                self.each_bindings.iter().find_map(|each| {
                    (each.item_signal == symbol
                        || each.index_signal == Some(symbol)
                        || each
                            .bindings
                            .iter()
                            .any(|binding| binding.symbol == Some(symbol)))
                    .then_some(ReactiveKind::Signal)
                })
            })
            .or_else(|| {
                self.instance_items.iter().find_map(|item| match item {
                    RustInstanceItemPlan::State(state) if state.symbol == symbol => {
                        Some(ReactiveKind::Signal)
                    }
                    RustInstanceItemPlan::Derived(derived) if derived.symbol == symbol => {
                        Some(ReactiveKind::Derived)
                    }
                    _ => None,
                })
            })
    }
}
