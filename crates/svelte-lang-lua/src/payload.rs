//! Versioned JSON plans consumed by `svelte-gen-lua`.
//!
//! Only source strings, spans, symbol IDs, and rewrite descriptors cross this
//! boundary. `full_moon` ASTs are deliberately never serialized. Instance items
//! use serde's external tagging (`{"state": {...}}`, `{"raw": {...}}`, etc.).

use std::ops::Deref;

use serde::{Deserialize, Serialize, de::Error as _};
use svelte_ast::{ExprContext, ExprId, ScriptInfo, Span, SymbolId};

/// Current Lua script payload version.
pub const LUA_SCRIPT_PAYLOAD_VERSION: u32 = 1;

/// Opaque JSON stored in [`ScriptInfo::host_data`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaScriptPayload {
    /// Payload format version, currently [`LUA_SCRIPT_PAYLOAD_VERSION`].
    pub version: u32,
    /// Module statements in source order, including `require` imports.
    pub module_items: Vec<LuaItemPlan>,
    /// Template component tags and their resolved `require` paths.
    pub components: Vec<LuaComponentPlan>,
    /// Flattened component props in declaration order.
    pub props: Vec<LuaPropPlan>,
    /// Instance setup in source order.
    pub instance_items: Vec<LuaInstanceItemPlan>,
    /// Exactly one plan per shared [`ExprId`], in expression-table order.
    pub expressions: Vec<LuaTemplateExprPlan>,
    /// Each-block item/index signals and key callback plans.
    pub each_bindings: Vec<LuaEachBindingPlan>,
}

impl Default for LuaScriptPayload {
    fn default() -> Self {
        Self {
            version: LUA_SCRIPT_PAYLOAD_VERSION,
            module_items: Vec::new(),
            components: Vec::new(),
            props: Vec::new(),
            instance_items: Vec::new(),
            expressions: Vec::new(),
            each_bindings: Vec::new(),
        }
    }
}

impl LuaScriptPayload {
    /// Encodes this payload exactly as frontend host data.
    pub fn to_bytes(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    /// Decodes host data and rejects unsupported payload versions.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        let payload: Self = serde_json::from_slice(bytes)?;
        if payload.version != LUA_SCRIPT_PAYLOAD_VERSION {
            return Err(serde_json::Error::custom(format!(
                "unsupported Lua script payload version {}; expected {LUA_SCRIPT_PAYLOAD_VERSION}",
                payload.version
            )));
        }
        Ok(payload)
    }

    /// Decodes a completed script analysis.
    pub fn from_script_info(script: &ScriptInfo) -> Result<Self, serde_json::Error> {
        Self::from_bytes(&script.host_data)
    }

    /// Looks up a template expression by shared expression ID.
    pub fn expression(&self, expr: ExprId) -> Option<&LuaTemplateExprPlan> {
        self.expressions.iter().find(|plan| plan.expr_id == expr)
    }
}

/// An ordinary module item or an instance raw item.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaItemPlan {
    /// Whether this statement is a component import or ordinary Lua.
    pub kind: LuaItemKind,
    /// Local binding introduced by the statement, when it has one.
    pub name: Option<String>,
    /// Exact source excluding surrounding whitespace.
    pub source: String,
    /// Component-relative span, or script-relative span for plain `analyze`.
    pub span: Span,
}

/// Distinguishes component imports from other Lua statements.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LuaItemKind {
    /// A `local name = require("path")` statement.
    Require,
    /// Any other Lua statement.
    Raw,
}

/// A template component and its optional `require` resolution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaComponentPlan {
    /// Local component identifier used as the template tag.
    pub name: String,
    /// Module path passed to Lua's `require`, when resolved.
    pub require_path: Option<String>,
    /// Component tag span in the template source.
    pub span: Span,
}

/// Instance setup order, externally tagged as `props`, `state`, `derived`,
/// `effect`, or `raw` in payload version 1.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LuaInstanceItemPlan {
    /// A `_props({ name = default, ... })` declaration.
    Props {
        /// Exact `_props` call source.
        source: String,
        /// Props declared by this call, also flattened into the payload.
        declarations: Vec<LuaPropPlan>,
        /// Span of the complete call.
        span: Span,
    },
    /// A `_state(initial)` declaration.
    State(LuaStatePlan),
    /// A `_derived(function() return value end)` declaration.
    Derived(LuaDerivedPlan),
    /// An `_effect(function() ... end)` declaration.
    Effect(LuaEffectPlan),
    /// Ordinary Lua emitted verbatim by the generator.
    Raw(LuaItemPlan),
}

/// A component prop. Lua values are dynamically typed (`type_name` is `any`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaPropPlan {
    /// Prop and generated local binding name.
    pub name: String,
    /// Dynamic Lua type marker (`any`).
    pub type_name: String,
    /// Default expression; `false` and `nil` remain explicit defaults.
    pub default: Option<LuaExpressionPlan>,
    /// Reactive symbol used by template dependency analysis.
    pub symbol: SymbolId,
    /// Prop name span in component source.
    pub span: Span,
}

/// A `_state(initial)` declaration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaStatePlan {
    /// Generated signal binding name.
    pub name: String,
    /// Reactive symbol ID.
    pub symbol: SymbolId,
    /// Lua state signals are mutable through `:set()` and `:update()`.
    pub mutable: bool,
    /// Lua has no static type annotation; this is currently `None`.
    pub type_name: Option<String>,
    /// Exact initializer expression and its reactive projection.
    pub initial: LuaExpressionPlan,
    /// Exact complete `local` declaration source.
    pub source: String,
    /// Declaration span in component source.
    pub span: Span,
}

/// A `_derived(fn)` declaration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaDerivedPlan {
    /// Generated derived binding name.
    pub name: String,
    /// Reactive symbol ID.
    pub symbol: SymbolId,
    /// Lua has no static type annotation; this is currently `None`.
    pub type_name: Option<String>,
    /// Callback return expression; the generator wraps it in a function.
    pub expression: LuaExpressionPlan,
    /// Exact complete `local` declaration source.
    pub source: String,
    /// Declaration span in component source.
    pub span: Span,
}

/// An `_effect(fn)` declaration.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaEffectPlan {
    /// Exact complete effect call source.
    pub source: String,
    /// Callback expression, or a statement body accepted by the generator.
    pub body: LuaExpressionPlan,
    /// Effect call span in component source.
    pub span: Span,
}

/// Exact Lua source and occurrence-level reactive rewrite metadata.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaExpressionPlan {
    /// Exact Lua source without surrounding Svelte braces.
    pub source: String,
    /// Reactive symbols read, deduplicated and sorted by ID.
    pub reads: Vec<SymbolId>,
    /// Reactive symbols written, deduplicated and sorted by ID.
    pub writes: Vec<SymbolId>,
    /// Occurrence-level rewrites in source order.
    pub accesses: Vec<LuaAccessPlan>,
}

/// One plan per shared expression table entry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaTemplateExprPlan {
    /// Shared expression table ID.
    pub expr_id: ExprId,
    /// Expression span in component source.
    pub span: Span,
    /// Svelte expression context.
    pub context: ExprContext,
    /// Flattened source, dependencies, and rewrite metadata.
    pub expression: LuaExpressionPlan,
}

impl Deref for LuaTemplateExprPlan {
    type Target = LuaExpressionPlan;

    fn deref(&self) -> &Self::Target {
        &self.expression
    }
}

/// Reactive meaning of one source occurrence.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LuaAccessKind {
    /// A plain reactive read, rewritten to `signal:get()`.
    Read,
    /// A direct assignment, recorded as rebinding and rejected by generation.
    Write,
    /// Reserved for languages with compound assignment; Lua 5.4 does not emit it.
    CompoundWrite,
    /// A `:get()`, `:set()`, or `:update()` call emitted verbatim.
    SignalMethod,
}

/// UTF-8 byte spans relative to [`LuaExpressionPlan::source`].
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaAccessPlan {
    /// Reactive symbol accessed at the root identifier.
    pub symbol: SymbolId,
    /// Read, write, or explicit signal method.
    pub kind: LuaAccessKind,
    /// Root identifier span.
    pub span: Span,
    /// Complete receiver/place span, containing [`Self::span`].
    pub target_span: Span,
    /// Dot-member chain rooted at the identifier.
    pub field_path: Vec<String>,
    /// Assignment operator, or `get`/`set`/`update` for signal methods.
    pub operator: Option<String>,
}

/// A binding published in an each scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaBindingPlan {
    /// Lua binding name.
    pub name: String,
    /// Signal handle read with `:get()` in item-scope expressions.
    pub symbol: Option<SymbolId>,
    /// Binding span in component source.
    pub span: Span,
}

/// Each item/index signal handles and raw-item key metadata.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaEachBindingPlan {
    /// Outer-scope iterable expression.
    pub iterable: ExprId,
    /// Simple Lua item identifier.
    pub item_pattern: String,
    /// Item identifier span in component source.
    pub item_pattern_span: Span,
    /// Per-item `Signal<Item>` handle.
    pub item_signal: SymbolId,
    /// Optional Lua index identifier.
    pub index_binding: Option<String>,
    /// Index identifier span in component source.
    pub index_binding_span: Option<Span>,
    /// Per-item `Signal<usize>` handle when an index is bound.
    pub index_signal: Option<SymbolId>,
    /// Optional key expression, analyzed in item scope.
    pub key: Option<ExprId>,
    /// Raw-item key callback projection.
    pub key_plan: Option<LuaKeyExpressionPlan>,
    /// Item and index bindings in declaration order.
    pub bindings: Vec<LuaBindingPlan>,
    /// Runtime template indices are zero-based.
    #[serde(default)]
    pub index_base: u32,
}

/// Key callback source. Item accesses use the raw callback item, not a signal.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaKeyExpressionPlan {
    /// Shared key expression ID.
    pub expr_id: ExprId,
    /// Exact key expression source.
    pub source: String,
    /// Outer reactive reads that keep ordinary `:get()` rewrites.
    pub outer_reads: Vec<SymbolId>,
    /// Item occurrences rewritten to `__svelto_raw_item`.
    pub item_accesses: Vec<LuaKeyAccessPlan>,
}

/// A raw item occurrence rewritten to `__svelto_raw_item` by the generator.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LuaKeyAccessPlan {
    /// Each item signal whose raw value the callback receives.
    pub symbol: SymbolId,
    /// Root item identifier span in key source.
    pub span: Span,
    /// Complete raw item access span in key source.
    pub target_span: Span,
    /// Dot-member chain rooted at the raw item identifier.
    pub field_path: Vec<String>,
}
