use svelte_ast::CompileError;
use svelte_plugin_rpc::{PluginClient, PluginConfig};

use crate::{CompilerConfig, ExternalPluginSpec, PluginRegistry};

/// Spawn and register all external plugins configured for a build.
///
/// The resulting adapters own clones of each persistent connection, so the
/// child process remains alive for the whole registry/build lifetime.
pub fn register_configured_plugins(
    config: &CompilerConfig,
    registry: &mut PluginRegistry,
) -> Result<usize, CompileError> {
    let mut registered = 0;
    for spec in &config.plugins {
        register_plugin(spec, registry)?;
        registered += 1;
    }
    Ok(registered)
}

fn register_plugin(
    spec: &ExternalPluginSpec,
    registry: &mut PluginRegistry,
) -> Result<(), CompileError> {
    if spec.name.trim().is_empty() {
        return Err(CompileError::new("external plugin name must not be empty"));
    }
    if spec
        .command
        .as_deref()
        .is_some_and(|command| command.trim().is_empty())
    {
        return Err(CompileError::new(format!(
            "plugin `{}` has an empty command",
            spec.name
        )));
    }
    let program = plugin_program(spec);
    let mut process = PluginConfig::new(program).args(spec.args.iter().cloned());
    for (key, value) in &spec.env {
        process = process.env(key, value);
    }

    let client = PluginClient::launch(process)?;
    let lang_id = client.lang_id().map(str::to_owned);
    let target_id = client.target_id().map(str::to_owned);

    if let Some(lang_id) = &lang_id {
        if registry.has_frontend(lang_id) {
            return Err(CompileError::new(format!(
                "plugin `{}` advertises duplicate frontend `{lang_id}`",
                spec.name
            )));
        }
    }
    if let Some(target_id) = &target_id {
        if registry.has_generator(target_id) {
            return Err(CompileError::new(format!(
                "plugin `{}` advertises duplicate generator `{target_id}`",
                spec.name
            )));
        }
    }
    if lang_id.is_none() && target_id.is_none() {
        return Err(CompileError::new(format!(
            "plugin `{}` advertises neither a frontend nor a generator",
            spec.name
        )));
    }

    if lang_id.is_some() {
        registry.register_frontend(Box::new(client.language_frontend()?))?;
    }
    if target_id.is_some() {
        registry.register_generator(Box::new(client.code_generator()?))?;
    }
    Ok(())
}

fn plugin_program(spec: &ExternalPluginSpec) -> String {
    spec.command.clone().unwrap_or_else(|| {
        if spec.name.starts_with("svelte-plugin-") {
            spec.name.clone()
        } else {
            format!("svelte-plugin-{}", spec.name)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_plugin_names_from_path() {
        let spec = ExternalPluginSpec {
            name: "js".into(),
            command: None,
            args: vec![],
            env: Default::default(),
        };
        assert_eq!(plugin_program(&spec), "svelte-plugin-js");

        let spec = ExternalPluginSpec {
            name: "svelte-plugin-go".into(),
            command: None,
            args: vec![],
            env: Default::default(),
        };
        assert_eq!(plugin_program(&spec), "svelte-plugin-go");
    }

    #[test]
    fn rejects_empty_plugin_names_before_spawning() {
        let config = CompilerConfig {
            plugins: vec![ExternalPluginSpec {
                name: String::new(),
                command: None,
                args: vec![],
                env: Default::default(),
            }],
            ..CompilerConfig::default()
        };
        let error =
            register_configured_plugins(&config, &mut PluginRegistry::default()).unwrap_err();
        assert!(error.to_string().contains("name must not be empty"));
    }

    #[test]
    fn explicit_commands_override_path_resolution() {
        let spec = ExternalPluginSpec {
            name: "js".into(),
            command: Some("node".into()),
            args: vec!["plugin.mjs".into()],
            env: Default::default(),
        };
        assert_eq!(plugin_program(&spec), "node");
    }
}
