---
title: 桌面与浏览器控制台
description: 运行原生 GPUI 桌面控制台，或为浏览器部署可选的 WebAssembly 控制台。
group: 使用
groupOrder: 2
order: 2
updated: 2026.12.09
---

Guyu 控制台是可选的客户端。任务在连接的 Guyu 宿主上执行。桌面版和浏览器版都用同一个 API Key 连接宿主，使用表单创建任务、查看实时状态、管理扩展配置和授权。控制台本身不发布到 crates.io；要构建风格一致的 GPUI 界面，可复用已发布的 `guyu-ui` 组件库。 [Guyu 部署](/docs/deployment/)

## 桌面版

源码构建需要 `rustup`、目标平台的 GPUI Kit 构建依赖和图形环境。`rustup` 会使用仓库固定的 Rust 版本。先按快速开始运行宿主，再从仓库根目录另开终端运行。 [GPUI Kit 安装指南](https://gpui-kit.com/zh-CN/docs/installation/) · [启动 Guyu](/docs/quickstart/)

```sh
cargo run -p console
```

在控制台连接页输入宿主地址和 API Key。桌面版默认填入 `http://127.0.0.1:5266`。连接远程宿主时使用该宿主的 HTTPS 入口。连接后可在「设置」中检查桌面版更新并打开发布页。

项目计划通过 `vX.Y.Z` 标签触发 GitHub Actions 发布安装产物。初始桌面发布目标为 macOS 15 及以上的 arm64 `.dmg`。当前打包脚本使用 ad-hoc 签名。可用版本和产物以发布页为准。 [GitHub Releases](https://github.com/Jixiangup/guyu/releases)

## 浏览器版

浏览器版由独立的控制台镜像提供。镜像中的反向代理转发 `/api/v1/` 给 Guyu，客户端在同源请求中发送 Bearer Key。页面使用 WebGPU 或 WebGL2 渲染。按部署指南启用 Compose 的 `console` profile 后，浏览器打开 `http://127.0.0.1:8080`。 [Docker Compose 部署](/docs/deployment/#使用-docker-compose) · [GPUI Kit WebAssembly 指南](https://gpui-kit.com/zh-CN/docs/webassembly/)

从源码运行两个容器时，从仓库根目录执行以下命令。需要 Docker、Compose 插件和 `openssl`。

```sh
docker build -t guyu:local .
docker build -f crates/console/Dockerfile -t guyu-console:local .
export GUYU_IMAGE=guyu:local
export GUYU_CONSOLE_IMAGE=guyu-console:local
export GUYU_API_KEY="$(openssl rand -hex 16)"
docker compose -f packaging/compose.yaml --profile console up -d
```

若只需要生成静态文件，使用 Rust 1.100 或更新版本，并安装与锁文件一致的 `wasm-bindgen-cli`。从仓库根目录执行以下命令。产物在 `dist/console/`，静态服务器需要以 `application/wasm` 提供 WASM 文件，并同源转发 `/api/v1/` 给 Guyu。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130
./scripts/build-console-web.sh
```

## 桌面工作台

原生控制台是一个工作台外壳：

- 标题栏只放命令面板入口和当前连接；左侧是扁平的任务／扩展面板，带搜索与状态筛选；中间是带标签页的文档区；底部是可调高度的日志／当前任务／宿主事件面板；状态栏列出连接、运行中／等待选择／失败计数、任务事件流状态和目录版本。
- 左侧与底部面板可以从状态栏或命令面板（`⌘B`、`⌘J`）显隐，底部面板可以拖动顶边调整高度，收起再展开会保留高度。
- 标签支持打开、关闭、前进／后退和刷新当前文档；右键标签打开的是针对该标签的菜单（关闭、关闭其他、关闭右侧、关闭全部、复制标题），任务标签另有复制任务 ID 和在底部面板查看活动。右键不会切换当前标签。
- 命令面板（`⌘K`）可以搜索任务、扩展并执行新建任务、切换面板、刷新任务列表、刷新扩展列表、重新加载扩展、连接管理等命令。
- 标题栏右侧切换深色／浅色主题；两套主题共用同一组表面层级、状态色和尺寸。窗口变窄时，标题栏的宿主地址与状态栏的次要文案先折叠，连接和面板开关始终保留。

## 扩展目录实时同步

控制台连接宿主后订阅 `/api/v1/extensions/events/stream` 目录事件流。服务端在首连、重连和每次目录变化时都发送完整快照 `ExtensionCatalogSnapshot`，其中带宿主实例号 `instance_id`、实例内修订号 `revision` 和已激活扩展列表。控制台按 `(instance_id, revision)` 去重，不跨实例或跨重启比较修订号。

- 目录版本由 `(instance_id, revision)` 组成。`instance_id` 每次宿主启动都会变化，`revision` 只在同一实例内单调递增，宿主重启后从 1 重新开始。控制台持有当前目录版本，读取扩展列表、详情以及保存配置、授权和执行动作时都带上它。
- 宿主重启或 SSE 断线重连后，控制台先收到完整快照再继续显示目录；不会把重启前的修订号当成过期状态。
- 安装、本地发布或重载扩展后，桌面版和浏览器版都**不需要刷新页面**：扩展列表、侧栏入口，以及当前正在查看的扩展的配置和授权页面都会随目录事件更新。
- 列表刷新时保留旧列表，不会跳回任务页；正在查看的扩展内容发生变化时，如果配置或授权还有未保存的草稿，控制台会提示「重新载入（丢弃草稿）」，在确认前不会覆盖你的输入，也会暂时禁用保存。
- 保存配置、授权或执行动作时，控制台带上当前目录版本。若期间扩展已被替换或目录版本已变化，宿主返回 409 `extension_catalog_changed`，`error.details` 为 `{instance_id, revision}`；控制台会重新读取目录并让你重试。
- 扩展页把两个动作分开：**刷新扩展列表**只重新读取扩展列表和当前详情，不触碰安装目录；**重新加载扩展**调用 `POST /api/v1/extensions/reload`，让宿主重扫安装目录并激活磁盘上的版本，然后复核目录版本。只有需要拾取安装目录里的外部变化时才用后者。

## 安装扩展后完成配置

从商店选择兼容版本安装扩展后，宿主会在同一次请求里把包写入安装目录并在内存中激活，不需要重启。安装成功返回 201，结果里带 `instance_id` 与 `revision`，控制台直接显示该扩展。若安装失败，宿主会回滚到上一版并返回 409、422 或 500，控制台按错误提示处理后重新安装；修复后也可以先点**重新加载扩展**，让宿主重扫安装目录。需要凭据的扩展应先保存配置，再批准所需能力。安装和配置都会写入当前连接的宿主。清单声明 `console.page: true` 的扩展会在侧栏显示对应的配置和操作入口。 [配置和批准扩展](/docs/configuration/#配置并批准扩展)
