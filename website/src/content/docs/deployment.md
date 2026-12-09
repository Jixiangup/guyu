---
title: 部署 Guyu
description: 部署宿主、按方案接入外部服务，并让客户端安全访问 Guyu API。
group: 部署
groupOrder: 4
order: 1
updated: 2026.12.09
---

## 使用 Docker Compose

从仓库根目录运行以下命令。需要 Docker、Compose 插件和 `openssl`。`GUYU_VERSION` 填入已发布的完整标签，含 `v`。保留生成的 API Key，供客户端连接和重新部署使用。

```sh
export GUYU_VERSION=v0.1.0 # 替换为已发布的标签
export GUYU_API_KEY="$(openssl rand -hex 16)"
docker compose -f packaging/compose.yaml up -d
```

默认仅启动宿主，API 地址为 `http://127.0.0.1:5266`。需要浏览器控制台时启用 `console` profile，再访问 `http://127.0.0.1:8080`，输入相同的 API Key。

```sh
docker compose -f packaging/compose.yaml --profile console up -d
```

Compose 默认把两个端口绑定到本机回环地址。跨机器访问时，使用有访问限制的 HTTPS 反向代理。镜像计划随 `vX.Y.Z` 标签发布。发布前可在仓库根目录构建宿主镜像。 [从源码启动控制台](/docs/console/)

```sh
docker build -t guyu:local .
GUYU_IMAGE=guyu:local docker compose -f packaging/compose.yaml up -d
```

容器用一个卷持久化 `/var/lib/guyu`。升级前备份该卷。镜像内置扩展会在首次建立空卷时复制，继续使用已有卷会保留原来的扩展组件。

| 容器目录 | 内容 |
| --- | --- |
| `/var/lib/guyu/state` | SQLite 任务、配置和能力批准 |
| `/var/lib/guyu/staging` | 下载暂存文件 |
| `/var/lib/guyu/media` | 整理后的媒体库 |
| `/var/lib/guyu/extensions` | 扩展清单和 WASM 组件 |

## 从源码部署宿主

Guyu 可单独运行 HTTP API。CLI、Telegram 机器人和自建客户端都连接这个接口。从源码安装时，先准备 Rust 和扩展工具链。从仓库根目录执行以下命令。 [工具链与扩展安装](/docs/quickstart/)

```sh
./scripts/build-extensions.sh
cargo run -p guyu-cli -- doctor
cargo build --release --locked -p guyu
./target/release/guyu
```

宿主默认监听 `127.0.0.1:5266`。由进程管理器启动时，指定工作目录或通过环境变量设置绝对路径。为长期运行的实例设置随机的 `GUYU_API_KEY`，并为以下目录保留所需读写权限。 [配置参考](/docs/configuration/)

| 变量 | 部署时注意 |
| --- | --- |
| `STATE_DIR` | 持久保存 SQLite 数据，包括任务、配置和能力批准。升级前备份。 |
| `EXTENSIONS_DIR` | 每个扩展一个子目录，保留 `manifest.yaml` 与对应的 `.wasm` 组件。替换后用 `doctor` 自检，再通过控制台「重新加载扩展」或 `POST /api/v1/extensions/reload` 让宿主重扫并激活；也可以重启宿主。 |
| `STAGING_DIR` | 下载暂存目录，需要写权限和足够的磁盘空间。 |
| `MEDIA_ROOT` | 媒体库目录，需要写权限。与 Jellyfin 共享磁盘时，两端可使用不同的挂载路径。 |

## 按所选扩展接入外部服务

只部署方案用到的服务。已经有实例时，直接在 Guyu 里配置可达的服务地址和凭据，再按扩展分别批准能力。第三方宿主、容器和存储驱动的安装流程由各项目维护。 [配置与授权](/docs/configuration/#配置并批准扩展)

| 服务 | 何时需要 | Guyu 侧配置 | 上游安装 |
| --- | --- | --- | --- |
| PanSou | 方案用 `search-pansou` 或 `validator-pansou` 搜索或校验候选。 | `PANSOU_BASE_URL`。开启认证时配置 `PANSOU_USER` 和 `PANSOU_PASSWORD`。 | [PanSou 官方仓库](https://github.com/fish2018/pansou) |
| OpenList | 方案通过 `downloader-openlist` 下载，或通过 `publisher-openlist` 发布到另一台机器。 | `OPENLIST_URL`、`OPENLIST_TOKEN`。下载使用 `OPENLIST_ROOT`，远端发布使用 `PUBLISH_OPENLIST_ROOT`。 | [OpenList 官方安装文档](https://doc.oplist.org/guide/installation/docker) |
| Jellyfin | 方案用 `notifier-jellyfin` 触发扫描并验证索引。 | `JELLYFIN_URL`、`JELLYFIN_API_KEY`、`JELLYFIN_MEDIA_ROOT`。最后一项是 Jellyfin 视角的目录。 | [Jellyfin 官方安装文档](https://jellyfin.org/docs/general/installation/container/) |

如果共享的是同一个媒体库，Guyu 可能通过 `/library` 写文件，Jellyfin 则通过 `/media` 读取。此时 `MEDIA_ROOT=/library`，`JELLYFIN_MEDIA_ROOT=/media`。媒体库位于另一台机器时，按方案配置发布步骤。 [点播全流程](/docs/pipeline/)

## 连接客户端

同机客户端使用默认的回环地址。跨机器部署时，把 `GUYU_LISTEN_ADDR` 设为客户端可达的内网地址，或让反向代理转发到 Guyu。对外入口由反向代理终止 TLS 并限制访问。使用 WebSocket 或 SSE 时，按接入指南配置代理的升级请求和响应缓冲。Telegram 等接入方自行配置访问外部平台所需的网络和代理。 [HTTP 与事件接入](/docs/integration/)

从客户端所在机器执行健康检查，再用实例的 `GUYU_API_KEY` 读取任务列表。把以下示例 URL 替换成实际访问地址。

```sh
GUYU_URL=http://127.0.0.1:5266
curl --fail "$GUYU_URL/healthz"
curl --fail -H "Authorization: Bearer $GUYU_API_KEY" "$GUYU_URL/api/v1/tasks?limit=1"
```

服务和鉴权验证通过后，按快速开始提交一次任务，确认方案所用的外部服务和扩展都能工作。 [运行第一次点播](/docs/quickstart/) · [运行与排障](/docs/operations/)
