#!/usr/bin/env sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
CRATE_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
WORKSPACE_DIR=$(CDPATH= cd -- "$CRATE_DIR/../.." && pwd)
TARGET_ROOT=${CARGO_TARGET_DIR:-"$WORKSPACE_DIR/target"}
OUT_DIR=${1:-"$CRATE_DIR/web"}
WASM_PATH="$TARGET_ROOT/wasm32-unknown-unknown/release/svelte_wasm_lua.wasm"

RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--cfg getrandom_backend=\"wasm_js\""
export RUSTFLAGS

cargo build --manifest-path "$CRATE_DIR/Cargo.toml" --target wasm32-unknown-unknown --release
mkdir -p "$OUT_DIR"
wasm-bindgen "$WASM_PATH" --target web --out-dir "$OUT_DIR"
