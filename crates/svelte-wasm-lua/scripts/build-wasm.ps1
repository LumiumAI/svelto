param(
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
$CrateDir = Split-Path -Parent $PSScriptRoot
$WorkspaceDir = Split-Path -Parent (Split-Path -Parent $CrateDir)
$TargetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $WorkspaceDir "target" }
$WasmPath = Join-Path $TargetRoot "wasm32-unknown-unknown/release/svelte_wasm_lua.wasm"

if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $CrateDir "web"
}

$RustFlags = '--cfg getrandom_backend="wasm_js"'
if ($env:RUSTFLAGS) {
    $RustFlags = "$env:RUSTFLAGS $RustFlags"
}
$env:RUSTFLAGS = $RustFlags

cargo build --manifest-path (Join-Path $CrateDir "Cargo.toml") --target wasm32-unknown-unknown --release
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
wasm-bindgen $WasmPath --target web --out-dir $OutDir
exit $LASTEXITCODE
