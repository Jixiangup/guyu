# guyu-cli

guyu 的命令行工具（二进制名 `guyu-cli`），与宿主 server 分开的独立进程。和 curl、聊天 bot 一样，它是 server 的 HTTP 客户端，不自己跑流水线。

先启动 server：

```sh
cargo run   # 仓库根；默认监听 127.0.0.1:5266，API Key 默认 guyu
```

## 命令

| 命令 | 说明 |
| --- | --- |
| `guyu-cli on-demand <title> [episodes]` | 调 `POST /api/v1/tasks/batch-create` 提交任务（单集或区间），跟踪到终态 |
| `guyu-cli doctor` | 本地配置与扩展加载自检（不连 server） |

`on-demand` 与 server 共用同一份配置：Key 取 `GUYU_API_KEY`（未配置时先读设置页保存值，再退回默认 `guyu`），地址取 `GUYU_LISTEN_ADDR`（默认 `127.0.0.1:5266`，`0.0.0.0` 自动换成 `127.0.0.1`）。server 在别的机器时用 `--url` 指定。

## 开发时使用

```sh
# 终端 1：启动 server
cargo run

# 终端 2：提交并跟踪一次点播（单集）
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto

# 区间：一次提交 1 到 5 集，逐任务打印进度
cargo run -p guyu-cli -- on-demand "凡人修仙传" 1-5

# 自检（不需要 server）
cargo run -p guyu-cli -- doctor
```

`on-demand` 支持的参数：

| 参数 | 说明 |
| --- | --- |
| `<title>` | 剧名/片名，必填 |
| `[episodes]` | 集号或区间（`203`、`1-5`、`1-3,7`），最多一次 100 集；缺省 = 补缺集，需要安装 metadata 插件 |
| `--strategy <name>` | 决策策略扩展（`user-choice` / `auto` / `ai`），应用到区间里的每个任务 |
| `--link <url>` | 直接给分享链接，跳过搜索 |
| `--kind <tv\|movie\|anime>` | 媒体类型；缺省由 server 按 `ANIME_TITLES` 判定 |
| `--force` | 强制重新下载并替换媒体库里已有的集（默认已存在的集跳过并返回 409） |
| `--url <url>` | server 地址，缺省用 `GUYU_LISTEN_ADDR` |

退出码：所有任务到 `done` 为 0；有任务 `failed` 为 1，`cancelled` 计入结束统计但不影响退出码。任务进入 `deciding` 时打印候选确认提示后不再跟踪该任务，其余任务继续跟踪，结束时会给出汇总。
