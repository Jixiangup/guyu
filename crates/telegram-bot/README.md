# telegram-bot

guyu 的官方 Telegram 机器人（二进制名 `telegram-bot`），与宿主 server 分开的独立进程。和 guyu-cli、curl 一样，它是宿主的 HTTP 客户端：Telegram 更新用 [jingzhe](https://docs.rs/jingzhe) 的长轮询接收，任务一律经宿主的 `/api/v1/*` 提交与跟踪，不直接跑流水线。宿主里没有任何 Telegram 代码。

先启动 server：

```sh
cargo run   # 仓库根；默认监听 127.0.0.1:5266，API Key 默认 guyu
```

## 运行

```sh
export TELEGRAM_BOT_TOKEN="123456:EXAMPLE-NOT-A-REAL-TOKEN"
export TELEGRAM_ADMIN_ID="10001"          # bot 只响应这个用户
# 可选：默认与宿主一致（127.0.0.1:5266 / Key 为 guyu）
export GUYU_API_KEY="<与 server 相同的值>"
export GUYU_URL="http://127.0.0.1:5266"
export TELEGRAM_PROXY_URL="http://203.0.113.10:7890"   # 只用于访问 api.telegram.org

cargo run -p telegram-bot
```

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `TELEGRAM_BOT_TOKEN` | 是 | bot 自己的凭据，向 @BotFather 申请，与宿主无关 |
| `TELEGRAM_ADMIN_ID` | 是 | 数字用户 ID，bot 只响应该用户，其他人的消息直接忽略 |
| `GUYU_API_KEY` | 否 | 宿主 API 的 Bearer Key，默认与宿主一致（`guyu`）；在宿主设置页改过的话要同步 |
| `GUYU_URL` | 否 | 宿主地址，默认 `http://127.0.0.1:5266` |
| `TELEGRAM_PROXY_URL` | 否 | 只用于访问 `api.telegram.org`；访问宿主始终直连 |

缺少必填变量时，bot 会打印中文提示并以非 0 状态退出。

## 交互

命令只有三个，剩下的都用按钮点，不用打字：

| 命令 | 作用 |
| --- | --- |
| `/xz 凡人修仙传 1-5` | 下载区间：一次 `batch-create` 建好 1 到 5 集。集数可单集 `203`、区间 `1-5`、混写 `1-3,7,9-10`，一次最多 100 集；可选尾缀 `tv\|movie\|anime` 与 `force` |
| `/xz 凡人修仙传` | 不带集数 = 补全缺集（需要 metadata 插件） |
| `/xz 凡人修仙传 203 force` | 强制重新下载并替换媒体库里已有的集 |
| `/list` | 查看最近任务 |
| `/help` | 使用说明 |

已存在的集默认跳过：宿主会拒绝创建该集的任务（409 `episode_exists`），bot 会在创建结果里逐条告诉你哪些集被跳过。

按钮：

- 候选**自动选择**：任务带 `decision_strategy: auto`，validator 先剔除明显不含目标集的候选
  （非夸克分享、集号不匹配），decider-auto 直接选排序第一的候选，不用点选也不用等超时；
- 进行中的任务消息带「取消」按钮，失败的任务带「重试」按钮；
- 每个任务一条消息，随阶段**原地更新**，区间再大也不刷屏。

## 设计

- **跟踪**：后台每 3 秒轮询一次 `GET /api/v1/tasks?limit=100`，内存里对比状态变化才发消息；bot 重启后轮询器会自动重新发现任务并重发消息（消息 id 映射丢失，会发新消息而不是继续编辑）。
- **幂等**：`/xz` 带 `Idempotency-Key: tg-<update_id>`，Telegram 重投同一个 update 不会重复建任务。
- **按钮**：Telegram 的 `callback_data` 只有 1–64 字节，候选 id 可能更长，所以按钮只带一次性短 token，点按时查内存表还原；回调处理器会再校验点击者是管理员。
- **区间解析**：与 guyu-cli 共用 `guyu-core::EpisodeSet`，语法与上限一致。
- **无持久化**：任务状态、消息映射、token 都在内存里，重启即丢，靠轮询自愈。
