#!/usr/bin/env bash
# Installs Dynamazo for the current user: programs to ~/.local/lib/dynamazo (linked from ~/.local/bin),
# menu entries to ~/.local/share/applications, the icon to the hicolor theme. "Open with" only: the
# .desktop file lists the image types but does not make Dynamazo their default program.
# ./install.sh --uninstall removes all of it again (settings in ~/.config stay).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lib="$HOME/.local/lib/dynamazo"
bin="$HOME/.local/bin"
apps="$HOME/.local/share/applications"
icons="$HOME/.local/share/icons/hicolor"

if [ "${1:-}" = "--uninstall" ]; then
  rm -rf "$lib"
  rm -f "$bin/dynamazo" "$bin/dynamazo-launch" "$bin/dynamazo-cli"
  rm -f "$apps/dynamazo.desktop" "$apps/dynamazo-linked.desktop"
  rm -f "$icons/128x128/apps/dynamazo.png" "$icons/256x256/apps/dynamazo.png"
  echo "Dynamazo removed."
  exit 0
fi

mkdir -p "$lib" "$bin" "$apps" "$icons/128x128/apps" "$icons/256x256/apps"
cp -r "$here/dynamazo" "$here/dynamazo-launch" "$here/dynamazo-cli" "$here/docs" "$here/plugins" "$here/LICENSE.txt" "$here/THIRD-PARTY-NOTICES.txt" "$lib/"
for p in dynamazo dynamazo-launch dynamazo-cli; do ln -sf "$lib/$p" "$bin/$p"; done
sed "s|^Exec=dynamazo |Exec=$lib/dynamazo |" "$here/dynamazo.desktop" > "$apps/dynamazo.desktop"
sed "s|^Exec=dynamazo-launch|Exec=$lib/dynamazo-launch|" "$here/dynamazo-linked.desktop" > "$apps/dynamazo-linked.desktop"
cp "$here/icons/dynamazo-128.png" "$icons/128x128/apps/dynamazo.png"
cp "$here/icons/dynamazo-256.png" "$icons/256x256/apps/dynamazo.png"
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" || true
echo "Dynamazo installed in $lib. The PhotoCraft filter plug-in is in $lib/plugins."