---
title: 项目介绍
description: 谷雨是什么、一次点播会发生什么、由哪些部分组成，以及现在到什么程度。
group: 入门
groupOrder: 1
order: 1
updated: 2026.12.07
---

给一个剧名，按所选方案自动执行，例如 **搜索 → 校验 → 决策 → 转存 → 下载 → 整理 → Jellyfin 入库**。可以交互点选，也可以订阅追更。

仓库名 `guyu` 取自二十四节气，工程与二进制仍名 `guyu`。代码、扩展和文档都在仓库根，没有再套一层子目录。

## 一次点播会发生什么

```text
点播请求：凡人修仙传 第 203 集
  → search-pansou 搜出候选（夸克分享）
  → validator-pansou 校验链接有效性，按规则过滤、排序
  → decider 选出候选（用户点选 / 追更自动 / LLM）
  → transfer-quark 秒传到自己的夸克中转目录
  → downloader-openlist 直链下载到暂存目录，核对大小
  → 宿主按累计集数命名，落到媒体库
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
| `transfer` | `transfer-quark` | 夸克 Cookie 转存（分享 → 中转目录） |
| `downloader` | `downloader-openlist` | OpenList 下载 + 大小核对 |
| `metadata` | `metadata-tmdb` | 从 TMDb 查已播出到第几集，用于补全缺集 |
| `publisher` | `publisher-openlist` | 把成品经 OpenList 送到媒体库所在的机器 |
| `notifier` | `notifier-jellyfin` | 触发扫描 + 验证已索引 |

新增一种能力 = 编一个 `.wasm` 组件 + 一份 `manifest.yaml` 丢进 `dist/extensions/`，宿主重启后注册。使用前把它加入方案，再配置并批准能力。细节见[扩展开发](/docs/extensions/)；怎么写接入方见[接入方开发指南](/docs/integration/)。

## 当前状态

| 里程碑 | 内容 | 状态 |
| --- | --- | --- |
| M0 | workspace、WIT ABI、默认扩展、宿主骨架 | 已完成 |
| M1 | 本地全链路 e2e（真实凭据） | 已完成（第 201、202 集） |
| M2 | HTTP/WS 事件边界 + 官方 Telegram bot crate | 进行中 |
| M3 | 追更订阅、缺集检测、断点恢复 | 未开始 |
| M4 | 服务器部署 | 未开始 |

已经实测过的：workspace 构建、10 个扩展编译成组件、`doctor` 加载全部扩展、xuwe-250 上 Jellyfin / PanSou / OpenList 三件套健康，以及 2026-12-08 用真实凭据把第 201、202 集从搜索跑到 Jellyfin 索引完成（任务 `done`）。

**未实测**的是经 HTTP 提交后的完整流水线（CLI 改成 HTTP 客户端后还没用真实凭据重跑）、部署镜像和浏览器侧长连接示例。本文档里凡是写「未实测」的地方都是这个含义，不是谦虚。

## 不能做的事

- 不做 BT/PT，没有做种、没有公网可信的上传；
- 不提供资源，只处理你自己能访问的网盘分享；
- 不托管账号：凭据由你自己的宿主实例或本地环境保存。
