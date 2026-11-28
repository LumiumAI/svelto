use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use svelte_ast::CompileError;

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct CompilerConfig {
    #[serde(default = "default_lang")]
    pub default_lang: String,
    #[serde(default = "default_target")]
    pub default_target: String,
    #[serde(default)]
    pub plugins: Vec<ExternalPluginSpec>,
}

impl Default for CompilerConfig {
    fn default() -> Self {
        Self {
            default_lang: default_lang(),
            default_target: default_target(),
            plugins: Vec::new(),
        }
    }
}

fn default_lang() -> String {
    "rs".into()
}

fn default_target() -> String {
    "rust".into()
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct ExternalPluginSpec {
    pub name: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl CompilerConfig {
    pub fn load(path: &Path) -> Result<Self, CompileError> {
        let source = std::fs::read_to_string(path).map_err(|error| {
            CompileError::new(format!("failed to read `{}`: {error}", path.display()))
        })?;
        Self::parse(&source)
    }

    pub fn parse(source: &str) -> Result<Self, CompileError> {
        toml::from_str(source)
            .map_err(|error| CompileError::new(format!("invalid svelte.config.toml: {error}")))
    }

    pub fn load_or_default(path: &Path) -> Result<Self, CompileError> {
        match std::fs::read_to_string(path) {
            Ok(source) => Self::parse(&source),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(CompileError::new(format!(
                "failed to read `{}`: {error}",
                path.display()
            ))),
        }
    }

    pub fn plugin(&self, name: &str) -> Option<&ExternalPluginSpec> {
        self.plugins.iter().find(|plugin| plugin.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_the_builtin_rust_pipeline() {
        let config = CompilerConfig::parse("").unwrap();
        assert_eq!(config.default_lang, "rs");
        assert_eq!(config.default_target, "rust");
        assert!(config.plugins.is_empty());
        assert_eq!(CompilerConfig::default(), config);
    }

    #[test]
    fn missing_configuration_uses_defaults() {
        let path = std::env::temp_dir().join(format!(
            "svelto-missing-config-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            CompilerConfig::load_or_default(&path).unwrap(),
            CompilerConfig::default()
        );
    }

    #[test]
    fn parses_external_plugin_process_configuration() {
        let config = CompilerConfig::parse(
            r#"
            default_lang = "lua"
            plugins = [
              { name = "svelte-plugin-js", command = "node", args = ["plugin.mjs"], env = { MODE = "test" } }
            ]
            "#,
        )
        .unwrap();
        assert_eq!(config.default_lang, "lua");
        let plugin = config.plugin("svelte-plugin-js").unwrap();
        assert_eq!(plugin.command.as_deref(), Some("node"));
        assert_eq!(plugin.args, ["plugin.mjs"]);
        assert_eq!(plugin.env.get("MODE").map(String::as_str), Some("test"));
    }

    #[test]
    fn rejects_invalid_configuration() {
        assert!(CompilerConfig::parse("plugins = [").is_err());
    }
}
