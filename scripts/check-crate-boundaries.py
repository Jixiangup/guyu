#!/usr/bin/env python3
"""检查 Guyu 客户端、API 契约和控制台的工作区依赖。"""

import json
import subprocess
from pathlib import Path


root = Path(__file__).resolve().parents[1]
metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
    cwd=root,
    text=True,
))
packages = {package["name"]: package for package in metadata["packages"]}
expected = {
    "guyu-api": set(),
    "guyu-client": {"guyu-api"},
    "console": {"guyu-api", "guyu-client"},
}
for name, allowed in expected.items():
    if name not in packages:
        raise SystemExit(f"工作区缺少包 {name}")
    direct = {
        dependency["name"]
        for dependency in packages[name]["dependencies"]
        if dependency["kind"] != "dev" and dependency["name"] in packages
    }
    if direct != allowed:
        raise SystemExit(f"{name} 的工作区依赖为 {sorted(direct)}，应为 {sorted(allowed)}")

for name in ("guyu-api", "guyu-client"):
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "--package", name, "--edges", "normal", "--prefix", "none"],
        cwd=root,
        text=True,
    )
    forbidden = {
        node.split()[0]
        for node in tree.splitlines()
        if node and node.split()[0].startswith(("gpui", "wasmtime", "rusqlite", "zip", "axum"))
    }
    if forbidden:
        raise SystemExit(f"{name} 引入了宿主或 UI 依赖：{', '.join(sorted(forbidden))}")

console = packages["console"]
if not any(target["name"] == "guyu-console" and "bin" in target["kind"] for target in console["targets"]):
    raise SystemExit("console 缺少 guyu-console 二进制")
print("API、客户端和控制台的依赖边界通过")
