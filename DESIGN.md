# guyu 重构设计 v2 —— 全插件化资源流转引擎

> 状态：设计定稿 v2（2026-12-07 修订）。v1 定稿后按用户决策调整：**决策不再是"超时自动选"的硬编码,而是策略插件**；搜索、校验、决策、转存、下载、通知**全部是 WASM 插件**,编译为组件装入系统即可扩展。聊天平台不是插件：宿主只暴露 HTTP/事件边界，Telegram 等接入方是外部进程（见 §2.1）。
> 配套背景：[.rules](.rules)、[deploy/xuwe-250/README.md](deploy/xuwe-250/README.md)（三件套部署信息）。

## 1. 目标

把整个工作区项目重写为 **guyu**：

- 宿主（`wasm_host`）是一个**纯编排引擎**：任务状态机、插件注册/加载、SQLite、事件总线、HTTP 服务。宿主**不实现**任何具体业务能力，也**不内置**任何聊天平台。
- 所有业务能力 = **WASM 插件**（组件模型），共 8 种 `kind`，按 `kind` 注册：
  - `search` 搜索源（PanSou、TG 资源机器人……）
  - `validator` 候选校验（链接有效性、规则过滤、排序）
  - `decider` 决策策略（用户点选 / 自动选择 / AI 智能）
  - `transfer` 转存（夸克 Cookie 转存……）
  - `downloader` 下载（OpenList、Aria2……）
  - `metadata` 剧集元数据（TMDb：已播出到第几集，用于补全缺集）
  - `publisher` 发布（宿主与媒体库不在同一台机器时，把成品送过去；OpenList 上传……）
  - `notifier` 媒体库通知（Jellyfin 扫描/验证……）
- 新增插件 = 编译一个 `.wasm` 组件 + 写一个 `manifest.yaml` 放进扩展目录，宿主重启即生效。

## 2. 总体架构

```mermaid
flowchart LR
    subgraph Clients[接入方：外部客户端进程]
        TG[Telegram bot]
        FE[社区前端 / 脚本]
    end
    subgraph Host[wasm_host 宿主进程]
        API[HTTP 服务<br/>REST + WebSocket + SSE + Webhook]
        Core[编排引擎<br/>状态机/SQLite/事件总线]
        RT[WASM 运行时<br/>wasmtime + bindgen]
        Cap[宿主能力<br/>http 白名单 / kv / log]
    end
    subgraph Plugins[extensions/*.wasm + manifest.yaml]
        S[search-pansou]
        V[validator-pansou]
        D[decider: user-choice / auto / ai]
        T[transfer-quark]
        DL[downloader-openlist]
        N[notifier-jellyfin]
    end
    Clients -->|HTTP 请求| API
    API -->|TaskEvent| Clients
    API <--> Core
    Core <--> RT
    RT <-->|WIT ABI| Plugins
    Cap -->|http 白名单| P[PanSou/夸克/OpenList/Jellyfin/LLM]
```

**关键判断**：
- 宿主**只做编排**，业务全在插件。换搜索源/下载器/聊天平台不改宿主。
- 插件内**没有循环、没有状态常驻**（状态在宿主 kv/SQLite），纯请求-响应，稳定可预测。
- 聊天平台的长轮询、TLS、代理、验签这些网络脏活都在宿主之外：接入方是独立进程，通过 HTTP API 边界与宿主交互，出网由接入方自己负责。

### 2.1 HTTP 边界与事件总线

宿主 = 编排引擎 + HTTP 服务。接口形状的唯一来源是 [`website/src/openapi/openapi.yaml`](website/src/openapi/openapi.yaml)，接入方怎么用见 `website/` 的「接入方开发指南」，这里只记设计决策。

- **入站**走 HTTP（`/api/v1/*`，Bearer token，每 token 固定窗口限流）；**出站**走事件：WebSocket 为主，SSE 为备，Webhook 可选，轮询兜底。四条通道共用同一个 `TaskEvent` 结构。
- 流水线每个阶段变更、进度更新、终态都发布到进程内**事件总线**，订阅者各自持有有界队列。队满时丢最旧的进度事件，阶段变更和终态事件不丢，慢订阅者不会拖垮引擎，也不会被断连。同一任务同阶段内的进度更新做节流。
- 新连接先收到每个匹配任务的最新状态快照，再收增量。事件不做持久化回放，断线重连靠快照对齐，客户端必须容忍重复。
- Webhook 目标可由环境变量配置，也可运行时注册（落 SQLite）；只推阶段变更和终态，请求体用 HMAC-SHA256 签名，失败退避重试后放弃，不影响任务。
- 决策交互也走这条边界：`decider-user-choice` 返回 `await-user` 后，宿主把候选放进 `deciding` 阶段的事件推给订阅者，接入方展示并调 confirm 接口，多个接入方并发确认先到先得。

## 3. 核心流水线（状态机）

```
Queued
 → Searching        search 插件（可多个，按 manifest 顺序尝试/合并）
 → Validating       validator 插件：链接有效性 + 规则过滤 + 排序
 → Deciding         decider 插件（决策策略，见 §5）
 → Transferring     transfer 插件（分享 → 夸克中转目录，秒传）
 → Downloading      downloader 插件（下载到暂存目录，大小核对）
 → Organizing       宿主内置整理（命名规则对齐，如 `凡人修仙传 S01E203.mkv`；organizer 插件化为后置）
 → Publishing       publisher 插件（把成品送到媒体库所在的机器；没有安装 publisher 时跳过）
 → Notifying        notifier 插件（Jellyfin 扫描 + 验证已索引）
 → Done / Failed(可重试, 记录失败阶段) / Cancelled
```

- 每个阶段发 `TaskEvent`（进度/失败/完成），发布到事件总线，推给所有订阅者（见 §2.1）。
- 任务、候选、决策、订阅全部落 SQLite（rusqlite），支持断点恢复与并发多任务。

## 4. 插件机制（WASM 组件）

### 4.1 选型

- 运行时：**wasmtime**（Bytecode Alliance）组件模型（WASI 0.2 / wasm32-wasip2）。
- ABI：**WIT**（`wit/` 目录，`package guyu:abi`）。宿主用 `wasmtime::component::bindgen!` 生成 host 绑定；插件用 wit-bindgen 生成 guest 绑定。两端共享同一份 WIT,语义版本化,加载时校验。
- 产物：`extensions/<name>/` 编译出的组件 `.wasm`,连同 `manifest.yaml` 安装到安装目录(`dist/extensions/`,部署时为卷)。

### 4.2 插件单元 = WASM 组件 + manifest

```yaml
# extensions/transfer-quark/manifest.yaml
name: transfer-quark
kind: transfer
abi: guyu:abi@0.1.0
config:
  env_keys: [QUARK_COOKIE]
  http_allowlist: [pan.quark.cn, drive.quark.cn, drive-h.quark.cn]
```

`kind` 决定宿主按哪个 world 加载、在哪个管道阶段调用、以及默认插件名(如任务未指定 decider 时用 manifest `default: true` 的插件)。

### 4.3 WIT 接口（v0.1.0）

```wit
package guyu:abi;

interface types {
  // 领域类型：media-kind / search-query / candidate / task-request / task-stage / task-status
  // decision / decision-context / transfer-result / cloud-file / downloaded-file …
}

// —— 宿主提供给插件的能力（import）——
interface kv { get / set / delete }   // 按插件名前缀隔离
interface http { fetch: func(req: http-request) -> result<http-response, http-error> }  // manifest 域名白名单
interface log { trace / debug / info / warn / error }
interface filesystem { download: ... }   // 流式下载，仅 transfer / downloader 导入

// —— 各 kind 的 world（插件 export）——
world search-extension    { import types; import kv; import http; import log;
                            export perform-search: func(q: search-query) -> result<list<candidate>, string>; }
world validator-extension { import types; import kv; import http; import log;
                            export validate: func(q: search-query, candidates: list<candidate>) -> result<list<candidate>, string>; }
world decider-extension   { import types; import kv; import http; import log;
                            export decide: func(ctx: decision-context) -> result<decision, string>; }
world transfer-extension  { import types; import kv; import http; import log; import filesystem;
                            export transfer: func(c: candidate, dest: string, params: string) -> result<transfer-result, string>; }
world downloader-extension{ import types; import kv; import http; import log; import filesystem;
                            export download: func(files: list<cloud-file>, staging: string, params: string) -> result<list<downloaded-file>, string>; }
world metadata-extension  { import types; import kv; import http; import log;
                            export lookup: func(title: string, kind: media-kind, params: string) -> result<series-info, string>; }
world publisher-extension { import types; import kv; import http; import log; import filesystem;
                            export publish: func(files: list<published-file>, params: string) -> result<_, string>; }
world notifier-extension  { import types; import kv; import http; import log;
                            export notify-scan: func(lib: string, params: string) -> result<_, string>;
                            export verify-indexed: func(path: string, params: string) -> result<bool, string>; }
```

- 本版 ABI 删除了 `pipeline` interface、`frontend-extension` world，以及 `task-event` / `message-event` / `action` 等 Telegram 形状的类型：任务驱动与事件推送改走 HTTP 边界（§2.1），不再经过 WASM。`abi` 仍是 `guyu:abi@0.1.0`，未升版本；`kind: frontend` 不再存在，`dist/extensions/` 里残留的旧 `frontend-telegram` 目录应删除；残留的 `kind: frontend` manifest 会让 `doctor` 与 `serve` 以「manifest 解析失败」报错并指出文件路径。
- 事件流：流水线阶段变更 → 事件总线 → WebSocket / SSE / Webhook 订阅者。用户交互（点选候选、取消、重试）由接入方调 HTTP 接口，不经过插件。
- 插件调用模型：同步 ABI + 宿主阻塞实现（reqwest blocking / rusqlite / tracing），调用放在 `spawn_blocking` 线程,宿主 tokio 主循环不受阻。

### 4.4 安全与隔离

- 插件默认无直连网络（仅 manifest 白名单 `http.fetch`）；kv 按插件前缀隔离；wasmtime 资源限额（内存/燃料）；插件崩溃不影响宿主,可单独重启。
- 接入方鉴权在宿主 HTTP 层：`GUYU_API_KEY` Bearer token + 限流；用户身份、谁能触发动作由接入方自己判断（例如 bot 的管理员白名单）。manifest 声明的 env_keys 注入配置，未声明的 env 对插件不可见。

## 5. 决策策略（decider 插件）

决策阶段不再是"超时自动选第一条"的硬编码。任务创建时通过 `decision-strategy` 指定一个已注册的 decider 插件；未指定时用 manifest 标记 `default` 的 decider（出厂默认 `user-choice`）。

| decider | 行为 | 参数（params JSON） |
| --- | --- | --- |
| `decider-user-choice` | 永远返回 `await-user`：宿主把候选通过事件推给订阅者，接入方展示并调 confirm 接口；可配 `timeout_sec`（默认 120），超时交 `fallback` decider（默认 `decider-auto`） | `{"timeout_sec":120,"fallback":"decider-auto"}` |
| `decider-auto` | 按排序规则直接 `pick` 第一条（追更场景） | `{"prefer":"full-season|4k|share-owner","owner_allowlist":[]}` |
| `decider-ai` | 通过 http 调 LLM（OpenAI 兼容接口），按候选元数据决策并给出理由 | `{"model":"...","base_url":"...","api_key_env":"AI_API_KEY"}` |

`decision` variant：`pick(candidate-id) / await-user / reject-all(reason)`。宿主收到 `pick` 直接进入转存；`await-user` 则挂起并等接入方调 confirm 接口（用户点选）或超时转 fallback。

## 6. 配置与凭据（.env 不进 git）

| key | 用途 | 来源 |
| --- | --- | --- |
| `PANSOU_BASE_URL` / `PANSOU_USER` / `PANSOU_PASSWORD` | search-pansou | `/opt/docker/pansou/.env` |
| `QUARK_COOKIE` | transfer-quark（自研核心） | Chrome F12，pan.quark.cn |
| `OPENLIST_URL` / `OPENLIST_TOKEN` / `OPENLIST_ROOT` | downloader-openlist | OpenList 设置页 |
| `TMDB_API_KEY` / `TMDB_BASE_URL` / `TMDB_LANGUAGE` | metadata-tmdb | TMDb 账号设置 → API |
| `GUYU_COMPLETE_LIMIT` | 一次补全任务最多补几集，默认 10 | 可选 |
| `PUBLISH_OPENLIST_ROOT` | publisher-openlist（可选） | OpenList 里媒体库目录的挂载路径 |
| `JELLYFIN_URL` / `JELLYFIN_API_KEY` / `JELLYFIN_MEDIA_ROOT` | notifier-jellyfin | Jellyfin 控制台 |
| `GUYU_LISTEN_ADDR` | HTTP 监听地址，默认 `127.0.0.1:5266` | 可选 |
| `GUYU_API_KEY` | `/api/v1/*` 与设置页的 Bearer Key，默认 `guyu`，可在设置页修改 | 自行生成 |
| `GUYU_WEBHOOK_URL` / `GUYU_WEBHOOK_SECRET` | 事件 Webhook 目标与签名密钥，可选，必须成对 | 自行生成 |
| `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` | decider-ai（可选） | 用户自备 |
| `MEDIA_ROOT` | 媒体库根（部署容器内 `/library`） | `/data/media/jellyfin` |
| `STATE_DIR` | SQLite 状态目录（config 表也在 `guyu.db` 里） | 本地 `./state` / 部署卷 |

### 设置页与配置目录

默认情况下不需要 `.env`：监听 `127.0.0.1:5266`、API Key 为 `guyu`。业务凭据用宿主内置的
设置页管理——浏览器打开 `/settings`，输 API Key 登录（cookie 会话），按 搜索/转存/下载/
元数据/发布/通知/决策 分组填写约 23 项配置并逐块保存（`PATCH /api/v1/config`），每组带
「测试连通性」（宿主代发轻量请求验证凭据，Jellyfin 测试还会自动回填媒体根）。
**保存即生效**：落库到 SQLite 的 config 表后立刻热更新生效配置（API Key、补全上限等
下一次读取即新值），并把变更的键重新注入扩展 kv 与白名单。优先级：真实环境变量 >
设置页保存值 > `.env` > 默认值；路径与端口（`MEDIA_ROOT`/`STATE_DIR`/`STAGING_DIR`/
`EXTENSIONS_DIR`/`GUYU_LISTEN_ADDR`）不在设置页内，仍只走环境变量。

### 接入方负责出网

- 宿主**不再有任何聊天平台相关的配置**，也不负责任何聊天平台的出站代理。Telegram bot 等接入方是外部客户端进程，访问外部平台需要代理时，代理配在接入方进程上。
- 宿主只需让接入方访问到 `GUYU_LISTEN_ADDR`。默认 `127.0.0.1:5266` 只接受本机连接；跨机器时放在内网或隧道内，需要公网时前置反向代理做 TLS 与访问控制，不要直接暴露。
- 本地开发：宿主与接入方都在本机，接入方直连宿主即可，不依赖 xuwe-250。

## 7. 工程布局（workspace）

```
Cargo.toml                     # Rust workspace（members = crates/*, extensions/*）
rust-toolchain.toml            # stable
wit/                           # WIT 接口（宿主 bindgen! 与插件 wit-bindgen 共享）
crates/
  wasm-abi/                    # WIT 宿主绑定 + 类型转换（wasmtime bindgen! 生成物）
  core/                        # 领域类型、管道状态机、插件注册表、整理规则（无 IO 重活）
  guyu/                        # 宿主：引擎、SQLite、wasmtime 运行时、HTTP 服务与事件（bin guyu = server）
  cli/                         # 命令行工具（bin guyu-cli）：on-demand 调试、doctor 自检；独立于 server 进程
  telegram-bot/                # 官方 Telegram bot：HTTP 接入方 crate（jingzhe 长轮询），独立于 server 进程
extensions/                    # 每个扩展 = 组件 crate + manifest.yaml（构建产物 .wasm 落 dist/extensions）
  search-pansou/
  validator-pansou/
  decider-user-choice/
  decider-auto/
  decider-ai/
  transfer-quark/
  downloader-openlist/
  metadata-tmdb/
  publisher-openlist/
  notifier-jellyfin/
dist/extensions/               # 安装目录（wasm-tools 打的组件 + manifest，部署时为卷）
scripts/                       # build-extensions.sh 构建、test.sh 跑测试
/              # 旧 Rust 实现归档（参考实现：转存/OpenList/命名规则/Jellyfin 验证）
website/                       # 面向使用者的文档站（Astro + Tailwind + Bun）
deploy/xuwe-250/               # 三件套 Compose 副本
```

工程与文档全部住在仓库根，不再有 `media-bot/` 子目录；`.rules`（AGENTS.md 为其软链）、`README.md`、`DESIGN.md` 同在根下。

## 8. 部署（xuwe-250,后置）

- Compose：`/opt/docker/guyu`；镜像 multi-stage 构建（rsproxy.cn 加速 crates.io,构建时同时产插件 .wasm）。
- 网络：容器可访问 pansou/openlist/jellyfin（内网直连）；挂载 `/data/media/jellyfin:/library`（读写）；`STATE_DIR` 持久卷。
- 扩展目录作为卷：`/opt/docker/guyu/extensions:/extensions`（宿主默认读 `dist/extensions/`，用 `EXTENSIONS_DIR` 指向容器内路径）。
- 宿主暴露的 HTTP 端口只开给接入方所在网段，不直接对公网（见 §6「接入方负责出网」）。

## 9. 实施里程碑

- **M0（本轮）** 仓库重组 + workspace 骨架 + WIT 定稿 + 全部默认插件实现（含真实业务逻辑，迁自旧实现）+ host 骨架（配置/manifest 扫描/运行时）。本地验证：workspace 构建通过、插件编译出组件、`guyu-cli doctor`（插件加载自检）。
- **M1** 管道全通本地 e2e（凭据由用户本地 .env 提供）：`guyu-cli on-demand 凡人修仙传` 走完 搜索→校验→决策→转存→下载→整理→通知。
- **M2** HTTP/WS 事件边界 + 官方 Telegram bot：REST、WebSocket/SSE/Webhook 事件、点选交互经 confirm 接口；Telegram 部分是 `crates/telegram-bot/` 里的外部进程（jingzhe 长轮询 + `/xz` 区间下载 + 按钮交互，用户本地直连 TG 实测）。
- **M3** 追更订阅（缺集检测、定时、断点恢复）+ 异常链路（失效换链、Cookie 告警）。
- **M4** 250 部署（compose + HTTP 端口的网络边界）；钉钉等其它聊天平台作为外部接入方，后置可选。
- **M5** 文档收尾、旧代码清理。

## 10. 开放决策（均有默认值）

1. 聊天平台接入：留在宿主之外，作为 HTTP 客户端进程，宿主不内置任何传输器。官方 Telegram 接入方是 `crates/telegram-bot/`，其余平台按同一套 HTTP 边界自行实现。
2. organizer（整理规则）插件化：首版宿主内置（命名规则已在旧实现里验证过），后置可拆。
3. 多集打包资源：zip 单集压缩包已支持（整理阶段解压出视频再入库，见 `guyu-core::organizer`）；rar/7z 需要外部工具，仍未支持。
4. 旧 `media-bot-legacy` 实现已删除：业务逻辑全部迁进 `extensions/` 下的插件，仓库里不再保留旧代码。
5. decider-ai 的 LLM 端点/密钥由用户自备,未配置时该插件仅注册不启用。

---

## 附录 A：工程实践备忘（2026-12-07 首轮落地经验，后续会话必读）

### A.1 工具链版本（已锁定的组合）

- rustc 1.99 / cargo 1.102（huacnlee 分叉，默认 rsproxy 加速）
- `rustup target add wasm32-wasip2 wasm32-unknown-unknown`
- 插件构建：`cargo build --target wasm32-unknown-unknown` + `wasm-tools component new`（见 `scripts/build-extensions.sh`）。**不要**用 cargo-component 默认打包：其 WASI 适配器导出会让 wasmtime 51 实例化报 `get-environment has the wrong type`；插件不需要 WASI（能力全由宿主注入）
- 宿主运行时 `wasmtime = "51"`（稳定版，勿升 52-rc）
- 插件端 `wit-bindgen = "0.64"`
- `wasm-tools` 1.264 已无 `wit` 子命令；WIT 校验用与 wasmtime 51 同版本的 `wit-parser = "=0.263"` 写小工具（本会话用 /tmp/witcheck 临时 crate）

### A.2 WIT 语法兼容性（wasmtime 51 内嵌 wit-parser 实测）

- ✅ 目录形式 WIT 包：每个 `.wit` 文件声明同一 `package guyu:abi;`
- ❌ **variant case 不支持命名字段/多字段 payload**（`pick(candidate-id: string)` 报 expected ')'）；多字段必须包 record：`send-message(message-action)`
- ❌ 接口内 `use types.{a, b}` 引入的名字不能与函数同名（`task-status` 冲突 → 改名 `get-status`）
- ⚠️ 接口文件开头的 `///` doc comment 会挂到 package 上，多文件重复声明报错；一律用 `//`
- ✅ `use` 在 world/interface 内可用；world 的 export 函数参数类型用 use 引入的短名（不要用 `types.search-query` 限定路径）

### A.3 wasmtime 51 bindgen 宿主 API（与旧教程不同！）

- 每个 world 生成：`pub struct SearchPlugin`（camel 名）+ `SearchPlugin::add_to_linker::<_, HasSelf<HostState>>(&mut linker, |x| x)?`（**关联函数**，非自由函数）+ `SearchPlugin::instantiate(&mut store, &component, &linker)`（**关联函数**，返回 bindings 而非 tuple）
- 每个 import 接口生成模块 `guyu::abi::{kv,http,log,filesystem,types}`，trait 名 `Host`（纯类型接口也有空 `types::Host`，**必须实现**）
- 同步 ABI：Host trait 方法直接返回 WIT 对应 Rust 类型（`Option<T>`/`Result<T,String>`），**没有** `wasmtime::Result` 包装
- `wasmtime::Error` 不实现 `std::error::Error`，不能配 anyhow `context`，用 `map_err(|e| anyhow!(...))`
- 插件 guest 端（wit-bindgen 0.64）：import 接口经 `guyu::abi::{http,kv,log,filesystem}` 模块访问；类型由 generate! 直接暴露在 crate 根（勿重复 `use guyu::abi::types::*`）
- 扩展目录下的 `src/bindings.rs` 是 wit-bindgen 生成物（gitignore 掉）

### A.4 插件能力边界

- 插件不能 spawn 进程/直连网络/访问宿主文件系统；网络仅 `http.fetch`（manifest `http_allowlist` 域名白名单；env 值里的 URL 域名宿主自动放行）
- 大文件字节搬运：`filesystem.download(url, headers, dest)`（宿主流式执行，dest 强制限制在 staging 目录内，返回字节数）
- 配置注入：宿主把 manifest `env_keys` 的值写入 kv：`kv.get("config")`（JSON map）与 `kv.get("env/<KEY>")`
- 插件调用在宿主 `spawn_blocking` 线程同步执行；插件内禁止 async
