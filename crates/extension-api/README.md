# guyu-extension-api

Guyu 官方扩展的 Rust SDK（guest 端）。它把 `wit-bindgen` 生成的 WASM 组件绑定包装成稳定接口：
扩展作者只需实现 `Extension` trait 并用 `register_extension!` 注册类型，不必直接接触 WIT 生成代码。

## 与宿主的分工

- 本 crate 运行在扩展（wasm32）一侧，负责实现 `guyu:abi` 的 `run` / `act` 导出，并重导出
  `abi`（`http`、`kv`、`log`、`lock`、`clock`、`filesystem`、`types` 等宿主能力）。
- 宿主侧的绑定在 `guyu-wasm-abi` crate：它用 `wasmtime::component::bindgen!` 从
  同一份 WIT（`crates/extension-api/wit/`）生成加载代码。两端共享这份 WIT，
  ABI 版本为 `guyu:abi@0.1.0`。
- `bindings` 模块是 `#[doc(hidden)]` 的内部细节，扩展作者不要依赖它；请只使用
  本 crate 的公开导出。
- `task-request` 用 `episodes: list<u32>` 表示任务目标集号集合；不再提供单集
  `episode` 字段。扩展接收完整目标集时使用 `CallContext.episodes`，单集搜索查询仍用
  `SearchQuery.episode`。

## 最小扩展

`Cargo.toml`：

```toml
[package]
name = "guyu-my-extension"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
guyu-extension-api = "0.1"
```

`src/lib.rs`：

```rust
use guyu_extension_api as guyu;

use guyu::abi::log;
use guyu::abi::types::StepInput;
use guyu::{CallContext, StepResult};

struct MyExtension;

impl guyu::Extension for MyExtension {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _context: CallContext) -> Result<StepResult, String> {
        let StepInput::Query(query) = input else {
            return Ok(StepResult::Failed("只接受 query".to_string()));
        };
        log::info(&format!("搜索 {}", query.title));
        Ok(StepResult::Skip)
    }
}

guyu::register_extension!(MyExtension);
```

`act` 有默认实现（返回“不支持操作”），扩展没有独立操作时不需要写。宿主每次调用都会
新建扩展实例，所以 `new()` 里不要读取宿主能力（`kv` 等），在 `run` / `act` 内读取即可。

metadata 扩展返回 `media-info`：`status` 区分命中与确认无匹配，`source` / `media-id` 是稳定来源标识，
`title` / `year` / `overview` / `poster-url` 用于展示，`latest-aired` / `aired` 供自动补全算缺集。
电影查询返回同样的记录，集数字段为空。

`lock` 提供扩展内的命名互斥锁：`acquire(name)` 在已被其他调用持有时阻塞，`release(name)`
显式释放；调用结束（包括 trap）时宿主自动释放该调用持有的锁。它可以用来串行化 token
轮换这类先读后写的跨调用操作。`clock.now-ms()` 返回 Unix 毫秒时间，供签名请求使用。

## 构建并验证组件

扩展以 `wasm32-unknown-unknown` 编译（不依赖 WASI），再用 `wasm-tools` 转成组件：

```console
rustup target add wasm32-unknown-unknown
cargo install wasm-tools

cargo build --release --target wasm32-unknown-unknown
wasm-tools component new \
  target/wasm32-unknown-unknown/release/guyu_my_extension.wasm \
  -o my-extension.wasm
wasm-tools validate --features all my-extension.wasm
```

仓库内的官方扩展统一用 `./scripts/build-extensions.sh` 构建到 `dist/extensions/<name>/`，
产物是 `<name>.wasm` 加 `manifest.yaml`；`cargo run -p guyu-cli -- doctor` 会加载并检查它们。
扩展目录必须附带声明 `kind`、`input`/`output`、`capabilities` 等字段的 `manifest.yaml`，
宿主按它做能力授权与方案编排。
