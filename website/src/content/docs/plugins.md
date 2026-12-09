---
title: 插件开发
description: 一个插件由什么组成、宿主按 kind 怎么调它、怎么加一个新插件。
group: 扩展
groupOrder: 3
order: 1
updated: 2026.12.07
---

插件是宿主和业务之间的唯一接口。换搜索源、换下载器，都只动插件，不动宿主。聊天平台不是插件：Telegram 等接入方是外部进程，走 HTTP 接口，见[接入方开发指南](/docs/integration/)。

## 宿主与插件的关系

```mermaid
flowchart LR
  H[宿主 · 编排引擎] -->|WIT 调用| P[插件组件]
  P -->|http 白名单| N[PanSou / 夸克 / OpenList]
```

## 一个插件的两个文件

```text
dist/extensions/<name>/
  <name>.wasm      # WASM 组件（wasm32-unknown-unknown + wasm-tools 打包）
  manifest.yaml    # 宿主扫描时读的声明
```

源工程在同名的 `extensions/<name>/` 里（crate + `manifest.yaml`），`dist/extensions/` 只放构建产物。

```yaml
name: transfer-quark
kind: transfer
abi: guyu:abi@0.1.0
default: true
config:
  description: "夸克转存"
  env_keys: [QUARK_COOKIE, QUARK_STAGE_FID]
  http_allowlist: [pan.quark.cn, drive.quark.cn, drive-h.quark.cn]
```

- `kind` 决定宿主按哪个 WIT world 加载、在流水线哪个阶段调用；
- `default: true` 表示任务没显式指定时用这个插件（同一 kind 只能有一个默认）；
- `abi` 必须和宿主加载时校验的版本一致，改 WIT 就是破坏兼容；
- `env_keys` 决定插件能拿到哪些配置，`http_allowlist` 决定它能访问哪些域名。

## 八个 kind 与各自的入口函数

| kind | WIT world | 插件导出 |
| --- | --- | --- |
| `search` | `search-extension` | `perform-search(query) -> list<candidate>` |
| `validator` | `validator-extension` | `validate(query, candidates) -> list<candidate>` |
| `decider` | `decider-extension` | `decide(context) -> decision` |
| `transfer` | `transfer-extension` | `transfer(candidate, dest, params) -> transfer-result` |
| `downloader` | `downloader-extension` | `download(files, staging, params) -> list<downloaded-file>` |
| `metadata` | `metadata-extension` | `lookup(title, kind, params) -> series-info`，返回已播出的集号列表和最新一集 |
| `publisher` | `publisher-extension` | `publish(files, params)`，`files` 里每项带暂存里的 `source` 和媒体库内的 `target` |
| `notifier` | `notifier-extension` | `notify-scan(lib, params)`、`verify-indexed(path, params)` |

宿主导入给插件的能力：`kv`（按插件名前缀隔离）、`http.fetch`（走白名单）、`log`、`filesystem`（只允许写暂存目录，转存、下载、发布 world 才导入；发布插件用 `upload` 把暂存里的文件流式发给 HTTP 目标）。

## 能力边界

插件里没有网络直连、没有进程、没有宿主文件系统：

- 出网只能 `http.fetch`，域名必须在 `http_allowlist` 里；
- 大文件用 `filesystem.download(url, headers, dest)`，宿主流式写盘并校验目标在暂存目录内；
- 配置通过 `kv.get("config")` 拿 JSON，单值用 `kv.get("env/<KEY>")`；
- 插件调用在宿主的阻塞线程上同步执行，**插件内不能写 async**，也不能自己循环等待；
- 状态放宿主 SQLite，插件保持纯请求-响应，随时可以被重启换掉。

## 加一个新插件

1. 在 `extensions/<name>/` 建 crate：`Cargo.toml` 里 `crate-type = ["cdylib", "rlib"]`（rlib 让 `tests/` 能直接测扩展里的纯逻辑），`[package.metadata.component.target]` 指向 `../../wit` 和对应的 world；
2. `src/lib.rs` 实现该 world 导出的函数，用 `wit-bindgen` 生成的 import 访问 `http` / `kv` / `log`；
3. 写 `manifest.yaml`，`kind` 填上表里的名字；
4. 把 crate 加进仓库根 `Cargo.toml` 的 `members`；
5. `./scripts/build-extensions.sh` 构建（脚本会遍历 `extensions/*/`，产物装到 `dist/extensions/<name>/`）；
6. `cargo run -p guyu-cli -- doctor` 看到 `[ok] <name>` 就算装上了。

不需要改宿主代码——宿主只认 `kind`、`abi` 和 manifest，不认具体插件名。

## 改 WIT 的代价

`wit/` 是宿主和插件的共享契约。改接口要同步做四件事：升 `abi` 版本、改 `crates/wasm-abi` 的绑定、改所有受影响的插件、在 `doctor` 里验证加载。少一件都会在运行时以实例化失败的形式炸出来，而不是编译期。

## 调试

宿主日志跟着 `RUST_LOG` 走，插件里的 `log.info` / `log.error` 会以 `extension=<插件名>` 字段混在同一路日志里：

```sh
RUST_LOG=guyu=debug cargo run -p guyu-cli -- doctor
```

插件出错时宿主会记下失败的阶段和原因；先看日志里最后一条 `extension=<插件名>` 的输出，再看宿主的状态机走到哪一阶段。
