# guyu-core

谷雨的领域类型层：任务阶段、候选、请求、统一事件 `TaskEvent`、扩展 manifest 与媒体库整理规则。

- **只有业务类型**，不含任何聊天平台或 HTTP 的形状。
- 被 `guyu-wasm-abi`（与 WIT 互转）和 `guyu`（宿主）依赖。
- `TaskEvent` 是 WebSocket、SSE、webhook 共用的事件结构，可选字段缺失时在 JSON 中省略。
- `ExtensionKind` 有 8 个：`search`、`validator`、`decider`、`transfer`、`downloader`、`publisher`、`metadata`、`notifier`。`frontend` 已删除，接入方一律走宿主的 HTTP API。

## ABI

WIT 包仍是 `guyu:abi@0.1.0`，项目未发布，本次删除 `pipeline` 接口、`frontend-extension` world 与 `task-event` / `message-event` / `action` 类型时没有升版本号。旧的本地扩展目录里若残留 `kind: frontend` 的 manifest，宿主加载时会因 manifest 解析失败而中止，删除该扩展目录即可，`cargo run -p guyu-cli -- doctor` 可以验证。

`kernel` 是正在替换进来的调度契约：方案、产物、配置声明、能力批准，以及一个任务里多集的对外 JSON。项目未发布，这些类型会直接换掉现在的八阶段流水线，不另留旧接口，也不升 ABI 字符串。宿主引擎还没有改成调用它。

## 测试

```bash
cargo test -p guyu-core
```
