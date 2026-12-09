#!/usr/bin/env python3
"""检查 Guyu 工作区依赖边界、发布范围和扩展 SDK 约束。"""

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
published = {"guyu-api", "guyu-client", "guyu-extension-api", "guyu-ui"}

expected = {
    "guyu-api": set(),
    "guyu-client": {"guyu-api"},
    "guyu-extension-api": set(),
    "guyu-ui": set(),
    "console": {"guyu-api", "guyu-client", "guyu-ui"},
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

for name in ("guyu-api", "guyu-client", "guyu-extension-api"):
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

ui_tree = subprocess.check_output(
    ["cargo", "tree", "--locked", "--package", "guyu-ui", "--edges", "normal", "--prefix", "none"],
    cwd=root,
    text=True,
)
forbidden = {
    node.split()[0]
    for node in ui_tree.splitlines()
    if node
    and node.split()[0].startswith(("wasmtime", "rusqlite", "zip", "axum", "tokio", "reqwest"))
}
if forbidden:
    raise SystemExit(f"guyu-ui 引入了业务或宿主依赖：{', '.join(sorted(forbidden))}")

console = packages["console"]
if not any(target["name"] == "guyu-console" and "bin" in target["kind"] for target in console["targets"]):
    raise SystemExit("console 缺少 guyu-console 二进制")

# 发布范围：默认不发布由 workspace 继承，只有发布集合可以缺省 publish 字段为可发布。
for name, package in packages.items():
    manifest = Path(package["manifest_path"]).read_text(encoding="utf-8")
    if "publish" not in manifest:
        raise SystemExit(f"{name} 的清单没有声明 publish，应继承工作区的默认不发布")
    is_published = package["publish"] is None
    if is_published != (name in published):
        raise SystemExit(f"{name} 的发布状态与发布集合不一致")

for name in published:
    for dependency in packages[name]["dependencies"]:
        dependency_name = dependency["name"]
        if dependency["kind"] == "dev" or dependency_name not in packages:
            continue
        if dependency_name not in published:
            raise SystemExit(f"可发布包 {name} 依赖了未发布的 {dependency_name}")

# 扩展只能依赖 SDK，不能各自生成 guest 绑定。
extension_manifests = sorted(root.glob("extensions/*/Cargo.toml"))
for manifest_path in extension_manifests:
    manifest = manifest_path.read_text(encoding="utf-8")
    if "guyu-extension-api" not in manifest:
        raise SystemExit(f"{manifest_path.parent.name} 没有依赖 guyu-extension-api")
    if "wit-bindgen" in manifest:
        raise SystemExit(f"{manifest_path.parent.name} 仍在直接依赖 wit-bindgen")
for source in root.glob("extensions/*/src/**/*.rs"):
    if "wit_bindgen::generate!" in source.read_text(encoding="utf-8"):
        raise SystemExit(f"{source} 仍在直接生成 guest 绑定，应使用 guyu-extension-api")

# WIT 只有一个来源。
if (root / "wit").exists():
    raise SystemExit("仓库根不应再有 wit/，唯一来源是 crates/extension-api/wit/")
if not (root / "crates/extension-api/wit/worlds.wit").is_file():
    raise SystemExit("缺少 crates/extension-api/wit/worlds.wit")

print("依赖边界、发布范围与扩展 SDK 约束通过")
