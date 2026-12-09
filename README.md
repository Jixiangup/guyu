# guyu · 全自动点播引擎

> 谷雨，雨生百谷。资源像雨一样落下来，媒体库自己长起来。

给一个剧名，按所选方案自动执行，例如 **搜索 → 校验 → 决策 → 转存 → 下载 → 整理 → Jellyfin 入库**。可以交互点选，也可以订阅追更。

仓库名 `guyu` 取自二十四节气（谷雨），工程、二进制与 WIT ABI 包名统一为 `guyu`。

```
点播：凡人修仙传
  → PanSou 搜出候选（夸克分享）
  → 校验链接有效性、按规则过滤排序
  → 接入方展示候选由用户点选 / 自动选 / AI 选
  → 夸克秒传到自己网盘的中转目录
  → OpenList 直链下载到暂存目录（大小核对）
  → 按累计集数命名，落到 /data/media/jellyfin
  → Jellyfin 扫描 + 验证已入库，事件推给接入方，由它回消息附播放入口
```

全程只有 HTTPS 下行和云内秒传，不碰 BT/PT，没有上传做种。

## 架构：宿主只做编排，业务全是扩展

```text
接入方进程（Telegram bot / 社区前端 / 脚本）
        │  HTTP 请求（Bearer token）
        │  WebSocket / SSE / Webhook 事件
════════╪═════════ HTTP API 边界 ═══════════
        ▼
 ┌──────────────┐
 │  guyu server │ 状态机 / SQLite / 事件总线 / 扩展注册
 └──────┬───────┘
        │ WIT ABI（wasmtime 组件模型）
 ┌──────┴──┬─────────┬─────────┬──────────┬──────────┐
 search  validator  decider  transfer  downloader  publisher  metadata  notifier
 pansou   pansou   3 种策略   夸克      OpenList   OpenList   TMDb      Jellyfin
```

宿主不内置任何聊天平台：所有接入方都是外部进程，自己负责出网和代理。接入方怎么写见[接入方开发指南](website/src/content/docs/integration.md)，接口形状见 [`openapi.yaml`](website/src/openapi/openapi.yaml)。

| kind | 官方扩展 | 职责 |
| --- | --- | --- |
| `search` | `search-pansou` | 调 PanSou 搜资源 |
| `validator` | `validator-pansou` | 链接有效性 + 规则过滤 + 排序 |
| `decider` | `decider-user-choice` / `-auto` / `-ai` | 点选（候选推给接入方）/ 追更自动 / LLM 决策 |
| `transfer` | `transfer-quark` | 夸克 Cookie 转存（分享 → 中转目录） |
| `downloader` | `downloader-openlist` | OpenList 下载 + 大小核对 |
| `publisher` | `publisher-openlist` | 把成品经 OpenList 送到媒体库所在的机器（同机部署时不配置即跳过） |
| `metadata` | `metadata-tmdb` | 从 TMDb 查已播出到第几集，用于补全缺集 |
| `notifier` | `notifier-jellyfin` | 触发扫描 + 验证已索引 |

新增一种能力 = 编一个 `.wasm` 组件 + 一份 `manifest.yaml` 装进 `dist/extensions/`，宿主重启后注册。将扩展加入方案，配置并批准它需要的能力后即可使用。

## 目录

```
Cargo.toml            Rust workspace（crates/* + extensions/*）
crates/core           领域类型、方案调度契约、扩展注册表、整理规则
crates/wasm-abi       WIT 绑定（宿主编译期生成）
crates/guyu           编排引擎、SQLite、wasmtime、HTTP 服务与事件（二进制名 guyu，库名 guyu_host）
crates/cli            命令行工具（二进制名 guyu-cli）：on-demand 调试与 doctor 自检
crates/telegram-bot   官方 Telegram 机器人（HTTP 接入方，jingzhe 长轮询）
extensions/           10 个官方扩展（各含 manifest.yaml）
wit/                  扩展 ABI（宿主与扩展共享，语义化版本）
dist/extensions/      安装目录：构建产物 .wasm + manifest
scripts/              build-extensions.sh 构建、test.sh 跑测试
DESIGN.md             架构设计与里程碑
website/              使用文档站（Astro + Tailwind + Bun）
deploy/xuwe-250/      Jellyfin / PanSou / OpenList 的 Compose 副本
```

## 快速开始

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-tools

./scripts/build-extensions.sh                  # 扩展 → dist/extensions/
cargo run -p guyu-cli -- doctor                # 配置 + 扩展加载自检

export GUYU_API_KEY="$(openssl rand -hex 16)"   # 可选：默认 guyu，建议正式使用前在设置页修改
cargo run                                     # 启动 HTTP 服务，默认 127.0.0.1:5266
```

点播前按配置参考完成本方案中各扩展的配置与能力批准。[配置参考](website/src/content/docs/configuration.md#配置并批准扩展)

另开终端，用 CLI 或 curl 提交：

```sh
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto   # 提交任务并跟踪到终态

curl -s http://127.0.0.1:5266/healthz          # {"status":"ok"}

curl -s -X POST http://127.0.0.1:5266/api/v1/tasks \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"title":"凡人修仙传","kind":"anime","episode":203}'
```

扩展以 `wasm32-unknown-unknown` 编译后由 `wasm-tools component new` 打成组件，**不要**换成 `cargo-component`：它带的 WASI 适配器会让 wasmtime 实例化报 `get-environment has the wrong type`。

宿主默认监听 `127.0.0.1:5266`，API Key 为 `guyu`。业务凭据可通过扩展配置 API 管理，官方扩展也读取兼容的设置页和环境变量配置。配置与能力批准独立保存，`http.fetch` 主机、暂存操作与 `kv.self` 都需要显式批准。[配置参考](website/src/content/docs/configuration.md)

一次命令创建一个任务。多集在任务内分别记录结果，部分集失败时为 `partial`，重试只处理失败集。[方案设计](DESIGN.md#3-方案调度与任务状态)

### 接入方

宿主不再内置 Telegram。机器人、前端等都是外部进程：用 HTTP 创建任务，用 WebSocket / SSE / Webhook 收事件，出网与代理由接入方自己负责。宿主只需暴露 `GUYU_LISTEN_ADDR`，**不要直接对公网**。

现成的 Telegram 机器人是 [`crates/telegram-bot/`](crates/telegram-bot/README.md)：`/xz 凡人修仙传 1-5` 一次下载一个区间，候选点选、取消、重试都用按钮，`cargo run -p telegram-bot` 即可启动。

## 部署

目标是 `xuwe-250`（Ubuntu，48C/62G，媒体盘 `/data`）。Jellyfin、PanSou、OpenList 三件套已在跑，Compose 副本在 [`deploy/xuwe-250/`](deploy/xuwe-250/README.md)；引擎本体待 M4 落地。

## 路线图

| 里程碑 | 内容 | 状态 |
| --- | --- | --- |
| M0 | 仓库重组、workspace 骨架、WIT 定稿、默认扩展、宿主骨架 | ✅ 2026-12-07 |
| M1 | 本地全链路 e2e（真实凭据） | 进行中 |
| M2 | HTTP/WS 事件边界 + 官方 Telegram bot crate | 进行中 |
| M3 | 追更订阅、缺集检测、断点恢复、失效换链 | 待开始 |
| M4 | xuwe-250 部署 | 待开始 |
| M5 | 文档收尾、旧代码清理 | 待开始 |

## 文档

使用文档（快速开始、配置、扩展开发、接入方开发指南、部署、排障）在 [`website/`](website/README.md)，本地预览：

```sh
cd website
bun install && bun run dev
```

其余：

- [设计方案 v2（扩展化、WIT、决策策略）](DESIGN.md)
- [xuwe-250 部署记录](deploy/xuwe-250/README.md)
- [工程与运维约定](.rules)

## 运维知识库

软路由、WireGuard、ddns-go、Traefik、NAS 装机的部署与排障笔记已迁到个人站点，按标签归档：

- [家庭网络](https://jixiangup.github.io/blog/tags/家庭网络/) — 系列索引
- [WireGuard + IPv6 组网](https://jixiangup.github.io/blog/wireguard-ipv6/)
- [ddns-go + 阿里云动态解析](https://jixiangup.github.io/blog/ddns-go-aliyun/)
- [Traefik 内网 HTTPS 网关](https://jixiangup.github.io/blog/traefik-internal-https/)
- [排障清单](https://jixiangup.github.io/blog/home-net-troubleshooting/)
- [家庭 NAS 装机](https://jixiangup.github.io/blog/home-nas-build/)

这些设备仍是本项目的运行时依赖：WireGuard 提供外网播放入口。接入方（如 Telegram bot）的出网代理由接入方自己负责，不是宿主的依赖。
