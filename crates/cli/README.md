# guyu-cli

guyu 的命令行工具（二进制名 `guyu-cli`），与宿主 server 分开的独立进程。和 curl、聊天 bot 一样，它是 server 的 HTTP 客户端，不自己跑流水线。

先启动 server：

```sh
cargo run   # 仓库根；需要 GUYU_API_TOKEN
```

## 命令

| 命令 | 说明 |
| --- | --- |
| `guyu-cli on-demand <title> [episode]` | 调 `POST /api/v1/tasks` 提交任务，轮询到终态 |
| `guyu-cli doctor` | 本地配置与扩展加载自检（不连 server） |

`on-demand` 与 server 共用同一份 `.env`：令牌取 `GUYU_API_TOKEN`，地址取 `GUYU_LISTEN_ADDR`（`0.0.0.0` 自动换成 `127.0.0.1`）。server 在别的机器时用 `--url` 指定。

## 开发时使用

```sh
# 终端 1：启动 server
cargo run

# 终端 2：提交并跟踪一次点播
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto

# 自检（不需要 server）
cargo run -p guyu-cli -- doctor
```

`on-demand` 支持的参数：

| 参数 | 说明 |
| --- | --- |
| `<title>` | 剧名/片名，必填 |
| `[episode]` | 集号；缺省 = 补缺集，需要安装 metadata 插件 |
| `--strategy <name>` | 决策策略扩展（`user-choice` / `auto` / `ai`） |
| `--link <url>` | 直接给分享链接，跳过搜索 |
| `--kind <tv\|movie\|anime>` | 媒体类型；缺省由 server 按 `ANIME_TITLES` 判定 |
| `--url <url>` | server 地址，缺省用 `GUYU_LISTEN_ADDR` |

退出码：任务到 `done` 为 0；`failed`、`cancelled`、请求被拒（4xx）或连不上 server 为 1。任务停在 `deciding` 时只打印提示并返回 0，候选确认要另调 HTTP 接口。
