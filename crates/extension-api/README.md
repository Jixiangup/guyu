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

## 传输与校验能力

大文件不在扩展内存里搬运：字节由宿主按批准的暂存能力流式读写，扩展只拿到字节数、
摘要和状态码，因此数百 GB 的文件也不会撑爆 WASM 内存。

| 能力 | 说明 |
| --- | --- |
| `filesystem::download(url, headers, dest)` | 从 0 覆盖写整份文件，返回写入字节数 |
| `filesystem::download-range(url, headers, dest, offset)` | 断点续传：从 `offset` 处继续写 `dest`，宿主带 `Range: bytes=<offset>-`；服务端不支持区间（回 200）时截断后从头写 |
| `filesystem::upload(src, url, method, headers)` | 整份文件作为请求体上传 |
| `filesystem::upload-range(src, url, method, headers, offset, length, total)` | 只发文件的 `[offset, offset+length)` 区间，进度按整份 `total` 上报 |
| `filesystem::size(path)` | 暂存文件字节数，文件不存在返回 0 |
| `filesystem::digest(path, "sha256")` | 流式计算暂存文件的 SHA-256（小写十六进制） |
| `filesystem::digest-range(path, "sha256", offset, length)` | 只读暂存文件的 `[offset, offset+length)` 区间算 SHA-256；区间超出文件大小时报错并给出实际字节数 |
| `filesystem::remove(path)` | 删除暂存文件，本来不存在不算失败 |
| `http::digest(url, headers, "sha256", label)` | 流式 GET 远端文件并算摘要，按「校验中」上报进度，`label` 用于展示集号 |
| `http::digest-range(url, headers, "sha256", label, offset, length)` | 带 `Range` 只流式读取远端区间算摘要；200 且 `offset != 0`、416 或区间不完整都报错 |
| `clock::sleep-ms(ms)` | 分块上传的流控退避；宿主单次上限 2 秒 |

约定：

- 续传只认字节数：本地大小等于期望值就跳过，介于 0 与期望值之间就续传，大于期望值
  或期望值未知就清空重下——宁可重下，也不把两份数据拼在一起。
- 字节传完不算成功：先比远端大小，再用 `http::digest` 与 `filesystem::digest` 比对
  同一文件的 SHA-256，不一致要报出两个摘要并失败。
- 这些函数是**增量**加进 `guyu:abi@0.1.0` 的：旧组件按自己的导入子集仍能加载；用到
  新函数的组件必须用当前 SDK 重新构建。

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
