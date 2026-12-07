#!/usr/bin/env bash
# 运行扩展与宿主的测试。
#
# 用法：
#   ./scripts/test.sh                跑全部测试（workspace 全部 crate）
#   ./scripts/test.sh transfer-quark  只跑指定扩展的测试
#
# 扩展 crate 的 ABI 绑定由 wit-bindgen 生成，非 wasm 目标下编译成普通的 Rust
# 类型，所以扩展里的解析/选择逻辑可以直接在宿主上跑单元测试，不需要 wasm 运行时。
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$#" -gt 0 ]; then
    for name in "$@"; do
        echo "== 测试扩展 $name"
        cargo test -p "guyu-$name"
    done
else
    cargo test --workspace
fi
