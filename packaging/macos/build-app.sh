#!/usr/bin/env bash
# STUB: wraps the release binary into gl.app and zips it. Unsigned and not notarized: Gatekeeper will
# warn until a Developer ID signature is added (codesign + notarytool). Not exercised in CI yet.
#   cargo build --release -p gl-app && packaging/macos/build-app.sh
# Needs assets/icon.icns (e.g. via `iconutil -c icns` from an iconset made from assets/icon.svg).
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(sed -n '/\[workspace.package\]/,/^$/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
app=dist/gl.app
rm -rf "$app" && mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m755 target/release/gl-app "$app/Contents/MacOS/gl"
sed "s/@VERSION@/${version}/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
if [ -f assets/icon.icns ]; then cp assets/icon.icns "$app/Contents/Resources/icon.icns"; fi
out="gl-v${version}-macos-$(uname -m).zip"
(cd dist && ditto -c -k --keepParent gl.app "$out" && shasum -a 256 "$out" > "$out.sha256")
