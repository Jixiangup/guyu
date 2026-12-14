#!/usr/bin/env bash
# 重新生成测试用的最小扩展固件（tests/fixtures/extension-*.wat）。
#
# 为什么需要这个脚本：固件里内嵌了整份 WIT 类型实例，ABI 一改（加字段、改枚举）
# 宿主就会在加载时拒绝旧固件。类型编号是 wasm-tools 生成的，手改必错，所以整份重生成。
#
# 用法：
#   ./scripts/build-test-fixtures.sh
# 依赖：cargo install wasm-tools
set -euo pipefail
cd "$(dirname "$0")/.."

if ! command -v wasm-tools >/dev/null 2>&1; then
    echo "缺少 wasm-tools：cargo install wasm-tools" >&2
    exit 1
fi

workdir=$(mktemp -d)
trap 'rm -rf "$workdir"' EXIT

wasm-tools component embed crates/extension-api/wit --world extension --dummy -o "$workdir/core.wasm"
wasm-tools component new "$workdir/core.wasm" -o "$workdir/comp.wasm"
wasm-tools print "$workdir/comp.wasm" > "$workdir/comp.wat"

read -r -d '' header <<'EOF' || true
;; 由扩展 WIT world 生成的最小组件：只用于加载、注册与发布流程的测试。
;; run 存根要么立刻 trap，要么忙等后 trap，都不真正执行业务。
;; 这份文件由 scripts/build-test-fixtures.sh 生成，ABI 变更后重跑，别手改类型编号。
EOF

read -r -d '' idle <<'EOF' || true
    (func (;27;) (type 11) (param i32) (result i32)
      unreachable
    )
EOF

read -r -d '' busy <<'EOF' || true
    (func (;27;) (type 11) (param i32) (result i32)
      (local i32)
      (local.set 0 (i32.const 0))
      (block $done
        (loop $busy
          (br_if $done (i32.ge_u (local.get 0) (i32.const 200000000)))
          (local.set 0 (i32.add (local.get 0) (i32.const 1)))
          (br $busy)
        )
      )
      unreachable
    )
EOF

if ! grep -qF "$idle" "$workdir/comp.wat"; then
    echo "生成结果里找不到 run 存根，脚本需要跟着 wit-component 的输出更新" >&2
    exit 1
fi

write_fixture() {
    local name=$1
    local note=$2
    local body=$3
    {
        printf '%s\n' "$header"
        printf ';; fixture: %s（%s）\n' "$name" "$note"
        printf '%s\n' "$body"
    } > "crates/guyu/tests/fixtures/$name.wat"
}

write_fixture extension-fast-b "run 立刻 trap" "$(cat "$workdir/comp.wat")"
write_fixture extension-http "run 立刻 trap" "$(cat "$workdir/comp.wat")"
write_fixture extension-slow-a "run 忙等后 trap" \
    "$(python3 - "$workdir/comp.wat" <<'PY'
import sys
body = open(sys.argv[1]).read()
idle = """    (func (;27;) (type 11) (param i32) (result i32)
      unreachable
    )"""
busy = """    (func (;27;) (type 11) (param i32) (result i32)
      (local i32)
      (local.set 0 (i32.const 0))
      (block $done
        (loop $busy
          (br_if $done (i32.ge_u (local.get 0) (i32.const 200000000)))
          (local.set 0 (i32.add (local.get 0) (i32.const 1)))
          (br $busy)
        )
      )
      unreachable
    )"""
sys.stdout.write(body.replace(idle, busy))
PY
)"

echo "已重新生成 3 个测试固件。"
