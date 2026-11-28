use serde::{Deserialize, Serialize};

use crate::{CompileError, ComponentIr, ExprTable, ScriptInfo};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RenderMode {
    Client,
    Ssr,
    Hydrate,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EmitOptions {
    pub mode: RenderMode,
    pub module_name: String,
    pub emit_source_maps: bool,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            mode: RenderMode::Client,
            module_name: "Component".into(),
            emit_source_maps: false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GeneratedFile {
    pub relative_path: String,
    pub contents: String,
    pub source_map: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct GeneratedOutput {
    pub files: Vec<GeneratedFile>,
    pub css: Option<String>,
}

/// Seam 2: target/runtime emission from language-agnostic IR.
pub trait CodeGenerator: Send + Sync {
    fn target_id(&self) -> &str;
    fn supported_frontends(&self) -> &[String];

    fn generate(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError>;

    /// Expression-aware emission. The original `generate` method remains for
    /// compatibility; generators that need standard expression source should
    /// override this hook instead of hiding a private codec in `host_data`.
    fn generate_with_exprs(
        &self,
        ir: &ComponentIr,
        script: &ScriptInfo,
        _exprs: &ExprTable,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        self.generate(ir, script, options)
    }
}
