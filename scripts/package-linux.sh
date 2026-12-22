#!/usr/bin/env bash
# Builds dist/dynamazo-<version>-linux-x64.tar.gz (phase 10): the programs, the user guide,
# the PhotoCraft filter plug-in, icons, two .desktop files and install.sh (per-user install into ~/.local).
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([0-9.]*\)"/\1/p' Cargo.toml | head -n1)
name="dynamazo-$version-linux-x64"

cargo build --release -p dynamazo-app -p dynamazo-launch -p dynamazo-cli
cargo build --release -p dynamazo-filter --target wasm32-unknown-unknown

out="target/package/$name"
rm -rf "$out"
mkdir -p "$out/docs" "$out/plugins" "$out/icons"
cp target/release/dynamazo target/release/dynamazo-launch target/release/dynamazo-cli "$out/"
cp docs/user-guide.html "$out/docs/"
cp target/wasm32-unknown-unknown/release/dynamazo_filter.wasm "$out/plugins/"
cp packaging/icons/dynamazo-128.png packaging/icons/dynamazo-256.png "$out/icons/"
cp packaging/linux/dynamazo.desktop packaging/linux/dynamazo-linked.desktop packaging/linux/install.sh "$out/"
cp LICENSE "$out/LICENSE.txt"
cp packaging/THIRD-PARTY-NOTICES.txt "$out/"
chmod +x "$out/install.sh" "$out/dynamazo" "$out/dynamazo-launch" "$out/dynamazo-cli"

mkdir -p dist
tar -C target/package -czf "dist/$name.tar.gz" "$name"
echo "built dist/$name.tar.gz"