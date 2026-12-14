---
title: 项目介绍
description: 谷雨是什么、一次点播会发生什么、由哪些部分组成，以及现在到什么程度。
group: 入门
groupOrder: 1
order: 1
updated: 2026.12.14
---

先在搜索台把作品加入媒体库，再在作品详情里选季选集点播；点播任务按所选方案执行，例如 **搜索 → 校验 → 决策 → 转存 → 下载 → 整理 → Jellyfin 入库**。候选可以由用户点选，也可以由方案指定的决策扩展选择。

仓库名 `guyu` 取自二十四节气，工程与二进制仍名 `guyu`。代码、扩展和文档都在仓库根，没有再套一层子目录。

## 版本与升级

> [!WARNING]
> **正式 `1.0.0` 发布前允许破坏性变更，不承诺跨版本兼容。** HTTP／事件接口、CLI、配置、数据格式及扩展 ABI 都可能变化。`/api/v1` 是当前路由前缀，不代表项目已发布 `1.0.0` 或承诺兼容旧客户端。

升级前查阅目标版本的变更说明，备份配置和持久化数据。按同一版本的文档成套更新宿主、控制台、CLI 和接入方；扩展 ABI 改变时，使用对应 SDK 重建扩展或换用匹配的发布包。旧配置或数据格式不匹配时，不要假定会自动迁移，也不要直接删除原数据；先保留备份，再按目标版本说明处理。

## 一次点播会发生什么

```text
点播请求：凡人修仙传 第 203 集
  → search-pansou 搜出候选（夸克分享）
  → validator-pansou 校验链接有效性，按规则过滤、排序
  → decider 选出候选（用户点选 / 追更自动 / LLM）
  → transfer-quark 秒传到自己的夸克中转目录
  → downloader-openlist 直链下载到暂存目录，核对大小
  → 宿主按目标季与集号命名，落到媒体库
  → publisher-openlist 把成品送到媒体库所在的机器（同机部署时跳过）
  → notifier-jellyfin 触发扫描，验证已入库
```

全程只有 HTTPS 下行和云内秒传，不碰 BT/PT，没有上传做种。

## 组成：宿主只做编排，业务全是扩展

宿主是一个**纯编排引擎加 HTTP 服务**：任务状态机、SQLite、WASM 运行时、HTTP/事件接口。聊天机器人、社区前端这类接入方都是外部客户端进程，入站调 HTTP，出站事件走 WebSocket（主）、SSE（备）、Webhook（可选），宿主不内置任何聊天平台。业务能力由 WASM 组件扩展提供，宿主按方案中的扩展名调度。

```text
接入方进程 ──HTTP / WS──> 宿主（状态机 · SQLite · 事件）──WIT ABI──> WASM 扩展
```

| kind | 官方扩展 | 职责 |
| --- | --- | --- |
| `search` | `search-pansou` | 调 PanSou 搜资源 |
| `validator` | `validator-pansou` | 链接有效性 + 规则过滤 + 排序 |
| `decider` | `decider-user-choice` / `decider-auto` / `decider-ai` | 点选（候选推给接入方，由它调 confirm 接口）/ 追更自动 / LLM 决策 |
| `transfer` | `transfer-quark` | 夸克授权转存（分享 → 中转目录） |
| `downloader` | `downloader-openlist` | OpenList 下载 + 大小核对 |
| `metadata` | `metadata-tmdb` | 从 TMDb 查已播出到第几集，用于补全缺集 |
| `publisher` | `publisher-openlist` | 把成品经 OpenList 送到媒体库所在的机器 |
| `notifier` | `notifier-jellyfin` | 触发扫描 + 验证已索引 |

新增一种能力 = 编一个 `.wasm` 组件 + 一份 `manifest.yaml` 丢进 `dist/extensions/`，再让宿主重新加载（控制台「重新加载扩展」或 `POST /api/v1/extensions/reload`）后注册；重启宿主也会重新扫描。使用前把它加入方案，再配置并批准能力。细节见[扩展开发](/docs/extensions/)；怎么写接入方见[接入方开发指南](/docs/integration/)。

## 接下来读什么

- [快速开始](/docs/quickstart/)介绍如何构建宿主、检查扩展并提交第一次点播。
- [运行桌面或浏览器控制台](/docs/console/)。
- [架构与任务调度](/docs/architecture/)解释方案、产物与任务状态。
- [部署 Guyu](/docs/deployment/)说明如何独立运行宿主，以及如何接入方案中用到的外部服务。

## 不能做的事

- 不做 BT/PT，没有做种、没有公网可信的上传；
- 不提供资源，只处理你自己能访问的网盘分享；
- 不托管账号：凭据由你自己的宿主实例或本地环境保存。
