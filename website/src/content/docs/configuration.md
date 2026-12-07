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
| `JELLYFIN_URL` | `notifier-jellyfin` | 空 | Jellyfin 地址 |
| `JELLYFIN_API_KEY` | `notifier-jellyfin` | 空 | Jellyfin 控制台生成的 API Key |
| `JELLYFIN_MEDIA_ROOT` | `notifier-jellyfin` | 空 | Jellyfin 容器内看到的媒体根；与 `MEDIA_ROOT` 一致时留空 |
| `TELEGRAM_BOT_TOKEN` | 宿主传输器、`frontend-telegram` | 空 | BotFather 发的 token |
| `TELEGRAM_ADMIN_ID` | 宿主传输器、`frontend-telegram` | 空 | 只允许这个用户触发动作 |
| `TELEGRAM_PROXY_URL` | 宿主传输器 | 空 | `http` / `https` / `socks5` 代理；本机直连时不填 |
| `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` | `decider-ai` | 空 | OpenAI 兼容接口，可选；不填则该插件只注册不启用 |
| `ANIME_TITLES` | 宿主 | 空 | 逗号分隔的片名，建任务时自动归为 `anime` |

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
| `TELEGRAM_BOT_TOKEN` | Telegram 里找 BotFather 创建 bot |
| `TELEGRAM_ADMIN_ID` | 你自己的 Telegram 用户 ID |

Cookie 和 token 都会过期或被踢下线。转存开始失败时，第一件事是重新登录拿 Cookie，而不是怀疑代码。
