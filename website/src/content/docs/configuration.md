---
title: 配置参考
description: 每个 .env 变量的作用、默认值和由谁读取。
group: 使用
groupOrder: 2
order: 1
updated: 2026.12.07
---

配置只有一个来源：仓库根的 `.env`（模板见 `.env.example`）。同名环境变量的优先级高于 `.env`，容器部署时可以直接用环境变量覆盖。

## 全部字段

路径类的默认值都是**相对当前工作目录**的，所以命令都在仓库根执行，否则 `media`、`state` 这些目录会落到别处。

| 变量 | 读取方 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `MEDIA_ROOT` | 宿主 | `media` | 媒体库根，整理后的文件落到这里 |
| `EXTENSIONS_DIR` | 宿主 | `dist/extensions` | 插件安装目录，扫描其中的子目录 |
| `STATE_DIR` | 宿主 | `state` | SQLite 状态目录，`guyu.db` 在这里 |
| `STAGING_DIR` | 宿主 | `staging` | 下载暂存目录，插件只能往这里写大文件 |
| `PANSOU_BASE_URL` | `search-pansou`、`validator-pansou` | 空 | PanSou 实例地址 |
| `PANSOU_USER` / `PANSOU_PASSWORD` | 同上 | 空 | 登录换 JWT 用 |
| `QUARK_COOKIE` | `transfer-quark` | 空 | 夸克网盘网页 Cookie |
| `QUARK_STAGE_FID` | `transfer-quark` | 空 | 中转目录 fid；留空时自动在根目录下建 `guyu-staging` |
| `OPENLIST_URL` | `downloader-openlist` | 空 | OpenList 地址 |
| `OPENLIST_TOKEN` | `downloader-openlist` | 空 | OpenList 设置页里的 API Token |
| `OPENLIST_ROOT` | `downloader-openlist` | 空（示例 `/quark-tv`） | 从哪个挂载路径取文件 |
| `TMDB_API_KEY` | `metadata-tmdb` | 空 | TMDb 的 v3 API Key 或 v4 读取令牌；补全缺集（不带集号的 tv/anime 任务）必需 |
| `TMDB_BASE_URL` | `metadata-tmdb` | `https://api.themoviedb.org` | 可改成镜像或代理地址 |
| `TMDB_LANGUAGE` | `metadata-tmdb` | `zh-CN` | 元数据语言 |
| `GUYU_COMPLETE_LIMIT` | 宿主 | `10` | 一次补全任务最多补几集（1 到 100）；每集约 1 到 2 GB，缺得多就多提交几次 |
| `PUBLISH_OPENLIST_ROOT` | `publisher-openlist` | 空 | 成品要送到的 OpenList 挂载路径，如 `/nas-media`；该存储须是可写的 Local 存储，且根目录就是 Jellyfin 媒体库根。不填则跳过发布（宿主与媒体库在同一台机器时） |
| `JELLYFIN_URL` | `notifier-jellyfin` | 空 | Jellyfin 地址 |
| `JELLYFIN_API_KEY` | `notifier-jellyfin` | 空 | Jellyfin 控制台生成的 API Key |
| `JELLYFIN_MEDIA_ROOT` | `notifier-jellyfin` | 空 | Jellyfin 容器内看到的媒体根；与 `MEDIA_ROOT` 一致时留空 |
| `GUYU_LISTEN_ADDR` | 宿主 | `127.0.0.1:8080` | server 的 HTTP 监听地址，可选 |
| `GUYU_API_TOKEN` | 宿主 | 空 | `/api/v1/*` 的 Bearer token，server **必填** |
| `GUYU_WEBHOOK_URL` | 宿主 | 空 | 事件推送的目标地址，可选；必须和 `GUYU_WEBHOOK_SECRET` 同时配置 |
| `GUYU_WEBHOOK_SECRET` | 宿主 | 空 | Webhook 签名密钥，可选；必须和 `GUYU_WEBHOOK_URL` 同时配置 |
| `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` | `decider-ai` | 空 | OpenAI 兼容接口，可选；不填则该插件只注册不启用 |
| `ANIME_TITLES` | 宿主 | 空 | 逗号分隔的片名，建任务时自动归为 `anime` |

## HTTP 服务与事件推送

下面四个 `GUYU_*` 变量只影响 server（`cargo run` / `guyu`）。`guyu-cli on-demand` 是 server 的 HTTP 客户端，同样要带 `GUYU_API_TOKEN`，但自己不监听端口；`guyu-cli doctor` 不需要 token。宿主不读取任何聊天平台的凭据，Telegram 等接入方是外部进程，自己管自己的凭据和出网，见[接入方开发指南](/docs/integration/)。

### `GUYU_LISTEN_ADDR`

- 作用：server 的 HTTP 监听地址，格式 `host:port`。
- 默认值：`127.0.0.1:8080`，只接受本机连接。
- 必填：否。接入方和宿主不在同一台机器时才需要改，例如容器里监听 `0.0.0.0:8080`。**不要直接暴露到公网**，见[部署](/docs/deployment/)。

### `GUYU_API_TOKEN`

- 作用：所有 `/api/v1/*` 请求要带的 `Authorization: Bearer <token>`。`GET /healthz` 不需要。
- 默认值：无。
- 必填：server 必填，未配置时拒绝启动。`guyu-cli doctor` 不强制，但会提示未配置。
- 建议：至少 16 个字符的随机串，例如 `openssl rand -hex 16`。

### `GUYU_WEBHOOK_URL` 与 `GUYU_WEBHOOK_SECRET`

- 作用：在任务阶段变更和终态时，向 `GUYU_WEBHOOK_URL` 发 `POST`，请求头 `X-Guyu-Signature` 是以 `GUYU_WEBHOOK_SECRET` 为 key 对请求体做的 HMAC-SHA256。验签方法见[接入方开发指南](/docs/integration/#7-webhook-推送可选)。
- 默认值：无，不配置就不推送。
- 必填：否，但**必须成对**。只配其中一个，server 拒绝启动。
- 建议：`GUYU_WEBHOOK_SECRET` 同样用至少 16 个字符的随机串。
- 另一种方式：运行时调 `POST /api/v1/webhooks` 注册，注册信息保存在 SQLite 里，与这两个变量可以同时存在。

## 插件能看到哪些变量

宿主只把插件 `manifest.yaml` 里 `env_keys` 声明过的变量注入进去，没声明的变量插件读不到。这不是约定，是运行时行为：`kv.get("config")` 拿到的就是这份声明过的 JSON。

```yaml
# extensions/transfer-quark/manifest.yaml
config:
  env_keys: [QUARK_COOKIE, QUARK_STAGE_FID]
  http_allowlist: [pan.quark.cn, drive.quark.cn, drive-h.quark.cn]
```

`http_allowlist` 同理：插件里的 HTTP 请求只允许打到白名单域名，`env_keys` 里出现的 URL 其域名由宿主自动放行。

## 凭据从哪来

这里只写位置，不写值——任何凭据都不该出现在文档、日志、截图和提交里。

| 凭据 | 拿法 |
| --- | --- |
| `PANSOU_USER` / `PANSOU_PASSWORD` | 你自己的 PanSou 部署，服务端 `.env` 里的认证配置 |
| `QUARK_COOKIE` | 浏览器登录夸克网页版，F12 网络面板里取 Cookie |
| `OPENLIST_TOKEN` | 你的 OpenList「设置 → 其他」页复制 |
| `JELLYFIN_API_KEY` | Jellyfin 控制台「API 密钥」新建 |
| `GUYU_API_TOKEN` | 自己生成：`openssl rand -hex 16`，再把同一个值配给接入方 |
| `GUYU_WEBHOOK_SECRET` | 自己生成，并填进接收端用于验签 |

Cookie 和 token 都会过期或被踢下线。转存开始失败时，第一件事是重新登录拿 Cookie，而不是怀疑代码。
