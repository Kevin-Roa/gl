#!/usr/bin/env bash
# STUB: assembles an AppDir and runs appimagetool. Not exercised in CI yet.
#   cargo build --release -p gl-app && packaging/linux/build-appimage.sh
# Needs `appimagetool` on PATH (https://github.com/AppImage/appimagetool) and a PNG icon at assets/icon.png
# (export one from assets/icon.svg, e.g. `rsvg-convert -w 256 assets/icon.svg -o assets/icon.png`).
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n '/\[workspace.package\]/,/^$/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
app=dist/gl.AppDir
rm -rf "$app" && mkdir -p "$app/usr/bin"
install -m755 target/release/gl-app "$app/usr/bin/gl"
install -m644 packaging/linux/gl.desktop "$app/gl.desktop"
install -m644 assets/icon.png "$app/gl.png"
ln -s usr/bin/gl "$app/AppRun"
out="gl-v${version}-linux-x86_64.AppImage"
ARCH=x86_64 appimagetool "$app" "dist/$out"
(cd dist && sha256sum "$out" > "$out.sha256")
