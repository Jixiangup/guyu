#!/usr/bin/env bash
# 构建全部插件组件（wasm32-wasip2）并安装到 extensions/<name>/
# 依赖：rustup target add wasm32-wasip2 && cargo install cargo-component
set -euo pipefail
cd "$(dirname "$0")/.."

for d in plugins/*/; do
    name="$(basename "$d")"
    crate="media-bot-${name}"
    echo "== 构建插件 $name"
    cargo component build --release --target wasm32-wasip2 -p "$crate"
    mkdir -p "extensions/$name"
    cp "plugins/$name/manifest.yaml" "extensions/$name/manifest.yaml"
    cp "target/wasm32-wasip1/release/${crate//-/_}.wasm" "extensions/$name/$name.wasm"
    echo "   已安装 extensions/$name/$name.wasm"
done
echo "完成。运行 cargo run -p media-bot-host -- doctor 自检。"
