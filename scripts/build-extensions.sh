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

# 计算文件 SHA-256。macOS 与 Linux 各有一个常用命令。
hash_file() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d' ' -f1
    else
        echo "缺少 sha256sum 或 shasum，无法写扩展发布标记" >&2
        exit 1
    fi
}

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

    # 完整包写完后最后写发布标记：宿主开发监听只认这个标记，不监听正在被覆盖的
    # manifest.yaml 和 .wasm，避免读到半成品。标记用临时文件原子替换。
    manifest_sha="$(hash_file "$out/manifest.yaml")"
    wasm_sha="$(hash_file "$out/$name.wasm")"
    printf '{"manifest_sha256":"%s","wasm_sha256":"%s"}\n' "$manifest_sha" "$wasm_sha" \
        > "$out/.guyu-published.tmp"
    mv "$out/.guyu-published.tmp" "$out/.guyu-published"

    echo "   已安装 $out/$name.wasm"
done

echo "完成。运行 cargo run -p guyu-cli -- doctor 自检。"
