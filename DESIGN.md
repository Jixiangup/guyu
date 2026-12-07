# guyu 重构设计 v2 —— 全插件化资源流转引擎

> 状态：设计定稿 v2（2026-12-07 修订）。v1 定稿后按用户决策调整：**决策不再是"超时自动选"的硬编码,而是策略插件**；搜索、校验、决策、转存、下载、通知、聊天前端**全部是 WASM 插件**,编译为组件装入系统即可扩展。
> 配套背景：[.rules](.rules)、[deploy/xuwe-250/README.md](deploy/xuwe-250/README.md)（三件套部署信息）。

## 1. 目标

把整个工作区项目重写为 **guyu**：

- 宿主（`wasm_host`）是一个**纯编排引擎**：任务状态机、插件注册/加载、SQLite、事件分发、聊天传输适配器。宿主**不实现**任何具体业务能力。
- 所有业务能力 = **WASM 插件**（组件模型），按 `kind` 注册：
  - `search` 搜索源（PanSou、TG 资源机器人……）
  - `validator` 候选校验（链接有效性、规则过滤、排序）
  - `decider` 决策策略（用户点选 / 自动选择 / AI 智能）
  - `transfer` 转存（夸克 Cookie 转存……）
  - `downloader` 下载（OpenList、Aria2……）
  - `notifier` 媒体库通知（Jellyfin 扫描/验证……）
  - `frontend` 聊天前端（Telegram、钉钉……）
- 新增插件 = 编译一个 `.wasm` 组件 + 写一个 `manifest.yaml` 放进扩展目录，宿主重启即生效。

## 2. 总体架构

```mermaid
flowchart LR
    subgraph Host[wasm_host 宿主进程]
        Core[编排引擎<br/>状态机/SQLite/事件分发]
        RT[WASM 运行时<br/>wasmtime + bindgen]
        TR[原生传输适配器<br/>Telegram long-poll（含代理）/钉钉回调]
        Cap[宿主能力<br/>http 白名单 / kv / log]
    end
    subgraph Plugins[extensions/*.wasm + manifest.yaml]
        S[search-pansou]
        V[validator-pansou]
        D[decider: user-choice / auto / ai]
        T[transfer-quark]
        DL[downloader-openlist]
        N[notifier-jellyfin]
        F[frontend-telegram / dingtalk]
    end
    RT <-->|WIT ABI| Plugins
    Core <--> RT
    TR -->|用户消息| Core
    Core -->|TaskEvent| RT
    Cap -->|http 白名单| P[PanSou/夸克/OpenList/Jellyfin/LLM]
```

**关键判断**：
- 宿主**只做编排**，业务全在插件。换搜索源/下载器/聊天平台不改宿主。
- 插件内**没有循环、没有状态常驻**（状态在宿主 kv/SQLite），纯请求-响应，稳定可预测。
- 传输适配器留在宿主原生（Telegram 30s 长轮询/TLS/代理、钉钉公网验签是网络脏活），WASM 只写"消息→动作"纯逻辑。

## 3. 核心流水线（状态机）

```
Queued
 → Searching        search 插件（可多个，按 manifest 顺序尝试/合并）
 → Validating       validator 插件：链接有效性 + 规则过滤 + 排序
 → Deciding         decider 插件（决策策略，见 §5）
 → Transferring     transfer 插件（分享 → 夸克中转目录，秒传）
 → Downloading      downloader 插件（下载到暂存目录，大小核对）
 → Organizing       宿主内置整理（命名规则对齐，如 `凡人修仙传 S01E203.mkv`；organizer 插件化为后置）
 → Notifying        notifier 插件（Jellyfin 扫描 + 验证已索引）
 → Done / Failed(可重试, 记录失败阶段) / Cancelled
```

- 每个阶段发 `TaskEvent`（进度/失败/完成），宿主分发给所有 `frontend` 插件。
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
  // 领域类型：task-request / candidate / task-stage / task-status / task-event
  // decision / decision-context / message-event / action / http-request / http-response …
}

// —— 宿主提供给插件的能力（import）——
interface pipeline {        // frontend 用：反向驱动任务
  start-task: func(req: task-request) -> result<string, string>;
  task-status: func(id: string) -> option<task-status>;
  confirm-candidate: func(id: string, candidate-id: string) -> result<_, string>;
  cancel-task: func(id: string) -> result<_, string>;
}
interface kv { get / set / delete }   // 按插件名前缀隔离
interface http { fetch: func(req: http-request) -> result<http-response, http-error> }  // manifest 域名白名单
interface log { trace / debug / info / warn / error }

// —— 各 kind 的 world（插件 export）——
world search-plugin    { import types; import kv; import http; import log;
                         export perform-search: func(q: search-query) -> result<list<candidate>, string>; }
world validator-plugin { import types; import kv; import http; import log;
                         export validate: func(q: search-query, candidates: list<candidate>) -> result<list<candidate>, string>; }
world decider-plugin   { import types; import kv; import http; import log;
                         export decide: func(ctx: decision-context) -> result<decision, string>; }
world transfer-plugin  { import types; import kv; import http; import log;
                         export transfer: func(c: candidate, dest: string, params: string) -> result<transfer-result, string>; }
world downloader-plugin{ import types; import kv; import http; import log;
                         export download: func(files: list<cloud-file>, staging: string, params: string) -> result<list<downloaded-file>, string>; }
world notifier-plugin  { import types; import kv; import http; import log;
                         export notify-scan: func(lib: string, params: string) -> result<_, string>;
                         export verify-indexed: func(path: string, params: string) -> result<bool, string>; }
world frontend-plugin  { import types; import pipeline; import kv; import http; import log;
                         export init: func(config-json: string) -> result<_, string>;
                         export handle-message: func(ev: message-event) -> list<action>;
                         export handle-task-event: func(ev: task-event) -> list<action>; }
```

- 动作模型（`action` variant）：`send-message / edit-message / answer-callback / start-task / confirm-candidate / cancel-task / noop`。
- 事件流：宿主 → `handle-task-event`（阶段进度、候选列表、失败原因）→ 插件返回界面动作；用户消息经传输器 → `handle-message` → 返回 `start-task` 等动作。
- 插件调用模型：同步 ABI + 宿主阻塞实现（reqwest blocking / rusqlite / tracing），调用放在 `spawn_blocking` 线程,宿主 tokio 主循环不受阻。

### 4.4 安全与隔离

- 插件默认无直连网络（仅 manifest 白名单 `http.fetch`）；kv 按插件前缀隔离；wasmtime 资源限额（内存/燃料）；插件崩溃不影响宿主,可单独重启。
- 用户鉴权在宿主层：`TELEGRAM_ADMIN_ID` 等白名单 + manifest 声明的 env_keys 注入配置（env_keys 未声明的 env 对插件不可见）。

## 5. 决策策略（decider 插件）

决策阶段不再是"超时自动选第一条"的硬编码。任务创建时通过 `decision-strategy` 指定一个已注册的 decider 插件；未指定时用 manifest 标记 `default` 的 decider（出厂默认 `user-choice`）。

| decider | 行为 | 参数（params JSON） |
| --- | --- | --- |
| `decider-user-choice` | 永远返回 `await-user`：宿主把候选列表推给 frontend 展示,用户点选/确认；可配 `timeout_sec`（默认 120），超时交 `fallback` decider（默认 `decider-auto`） | `{"timeout_sec":120,"fallback":"decider-auto"}` |
| `decider-auto` | 按排序规则直接 `pick` 第一条（追更场景） | `{"prefer":"full-season|4k|share-owner","owner_allowlist":[]}` |
| `decider-ai` | 通过 http 调 LLM（OpenAI 兼容接口），按候选元数据决策并给出理由 | `{"model":"...","base_url":"...","api_key_env":"AI_API_KEY"}` |

`decision` variant：`pick(candidate-id) / await-user / reject-all(reason)`。宿主收到 `pick` 直接进入转存；`await-user` 则挂起并等 `confirm-candidate`（用户点选）或超时转 fallback。

## 6. 配置与凭据（.env 不进 git）

| key | 用途 | 来源 |
| --- | --- | --- |
| `PANSOU_BASE_URL` / `PANSOU_USER` / `PANSOU_PASSWORD` | search-pansou | `/opt/docker/pansou/.env` |
| `QUARK_COOKIE` | transfer-quark（自研核心） | Chrome F12，pan.quark.cn |
| `OPENLIST_URL` / `OPENLIST_TOKEN` / `OPENLIST_ROOT` | downloader-openlist | OpenList 设置页 |
| `JELLYFIN_URL` / `JELLYFIN_API_KEY` / `JELLYFIN_MEDIA_ROOT` | notifier-jellyfin | Jellyfin 控制台 |
| `TELEGRAM_BOT_TOKEN` / `TELEGRAM_ADMIN_ID` / `TELEGRAM_PROXY_URL` | frontend-telegram + 传输器 | BotFather / 代理 |
| `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` | decider-ai（可选） | 用户自备 |
| `MEDIA_ROOT` | 媒体库根（部署容器内 `/library`） | `/data/media/jellyfin` |
| `STATE_DIR` | SQLite 状态目录 | 本地 `./state` / 部署卷 |

### Telegram 出站代理（前置阻塞的落实）

- **代码层**：宿主 telegram 传输器原生支持 `TELEGRAM_PROXY_URL`（http/https/socks5，reqwest proxy），有代理自动走代理；本地开发直连不填即可。
- **本地开发**：用户本地网络可达 api.telegram.org，`cargo run` 直连测试,不依赖 250。
- **xuwe-250 部署**（后置,选一）：复用旧软路由 HomeProxy 作 HTTP 代理填 `TELEGRAM_PROXY_URL`（推荐）；或 250 上跑轻量代理容器（mihomo,订阅用户提供）；或 guyu 不部署 250。本轮不实测 250 连通性。

## 7. 工程布局（workspace）

```
Cargo.toml                     # Rust workspace（members = crates/*, extensions/*）
rust-toolchain.toml            # stable
wit/                           # WIT 接口（宿主 bindgen! 与插件 wit-bindgen 共享）
crates/
  wasm-abi/                    # WIT 宿主绑定 + 类型转换（wasmtime bindgen! 生成物）
  core/                        # 领域类型、管道状态机、插件注册表、整理规则（无 IO 重活）
  host/                        # wasm_host：引擎、SQLite、wasmtime 运行时、传输器、CLI
extensions/                    # 每个扩展 = 组件 crate + manifest.yaml（构建产物 .wasm 落 dist/extensions）
  search-pansou/
  validator-pansou/
  decider-user-choice/
  decider-auto/
  decider-ai/
  transfer-quark/
  downloader-openlist/
  notifier-jellyfin/
  frontend-telegram/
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
- Telegram 代理按 §6 三选一（推荐复用旧软路由 HomeProxy）。

## 9. 实施里程碑

- **M0（本轮）** 仓库重组 + workspace 骨架 + WIT 定稿 + 全部默认插件实现（含真实业务逻辑，迁自旧实现）+ host 骨架（CLI/配置/manifest 扫描/运行时/传输器）。本地验证：workspace 构建通过、插件编译出组件、`guyu --help` / `doctor`（插件加载自检）。
- **M1** 管道全通本地 e2e（凭据由用户本地 .env 提供）：`guyu on-demand 凡人修仙传` 走完 搜索→校验→决策→转存→下载→整理→通知。
- **M2** frontend-telegram 回环：`/OnDemand` 点选交互 + 进度推送（用户本地直连 TG 实测）。
- **M3** 追更订阅（缺集检测、定时、断点恢复）+ 异常链路（失效换链、Cookie 告警）。
- **M4** 250 部署（代理方案落地 + compose）+ `dingtalk_extension`（后置可选）。
- **M5** 文档收尾、旧代码清理。

## 10. 开放决策（均有默认值）

1. WASM 纯度：传输适配器留在宿主原生（推荐,同 v1）；100% WASM 化列为后置。
2. organizer（整理规则）插件化：首版宿主内置（命名规则已在旧实现里验证过），后置可拆。
3. 多集打包资源：首版只处理"单集文件"与"按文件名识别的多集目录"；压缩包依赖夸克会员云解压,后置。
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
- 每个 import 接口生成模块 `guyu::abi::{kv,http,log,filesystem,pipeline,types}`，trait 名 `Host`（纯类型接口也有空 `types::Host`，**必须实现**）
- 同步 ABI：Host trait 方法直接返回 WIT 对应 Rust 类型（`Option<T>`/`Result<T,String>`），**没有** `wasmtime::Result` 包装
- `wasmtime::Error` 不实现 `std::error::Error`，不能配 anyhow `context`，用 `map_err(|e| anyhow!(...))`
- 插件 guest 端（wit-bindgen 0.64）：import 接口经 `guyu::abi::{http,kv,log,filesystem,pipeline}` 模块访问；类型由 generate! 直接暴露在 crate 根（勿重复 `use guyu::abi::types::*`）
- 扩展目录下的 `src/bindings.rs` 是 wit-bindgen 生成物（gitignore 掉）

### A.4 插件能力边界

- 插件不能 spawn 进程/直连网络/访问宿主文件系统；网络仅 `http.fetch`（manifest `http_allowlist` 域名白名单；env 值里的 URL 域名宿主自动放行）
- 大文件字节搬运：`filesystem.download(url, headers, dest)`（宿主流式执行，dest 强制限制在 staging 目录内，返回字节数）
- 配置注入：宿主把 manifest `env_keys` 的值写入 kv：`kv.get("config")`（JSON map）与 `kv.get("env/<KEY>")`
- 插件调用在宿主 `spawn_blocking` 线程同步执行；插件内禁止 async
