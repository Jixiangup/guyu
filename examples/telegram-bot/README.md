# 谷雨 Telegram bot 示例

一个独立于宿主的 Telegram bot：在聊天里发 `/od 剧名 [集数]` 创建点播任务，跟踪进度，并在需要时确认候选。宿主不含任何 Telegram 代码，这个示例用来证明接入方只靠 HTTP API 就够用。

不属于 Rust workspace，不需要 `cargo`；只依赖 Python 3.9+ 标准库，没有第三方包。

## 与宿主的关系

```text
Telegram 服务器 <--(可走 TELEGRAM_PROXY_URL)--> bot.py ---HTTP + Bearer token---> guyu 宿主 (/api/v1)
                                               （独立进程）                       （只提供 HTTP + WebSocket）
```

bot 自己持有 Telegram 凭据，自己负责访问 `api.telegram.org`（包括代理）。宿主既不知道 Telegram 的存在，也不替 bot 出网。bot 访问宿主时始终直连，不走 `TELEGRAM_PROXY_URL`，也不读 `HTTP_PROXY` 等环境变量。

## 运行

先在宿主侧准备好 API token，然后在仓库根目录执行：

```bash
export TELEGRAM_BOT_TOKEN="123456:EXAMPLE-NOT-A-REAL-TOKEN"
export TELEGRAM_ADMIN_ID="10001"
export GUYU_API_TOKEN="example-guyu-api-token"
# 可选
export GUYU_URL="http://127.0.0.1:8080"
export TELEGRAM_PROXY_URL="http://203.0.113.10:7890"

python3 examples/telegram-bot/bot.py
```

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `TELEGRAM_BOT_TOKEN` | 是 | bot 自己的凭据，向 @BotFather 申请，与宿主无关 |
| `TELEGRAM_ADMIN_ID` | 是 | 数字用户 ID，bot 只响应该用户，其他人的消息直接忽略 |
| `GUYU_API_TOKEN` | 是 | 宿主 API 的 Bearer token |
| `GUYU_URL` | 否 | 宿主地址，默认 `http://127.0.0.1:8080` |
| `TELEGRAM_PROXY_URL` | 否 | 只用于访问 `api.telegram.org` |

缺少必填变量时，bot 会打印中文提示并以非 0 状态退出。

## 命令

| 命令 | 作用 |
| --- | --- |
| `/od 凡人修仙传 10` | 创建任务。格式 `/od 剧名 [集数] [tv\|movie\|anime]`，`kind` 默认 `tv`，只有数字会被解析为集数 |
| `/pick 42 1` | 任务 42 进入 `deciding` 后，从候选列表里选第 1 个 |
| `/cancel 42` | 取消任务 42 |

`POST /api/v1/tasks` 带 `Idempotency-Key: tg-<update_id>`。Telegram 重投同一个 update（例如 bot 重启后未确认的消息）时，宿主返回首次结果，不会重复建任务。遇到 429 时 bot 按 `Retry-After` 等待后重试，最多 3 次。

## 与 WebSocket 订阅的对照

示例每 3 秒轮询 `GET /api/v1/tasks/{id}`，最多约 10 分钟，代码最短，但有最多 3 秒延迟，且每个任务一个线程。

替代方案是订阅宿主的事件流，由服务端推送：

```bash
websocat -H "Authorization: Bearer $GUYU_API_TOKEN" "ws://127.0.0.1:8080/api/v1/events?task_id=42"
```

- 每帧是一条统一的事件 JSON：`task_id`、`stage`、`progress`、`message?`、`candidates?`、`chosen?`、`error?`、`at`。
- 连接后宿主先补发当前快照，再推增量。重连会再收到快照，所以处理逻辑必须容忍重复事件，例如只在 `stage` 变化时发消息。
- 浏览器的 WebSocket 不能设置请求头，没法带 `Authorization`，所以只能由非浏览器客户端连接，或经反向代理注入请求头。
- 改用 WebSocket 需要第三方库（如 `websockets`），这个示例为了零依赖没有采用。

## 局限

- 示例，不是生产代码：没有持久化，也没有结构化日志。
- 进度跟踪线程只在 `/od` 创建任务时启动。bot 重启后不会恢复对旧任务的跟踪，但 `/pick`、`/cancel` 仍可用。
- 轮询超过约 10 分钟后停止跟踪并提示。
- 每次状态变化只通知一次。同一阶段内的进度变化不会单独推送。
- 仅处理 `message` 里的文本，只响应 `TELEGRAM_ADMIN_ID`，不支持群组多管理员。
