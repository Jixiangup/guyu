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
       → Downloading → Organizing → Publishing → Notifying → Done / Failed / Cancelled
```

## 第一步：确认卡在哪

流水线跑在 server 进程里，日志也在那边。开两个终端：

```sh
RUST_LOG=guyu=debug cargo run                              # 终端 1：server
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203          # 终端 2：提交并跟到终态
```

CLI 只打印阶段、进度和 server 给的 `message`；每一步的细节在 server 的日志里。

日志里每条都带模块名和阶段。阶段对应的责任方：

| 阶段 | 失败时先看 |
| --- | --- |
| `Searching` | PanSou 能不能登、搜不搜得到；`curl` 一下 `/api/health` |
| `Validating` | 候选链接本身是否失效；PanSou 的 `/api/check/links` 返回 `state` |
| `Deciding` | 选的是哪个 decider；`--strategy auto` 是否真的传进去了 |
| `Transferring` | 夸克 Cookie 过期没、中转目录还在不在 |
| `Downloading` | OpenList Token、挂载路径 `OPENLIST_ROOT`、文件大小是否一致 |
| `Organizing` | 文件名能不能识别出集号、磁盘空间、目标是否已存在 |
| `Publishing` | `PUBLISH_OPENLIST_ROOT` 是否对应 OpenList 里可写的 Local 存储、OpenList 令牌权限、目标机器磁盘空间 |
| `Notifying` | Jellyfin 地址、API Key、`JELLYFIN_MEDIA_ROOT` 路径映射 |

状态存在 `STATE_DIR/guyu.db`，`Failed` 的任务带着最后一次失败原因，可以据此判断要不要重跑、从哪个阶段重跑。

拿最近几条任务的状态：

```sh
sqlite3 state/guyu.db \
  "select id, stage, progress, message, error from tasks order by id desc limit 5;"
```

`stage` 是当前/最后停留的阶段，`error` 是失败原因。查完就退出，别顺手 `delete`——断点恢复（M3）要用这张表。

server 在跑的时候也可以直接问 HTTP 接口，字段和上面一致（需要 `GUYU_API_KEY`）：

```sh
curl -s -H "Authorization: Bearer $GUYU_API_KEY" \
  "http://127.0.0.1:5266/api/v1/tasks?stage=failed&limit=5"
```

## 常见问题

### `doctor` 报告 0 个插件

`dist/extensions/` 是空的。先跑 `./scripts/build-extensions.sh`。如果脚本报 `wasm-tools: command not found`，`cargo install wasm-tools`；如果报 target 不存在，`rustup target add wasm32-unknown-unknown`。

### 插件加载报 `get-environment has the wrong type`

用 `cargo-component` 打包了插件。插件必须以 `wasm32-unknown-unknown` 编译后走 `wasm-tools component new`，仓库里的 `scripts/build-extensions.sh` 已经是正确姿势，不要换成别的打包方式。

### 转存一直失败

九成是 `QUARK_COOKIE` 过期。重新登录夸克网页版取 Cookie，在设置页 `/settings`（或 `.env`）里换掉，重启 server 后重跑。Cookie 是短命的凭据，不要指望它长期有效。

### 下载的文件大小对不上

宿主会在整理前核对大小，不一致直接判失败。常见原因是网盘侧文件还在转码、或者 OpenList 挂载路径指向了错误目录。确认 `OPENLIST_ROOT` 指向的确实是中转目录的挂载点。

### Jellyfin 扫不到刚入库的文件

按顺序核对：

1. 文件真的写进 `MEDIA_ROOT` 了吗（宿主机上看 `/data/media/jellyfin/tv/<剧名>/Season 01/`）；
2. Jellyfin 容器里 `/media` 挂的是不是同一个目录；
3. `JELLYFIN_MEDIA_ROOT` 写的是 **Jellyfin 视角**的路径，不是宿主机的路径；
4. 手动在 Jellyfin 里触发一次「扫描媒体库」，如果手动能扫到，说明是通知环节的问题，不是文件问题。

### HTTP 接入：请求返回 401

缺少 `Authorization` 头、Key 不对，都会得到 `unauthorized`。

1. 请求头写成 `Authorization: Bearer <key>`，不是 `Key xxx`，也不能放进 query 参数；
2. 客户端的 Key 和 server 的生效 Key 完全一致（环境变量、设置页保存值或默认 `guyu`），注意首尾空格和换行；
3. 在设置页修改 `GUYU_API_KEY` 后要重启 server，旧进程仍在用旧值；
4. 浏览器场景（设置页）用登录后的会话 Cookie，不经 `Authorization` 头；
5. 经过反向代理时，确认代理确实把 `Authorization` 头转发过来了。

`GET /healthz` 不需要认证，可以用它先确认服务本身是通的：

```sh
curl -i http://127.0.0.1:5266/healthz
```

### server 启动就退出

server 会在启动时校验配置，下面几种情况会直接拒绝启动，错误信息里有具体原因：

- `GUYU_WEBHOOK_URL` 和 `GUYU_WEBHOOK_SECRET` 只配了其中一个，二者必须成对；
- `GUYU_COMPLETE_LIMIT` 越界（环境变量或设置页保存值同样校验）；
- `GUYU_LISTEN_ADDR` 格式不对，或端口已被占用。

`guyu doctor` 会在 `listen addr`、`api key` 两行提示当前配置，先跑它。

### 连不上 WebSocket 或 SSE

按顺序排查：

1. `curl http://<地址>/healthz` 能通吗？不通是网络、监听地址或防火墙问题。默认只监听 `127.0.0.1`，别的机器连不上，需要把 `GUYU_LISTEN_ADDR` 改成对应网卡地址；
2. 返回 401：同上，WebSocket 也只认 `Authorization: Bearer`；
3. 返回 400 或 426，`code` 为 `invalid_websocket_handshake`：请求不是合法的 WebSocket 升级，常见于用 `curl` 直接访问，或反向代理没有转发 `Upgrade` / `Connection` 头；
4. 浏览器里连不上：浏览器的 `WebSocket` 和 `EventSource` 不能设请求头，也没有启用 CORS，需要自建反向代理注入 `Authorization`，见[接入方开发指南](/docs/integration/#9-浏览器与反向代理)；
5. SSE 连上了但迟迟收不到数据：中间层在缓冲响应，反向代理要关闭缓冲（nginx 的 `proxy_buffering off`）。服务端每 15 秒会发一条心跳注释，持续看到它说明连接是通的。

宿主**不做空闲超时，也不会主动断开**连接。连着但长时间没有数据，是客户端要判断的事：定时发 Ping，连续没有 Pong 就重连。

### 事件重复，或者看不到每一次进度变化

这是预期行为，不是故障：

- 每次（重新）连接，服务端都先补发一轮快照，所以重连后会收到已经处理过的事件，客户端要去重；
- 同一任务同一阶段内的进度更新最多每 250 毫秒推一次，慢客户端还可能被丢弃最旧的进度事件。阶段变更和终态事件不会丢。

### Webhook 没收到

1. 目标是否真的配置了：`GUYU_WEBHOOK_URL` 与 `GUYU_WEBHOOK_SECRET` 成对设置，或者运行时用 `GET /api/v1/webhooks/<webhook_id>` 确认注册存在（不存在返回 404 `webhook_not_found`）；
2. Webhook 只在**阶段变更和终态**时推送，不推进度更新。任务停在同一阶段里慢慢走，是不会有请求的；
3. 宿主能不能连到你的接收端：`url` 是宿主发起的请求，要从宿主所在的机器（或容器）可达，容器里的 `127.0.0.1` 不是宿主机；
4. 接收端是否在合理时间内返回了 2xx。非 2xx 或超时视为失败，宿主按 1 秒、5 秒、30 秒退避重试 3 次，之后放弃，只在日志里记一条 `warn`：

   ```sh
   RUST_LOG=guyu=warn cargo run
   ```

5. 接收端验签是否失败并返回了 401。验签要对**请求体原始字节**算 HMAC-SHA256，不能解析后再序列化，方法见[接入方开发指南](/docs/integration/#7-webhook-推送可选)。

### 收到 429

每个 token 固定窗口 60 秒 600 次，批量接口每个元素单独计一次。响应里的 `Retry-After` 是建议等待的秒数；批量里被限流的元素是该条 429，秒数在 `error.details.retry_after`。

调用过密时先看是不是在用轮询：改成订阅 WebSocket 或 SSE 事件，连接建立后推送的事件不再占用请求额度。

### 其它 HTTP 错误

| 现象 | 原因 |
| --- | --- |
| 404 `route_not_found` | 路径写错，注意前缀是 `/api/v1` |
| 405 `method_not_allowed` | 路径对但方法不对，看响应的 `Allow` 头 |
| 413 `payload_too_large` | 请求体超过 1 MiB |
| 409 `candidate_already_chosen` | 候选已被别的客户端选走，先到先得 |
| 409 `task_not_deciding` | 任务不在 `deciding` 阶段，不能确认候选 |

### 找不到 `ANIME_TITLES` 对应的目录

动画按 `tv/<剧名>/Season 01/` 归档，电影按 `movies/<片名>/` 归档，文件名形如 `凡人修仙传 S01E203.mkv`。集号识别支持 `S01E203`、`EP203`、`第203集`、`203.mkv` 等写法，识别不出来会直接判失败并说明是哪个文件——把文件名改成能识别的形式重试。

## 日志

宿主统一用 `tracing`，级别由 `RUST_LOG` 控制，默认 `guyu=info`。默认级别下每个请求一行访问日志，任务每次阶段变更一行。每行开头是服务器本地时间（三位毫秒）、级别和打日志的模块：

```text
2026-12-08 20:12:03.123  INFO guyu_host::http: 请求完成 trace_id=b00bfbe11216eb11 method=POST path=/api/v1/tasks status=201 elapsed_ms=10
2026-12-08 20:12:03.124  INFO request{trace_id=b00bfbe11216eb11 method=POST path=/api/v1/tasks}: guyu_host::http::tasks: 任务已创建 task_id=1
2026-12-08 20:12:05.480  INFO guyu_host::engine: 任务阶段变更 task_id=1 stage=searching progress=10 message=正在搜索
```

时间取进程所在机器的时区，不做 UTC 换算；容器里跑就设 `TZ=Asia/Shanghai`（没有可用时区时会退回 UTC）。日志写 stderr，stdout 只留给 `doctor`、任务视图这类命令结果，所以 `RUST_LOG=guyu=debug guyu-cli doctor 2>/dev/null` 仍然只有干净的结果输出。`RUST_LOG` 写错时会在第一行提示并按 `guyu=info` 启动。

两套定位方式：

- **用户报了 `trace_id`**（错误体里的 `trace_id` 或响应头 `X-Request-Id`）：`grep b00bfbe11216eb11`。能查到那次请求的 method / path / 状态码 / 耗时，以及它创建的任务 id。
- **任务卡住或失败**：`grep 'task_id=42'`（或旧日志里的 `任务 42`），看它走到哪个阶段、最后一条 `message` 是什么。

请求日志里带 `trace_id` 是因为每个请求跑在名为 `request` 的 span 里，handler 打的日志会自动继承它；流水线在 worker 线程里跑，用 `task_id` 串联。`/healthz` 只在 `debug` 级别记录，避免探针刷屏。

要更细的日志：

```sh
RUST_LOG=guyu=debug cargo run   # 健康检查、webhook 投递、索引轮询等细节
RUST_LOG=guyu=trace cargo run   # 再加上扩展调用的细节
```

`guyu-cli` 是独立进程，`RUST_LOG` 只影响它自己打印的少量信息；要看流水线，就在 server 那个终端上调级别。

插件里的 `log.info` / `log.error` 会带着插件名混在同一路日志里，一眼能看出是谁打的。

排查时**不要把 `.env` 的内容贴进日志、截图或 issue**。要给线索的话，说清楚是哪个变量没配、报的什么错，就够了。

## 报告问题

带上：阶段名、完整错误信息（脱敏后）、错误体里的 `trace_id`（或响应头 `X-Request-Id`）、`doctor` 的输出、你的部署方式（本地 / 容器）。`trace_id` 与服务端日志里的值相同，能直接定位到那一次请求。
