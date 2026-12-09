# 类型建模

本文件是仓库类型建模约定的唯一来源。`.rules` 的「类型建模」章节引用它，技能、用户文档和代码注释只引用，不复制条款。

## 判定

一个字段该不该用枚举，看取值集合是否由代码定义且封闭，不看它长得像不像状态。

| 取值来源 | 用什么 | 例子 |
| --- | --- | --- |
| 代码里写死、新增值必须改本仓库 | enum，配 `#[serde(rename_all = "snake_case")]` | `TaskStage`、`RunStatus`、`ItemStatus`、`MediaKind` |
| 外部输入、扩展自定义、未来会增长 | `String` | 标题、候选来源、方案名、扩展名 |
| schema 不固定、透传给扩展的载荷 | `String`，文档标明不透明 | `params`、`meta`、`items_json` |
| 标识符、路径、URL、给人看的消息 | `String` 或专用 newtype | 任务 id、文件路径、错误消息 |

判据：新增一个取值必须同时改 match、文档和前端，它就是枚举；新增取值不需要改本仓库代码，它就是 `String`。不要把 id、URL 包成单变体枚举；需要区分语义时用 newtype（`struct TaskId(String)`），不用 enum。

## 建模

- 一个概念一个类型，一个类型一个 wire 名。同一个概念不允许 enum 与 `String` 并存，也不允许同一个语义在两个 crate 各建一份。
- wire 名由 serde 决定：`#[serde(rename_all = "snake_case")]`。不要在 serde 之外再维护一套字符串映射；确需 `as_str()`（SQL、日志、错误文案）时，它必须与 serde 输出一致，并用测试锁住：遍历 `ALL`，断言序列化结果等于 `as_str()`。
- 取值清单只写一次：`const ALL: [Self; N]`；`FromStr`/`parse` 从 `ALL` 派生，不写第二个 match。
- 能穷尽就穷尽：内部 match 不写 `_ =>` 兜底。需要兜底说明“还有别的值”，那就先回答那个值是什么；回答不出来，说明类型建错了。
- 派生判断写成方法（`is_terminal()`、`is_running()`），不在调用点重复 `matches!`。
- 派生状态只有一个计算入口。由多个字段归纳出的状态（例如分集聚合出的 `partial`），在领域层用一个函数产出，不在各个构造点各算一遍。
- 分层语义不同就分层建模。事件流的调度状态和列表视图的聚合状态如果取值集合不同，分别命名（如 `ScheduleStatus` 与 `RunStatus`），不共用一个字段名，也不用文档注释解释差异。

## 边界

- 入站（HTTP query、JSON、数据库、WIT）必须校验：解析失败返回带原值的错误，由调用方转成 400 或带上文的上层错误。禁止 `unwrap_or(默认值)` 静默降级，也不要把未知值映射成某个合法状态。
- 出站不允许产生“未知”变体。需要向前兼容时，只在入站方向保留 `Unknown(String)` 之类变体，并保证能还原原文；不把这种变体写进对外契约。
- wire 名是契约：改变体名、改 rename 规则、加值都是破坏性变更。加值要同步 `ALL`、`crates/extension-api/wit/`、API 文档、CLI 与前端，并按 `.rules` 的 WIT 小节写 abi 迁移方式。
- 数据库列存字符串没问题，但读写只经过 enum 的 serde/parse，不把 `"running"` 这类字面量散落在 SQL 和 handler 里。过滤条件接受 enum，`as_str()` 收口到一个地方；query 参数校验用同一套 `FromStr`，不新写白名单。
- 状态必须是显式事实，不得从 `message` 文本反推。存量实现里已有的推导随内核切换移除，不得新增。
- 跨边界转换（DB 行、WIT 记录、HTTP DTO）只做机械映射；映射失败要能让调用方区分“数据坏了”和“业务失败”，不能合并成同一个错误。

## 例外

`params`、`meta`、`items_json` 这类透传给扩展的 JSON 是刻意不透明的，保持 `String`。字段文档要写清由谁解析、schema 在哪、未知字段如何处理。

## 自检

- `rg '(status|stage|kind|role|mode): String' crates` 只应命中不透明载荷和数据库原始列。
- 新增或修改枚举后跑一致性测试：`ALL` 全量序列化/反序列化往返，且 serde 输出等于 `as_str()`。
- 新增 query 参数取值校验前先找已有 enum，不新写 `matches!` 白名单。
- 改动类型后跑 `cargo test --workspace`，涉及 WIT 时再跑 `cargo test -p wasm-abi`。
