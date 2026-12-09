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

## 安装扩展后完成配置

从商店选择兼容版本安装扩展后，按提示重启 Guyu 宿主并刷新控制台。需要凭据的扩展应先保存配置，再批准所需能力。安装和配置都会写入当前连接的宿主。清单声明 `console.page: true` 的扩展会在侧栏显示对应的配置和操作入口。 [配置和批准扩展](/docs/configuration/#配置并批准扩展)
