#!/usr/bin/env bash
# 构建控制台浏览器静态文件，产物在 dist/console。
# 构建逻辑在 `cargo xtask build-console-web`，脚本保留给 Dockerfile 和既有文档入口。
set -euo pipefail
cd "$(dirname "$0")/.."

exec cargo run --locked --quiet --package xtask -- build-console-web
