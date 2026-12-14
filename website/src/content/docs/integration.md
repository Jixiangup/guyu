---
title: 接入方开发指南
description: 用 HTTP 创建任务，用 WebSocket / SSE / Webhook 收事件，并处理鉴权、幂等、限流和断线重连。
group: 扩展
groupOrder: 3
order: 2
version: API 0.1.0-draft
updated: 2026.12.14
---

谷雨的宿主只做编排和 HTTP 服务，**不内置任何聊天平台**。Telegram bot、社区前端、脚本都是外部客户端进程，通过同一套 HTTP 接口接入：入站走 HTTP，出站事件走 WebSocket（主）、SSE（备）、Webhook（可选），轮询兜底。字段与状态码的权威来源是 [API 参考](/api/)，本文讲怎么把它们组合起来用。

```mermaid
flowchart LR
  C[接入方进程<br/>bot / 前端 / 脚本] -->|HTTP 请求| H[宿主 · guyu]
  H -->|WebSocket / SSE| C
  H -->|Webhook POST| C
  H -->|WIT 调用| P[WASM 扩展]
```

接入方自己负责出网：连 Telegram 等外部平台需要代理时，代理配在接入方进程上，宿主不管。

Telegram 用户不用从头写：仓库里的 `crates/telegram-bot/` 就是现成的接入方（`/xz 凡人修仙传 1-5` 区间下载 + 按钮交互），本文讲它背后怎么用这套接口。

> 本文的 curl 命令按接口契约编写。Webhook 验签的 Python 接收端与 openssl 命令已在本地互相验证过；WebSocket、SSE 的收发示例和 nginx 配置**尚未对着运行中的服务端实测**，遇到差异以 [API 参考](/api/)为准。

## 0. 准备

在仓库根启动服务。默认即可跑起来（监听 `127.0.0.1:5266`、API Key 为 `guyu`）；正式使用建议配置随机 Key。

```sh
export GUYU_API_KEY="$(openssl rand -hex 16)"   # 可选：默认 guyu
cargo run
```

另开一个终端，下面所有示例共用这两个变量：

```sh
export GUYU_URL=http://127.0.0.1:5266
export GUYU_API_KEY=<与服务端相同的值>

curl -s "$GUYU_URL/healthz"
# {"status":"ok"}
```

示例里的 JSON 解析用到 `jq`，没有的话 `brew install jq` 或 `apt install jq`。

## 1. 鉴权与通用约定

- `/api/v1/*` 从 `Authorization: Bearer <GUYU_API_KEY>` 读取凭据。`GET /healthz` 可直接访问。
- 请求体上限 1 MiB，超出返回 413 `payload_too_large`。
- 浏览器通过同源反向代理访问宿主。 [浏览器与反向代理](#9-浏览器与反向代理)
- 每个 Key 固定窗口 60 秒 600 次，批量接口每个元素单独计一次。
- 任务 id 是数字字符串，如 `"42"`。时间都是毫秒时间戳。
- 未知路径返回 404 `route_not_found`，方法不支持返回 405 `method_not_allowed` 并带 `Allow` 头。所有错误体都是 `{"error": {"code", "message", "details", "trace_id"}}`。
- 每个响应都带 `X-Request-Id`，错误体里的 `trace_id` 与它相同；客户端可以自己传 `X-Request-Id`（`[A-Za-z0-9._-]{1,64}`），服务端会沿用并写进日志。

不带 Key 会得到 401：

```sh
curl -i "$GUYU_URL/api/v1/tasks"
# HTTP/1.1 401 Unauthorized
# {"error":{"code":"unauthorized","message":"..."}}
```

## 2. 媒体库与点播任务

这一版把「任务」和「媒体」拆开了。媒体是片库里的作品，有宿主生成的主键（形如 `med_...`）；任务是一次点播的执行记录，同一部作品可以反复点播。数据源身份是 `(source, kind, external_id)`，例如 `("tmdb", "series", "87007")`，只出现在搜索与加入接口里，不属于媒体主键。

产品流程是两步：**先加入媒体库，再在作品详情里选季选集点播**。搜索结果一行一部作品，不按季展开；季在作品详情里。片库也不是任务聚合出来的：删掉任务，作品仍在。

> [!WARNING]
> 这是 pre-1.0 的破坏性变更：`POST /api/v1/metadata/preview` 已删除，`GET /api/v1/media` 改为游标分页，任务请求与持久化格式也变了。旧客户端要改用下面的媒体接口；旧状态库不能直接沿用，升级时停掉宿主、备份 `state/` 后按新格式重建。

### 2.1 搜索并加入媒体库

在数据源（例如 TMDb）里按片名搜作品。`query` 必填；`kind` 可选，传 `series` 或 `movie`，省略时两种都搜。翻页把响应里的 `next_cursor` 原样填进下一次的 `cursor`：

```sh
curl -s -H "Authorization: Bearer $GUYU_API_KEY" \
  "$GUYU_URL/api/v1/media/search?query=凡人修仙传"

# 只看电影
curl -s -H "Authorization: Bearer $GUYU_API_KEY" \
  "$GUYU_URL/api/v1/media/search?query=凡人修仙传&kind=movie"
```

返回 `{items, limit, cursor, next_cursor}`，每项是数据源里的一部作品：

```json
{"items":[{"media":{"source":"tmdb","kind":"series","external_id":"87007"},
  "title":"凡人修仙传","year":2020,
  "poster_url":"https://image.tmdb.org/t/p/w500/example.jpg",
  "categories":["animation"]}],
 "limit":20,"cursor":null,"next_cursor":null}
```

`media_id` 只在这部作品**已经加入媒体库**时出现，客户端据此显示「已加入」。这些结果是数据源的事实，不会落库。

读一部作品的详情（含全部分季）。`kind` 必须显式给出：同一数据源的剧集与电影是两套 ID 空间。

```sh
curl -s -H "Authorization: Bearer $GUYU_API_KEY" \
  "$GUYU_URL/api/v1/media/sources/tmdb/series/87007"
```

返回 `title`、`overview`、`poster_url`、`categories` 与 `seasons`；每季有 `number`、`episode_count`、`air_date`，电影没有季。作品已经在库时还会带 `media_id`。

加入媒体库：

```sh
curl -i -X POST "$GUYU_URL/api/v1/media" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"source":"tmdb","kind":"series","external_id":"87007"}'
```

- 首次加入返回 201，`Location: /api/v1/media/med_...`，响应体是媒体记录；重复加入同一部作品返回 200 和同一条记录，不会产生第二条。
- 数据源里没有这部作品返回 404 `media_not_found`，数据源不可用返回 502 `upstream_unavailable`；宿主没有可用的元数据扩展时，搜索、加入与详情都返回 503 `upstream_unavailable`（缺的是能力，不是资源）。
- 片库列表按标题升序、游标分页：`GET /api/v1/media?limit=20`，把 `next_cursor` 填进 `cursor` 翻下一页；`GET /api/v1/media/{media_id}` 读单部详情。

### 2.2 保存草稿、补充元数据、开始任务

`POST /api/v1/tasks` 创建的是**草稿**（`status: draft`）：立即返回 201、`Location` 和稳定任务 ID，但不会入队，也不会唤醒 worker。宿主会在后台用已激活的 metadata 扩展查询真实媒体元数据（海报、年份、简介、匹配标题、季与分类），结果随时可通过 `GET /api/v1/tasks/{id}` 的 `metadata` 字段读取，状态可能是 `loading` / `matched` / `no_match` / `no_extension` / `failed`；派生出的 `categories` 也在里面。

带上 `media_id` 时，任务挂到库里那部作品上：宿主补齐 `title` 与 `kind`、继承 `categories`，请求里的 `title` 可以省略（传了也会以媒体记录为准）；媒体不存在返回 404 `media_not_found`。不带 `media_id` 时 `title` 必填，宿主按片名临时匹配，适合还没加入媒体库的一次性任务。

草稿可以改参数（`PATCH /api/v1/tasks/{id}`，只允许草稿），改完调用 `POST /api/v1/tasks/{id}/start` 显式入队。执行校验在开始时进行：`kind` 只有 `series`（剧集）和 `movie`（电影），省略时按 `series` 处理；动画、综艺是元数据派生的 `categories`，不能手动指定。`season` 是目标季（1 到 99），省略时先按片名末尾的「第 X 季 / Season X」推断，再缺省为第 1 季；`episodes` 是这一季内的目标集号集合（单集 `[100]`，多集 `[100,101]`），范围 0 到 9999，超出返回 422 `episode_out_of_range`，宿主统一排序去重；省略或传 `[]` 都表示未指定集号，`series` 不传集号就是补全任务，没有 metadata 扩展时开始返回 422 `episode_required`；`movie` 不需要集号。指定集号但都**已在媒体库**时开始返回 409 `episode_exists`，草稿保留，带 `"force": true` 才会重新下载替换。未知字段返回 400 `invalid_field`。

```sh
# 1) 保存草稿：挂到已加入的媒体上，宿主补齐 title 与 kind
curl -i -X POST "$GUYU_URL/api/v1/tasks" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: 6f1c1d0e-8b43-4c3e-9a57-0d2b1c3e4f50" \
  -d '{"media_id":"med_01h8xample","season":2,"episodes":[203]}'

# 不带 media_id 时按片名临时匹配，title 必填
curl -i -X POST "$GUYU_URL/api/v1/tasks" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"title":"凡人修仙传","episodes":[203]}'

# 2) 等待/确认元数据后开始任务（重复调用只会入队一次）
curl -i -X POST "$GUYU_URL/api/v1/tasks/42/start" \
  -H "Authorization: Bearer $GUYU_API_KEY"
```

草稿响应示例：

```text
HTTP/1.1 201 Created
location: /api/v1/tasks/42

{"id":"42","title":"凡人修仙传","media_id":"med_01h8xample","season":2,
 "episodes":[203],"kind":"series","status":"draft","progress":0,
 "actions":{"edit":true,"start":true,"copy":true},
 "metadata":{"status":"loading"},
 "created_at":1796630700000,"updated_at":1796630700000}
```

开始成功后返回 202，`status` 变成 `queued`，`actions.edit`/`actions.start` 变为 `false`：执行参数锁定。已经入队的任务只有「从未被 worker 领取的排队任务」才能取消排队并转回草稿：

```sh
# 取消排队（worker 抢先领取时返回 409 task_claimed）
curl -i -X POST "$GUYU_URL/api/v1/tasks/42/unqueue" -H "Authorization: Bearer $GUYU_API_KEY"
# 转回草稿（只对取消排队的任务有效，其他取消来源返回 409 task_not_revertible）
curl -i -X POST "$GUYU_URL/api/v1/tasks/42/revert-to-draft" -H "Authorization: Bearer $GUYU_API_KEY"
```

执行过或正在执行的任务需要改参数时，用「复制为草稿」：新草稿有独立 ID，只复制可编辑输入，按正常流程重新查询元数据，原任务的状态、日志、候选和产物不受影响。

```sh
curl -i -X POST "$GUYU_URL/api/v1/tasks/42/copy" -H "Authorization: Bearer $GUYU_API_KEY"
```

重新查询展示元数据用 `POST /api/v1/tasks/{id}/metadata/refresh`；查询只更新展示字段，不改变执行参数。

查询单个任务、按条件列出任务：

```sh
curl -s -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks/42"

# status 精确匹配，title 子串匹配，sort 默认 -created_at
curl -s -H "Authorization: Bearer $GUYU_API_KEY" \
  "$GUYU_URL/api/v1/tasks?status=failed&title=凡人&limit=20&sort=-updated_at"
```

列表是游标分页：把响应里的 `next_cursor` 原样填进下一次请求的 `cursor`，`next_cursor` 为 `null` 就是末页。游标是不透明字符串，不要解析；无效游标返回 400 `invalid_cursor`，丢掉它从首页重来。非法的 `status` 返回 400 `invalid_field`。

最简单的轮询是每隔几秒读一次任务，直到进入终态（`done`、`partial`、`failed`、`cancelled`）：

```sh
while true; do
  status=$(curl -s -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks/42" | jq -r .status)
  echo "status=$status"
  case "$status" in done|partial|failed|cancelled) break ;; esac
  sleep 5
done
```

轮询是兜底方案：两次读取之间经过的中间阶段你看不到，每次读取还要消耗限流额度。能用 WebSocket 或 SSE 就用它们。

### 一项任务处理多集

将区间展开成集号数组，用 `POST /api/v1/tasks` 保存为草稿，再显式开始。`episodes` 是任务目标集号集合的唯一字段，单集和多集都填它。

```sh
curl -i -X POST "$GUYU_URL/api/v1/tasks" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"media_id":"med_01h8xample","season":1,"episodes":[1,2,3]}'
```

草稿和开始响应都只有任务 ID。开始后任务的 `items` 分别记录每集状态与失败原因。客户端可用 `guyu-core` 的 `EpisodeSet` 解析 `1-5`、`1-3,7` 等输入。

`partial` 任务的分集失败原因可通过 `GET /api/v1/tasks/{id}` 查看。

其它任务操作：

```sh
# 取消：done / failed 返回 409 task_finished；已是 cancelled 再取消返回 200（幂等）
curl -s -X POST -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks/42/cancel"

# 重试 failed 或已结束的 partial 任务，仅处理失败集
curl -s -X POST -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks/42/retry"

# 删除：软删除，不存在也返回 204；未结束的任务先取消再删除
curl -s -X DELETE -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks/42"
```

## 3. 候选与确认

任务用 `decider-user-choice` 时，宿主不替用户做选择：它把候选通过事件推给订阅者，接入方展示给用户，用户选定后调 confirm 接口；超时未确认的任务交给 fallback decider。

```sh
# 当前候选，分页结构与任务列表一致
curl -s -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks/42/candidates"

# 确认第二个候选，成功返回 202
curl -s -i -X POST -H "Authorization: Bearer $GUYU_API_KEY" \
  "$GUYU_URL/api/v1/tasks/42/candidates/c2/confirm"
```

confirm 的检查顺序固定，按返回的 `code` 分支：

| 顺序 | `code` | 状态 | 含义 |
| --- | --- | --- | --- |
| 1 | `task_not_found` | 404 | 任务不存在 |
| 2 | `candidate_already_chosen` | 409 | 任务已经有选定候选 |
| 3 | `task_not_deciding` | 409 | 任务未停在 `parked` 等待点选 |
| 4 | `candidate_not_found` | 404 | 候选 id 不存在 |

多个客户端同时确认时先到先得，后到者拿到 `candidate_already_chosen`，即使任务已经推进到后续阶段也是这个码。对用户来说这不是故障：提示「已被别人选走」，再读一次任务状态即可。

## 4. 事件模型

WebSocket、SSE、Webhook 用**同一个** `TaskEvent` JSON，可选字段缺失时省略，不返回 `null`：

```json
{
  "task_id": "42",
  "status": "parked",
  "step": "decider-user-choice",
  "progress": 0,
  "message": "等待选择候选",
  "candidates": [
    {"id": "c1", "title": "凡人修仙传 S01E203 4K", "share_url": "https://pan.quark.cn/s/example0001", "source": "pansou", "size": 1073741824},
    {"id": "c2", "title": "凡人修仙传 第203集", "share_url": "https://pan.quark.cn/s/example0002", "source": "pansou"}
  ],
  "at": 1796630760000
}
```

| 字段 | 说明 |
| --- | --- |
| `task_id` | 任务 id，字符串 |
| `status` | `queued`、`running`、`parked`、`partial`、`done`、`failed`、`cancelled` |
| `step` | 可选，当前步骤的扩展名 |
| `progress` | 进度，0 到 100 的整数 |
| `message` | 可选，当前状态的描述 |
| `candidates` | 可选，在 `parked` 时携带，元素同候选对象 |
| `chosen` | 可选，已选定的候选 id |
| `error` | 可选，`failed` 时的失败原因 |
| `at` | 事件时间，毫秒时间戳 |

## 5. WebSocket 订阅（主）

`GET /api/v1/events`，只认 `Authorization: Bearer`。可选 query 过滤：`task_id`（只看一个任务）、`status`（按调度状态匹配）。空字符串等同于不传；非法 `status` 返回 400 `invalid_field`。

命令行里用 [websocat](https://github.com/vi/websocat) 快速看一眼：

```sh
websocat -H "Authorization: Bearer $GUYU_API_KEY" \
  "ws://127.0.0.1:5266/api/v1/events?status=parked"
```

连接建立后服务端先补发**快照**：每个匹配任务的最新状态，最多取最近更新的 500 条，快照事件的 `at` 是任务的 `updated_at`。之后推增量事件。

下面是一个能自动重连的 Python 客户端（`pip install websockets requests`，`websockets` 需要 14 及以上，旧版本把 `additional_headers` 换成 `extra_headers`）。事件回调里的 HTTP 调用放进线程池，避免阻塞事件循环：

```python
import asyncio
import json
import os

import requests
import websockets

BASE = os.environ.get("GUYU_URL", "http://127.0.0.1:5266")
TOKEN = os.environ["GUYU_API_KEY"]
AUTH = {"Authorization": f"Bearer {TOKEN}"}


def confirm(task_id: str, candidate_id: str) -> None:
    response = requests.post(
        f"{BASE}/api/v1/tasks/{task_id}/candidates/{candidate_id}/confirm",
        headers=AUTH,
        timeout=10,
    )
    if response.status_code == 409:
        print("已被别人选走或任务已离开 parked：", response.json()["error"]["code"])
    else:
        response.raise_for_status()


async def handle(event: dict) -> None:
    print(event["task_id"], event["status"], event["progress"])
    if event["status"] == "parked" and event.get("candidates"):
        await asyncio.to_thread(confirm, event["task_id"], event["candidates"][0]["id"])


async def main() -> None:
    url = BASE.replace("http", "ws", 1) + "/api/v1/events"
    # async for 在连接断开后会自动重连，每次重连服务端都会重新补发快照
    async for connection in websockets.connect(url, additional_headers=AUTH):
        try:
            async for raw in connection:
                await handle(json.loads(raw))
        except websockets.ConnectionClosed:
            continue


asyncio.run(main())
```

这个示例会对每个 `parked` 事件自动选第一个候选，仅用于演示。快照和重连都可能让同一个 `parked` 事件再来一次，真实的接入方要先去重（见[第 12 节](#12-断线重连)）。

心跳：

- 协议层 Ping 帧，服务端回 Pong 帧，多数 WebSocket 库默认就是这样保活的；
- 浏览器类客户端发不了协议层 Ping，可以发文本帧 `{"type":"ping"}`，服务端回 `{"type":"pong"}`；
- 服务端**不主动断开、不做空闲超时**。多久没收到数据算掉线，由客户端自己决定，建议客户端定时发 Ping，连续几次没有 Pong 就主动重连。

握手前的非法升级请求（例如用普通 `curl` 访问）返回 JSON 错误，`code` 为 `invalid_websocket_handshake`，状态码 400 或 426。

## 6. SSE 订阅（备）

`GET /api/v1/events/stream`，鉴权、过滤、快照都和 WebSocket 相同，适合不方便用 WebSocket 的环境。`-N` 关闭 curl 的缓冲：

```sh
curl -N -H "Authorization: Bearer $GUYU_API_KEY" \
  "$GUYU_URL/api/v1/events/stream?task_id=42"
```

每条消息三行，消息之间有空行：

```text
event: task
id: 1
data: {"task_id":"42","status":"running","step":"downloader-openlist","progress":35,"message":"正在下载","at":1796630760000}

:
```

最后一行单独的 `:` 是心跳注释。

- `id` 是**本连接内**递增的序号，从 1 开始，不跨连接。因此**不支持 `Last-Event-ID` 续传**，重连后服务端重新补发快照；
- 每 15 秒一条以 `:` 开头的心跳注释，用来防止中间层因空闲断开连接，客户端忽略它即可，也可以把它当作「连接还活着」的信号；

## 7. Webhook 推送（可选）

Webhook 适合不想维护长连接的接入方：宿主在**阶段变更和终态**时 `POST` 事件 JSON 到你的地址，**不推进度更新**。

目标地址有两个来源，可以同时存在：

- 环境变量 `GUYU_WEBHOOK_URL` + `GUYU_WEBHOOK_SECRET`，二者必须同时配置，只配一个 server 拒绝启动；
- 运行时调接口注册，密钥至少 16 个字符，`url` 必须是 `http` 或 `https`，否则 422 `invalid_field`：

```sh
curl -i -X POST "$GUYU_URL/api/v1/webhooks" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"url":"http://203.0.113.20:9000/hook","secret":"change-me-to-a-random-string"}'
```

返回 201，`Location: /api/v1/webhooks/{webhook_id}`，响应体是 `{"id","url","created_at"}`，**不回显 secret**。注册信息保存在宿主的 SQLite 里，重启不丢。

```sh
curl -s -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/webhooks/<webhook_id>"          # 不存在 404 webhook_not_found
curl -s -X DELETE -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/webhooks/<webhook_id>"  # 不存在也 204
```

> **网络边界**：webhook 的 `url` 由已认证的调用方指定，宿主会向该地址发请求；secret 在宿主这边以明文存放（签名需要它）。部署时不要把 API 暴露给不可信的人，并确认宿主不能借此访问不该访问的内网地址。

### 请求格式

宿主发出的请求长这样：

```text
POST /hook HTTP/1.1
Content-Type: application/json
X-Guyu-Event: task
X-Guyu-Signature: sha256=<64 位小写十六进制>

{"task_id":"42","status":"failed","progress":35,"error":"下载的文件大小与网盘记录不一致","at":1796630880000}
```

`X-Guyu-Signature` 里的十六进制，是以 webhook 密钥为 key、对**请求体原始字节**做 HMAC-SHA256 的结果。验签必须用收到的原始字节，不能先解析 JSON 再重新序列化，否则空格、字段顺序一变签名就对不上。

### 验签：Python

下面是一个只用标准库的接收端，监听 `127.0.0.1:9000`：

```python
import hashlib
import hmac
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

SECRET = os.environ["GUYU_WEBHOOK_SECRET"].encode()


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("Content-Length", "0")))

        expected = "sha256=" + hmac.new(SECRET, body, hashlib.sha256).hexdigest()
        received = self.headers.get("X-Guyu-Signature", "")
        if not hmac.compare_digest(expected, received):
            self.send_response(401)
            self.end_headers()
            return

        event = json.loads(body)
        print(event["task_id"], event["status"])

        self.send_response(204)
        self.end_headers()


HTTPServer(("127.0.0.1", 9000), Handler).serve_forever()
```

用 `hmac.compare_digest` 而不是 `==`，避免时序侧信道。

### 验签：curl + openssl

没有现成接收端时，用 openssl 算出签名，手动打一发：

```sh
export GUYU_WEBHOOK_SECRET=change-me-to-a-random-string
printf '%s' '{"task_id":"42","status":"done","progress":100,"at":1796630940000}' > body.json

signature=$(openssl dgst -sha256 -hmac "$GUYU_WEBHOOK_SECRET" -r body.json | cut -d' ' -f1)

curl -i -X POST http://127.0.0.1:9000/hook \
  -H "Content-Type: application/json" \
  -H "X-Guyu-Event: task" \
  -H "X-Guyu-Signature: sha256=$signature" \
  --data-binary @body.json
```

注意用 `--data-binary` 且文件末尾不带换行，保证发出去的字节就是签名时的字节。

### 响应与重试

- 返回任意 2xx 视为成功，**请尽快返回**，耗时的处理放到后台；
- 失败（非 2xx、超时、连不上）按 1 秒、5 秒、30 秒退避，最多重试 3 次；仍失败只在宿主日志里记一条 `warn`，不影响任务本身；
- 因为有重试，同一事件可能收到多次，处理要幂等。`(task_id, status, at)` 可以当作去重键。

## 8. 背压与节流

宿主对每个事件订阅连接做两件事，接入方要知道它们的后果：

- **节流**：同一任务在同一阶段内的进度更新，最多每 250 毫秒推一次，取最新值。阶段变更立即推送。所以不要期望收到每一个 `progress` 值。
- **背压**：每个连接有 256 条的有界队列。队列满了丢弃最旧的**进度事件**（同阶段内的 `progress` / `message` 更新）；阶段变更和终态事件（`done`、`partial`、`failed`、`cancelled`）**不丢**，也不会因为客户端慢而断开连接。

对接入方的含义：

- 进度只用来显示，不要拿它做逻辑；真正依赖的是阶段变更和终态；
- 慢客户端不会被踢，但会丢进度。在事件回调里不要做耗时或阻塞的事，把处理交给队列或线程池；
- 不需要进度的接入方，可以用 `status` 过滤，或者改用 Webhook，天然只收阶段变更和终态。

## 9. 浏览器与反向代理

把页面和 `/api/v1/` 放在同一源下，浏览器可用 `fetch` 发送 `Authorization` 请求头。反向代理转发原请求头，订阅 SSE 时关闭响应缓冲，并让读超时长于心跳间隔。浏览器内置的 `WebSocket` 和 `EventSource` 无法添加鉴权请求头，浏览器客户端可通过 `fetch` 订阅 `/api/v1/events/stream`。 [浏览器控制台部署](/docs/console/#浏览器版)

## 10. 幂等

| 操作 | 重复调用的结果 |
| --- | --- |
| `POST /tasks`、`POST /tasks/batch-*` 带 `Idempotency-Key` | 24 小时内同键同请求体返回首次结果，并带 `Idempotent-Replayed: true` |
| 同一个 `Idempotency-Key` 换了请求体 | 409 `idempotency_key_reused` |
| 失败的请求（4xx / 5xx） | **不缓存**，原样重试会重新执行 |
| `POST /tasks/{id}/cancel` | 已是 `cancelled` 再取消返回 200 |
| `DELETE /tasks/{id}`、`DELETE /webhooks/{id}` | 不存在也 204 |
| `POST .../confirm` | 先到先得，后到者 409 `candidate_already_chosen` |

`Idempotency-Key` 最长 255 个字符，建议每次「用户意图」生成一个 UUID。创建任务时超时没拿到响应，用**同一个 key** 重发，不会重复建任务：

```sh
curl -i -X POST "$GUYU_URL/api/v1/tasks" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: 6f1c1d0e-8b43-4c3e-9a57-0d2b1c3e4f50" \
  -d '{"media_id":"med_01h8xample","season":1,"episodes":[203]}'
# 第二次：HTTP/1.1 201 Created，idempotent-replayed: true
```

## 11. 错误处理

按 `error.code` 分支，不要解析 `message`。同一个状态码下可能有多个 `code`，先看状态码定大类，再看 `code`。报问题时带上 `error.trace_id`（或响应头 `X-Request-Id`），能直接对上服务端日志：

| `code` | 状态 | 怎么处理 |
| --- | --- | --- |
| `unauthorized` | 401 | Key 缺失或错误，检查 `GUYU_API_KEY`，不要重试 |
| `too_many_requests` | 429 | 等 `Retry-After` 秒后重试 |
| `invalid_json` / `invalid_field` / `missing_field` | 400 / 422 | 请求本身有问题，修正后再发，不要重试 |
| `invalid_cursor` | 400 | 丢掉游标，从首页重新翻页 |
| `episode_out_of_range` | 422 | `episodes` 里的集号必须在 0 到 9999 |
| `episode_required` | 422 | `series` 没有指定集号，且没有安装 metadata 扩展，无法补全 |
| `episode_exists` | 409 | 指定集号的剧集任务，该集已在媒体库；带 `"force": true` 可强制重新下载替换 |
| `media_not_found` | 404 | 媒体不在片库里（或数据源里没有这部作品）。先搜索并 `POST /api/v1/media` 加入 |
| `payload_too_large` | 413 | 请求体超过 1 MiB，拆分请求 |
| `task_not_found` / `candidate_not_found` / `webhook_not_found` | 404 | 资源不存在，不要重试 |
| `task_finished` / `task_not_failed` / `task_not_deciding` | 409 | 任务状态不允许，读一次任务最新状态再决定 |
| `task_running` | 409 | 只出现在 `batch-update` 的单条结果里：任务正在运行，等它结束再改 |
| `candidate_already_chosen` | 409 | 已被选走，不是故障 |
| `idempotency_key_reused` | 409 | 同一个 key 用了不同请求体，换新 key |
| `route_not_found` / `method_not_allowed` | 404 / 405 | 路径或方法写错，看 `Allow` 头 |
| `internal_error` / `upstream_unavailable` | 500 / 502 / 503 | 退避后重试；重试 `POST` 时务必带同一个 `Idempotency-Key` |

### 429 与 Retry-After

超限时响应带 `Retry-After`（秒）：

```sh
curl -i -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks"
# HTTP/1.1 429 Too Many Requests
# retry-after: 12
# {"error":{"code":"too_many_requests","message":"..."}}
```

批量接口里被限流的是**那一条**：外层仍是 200，该条 `status` 为 429，`error.details.retry_after` 给出秒数，其它条不受影响。只重发这些 429 的条目，不要整批重发。

```json
{"index": 2, "status": 429, "error": {"code": "too_many_requests", "message": "请求过于频繁", "details": {"retry_after": 12}}}
```

一个统一处理 429 和 5xx 的 Python 封装：

```python
import os
import time

import requests

BASE = os.environ.get("GUYU_URL", "http://127.0.0.1:5266")
AUTH = {"Authorization": f"Bearer {os.environ['GUYU_API_KEY']}"}


def call(method: str, path: str, **kwargs) -> requests.Response:
    headers = {**AUTH, **kwargs.pop("headers", {})}

    for attempt in range(5):
        response = requests.request(method, BASE + path, headers=headers, timeout=10, **kwargs)
        if response.status_code == 429:
            time.sleep(int(response.headers.get("Retry-After", "1")))
        elif response.status_code in (500, 502, 503):
            time.sleep(min(2**attempt, 30))
        else:
            return response
    raise RuntimeError(f"{method} {path} 重试 5 次仍失败")
```

这个封装对非幂等的 `POST` 重试 5xx 是不安全的，除非你在 `headers` 里带上 `Idempotency-Key`。

## 12. 断线重连

WebSocket 和 SSE 都**没有续传**。每次（重新）连接，服务端都先补发一轮快照，也就是每个匹配任务的最新状态，再推增量。对客户端有三条要求：

1. **容忍重复事件**。快照里的事件你可能已经处理过。用任务的 `(task_id, status)` 加 `at` 做去重，或者让处理本身幂等，例如「把任务状态更新为 X」天然幂等，「发一条通知消息」则需要先查是否已发过。
2. **不要假设没有遗漏**。断线期间的中间阶段不会回放，快照只给最新状态。需要完整的阶段历史时，自己在收到每个事件时落盘。
3. **退避重连**。断开后从 1 秒起指数退避，上限 30 秒左右，并加随机抖动，避免宿主重启时所有客户端同时涌回来。

重连的快照上限是最近更新的 500 条任务。长期未更新的任务不在其中，如果接入方需要全量对账，先用 `GET /api/v1/tasks` 分页读一遍。

## 13. 配置接口

用 `GET /api/v1/config` 和 `PATCH /api/v1/config` 管理宿主设置与官方扩展的兼容配置。GET 响应可能包含凭据，应按敏感数据处理。逐扩展配置优先于同名兼容值。

```sh
# stored 是 SQLite 保存值，env_overrides 是环境变量值，defaults 是内置默认值
curl -s -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/config"

# 改：局部更新，写空值删除对应条目
curl -s -X PATCH -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"values":{"GUYU_COMPLETE_LIMIT":20}}' \
  "$GUYU_URL/api/v1/config"
```

约定：

- 保存前服务端做整体校验（越界的 `GUYU_COMPLETE_LIMIT`、不成对的 webhook 等直接 422 `invalid_config`）；
- 未知键返回 422 `unknown_config_key`；`values` 为空返回 400；
- 保存即刷新生效配置和扩展调用的兼容配置来源。若生效的 API Key 发生变化，后续请求须使用新 Key。
- 生效优先级依次为进程环境变量、SQLite 保存值、`.env`、内置默认值。

### 逐扩展配置和批准

通过 `GET /api/v1/extensions` 分页列出已加载的扩展。扩展详情 `/api/v1/extensions/{extension_id}` 返回配置声明和当前可批准范围。用 `/config-status` 查询生效值与秘密字段的设置状态，再用 `PATCH` 更新 `/config`。`GET` 与 `PUT` 可读取或整体替换 `/grants`，配置 URL 后仍需明确批准对应主机。 [配置与批准流程](/docs/configuration/#配置并批准扩展)

从 `GET /api/v1/store-extensions` 浏览商店目录，在 `/api/v1/store-extensions/{extension_id}` 查看版本与兼容性。向 `/api/v1/store-extensions/{extension_id}/install` 提交 `{"version":"<目录中的版本>"}`。宿主校验、写入并在内存中激活指定版本，成功返回 201 和 `InstallResult`（含 `instance_id`、`revision`），扩展当场生效，不需要重启；失败时回滚并返回 409、422 或 500。之后配置并批准能力即可。 [API 参考](/api/)

### 连通性测试

保存前想确认凭据对不对，用 `POST /api/v1/config/test`（测试请求由宿主代发，浏览器直连外部服务会被 CORS 拦住）：

```sh
curl -s -X POST -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"service":"jellyfin","values":{"JELLYFIN_URL":"http://192.0.2.10:8096","JELLYFIN_API_KEY":"<Key>"}}' \
  "$GUYU_URL/api/v1/config/test"
# {"ok":true,"message":"Jellyfin 连接成功（10.10.0）（12ms）","suggestions":{"JELLYFIN_MEDIA_ROOT":"/media"}}
```

- 支持 `pansou` / `openlist` / `tmdb` / `jellyfin` / `quark`；未知服务在请求体解析时被拒绝（400 `invalid_field`），必填键缺失 422 `invalid_field`；
- `values` 是表单当前值、**不落库**，缺的键回退到生效配置；
- 结果永远以 200 返回，`ok` / `message` 表达成败；Jellyfin 测试附带的 `suggestions` 是媒体根的回填建议。

## 14. 自检清单

- [ ] `curl $GUYU_URL/healthz` 返回 `{"status":"ok"}`
- [ ] 不带 Key 的请求返回 401，带 Key 的返回 200
- [ ] `GET /api/v1/media/search?query=...` 能搜到作品，`POST /api/v1/media` 首次 201、重复调用 200
- [ ] 创建任务返回 201，同一个 `Idempotency-Key` 重发返回 `Idempotent-Replayed: true`
- [ ] WebSocket 连上后先收到快照，再收到增量
- [ ] 手动断开网络再恢复，客户端自动重连，并且重复事件没有造成重复处理
- [ ] 用 Webhook 的话：篡改请求体一个字节，验签应当失败
