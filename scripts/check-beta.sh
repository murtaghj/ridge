#!/bin/bash
# Exercise the core terminal in a fresh home. Run from any directory.
# Put --codex first to test the installed CLI with a local model.
# Optional: --load --seconds 4 adds the 5/10/25/50-pane runs on macOS.
set -euo pipefail
cd "$(dirname "$0")/.."
unset RIDGE_SOCKET RIDGE_PANE RIDGE_BIN RIDGE_VAULT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
scratch=$(mktemp -d /tmp/ridge-beta.XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
export HOME="$scratch"

cargo test --locked --offline --quiet
if [[ "${1:-}" == "--codex" ]]; then
    shift
    cargo test --locked --offline --test codex actual_codex -- --ignored --nocapture
fi
cargo clippy --locked --offline --all-targets -- -D warnings
cargo build --locked --offline --release --bin ridge --example strip_snapshot
python3 scripts/smoke-storage.py target/release/ridge
python3 scripts/smoke-macos.py "$@"
