---
name: axum
description: 开发、审查或排查使用 Axum 的 Rust HTTP 服务，包括 JSON API、Webhook、Router、State、extractor、Tower 中间件和路由测试。不用于仅调用第三方 HTTP API 的客户端代码。
---

# Axum

## 开始前

1. 读取目标 crate 和工作区的 `Cargo.toml`、`Cargo.lock`，确认 `axum`、`tower`、`tower-http` 的实际版本和启用的 features。需要核对 feature 来源时，在 Rust 工作区运行 `cargo tree -p <crate> -e features -i axum`；若有多个版本，用 `axum@<version>` 消除歧义。
2. 查看现有路由组装、状态注入、错误映射和测试。以已解析版本的源码或 docs.rs 文档为准；本技能以 Axum 0.8 为例，不把新版语法套到老版本，也不顺手升级依赖。
3. 在本仓库新增或修改自建 HTTP 路由前，先读[项目 HTTP 接口规范](../../rules/http-api-conventions.md)。路径、方法、状态码、响应格式和分页以该规则为准；对接第三方 Webhook 时也要核对对方的回调契约，不自行改变对方要求的行为。

## 实现

- **路由和状态**：在入口组合子路由，用 `nest` 加前缀、用 `merge` 合并同层路由。`Router<AppState>` 表示还缺 `AppState`；统一注入后才把 `Router<()>` 交给 `axum::serve` 或测试。用 `State` 取共享客户端或服务，按需用 `FromRef` 提取子状态；请求级身份等数据放在请求扩展中，不写进共享状态。
- **Handler 和 extractor**：handler 负责解析、调用业务层和映射响应，不在其中重复业务逻辑。`State`、`Path`、`Query` 这类只读请求元数据的 extractor 在前；`Json`、`String`、`Request` 等消费请求体的 extractor 至多一个且放末尾。不要持有同步锁跨 `.await`，也不要在异步 handler 直接执行阻塞 I/O。
- **错误**：复用项目的错误类型，通过 `IntoResponse` 映射业务错误。需要统一 JSON 错误格式时，单独处理 extractor rejection、路由未匹配、方法不支持和中间件提前返回；handler 的错误类型不会自动覆盖这些路径。保留协议所需响应头（如 `405` 的 `Allow`），不要向客户端泄露内部错误或在日志里记录凭据、完整请求体。
- **中间件**：先注册路由，再应用 `layer` 或 `route_layer`；受保护路由单独组装并测试覆盖范围。用 `ServiceBuilder` 显式组织顺序；对返回 `Service::Error` 的层，在其外侧把错误转换为 HTTP 响应。按实际负载配置请求体限制和超时，不为绕过报错无条件取消限制。
- **运行边界**：复用项目的 Tokio 运行时和关闭信号；新服务用 `TcpListener` 与 `axum::serve`，需要时接 `with_graceful_shutdown`。监听地址应遵循部署配置；本地开发不要默认对外开放管理接口。

## 验证

- 用实际组装、已注入状态的 `Router` 做集成测试：在目标 crate 的 `tests/` 中用 `tower::ServiceExt::oneshot` 发请求，无需监听端口；`tower` 需要 `util` feature。断言状态、关键响应头和响应体，不只断言 handler 被调用。
- 按变更覆盖正常请求、输入 rejection、错误映射、中间件顺序和权限边界；对未知路径和已知路径上的不支持方法分别断言。
- 在 Rust 工作区运行 `cargo fmt --all -- --check` 和 `cargo test -p <crate>`。涉及实际监听、反向代理或关闭行为时，另做对应的集成验证；路由测试不能代替它们。

遇到 `Handler` trait 报错、路由匹配异常、状态注入或中间件问题时，读[常见问题排查](references/troubleshooting.md)。
