#!/usr/bin/env sh
# Format, lint and test the whole workspace.
set -e
cd "$(dirname "$0")/.."
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p dynamazo-core --no-default-features --target wasm32-unknown-unknown
