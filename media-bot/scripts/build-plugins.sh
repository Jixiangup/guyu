#!/usr/bin/env bash
# 构建全部插件组件并安装到 extensions/<name>/
# 依赖：rustup target add wasm32-unknown-unknown wasm32-wasip2 && cargo install wasm-tools
# 说明：插件以 wasm32-unknown-unknown 编译（不依赖 WASI），用 wasm-tools component new
#       打包为组件；若带 WASI 适配器导出，宿主（wasmtime 51）实例化会因
#       get-environment 类型不匹配失败。
set -euo pipefail
cd "$(dirname "$0")/.."

for d in plugins/*/; do
    name="$(basename "$d")"
    crate="media-bot-${name}"
    echo "== 构建插件 $name"
    cargo build --release --target wasm32-unknown-unknown -p "$crate"
    mkdir -p "extensions/$name"
    cp "plugins/$name/manifest.yaml" "extensions/$name/manifest.yaml"
    wasm-tools component new         "target/wasm32-unknown-unknown/release/${crate//-/_}.wasm"         -o "extensions/$name/$name.wasm"
    echo "   已安装 extensions/$name/$name.wasm"
done
echo "完成。运行 cargo run -p media-bot-host -- doctor 自检。"
