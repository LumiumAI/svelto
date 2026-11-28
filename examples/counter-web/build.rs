//! Compile the shared `tests/rust/Counter.svelte` fixture into `OUT_DIR`.
//!
//! The example deliberately exercises the same compiler pipeline as the CLI and
//! the generator smoke tests: `RustFrontend` analysis, IR lowering, and
//! `RustGenerator` emission. The generated module is included from `src/lib.rs`
//! and the CSS is emitted beside it so the build artifacts are inspectable.

use std::env;
use std::path::PathBuf;

use svelte_ast::EmitOptions;
use svelte_cli::{compile_file_to_with_css_path, format_diagnostics};
use svelte_gen_rust::RustGenerator;
use svelte_lang_rust::RustFrontend;

/// Component path relative to the example crate root.
const DEFAULT_COMPONENT: &str = "../../tests/rust/Counter.svelte";
/// Optional override for local experiments with another Rust component.
const COMPONENT_ENV: &str = "COUNTER_WEB_COMPONENT";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={DEFAULT_COMPONENT}");
    println!("cargo:rerun-if-env-changed={COMPONENT_ENV}");

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo always sets CARGO_MANIFEST_DIR"),
    );
    let component = match env::var_os(COMPONENT_ENV) {
        Some(path) => {
            let path = PathBuf::from(path);
            let path = if path.is_absolute() {
                path
            } else {
                manifest_dir.join(path)
            };
            println!("cargo:rerun-if-changed={}", path.display());
            path
        }
        None => manifest_dir.join(DEFAULT_COMPONENT),
    };
    let out_dir =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo always sets OUT_DIR for build scripts"));

    let options = EmitOptions {
        module_name: "Counter".into(),
        ..EmitOptions::default()
    };
    let (compiled, _written) = compile_file_to_with_css_path(
        &component,
        &RustFrontend::new(),
        &RustGenerator::default(),
        &options,
        &out_dir,
        "Counter.css",
    )
    .unwrap_or_else(|error| {
        panic!(
            "failed to compile `{}`:\n{}",
            component.display(),
            format_diagnostics(&error.diagnostics)
        );
    });

    for warning in &compiled.warnings {
        println!(
            "cargo:warning={}",
            format_diagnostics(std::slice::from_ref(warning))
        );
    }
}
