use serde::{Deserialize, Serialize};

use crate::{CompileError, ExprId, ExprTable, ParseError, ScriptInfo, Span};

/// Declarative lexical hints used to scan balanced expressions in-process.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LexerSpec {
    pub line_comments: Vec<String>,
    pub block_comments: Vec<(String, String)>,
    pub string_delimiters: Vec<char>,
    pub supports_rust_raw_strings: bool,
    pub supports_js_template_literals: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EachHeader {
    pub iterable: ExprId,
    pub item_pattern: Span,
    pub index_binding: Option<Span>,
    pub key: Option<ExprId>,
}

/// Seam 1: host-language lexing and reactive analysis.
pub trait LanguageFrontend: Send + Sync {
    fn lang_id(&self) -> &str;

    fn lexer_spec(&self) -> Option<&LexerSpec> {
        None
    }

    /// `start` is the byte offset immediately after the opening `{`.
    /// The returned offset points at the matching `}`.
    fn scan_balanced_expr(&self, src: &str, start: usize) -> Result<usize, ParseError>;

    fn parse_each_header(
        &self,
        src: &str,
        header_span: Span,
        expr_table: &mut ExprTable,
    ) -> Result<EachHeader, ParseError>;

    fn analyze(
        &self,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError>;

    /// Source-aware analysis used by compilers that need the complete template
    /// (notably the official Svelte JS oracle). Existing frontends keep working
    /// unchanged through the default implementation.
    fn analyze_source(
        &self,
        _source: &str,
        _source_name: &str,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        self.analyze(module_script, instance_script, exprs)
    }
}
