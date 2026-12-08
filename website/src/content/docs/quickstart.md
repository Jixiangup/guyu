---
title: 快速开始
description: 装工具链、构建插件、跑通 doctor，再用自己的凭据跑一次点播。
group: 入门
groupOrder: 1
order: 2
updated: 2026.12.07
---

目标：把仓库跑起来，看到 `doctor` 报告 10 个插件加载成功，然后用自己的凭据发一次点播。

## 0. 前置条件

- Linux 或 macOS，Rust stable（项目在 rustc 1.99 上开发，edition 2024 需要 1.85 以上）；
- 能出网（拉 crates.io 依赖、构建插件时要下载 `wasm-tools`）；
- 后三节需要你自己的 PanSou、夸克、OpenList、Jellyfin 凭据——没有也能跑到 `doctor` 为止。

## 1. 装工具链

```sh
git clone https://github.com/Jixiangup/guyu.git
cd guyu

rustup target add wasm32-unknown-unknown
cargo install wasm-tools
```

插件以 `wasm32-unknown-unknown` 编译，再用 `wasm-tools component new` 打包成组件。**不要用 `cargo-component` 打包**：它生成的 WASI 适配器导出会让 wasmtime 实例化时报 `get-environment has the wrong type`。插件不需要 WASI，能力全部由宿主注入。

## 2. 构建插件

```sh
./scripts/build-extensions.sh
```

脚本会为每个插件打印构建过程，产物装到安装目录 `dist/extensions/<插件名>/`，一个插件目录里放两样东西：

```text
dist/extensions/search-pansou/
  search-pansou.wasm    # 编译出的组件
  manifest.yaml         # kind / abi / env_keys / http_allowlist
```

## 3. 自检

```sh
cargo run -p guyu-cli -- doctor
```

正常输出（节选，路径按你填的 `MEDIA_ROOT` 等变量变化）：

```text
== 配置检查 ==
media root:   media
extensions:   dist/extensions
state dir:    state
staging dir:  staging
listen addr:  127.0.0.1:5266
api key:      未配置（使用默认值 guyu，仅建议本机回环使用）
== 插件检查 ==
  [ok] search-pansou  kind=search (default)
  ...
doctor 完成:10 个插件已加载
```

看到 `10 个插件已加载` 就算过了这一关。`api key` 一行显示「未配置」只是提示：默认值 `guyu` 只建议本机回环使用，正式使用前在设置页改掉（第 4 节）。配置项见[配置参考](/docs/configuration/)。

## 4. 填配置

启动 server 后用设置页填，不需要手写 `.env`：

1. `cargo run` 启动 server（默认 `127.0.0.1:5266`）；
2. 浏览器打开 `http://127.0.0.1:5266/settings`，输 API Key 登录（未改过就是 `guyu`）；
3. 按分组填写凭据，最少要填搜索、转存、下载、通知四段，点播才走得下去：

| 变量 | 用途 |
| --- | --- |
| `PANSOU_BASE_URL` / `PANSOU_USER` / `PANSOU_PASSWORD` | 搜索 |
| `QUARK_COOKIE` | 夸克转存 |
| `OPENLIST_URL` / `OPENLIST_TOKEN` / `OPENLIST_ROOT` | 下载 |
| `JELLYFIN_URL` / `JELLYFIN_API_KEY` / `JELLYFIN_MEDIA_ROOT` | 入库验证 |

4. 保存后**重启 server** 生效；`GUYU_API_KEY` 也在这里换成随机长串。

想继续用环境变量也可以：复制 `.env.example` 为 `.env` 填写。`.env` 永不进 git，也不会被插件直接读到——插件只能拿到自己 `manifest.yaml` 里 `env_keys` 声明过的变量。

## 5. 启动 server

```sh
cargo run
```

默认监听 `127.0.0.1:5266`、API Key 为 `guyu`，可用 `GUYU_LISTEN_ADDR` / `GUYU_API_KEY` 修改。保持它运行，另开一个终端做下一步。

## 6. 提交一次点播

`guyu-cli` 是 server 的 HTTP 客户端，和 curl、聊天 bot 用同一套接口。Key 与监听地址从同一份配置读取，所以不用额外传参；server 在别的机器时加 `--url http://<host>:5266`：

```sh
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto
```

常用参数：

```text
on-demand <剧名> [集号或区间，如 203 / 1-5]
  --strategy <user-choice|auto|ai>   决策策略插件，缺省用默认 decider
  --link <分享链接>                  跳过搜索，直接处理这个链接
  --kind <tv|movie|anime>            媒体类型，缺省由 server 按 ANIME_TITLES 判断
  --url <server 地址>                缺省用 GUYU_LISTEN_ADDR
```

不想用 CLI 也可以直接调接口：

```sh
curl -s http://127.0.0.1:5266/healthz          # 健康检查，不需要 Key

curl -s -X POST http://127.0.0.1:5266/api/v1/tasks \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"title":"凡人修仙传","episode":203}'

# 查询任务（把 42 换成上一步返回的 id）
curl -s -H "Authorization: Bearer $GUYU_API_KEY" http://127.0.0.1:5266/api/v1/tasks/42
```

缺少 token 或 token 不对返回 401。任务能否一路走到 `done` 取决于第 4 节的凭据，没填的话会在对应阶段进入 `failed`，这是预期行为。事件订阅、Webhook、幂等与错误处理见[接入方开发指南](/docs/integration/)，全部接口见 [API 参考](/api/)。

**这一步依赖真实凭据。** 2026-12-08 在 xuwe-250 的三件套上跑通了第 201、202 集：转存 → 下载 → 发布到 NAS → Jellyfin 索引完成，最后一行是 `任务 N 阶段:done 进度:100% 消息:完成`。失败时先看[运行与排障](/docs/operations/)，不要先去改代码。

## 完成标志

- [ ] `dist/extensions/` 里 10 个插件都有 `.wasm` 和 `manifest.yaml`
- [ ] `doctor` 输出 `10 个插件已加载`
- [ ] `.env` 里四段凭据已填，且没有提交进 git
- [ ] `cargo run` 启动 server，`curl /healthz` 返回 `{"status":"ok"}`
- [ ] `on-demand` 的输出能说明卡在哪一阶段（哪怕失败）
