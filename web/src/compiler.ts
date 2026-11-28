import {
  DEFAULT_LUA_SOURCE,
  DEFAULT_RUST_SOURCE,
  LUA_FALLBACK_MODULE,
  RUST_FALLBACK_CODE,
  RUST_FALLBACK_IR,
} from "./samples";
import wasmUrl from "./compiler-wasm/svelte_wasm_lua_bg.wasm?url";

interface CompilerModule {
  compile_lua?: (source: string, name: string) => unknown;
  compile_rust?: (source: string, name: string) => unknown;
  inspect_component?: (source: string, name: string, language: string) => unknown;
  default?: (options?: { module_or_path?: string | URL }) => Promise<unknown>;
}

interface GeneratedFile {
  relative_path?: string;
  contents?: string;
}

interface CompilerPayload {
  files?: GeneratedFile[];
  lua?: string;
  rust?: string;
  code?: string;
  css?: string | null;
  ir?: unknown;
  warnings?: unknown[];
}

export interface CompileResult {
  code: string;
  css: string;
  ir?: unknown;
  warnings: string[];
  origin: "wasm" | "sample";
}

export interface CompileOptions {
  name?: string;
}

let compilerPromise: Promise<CompilerModule> | undefined;

export async function compileLua(
  source: string,
  options: CompileOptions = {},
): Promise<CompileResult> {
  const name = options.name ?? "Playground";
  let compiler: CompilerModule;
  try {
    compiler = await loadCompiler();
  } catch (error) {
    console.warn("Lua WASM compiler unavailable", error);
    if (import.meta.env.DEV && source === DEFAULT_LUA_SOURCE) {
      return sampleResult(LUA_FALLBACK_MODULE);
    }
    throw new Error(
      "The Lua WASM compiler is unavailable. " +
        "Build crates/svelto-wasm-lua and copy its output to web/src/compiler-wasm/. " +
        "The local fallback only runs the unedited Lua sample. " +
        `Loader error: ${errorMessage(error)}`,
    );
  }
  const compile = compiler.compile_lua;
  if (typeof compile !== "function") {
    throw new Error("The loaded WASM module does not export compile_lua(source, name)");
  }
  return normalizeResult(await compile(source, name), "lua");
}

export async function compileRust(
  source: string,
  options: CompileOptions = {},
): Promise<CompileResult> {
  const name = options.name ?? "Playground";
  let compiler: CompilerModule;
  try {
    compiler = await loadCompiler();
  } catch (error) {
    if (import.meta.env.DEV && source === DEFAULT_RUST_SOURCE) {
      return sampleResult(`${RUST_FALLBACK_CODE}\n\n// Component IR\n${RUST_FALLBACK_IR}`, RUST_FALLBACK_IR);
    }
    throw new Error(
      "The Rust inspection compiler is unavailable. " +
        "Build crates/svelto-wasm-lua and copy its output to web/src/compiler-wasm/. " +
        "The local fallback only shows the unedited Rust sample. " +
        `Loader error: ${errorMessage(error)}`,
    );
  }
  const compile = compiler.compile_rust;
  if (typeof compile !== "function") {
    throw new Error("The loaded WASM module does not export compile_rust(source, name)");
  }
  const rust = normalizeResult(await compile(source, name), "rs");
  const warnings = [...rust.warnings];
  let ir = rust.ir;
  const inspect = compiler.inspect_component;
  if (typeof inspect === "function") {
    try {
      ir = normalizeResult(await inspect(source, name, "rust"), "json").ir;
    } catch (error) {
      warnings.push(`IR inspection failed: ${errorMessage(error)}`);
    }
  } else {
    warnings.push("IR inspection is unavailable: inspect_component is not exported");
  }
  const irText = ir === undefined ? "IR unavailable" : JSON.stringify(ir, null, 2);
  return {
    ...rust,
    code: `${rust.code}\n\n// Component IR\n${irText}`,
    ir,
    warnings,
  };
}

async function loadCompiler(): Promise<CompilerModule> {
  compilerPromise ??= loadCompilerUncached().catch((error: unknown) => {
    compilerPromise = undefined;
    throw error;
  });
  return compilerPromise;
}

async function loadCompilerUncached(): Promise<CompilerModule> {
  const module = (await import("./compiler-wasm/svelte_wasm_lua.js")) as CompilerModule;
  const initialize = module.default;
  if (typeof initialize !== "function") {
    throw new Error("svelte-wasm-lua.js does not export a default initializer");
  }
  await initialize({ module_or_path: wasmUrl });
  if (typeof module.compile_lua === "function" || typeof module.compile_rust === "function") {
    return module;
  }
  throw new Error("No svelto compiler exports were found");
}

export function normalizeResult(value: unknown, extension: string): CompileResult {
  const payload = parsePayload(value);
  const files = payload.files ?? [];
  const generated = files.find((file) =>
    file.relative_path?.toLowerCase().endsWith(`.${extension.toLowerCase()}`),
  );
  const fallback = files.find((file) => file.relative_path?.toLowerCase().endsWith(".json"));
  const code = generated?.contents ?? (extension === "lua" ? payload.lua : payload.rust) ?? payload.code;
  if (typeof code !== "string") {
    throw new Error(`Compiler response did not contain a .${extension} file`);
  }
  return {
    code,
    css: payload.css ?? "",
    ir: payload.ir ?? (extension === "json" ? parsePayload(fallback?.contents ?? "{}") : undefined),
    warnings: (payload.warnings ?? []).map(warningText),
    origin: "wasm",
  };
}

function parsePayload(value: unknown): CompilerPayload {
  if (typeof value === "string") {
    try {
      return JSON.parse(value) as CompilerPayload;
    } catch (error) {
      throw new Error(`Compiler returned invalid JSON: ${errorMessage(error)}`);
    }
  }
  if (!value || typeof value !== "object") {
    throw new Error("Compiler returned an invalid response");
  }
  return value as CompilerPayload;
}

function sampleResult(code: string, ir?: string): CompileResult {
  return {
    code,
    css: ".btn { padding: 8px 16px; border-radius: 6px; }",
    ir: ir === undefined ? undefined : parsePayload(ir),
    warnings: [
      "Local development sample only: the Rust WASM package was not loaded.",
    ],
    origin: "sample",
  };
}

function warningText(warning: unknown): string {
  if (typeof warning === "string") return warning;
  if (warning && typeof warning === "object" && "message" in warning) {
    return String((warning as { message: unknown }).message);
  }
  return JSON.stringify(warning);
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
