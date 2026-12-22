#!/usr/bin/env bash
# Builds dist/Dynamazo-<version>-macos.zip: an unsigned Dynamazo.app (phase 10).
# Runs on macOS (GitHub CI). Needs cargo-bundle (`cargo install cargo-bundle`).
#
# cargo-bundle makes Dynamazo.app from the dynamazo binary and the [package.metadata.bundle] section of
# crates/dynamazo-app/Cargo.toml. The other programs go next to it in Contents/MacOS: dynamazo-launch finds
# dynamazo next to itself, and Help > User Guide looks for docs/user-guide.html next to the program.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([0-9.]*\)"/\1/p' Cargo.toml | head -n1)

cargo build --release -p dynamazo-launch -p dynamazo-cli
cargo build --release -p dynamazo-filter --target wasm32-unknown-unknown
(cd crates/dynamazo-app && cargo bundle --release)

app=target/release/bundle/osx/Dynamazo.app
cp target/release/dynamazo-launch target/release/dynamazo-cli "$app/Contents/MacOS/"
mkdir -p "$app/Contents/MacOS/docs" "$app/Contents/Resources/plugins"
cp docs/user-guide.html "$app/Contents/MacOS/docs/"
cp target/wasm32-unknown-unknown/release/dynamazo_filter.wasm "$app/Contents/Resources/plugins/"
cp LICENSE "$app/Contents/Resources/LICENSE.txt"
cp packaging/THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/"

mkdir -p dist
(cd target/release/bundle/osx && ditto -c -k --keepParent Dynamazo.app "../../../../dist/Dynamazo-$version-macos.zip")
echo "built dist/Dynamazo-$version-macos.zip"