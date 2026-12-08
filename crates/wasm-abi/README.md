# guyu-wasm-abi

WIT（`guyu:abi@0.1.0`）的宿主端绑定，以及 `guyu-core` 本地类型与各 world 生成类型之间的 `From` 转换。

- 每个扩展 kind 对应一个 world：`search`、`validator`、`decider`、`transfer`、`downloader`、`publisher`、`metadata`、`notifier` 共 8 个，定义见仓库根的 `wit/worlds.wit`。
- 扩展端用 `wit-bindgen` 生成 guest 绑定，两端共享同一份 WIT。
- 不要直接依赖 `bindgen!` 生成的类型做业务逻辑，业务代码只用 `guyu-core` 的类型。
- 宿主不再提供 `pipeline` 导入能力：扩展不能反向驱动任务，任务入口只有宿主的 HTTP API。

## 验证

```bash
cargo build -p guyu-wasm-abi
cargo run -p guyu-cli -- doctor   # 能加载全部扩展即说明 ABI 一致
```
