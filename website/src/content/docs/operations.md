---
title: 运行与排障
description: 任务卡住、转存失败、扫不到文件时，按这个顺序查。
group: 使用
groupOrder: 2
order: 2
updated: 2026.12.15
---

用任务的 `status`、`step` 和每集记录定位故障，再查看宿主日志。

## 第一步：确认卡在哪

流水线跑在 server 进程里，日志也在那边。开两个终端：

```sh
RUST_LOG=guyu=debug cargo run                              # 终端 1：server
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203          # 终端 2：提交并跟到终态
```

CLI 显示任务状态、进度和宿主给出的消息。细节见宿主日志。

按失败步骤检查对应服务。

| 步骤 | 失败时先看 |
| --- | --- |
| 搜索 | PanSou 能不能登、搜不搜得到；`curl` 一下 `/api/health` |
| 校验 | 候选链接本身是否失效；PanSou 的 `/api/check/links` 返回 `state` |
| 决策 | 选的是哪个 decider；`--strategy auto` 是否真的传进去了 |
| 转存 | 扩展授权状态、中转目录还在不在 |
| 下载 | OpenList Token、挂载路径 `OPENLIST_ROOT`、文件大小是否一致 |
| 整理 | 文件名能不能识别出集号、磁盘空间、目标是否已存在 |
| 发布 | `PUBLISH_OPENLIST_ROOT` 是否对应 OpenList 里可写的 Local 存储、OpenList 令牌权限、目标机器磁盘空间 |
| 通知 | Jellyfin 地址、API Key、`JELLYFIN_MEDIA_ROOT` 路径映射 |

可先查询失败任务。对 `partial` 任务，检查 `items` 中失败集的错误，再决定是否重试。

```sh
curl -s -H "Authorization: Bearer $GUYU_API_KEY" \
  "http://127.0.0.1:5266/api/v1/tasks?status=failed&limit=5"
```

## 常见问题

### 补全任务说「已是最新」，但 Jellyfin 里缺集或某集明显偏小

本机 `MEDIA_ROOT` 里的副本和 Jellyfin 的媒体库是两份数据。清理开关关闭时，补全任务发现本机文件齐全，会把它们重新走一遍发布与索引，能核对远端大小、补齐缺失或没传完的集。发布步骤结束前如果进程被打断（关掉控制台、宿主重启、上传连接断开），远端可能只传了一半或最后一集没传，而本机副本是完整的；再提交一次同一个补全任务，或对失败的任务点重试即可。

开启 `GUYU_CLEANUP_PUBLISHED_LOCAL` 后，成功任务的本机副本会被清理，「有没有这一集」改为按本机现存文件与任务发布记录合并判断。发布记录只是历史成功记录，不核对远端当前是否还在，所以此时再提交补全可能直接返回「已是最新」而不检查远端。要恢复远端被手工删除或损坏的文件，请显式指定集号并带 `force` 重新点播；如果想继续用补全任务核对远端，就不要开启这个清理开关，并确保本机副本还在。

### `doctor` 报告 0 个扩展

`dist/extensions/` 是空的。先跑 `./scripts/build-extensions.sh`。如果脚本报 `wasm-tools: command not found`，`cargo install wasm-tools`；如果报 target 不存在，`rustup target add wasm32-unknown-unknown`。

### 扩展加载报 `get-environment has the wrong type`

用 `cargo-component` 打包了扩展。扩展必须以 `wasm32-unknown-unknown` 编译后走 `wasm-tools component new`，仓库里的 `scripts/build-extensions.sh` 已经是正确姿势，不要换成别的打包方式。

### 扩展能力未获批准

从 `GET /api/v1/extensions/{extension_id}/grants` 检查出错扩展的批准。更换配置 URL 后，先读扩展声明查看有效范围，再提交新的批准。下载和上传还需要相应的暂存能力。[配置与批准步骤](/docs/configuration/#配置并批准扩展)

### 扩展发布或激活失败

本地发布、商店安装和 `extension reload` 走同一套预检。失败时按状态区分处理，磁盘和内存的实际情况以宿主返回为准。

**预检失败（磁盘没有变化，旧版本继续可用）**：`extension publish` 会打印错误码，按码处理：

| 错误码 | 含义 | 处理 |
| --- | --- | --- |
| `extension_contract_changed` | 同名替换改了 `kind`、`input`、`output`、`produces` 或 `accepts` | 用新的扩展名，更新方案后再替换 |
| `incompatible_abi` | 扩展 ABI 与宿主不一致（当前 `guyu:abi@0.1.0`、`wasmtime` 51） | 对齐版本重新构建，见[扩展开发](/docs/extensions/#本地开发热更新) |
| `invalid_package` | WASM 不是可实例化的组件 | 用 `wasm-tools validate --features all` 检查，确认没有用 `cargo-component` 打包 |
| `duplicate_extension` / `default_conflict` | 扩展名或默认扩展与现有目录冲突 | 修改声明，或清理安装目录里的旧包后重试 |
| `incompatible_config` | 已保存配置与新的 `config` 声明不兼容 | 报错会列出键与原因；按提示修正配置后重试，保存值不会被清空 |
| `incompatible_grant` | 已保存的批准与新的 `capabilities` 声明不兼容 | 按新声明重新批准；审批范围不会被悄悄扩大 |
| `incompatible_profile` | 已保存方案与该扩展的新声明不兼容 | 报错会指出方案名，先更新该方案 |
| `extension_catalog_changed` | 请求携带的目录版本（`instance_id` 与 `revision`）已过期，或发布临界区复核时发现版本变化 | 重新读取 `GET /api/v1/extensions`，同时记录 `instance_id` 与 `revision`，用新版本重试 |

**发布或安装失败**：本地发布和商店安装都只在磁盘写入与内存激活都成功时返回成功；任一步失败都会回滚到上一版并返回 409、422 或 500，不会留下「已落盘但未激活」的中间态。按错误码修复后重新发布或重新安装即可；重启宿主不会加载一个失败包，因为失败包已经被回滚掉。只有需要拾取安装目录里的外部变化（例如手工放包、构建产物）时才执行重新加载：

```sh
cargo run -p guyu-cli -- extension reload
```

没有可激活的变化时输出「没有需要激活的变化」，`extensions` 为空、目录修订号不变。等价的 HTTP 请求是 `POST /api/v1/extensions/reload`，可带 `x-guyu-catalog-instance` 与 `x-guyu-catalog-revision` 请求头复核目录版本。

**崩溃恢复与回滚备份**：发布过程把完整包写到 `<EXTENSIONS_DIR>/.guyu-install-staging/`，先写 `activate-<name>.json` 日志，再把旧目录移到暂存区的 `previous-...`，然后原子替换到位。宿主启动时按日志恢复未完成的发布：新包已经到位的保留新包并清理备份；没到位但有旧版本备份的回滚到旧版本；首次安装没有备份的清理半成品。如果暂存区里残留 `previous-<name>-...` 目录，说明上次发布被打断，可先保留作回滚，确认新版本可用后再手动删除。

**核对磁盘与内存**：

```sh
curl --fail-with-body -sS http://127.0.0.1:5266/api/v1/extensions \
  -H "Authorization: Bearer $GUYU_API_KEY"
```

响应里的 `instance_id` 与 `revision` 是内存中已激活的目录版本；`instance_id` 每次宿主启动都会变化，`revision` 只在同一实例内递增，不能跨重启比较。每个安装目录里的 `.guyu-package.json` 记录 `name`、`version`、`content_hash` 和来源，`.guyu-published` 是构建脚本写下的最近发布标记（内容为 `manifest_sha256` 与 `wasm_sha256`）。三者对不上说明磁盘与内存不一致，执行一次 `extension reload` 让宿主重新扫描。

**开发者监听开关**：`GUYU_DEV_WATCH=1` 只在宿主启动时读取，运行中修改要重启宿主才生效；默认关闭，生产环境不要打开。它只轮询 `dist/extensions/<name>/.guyu-published`，删除标记或目录**不等于卸载**扩展；监听失败只记 `warn`，修复后重新构建一次即可。开发流程见[扩展开发](/docs/extensions/#本地开发热更新)。

### 转存一直失败

九成是授权失效。打开扩展页面点「查看授权状态」：显示已授权时先重试失败集，扩展会自动轮换 access token；提示未授权时点「开始授权」→「完成授权」。不要复制 Cookie，也不要把 token 写进配置。

### 下载的文件大小对不上

宿主会在整理前核对大小，不一致直接判失败。常见原因是网盘侧文件还在转码、或者 OpenList 挂载路径指向了错误目录。确认 `OPENLIST_ROOT` 指向的确实是中转目录的挂载点。

### OpenList 下载返回 3xx

宿主在扩展出站请求中禁用了自动重定向，避免跳转越过已批准范围。如果 OpenList 的下载地址返回 3xx，在对应的存储挂载中启用 Web 代理，让 OpenList 直接返回文件内容。

### Jellyfin 扫不到刚入库的文件

按顺序核对：

1. 检查文件是否写入 `MEDIA_ROOT` 对应的目录。剧集默认位于 `MEDIA_ROOT/tv/<剧名>/Season NN/`（NN 是任务的 `season`，缺省 01），电影位于 `MEDIA_ROOT/movies/<片名>/`。
2. Jellyfin 容器里 `/media` 挂的是不是同一个目录；
3. `JELLYFIN_MEDIA_ROOT` 写的是 **Jellyfin 视角**的路径，不是宿主机的路径；
4. 手动在 Jellyfin 里触发一次「扫描媒体库」，如果手动能扫到，说明是通知环节的问题，不是文件问题。

### HTTP 接入：请求返回 401

缺少 `Authorization` 头、Key 不对，都会得到 `unauthorized`。

1. 请求头写成 `Authorization: Bearer <key>`，不是 `Key xxx`，也不能放进 query 参数；
2. 确认客户端的 Key 与宿主生效值一致。优先级依次是进程环境变量、SQLite 保存值、`.env`、默认值。
3. 用宿主配置 API 修改生效的 API Key 后，客户端需要换用新 Key。
4. 经过反向代理时，确认代理转发了客户端提供的 `Authorization` 头。

`GET /healthz` 不需要认证，可以用它先确认服务本身是通的：

```sh
curl -i http://127.0.0.1:5266/healthz
```

### server 启动就退出

server 会在启动时校验配置，下面几种情况会直接拒绝启动，错误信息里有具体原因：

- `GUYU_WEBHOOK_URL` 和 `GUYU_WEBHOOK_SECRET` 只配了其中一个，二者必须成对；
- `GUYU_COMPLETE_LIMIT` 越界（环境变量和 SQLite 保存值都会校验）；
- `GUYU_LISTEN_ADDR` 格式不对，或端口已被占用。

`guyu doctor` 会在 `listen addr`、`api key` 两行提示当前配置，先跑它。

### 连不上 WebSocket 或 SSE

按顺序排查：

1. `curl http://<地址>/healthz` 能通吗？不通是网络、监听地址或防火墙问题。默认只监听 `127.0.0.1`，别的机器连不上，需要把 `GUYU_LISTEN_ADDR` 改成对应网卡地址；
2. 返回 401：同上，WebSocket 也只认 `Authorization: Bearer`；
3. 返回 400 或 426，`code` 为 `invalid_websocket_handshake`：请求不是合法的 WebSocket 升级，常见于用 `curl` 直接访问，或反向代理没有转发 `Upgrade` / `Connection` 头；
4. 浏览器端使用同源代理，并用带 `Authorization` 的 `fetch` 读取 SSE 响应。 [浏览器接入](/docs/integration/#9-浏览器与反向代理)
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
| 409 `task_not_deciding` | 任务未停在 `parked` 等待点选 |

### 升级后旧任务、旧片库不见了

这一版新增了独立的媒体表，并把任务请求从「作品类型 + 集号」改成了「媒体主键 + 季 + 集号」。持久化格式不向后兼容，**不提供旧状态库迁移**：如果启动或列任务时报「请求数据无法按当前契约解析」之类的错误，说明 `state/guyu.db` 还是旧格式。

处理：停掉宿主，把 `state/` 整个备份下来，删除 `state/guyu.db` 后重新启动，让宿主按新格式建库。旧任务与片库记录不会自动带过来，需要重新搜索并加入媒体库、再重新提交点播。这是 pre-1.0 允许的破坏性变更；旧库先留着，确认新库可用后再决定是否删除备份。

### 入库目录或文件名和预期不一致

`series` 按 `tv/<剧名>/Season NN/<剧名> SNNE<集号两位以上>.<扩展名>` 归档，电影按 `movies/<片名>/<原文件名>` 归档，例如 `tv/凡人修仙传/Season 02/凡人修仙传 S02E03.mkv`。动画、综艺不是结构类型：它们同样是 `series`，只是 `categories` 里带 `animation` / `variety`，网盘中转目录会归到 `动画` / `综艺`，媒体库里仍放在 `tv/` 下。

集号识别支持 `S01E203`、`EP203`、`第203集`、`203.mkv` 等写法，识别不出来会直接判失败并说明是哪个文件——把文件名改成能识别的形式重试。文件名里写了季时，季号必须与任务的 `season` 一致，否则会被拒绝（`文件属于第 X 季，不是目标第 N 季`）。

## 日志

宿主统一用 `tracing`，级别由 `RUST_LOG` 控制，默认 `guyu=info`。默认级别下每个请求一行访问日志，任务每次阶段变更一行。每行开头是服务器本地时间（三位毫秒）、级别和打日志的模块：

```text
2026-12-08 20:12:03.123  INFO guyu_host::http: 请求完成 trace_id=b00bfbe11216eb11 method=POST path=/api/v1/tasks status=201 elapsed_ms=10
2026-12-08 20:12:03.124  INFO request{trace_id=b00bfbe11216eb11 method=POST path=/api/v1/tasks}: guyu_host::http::tasks: 任务已创建 task_id=1
2026-12-08 20:12:05.480  INFO guyu_host::engine: 任务状态变更 task_id=1 schedule=running progress=10 message=正在搜索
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

扩展里的 `log.info` / `log.error` 会带着扩展名混在同一路日志里，一眼能看出是谁打的。

排查时**不要把 `.env` 的内容贴进日志、截图或 issue**。要给线索的话，说清楚是哪个变量没配、报的什么错，就够了。

## 报告问题

带上：阶段名、完整错误信息（脱敏后）、错误体里的 `trace_id`（或响应头 `X-Request-Id`）、`doctor` 的输出、你的部署方式（本地 / 容器）。`trace_id` 与服务端日志里的值相同，能直接定位到那一次请求。
