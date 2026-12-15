---
title: 配置参考
description: 宿主与扩展的配置字段、默认值，以及怎样批准扩展能力。
group: 使用
groupOrder: 2
order: 1
updated: 2026.12.15
---

宿主配置优先读取进程环境变量，其次是 SQLite 保存值、当前工作目录的 `.env`（模板见 `.env.example`）和内置默认值。扩展配置由各自的 manifest 声明。官方扩展优先使用扩展配置 API 保存的值，再回退到原有的宿主设置与环境变量。

## 全部字段

路径类的默认值都是**相对当前工作目录**的，所以命令都在仓库根执行，否则 `media`、`state` 这些目录会落到别处。

| 变量 | 读取方 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `MEDIA_ROOT` | 宿主 | `media` | 媒体库根，整理后的文件落到这里 |
| `EXTENSIONS_DIR` | 宿主 | `dist/extensions` | 扩展安装目录，扫描其中的子目录 |
| `STATE_DIR` | 宿主 | `state` | SQLite 状态目录，`guyu.db` 在这里 |
| `STAGING_DIR` | 宿主 | `staging` | 下载暂存目录，扩展按批准的暂存能力访问 |
| `PANSOU_BASE_URL` | `search-pansou`、`validator-pansou` | 空 | PanSou 实例地址 |
| `PANSOU_USER` / `PANSOU_PASSWORD` | 同上 | 空 | 登录换 JWT 用 |
| `QUARK_STAGE_FID` | `transfer-quark` | 空 | 中转目录 fid；留空时自动在根目录下建 `guyu-staging`。夸克授权在扩展页面完成，不使用配置或环境变量 |
| `OPENLIST_URL` | `downloader-openlist`、`publisher-openlist` | 空 | OpenList 地址，如 `http://192.0.2.10:5244` |
| `OPENLIST_TOKEN` | `downloader-openlist`、`publisher-openlist` | 空 | OpenList 的 API 令牌（网页「设置 → 其它」里）；未开启认证的实例留空即可 |
| `OPENLIST_ROOT` | `downloader-openlist` | 空（示例 `/quark-tv`） | OpenList 里夸克网盘挂载点的路径（左侧挂载名）。转存的文件在夸克网盘根下的 `guyu-staging` 里，宿主用它拼「挂载点 + 云内路径」去列目录和下载 |
| `TMDB_API_KEY` | `metadata-tmdb` | 空 | TMDb 的 v3 API Key 或 v4 读取令牌；按片名搜索作品、加入媒体库与补全缺集（不带集号的 `series` 任务）必需 |
| `TMDB_BASE_URL` | `metadata-tmdb` | `https://api.themoviedb.org` | 可改成镜像或代理地址 |
| `TMDB_LANGUAGE` | `metadata-tmdb` | `zh-CN` | 元数据语言 |
| `GUYU_COMPLETE_LIMIT` | 宿主 | `10` | 一次补全任务最多补几集（1 到 100）；每集约 1 到 2 GB，缺得多就多提交几次 |
| `GUYU_CLEANUP_PUBLISHED_LOCAL` | 宿主 | 关闭 | 发布成功后清理暂存源文件和 `MEDIA_ROOT` 本机副本；只在媒体库由发布扩展送到另一台机器时开启 |
| `PUBLISH_OPENLIST_ROOT` | `publisher-openlist` | 空 | 成品要送到的 OpenList 挂载路径，如 `/nas-media`；该存储须是可写的 Local 存储，且根目录就是 Jellyfin 媒体库根。不填则跳过发布（宿主与媒体库在同一台机器时） |
| `PUBLISH_OPENLIST_VERIFY` | `publisher-openlist` | `full` | 上传后校验档位：`full` 完整 sha256、`sample` 首/中/尾各 4 MiB、`size` 只比大小 |
| `JELLYFIN_URL` | `notifier-jellyfin` | 空 | Jellyfin 地址 |
| `JELLYFIN_API_KEY` | `notifier-jellyfin` | 空 | Jellyfin 控制台生成的 API Key |
| `JELLYFIN_MEDIA_ROOT` | `notifier-jellyfin` | 空 | Jellyfin 容器内看到的媒体根；与 `MEDIA_ROOT` 一致时留空 |
| `GUYU_LISTEN_ADDR` | 宿主 | `127.0.0.1:5266` | server 的 HTTP 监听地址，可选 |
| `GUYU_API_KEY` | 宿主 | `guyu` | `/api/v1/*` 的 Bearer Key，控制台和其他客户端通用 |
| `GUYU_DEV_WATCH` | 宿主 | 关闭 | 开发监听开关，启动期读取。开启后轮询 `dist/extensions/<name>/.guyu-published` 标记，本地构建后自动发布并激活扩展 |
| `GUYU_WEBHOOK_URL` | 宿主 | 空 | 事件推送的目标地址，可选；必须和 `GUYU_WEBHOOK_SECRET` 同时配置 |
| `GUYU_WEBHOOK_SECRET` | 宿主 | 空 | Webhook 签名密钥，可选；必须和 `GUYU_WEBHOOK_URL` 同时配置 |
| `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` | `decider-ai` | 空 | OpenAI 兼容接口，可选；不填则该扩展只注册不启用 |
| `TELEGRAM_BOT_TOKEN` | `telegram-bot` | 空 | Telegram bot 凭据，向 @BotFather 申请；bot **必填** |
| `TELEGRAM_ADMIN_ID` | `telegram-bot` | 空 | 数字用户 ID，bot 只响应该用户；bot **必填** |
| `GUYU_URL` | `telegram-bot` | `http://127.0.0.1:5266` | 连接宿主的地址；`guyu-cli` 不用它，跨机器时用 `--url` |
| `TELEGRAM_PROXY_URL` | `telegram-bot` | 空 | 只用于访问 `api.telegram.org` 的代理；访问宿主始终直连 |

路径与端口通过环境变量或 `.env` 配置。Telegram 的变量由 bot 进程读取。共用同一服务的扩展各自管理配置和批准，例如搜索和校验各自使用 PanSou。

宿主不再提供按片名推断作品类型的配置（`ANIME_TITLES` 已删除）。建任务省略 `kind` 时按 `series` 处理；`kind` 只有 `series`（剧集，有季与集）和 `movie`（电影）两个值。动画、综艺属于题材而不是结构，由元数据扩展从数据源的类型标签派生到 `categories`，不提供手动覆盖。

## HTTP 服务与事件推送

下面的 `GUYU_*` 变量只影响 server（`cargo run` / `guyu`）。`guyu-cli on-demand` 是 server 的 HTTP 客户端，同样要带 `GUYU_API_KEY`，但自己不监听端口；`guyu-cli doctor` 不需要 Key。`telegram-bot` 同样要带 `GUYU_API_KEY`。宿主不读取任何聊天平台的凭据，Telegram 等接入方是外部进程，自己管自己的凭据和出网，见[接入方开发指南](/docs/integration/)。

### `GUYU_LISTEN_ADDR`

- 作用：server 的 HTTP 监听地址，格式 `host:port`。
- 默认值：`127.0.0.1:5266`，只接受本机连接。
- 必填：否。接入方和宿主不在同一台机器时才需要改，例如容器里监听 `0.0.0.0:5266`。**不要直接暴露到公网**，见[部署](/docs/deployment/)。

### `GUYU_API_KEY`

- 作用：所有 `/api/v1/*` 请求要带的 `Authorization: Bearer <key>`，控制台也使用相同的 Key。`GET /healthz` 不需要。
- 默认值：`guyu`——只建议在默认监听地址（`127.0.0.1:5266`，仅本机可达）下使用；改成 `0.0.0.0` 监听时启动会警告。
- 必填：否。未配置时用默认值。`PATCH /api/v1/config` 生效后，客户端需同步更新 Key。通过环境变量或 `.env` 修改时需重启宿主。
- 建议：至少 16 个字符的随机串，例如 `openssl rand -hex 16`。

### `GUYU_DEV_WATCH`

- 作用：开启本地开发监听。宿主轮询 `EXTENSIONS_DIR/<name>/.guyu-published` 标记（`scripts/build-extensions.sh` 在完整包写完后最后原子写入，内容为 `{"manifest_sha256":"<hex>","wasm_sha256":"<hex>"}`），读完整包、校验摘要后走与显式发布相同的预检和激活流程。
- 默认值：关闭。`1` 或 `true` 开启。
- 必填：否。**只在启动时读取**，修改后需重启宿主。
- 注意：只自动发现本地构建出来的完整包，删除标记或目录不等于卸载扩展。默认关闭，生产环境保持关闭。开发流程见[扩展开发](/docs/extensions/#本地开发热更新)。

### `GUYU_CLEANUP_PUBLISHED_LOCAL`

- 作用：发布成功后清理本机副本。值为 `1` 或 `true` 时，任务最终为 `done`（全部集成功，不是 `partial`）后，宿主按任务的发布记录删除 `STAGING_DIR` 下的源文件与 `MEDIA_ROOT` 下的目标文件；两份目录项都删除后磁盘空间才释放。之后「是否已入库」按 `MEDIA_ROOT` 现存文件与同标题、同季的任务发布记录取并集判断，补全不会重复下载。
- 默认值：关闭。`1` 或 `true` 开启，`0`、`false` 或其它值都不开启。
- 必填：否。可用环境变量、`.env` 或 `PATCH /api/v1/config` 设置；保存后下一个结束的任务即生效，无需重启。
- 注意：**只在媒体库位于另一台机器、发布扩展确实会把成品上传并校验时开启。** 如果 Jellyfin 读取的就是本机 `MEDIA_ROOT`，或 `PUBLISH_OPENLIST_ROOT` 留空让发布扩展直接跳过，任务仍会按成功处理，开启后会删掉媒体库唯一的副本。`partial`、`failed`、`cancelled` 不清理本机副本；发布记录只表示曾经成功发布，不核对远端文件现在是否还在，远端被手工删除时请显式指定集号并带 `force` 重新点播。开关不会追溯清理已经结束任务留下的副本，只对之后结束的任务生效；旧副本需要重跑对应任务或手动清理。

### `GUYU_WEBHOOK_URL` 与 `GUYU_WEBHOOK_SECRET`

- 作用：在任务阶段变更和终态时，向 `GUYU_WEBHOOK_URL` 发 `POST`，请求头 `X-Guyu-Signature` 是以 `GUYU_WEBHOOK_SECRET` 为 key 对请求体做的 HMAC-SHA256。验签方法见[接入方开发指南](/docs/integration/#7-webhook-推送可选)。
- 默认值：无，不配置就不推送。
- 必填：否，但**必须成对**。只配其中一个，server 拒绝启动。
- 建议：`GUYU_WEBHOOK_SECRET` 同样用至少 16 个字符的随机串。
- 另一种方式：运行时调 `POST /api/v1/webhooks` 注册，注册信息保存在 SQLite 里，与这两个变量可以同时存在。

## 管理宿主配置

用 `GET /api/v1/config` 查看配置来源，用 `PATCH /api/v1/config` 更新 SQLite 中的保存值。可选的原生和浏览器控制台使用相同的接口。若进程环境变量指定了同一配置项，则继续使用环境变量的值。 [API 用法](/docs/integration/#13-配置接口) · [控制台](/docs/console/)

## 配置并批准扩展

1. 通过 `GET /api/v1/extensions` 分页查找已加载的扩展。读取 `GET /api/v1/extensions/{extension_id}` 查看声明，再用 `GET /api/v1/extensions/{extension_id}/config-status` 读取非秘密生效值和秘密字段是否已设置。
2. 用 `PATCH /api/v1/extensions/{extension_id}/config` 提交字段名到值的 JSON 对象。省略字段保留保存值，填入新值替换保存值，填 `null` 清除保存值并恢复默认或兼容来源。响应只报告秘密字段的设置状态。`PUT` 则整体替换保存值，省略的秘密字段也会从保存值移除。
3. 重新读取扩展声明，确认当前可批准的能力及主机。`type: url` 的配置可为 `http.fetch` 提供主机，`hosts` 可声明固定主机。`GET /api/v1/extensions` 与单条详情给出的都是按当前配置计算后的范围；地址还没填时 `http.fetch` 没有可批准的主机。
4. 用 `GET /api/v1/extensions/{extension_id}/grants` 读取批准。用 `PUT` 整体替换该扩展的批准，提交要保留的全部条目。省略的条目会撤销。`http.fetch` 的批准主机必须在当前声明范围内。暂存操作和 `kv.self` 各自声明和批准。

以下用一台无需认证的示例 PanSou 实例演示。先确保 `GUYU_API_KEY` 是当前启动的宿主使用的 Key，再在另一个终端执行。

```sh
GUYU_URL=http://127.0.0.1:5266
EXTENSION_URL="$GUYU_URL/api/v1/extensions/search-pansou"

curl --fail-with-body -sS -X PATCH "$EXTENSION_URL/config" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"PANSOU_BASE_URL":"https://pansou.example.test"}'

curl --fail-with-body -sS "$EXTENSION_URL" \
  -H "Authorization: Bearer $GUYU_API_KEY"

curl --fail-with-body -sS "$EXTENSION_URL/grants" \
  -H "Authorization: Bearer $GUYU_API_KEY"

curl --fail-with-body -sS -X PUT "$EXTENSION_URL/grants" \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"http.fetch":{"granted":true,"hosts":["pansou.example.test"]}}'
```

新安装的扩展初始没有批准。保存 URL 或更改其主机后，使用前须显式批准对应主机。对 `validator-pansou` 等其他扩展重复配置和批准时，按各自的声明检查并保留仍需使用的主机。

控制台会先要求填地址：没有可批准主机的 `http.fetch`，授权弹层只提示先配置并禁用提交，不会发出一个必然被 `422 invalid_grant` 拒绝的空范围。
`transfer-quark` 需要批准 `kv.self`，以及 `http.fetch` 的 `open-api-drive.quark.cn` 和 `drive-pc.quark.cn`；`validator-pansou` 查看分享内容改用 `drive-pc.quark.cn` 后也要重新批准这个主机。旧版本只批准过 `drive-h.quark.cn` 的安装，升级后要按新声明重新批准这两个主机。新版不再声明 `QUARK_COOKIE`；如果扩展目录更新时宿主以「配置项已不存在」拒绝，先清掉旧版保存的 `QUARK_COOKIE`（或重装该扩展），再重新授权。

## 凭据从哪来

这里只写位置，不写值——任何凭据都不该出现在文档、日志、截图和提交里。

| 凭据 | 拿法 |
| --- | --- |
| `PANSOU_USER` / `PANSOU_PASSWORD` | 你自己的 PanSou 部署，服务端 `.env` 里的认证配置 |
| `OPENLIST_TOKEN` | 你的 OpenList「设置 → 其他」页复制 |
| `JELLYFIN_API_KEY` | Jellyfin 控制台「API 密钥」新建 |
| `GUYU_API_KEY` | 用 `openssl rand -hex 16` 生成，配置给宿主和接入方 |
| `GUYU_WEBHOOK_SECRET` | 自己生成，并填进接收端用于验签 |

夸克授权不复制 Cookie：在扩展页面点「开始授权」，浏览器确认后点「完成授权」。access token 过期时扩展会自己用 refresh token 轮换；只有 refresh token 也失效时，才需要在扩展页面重新授权。其他 token 过期或被踢下线时，先更新对应凭据，而不是怀疑代码。
