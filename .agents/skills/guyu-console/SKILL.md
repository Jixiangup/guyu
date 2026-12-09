---
name: guyu-console
description: 在 Guyu 中开发、审查或验证 GPUI 控制台、Sidebar、原生与 WASM 入口、任务视图及客户端分层。涉及键盘、无障碍、公共组件或 crates.io 边界时也使用。
---

# Guyu 控制台

1. 先读 [GPUI 控制台开发约定](../../rules/gpui-console.md) 和 [Rust crate 边界](../../rules/crate-boundaries.md)。加载配套的 `gpui-kit` 与 `gpui-kit-design-guides`。用户界面变更要读实际 Design Guides，新功能和分层变更要读实际 Coding Guides。
2. 用 [官方文档索引](references/official-docs.md) 找到任务对应的机制。涉及控件时阅读该组件页面并核对锁定版本源码。涉及无障碍时读 [Accessibility](https://gpui-kit.com/zh-CN/docs/accessibility/) 和 [Focus](https://gpui-kit.com/zh-CN/docs/focus/)。
3. 修改前指出会话、路由、状态、布局和命令的 owner。检查公开 Rust 与 HTTP 类型、所在包、实际调用方和目标 feature。桌面与 Web 特有行为各自放在平台边界。
4. 按 [验证手册](references/verification.md) 获得对应的证据。改入口时从仓库根运行用户命令。改共享流程时分别验证原生和浏览器，改公共契约时运行集成测试与依赖检查。
