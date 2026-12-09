---
title: 扩展开发
description: 编写扩展声明和 WIT 入口，构建组件并用 doctor 检查。
group: 扩展
groupOrder: 3
order: 1
updated: 2026.12.07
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

## 共同的 WIT 入口

`wit/worlds.wit` 的 `extension` world 导出两个函数。宿主通过 `wasmtime::component::bindgen!` 生成绑定，扩展通过 `wit-bindgen` 生成绑定。两端使用同一份 WIT。

| 入口 | 用途 |
| --- | --- |
| `run(input, ctx)` | 执行方案步骤，结果为 `done`、`skip`、`park` 或 `failed` |
| `act(name, ctx)` | 独立执行 manifest `actions` 声明的操作，例如测试连通性 |

`call-context` 携带 `config-json`、本次集号和所需的目录。扩展通过宿主导入的 `http`、`filesystem`、`kv` 和 `log` 执行相应操作。大文件由宿主按批准的暂存能力流式搬运。扩展调用在宿主的阻塞线程同步执行。

## 加一个新扩展

1. 在 `extensions/<name>/` 建 crate。在 `Cargo.toml` 设置 `crate-type = ["cdylib", "rlib"]`，并将组件目标指向 `../../wit` 和 `extension` world。
2. 在 `src/lib.rs` 实现该 world 的导出，通过 `wit-bindgen` 生成的绑定访问宿主能力。
3. 写 `manifest.yaml`，声明产物、配置和需要的能力，`kind` 使用已有的宿主适配。
4. 把 crate 加进仓库根 `Cargo.toml` 的 `members`。
5. 在仓库根执行 `./scripts/build-extensions.sh`，将产物装到 `dist/extensions/<name>/`。
6. 执行 `cargo run -p guyu-cli -- doctor`，确认有 `[ok] <name>`。选入方案后，还要保存配置并批准声明的能力。

## 改 WIT 的代价

当前 `abi` 为 `guyu:abi@0.1.0`。项目尚未发布，本轮 WIT 破坏性修改沿用该标识。更新 WIT 后，重新生成宿主和扩展绑定，重建并替换安装目录里的组件，再用 `doctor` 验证加载。

## 调试

宿主日志跟着 `RUST_LOG` 走，扩展里的 `log.info` / `log.error` 会以 `extension=<扩展名>` 字段混在同一路日志里：

```sh
RUST_LOG=guyu=debug cargo run -p guyu-cli -- doctor
```

扩展出错时，查该扩展的日志和任务步骤。多集任务还可以从任务里查看失败集的原因。
