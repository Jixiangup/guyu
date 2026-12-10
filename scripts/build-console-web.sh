#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v wasm-bindgen >/dev/null 2>&1; then
    echo '缺少 wasm-bindgen-cli，请按控制台 README 安装对应版本。' >&2
    exit 1
fi

cargo build --locked --release --target wasm32-unknown-unknown -p console --lib
wasm="${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/console.wasm"
output=dist/console
# 每次重新生成绑定：不清空会留下上一次 lib 名字的旧产物。
rm -rf "$output/wasm"
mkdir -p "$output/wasm"
wasm-bindgen --target web --no-typescript --out-dir "$output/wasm" "$wasm"
cp crates/console/web/index.html crates/console/web/start.js crates/console/web/shell.css crates/console/assets/OFL.txt "$output/"
cp -R crates/console/web/assets "$output/"
printf '控制台静态文件已生成到 %s\n' "$output"
