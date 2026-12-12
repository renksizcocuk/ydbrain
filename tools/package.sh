#!/usr/bin/env bash
# Builds the release programs and the Windows packages:
#   dist/YDBrain-<version>/                      the app, the agent server, the language packs and the documents
#   dist/YDBrain-<version>-windows-portable.zip  that folder, zipped
#   dist/YDBrain-<version>-setup.exe             the installer wizard (Inno Setup) with the same files
# each with a .sha256 file. Needs Git Bash, the wasm32-unknown-unknown target, trunk, wasm-bindgen-cli and Inno
# Setup 6 (ISCC; set ISCC when it is not in the user's programs folder). See the README's "Build from source".
# Usage: bash tools/package.sh
set -euo pipefail
cd "$(dirname "$0")/.."
cargo="${CARGO:-cargo}"
command -v "$cargo" >/dev/null 2>&1 || cargo="$HOME/.cargo/bin/cargo.exe"
version="$(grep -m1 '^version = ' Cargo.toml | sed -E 's/version = "(.*)"/\1/')"
name="YDBrain-$version"
trunk="${TRUNK:-trunk}"
command -v "$trunk" >/dev/null 2>&1 || trunk="$HOME/.cargo/bin/trunk.exe"
iscc="${ISCC:-$LOCALAPPDATA/Programs/Inno Setup 6/ISCC.exe}"
[ -x "$iscc" ] || { echo "package: Inno Setup's ISCC.exe not found; set ISCC" >&2; exit 1; }
zip_tool="${SYSTEMROOT:-C:/Windows}/System32/tar.exe"
"$cargo" fetch
(cd crates/ydbrain-ui && PATH="$HOME/.cargo/bin:$PATH" "$trunk" build --offline)
"$cargo" build --release -p ydbrain-app -p ydbrain-cli -p ydbrain-setup
rm -rf "dist/$name" "dist/$name-windows-portable.zip" "dist/$name-setup.exe"
mkdir -p "dist/$name/locales"
cp target/release/YDBrain.exe target/release/ydbrain-cli.exe "dist/$name/"
cp ui/locales/*.json "dist/$name/locales/"
cp README.md README.tr.md LICENSE THIRD_PARTY_NOTICES.md "dist/$name/"
cp crates/ydbrain-ui/ICONS-LICENSE.txt "dist/$name/"
(cd dist && "$zip_tool" -a -c -f "$name-windows-portable.zip" "$name")
stage="$(cygpath -w "$(pwd)/dist/$name")"
helper="$(cygpath -w "$(pwd)/target/release/ydbrain-setup-helper.exe")"
out="$(cygpath -w "$(pwd)/dist")"
MSYS2_ARG_CONV_EXCL='*' "$iscc" /Q "/DAppVersion=$version" "/DStage=$stage" "/DHelper=$helper" "/O$out" installer/ydbrain.iss
for file in "$name-windows-portable.zip" "$name-setup.exe"; do
  (cd dist && sha256sum "$file") > "dist/$file.sha256"
  echo "package: dist/$file ($(du -h "dist/$file" | cut -f1))"
done
