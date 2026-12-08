---
title: 配置参考
description: 每个 .env 变量的作用、默认值和由谁读取。
group: 使用
groupOrder: 2
order: 1
updated: 2026.12.08
---

配置有两个来源，键是同一套：仓库根的 `.env`（模板见 `.env.example`），以及宿主的设置页（见下文，保存进 SQLite）。优先级从高到低：**真实环境变量 > 设置页保存值 > `.env` > 内置默认值**——本机用设置页，容器部署用环境变量覆盖。默认情况下 `.env` 完全不需要。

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
| `OPENLIST_URL` | `downloader-openlist` | 空 | OpenList 地址，如 `http://192.0.2.10:5244` |
| `OPENLIST_TOKEN` | `downloader-openlist` | 空 | OpenList 的 API 令牌（网页「设置 → 其它」里）；未开启认证的实例留空即可 |
| `OPENLIST_ROOT` | `downloader-openlist` | 空（示例 `/quark-tv`） | OpenList 里夸克网盘挂载点的路径（左侧挂载名）。转存的文件在夸克网盘根下的 `guyu-staging` 里，宿主用它拼「挂载点 + 云内路径」去列目录和下载 |
| `TMDB_API_KEY` | `metadata-tmdb` | 空 | TMDb 的 v3 API Key 或 v4 读取令牌；补全缺集（不带集号的 tv/anime 任务）必需 |
| `TMDB_BASE_URL` | `metadata-tmdb` | `https://api.themoviedb.org` | 可改成镜像或代理地址 |
| `TMDB_LANGUAGE` | `metadata-tmdb` | `zh-CN` | 元数据语言 |
| `GUYU_COMPLETE_LIMIT` | 宿主 | `10` | 一次补全任务最多补几集（1 到 100）；每集约 1 到 2 GB，缺得多就多提交几次 |
| `PUBLISH_OPENLIST_ROOT` | `publisher-openlist` | 空 | 成品要送到的 OpenList 挂载路径，如 `/nas-media`；该存储须是可写的 Local 存储，且根目录就是 Jellyfin 媒体库根。不填则跳过发布（宿主与媒体库在同一台机器时） |
| `JELLYFIN_URL` | `notifier-jellyfin` | 空 | Jellyfin 地址 |
| `JELLYFIN_API_KEY` | `notifier-jellyfin` | 空 | Jellyfin 控制台生成的 API Key |
| `JELLYFIN_MEDIA_ROOT` | `notifier-jellyfin` | 空 | Jellyfin 容器内看到的媒体根；与 `MEDIA_ROOT` 一致时留空 |
| `GUYU_LISTEN_ADDR` | 宿主 | `127.0.0.1:5266` | server 的 HTTP 监听地址，可选 |
| `GUYU_API_KEY` | 宿主 | `guyu` | `/api/v1/*` 与设置页的 Bearer Key，可在设置页修改 |
| `GUYU_WEBHOOK_URL` | 宿主 | 空 | 事件推送的目标地址，可选；必须和 `GUYU_WEBHOOK_SECRET` 同时配置 |
| `GUYU_WEBHOOK_SECRET` | 宿主 | 空 | Webhook 签名密钥，可选；必须和 `GUYU_WEBHOOK_URL` 同时配置 |
| `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` | `decider-ai` | 空 | OpenAI 兼容接口，可选；不填则该插件只注册不启用 |
| `ANIME_TITLES` | 宿主 | 空 | 逗号分隔的片名，建任务时自动归为 `anime` |
| `TELEGRAM_BOT_TOKEN` | `telegram-bot` | 空 | Telegram bot 凭据，向 @BotFather 申请；bot **必填** |
| `TELEGRAM_ADMIN_ID` | `telegram-bot` | 空 | 数字用户 ID，bot 只响应该用户；bot **必填** |
| `GUYU_URL` | `telegram-bot` | `http://127.0.0.1:5266` | 连接宿主的地址；`guyu-cli` 不用它，跨机器时用 `--url` |
| `TELEGRAM_PROXY_URL` | `telegram-bot` | 空 | 只用于访问 `api.telegram.org` 的代理；访问宿主始终直连 |

除 `MEDIA_ROOT` / `EXTENSIONS_DIR` / `STATE_DIR` / `STAGING_DIR` / `GUYU_LISTEN_ADDR` 这几个
路径与端口（只走环境变量）外，其余键都可以在设置页填写，环境变量与设置页共用同一套键名。

## HTTP 服务与事件推送

下面四个 `GUYU_*` 变量只影响 server（`cargo run` / `guyu`）。`guyu-cli on-demand` 是 server 的 HTTP 客户端，同样要带 `GUYU_API_KEY`，但自己不监听端口；`guyu-cli doctor` 不需要 Key。`telegram-bot` 同样要带 `GUYU_API_KEY`。宿主不读取任何聊天平台的凭据，Telegram 等接入方是外部进程，自己管自己的凭据和出网，见[接入方开发指南](/docs/integration/)。

### `GUYU_LISTEN_ADDR`

- 作用：server 的 HTTP 监听地址，格式 `host:port`。
- 默认值：`127.0.0.1:5266`，只接受本机连接。
- 必填：否。接入方和宿主不在同一台机器时才需要改，例如容器里监听 `0.0.0.0:5266`。**不要直接暴露到公网**，见[部署](/docs/deployment/)。

### `GUYU_API_KEY`

- 作用：所有 `/api/v1/*` 请求要带的 `Authorization: Bearer <key>`，以及设置页 `/settings` 的登录口令。`GET /healthz` 不需要。
- 默认值：`guyu`——只建议在默认监听地址（`127.0.0.1:5266`，仅本机可达）下使用；改成 `0.0.0.0` 监听时启动会警告。
- 必填：否。未配置时用默认值；可在设置页修改（重启后生效），接入方要同步更新。
- 建议：至少 16 个字符的随机串，例如 `openssl rand -hex 16`。

### `GUYU_WEBHOOK_URL` 与 `GUYU_WEBHOOK_SECRET`

- 作用：在任务阶段变更和终态时，向 `GUYU_WEBHOOK_URL` 发 `POST`，请求头 `X-Guyu-Signature` 是以 `GUYU_WEBHOOK_SECRET` 为 key 对请求体做的 HMAC-SHA256。验签方法见[接入方开发指南](/docs/integration/#7-webhook-推送可选)。
- 默认值：无，不配置就不推送。
- 必填：否，但**必须成对**。只配其中一个，server 拒绝启动。
- 建议：`GUYU_WEBHOOK_SECRET` 同样用至少 16 个字符的随机串。
- 另一种方式：运行时调 `POST /api/v1/webhooks` 注册，注册信息保存在 SQLite 里，与这两个变量可以同时存在。

## 设置页（`/settings`）

宿主的浏览器配置界面，业务凭据不需要手写 `.env`：

1. 启动 server 后访问 `http://127.0.0.1:5266/settings`；
2. 输 API Key 登录（未改过就是 `guyu`），之后靠会话 Cookie 保持登录；
3. 按 搜索 / 转存 / 下载 / 元数据 / 补全 / 发布 / 通知 / 决策 / 其它 分组填写约 23 项配置。

每个分组**独立保存**，填完一块就点那块自己的「保存」按钮；有默认值的键（API Key、补全上限、
TMDb 地址与语言）直接预填在输入框里。搜索 / 转存 / 下载 / 元数据 / 通知 五个分组还有
「测试连通性」按钮：由宿主代发一次轻量请求（登录 PanSou、列 OpenList 根目录、查 TMDb
配置、查 Jellyfin 系统信息、查夸克账户信息），直接告诉你配置对不对。Jellyfin 测试还会
自动从 `/Library/VirtualFolders` 算出媒体根（如 `/media/tv` 与 `/media/movies` → `/media`）
回填到「Jellyfin 媒体根」输入框（只在输入框为空时填入）。

- 保存写入 `state/guyu.db` 的 config 表，经 `PATCH /api/v1/config` 提交；**保存即生效**——API Key、补全上限、动画片名下一次读取即新值，扩展凭据重新注入 kv（修改 API Key 后要用新 Key 重新登录）。
- 被真实环境变量覆盖的键在页面上只读（环境变量优先级最高），并显示原因。
- 校验在保存时进行：越界的补全上限、不成对的 Webhook 等会被拒绝，不会留到下次启动才报错。
- 接口形状见 [API 参考](/api/) 的 `/api/v1/config` 与 `/api/v1/config/test`，浏览器场景用会话 Cookie 代替 `Authorization` 头。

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
| `GUYU_API_KEY` | 在设置页修改，或自己生成 `openssl rand -hex 16`；再把同一个值配给接入方 |
| `GUYU_WEBHOOK_SECRET` | 自己生成，并填进接收端用于验签 |

Cookie 和 token 都会过期或被踢下线。转存开始失败时，第一件事是重新登录拿 Cookie，而不是怀疑代码。
