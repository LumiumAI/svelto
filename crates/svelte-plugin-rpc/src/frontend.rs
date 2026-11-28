use svelte_ast::{
    CompileError, EachHeader, ExprId, ExprTable, LanguageFrontend, LexerSpec, ParseError,
    ScriptInfo, Span,
};

use crate::client::PluginClient;
use crate::error::PluginError;
use crate::protocol::EachHeaderResult;

/// A [`LanguageFrontend`] adapter backed by a persistent plugin process.
#[derive(Clone)]
pub struct RpcLanguageFrontend {
    client: PluginClient,
    lang_id: String,
    lexer_spec: Option<LexerSpec>,
}

impl RpcLanguageFrontend {
    pub fn launch(config: crate::PluginConfig) -> Result<Self, PluginError> {
        Self::from_client(PluginClient::launch(config)?)
    }

    pub fn from_client(client: PluginClient) -> Result<Self, PluginError> {
        let lang_id = client
            .lang_id()
            .ok_or_else(|| PluginError::protocol("initialize result is missing lang_id"))?
            .to_owned();
        let lexer_spec = client.lexer_spec().cloned();
        Ok(Self {
            client,
            lang_id,
            lexer_spec,
        })
    }

    pub fn client(&self) -> &PluginClient {
        &self.client
    }
}

impl PluginClient {
    /// Create a frontend adapter that shares this connection.
    pub fn language_frontend(&self) -> Result<RpcLanguageFrontend, PluginError> {
        RpcLanguageFrontend::from_client(self.clone())
    }
}

impl LanguageFrontend for RpcLanguageFrontend {
    fn lang_id(&self) -> &str {
        &self.lang_id
    }

    fn lexer_spec(&self) -> Option<&LexerSpec> {
        self.lexer_spec.as_ref()
    }

    fn scan_balanced_expr(&self, src: &str, start: usize) -> Result<usize, ParseError> {
        self.client
            .scan_balanced_expr(src, start)
            .map_err(ParseError::from)
    }

    fn parse_each_header(
        &self,
        src: &str,
        header_span: Span,
        expr_table: &mut ExprTable,
    ) -> Result<EachHeader, ParseError> {
        let next_expr_id = u32::try_from(expr_table.expressions.len()).map_err(|_| {
            ParseError::new("expression table contains more than u32::MAX expressions")
        })?;
        let result: EachHeaderResult = self
            .client
            .parse_each_header(src, header_span, next_expr_id)
            .map_err(ParseError::from)?;

        let returned_len = u32::try_from(result.new_exprs.len())
            .map_err(|_| ParseError::new("plugin returned more than u32::MAX new expressions"))?;
        let end_id = next_expr_id.checked_add(returned_len).ok_or_else(|| {
            ParseError::new("plugin expression ids overflow the expression table")
        })?;

        // Validate the complete response before mutating the host table. This
        // prevents a malformed plugin response from leaving partial state.
        for (offset, expression) in result.new_exprs.iter().enumerate() {
            let expected = next_expr_id + offset as u32;
            if expression.id != ExprId(expected) {
                return Err(ParseError::new(format!(
                    "plugin returned expression id {} at position {offset}; expected {}",
                    expression.id.0, expected
                )));
            }
        }
        for id in [Some(result.header.iterable), result.header.key]
            .into_iter()
            .flatten()
        {
            if id.0 < next_expr_id || id.0 >= end_id {
                return Err(ParseError::new(format!(
                    "each header references expression id {} outside the newly allocated range {next_expr_id}..{end_id}",
                    id.0
                )));
            }
        }

        expr_table.expressions.extend(result.new_exprs);
        Ok(result.header)
    }

    fn analyze(
        &self,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        self.client
            .analyze(module_script, instance_script, exprs)
            .map_err(CompileError::from)
    }

    fn analyze_source(
        &self,
        source: &str,
        source_name: &str,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &ExprTable,
    ) -> Result<ScriptInfo, CompileError> {
        self.client
            .analyze_source(source, source_name, module_script, instance_script, exprs)
            .map_err(CompileError::from)
    }
}
