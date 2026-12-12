#!/usr/bin/env bash
# Commit gate: the program is Rust only (no tracked JavaScript, TypeScript or npm files); the window builds; formatting,
# lints and every test pass. Stops at the first failure with its exit code.
# Usage: tools/gate.sh && git commit ...
set -euo pipefail
cd "$(dirname "$0")/.."
cargo="${CARGO:-cargo}"
command -v "$cargo" >/dev/null 2>&1 || cargo="$HOME/.cargo/bin/cargo.exe"
if git ls-files -- '*.js' '*.mjs' '*.cjs' '*.ts' '*.tsx' 'package.json' | grep -q .; then
  echo "gate: JavaScript or npm files are tracked (the program is Rust only):" >&2
  git ls-files -- '*.js' '*.mjs' '*.cjs' '*.ts' '*.tsx' 'package.json' >&2
  exit 1
fi
trunk="${TRUNK:-trunk}"
command -v "$trunk" >/dev/null 2>&1 || trunk="$HOME/.cargo/bin/trunk.exe"
# the app embeds the built window, and the window test runs it: build it first
# the crates are fetched once, so the window can be built offline next
"$cargo" fetch -q
(cd crates/ydbrain-ui && PATH="$HOME/.cargo/bin:$PATH" "$trunk" build --offline -q)
"$cargo" fmt --all --check
"$cargo" clippy --all-targets -q -- -D warnings
"$cargo" test -q
echo "gate: ok"
