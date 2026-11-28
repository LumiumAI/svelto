use svelte_ast::{
    CodeGenerator, ComponentIr, EmitOptions, GeneratedOutput, LanguageFrontend, ScriptInfo,
};

use crate::client::PluginClient;
use crate::config::PluginConfig;
use crate::error::PluginError;
use crate::frontend::RpcLanguageFrontend;
use crate::generator::RpcCodeGenerator;
use crate::protocol::InitializeResult;

/// An external plugin that implements both the language-frontend and
/// code-generator seams over one persistent child process.
#[derive(Clone)]
pub struct ExternalPlugin {
    client: PluginClient,
    frontend: RpcLanguageFrontend,
    generator: RpcCodeGenerator,
}

impl ExternalPlugin {
    /// Spawn one dual-capability plugin and initialize it.
    pub fn launch(config: PluginConfig) -> Result<Self, PluginError> {
        Self::from_client(PluginClient::launch(config)?)
    }

    /// Wrap an already initialized connection. Both capabilities must be
    /// advertised by `initialize`; use the individual adapters otherwise.
    pub fn from_client(client: PluginClient) -> Result<Self, PluginError> {
        let frontend = client.language_frontend()?;
        let generator = client.code_generator()?;
        Ok(Self {
            client,
            frontend,
            generator,
        })
    }

    pub fn client(&self) -> &PluginClient {
        &self.client
    }

    pub fn metadata(&self) -> &InitializeResult {
        self.client.metadata()
    }

    /// Clone the frontend adapter while continuing to share the same process.
    pub fn language_frontend(&self) -> RpcLanguageFrontend {
        self.frontend.clone()
    }

    /// Clone the generator adapter while continuing to share the same process.
    pub fn code_generator(&self) -> RpcCodeGenerator {
        self.generator.clone()
    }

    pub fn shutdown(&self) -> Result<(), PluginError> {
        self.client.shutdown()
    }
}

impl LanguageFrontend for ExternalPlugin {
    fn lang_id(&self) -> &str {
        self.frontend.lang_id()
    }

    fn lexer_spec(&self) -> Option<&svelte_ast::LexerSpec> {
        self.frontend.lexer_spec()
    }

    fn scan_balanced_expr(&self, src: &str, start: usize) -> Result<usize, svelte_ast::ParseError> {
        self.frontend.scan_balanced_expr(src, start)
    }

    fn parse_each_header(
        &self,
        src: &str,
        header_span: svelte_ast::Span,
        expr_table: &mut svelte_ast::ExprTable,
    ) -> Result<svelte_ast::EachHeader, svelte_ast::ParseError> {
        self.frontend
            .parse_each_header(src, header_span, expr_table)
    }

    fn analyze(
        &self,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &svelte_ast::ExprTable,
    ) -> Result<ScriptInfo, svelte_ast::CompileError> {
        self.frontend.analyze(module_script, instance_script, exprs)
    }

    fn analyze_source(
        &self,
        source: &str,
        source_name: &str,
        module_script: Option<&str>,
        instance_script: Option<&str>,
        exprs: &svelte_ast::ExprTable,
    ) -> Result<ScriptInfo, svelte_ast::CompileError> {
        self.frontend
            .analyze_source(source, source_name, module_script, instance_script, exprs)
    }
}

impl CodeGenerator for ExternalPlugin {
    fn target_id(&self) -> &str {
        self.generator.target_id()
    }

    fn supported_frontends(&self) -> &[String] {
        self.generator.supported_frontends()
    }

    fn generate(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, svelte_ast::CompileError> {
        self.generator.generate(ir, script, options)
    }

    fn generate_with_exprs(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        exprs: &svelte_ast::ExprTable,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, svelte_ast::CompileError> {
        self.generator
            .generate_with_exprs(ir, script, exprs, options)
    }
}

/// Short alias for [`ExternalPlugin`].
pub type RpcPlugin = ExternalPlugin;
