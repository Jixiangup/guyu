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

## 任务集号契约与升级

任务目标集号只使用 `episodes`：单集 `[100]`，多集 `[100, 101]`，省略或空数组表示未指定。创建、
批量创建、草稿编辑、任务查询和宿主任务模型都遵循这一字段；`episode` 只保留在分集记录、当前传输
文件和扩展的单集搜索查询里。HTTP 接口不再接受创建/编辑请求里的 `episode`。

旧状态库的任务 `req_json` 可能只在 `episode` 字段保存集号。宿主不会自动兼容这种旧格式：解码会
明确报错，避免把原单集任务静默变成补全任务。升级前停止宿主，用仓库脚本先预览再迁移：

```bash
python3 scripts/migrate-task-episodes.py --dry-run   # 只列出将迁移的记录
python3 scripts/migrate-task-episodes.py             # 自动备份 state/guyu.db 后写入
python3 scripts/migrate-task-episodes.py --db /path/to/guyu.db
```

脚本只删除 `req_json` 的 `episode`，把集号合并到 `episodes`（已有非空 `episodes` 时以它为准）；
若两个字段同时存在且不一致会拒绝迁移。迁移前会自动用 SQLite 备份 API 生成
`guyu.db.bak-<时间>`，可重复执行。迁移操作涉及用户数据，执行前需维护者明确授权。

## 测试

```bash
cargo test -p guyu
```

HTTP 路由用 `tower::ServiceExt::oneshot` 直接调用，WebSocket / SSE / webhook 测试起本地回环端口。
