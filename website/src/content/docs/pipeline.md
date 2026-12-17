---
title: 点播全流程
description: 从一条点播命令到 Jellyfin 里能播放，每一步由哪个扩展做、需要什么配置、哪里会出问题。
group: 使用
groupOrder: 2
order: 3
updated: 2026.12.15
---

宿主按已保存方案的 `steps` 调度扩展。下文以包含搜索、校验、决策、转存、下载、发布和通知的点播方案为例。宿主负责整理路径，省略发布时可以直接整理到本地媒体库。

搜索、加入媒体库和点播是三步：控制台先在搜索台把作品加入媒体库，再在作品详情里选季选集点播；HTTP 也可以直接用 `media_id` 建任务。下面的流水线从点播任务已经开始执行算起。

> 涉及外部服务的操作来自本轮调度重构前 2026.12.07 在真实环境里把「凡人修仙传」第 203 集从搜索跑到 Jellyfin 索引的结果。所用版本：Jellyfin 12.4.0、OpenList 4.x（Quark 驱动）、PanSou 开启认证。下文标了「未实测」的部分没有对着真实服务跑过。

## 1. 思维导图

```mermaid
mindmap
  root((一次点播))
    搜索 search-pansou
      调 PanSou 的 /api/search
      src=all 同时查插件源和 Telegram 频道源
      只保留夸克候选
      最多 30 个
    校验 validator-pansou
      PanSou 检测分享链接是否还有效
      指定集号时逐个查看分享的真实内容
      按目标集的原始标题/首播日期对齐文件名，只保留确实覆盖目标集的候选
      被清空或取消的分享在这里剔除
    决策 decider
      decider-auto 选第一个
      decider-user-choice 等人通过 HTTP 确认
      decider-ai 让模型选
      超时由兜底策略接手
    转存 transfer-quark
      列出分享内的文件
      必须找到目标集 否则放弃
      目标集已在网盘就跳过保存
      保存进 guyu-staging/分类/剧名
    下载 downloader-openlist
      逐层刷新 OpenList 目录缓存
      经 OpenList 把文件拉到宿主机器
      核对云端大小与实际字节数
    整理 宿主
      硬链接或复制到媒体库
      剧集 tv/剧名/Season NN
      电影 movies/片名
    发布 publisher-openlist
      宿主与媒体库不在同一台机器时使用
      经 OpenList 上传到媒体库目录
      已存在且大小一致就跳过
      上传后核对大小
      未配置则跳过
    通知 notifier-jellyfin
      触发媒体库扫描
      确认目标文件已被索引
```

## 2. 数据流

```mermaid
flowchart TD
  U[点播命令<br/>on-demand 或 POST /api/v1/tasks] --> S[search-pansou<br/>候选列表]
  S --> V[validator-pansou<br/>剔除失效链接]
  V --> D[decider<br/>选定一个候选]
  D --> T[transfer-quark<br/>保存到夸克网盘]
  T -->|access token| Q[(夸克网盘<br/>guyu-staging/…)]
  Q --> L[downloader-openlist<br/>经 OpenList 下载]
  L -->|STAGING_DIR| G[整理<br/>宿主]
  G -->|MEDIA_ROOT| M[(宿主本机的媒体库目录)]
  M --> P[publisher-openlist<br/>上传到媒体库所在机器]
  P -->|OpenList 写入| R[(Jellyfin 所在机器的媒体目录)]
  R --> N[notifier-jellyfin<br/>扫描并确认索引]
  N --> J[Jellyfin 可播放]
```

关键点：**下载是 guyu 进程自己做的**。OpenList 只提供下载地址，字节先落在运行 guyu 的那台机器上。宿主与 Jellyfin 不在同一台机器时，由「发布」这一步把成品经 OpenList 送过去，见 [4.1 节](#41-宿主与媒体库不在同一台机器)。

## 3. 每一步需要什么

| 步骤 | 扩展 | 必需的配置 | 说明 |
| --- | --- | --- | --- |
| 补全元数据 | `metadata-tmdb` | `TMDB_API_KEY`（可选 `TMDB_BASE_URL`、`TMDB_LANGUAGE`、`GUYU_COMPLETE_LIMIT`） | 只有不带集号的 `series` 任务用到；详见 [流程逐步详解](/docs/steps) |
| 搜索 | `search-pansou` | `PANSOU_BASE_URL`、`PANSOU_USER`、`PANSOU_PASSWORD` | PanSou 开启认证时必填账号密码 |
| 校验 | `validator-pansou` | 同上 | 先用 PanSou 检测链接，再（指定了集号时）查看分享内容，只留下确实含该集的候选。查看分享不需要账号授权 |
| 决策 | `decider-auto` 等 | 无（`decider-ai` 需要 `AI_*`） | `--strategy auto` 选第一个候选 |
| 转存 | `transfer-quark` | 无（扩展页面完成夸克授权） | 与 OpenList 里 Quark 存储用同一个账号；凭据保存在扩展私有 KV 并自动轮换 |
| 下载 | `downloader-openlist` | `OPENLIST_URL`、`OPENLIST_TOKEN`、`OPENLIST_ROOT` | `OPENLIST_ROOT` 必须等于 OpenList 里 Quark 存储的挂载路径 |
| 整理 | 宿主 | `MEDIA_ROOT`、`STAGING_DIR` | 目录会自动创建 |
| 发布 | `publisher-openlist` | `OPENLIST_URL`、`OPENLIST_TOKEN`、`PUBLISH_OPENLIST_ROOT`（可选）、`PUBLISH_OPENLIST_VERIFY`（可选，默认 `full`） | 不填 `PUBLISH_OPENLIST_ROOT` 就跳过，适用于宿主与 Jellyfin 在同一台机器 |
| 通知 | `notifier-jellyfin` | `JELLYFIN_URL`、`JELLYFIN_API_KEY` | Jellyfin 12 起只接受 `Authorization: MediaBrowser Token="…"` |

运行前还需逐扩展批准所需的网络、暂存和键值能力。[配置参考](/docs/configuration/)

## 4. 快速验证一集

前置条件：已按 [快速开始](/docs/quickstart) 构建扩展，上表的配置和所需能力已确认，server 已在另一个终端跑起来（`cargo run`）。

```sh
cargo run -p guyu-cli -- on-demand "凡人修仙传" 202 --strategy auto --link "https://pan.quark.cn/s/xxxxxxxxxxxx"
```

CLI 走的是 `POST /api/v1/tasks`，和 curl、聊天 bot 完全同一条路径；它只负责提交和跟踪，流水线在 server 进程里执行。

- `--link` 跳过搜索，直接用你指定的分享。不带它时走完整的搜索 → 校验 → 决策。
- 集号是任务目标季内的编号（本例没传 `season`，按第 1 季处理，分享里是 `…S01E202…`）。
- 成功时 `./media/tv/凡人修仙传/Season 01/凡人修仙传 S01E202.mp4` 会出现。

预期日志依次是：`转存完成` → `OpenList 已下载 … 字节` → `已触发 Jellyfin 库扫描`。

### 4.1 宿主与媒体库不在同一台机器

整理完成后，`publisher-openlist` 把成品通过 OpenList 的 `PUT /api/fs/put` 上传到媒体库所在的机器，然后才通知 Jellyfin 扫描。需要的前提：

1. OpenList（与 Jellyfin 在同一台机器上的那个）里有一个**可写的 Local 存储**，根目录就是 Jellyfin 的媒体库根，例如挂载路径 `/nas-media`。OpenList 容器要把这个目录以可写方式挂进去。
2. 该目录的属主要让 OpenList 容器的用户（默认 uid 1001）能写，例如 `chown -R 1001:1001 /data/media/jellyfin`。
3. 为 `publisher-openlist` 配置 `PUBLISH_OPENLIST_ROOT=/nas-media`，并设置它的 `OPENLIST_URL`、`OPENLIST_TOKEN`。
4. `MEDIA_ROOT` 仍是宿主本机的整理目录，不需要与 Jellyfin 共享。

宿主和 Jellyfin 在同一台机器时可从方案中省略发布扩展。发布扩展会跳过已存在且大小一致的文件；媒体库里缺失、被删掉或上次没传完（大小不一致）的集会重新上传。任务在整理/发布阶段被打断后重试，宿主会用本机 `MEDIA_ROOT` 里已整理的文件续跑发布，不重新下载。上传后默认做完整 sha256 核对；`PUBLISH_OPENLIST_VERIFY=sample` 改查首/中/尾各 4 MiB，`size` 只比大小。

如果发布扩展已经把成品上传并校验完，可以开启 `GUYU_CLEANUP_PUBLISHED_LOCAL=1`（默认关闭）。任务全部成功（`done`，不是 `partial`）后，宿主按发布记录删除暂存源文件和本机 `MEDIA_ROOT` 副本，两份目录项都删掉才会释放磁盘。之后「已入库」按本机现存文件与同标题、同季的发布记录合并判断，补全不会重复下载；发布记录只是历史成功记录，不检查远端文件当前是否还在。**如果 Jellyfin 读的就是本机 `MEDIA_ROOT`，或 `PUBLISH_OPENLIST_ROOT` 留空让发布扩展跳过，不要开启这个开关**，否则会删掉媒体库唯一的副本。

> 发布步骤对真实环境的验证状态见 [第 6 节](#6-已验证与未验证)。

## 5. 已知限制

- **集号要写出来才会按内容过滤**：命令里带集号时，`validator-pansou` 会查看分享内容，跨分享累计覆盖并剔除确认不含目标集的候选；不带集号（补缺集）时不做这一步。查看次数有上限（最多 32 个分享、96 次列目录），目标集凑齐后提前结束；根目录和子目录分页都会追踪，不完整时保留待验证和已确认分集。校验确认的文件映射写入候选 `meta.episode_entries`（`episode`/`fid`/`name`/`path`）。
- **转存失败会自动换源**：`decider-auto` 先选排序第一的候选，失败或只返回部分分集时按实际返回文件逐集记录，再用剩余集继续尝试池里的其它候选，最多 24 条；无候选可用且还有预算时宿主针对缺集补搜并重新校验。已找到的集照常下载和入库，缺集单独标失败。
- **分集编号与文件名**：支持 `S01E203`、`第203集`、`第20期` 与综艺上/中/下元数据对齐；文件名无法可靠解析或同一分享不同目录有同名文件时，用 `fid`/目录路径映射并在转存中转目录放入 `SxxExx/` 子目录，下载后固化为规范集名。下载、发布、索引的单个分集失败只影响该集，已完成分集保留，重试只处理失败集。
- **只处理夸克**：`search-pansou` 只保留夸克候选，因为现在唯一的转存扩展是 `transfer-quark`。
- **Jellyfin 的元数据依赖出网**：Jellyfin 从 TMDb 取简介和海报，所在主机没有出网时条目只有文件名，扫描还会被超时拖慢。给容器配代理即可，代理进程若跑在别的机器上，那台机器关机就会让元数据刷新重新失败。
- **浏览器播放 4K HEVC 会走转码**：浏览器通常只直通 H.264，Jellyfin 对这类文件返回「不能直接播放、可以转码」；没有硬件加速时转码走 CPU，较慢。
- **Jellyfin 只配了电视节目库时**，电影会写到 `movies/` 下但不会被索引，需要自己添加电影库。
- **经 HTTP 提交的完整流水线**：`guyu-cli` 现在也走 `POST /api/v1/tasks`，但重构后只用空扩展目录验证过提交、4xx 与失败传播，带真实凭据的整条链路没有重跑。

## 6. 已验证与未验证

2026.12.08 在真实环境里跑通了 `on-demand` 的整条链路，第 202 集从转存一直到 Jellyfin 索引完成（任务状态 `done`）：

- 已验证：转存、经 OpenList 下载（1.4 GB，约 50 秒）、整理、发布（经 OpenList 的 Local 存储上传到 NAS，约 56 秒，上传后大小核对一致）、Jellyfin 扫描并确认索引、媒体流和 TMDb 元数据都在。
- 2026.12.12 在真实环境验证：补全任务在本机已齐全时不再直接报「已是最新」，而是从本机媒体库文件重走发布与索引——发布步骤逐个查远端大小并跳过一致的文件，随后触发 Jellyfin 扫描、确认索引后 `done`（4 集，无需重新下载）。
- 只有单元测试覆盖：「目标已存在且大小一致则跳过」、远端文件大小不一致时重新上传、目标目录不可写时的报错路径；后者没有对真实服务触发过，重新上传只在手工修复被截断的上传时实际发生过。
- 未验证：带真实凭据、经 HTTP 提交的完整流水线（`guyu-cli` 重构后未重跑）；发布扩展在 OpenList 令牌权限不足、磁盘写满时的表现；用 SMB/NFS 等其他方式共享目录的部署。

OpenList 容器以非 root 用户（uid 1001）运行，所以媒体目录的属主要改成 1001，否则 Local 存储写不进去。这一步的做法见 [4.1 节](#41-宿主与媒体库不在同一台机器)。

## 7. 排障

| 现象 | 原因 | 处理 |
| --- | --- | --- |
| `component imports instance media-bot:abi/kv` | `EXTENSIONS_DIR` 指向了旧版本编译的 `.wasm` | 设为 `dist/extensions`，并执行 `./scripts/build-extensions.sh` |
| `未配置 PANSOU_BASE_URL` | 没有 `.env`，或变量为空 | 填写后重试；同名环境变量优先于 `.env` |
| PanSou 登录返回 `用户名或密码错误` | 账号不对 | 账号密码以服务端 `PANSOU_AUTH_USERS` 为准 |
| 搜索得到 0 个候选 | 服务器连不上 Telegram，只查频道源会为空 | 扩展已用 `src=all`；若仍为 0，先 `curl` PanSou 确认有结果 |
| `不是夸克分享链接` | 候选是其他网盘 | 扩展已只保留夸克候选；`--link` 时需自己给夸克链接 |
| `夸克接口 HTTP 404` | 接口路径与开放平台不符 | 使用本仓库当前的 `transfer-quark`，并确认 `open-api-drive.quark.cn` 已在扩展里批准 |
| `分享内没有第 N 集，已放弃转存` | 选中的分享里没有目标集 | 换一个分享，或用 `--link` 指定 |
| `OpenList 拒绝写入 …` | `PUBLISH_OPENLIST_ROOT` 对应的存储不可写（常见是目录属主不是容器用户），或路径不是 Local 存储 | 在 OpenList 里确认该存储可写、挂载路径一致，并检查目录属主 |
| `OpenList 挂载目录下未找到文件` | 目录缓存未刷新、`OPENLIST_ROOT` 与挂载路径不一致 | 确认挂载路径，再重试；扩展会逐层刷新并重试 |
| `授权已失效，请重新授权` | refresh token 失效或被解绑 | 在扩展页面重新点「开始授权」→「完成授权」；OpenList 里 Quark 存储的授权是另一套，需要时单独更新 |
| `媒体库未索引到目标文件` | Jellyfin 看不到成品：没配置发布，或发布目标不是 Jellyfin 的媒体根；或 Jellyfin 里没有对应媒体库 | 配好 `PUBLISH_OPENLIST_ROOT`，或让 `MEDIA_ROOT` 就是 Jellyfin 的媒体根；确认 Jellyfin 里有 `tv/` 与 `movies/` 对应的库 |
| Jellyfin 播放时报「无法找到有效的媒体源」 | 条目的媒体流为空：文件在 Jellyfin 探测时还没写完整，探测结果被缓存了 | 对该条目做一次完整刷新：`POST /Items/{id}/Refresh?MetadataRefreshMode=FullRefresh&ReplaceAllMetadata=true`，或在 Jellyfin 界面里「刷新元数据 → 替换所有元数据」。之后 `MediaSources` 里应有 `Video`、`Audio` 流 |
| Jellyfin 里没有简介、海报，`ProviderIds` 为空 | Jellyfin 所在主机访问不了 TMDb（`api.themoviedb.org` 超时），日志里是 `TmdbClientManager.EnsureClientConfigAsync` 的 HttpClient 异常。每次扫描还会因此拖到一两分钟 | 给 Jellyfin 容器配 `HTTP_PROXY` / `HTTPS_PROXY`（compose 的 `environment`，`NO_PROXY` 写 `localhost,127.0.0.1,::1`），重建容器后对条目做一次完整刷新，并把媒体库的元数据语言设为 `zh`、国家设为 `CN`。已在真实环境验证：TMDb 的简介、海报、集标题都能取到。也可以由 guyu 在整理阶段生成 NFO，**未实现** |
| Jellyfin 返回 401 | Key 无效，或用了旧的 `X-Emby-Token` 头 | 重新生成 Key；扩展已改用 `Authorization: MediaBrowser Token` |

## 8. 相关

- [快速开始](/docs/quickstart)
- [配置参考](/docs/configuration)
- [运行与排障](/docs/operations)
- [扩展开发](/docs/extensions)
