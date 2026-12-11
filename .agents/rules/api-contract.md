# HTTP 契约与客户端同步

本文件是「宿主实现、`guyu-api`、`guyu-client`、OpenAPI 文档与仓库内客户端」这五者如何保持一致的唯一约定来源。[HTTP 接口规范](http-api-conventions.md) 负责单个接口的形状（路径、状态码、错误结构、分页、批量），[类型建模](type-modeling.md) 负责字段类型；本文件负责它们之间的同步义务和校验方式。

## 事实来源与权威关系

- 宿主 handler（`crates/guyu/src/http/`）是接口**行为**的唯一事实来源。文档与实现冲突时，先确认实现是否符合本意：符合就修 `website/src/openapi/openapi.yaml` 和 `crates/api`，不符合就修实现。禁止只改一边就合入。
- `crates/api` 是 wire 类型的唯一 Rust 定义。宿主在 HTTP 边界把内部记录转换成这些类型；`guyu-client` 直接复用它们，不另建同名结构。
- `website/src/openapi/openapi.yaml` 是实现的机器可读投影，不是独立设计稿。允许先写 OpenAPI 确定形状，但合并前必须以实现校准，且在同一提交内完成。禁止「实现先合、文档下个 PR 补」。
- 一个概念只能有一份 Rust 类型。宿主 handler 禁止自建与 `guyu-api` 同义的请求/响应结构（历史遗留按「债务」一节处理）。

## 变更扇出

改动下列任一项时，同一提交内必须处理右侧全部内容：

| 改动 | 同提交处理 |
| --- | --- |
| 路径、方法、状态码 | handler、OpenAPI operation、`guyu-client` 方法、宿主 HTTP 测试 |
| 请求/响应字段 | `guyu-api` DTO、handler 转换、client 方法参数、OpenAPI schema、wire 往返测试 |
| 字段可选性与默认值 | `serde` 属性、OpenAPI `required` / `default`、client 侧省略规则 |
| 错误 `code` | handler 产生点、OpenAPI 错误表、client 错误映射、测试 |
| 新增端点 | 以上全部，外加至少一个「`guyu-client` 经真实 router」的集成测试 |
| 批量、SSE、webhook 端点 | 与普通端点相同，不得只存在于 handler |

## 端点完成定义

新增或修改端点，以下全部满足才算完成：

1. 路由与 handler，含鉴权、限流、错误码。
2. `guyu-api` 的请求/响应类型，能表达所有字段，包括可选字段和「清空」语义。
3. `guyu-client` 方法，含路径、参数编码与错误映射。确实不需要客户端调用的端点（例如探针、只给外部系统配置的回调）在 OpenAPI operation 上写 `x-client: none` 并说明理由。客户端方法覆盖由评审按本节核对，脚本不代劳。
4. OpenAPI 的 path、method、schema、错误 code、示例。
5. 仓库内客户端已迁移到共享类型；未迁移的登记为债务。
6. 测试：wire 往返、client 单测、至少一个 client-through-router 用例。
7. `python3 scripts/check-api-contract.py` 通过。

## 仓库内客户端

- `console`、`cli`、`telegram-bot` 访问宿主一律经 `guyu-client`，并直接复用 `guyu-api` 的 DTO。
- 禁止在客户端出现 `/api/v1/...` 字面量、本地 DTO 副本（如自定义 `TaskView`、`Page<T>`）、手写 JSON 字段名。
- CLI 是同步阻塞模型，由 `guyu-client` 提供 blocking 入口；入口就绪前按债务登记，不得扩大例外范围。
- 新客户端接入前先补 `guyu-client` 方法，不在客户端里直接拼 `reqwest` 请求。
- `console` 目前是参照实现：所有调用经 `guyu_client::Client`，状态与 UI 层不感知 HTTP。

## OpenAPI 文档

- 每个 operation 写全 path、method、summary、tags、request/response schema、全部业务状态码与错误 code。
- 与 `guyu-api` 对应的 schema 必须写 `x-rust-type: guyu_api::<类型名>`，脚本据此比对字段与必填性。schema 的 `required` 必须和 Rust 侧实际是否省略一致：请求类型里带 `#[serde(default)]` 的字段可不填，响应类型里只有 `skip_serializing_if` 的字段才会缺省。
- OpenAPI 不得描述未实现的路由；实现新增路由必须同提交补 operation。
- SSE 用 `text/event-stream`，写清事件名与载荷 schema。
- 修改后跑 `npx @redocly/cli lint website/src/openapi/openapi.yaml` 与 `bun run check`。

## 债务与例外

`scripts/api-contract-allowlist.json` 记录两种放行，二者都不许拿来给新代码开脱：

- `debt`：临时欠账。必须有 `reason` 和 `issue`，只减不增。修复时在同一次变更里删除条目。
- `exempt`：设计例外。必须写清为什么这条检查本来就不适用；新增条目要在评审里说明，并优先改成 OpenAPI 的 `x-client: none` 这类就近表达。

条目按「检查名 + 定位键」精确匹配，不允许整个文件或整个 crate 一刀切。脚本会同时检查条目是否已失效：违规已不存在但条目还在，同样报错。CI 用 `python3 scripts/check-api-contract.py --forbid-new-debt --base-ref=origin/<基线分支>` 对比基线分支，新增 `debt` 条目会被拒绝；`exempt` 新增需在评审里说明。

## 自检

```sh
python3 scripts/check-api-contract.py
cargo test -p guyu-api -p guyu-client -p guyu
npx @redocly/cli lint website/src/openapi/openapi.yaml
```

`check-api-contract.py` 覆盖：

- **route-parity**：`crates/guyu/src/http.rs` 的路由集合与 OpenAPI `paths` 的路径和方法必须一致。
- **dto-fields**：带 `x-rust-type` 的 schema 与对应 Rust 类型的字段名、必填性双向一致。
- **schema-types**：对象与枚举 schema 必须带 `x-rust-type`，指向的类型必须真实存在；确实没有对应 Rust 类型的写 `x-rust-type: none` 加 `x-rust-reason`。
- **operation-docs**：每个 operation 有 tags、summary 和至少一个错误响应。
- **path-conventions**：公开路由只允许 `/healthz` 与 `/api/v1/*`。
- **client-violation**：`crates/cli`、`crates/telegram-bot`、`crates/console` 里不得出现 `/api/v1` 字面量或本地 DTO 副本。

脚本依赖 PyYAML：`python3 -m pip install pyyaml`。

## 与 1.0 前变更政策的关系

接口契约仍适用 [1.0 前变更政策](../../.rules#10-前的变更政策)：直接改当前契约，不做旧字段别名、旧路由兼容或双读双写。本文件不增加兼容义务，只要求「改一次就改全」。
