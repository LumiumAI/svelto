use svelte_ast::{
    CodeGenerator, CompileError, ComponentIr, EmitOptions, ExprTable, GeneratedOutput, ScriptInfo,
};

use crate::client::PluginClient;
use crate::error::PluginError;

/// A [`CodeGenerator`] adapter backed by a persistent plugin process.
#[derive(Clone)]
pub struct RpcCodeGenerator {
    client: PluginClient,
    target_id: String,
    supported_frontends: Vec<String>,
}

impl RpcCodeGenerator {
    pub fn launch(config: crate::PluginConfig) -> Result<Self, PluginError> {
        Self::from_client(PluginClient::launch(config)?)
    }

    pub fn from_client(client: PluginClient) -> Result<Self, PluginError> {
        let target_id = client
            .target_id()
            .ok_or_else(|| PluginError::protocol("initialize result is missing target_id"))?
            .to_owned();
        let supported_frontends = client
            .supported_frontends()
            .map(|frontends| frontends.to_vec())
            .unwrap_or_default();
        Ok(Self {
            client,
            target_id,
            supported_frontends,
        })
    }

    pub fn client(&self) -> &PluginClient {
        &self.client
    }
}

impl PluginClient {
    /// Create a generator adapter that shares this connection.
    pub fn code_generator(&self) -> Result<RpcCodeGenerator, PluginError> {
        RpcCodeGenerator::from_client(self.clone())
    }
}

impl CodeGenerator for RpcCodeGenerator {
    fn target_id(&self) -> &str {
        &self.target_id
    }

    fn supported_frontends(&self) -> &[String] {
        &self.supported_frontends
    }

    fn generate(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        self.client
            .generate(ir, script, options)
            .map_err(CompileError::from)
    }

    fn generate_with_exprs(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        exprs: &ExprTable,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        self.client
            .generate_with_exprs(ir, script, exprs, options)
            .map_err(CompileError::from)
    }
}
