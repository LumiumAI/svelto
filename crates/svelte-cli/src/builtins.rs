use svelte_ast::CompileError;
use svelte_gen_lua::LuaGenerator;
use svelte_gen_rust::RustGenerator;
use svelte_lang_lua::LuaFrontend;
use svelte_lang_rust::RustFrontend;

use crate::{CompilerConfig, PluginRegistry, register_configured_plugins};

/// Register the native Rust pipeline and all configured external plugins.
pub fn registry_from_config(config: &CompilerConfig) -> Result<PluginRegistry, CompileError> {
    let mut registry = PluginRegistry::default();
    registry.register_frontend(Box::new(RustFrontend::new()))?;
    registry.register_generator(Box::new(RustGenerator::default()))?;
    registry.register_frontend(Box::new(LuaFrontend))?;
    registry.register_generator(Box::new(LuaGenerator::default()))?;
    register_configured_plugins(config, &mut registry)?;
    Ok(registry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_the_native_rust_pipeline() {
        let registry = registry_from_config(&CompilerConfig::default()).unwrap();
        assert_eq!(registry.frontend("rs").unwrap().lang_id(), "rs");
        assert_eq!(registry.generator("rust").unwrap().target_id(), "rust");
        assert_eq!(registry.frontend("lua").unwrap().lang_id(), "lua");
        assert_eq!(registry.generator("lua").unwrap().target_id(), "lua");
    }
}
