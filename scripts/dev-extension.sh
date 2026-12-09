#!/usr/bin/env bash
# 从仓库根执行：构建一个扩展并把完整包显式发布到运行中的 Guyu 宿主。
#
# 用法：
#   ./scripts/dev-extension.sh <name> [--url http://127.0.0.1:5266] [--version X.Y.Z]
#   ./scripts/dev-extension.sh search-pansou
#
# 前置条件：
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-tools
#   宿主已用 `cargo run -p guyu` 启动，且本机 API Key 与 CLI 读取的一致
#   （默认读 .env / 环境变量 / 状态库；远程宿主用 --url 和 gu yu-cli 的同一套 Key 来源）
#
# 产物先由 scripts/build-extensions.sh 构建到 dist/extensions/<name>/，再由本脚本调用
# `guyu-cli extension publish` 提交完整包。宿主预检通过后原地激活，不需要重启。
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$#" -lt 1 ]; then
    echo "用法：$0 <name> [--url URL] [--version X.Y.Z]" >&2
    exit 1
fi

name="$1"
shift

if [ ! -d "extensions/$name" ]; then
    echo "扩展不存在：extensions/$name" >&2
    exit 1
fi

./scripts/build-extensions.sh "$name"

exec cargo run -q -p guyu-cli -- extension publish "$name" --dir "dist/extensions/$name" "$@"
