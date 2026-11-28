$ErrorActionPreference = "Stop"

Push-Location (Join-Path $PSScriptRoot "..")
try {
    wasm-pack build --target web --out-dir pkg --out-name counter_web
}
finally {
    Pop-Location
}
