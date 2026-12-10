# guyu-core

谷雨的宿主领域层，负责调度、扩展包清单和媒体库整理。HTTP 客户端与宿主共用 `guyu-api` 定义的任务、事件、配置与方案类型。`guyu-core` 继续提供这些类型的原有导入路径。

- `guyu-wasm-abi` 使用领域类型与 WIT 互转，`guyu` 使用领域逻辑编排任务。
- `TaskEvent` 是 WebSocket、SSE、webhook 共用的事件结构，可选字段缺失时在 JSON 中省略。
- `ExtensionKind` 有 8 个：`search`、`validator`、`decider`、`transfer`、`downloader`、`publisher`、`metadata`、`notifier`。`frontend` 已删除，接入方一律走宿主的 HTTP API。

## ABI

WIT 包仍是 `guyu:abi@0.1.0`，项目未发布，破坏性变更不升版本号：已删除 `pipeline` 接口、`frontend-extension` world 与 `task-event` / `message-event` / `action` 类型，并把 `task-request` 的单集字段 `episode` 改为目标集号集合 `episodes`（单集 `[100]`，多集 `[100, 101]`，空列表表示未指定）。旧扩展需要按新 WIT 重新构建后再安装；宿主加载旧组件时会得到 ABI 不兼容错误。旧的本地扩展目录里若残留 `kind: frontend` 的 manifest，加载会因 manifest 解析失败而中止，删除该扩展目录即可，`cargo run -p guyu-cli -- doctor` 可以验证。

`kernel` 是正在替换进来的调度契约：方案、产物、配置声明、能力批准，以及一个任务里多集的对外 JSON。项目未发布，这些类型会直接换掉现在的八阶段流水线，不另留旧接口，也不升 ABI 字符串。宿主引擎还没有改成调用它。

## 测试

```bash
cargo test -p guyu-core
```
