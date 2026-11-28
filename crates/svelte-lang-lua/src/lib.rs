#![warn(missing_docs)]

//! Native Rust Lua 5.4 frontend for Svelte.
//!
//! [`LuaFrontend`] parses scripts with `full_moon`, tracks reactive builtins and
//! lexical scopes, and stores [`LuaScriptPayload`] version 1 as JSON in
//! [`svelte_ast::ScriptInfo::host_data`]. The payload contains exact source and
//! byte-span rewrite plans, never `full_moon` ASTs.
//!
//! Generators should decode with [`LuaScriptPayload::from_bytes`] or
//! [`LuaScriptPayload::from_script_info`]. Access spans are UTF-8 byte offsets
//! relative to each expression's source. Each item/index handles are signals;
//! key callbacks instead receive the raw item described by
//! [`LuaEachBindingPlan::key_plan`].

mod analysis;
mod each;
mod payload;
mod scanner;
mod scope;

#[cfg(test)]
mod tests;

use svelte_ast::{
    CompileError, EachHeader, ExprTable, LanguageFrontend, ParseError, ScriptInfo, Span,
};

pub use payload::{
    LUA_SCRIPT_PAYLOAD_VERSION, LuaAccessKind, LuaAccessPlan, LuaBindingPlan, LuaComponentPlan,
    LuaDerivedPlan, LuaEachBindingPlan, LuaEffectPlan, LuaExpressionPlan, LuaInstanceItemPlan,
    LuaItemKind, LuaItemPlan, LuaKeyAccessPlan, LuaKeyExpressionPlan, LuaPropPlan,
    LuaScriptPayload, LuaStatePlan, LuaTemplateExprPlan,
};

/// In-process Lua script and template frontend.
#[derive(Clone, Debug, Default)]
pub struct LuaFrontend;

impl LuaFrontend {
    /// Creates a stateless Lua frontend.
    pub const fn new() -> Self {
        Self
    }

    /// Decodes and version-checks Lua frontend host data.
    pub fn decode_host_data(bytes: &[u8]) -> Result<LuaScriptPayload, serde_json::Error> {
        LuaScriptPayload::from_bytes(bytes)
    }
}

impl LanguageFrontend for LuaFrontend {
    fn lang_id(&self) -> &str {
        "lua"
    }

    fn lexer_spec(&self) -> Option<&svelte_ast::LexerSpec> {
        None
    }

    fn scan_balanced_expr(&self, source: &str, start: usize) -> Result<usize, ParseError> {
        scanner::scan_balanced_expr(source, start)
    }

    fn parse_each_header(
        &self,
        source: &str,
        header_span: Span,
        expr_table: &mut ExprTable,
    ) -> Result<EachHeader, ParseError> {
        each::parse_each_header(source, header_span, expr_table)
    }

    fn analyze(
        &self,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        analysis::analyze(module_script, instance_script, exprs)
    }

    fn analyze_source(
        &self,
        source: &str,
        source_name: &str,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        analysis::analyze_source(source, source_name, module_script, instance_script, exprs)
    }
}
