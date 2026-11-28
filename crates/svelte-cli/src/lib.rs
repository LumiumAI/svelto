//! Compiler driver shared by the CLI, tests, and build integrations.

mod builtins;
mod config;
mod output;
mod plugins;

pub use builtins::registry_from_config;
pub use config::{CompilerConfig, ExternalPluginSpec};
pub use output::{write_output, write_output_with_css_path};
pub use plugins::register_configured_plugins;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use svelte_ast::{
    CodeGenerator, CompileError, ComponentIr, Diagnostic, EmitOptions, GeneratedFile,
    GeneratedOutput, LanguageFrontend, ParsedComponent, ScriptInfo,
};
use svelte_ir::lower_with_diagnostics;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompiledComponent {
    pub ir: ComponentIr,
    pub script: ScriptInfo,
    pub output: GeneratedOutput,
    pub warnings: Vec<Diagnostic>,
}

/// Unified in-process/RPC plugin registry.
#[derive(Default)]
pub struct PluginRegistry {
    frontends: HashMap<String, Box<dyn LanguageFrontend>>,
    generators: HashMap<String, Box<dyn CodeGenerator>>,
}

impl PluginRegistry {
    pub fn register_frontend(
        &mut self,
        frontend: Box<dyn LanguageFrontend>,
    ) -> Result<(), CompileError> {
        let id = frontend.lang_id().to_owned();
        if self.frontends.contains_key(&id) {
            return Err(CompileError::new(format!(
                "a frontend for language `{id}` is already registered"
            )));
        }
        self.frontends.insert(id, frontend);
        Ok(())
    }

    pub fn register_generator(
        &mut self,
        generator: Box<dyn CodeGenerator>,
    ) -> Result<(), CompileError> {
        let id = generator.target_id().to_owned();
        if self.generators.contains_key(&id) {
            return Err(CompileError::new(format!(
                "a generator for target `{id}` is already registered"
            )));
        }
        self.generators.insert(id, generator);
        Ok(())
    }

    pub fn frontend(&self, lang_id: &str) -> Result<&dyn LanguageFrontend, CompileError> {
        self.frontends
            .get(lang_id)
            .map(|frontend| frontend.as_ref())
            .ok_or_else(|| CompileError::new(format!("no frontend registered for `{lang_id}`")))
    }

    pub fn generator(&self, target_id: &str) -> Result<&dyn CodeGenerator, CompileError> {
        self.generators
            .get(target_id)
            .map(|generator| generator.as_ref())
            .ok_or_else(|| CompileError::new(format!("no generator registered for `{target_id}`")))
    }

    pub fn has_frontend(&self, lang_id: &str) -> bool {
        self.frontends.contains_key(lang_id)
    }

    pub fn has_generator(&self, target_id: &str) -> bool {
        self.generators.contains_key(target_id)
    }

    pub fn frontend_ids(&self) -> impl Iterator<Item = &str> {
        self.frontends.keys().map(String::as_str)
    }

    pub fn generator_ids(&self) -> impl Iterator<Item = &str> {
        self.generators.keys().map(String::as_str)
    }
}

/// Parse and compile source with an explicitly selected frontend/generator pair.
pub fn compile_source(
    source: &str,
    name: impl Into<String>,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    options: &EmitOptions,
) -> Result<CompiledComponent, CompileError> {
    let parsed = svelte_parser::parse_named(source, name, frontend)?;
    compile_parsed(parsed, frontend, generator, options)
}

/// Read and compile a `.svelte` file. The file stem becomes the component name.
pub fn compile_file(
    path: &Path,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    options: &EmitOptions,
) -> Result<CompiledComponent, CompileError> {
    let source = std::fs::read_to_string(path).map_err(|error| {
        CompileError::new(format!("failed to read `{}`: {error}", path.display()))
    })?;
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Component");
    compile_source(&source, name, frontend, generator, options)
}

pub fn parse_render_mode(value: &str) -> Result<svelte_ast::RenderMode, CompileError> {
    match value {
        "client" => Ok(svelte_ast::RenderMode::Client),
        "ssr" => Ok(svelte_ast::RenderMode::Ssr),
        "hydrate" => Ok(svelte_ast::RenderMode::Hydrate),
        _ => Err(CompileError::new(format!(
            "unknown render mode `{value}`; expected client, ssr, or hydrate"
        ))),
    }
}

/// Select plugins from a registry, compile a file, and write its artifacts.
pub fn build_file(
    path: &Path,
    registry: &PluginRegistry,
    lang_id: &str,
    target_id: &str,
    options: &EmitOptions,
    output_dir: &Path,
) -> Result<(CompiledComponent, Vec<PathBuf>), CompileError> {
    build_file_with_css_path(
        path,
        registry,
        lang_id,
        target_id,
        options,
        output_dir,
        "component.css",
    )
}

/// Build one component with an explicit CSS output path, allowing multi-file
/// builds to avoid overwriting a shared `component.css`.
pub fn build_file_with_css_path(
    path: &Path,
    registry: &PluginRegistry,
    lang_id: &str,
    target_id: &str,
    options: &EmitOptions,
    output_dir: &Path,
    css_relative_path: &str,
) -> Result<(CompiledComponent, Vec<PathBuf>), CompileError> {
    let frontend = registry.frontend(lang_id)?;
    let generator = registry.generator(target_id)?;
    compile_file_to_with_css_path(
        path,
        frontend,
        generator,
        options,
        output_dir,
        css_relative_path,
    )
}

/// Compile a file and write its generated artifacts with the hardened writer.
pub fn compile_file_to(
    path: &Path,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    options: &EmitOptions,
    output_dir: &Path,
) -> Result<(CompiledComponent, Vec<PathBuf>), CompileError> {
    compile_file_to_with_css_path(
        path,
        frontend,
        generator,
        options,
        output_dir,
        "component.css",
    )
}

/// Compile a file with an explicit CSS artifact path.
pub fn compile_file_to_with_css_path(
    path: &Path,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    options: &EmitOptions,
    output_dir: &Path,
    css_relative_path: &str,
) -> Result<(CompiledComponent, Vec<PathBuf>), CompileError> {
    let compiled = compile_file(path, frontend, generator, options)?;
    let written = write_output_with_css_path(&compiled.output, output_dir, css_relative_path)?;
    Ok((compiled, written))
}

/// Run the frontend, lowering, and generator stages for an already parsed file.
///
/// Keeping this function independent of plugin discovery makes the exact same
/// pipeline testable with in-process traits and out-of-process RPC adapters.
pub fn compile_parsed(
    parsed: ParsedComponent,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    options: &EmitOptions,
) -> Result<CompiledComponent, CompileError> {
    let module_script = parsed
        .ast
        .module_script
        .as_ref()
        .map(|script| script.content.as_str());
    let instance_script = parsed
        .ast
        .instance_script
        .as_ref()
        .map(|script| script.content.as_str());

    parsed.exprs.validate()?;
    let mut script = frontend.analyze_source(
        &parsed.ast.source,
        &parsed.ast.name,
        module_script,
        instance_script,
        &parsed.exprs,
    )?;
    script.validate(&parsed.exprs)?;
    if script.lang_id != frontend.lang_id() {
        return Err(CompileError::new(format!(
            "frontend `{}` returned ScriptInfo for language `{}`",
            frontend.lang_id(),
            script.lang_id
        )));
    }

    let supported = generator.supported_frontends();
    if !supported
        .iter()
        .any(|lang| lang == "*" || lang == &script.lang_id)
    {
        return Err(CompileError::new(format!(
            "generator `{}` does not support frontend language `{}`",
            generator.target_id(),
            script.lang_id
        )));
    }

    let lowered = lower_with_diagnostics(&parsed.ast, &script)?;
    svelte_ir::validate(&lowered.ir)?;
    let output = generator.generate_with_exprs(&lowered.ir, &script, &parsed.exprs, options)?;
    let mut warnings = std::mem::take(&mut script.warnings);
    warnings.extend(lowered.warnings);

    Ok(CompiledComponent {
        ir: lowered.ir,
        script,
        output,
        warnings,
    })
}

/// Deterministic warning formatter used by CLI and build.rs integrations.
pub fn format_diagnostics(diagnostics: &[Diagnostic]) -> String {
    diagnostics
        .iter()
        .map(|diagnostic| {
            let location = diagnostic
                .span
                .map(|span| format!(" ({}..{})", span.start, span.end))
                .unwrap_or_default();
            let code = diagnostic
                .code
                .as_deref()
                .map(|code| format!(" [{code}]"))
                .unwrap_or_default();
            format!(
                "{}{}{}: {}",
                diagnostic.severity_name(),
                code,
                location,
                diagnostic.message
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

trait DiagnosticSeverityName {
    fn severity_name(&self) -> &'static str;
}

impl DiagnosticSeverityName for Diagnostic {
    fn severity_name(&self) -> &'static str {
        match self.severity {
            svelte_ast::Severity::Error => "error",
            svelte_ast::Severity::Warning => "warning",
            svelte_ast::Severity::Info => "info",
        }
    }
}

/// Language-agnostic generator useful for inspecting and debugging the core IR.
#[derive(Clone, Copy, Debug, Default)]
pub struct IrDumper;

impl CodeGenerator for IrDumper {
    fn target_id(&self) -> &str {
        "ir-json"
    }

    fn supported_frontends(&self) -> &[String] {
        static SUPPORTED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        SUPPORTED.get_or_init(|| vec!["*".into()])
    }

    fn generate(
        &self,
        ir: &ComponentIr,
        _script: &ScriptInfo,
        options: &EmitOptions,
    ) -> Result<GeneratedOutput, CompileError> {
        let contents = serde_json::to_string_pretty(ir).map_err(|error| {
            CompileError::new(format!("failed to serialize ComponentIr: {error}"))
        })?;
        let file = GeneratedFile {
            relative_path: format!("{}.ir.json", safe_module_name(&options.module_name)),
            contents,
            source_map: None,
        };
        Ok(GeneratedOutput {
            files: vec![file],
            css: ir.scoped_css.clone(),
        })
    }
}

fn safe_module_name(name: &str) -> String {
    let sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "component".into()
    } else {
        sanitized
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use svelte_ast::{
        ComponentIr, EmitOptions, ExprTable, GeneratedFile, GeneratedOutput, ScriptInfo, Span,
        TemplateAst,
    };

    struct Frontend;
    impl LanguageFrontend for Frontend {
        fn lang_id(&self) -> &str {
            "test"
        }
        fn scan_balanced_expr(
            &self,
            _src: &str,
            start: usize,
        ) -> Result<usize, svelte_ast::ParseError> {
            Ok(start)
        }
        fn parse_each_header(
            &self,
            _src: &str,
            _header_span: Span,
            _expr_table: &mut ExprTable,
        ) -> Result<svelte_ast::EachHeader, svelte_ast::ParseError> {
            unreachable!()
        }
        fn analyze(
            &self,
            _module_script: Option<&str>,
            _instance_script: Option<&str>,
            _exprs: &ExprTable,
        ) -> Result<ScriptInfo, CompileError> {
            Ok(ScriptInfo {
                lang_id: "test".into(),
                host_data: b"opaque".to_vec(),
                ..ScriptInfo::default()
            })
        }
    }

    struct Generator;
    impl CodeGenerator for Generator {
        fn target_id(&self) -> &str {
            "mock"
        }
        fn supported_frontends(&self) -> &[String] {
            static SUPPORTED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
            SUPPORTED.get_or_init(|| vec!["test".into()])
        }
        fn generate(
            &self,
            ir: &ComponentIr,
            script: &ScriptInfo,
            _options: &EmitOptions,
        ) -> Result<GeneratedOutput, CompileError> {
            assert_eq!(script.host_data, b"opaque");
            Ok(GeneratedOutput {
                files: vec![GeneratedFile {
                    relative_path: format!("{}.txt", ir.name),
                    contents: ir.name.clone(),
                    source_map: None,
                }],
                css: ir.scoped_css.clone(),
            })
        }
    }

    fn parsed() -> ParsedComponent {
        ParsedComponent {
            ast: TemplateAst {
                name: "Example".into(),
                source: "<p>Hello</p>".into(),
                span: Span::new(0, 12),
                module_script: None,
                instance_script: None,
                styles: vec![],
                body: vec![],
            },
            exprs: ExprTable::default(),
        }
    }

    #[test]
    fn parses_render_modes() {
        assert_eq!(
            parse_render_mode("client").unwrap(),
            svelte_ast::RenderMode::Client
        );
        assert_eq!(
            parse_render_mode("ssr").unwrap(),
            svelte_ast::RenderMode::Ssr
        );
        assert_eq!(
            parse_render_mode("hydrate").unwrap(),
            svelte_ast::RenderMode::Hydrate
        );
        assert!(parse_render_mode("dom").is_err());
    }

    #[test]
    fn registry_rejects_duplicate_ids() {
        let mut registry = PluginRegistry::default();
        registry.register_frontend(Box::new(Frontend)).unwrap();
        assert!(registry.register_frontend(Box::new(Frontend)).is_err());
        registry.register_generator(Box::new(Generator)).unwrap();
        assert!(registry.register_generator(Box::new(Generator)).is_err());
        assert_eq!(registry.frontend("test").unwrap().lang_id(), "test");
        assert_eq!(registry.generator("mock").unwrap().target_id(), "mock");
    }

    #[test]
    fn registry_build_selects_plugins_and_writes_output() {
        let root =
            std::env::temp_dir().join(format!("svelto-registry-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let input = root.join("Example.svelte");
        std::fs::write(&input, "<p>Hello</p>").unwrap();

        let mut registry = PluginRegistry::default();
        registry.register_frontend(Box::new(Frontend)).unwrap();
        registry.register_generator(Box::new(Generator)).unwrap();
        let (compiled, written) = build_file(
            &input,
            &registry,
            "test",
            "mock",
            &EmitOptions::default(),
            &root.join("out"),
        )
        .unwrap();
        assert_eq!(compiled.ir.name, "Example");
        assert_eq!(written, vec![root.join("out/Example.txt")]);
        assert_eq!(std::fs::read_to_string(&written[0]).unwrap(), "Example");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn runs_pipeline_and_preserves_opaque_data() {
        let result =
            compile_parsed(parsed(), &Frontend, &Generator, &EmitOptions::default()).unwrap();
        assert_eq!(result.script.host_data, b"opaque");
        assert_eq!(result.output.files[0].relative_path, "Example.txt");
    }

    #[test]
    fn compiles_source_through_the_shared_pipeline() {
        let result = compile_source(
            "<p>Hello</p>",
            "Greeting",
            &Frontend,
            &Generator,
            &EmitOptions::default(),
        )
        .unwrap();
        assert_eq!(result.ir.name, "Greeting");
        assert_eq!(result.output.files[0].relative_path, "Greeting.txt");
    }

    #[test]
    fn ir_dumper_accepts_every_frontend() {
        let ir = ComponentIr {
            name: "Example".into(),
            scope_class: None,
            scoped_css: None,
            root: svelte_ast::FragmentIr::default(),
        };
        let output = IrDumper
            .generate(
                &ir,
                &ScriptInfo::default(),
                &EmitOptions {
                    module_name: "example".into(),
                    ..EmitOptions::default()
                },
            )
            .unwrap();
        assert_eq!(output.files[0].relative_path, "example.ir.json");
        assert!(output.files[0].contents.contains("\"name\": \"Example\""));
    }

    #[test]
    fn rejects_unsafe_plugin_output_paths() {
        let output = GeneratedOutput {
            files: vec![GeneratedFile {
                relative_path: "../escape.txt".into(),
                contents: "bad".into(),
                source_map: None,
            }],
            css: None,
        };
        let error = write_output(&output, Path::new("target/test-output")).unwrap_err();
        assert!(error.to_string().contains("unsafe generated output path"));
    }

    #[test]
    fn writes_files_and_css() {
        let root = std::env::temp_dir().join(format!("svelto-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let output = GeneratedOutput {
            files: vec![GeneratedFile {
                relative_path: "nested/example.txt".into(),
                contents: "ok".into(),
                source_map: None,
            }],
            css: Some(".x {}".into()),
        };
        let paths = write_output(&output, &root).unwrap();
        assert_eq!(paths.len(), 2);
        assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), "ok");
        assert_eq!(std::fs::read_to_string(&paths[1]).unwrap(), ".x {}");
        let _ = std::fs::remove_dir_all(root);
    }
}
