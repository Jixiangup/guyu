---
title: 快速开始
description: 装工具链、构建扩展、跑通 doctor，再用自己的凭据跑一次点播。
group: 入门
groupOrder: 1
order: 2
updated: 2026.12.14
---

目标：把仓库跑起来，看到 `doctor` 报告 10 个扩展加载成功，然后用自己的凭据发一次点播。

> [!WARNING]
> 这一版把「任务」视角改成了「媒体」视角：媒体有宿主自己生成的主键，数据源身份是 `(source, kind, external_id)`；作品类型只剩 `series` 与 `movie`，动画、综艺改为元数据派生的 `categories`；搜索、加入媒体库和点播分成独立接口。持久化格式随之改变，**不提供旧状态库迁移**：升级前停掉宿主并备份 `state/`，再按新格式重建（删除旧的 `state/guyu.db` 让宿主重新创建）。旧任务与片库记录不会自动带过来，需要重新加入媒体库并重新提交点播。

## 0. 前置条件

- Linux 或 macOS，Rust stable（项目在 rustc 1.99 上开发，edition 2024 需要 1.85 以上）；
- 能出网（拉 crates.io 依赖、构建扩展时要下载 `wasm-tools`）；
- 后三节需要你自己的 PanSou、夸克、OpenList、Jellyfin 凭据——没有也能跑到 `doctor` 为止。

## 1. 装工具链

```sh
git clone https://github.com/Jixiangup/guyu.git
cd guyu

rustup target add wasm32-unknown-unknown
cargo install wasm-tools
```

扩展以 `wasm32-unknown-unknown` 编译，再用 `wasm-tools component new` 打包成组件。**不要用 `cargo-component` 打包**：它生成的 WASI 适配器导出会让 wasmtime 实例化时报 `get-environment has the wrong type`。扩展不需要 WASI，能力全部由宿主注入。

## 2. 构建扩展

```sh
./scripts/build-extensions.sh
```

Windows PowerShell 使用等价脚本 `.\scripts\build-extensions.ps1`，参数与 bash 版一致（不带参数构建全部，传扩展名只构建指定的）。

脚本会为每个扩展打印构建过程，产物装到安装目录 `dist/extensions/<扩展名>/`，一个扩展目录里放两样东西：

```text
dist/extensions/search-pansou/
  search-pansou.wasm    # 编译出的组件
  manifest.yaml         # 类型适配、产物、配置和能力声明
```

## 3. 自检

```sh
cargo run -p guyu-cli -- doctor
```

正常输出（节选，路径按你填的 `MEDIA_ROOT` 等变量变化）：

```text
== 配置检查 ==
media root:   media
extensions:   dist/extensions
state dir:    state
staging dir:  staging
listen addr:  127.0.0.1:5266
api key:      未配置（使用默认值 guyu，仅建议本机回环使用）
== 扩展检查 ==
  [ok] search-pansou  kind=search (default)
  ...
doctor 完成:10 个扩展已加载
```

看到 `10 个扩展已加载` 即完成安装自检。运行任务还需要配置和批准扩展。`api key` 一行显示「未配置」只是提示：默认值 `guyu` 只建议本机回环使用，正式使用前设置随机 Key（第 4 节）。配置项见[配置参考](/docs/configuration/)。

## 4. 填配置并批准扩展

在仓库根目录启动宿主，使用随机 API Key。

```sh
export GUYU_API_KEY="$(openssl rand -hex 16)"
cargo run -p guyu
```

宿主默认监听 `127.0.0.1:5266`。让客户端使用相同的 Key。启动后可直接调用配置和授权 API，也可以运行可选的控制台。按当前方案为扩展配置所需的字段。 [配置与授权](/docs/configuration/#配置并批准扩展) · [启动控制台](/docs/console/)

| 变量 | 用途 |
| --- | --- |
| `PANSOU_BASE_URL` / `PANSOU_USER` / `PANSOU_PASSWORD` | 搜索、校验 |
| `OPENLIST_URL` / `OPENLIST_TOKEN` / `OPENLIST_ROOT` | 下载 |
| `JELLYFIN_URL` / `JELLYFIN_API_KEY` / `JELLYFIN_MEDIA_ROOT` | 入库验证 |

夸克不需要在这里填 Cookie：安装 `transfer-quark` 后，在扩展页面点「开始授权」，浏览器确认后点「完成授权」。凭据保存在扩展私有 KV，access token 过期会自动轮换。

保存配置后，确认每个扩展的声明主机，分别批准 `http.fetch`、需要的暂存操作和 `kv.self`。官方扩展之间也各自批准，例如同样使用 PanSou 的搜索与校验。接口及示例见[配置参考](/docs/configuration/#配置并批准扩展)。

也可通过 `.env.example` 创建本地 `.env`，为官方扩展提供回退配置。`.env` 永不进 git。配置 URL 后需要显式批准主机。

## 5. 确认宿主正在运行

默认监听 `127.0.0.1:5266`，可用 `GUYU_LISTEN_ADDR` 修改。保持第 4 节启动的宿主运行，另开一个终端提交任务。先在这个终端把 `GUYU_API_KEY` 设置为宿主正在使用的值。

## 6. 提交一次点播

`guyu-cli` 是 server 的 HTTP 客户端，和 curl、聊天 bot 用同一套接口。Key 与监听地址从同一份配置读取，所以不用额外传参；server 在别的机器时加 `--url http://<host>:5266`：

```sh
cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto
```

常用参数：

```text
on-demand <剧名> [集号或区间，如 203 / 1-5]
  --strategy <user-choice|auto|ai>   覆盖方案中的决策步骤
  --link <分享链接>                  跳过搜索，直接处理这个链接
  --kind <series|movie>              结构类型，缺省按 series 处理
  --url <server 地址>                缺省用 GUYU_LISTEN_ADDR
```

不想用 CLI 也可以直接调接口：

```sh
curl -s http://127.0.0.1:5266/healthz          # 健康检查，不需要 Key

curl -s -X POST http://127.0.0.1:5266/api/v1/tasks \
  -H "Authorization: Bearer $GUYU_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"title":"凡人修仙传","episodes":[203]}'

# 查询任务（把 42 换成上一步返回的 id）
curl -s -H "Authorization: Bearer $GUYU_API_KEY" http://127.0.0.1:5266/api/v1/tasks/42
```

控制台的流程与直接用 CLI 略有不同：先在搜索台把作品加入媒体库，再在作品详情里选季选集点播。直接调 HTTP 时也可以走这条两步路径，用 `GET /api/v1/media/search` 搜作品、`POST /api/v1/media` 加入，建任务时带 `media_id` 即可。 [接入方开发指南](/docs/integration/#2-媒体库与点播任务)

缺少 token 或 token 不对返回 401。任务能否一路走到 `done` 取决于第 4 节的凭据与能力批准，扩展调用被拒时可从任务查询失败原因。事件订阅、Webhook、幂等与错误处理见[接入方开发指南](/docs/integration/)，全部接口见 [API 参考](/api/)。

**这一步依赖真实凭据与扩展授权。** 失败时先按任务状态确认发生问题的步骤。 [运行与排障](/docs/operations/)

## 完成标志

- [ ] `dist/extensions/` 里 10 个扩展都有 `.wasm` 和 `manifest.yaml`
- [ ] `doctor` 输出 `10 个扩展已加载`
- [ ] 方案中各扩展的凭据已保存，所需能力已批准
- [ ] `cargo run` 启动 server，`curl /healthz` 返回 `{"status":"ok"}`
- [ ] `on-demand` 的输出能说明卡在哪一阶段（哪怕失败）
