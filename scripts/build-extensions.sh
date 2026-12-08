#!/usr/bin/env bash
# 构建并打包全部默认扩展。
#
# 用法：
#   ./scripts/build-extensions.sh                 构建全部扩展
#   ./scripts/build-extensions.sh transfer-quark  只构建指定扩展（可多个）
#
# 产物：dist/extensions/<name>/{manifest.yaml,<name>.wasm}
# 依赖：rustup target add wasm32-unknown-unknown && cargo install wasm-tools
#
# 说明：扩展以 wasm32-unknown-unknown 编译（不依赖 WASI），再用 wasm-tools 打包成
#       组件。若带 WASI 适配器导出，宿主（wasmtime 51）实例化会因
#       get-environment 类型不匹配失败。
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v wasm-tools >/dev/null 2>&1; then
    echo "缺少 wasm-tools：cargo install wasm-tools" >&2
    exit 1
fi

if [ "$#" -gt 0 ]; then
    names="$*"
else
    names="$(ls -1 extensions)"
fi

for name in $names; do
    dir="extensions/$name"
    if [ ! -f "$dir/Cargo.toml" ]; then
        echo "跳过 $name：$dir 不是扩展工程" >&2
        continue
    fi

    crate="guyu-$name"
    binary="target/wasm32-unknown-unknown/release/${crate//-/_}.wasm"
    out="dist/extensions/$name"

    echo "== 构建扩展 $name"
    cargo build --release --target wasm32-unknown-unknown -p "$crate"

    mkdir -p "$out"
    cp "$dir/manifest.yaml" "$out/manifest.yaml"
    wasm-tools component new "$binary" -o "$out/$name.wasm"
    wasm-tools validate --features all "$out/$name.wasm"

    echo "   已安装 $out/$name.wasm"
done

echo "完成。运行 cargo run -p guyu-cli -- doctor 自检。"
