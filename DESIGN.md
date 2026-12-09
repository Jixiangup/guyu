# guyu 重构设计 v2 —— 全扩展化资源流转引擎

> 项目尚未发布。本轮直接替换原调度契约，ABI 标识仍为 `guyu:abi@0.1.0`。内核按方案调度，一次命令对应一项任务，集数在任务内分组记录。原契约见 [issue #5](https://github.com/Jixiangup/guyu/issues/5)。

> 状态：设计定稿 v2（2026-12-07 修订）。v1 定稿后按用户决策调整：**决策不再是"超时自动选"的硬编码,而是策略扩展**；搜索、校验、决策、转存、下载、通知**全部是 WASM 扩展**,编译为组件装入系统即可扩展。聊天平台不是扩展：宿主只暴露 HTTP/事件边界，Telegram 等接入方是外部进程（见 §2.1）。
> 配套背景：[.rules](.rules)、[deploy/xuwe-250/README.md](deploy/xuwe-250/README.md)（三件套部署信息）。

## 1. 目标

把整个工作区项目重写为 **guyu**：

- 宿主（`wasm_host`）是一个**纯编排引擎**：任务状态机、扩展注册/加载、SQLite、事件总线、HTTP 服务。宿主**不实现**任何具体业务能力，也**不内置**任何聊天平台。
- 业务由 **WASM 扩展**（组件模型）实现。10 个官方扩展沿用 8 种 `kind` 供宿主选择现有适配：
  - `search` 搜索源（PanSou、TG 资源机器人……）
  - `validator` 候选校验（链接有效性、规则过滤、排序）
  - `decider` 决策策略（用户点选 / 自动选择 / AI 智能）
  - `transfer` 转存（夸克 Cookie 转存……）
  - `downloader` 下载（OpenList、Aria2……）
  - `metadata` 剧集元数据（TMDb：已播出到第几集，用于补全缺集）
  - `publisher` 发布（宿主与媒体库不在同一台机器时，把成品送过去；OpenList 上传……）
  - `notifier` 媒体库通知（Jellyfin 扫描/验证……）
- 新增扩展 = 编译一个 `.wasm` 组件 + 写一个 `manifest.yaml` 放进扩展目录，宿主重启后注册，方案显式引用后才进入调度。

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
        Cap[宿主能力<br/>出站网络 / 暂存目录 / kv / log]
    end
    subgraph Extensions[extensions/*.wasm + manifest.yaml]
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
    RT <-->|WIT ABI| Extensions
    RT --> Cap
    Cap -->|经批准的 HTTP 域名| P[PanSou/夸克/OpenList/Jellyfin/LLM]
```

**关键判断**：
- 宿主**只做编排**，业务全在扩展。换搜索源/下载器/聊天平台不改宿主。
- 扩展内**没有循环、没有状态常驻**（状态在宿主 kv/SQLite），纯请求-响应，稳定可预测。
- 聊天平台的长轮询、TLS、代理、验签这些网络脏活都在宿主之外：接入方是独立进程，通过 HTTP API 边界与宿主交互，出网由接入方自己负责。

### 2.1 HTTP 边界与事件总线

宿主 = 编排引擎 + HTTP 服务。接口形状的唯一来源是 [`website/src/openapi/openapi.yaml`](website/src/openapi/openapi.yaml)，接入方怎么用见 `website/` 的「接入方开发指南」，这里只记设计决策。

- **入站**走 HTTP（`/api/v1/*`，Bearer token，每 token 固定窗口限流）；**出站**走事件：WebSocket 为主，SSE 为备，Webhook 可选，轮询兜底。四条通道共用同一个 `TaskEvent` 结构。
- 任务的状态、步骤进度和终态都发布到进程内**事件总线**，订阅者各自持有有界队列。队满时丢最旧的进度事件，阶段变更和终态事件不丢，慢订阅者不会拖垮引擎，也不会被断连。同一任务同一步骤内的进度更新做节流。
- 新连接先收到每个匹配任务的最新状态快照，再收增量。事件不做持久化回放，断线重连靠快照对齐，客户端必须容忍重复。
- Webhook 目标可由环境变量配置，也可运行时注册（落 SQLite）；只推状态变更和终态，请求体用 HMAC-SHA256 签名，失败退避重试后放弃，不影响任务。
- 决策交互也走这条边界：`decider-user-choice` 返回 `park` 后，宿主把可选候选随 `parked` 状态的事件推给订阅者，接入方展示并调 confirm 接口，多个接入方并发确认先到先得。

## 3. 方案调度与任务状态

方案按 `steps` 顺序引用已安装的扩展名。宿主只调度方案列出的步骤。`merge` 在方案中占一个位置，成员接收同一输入，须声明同一输入、产物类型和格式，产物按成员顺序合并。

方案从 `query` 起步。相邻步骤按 `input` 和 `output` 检查能否连接。`remote-files` 还要匹配前一步的 `produces` 与后一步的 `accepts`，方案保存时报告具体不匹配的步骤。发布扩展可把 `local-files` 转为 `library-files`，宿主先算好整理路径。方案省略发布时，宿主可在 `local-files` 末端或进入通知步骤前完成本地整理。

- 一次命令创建一个任务。`1-5` 是任务内的一组集数，方案步骤接收本次应处理的整组集数。每集各自记录状态与失败原因。
- 对外调度状态为 `queued`、`running`、`parked`、`partial`、`done`、`failed`、`cancelled`。部分集成功、部分集失败时为 `partial`。整步失败时，未完成的集记录该步的失败原因。重试只纳入失败集，已完成的集保持原状。
- 查询和事件使用同一套调度状态。`step` 标识扩展，客户端可用扩展 `label` 显示步骤。内部产物与凭据留在宿主。任务、候选与决策存入 SQLite，供恢复和查询。

## 4. 扩展机制（WASM 组件）

### 4.1 选型

- 运行时使用 **wasmtime** 的组件模型。官方扩展编译为 `wasm32-unknown-unknown`，经 `wasm-tools component new` 打包。
- 宿主和扩展共享 [WIT](wit/worlds.wit)。宿主以 `wasmtime::component::bindgen!` 生成绑定，扩展以 `wit-bindgen` 生成绑定。
- `extensions/<name>/` 的 `.wasm` 和 `manifest.yaml` 一起安装到 `dist/extensions/`。

### 4.2 Manifest 声明

10 个官方 manifest 采用 `ExtensionDeclaration`。`name`、`label`、`abi` 标识扩展，`input`、`output`、`produces`、`accepts` 描述方案中的连接，`needs` 请求宿主事实，`capabilities` 申请能力，`config` 声明配置项。宿主清单另带 `kind`，用于选择现有适配。可选的 `default` 是展示元数据。完整示例见 [扩展开发](website/src/content/docs/extensions.md)。

### 4.3 WIT 接口（v0.1.0）

宿主和扩展共享一个 `extension` world，导出 `run(input: step-input, ctx: call-context)` 和 `act(name, ctx)`。`run` 执行方案步骤，结果为 `done`、`skip`、`park` 或 `failed`。`done` 的产物与声明对齐。`act` 用于声明中的独立操作。`call-context` 携带配置 JSON、本次集号以及按 `needs` 提供的宿主目录。类型以 [WIT 定义](wit/types.wit) 为准。

调用同步执行，宿主把阻塞的扩展调用放在 `spawn_blocking` 线程。客户端点选、取消与重试由宿主 HTTP 层处理。

### 4.4 安全与隔离

- 能力需要 manifest 声明和宿主批准。`http.fetch` 的有效声明范围包括 `hosts` 与该扩展 `url` 类型配置的主机。用户批准只能收窄范围，保存或更改 URL 后，访问新主机前仍须显式批准。流式下载和上传还需对应的暂存能力。
- 暂存 `fs.stage.*` 能力按操作批准并约束于暂存目录。`kv.self` 也需要批准，宿主按扩展隔离键空间。`needs` 提供目录值，文件访问仍由能力控制。
- `GET /api/v1/extensions/{extension_id}/grants` 读取批准，`PUT` 整体替换。安装、更新 manifest、保存配置和选用方案均不会自动批准。

## 5. 决策策略（decider 扩展）

方案列出的 decider 负责选择候选。任务显式指定 `decision_strategy` 时可覆盖方案中的决策步骤。

| decider | 行为 | 参数（params JSON） |
| --- | --- | --- |
| `decider-user-choice` | 返回 `park`，由宿主发布候选并等待接入方确认。支持 `timeout_sec` 和显式的 `fallback` 策略 | `{"timeout_sec":120,"fallback":"decider-auto"}` |
| `decider-auto` | 按排序规则直接 `pick` 第一条（追更场景） | `{"prefer":"full-season|4k|share-owner","owner_allowlist":[]}` |
| `decider-ai` | 通过 http 调 LLM（OpenAI 兼容接口），按候选元数据决策并给出理由 | `{"model":"...","base_url":"...","api_key_env":"AI_API_KEY"}` |

策略选中候选后产出 `choice`，宿主继续调度方案。返回 `park` 时，宿主等待接入方确认或按策略处理超时。

## 6. 配置与凭据（.env 不进 git）

宿主维护全局配置及 `library-root`、`staging-dir` 等事实。扩展以 `config` 声明字段的类型、默认值和校验条件。宿主按扩展名和字段名保存值，将解析后的配置 JSON 传入 `call-context`。展示用字段由控制台消费。`secret` 字段不能声明默认值，扩展配置 API 省略其原文。

扩展配置和能力批准独立保存。替换配置不会批准任何能力，运维步骤见 [配置参考](website/src/content/docs/configuration.md)。

### 接入方负责出网

- 宿主**不再有任何聊天平台相关的配置**，也不负责任何聊天平台的出站代理。Telegram bot 等接入方是外部客户端进程，访问外部平台需要代理时，代理配在接入方进程上。
- 宿主只需让接入方访问到 `GUYU_LISTEN_ADDR`。默认 `127.0.0.1:5266` 只接受本机连接；跨机器时放在内网或隧道内，需要公网时前置反向代理做 TLS 与访问控制，不要直接暴露。
- 本地开发：宿主与接入方都在本机，接入方直连宿主即可，不依赖 xuwe-250。

## 7. 工程布局（workspace）

```
Cargo.toml                     # Rust workspace（members = crates/*, extensions/*）
rust-toolchain.toml            # stable
wit/                           # WIT 接口（宿主 bindgen! 与扩展 wit-bindgen 共享）
crates/
  wasm-abi/                    # WIT 宿主绑定 + 类型转换（wasmtime bindgen! 生成物）
  core/                        # 领域类型、调度契约、扩展注册表、整理规则（无 IO 重活）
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

- Compose：`/opt/docker/guyu`；镜像 multi-stage 构建（rsproxy.cn 加速 crates.io,构建时同时产扩展 .wasm）。
- 网络：容器可访问 pansou/openlist/jellyfin（内网直连）；挂载 `/data/media/jellyfin:/library`（读写）；`STATE_DIR` 持久卷。
- 扩展目录作为卷：`/opt/docker/guyu/extensions:/extensions`（宿主默认读 `dist/extensions/`，用 `EXTENSIONS_DIR` 指向容器内路径）。
- 宿主暴露的 HTTP 端口只开给接入方所在网段，不直接对公网（见 §6「接入方负责出网」）。

## 9. 实施里程碑

- **M0（本轮）** 仓库重组 + workspace 骨架 + WIT 定稿 + 全部默认扩展实现（含真实业务逻辑，迁自旧实现）+ host 骨架（配置/manifest 扫描/运行时）。本地验证：workspace 构建通过、扩展编译出组件、`guyu-cli doctor`（扩展加载自检）。
- **M1** 管道全通本地 e2e（凭据与能力批准由使用者提供）：`guyu-cli on-demand 凡人修仙传` 走完 搜索→校验→决策→转存→下载→整理→通知。
- **M2** HTTP/WS 事件边界 + 官方 Telegram bot：REST、WebSocket/SSE/Webhook 事件、点选交互经 confirm 接口；Telegram 部分是 `crates/telegram-bot/` 里的外部进程（jingzhe 长轮询 + `/xz` 区间下载 + 按钮交互，用户本地直连 TG 实测）。
- **M3** 追更订阅（缺集检测、定时、断点恢复）+ 异常链路（失效换链、Cookie 告警）。
- **M4** 250 部署（compose + HTTP 端口的网络边界）；钉钉等其它聊天平台作为外部接入方，后置可选。
- **M5** 文档收尾、旧代码清理。

## 10. 开放决策（均有默认值）

1. 聊天平台接入：留在宿主之外，作为 HTTP 客户端进程，宿主不内置任何传输器。官方 Telegram 接入方是 `crates/telegram-bot/`，其余平台按同一套 HTTP 边界自行实现。
2. organizer（整理规则）扩展化：首版宿主内置（命名规则已在旧实现里验证过），后置可拆。
3. 多集打包资源：zip 单集压缩包已支持（整理阶段解压出视频再入库，见 `guyu-core::organizer`）；rar/7z 需要外部工具，仍未支持。
4. 旧 `media-bot-legacy` 实现已删除：业务逻辑全部迁进 `extensions/` 下的扩展，仓库里不再保留旧代码。
5. decider-ai 的 LLM 端点/密钥由用户自备,未配置时该扩展仅注册不启用。

---

## 附录 A：工程实践备忘（2026-12-07 首轮落地经验，后续会话必读）

### A.1 工具链版本（已锁定的组合）

- rustc 1.99 / cargo 1.102（huacnlee 分叉，默认 rsproxy 加速）
- `rustup target add wasm32-wasip2 wasm32-unknown-unknown`
- 扩展构建：`cargo build --target wasm32-unknown-unknown` + `wasm-tools component new`（见 `scripts/build-extensions.sh`）。**不要**用 cargo-component 默认打包：其 WASI 适配器导出会让 wasmtime 51 实例化报 `get-environment has the wrong type`；扩展不需要 WASI（能力全由宿主注入）
- 宿主运行时 `wasmtime = "51"`（稳定版，勿升 52-rc）
- 扩展端 `wit-bindgen = "0.64"`
- `wasm-tools` 1.264 已无 `wit` 子命令；WIT 校验用与 wasmtime 51 同版本的 `wit-parser = "=0.263"` 写小工具（本会话用 /tmp/witcheck 临时 crate）

### A.2 WIT 语法兼容性（wasmtime 51 内嵌 wit-parser 实测）

- ✅ 目录形式 WIT 包：每个 `.wit` 文件声明同一 `package guyu:abi;`
- ❌ **variant case 不支持命名字段/多字段 payload**（`pick(candidate-id: string)` 报 expected ')'）；多字段必须包 record：`send-message(message-action)`
- ❌ 接口内 `use types.{a, b}` 引入的名字不能与函数同名（`task-status` 冲突 → 改名 `get-status`）
- ⚠️ 接口文件开头的 `///` doc comment 会挂到 package 上，多文件重复声明报错；一律用 `//`
- ✅ `use` 在 world/interface 内可用；world 的 export 函数参数类型用 use 引入的短名（不要用 `types.search-query` 限定路径）

### A.3 wasmtime 51 bindgen 宿主 API（与旧教程不同！）

- `extension` world 的绑定类型为 `Extension`。宿主通过 `Extension::add_to_linker` 注册导入，再通过 `Extension::instantiate` 实例化组件。
- 每个 import 接口生成模块 `guyu::abi::{kv,http,log,filesystem,types}`，trait 名 `Host`（纯类型接口也有空 `types::Host`，**必须实现**）
- 同步 ABI：Host trait 方法直接返回 WIT 对应 Rust 类型（`Option<T>`/`Result<T,String>`），**没有** `wasmtime::Result` 包装
- `wasmtime::Error` 不实现 `std::error::Error`，不能配 anyhow `context`，用 `map_err(|e| anyhow!(...))`
- 扩展 guest 端（wit-bindgen 0.64）：import 接口经 `guyu::abi::{http,kv,log,filesystem}` 模块访问；类型由 generate! 直接暴露在 crate 根（勿重复 `use guyu::abi::types::*`）
- 扩展目录下的 `src/bindings.rs` 是 wit-bindgen 生成物（gitignore 掉）

### A.4 扩展能力边界

- 能力由宿主接口实现并校验，具体边界见 §4.4。
- 大文件通过 `filesystem.download` 和 `filesystem.upload` 由宿主流式搬运，暂存路径受限。
- 配置随 `call-context.config-json` 传入，`kv.self` 用于扩展自己的状态。
