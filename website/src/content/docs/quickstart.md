---
title: 快速开始
description: 装工具链、构建插件、跑通 doctor，再用自己的凭据跑一次点播。
group: 入门
groupOrder: 1
order: 2
updated: 2026.12.07
---

目标：把仓库跑起来，看到 `doctor` 报告 9 个插件加载成功，然后用自己的凭据发一次点播。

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
cargo run -p guyu -- doctor
```

正常输出（节选，路径按你填的 `MEDIA_ROOT` 等变量变化）：

```text
== 配置检查 ==
media root:   media
extensions:   dist/extensions
state dir:    state
staging dir:  staging
telegram:      未配置（本地 CLI 模式）
== 插件检查 ==
  [ok] search-pansou  kind=search (default)
  ...
doctor 完成:9 个插件已加载
```

看到 `9 个插件已加载` 就算过了这一关。配置项都在仓库根的 `.env.example`，一项项说明见[配置参考](/docs/configuration/)。

## 4. 填配置

```sh
cp .env.example .env
```

按需填写，最少要填搜索、转存、下载、通知四段，点播才走得下去：

| 变量 | 用途 |
| --- | --- |
| `PANSOU_BASE_URL` / `PANSOU_USER` / `PANSOU_PASSWORD` | 搜索 |
| `QUARK_COOKIE` | 夸克转存 |
| `OPENLIST_URL` / `OPENLIST_TOKEN` / `OPENLIST_ROOT` | 下载 |
| `JELLYFIN_URL` / `JELLYFIN_API_KEY` / `JELLYFIN_MEDIA_ROOT` | 入库验证 |

`.env` 永不进 git，也不会被插件直接读到——插件只能拿到自己 `manifest.yaml` 里 `env_keys` 声明过的变量。

## 5. 跑一次点播

```sh
cargo run -p guyu -- on-demand "凡人修仙传" 203 --strategy auto
```

常用参数：

```text
on-demand <剧名> [集号]
  --strategy <user-choice|auto|ai>   决策策略插件，缺省用默认 decider
  --link <分享链接>                  跳过搜索，直接处理这个链接
  --kind <tv|movie|anime>            媒体类型，缺省按 ANIME_TITLES 判断
```

**这一步依赖真实凭据，截至 2026-12-07 仍是未实测状态**（M1 进行中）。失败时先看[运行与排障](/docs/operations/)，不要先去改代码。

## 6. 聊天模式（可选）

```sh
cargo run -p guyu -- serve
```

需要 `TELEGRAM_BOT_TOKEN` 和 `TELEGRAM_ADMIN_ID`，并且本机能直连 `api.telegram.org`；国内或服务器环境要配 `TELEGRAM_PROXY_URL`。消息回环（M2）还没做，这一步目前只验证传输器能收到消息。

## 完成标志

- [ ] `dist/extensions/` 里 9 个插件都有 `.wasm` 和 `manifest.yaml`
- [ ] `doctor` 输出 `9 个插件已加载`
- [ ] `.env` 里四段凭据已填，且没有提交进 git
- [ ] `on-demand` 的输出能说明卡在哪一阶段（哪怕失败）
