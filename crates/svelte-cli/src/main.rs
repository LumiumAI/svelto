use std::path::PathBuf;
use std::process::ExitCode;

use svelte_ast::{CompileError, EmitOptions, RenderMode};
use svelte_cli::{
    CompilerConfig, IrDumper, build_file_with_css_path, compile_file, format_diagnostics,
    parse_render_mode, registry_from_config,
};

const HELP: &str = "svelto — language-agnostic Svelte 5 compiler\n\n\
Usage:\n  svelto build <file.svelte> [options]\n  svelto inspect <file.svelte> [options]\n\n\
Options:\n  --out-dir <dir>    Output directory (default: target/svelto)\n  --lang <id>        Frontend language (default: config value)\n  --target <id>      Generator target (default: config value)\n  --mode <mode>      client, ssr, or hydrate (default: client)\n  --config <path>    Configuration file (default: svelte.config.toml)\n  -h, --help         Print help\n  -V, --version      Print version\n\n\
Examples:\n  svelto build tests/rust/Counter.svelte\n  svelto inspect tests/rust/TodoList.svelte";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("-h" | "--help") | None => {
            println!("{HELP}");
            Ok(())
        }
        Some("-V" | "--version") => {
            println!("svelto {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("build") => run_build(&args[1..]),
        Some("inspect") => run_inspect(&args[1..]),
        Some(command) => Err(CompileError::new(format!("unknown command `{command}`"))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", format_diagnostics(&error.diagnostics));
            ExitCode::from(2)
        }
    }
}

struct Invocation {
    input: Option<PathBuf>,
    out_dir: PathBuf,
    lang: Option<String>,
    target: Option<String>,
    mode: RenderMode,
    config: PathBuf,
}

fn parse_invocation(args: &[String], default_out_dir: bool) -> Result<Invocation, CompileError> {
    let mut invocation = Invocation {
        out_dir: PathBuf::from(if default_out_dir {
            "target/svelto"
        } else {
            "."
        }),
        mode: RenderMode::Client,
        config: PathBuf::from("svelte.config.toml"),
        input: None,
        lang: None,
        target: None,
    };
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--out-dir" if default_out_dir => {
                index += 1;
                invocation.out_dir = PathBuf::from(required_value(args, index, "--out-dir")?);
            }
            "--lang" => {
                index += 1;
                invocation.lang = Some(required_value(args, index, "--lang")?.to_owned());
            }
            "--target" if default_out_dir => {
                index += 1;
                invocation.target = Some(required_value(args, index, "--target")?.to_owned());
            }
            "--mode" if default_out_dir => {
                index += 1;
                invocation.mode = parse_render_mode(required_value(args, index, "--mode")?)?;
            }
            "--config" => {
                index += 1;
                invocation.config = PathBuf::from(required_value(args, index, "--config")?);
            }
            value if value.starts_with('-') => {
                return Err(CompileError::new(format!("unknown option `{value}`")));
            }
            value if invocation.input.is_none() => invocation.input = Some(PathBuf::from(value)),
            value => {
                return Err(CompileError::new(format!(
                    "unexpected extra argument `{value}`"
                )));
            }
        }
        index += 1;
    }
    invocation.input = Some(
        invocation
            .input
            .ok_or_else(|| CompileError::new("missing input .svelte file"))?,
    );
    Ok(invocation)
}

fn required_value<'a>(
    args: &'a [String],
    index: usize,
    option: &str,
) -> Result<&'a str, CompileError> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| CompileError::new(format!("option `{option}` requires a value")))
}

fn load_registry(
    invocation: &Invocation,
) -> Result<(CompilerConfig, svelte_cli::PluginRegistry), CompileError> {
    let config = CompilerConfig::load_or_default(&invocation.config)?;
    let registry = registry_from_config(&config)?;
    Ok((config, registry))
}

fn run_build(args: &[String]) -> Result<(), CompileError> {
    let invocation = parse_invocation(args, true)?;
    let (config, registry) = load_registry(&invocation)?;
    let input = invocation.input.as_ref().expect("validated input");
    let module_name = input
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Component")
        .to_owned();
    let options = EmitOptions {
        mode: invocation.mode,
        module_name: module_name.clone(),
        emit_source_maps: false,
    };
    let (compiled, written) = build_file_with_css_path(
        input,
        &registry,
        invocation.lang.as_deref().unwrap_or(&config.default_lang),
        invocation
            .target
            .as_deref()
            .unwrap_or(&config.default_target),
        &options,
        &invocation.out_dir,
        &format!("{module_name}.css"),
    )?;
    for warning in compiled.warnings {
        eprintln!("{}", format_diagnostics(&[warning]));
    }
    for path in written {
        println!("{}", path.display());
    }
    Ok(())
}

fn run_inspect(args: &[String]) -> Result<(), CompileError> {
    let invocation = parse_invocation(args, false)?;
    let (config, registry) = load_registry(&invocation)?;
    let input = invocation.input.as_ref().expect("validated input");
    let module_name = input
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Component");
    let compiled = compile_file(
        input,
        registry.frontend(invocation.lang.as_deref().unwrap_or(&config.default_lang))?,
        &IrDumper,
        &EmitOptions {
            mode: RenderMode::Client,
            module_name: module_name.into(),
            emit_source_maps: false,
        },
    )?;
    for warning in compiled.warnings {
        eprintln!("{}", format_diagnostics(&[warning]));
    }
    println!("{}", compiled.output.files[0].contents);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_build_options() {
        let args = vec![
            "Counter.svelte".to_owned(),
            "--out-dir".to_owned(),
            "out".to_owned(),
            "--mode".to_owned(),
            "ssr".to_owned(),
            "--lang".to_owned(),
            "rs".to_owned(),
        ];
        let invocation = parse_invocation(&args, true).unwrap();
        assert_eq!(invocation.input, Some(PathBuf::from("Counter.svelte")));
        assert_eq!(invocation.out_dir, PathBuf::from("out"));
        assert_eq!(invocation.mode, RenderMode::Ssr);
        assert_eq!(invocation.lang.as_deref(), Some("rs"));
    }

    #[test]
    fn rejects_missing_values_and_build_only_inspect_options() {
        assert!(parse_invocation(&["--lang".to_owned()], true).is_err());
        assert!(
            parse_invocation(
                &[
                    "Counter.svelte".to_owned(),
                    "--target".to_owned(),
                    "rust".to_owned()
                ],
                false
            )
            .is_err()
        );
        assert!(parse_invocation(&[], true).is_err());
    }
}
