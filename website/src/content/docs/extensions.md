---
title: 扩展开发
description: 编写扩展声明和 WIT 入口，构建组件并用 doctor 检查。
group: 扩展
groupOrder: 3
order: 1
updated: 2026.12.09
---

扩展是宿主和业务之间的唯一接口。换搜索源、换下载器，都只动扩展，不动宿主。聊天平台不是扩展：Telegram 等接入方是外部进程，走 HTTP 接口，见[接入方开发指南](/docs/integration/)。

## 宿主与扩展的关系

```mermaid
flowchart LR
  H[宿主 · 编排引擎] -->|WIT 调用| P[扩展组件]
  P -->|宿主检查已批准的能力| N[PanSou / 夸克 / OpenList]
```

## 一个扩展的两个文件

```text
dist/extensions/<name>/
  <name>.wasm      # WASM 组件（wasm32-unknown-unknown + wasm-tools 打包）
  manifest.yaml    # 宿主扫描时读的声明
```

源工程在同名的 `extensions/<name>/` 里（crate + `manifest.yaml`），`dist/extensions/` 只放构建产物。

下例展示一个接收搜索请求的 manifest。PanSou 地址由安装者配置，保存后按[配置参考](/docs/configuration/#配置并批准扩展)批准对应主机。

```yaml
name: search-pansou
label: PanSou 搜索
kind: search
abi: guyu:abi@0.1.0
input: query
output: candidates
capabilities:
  - id: http.fetch
config:
  - key: PANSOU_BASE_URL
    label: PanSou 地址
    type: url
  - key: PANSOU_USER
    label: PanSou 用户名
    type: string
  - key: PANSOU_PASSWORD
    label: PanSou 密码
    type: secret
```

- `name` 是方案与 API 使用的扩展标识。`label` 用于显示当前步骤。所有官方扩展共用同一个 WIT world，`kind` 选择宿主现有适配。可选的 `default` 用于展示。
- `input` 和 `output` 取值为 `query`、`candidates`、`choice`、`remote-files`、`local-files`、`library-files` 或 `indexed`。产出 `remote-files` 时声明 `produces` 格式，接收时通过 `accepts` 列出接受的格式。
- `needs` 可声明 `staging-dir` 或 `library-root`。目录事实只提供路径，访问文件需要相应能力。
- `config` 逐项声明 `key`、`label`、`type` 以及所需的校验和展示字段。`secret` 不能设 `default`。
- `capabilities` 逐项列出能力 ID。申请 `http.fetch` 时可以通过 `hosts` 列出固定主机，也可以使用本扩展 `url` 类型配置的主机。每项权限仍由使用者显式批准。暂存目录的能力按操作分别声明，例如 `fs.stage.download`、`fs.stage.upload`。扩展自身的键值状态使用 `kv.self`。

## 用 guyu-extension-api 写扩展

扩展作者依赖已发布的 `guyu-extension-api`，在代码里把它别名为 `guyu`，不需要直接接触 WIT 或 `wit-bindgen`。实现 `Extension` 后调用 `register_extension!` 注册入口：

```toml
[dependencies]
guyu-extension-api = "0.1.0"
serde_json = "1"
```

```rust
use guyu_extension_api as guyu;
use guyu::abi::log;
use guyu::abi::types::{StepInput, StepOutput, StepResult};

struct MySearch;

impl guyu::Extension for MySearch {
    fn new() -> Self {
        Self
    }

    fn run(
        &mut self,
        input: StepInput,
        _context: guyu::CallContext,
    ) -> Result<StepResult, String> {
        let StepInput::Query(query) = input else {
            return Ok(StepResult::Failed("MySearch 只接受 query".into()));
        };
        log::info(&format!("搜索 {}", query.title));
        // 宿主能力通过 guyu::abi::{http, kv, filesystem} 调用
        Ok(StepResult::Done(StepOutput::Candidates(Vec::new())))
    }
}

guyu::register_extension!(MySearch);
```

`register_extension!` 生成组件的 `run` 和 `act` 导出，SDK 同时把 WIT 类型和宿主能力导入包成稳定的 Rust 接口。需要在多次调用间保留的数据用宿主的 `kv` 能力保存；每次调用都会创建一个新的扩展实例。

## 共同的 WIT 入口

`crates/extension-api/wit/worlds.wit` 的 `extension` world 导出两个函数。宿主通过 `wasmtime::component::bindgen!` 生成绑定，扩展通过 `guyu-extension-api` 生成 guest 绑定。两端使用同一份 WIT。

| 入口 | 用途 |
| --- | --- |
| `run(input, ctx)` | 执行方案步骤，结果为 `done`、`skip`、`park` 或 `failed` |
| `act(name, ctx)` | 独立执行 manifest `actions` 声明的操作，例如测试连通性 |

`call-context` 携带 `config-json`、本次集号和所需的目录。扩展通过宿主导入的 `http`、`filesystem`、`kv` 和 `log` 执行相应操作。大文件由宿主按批准的暂存能力流式搬运。扩展调用在宿主的阻塞线程同步执行。

下载与发布都支持断点续传：`filesystem::download-range` 从本地已有字节数带 `Range` 续写，服务端不支持区间时宿主会截断重下；`filesystem::upload-range` 只发送文件的一个字节区间，进度按整份文件上报，适合 OpenList 的多段上传。字节传完不代表成功——发布扩展还可以用 `filesystem::digest` 算出本地 SHA-256，再用 `http::digest` 流式读取远端文件比对；需要抽样时用 `filesystem::digest-range` 和 `http::digest-range` 只校验首/中/尾区间，避免把整季重新下载一遍。

## 加一个新扩展

1. 在 `extensions/<name>/` 建 crate。在 `Cargo.toml` 设置 `crate-type = ["cdylib", "rlib"]`，依赖 `guyu-extension-api`。仓库内用 `guyu-extension-api.workspace = true`，仓库外写版本。
2. 在 `src/lib.rs` 实现 `guyu::Extension`，并用 `guyu::register_extension!` 注册类型。不要自己写 `wit_bindgen::generate!`，也不要复制 `wit/`。
3. 写 `manifest.yaml`，声明产物、配置和需要的能力，`kind` 使用已有的宿主适配。
4. 把 crate 加进仓库根 `Cargo.toml` 的 `members`。
5. 在仓库根执行 `./scripts/build-extensions.sh`（Windows PowerShell 用 `.\scripts\build-extensions.ps1`），将产物装到 `dist/extensions/<name>/`。
6. 执行 `cargo run -p guyu-cli -- doctor`，确认有 `[ok] <name>`。选入方案后，还要保存配置并批准声明的能力。

## 本地开发热更新

宿主支持在不重启的情况下替换扩展组件。开发和调试扩展时按下面的流程走。本节对应的版本：`abi` 为 `guyu:abi@0.1.0`，宿主使用 `wasmtime` 51；`wasm-tools` 负责把 `wasm32-unknown-unknown` 产物打包成组件，升级工具链后回查本节。

### 前置条件

命令都在仓库根目录执行，并确认：

- 已执行 `rustup target add wasm32-unknown-unknown` 和 `cargo install wasm-tools`；
- 宿主已在另一个终端启动，例如 `cargo run -p guyu`；
- `guyu-cli` 读到的 API Key 与宿主一致（默认依次读 `.env`、环境变量和状态库）。

### 构建并发布

一条命令完成构建与发布：

```sh
./scripts/dev-extension.sh search-pansou
```

它等价于先构建完整包，再用 CLI 提交：

```sh
./scripts/build-extensions.sh search-pansou
cargo run -p guyu-cli -- extension publish search-pansou --dir dist/extensions/search-pansou
```

CLI 还支持指定其他包目录、版本号和远程宿主地址：

```sh
cargo run -p guyu-cli -- extension publish search-pansou \
  --dir dist/extensions/search-pansou --version 0.1.0
cargo run -p guyu-cli -- extension publish search-pansou \
  --dir /tmp/pansou-package --url http://127.0.0.1:5266
```

宿主收到完整包后先做预检：ABI、组件能否实例化、同名扩展的契约、默认扩展、已保存配置、能力批准和全部已保存方案。通过后在发布临界区内复核目录版本，把完整包写入安装目录并在内存中激活；只有磁盘与内存都成功才返回成功，任一步失败都会回滚到上一版，不会留下「已落盘但未激活」的中间态，也不需要重启宿主。

`version` 只用于展示和排查。同名扩展可以用同一个 `version` 替换不同的 WASM（内容摘要变化就重新激活并递增修订号）；相同内容重复发布是幂等的：不会重复加载，目录修订号不变，也不发目录事件。发布结果带发布后的 `instance_id`、`revision` 和 `content_hash`。

### 开发监听开关

每次改代码手动执行发布也可以。希望构建完成就自动生效时，在启动宿主时打开开发监听：

```sh
GUYU_DEV_WATCH=1 RUST_LOG=guyu=info cargo run -p guyu
```

`GUYU_DEV_WATCH` 默认关闭，**只在宿主启动时读取**，修改后要重启宿主才生效。打开后宿主轮询 `dist/extensions/<name>/.guyu-published` 标记（约每 500 毫秒，带 300 毫秒防抖），读完整包、校验摘要，再走与显式发布相同的预检和激活流程。

`scripts/build-extensions.sh` 在完整包写完后最后原子写入这个标记，内容是：

```json
{"manifest_sha256":"<hex>","wasm_sha256":"<hex>"}
```

因此构建过程中不会读到半成品。需要注意：

- 只新增或替换扩展时无需重启宿主；**删除标记文件或整个扩展目录不等于卸载**，已经激活的扩展会继续运行。当前没有卸载或停用扩展的接口，要移除扩展只能停止宿主后删除对应安装目录，再启动宿主。
- 监听失败只在宿主日志里记 `warn`，错误保留到下次成功。修复后重新执行构建即可触发；也可以手动重试：

  ```sh
  cargo run -p guyu-cli -- extension reload
  ```

  `extension reload` 让宿主在发布临界区内重新扫描安装目录，把磁盘上的版本逐个预检并激活，返回 `{instance_id, revision, extensions}`。没有变化时 `extensions` 为空、修订号不变；无法激活的扩展不会进入结果，宿主日志记 `warn`。等价的 HTTP 请求是：

  ```sh
  curl --fail-with-body -sS -X POST http://127.0.0.1:5266/api/v1/extensions/reload \
    -H "Authorization: Bearer $GUYU_API_KEY"
  ```

  如果需要确保重扫发生在你刚读到的目录版本之上，同时带上 `x-guyu-catalog-instance` 与 `x-guyu-catalog-revision` 请求头（取自上一次目录响应）。两个请求头必须同时提供或同时省略；与宿主当前版本不一致时返回 409 `extension_catalog_changed`，`error.details` 为 `{instance_id, revision}`。

### 运行中的任务与版本

- 每轮任务执行开始时固定一份扩展快照，同一轮的步骤解析、并行组和补全路径不会混用新旧版本；正在执行的 WASM 调用继续按旧版本返回，不会被打断。
- 暂停后恢复、重试或确认候选之后的续跑属于**新一轮**，允许使用新版本。首版不承诺跨暂停或进程重启精确续用旧二进制；重启宿主后按安装目录里已提交的版本重新加载，`instance_id` 会变化、`revision` 从 1 重新开始，控制台重连后拿到完整快照。
- 发布或商店安装失败会回滚到上一版，失败包不会留在安装目录里；因此重启宿主不会「拾取」一个激活失败的包。需要拾取磁盘上的外部变化时用 `extension reload`。
- 影响旧产物续跑的 `kind`、`input`、`output`、`produces`、`accepts` 变更会被拒绝热切换，并返回可定位的字段原因，见下一节。
- 同名替换、回退和自动重载都不会扩大已有能力批准；新能力或扩大范围需要重新批准。配置、KV 和能力批准记录保持原样，不自动迁移或清空。

### 同名替换的限制

宿主用 `name` 标识扩展，同名替换只允许实现细节变化。方案、已保存配置和授权都按扩展契约保存，因此以下声明字段任一变化都会被拒绝，返回 422 `extension_contract_changed`：

| 字段 | 说明 |
| --- | --- |
| `kind` | 宿主的适配类型 |
| `input` / `output` | 步骤之间交接的数据类型 |
| `produces` | 产出的文件格式 |
| `accepts` | 可接受的输入格式 |

要改这些字段，请用新的 `name` 建扩展，更新方案后再处理旧扩展。

预检还会校验已保存的状态，失败时磁盘与内存都不变，旧版本继续可用：

| 错误码 | 状态码 | 含义与处理 |
| --- | --- | --- |
| `incompatible_abi` | 422 | ABI 与宿主不一致。确认 `abi` 是 `guyu:abi@0.1.0`，并对照宿主使用的 `wasmtime` 51 重建 |
| `invalid_package` | 422 | WASM 组件损坏或无法实例化。用 `wasm-tools validate --features all` 检查，并确认没有换用 `cargo-component` |
| `duplicate_extension` | 409 | 包里的扩展名与安装目录中其他扩展重复 |
| `default_conflict` | 422 | 包声明的默认扩展与现有默认冲突 |
| `incompatible_config` | 422 | 已保存配置与新的 `config` 声明不兼容，报错会列出键与原因。按提示修正配置后重试，保存值不会被清空 |
| `incompatible_grant` | 422 | 已保存的能力批准与新的 `capabilities` 声明不兼容，不会静默扩大既有批准范围。按声明重新批准 |
| `incompatible_profile` | 422 | 已保存的方案与该扩展的新声明不兼容，报错会指出方案名。先更新方案 |
| `extension_catalog_changed` | 409 | 请求携带的目录版本（`instance_id` 与 `revision`）已过期，或发布临界区复核时发现版本变化。`error.details` 为当前 `{instance_id, revision}`；重新读取目录后用新版本重试 |

### 商店安装与激活

从商店安装扩展时，宿主下载并校验完整包，再写入安装目录并在内存中激活，整个过程与本地发布共用同一套临界区和回滚逻辑，通常不需要重启。安装成功返回 201，`InstallResult` 带 `name`、`version`、`instance_id` 和 `revision`，扩展当场生效。失败时宿主回滚到调用前的状态并返回 409、422 或 500：目录版本冲突是 409 `extension_catalog_changed`，扩展已激活或重名是 409，版本不兼容等预检失败是 422，存储或回滚失败是 500。失败包不会留在安装目录，修正后重新安装即可。

发布请求、目录事件流和目录版本的 HTTP 契约见 [API 参考](/api/)。更细的排障见[运行与排障](/docs/operations/#扩展发布或激活失败)。

## 改 WIT 的代价

WIT 的唯一来源是 `crates/extension-api/wit/`，宿主绑定（`guyu-wasm-abi`）和扩展 SDK 都从它生成，不在别处复制。当前 `abi` 为 `guyu:abi@0.1.0`，项目尚未发布，本轮破坏性修改沿用该标识。SDK 发布后，破坏性变更要同时提升 `abi` 标识和 `guyu-extension-api` 的 SemVer。更新 WIT 后，重新生成宿主和扩展绑定，重建并替换安装目录里的组件，再用 `doctor` 验证加载。

## 调试

宿主日志跟着 `RUST_LOG` 走，扩展里的 `log.info` / `log.error` 会以 `extension=<扩展名>` 字段混在同一路日志里：

```sh
RUST_LOG=guyu=debug cargo run -p guyu-cli -- doctor
```

扩展出错时，查该扩展的日志和任务步骤。多集任务还可以从任务里查看失败集的原因。
