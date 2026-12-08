# guyu

谷雨宿主：编排引擎 + HTTP 服务。二进制名 `guyu`，库名 `guyu_host`；`cargo run` 起来的就是 server。

宿主只做两件事：按「搜索 → 校验 → 决策 → 转存 → 下载 → 整理 → 通知」推进任务，并通过 HTTP 对外提供任务接口与事件出口。聊天 bot、社区前端都是外部客户端，宿主里没有任何 Telegram 代码。

## 入站与出站

| 方向 | 方式 |
| --- | --- |
| 入站 | HTTP：`/api/v1/*`（Bearer / 会话 Cookie 鉴权）、`/settings` 设置页、`/healthz` |
| 出站（主） | WebSocket：`GET /api/v1/events` |
| 出站（备） | SSE：`GET /api/v1/events/stream` |
| 出站（可选） | Webhook：HMAC-SHA256 签名，只推阶段变更与终态 |
| 兜底 | 轮询 `GET /api/v1/tasks/{task_id}` |

接口形状见 `website/src/openapi/openapi.yaml`，约定见 `.agents/rules/http-api-conventions.md`。

## 模块

- `config`：内置默认值 + 设置页保存值（SQLite）+ `.env` + 环境变量，优先级 环境变量 > 设置页 > `.env` > 默认值。
- `engine`：任务状态机与阶段执行；事件经 `set_event_sink` 进入事件总线。
- `events`：事件总线，每连接有界队列、进度节流、快照补发。
- `http`：axum 路由、鉴权、限流、统一错误结构；`http/settings` 是配置接口与设置页（askama 模板在 `templates/`）。
- `webhook`：签名与退避重试投递。
- `state`：SQLite 状态（任务、幂等键、webhook 注册、扩展 kv、设置页 config 表）。
- `extension`：WASM 扩展运行时。

## 运行

```bash
cargo run                          # 默认监听 127.0.0.1:5266，默认 API Key 为 guyu
curl http://127.0.0.1:5266/healthz
```

默认配置下 `.env` 完全不需要。业务凭据（夸克 Cookie、PanSou、OpenList、TMDb、Jellyfin、AI 等）
打开浏览器访问 `http://127.0.0.1:5266/settings`，输 API Key 登录后按分组填写：每组独立保存，
搜索/转存/下载/元数据/通知五组带「测试连通性」（宿主代发轻量请求验证凭据），Jellyfin 测试
还会自动回填媒体根。配置保存进 `state/guyu.db` 的 config 表，重启 server 生效。
`GUYU_API_KEY` 也建议在设置页换成随机长串。

`guyu-cli` crate 是它的 HTTP 客户端（`on-demand` 提交并跟踪任务、`doctor` 本地自检），见该目录 README。

## 测试

```bash
cargo test -p guyu
```

HTTP 路由用 `tower::ServiceExt::oneshot` 直接调用，WebSocket / SSE / webhook 测试起本地回环端口。
