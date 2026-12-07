---
title: 运行与排障
description: 任务卡住、转存失败、扫不到文件时，按这个顺序查。
group: 使用
groupOrder: 2
order: 2
updated: 2026.12.07
---

排障的关键是**先定位阶段**。整条流水线是状态机，日志和 SQLite 都会告诉你任务停在哪一步，别一上来就翻代码。

```text
Queued → Searching → Validating → Deciding → Transferring
       → Downloading → Organizing → Notifying → Done / Failed / Cancelled
```

## 第一步：确认卡在哪

```sh
RUST_LOG=guyu=debug cargo run -p guyu -- on-demand "凡人修仙传" 203
```

日志里每条都带模块名和阶段。阶段对应的责任方：

| 阶段 | 失败时先看 |
| --- | --- |
| `Searching` | PanSou 能不能登、搜不搜得到；`curl` 一下 `/api/health` |
| `Validating` | 候选链接本身是否失效；PanSou 的 `/api/check/links` 返回 `state` |
| `Deciding` | 选的是哪个 decider；`--strategy auto` 是否真的传进去了 |
| `Transferring` | 夸克 Cookie 过期没、中转目录还在不在 |
| `Downloading` | OpenList Token、挂载路径 `OPENLIST_ROOT`、文件大小是否一致 |
| `Organizing` | 文件名能不能识别出集号、磁盘空间、目标是否已存在 |
| `Notifying` | Jellyfin 地址、API Key、`JELLYFIN_MEDIA_ROOT` 路径映射 |

状态存在 `STATE_DIR/guyu.db`，`Failed` 的任务带着最后一次失败原因，可以据此判断要不要重跑、从哪个阶段重跑。

拿最近几条任务的状态：

```sh
sqlite3 state/guyu.db \
  "select id, stage, progress, message, error from tasks order by id desc limit 5;"
```

`stage` 是当前/最后停留的阶段，`error` 是失败原因。查完就退出，别顺手 `delete`——断点恢复（M3）要用这张表。

## 常见问题

### `doctor` 报告 0 个插件

`dist/extensions/` 是空的。先跑 `./scripts/build-extensions.sh`。如果脚本报 `wasm-tools: command not found`，`cargo install wasm-tools`；如果报 target 不存在，`rustup target add wasm32-unknown-unknown`。

### 插件加载报 `get-environment has the wrong type`

用 `cargo-component` 打包了插件。插件必须以 `wasm32-unknown-unknown` 编译后走 `wasm-tools component new`，仓库里的 `scripts/build-extensions.sh` 已经是正确姿势，不要换成别的打包方式。

### 转存一直失败

九成是 `QUARK_COOKIE` 过期。重新登录夸克网页版取 Cookie，换到 `.env` 里，重跑。Cookie 是短命的凭据，不要指望它长期有效。

### 下载的文件大小对不上

宿主会在整理前核对大小，不一致直接判失败。常见原因是网盘侧文件还在转码、或者 OpenList 挂载路径指向了错误目录。确认 `OPENLIST_ROOT` 指向的确实是中转目录的挂载点。

### Jellyfin 扫不到刚入库的文件

按顺序核对：

1. 文件真的写进 `MEDIA_ROOT` 了吗（宿主机上看 `/data/media/jellyfin/tv/<剧名>/Season 01/`）；
2. Jellyfin 容器里 `/media` 挂的是不是同一个目录；
3. `JELLYFIN_MEDIA_ROOT` 写的是 **Jellyfin 视角**的路径，不是宿主机的路径；
4. 手动在 Jellyfin 里触发一次「扫描媒体库」，如果手动能扫到，说明是通知环节的问题，不是文件问题。

### Telegram 收不到消息

`TELEGRAM_BOT_TOKEN` 和 `TELEGRAM_ADMIN_ID` 都填了吗？服务器上能直连 `api.telegram.org` 吗？不能的话配 `TELEGRAM_PROXY_URL`，`http` / `https` / `socks5` 都支持。另外注意 M2 之前，消息回环本身还没做完。

### 找不到 `ANIME_TITLES` 对应的目录

动画按 `tv/<剧名>/Season 01/` 归档，电影按 `movies/<片名>/` 归档，文件名形如 `凡人修仙传 S01E203.mkv`。集号识别支持 `S01E203`、`EP203`、`第203集`、`203.mkv` 等写法，识别不出来会直接判失败并说明是哪个文件——把文件名改成能识别的形式重试。

## 日志

宿主统一用 `tracing`，级别由 `RUST_LOG` 控制，默认 `guyu=info`：

```sh
RUST_LOG=guyu=debug cargo run -p guyu -- serve
RUST_LOG=guyu=trace cargo run -p guyu -- on-demand "凡人修仙传" 203
```

插件里的 `log.info` / `log.error` 会带着插件名混在同一路日志里，一眼能看出是谁打的。

排查时**不要把 `.env` 的内容贴进日志、截图或 issue**。要给线索的话，说清楚是哪个变量没配、报的什么错，就够了。

## 报告问题

带上：阶段名、完整错误信息（脱敏后）、`doctor` 的输出、你的部署方式（本地 / 容器）。这三样能覆盖绝大多数问题。
