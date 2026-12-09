# Guyu · 谷雨

**用 WASM 扩展编排点播任务的自托管引擎。**

提交片名、集号或分享链接，Guyu 按方案搜索、选择资源、下载并整理到媒体库。你可以用命令行、Telegram 机器人，也可以直接调用 API。

[文档](https://guyu.liujixiang.me/) · [控制台](website/src/content/docs/console.md) · [API 参考](https://guyu.liujixiang.me/api/) · [参与贡献](#参与贡献)

```text
CLI / Telegram / 自有客户端 ←─ HTTP + 事件 ─→ Guyu 宿主 ── WIT ──→ WASM 扩展
                                              任务调度 · SQLite     搜索 · 下载 · 发布
```

> [!WARNING]
> **Guyu 尚未发布正式 `1.0.0`。** 当前允许破坏性变更，不承诺向后兼容，也不提供旧版本兼容层。升级前先读[版本与升级说明](website/src/content/docs/introduction.md#版本与升级)。

## 快速开始

安装 `rustup` 和 `curl`，在终端启动宿主。`rustup` 会按仓库固定的版本选择 Rust。以下 API 自检在本机运行，无需第三方服务和扩展。

```sh
git clone https://github.com/Jixiangup/guyu.git
cd guyu
GUYU_API_KEY=local-demo-key cargo run -p guyu
```

在另一个终端的仓库根目录检查服务、查询任务列表并运行 CLI 自检。

```sh
curl --fail http://127.0.0.1:5266/healthz
curl --fail -H 'Authorization: Bearer local-demo-key' http://127.0.0.1:5266/api/v1/tasks
cargo run -p guyu-cli -- doctor
```

要提交点播任务，按指南构建扩展、配置所选方案并批准所需能力。改完扩展不必重启宿主，见[本地开发热更新](website/src/content/docs/extensions.md#本地开发热更新)。 [运行第一次点播](website/src/content/docs/quickstart.md) · [部署](website/src/content/docs/deployment.md)

## 参与贡献

欢迎提交 PR。修改前可查阅相应的开发指南，报告问题时请附上脱敏后的复现步骤。 [扩展开发](website/src/content/docs/extensions.md) · [开发约定](AGENTS.md) · [问题反馈](https://github.com/Jixiangup/guyu/issues)

社区成员可以直接引用已发布的公共库：`guyu-extension-api` 用于编写 WASM 扩展，`guyu-ui` 提供与控制台一致风格的 GPUI 界面组件，`guyu-client` 和 `guyu-api` 用于接入 Guyu 宿主。控制台本身和宿主不发布到 crates.io。
