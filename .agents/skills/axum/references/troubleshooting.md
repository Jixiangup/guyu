# Axum 常见问题排查

以下用 Axum 0.8 举例。排障前先确认目标 crate 的实际版本和 features；旧版项目应查对应版本文档。

| 症状 | 先检查什么 |
| --- | --- |
| `the trait bound … Handler<…> is not satisfied` | 确认函数为 `async`、返回值实现 `IntoResponse`、状态类型一致、消费请求体的 extractor 在最后。检查是否把同步锁守卫或其他 `!Send` 值保留到了 `.await` 之后。可临时用 `#[axum::debug_handler]` 获取更直接的错误（需要 `macros` feature）。 |
| `serve` 或 `oneshot` 的服务类型不匹配 | 确认最终类型为 `Router<()>`。对组合失败的 `nest` 或 `merge`，先核对两边待注入状态类型，不要用 `Extension` 掩盖状态接线错误。若报错出现同名但不兼容的类型，用 `cargo tree -d` 查重复的 `axum`、`http` 或 `http-body`，再定位依赖来源。 |
| 启动时路由注册 panic，或路径意外返回 404 | Axum 0.8 的参数和通配符用 `/{name}`、`/{*rest}`，不要沿用 0.7 的 `/:name`、`/*rest`。检查重复注册、`nest` 拼接后的实际路径、尾部斜线和通配符不匹配空段的行为。未知路径与已知路径不支持请求方法是两条不同的错误路径。 |
| 中间件没执行，或执行顺序反了 | 检查 `layer` 是否在对应路由注册之后、是否对正确的子路由组生效。直接连续调用 `Router::layer` 时最后加的层先收到请求；`ServiceBuilder` 内第一层先收到请求。`route_layer` 只覆盖匹配到的路由；需要在路由匹配前改写 URI 时，不要用 `Router::layer`。 |
| `from_fn` 无法提取 `State`，或 handler 读不到 `Extension` | 需要共享状态的函数中间件改用 `from_fn_with_state`。请求级数据通过 `request.extensions_mut().insert(...)` 写入，确认生产该值的中间件先于消费者执行且覆盖了目标路由。 |
| 坏请求没有返回项目约定的错误结构 | 先确认失败来自 extractor、业务、路由还是中间件。对 `Json` 等可接收 `Result<Extractor, Rejection>` 并显式转换；多个 handler 需要同一规则时，再提取共用的 extractor 或映射逻辑。测试缺少 `Content-Type`、JSON 格式错误、字段类型错误和超限请求，按项目契约断言，不直接照搬 Axum 的默认 rejection。 |

## 上游文档

以下链接固定到 0.8.8，仅作 0.8 系列参考；查具体 API 时替换成项目解析到的版本。

- [Router：状态、组合与 fallback](https://docs.rs/axum/0.8.8/axum/struct.Router.html)
- [Extractors：顺序与 rejection](https://docs.rs/axum/0.8.8/axum/extract/index.html)
- [Middleware：顺序、状态和错误处理](https://docs.rs/axum/0.8.8/axum/middleware/index.html)
- [Handler：编译错误排查](https://docs.rs/axum/0.8.8/axum/handler/index.html)
