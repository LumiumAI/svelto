//! Browser WASM entrypoint for Lua and Rust component compilation.

use svelte_ast::{
    CodeGenerator, CompileError, ComponentIr, Diagnostic, EmitOptions, GeneratedFile,
    GeneratedOutput, LanguageFrontend, RenderMode, ScriptInfo,
};
use svelte_gen_lua::LuaGenerator;
use svelte_gen_rust::RustGenerator;
use svelte_ir::{lower_with_diagnostics, validate};
use svelte_lang_lua::LuaFrontend;
use svelte_lang_rust::RustFrontend;
use svelte_parser::parse_named;
use wasm_bindgen::prelude::*;

/// Compile a Svelte component with the Lua frontend and generator.
#[wasm_bindgen]
pub fn compile_lua(source: &str, name: &str) -> Result<String, JsValue> {
    compile_component(source, name, &LuaFrontend, &LuaGenerator::default(), false).map_err(js_error)
}

/// Compile a Svelte component with the Rust frontend and generator.
#[wasm_bindgen]
pub fn compile_rust(source: &str, name: &str) -> Result<String, JsValue> {
    compile_component(
        source,
        name,
        &RustFrontend::new(),
        &RustGenerator::default(),
        false,
    )
    .map_err(js_error)
}

/// Compile a component to serializable IR using `lang`: `lua`, `rs`, or `rust`.
#[wasm_bindgen]
pub fn inspect_component(source: &str, name: &str, lang: &str) -> Result<String, JsValue> {
    inspect(source, name, lang).map_err(js_error)
}

fn inspect(source: &str, name: &str, lang: &str) -> Result<String, CompileError> {
    match lang {
        "lua" => compile_component(source, name, &LuaFrontend, &IrDumper, true),
        "rs" | "rust" => compile_component(source, name, &RustFrontend::new(), &IrDumper, true),
        _ => Err(CompileError::new(format!(
            "unknown language `{lang}`; expected lua, rs, or rust"
        ))
        .with_code("unsupported_language")),
    }
}

struct CompiledComponent {
    ir: ComponentIr,
    output: GeneratedOutput,
    warnings: Vec<Diagnostic>,
}

fn compile_source(
    source: &str,
    name: &str,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    options: &EmitOptions,
) -> Result<CompiledComponent, CompileError> {
    let parsed = parse_named(source, name, frontend)?;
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
    if !generator
        .supported_frontends()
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
    validate(&lowered.ir)?;
    let output = generator.generate_with_exprs(&lowered.ir, &script, &parsed.exprs, options)?;
    let mut warnings = std::mem::take(&mut script.warnings);
    warnings.extend(lowered.warnings);

    Ok(CompiledComponent {
        ir: lowered.ir,
        output,
        warnings,
    })
}

struct IrDumper;

impl CodeGenerator for IrDumper {
    fn target_id(&self) -> &str {
        "ir-json"
    }

    fn supported_frontends(&self) -> &[String] {
        static SUPPORTED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        SUPPORTED.get_or_init(|| vec!["*".to_owned()])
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
        Ok(GeneratedOutput {
            files: vec![GeneratedFile {
                relative_path: format!("{}.ir.json", safe_module_name(&options.module_name)),
                contents,
                source_map: None,
            }],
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

fn compile_component(
    source: &str,
    name: &str,
    frontend: &dyn LanguageFrontend,
    generator: &dyn CodeGenerator,
    include_ir: bool,
) -> Result<String, CompileError> {
    let options = EmitOptions {
        mode: RenderMode::Client,
        module_name: name.to_owned(),
        emit_source_maps: false,
    };
    let compiled = compile_source(source, name, frontend, generator, &options)?;
    let mut result = serde_json::json!({
        "files": compiled.output.files,
        "css": compiled.output.css,
        "warnings": compiled.warnings,
    });
    if include_ir {
        result["ir"] = serde_json::json!(compiled.ir);
    }
    Ok(result.to_string())
}

fn error_payload(error: &CompileError) -> String {
    serde_json::json!({
        "error": error.to_string(),
        "diagnostics": error.diagnostics,
    })
    .to_string()
}

fn js_error(error: CompileError) -> JsValue {
    JsValue::from_str(&error_payload(&error))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const LUA_COUNTER: &str = r#"
<script lang="lua">
  local count = _state(0)
  local doubled = _derived(function()
    return count:get() * 2
  end)
</script>

<button class="btn" onclick={function()
  count:update(function(value)
    return value + 1
  end)
end}>
  {count:get()} x 2 = {doubled:get()}
</button>

<style>
  .btn { padding: 8px 16px; border-radius: 6px; }
</style>
"#;

    fn parse_result(result: String) -> Value {
        serde_json::from_str(&result).unwrap()
    }

    #[test]
    fn compiles_lua_to_json_with_files_css_and_warnings() {
        let result = parse_result(
            compile_component(
                LUA_COUNTER,
                "Counter",
                &LuaFrontend,
                &LuaGenerator::default(),
                false,
            )
            .unwrap(),
        );

        assert_eq!(result["files"][0]["relative_path"], "Counter.lua");
        assert!(
            result["files"][0]["contents"]
                .as_str()
                .unwrap()
                .contains("function M.mount")
        );
        assert!(result["css"].as_str().unwrap().contains(".btn.svelte-"));
        assert!(result["warnings"].is_array());
        assert!(result.get("ir").is_none());
    }

    #[test]
    fn compiles_rust_to_json_with_files_css_and_warnings() {
        let source = include_str!("../../../tests/rust/Counter.svelte");
        let result = parse_result(
            compile_component(
                source,
                "Counter",
                &RustFrontend::new(),
                &RustGenerator::default(),
                false,
            )
            .unwrap(),
        );

        assert_eq!(result["files"][0]["relative_path"], "Counter.rs");
        assert!(
            result["files"][0]["contents"]
                .as_str()
                .unwrap()
                .contains("pub struct Props")
        );
        assert!(result["css"].as_str().unwrap().contains(".btn.svelte-"));
        assert!(result["warnings"].is_array());
        assert!(result.get("ir").is_none());
    }

    #[test]
    fn inspects_lua_and_rust_with_the_selected_frontend() {
        for (lang, source) in [
            ("lua", LUA_COUNTER),
            ("rs", include_str!("../../../tests/rust/Counter.svelte")),
            ("rust", include_str!("../../../tests/rust/Counter.svelte")),
        ] {
            let result = parse_result(inspect(source, "Counter", lang).unwrap());

            assert_eq!(result["ir"]["name"], "Counter");
            assert_eq!(result["files"][0]["relative_path"], "Counter.ir.json");
            assert!(result["warnings"].is_array());
        }
    }

    #[test]
    fn inspection_sanitizes_ir_file_names() {
        let result = parse_result(inspect("<p>Hello</p>", "My Component", "rust").unwrap());
        assert_eq!(result["files"][0]["relative_path"], "My_Component.ir.json");
    }

    #[test]
    fn invalid_lua_and_rust_inputs_preserve_diagnostics() {
        let lua_frontend = LuaFrontend;
        let lua_generator = LuaGenerator::default();
        let rust_frontend = RustFrontend::new();
        let rust_generator = RustGenerator::default();
        let cases = [
            (
                "<script lang=\"lua\">local =</script><p>Hello</p>",
                &lua_frontend as &dyn LanguageFrontend,
                &lua_generator as &dyn CodeGenerator,
            ),
            (
                "<script lang=\"rs\">let mut count = state!(</script><p>{count}</p>",
                &rust_frontend as &dyn LanguageFrontend,
                &rust_generator as &dyn CodeGenerator,
            ),
        ];

        for (source, frontend, generator) in cases {
            let error =
                compile_component(source, "Invalid", frontend, generator, false).unwrap_err();
            assert!(!error.diagnostics.is_empty());
            let payload = parse_result(error_payload(&error));
            assert_eq!(
                payload["diagnostics"].as_array().unwrap().len(),
                error.diagnostics.len()
            );
            assert!(
                payload["error"]
                    .as_str()
                    .is_some_and(|message| !message.is_empty())
            );
        }
    }

    #[test]
    fn inspect_rejects_unknown_languages_with_a_diagnostic() {
        let error = inspect("<p>Hello</p>", "Greeting", "javascript").unwrap_err();
        assert_eq!(
            error.diagnostics[0].code.as_deref(),
            Some("unsupported_language")
        );
    }
}
