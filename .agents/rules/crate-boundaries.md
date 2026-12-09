# Rust crate 边界与发布约定

## 依赖方向

| 层 | 职责 | 仓库内依赖 |
| --- | --- | --- |
| `guyu-api` | 公开的 HTTP 和事件模型、请求和响应 | 可跨目标的基础类型和序列化 |
| `guyu-client` | HTTP 调用、鉴权、分页、错误和 SSE | `guyu-api` |
| 宿主核心和宿主 | 领域编排、持久化、文件操作、Wasmtime 服务 | `guyu-api` 和宿主专用实现 |
| `console` | GPUI UI、会话生命周期、操作系统和浏览器集成 | `guyu-client`、`guyu-api`、`gpui-kit` |

- HTTP、SSE 对外模型由 API 层拥有，宿主在边界把内部记录转换成公共 DTO。客户端直接使用同一类型。宿主领域代码需要同一语义类型时引用或显式重导出。通用共享类型的归属由使用场景决定，核对[类型建模](type-modeling.md)和[HTTP 约定](http-api-conventions.md)。
- 公开模型依赖可移植的序列化和数据类型。鉴权、请求超时和重连属于客户端或应用的传输策略。GPUI、Wasmtime、SQLite 和媒体文件操作曾被带入客户端依赖图时，将用到的公共契约移到其独立 owner。
- 提议拆 crate 时说明生命周期、至少一个真实调用方、测试或发布目的以及依赖方向。控制台壳、功能和共享控件的具体分层见 [GPUI 控制台约定](gpui-console.md)。

## crates.io 与兼容

- 新增内部应用或实验 crate 时显式设置 `publish = false`。拟发布的库声明 `description`、`repository`、`readme`、`rust-version`、许可证和公开入口。发布路径依赖声明 `version`，依赖先于使用方发布。发布范围和版本在发行计划中确认。
- 把被支持的 API 集中在公开入口。行为对象使用构造方法与读取方法，公开的 wire 类型记录字段、默认值、省略规则和单位。迁移时同一类型可保留兼容重导出。变更 Serde 字段或枚举、Cargo feature 或 Rust 公开接口时，核对 SemVer、现有消费者和 OpenAPI，添加对应往返或接口用例。
- 检查 `cargo tree` 的默认与目标 feature 图。用锁定依赖运行 crate 测试和 rustdoc。发布前核对 `cargo package --list` 的打包清单，并用发布计划中的依赖版本执行 `cargo package` 与 `cargo publish --dry-run`。新命名库依赖还未在 crates.io 上可解析时，先验证底层 crate 的产物，记录依赖顺序后再从 registry 验证上层。
- 任何用户文档中的 `cargo ... -p <package>` 都以 `Cargo.toml` 的 `[package].name` 为准。需要选择二进制时再用 `--bin <binary>`，并从用户会进入的目录实际运行一次。
