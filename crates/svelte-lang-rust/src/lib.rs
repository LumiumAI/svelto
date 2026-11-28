//! Rust language frontend for Svelte rune macros.
//!
//! The frontend parses scripts and template expressions with `syn`, tracks
//! lexical bindings explicitly, and publishes a versioned JSON payload for the
//! Rust generator. Reactive declarations are intentionally ordinary Rust token
//! syntax from `proc_macro2`'s perspective:
//!
//! ```text
//! props! { initial: i32 = 0, label: String }
//! let mut count = state!(initial);
//! let doubled = derived!(count * 2);
//! effect! { log(doubled); }
//! ```
//!
//! # Payload contract
//!
//! [`RustScriptPayload`] is serialized into
//! [`svelte_ast::ScriptInfo::host_data`]. It contains exact module/item/expression
//! source, ordered instance plans, typed props, imports/components, each-binding
//! signal handles, and occurrence-level access rewrites. Access spans are UTF-8
//! byte offsets relative to their expression source. Containing item/template
//! spans are component-relative for [`LanguageFrontend::analyze_source`] and
//! script-relative for [`LanguageFrontend::analyze`].
//!
//! Each item and index binding is represented by a synthetic signal symbol.
//! Iterable expressions are analyzed in the outer scope; body and index reads
//! use those signals for `.get()` rewrites, including tuple items and unkeyed
//! index aliases. Key names resolve in item scope, but
//! [`RustEachBindingPlan::key_plan`] separately marks raw `&Item` accesses because
//! runtime key callbacks run before item/index signals exist.
//!
//! No `syn` AST is serialized. Consumers should use
//! [`RustScriptPayload::from_bytes`] (or [`RustScriptPayload::from_script_info`])
//! and reject unknown payload versions.

mod analysis;
mod each;
mod imports;
mod payload;
mod scanner;
mod scope;
mod source;

use svelte_ast::{
    CompileError, EachHeader, ExprTable, LanguageFrontend, LexerSpec, ParseError, ScriptInfo, Span,
};

pub use payload::{
    RUST_SCRIPT_PAYLOAD_VERSION, RustAccessKind, RustAccessPlan, RustBindingPlan,
    RustComponentPlan, RustDerivedPlan, RustEachBindingPlan, RustEffectPlan, RustExpressionPlan,
    RustImportKind, RustImportPlan, RustInstanceItemPlan, RustItemKind, RustItemPlan,
    RustKeyAccessPlan, RustKeyExpressionPlan, RustPropPlan, RustScopeKind, RustScopePlan,
    RustScriptPayload, RustStatePlan, RustTemplateExprPlan,
};

/// Declarative lexical hints for tools that understand the shared scanner.
///
/// Rust's custom scanner is required for nested block comments and the
/// lifetime/character ambiguity, so [`RustFrontend::lexer_spec`] returns `None`
/// and the parser calls [`RustFrontend::scan_balanced_expr`] instead. The spec is
/// still public for editors and other consumers that only need basic hints.
pub fn rust_lexer_spec() -> LexerSpec {
    LexerSpec {
        line_comments: vec!["//".to_owned()],
        block_comments: vec![("/*".to_owned(), "*/".to_owned())],
        string_delimiters: vec!['\'', '"'],
        supports_rust_raw_strings: true,
        supports_js_template_literals: false,
    }
}

/// In-process Rust script/template frontend.
#[derive(Clone, Debug)]
pub struct RustFrontend {
    spec: LexerSpec,
}

impl Default for RustFrontend {
    fn default() -> Self {
        Self::new()
    }
}

impl RustFrontend {
    pub fn new() -> Self {
        Self {
            spec: rust_lexer_spec(),
        }
    }

    /// Basic Rust lexer hints. See [`rust_lexer_spec`] for why the trait adapter
    /// selects the frontend's context-aware scanner instead.
    pub fn spec(&self) -> &LexerSpec {
        &self.spec
    }

    /// Decodes and version-checks a payload from `ScriptInfo::host_data`.
    pub fn decode_host_data(bytes: &[u8]) -> Result<RustScriptPayload, serde_json::Error> {
        RustScriptPayload::from_bytes(bytes)
    }
}

impl LanguageFrontend for RustFrontend {
    fn lang_id(&self) -> &str {
        "rs"
    }

    fn lexer_spec(&self) -> Option<&LexerSpec> {
        // The shared hint scanner cannot distinguish `'a` from `'a'` and does
        // not nest Rust block comments. Opting into the frontend callback keeps
        // component parsing on the fully Rust-aware path.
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
        analysis::analyze(self, module_script, instance_script, exprs)
    }

    fn analyze_source(
        &self,
        source: &str,
        source_name: &str,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        analysis::analyze_source(
            self,
            source,
            source_name,
            module_script,
            instance_script,
            exprs,
        )
    }
}

#[cfg(test)]
mod tests;
