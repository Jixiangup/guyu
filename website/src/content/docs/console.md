---
title: 桌面与浏览器控制台
description: 运行原生 GPUI 桌面控制台，或为浏览器部署可选的 WebAssembly 控制台。
group: 使用
groupOrder: 2
order: 2
updated: 2026.12.12
---

Guyu 控制台是可选的客户端。任务在连接的 Guyu 宿主上执行。桌面版和浏览器版都用同一个 API Key 连接宿主，共用同一套界面浏览媒体、选集点播、追更并查看运行状态。控制台本身不发布到 crates.io；要构建风格一致的 GPUI 界面，可复用已发布的 `guyu-ui` 组件库。 [Guyu 部署](/docs/deployment/)

## 桌面版

源码构建需要 `rustup`、目标平台的 GPUI Kit 构建依赖和图形环境。`rustup` 会使用仓库固定的 Rust 版本。先按快速开始运行宿主，再从仓库根目录另开终端运行。 [GPUI Kit 安装指南](https://gpui-kit.com/zh-CN/docs/installation/) · [启动 Guyu](/docs/quickstart/)

```sh
cargo run -p console
```

在登录窗口输入宿主地址与 API Key。默认填入 `http://127.0.0.1:5266`；连接远程宿主时使用该宿主的 HTTPS 入口。「测试连接」只验证地址与凭据，「连接」成功后才进入主界面，校验失败会留在原窗口并保留输入。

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

若只需要生成静态文件，使用 Rust 1.100 或更新版本，并安装与锁文件一致的 `wasm-bindgen-cli`。从仓库根目录执行以下命令，产物在 `dist/console/`，可以交给自己的静态服务器；该服务器需要以 `application/wasm` 提供 WASM 文件，并同源转发 `/api/v1/` 给 Guyu。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.130
cargo xtask build-console-web
```

日常本地预览不需要 Docker：`cargo xtask console-web` 先完成上面的构建，再在 `http://127.0.0.1:8080` 托管页面并把 `/api/v1/` 代理到 `http://127.0.0.1:5266`。用 `--server` 指向其它宿主，用 `--port` 换本地端口，用 `--no-build` 复用已有产物。浏览器版从页面所在源请求宿主，所以本地预览必须走这条同源代理，直接打开 `index.html` 无法连接宿主。

原始 WASM 直接产出 `target/wasm32-unknown-unknown/release/console.wasm`（控制台包的库目标名是 `console`，不发布到 crates.io）；`wasm-bindgen` 生成的浏览器产物在 `dist/console/wasm/console.js` 与 `console_bg.wasm`。

## 界面

控制台是一套「片库 + 运行」的界面，桌面版与浏览器版共享同一个视图，只有窗口外框不同。

- **剧场**：首屏是当前主推影片与简介，下面是「追更中」「待补齐」「全部影片」三条书架。追更中写清下次播出与检查节奏，待补齐只收还有未入库集的剧。
- **片库**：全部 / 剧集 / 电影 / 动画 / 综艺 五个过滤项与完整海报墙。
- **媒体详情**：面包屑、海报、标题、播出状态、导演与主演、简介（超过三行折叠，点「展开简介」在弹层里读全文）、点播与「在 Jellyfin 打开」按钮；往下是季切换、选集网格、演职员与运行历史。
- **选集**：每个格子表示一集，状态分未播出、未点播、点播中、待选源、失败、已入库六种，选中是独立的一层描边，不与状态抢颜色。`Shift` 点击选连续区间，集号输入框与网格双向同步，快捷操作有「未入库」「全部已播」「最近 20 集」「清空」。一季超过 100 集时按 100 集分页展示。
- **点播**：没有选集时按钮是「点播全部已播」，点下去等于把整季已播都排上；选了具体集就按所选提交。宿主的单次请求最多接收 100 个集号，超出时客户端拆成多个任务，摘要会写清「会拆成 N 个任务连续点播」。
- **运行**：顶部列出需要处理的事项（待选源、失败），下面是搜索、校验、决策、转存、下载、发布六条泳道，空闲泳道显示占位。点任意运行打开右侧抽屉，里面是步骤、分集结果、候选选择和日志。
- **搜索台**：顶栏「搜索」或 `⌘K` 打开，输入片名过滤，`↑`／`↓` 选择、`Enter` 进入详情或创建点播、`Esc` 关闭。列表每行是「海报 + 标题 + 副标题 + 一行简介（超出截断）」，状态标识放在行尾；片库条目标「在剧场／已入库」，同名片子的电视剧、动画、电影版本各自占一条「创建点播」；已经在剧场里的版本不再重复列创建项，只保留片库条目，选中哪一条就按哪一版提交；没指定季时默认取最新已播出的那一季、创建时带上季号；媒体按剧聚合，同一部的多季在详情页按季切换；搜不到匹配时不给创建入口。后台任务失败、等待选源或部分完成时，窗口不在前台会发桌面通知，完成等不紧急的结果只在应用内提示。

窗口顶栏是一条 52px 的标题栏，品牌、剧场／运行切换、待处理计数、搜索与主题开关都在这一行：

- macOS 使用系统红绿灯，红点垂直居中于标题栏；Windows 与 Linux 使用自绘的最小化、最大化、关闭按钮。
- 标题栏中间的空白区可以拖动窗口；导航与按钮保留自己的点击区域。
- 登录窗口是 920×600 的固定小窗，连接成功后换成 1440×900 的主界面窗口。浏览器版没有窗口控件，登录页是页面内居中的卡片，主界面 1280×820。

控制台的视觉令牌集中在 `guyu-ui` 的 `GuyuTheme`：夜与纸两套调色板，含状态色（进行中、待选源、成功、失败、排队）。主题可以序列化成 JSON 主题包，字段由 `crates/ui/theme.schema.json` 校验，只改视觉令牌、不改组件结构与宿主契约。

## 扩展目录实时同步

控制台连接宿主后订阅 `/api/v1/extensions/events/stream` 目录事件流。服务端在首连、重连和每次目录变化时都发送完整快照 `ExtensionCatalogSnapshot`，其中带宿主实例号 `instance_id`、实例内修订号 `revision` 和已激活扩展列表。控制台按 `(instance_id, revision)` 去重，不跨实例或跨重启比较修订号。

- 目录版本由 `(instance_id, revision)` 组成。`instance_id` 每次宿主启动都会变化，`revision` 只在同一实例内单调递增，宿主重启后从 1 重新开始。控制台持有当前目录版本，读取扩展列表、详情以及保存配置、授权和执行动作时都带上它。
- 宿主重启或 SSE 断线重连后，控制台先收到完整快照再继续显示目录；不会把重启前的修订号当成过期状态。
- 安装、本地发布或重载扩展后，桌面版和浏览器版都**不需要刷新页面**：扩展列表、侧栏入口，以及当前正在查看的扩展的配置和授权页面都会随目录事件更新。
- 列表刷新时保留旧列表，不会跳回任务页；正在查看的扩展内容发生变化时，如果配置或授权还有未保存的草稿，控制台会提示「重新载入（丢弃草稿）」，在确认前不会覆盖你的输入，也会暂时禁用保存。
- 保存配置、授权或执行动作时，控制台带上当前目录版本。若期间扩展已被替换或目录版本已变化，宿主返回 409 `extension_catalog_changed`，`error.details` 为 `{instance_id, revision}`；控制台会重新读取目录并让你重试。
- 扩展页把两个动作分开：**刷新扩展列表**只重新读取扩展列表和当前详情，不触碰安装目录；**重新加载扩展**调用 `POST /api/v1/extensions/reload`，让宿主重扫安装目录并激活磁盘上的版本，然后复核目录版本。只有需要拾取安装目录里的外部变化时才用后者。

## 安装扩展后完成配置

从商店选择兼容版本安装扩展后，宿主会在同一次请求里把包写入安装目录并在内存中激活，不需要重启。安装成功返回 201，结果里带 `instance_id` 与 `revision`，控制台直接显示该扩展。若安装失败，宿主会回滚到上一版并返回 409、422 或 500，控制台按错误提示处理后重新安装；修复后也可以先点**重新加载扩展**，让宿主重扫安装目录。需要凭据的扩展应先保存配置，再批准所需能力。安装和配置都会写入当前连接的宿主。清单声明 `console.page: true` 的扩展会在侧栏显示对应的配置和操作入口。操作结果里如果带 `http(s)` 链接（例如 `transfer-quark` 的「开始授权」返回授权页），控制台会用系统默认浏览器直接打开，并在结果下方给出「在浏览器打开」「复制链接」两个按钮，自动打开失败时仍可复制到别处使用。 [配置和批准扩展](/docs/configuration/#配置并批准扩展)

点搜索或点播前的授权提醒只覆盖这次会调用的扩展：元数据预查只要求元数据扩展；添加点播按宿主的默认方案（`GET /api/v1/profile`）逐步骤检查，方案里没有的扩展不会被要求配置或批准，例如默认方案用 `decider-user-choice` 时，装了 `decider-ai` 也不会挡住建任务。地址类配置（如 PanSou 地址）还没填时没有可批准的网络范围：弹层把能力标成「待配置」，点「去配置」填写并保存后会自动回到授权继续原操作。

