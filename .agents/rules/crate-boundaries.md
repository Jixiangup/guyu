# Rust crate 边界与发布约定

## 依赖方向

| 层 | 职责 | 仓库内依赖 |
| --- | --- | --- |
| `guyu-api` | 公开的 HTTP 和事件模型、请求和响应；已发布 | 可跨目标的基础类型和序列化 |
| `guyu-client` | HTTP 调用、鉴权、分页、错误和 SSE；已发布 | `guyu-api` |
| `guyu-extension-api` | 扩展作者的 ABI SDK：`Extension` trait、`register_extension!`、WIT 与 guest 绑定；已发布 | 无（`wit-bindgen`） |
| `guyu-ui` | 控制台共享界面组件与页面骨架，保持社区界面风格统一；已发布 | 无（`gpui-kit`） |
| 宿主核心和宿主 | 领域编排、持久化、文件操作、Wasmtime 服务 | `guyu-api` 和宿主专用实现 |
| `console` | GPUI UI、会话生命周期、操作系统和浏览器集成 | `guyu-client`、`guyu-api`、`guyu-ui`、`gpui-kit` |
| `cli` | 命令行客户端：点播提交、跟踪、`doctor` 自检 | `guyu-client`、`guyu-api`、`guyu-core`、宿主（`doctor` 本地自检） |
| `telegram-bot` | Telegram 入口，业务全部走宿主 HTTP | `guyu-client`、`guyu-api`、`guyu-core` |

- HTTP、SSE 对外模型由 API 层拥有，宿主在边界把内部记录转换成公共 DTO。客户端直接使用同一类型。宿主领域代码需要同一语义类型时引用或显式重导出。通用共享类型的归属由使用场景决定，核对[类型建模](type-modeling.md)、[HTTP 约定](http-api-conventions.md)和[HTTP 契约与客户端同步](api-contract.md)。
- 公开模型依赖可移植的序列化和数据类型。鉴权、请求超时和重连属于客户端或应用的传输策略。GPUI、Wasmtime、SQLite 和媒体文件操作曾被带入客户端依赖图时，将用到的公共契约移到其独立 owner。
- 扩展与宿主的 ABI 只有一份：WIT 在 `crates/extension-api/wit/`。宿主侧绑定（`guyu-wasm-abi`，不发布）和扩展侧（`guyu-extension-api`）都读这一份，禁止在别处复制 WIT。
- 控制台的共享控件放 `guyu-ui`，控制台只组合它和 GPUI Kit；`guyu-ui` 不得依赖 `guyu-api`、`guyu-client` 或宿主 crate。控制台壳、功能和共享控件的具体分层见 [GPUI 控制台约定](gpui-console.md)。
- 仓库内客户端访问宿主的唯一通道是 `guyu-client`：`console`、`cli`、`telegram-bot` 都复用它的 `Client` 和 `guyu-api` 的 DTO，不硬编码 `/api/v1` 路径、不复制同名结构。CLI 的同步调用由 `guyu-client` 的 blocking 入口提供。存量例外只登记在 `scripts/api-contract-allowlist.json`，见 [HTTP 契约与客户端同步](api-contract.md)。
- 提议拆 crate 时说明生命周期、至少一个真实调用方、测试或发布目的以及依赖方向。

## crates.io 与兼容

- 默认不发布：根清单写 `[workspace.package] publish = false`，每个 crate 在清单里继承 `publish.workspace = true`。只有要发布到 crates.io 的库单独写 `publish = true`。当前发布集合是 `guyu-api`、`guyu-client`、`guyu-extension-api`、`guyu-ui`；其余（宿主、CLI、Telegram bot、控制台、WASM 宿主绑定、全部官方扩展）都随默认值不发布。
- 新增可发布库必须同时满足：只依赖其它可发布库或 crates.io 上可解析的版本；写齐 `description`、`repository`、`readme`、`rust-version`、许可证和公开入口；开启 `#![deny(missing_docs)]`；`cargo publish --dry-run` 能列出干净产物。发布集合或依赖关系变化时，同步本节表格、根清单和 `scripts/check-crate-boundaries.py` 的期望值。
- 改变发布集合只应发生在发行计划里。把被支持的 API 集中在公开入口。行为对象使用构造方法与读取方法，公开的 wire 类型记录字段、默认值、省略规则和单位。变更 Serde 字段或枚举、Cargo feature 或 Rust 公开接口时，遵循[项目的 1.0 前变更政策](../../.rules#10-前的变更政策)，核对 SemVer 和现有消费者，更新受影响的 OpenAPI，并为当前契约添加对应的往返或接口用例。
- 发布路径依赖声明 `version`，依赖先于使用方发布。检查 `cargo tree` 的默认与目标 feature 图。用锁定依赖运行 crate 测试和 rustdoc。发布前核对 `cargo package --list` 的打包清单，并用发布计划中的依赖版本执行 `cargo package` 与 `cargo publish --dry-run`。新命名库依赖还未在 crates.io 上可解析时，先验证底层 crate 的产物，记录依赖顺序后再从 registry 验证上层。
- 任何用户文档中的 `cargo ... -p <package>` 都以 `Cargo.toml` 的 `[package].name` 为准。需要选择二进制时再用 `--bin <binary>`，并从用户会进入的目录实际运行一次。
