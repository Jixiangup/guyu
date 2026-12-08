---
title: 流程逐步详解
description: 一个任务从收到请求到 Jellyfin 能播放，每一步调用哪个接口、带什么参数、按什么规则取舍、失败时什么样。
group: 使用
groupOrder: 2
order: 4
updated: 2026.12.08
---

这一页回答三个问题：每一步**谁来做**，**调用了什么接口、带了什么参数**，**按什么规则取舍**。总览和配置见 [点播全流程](/docs/pipeline)，接口字段以 [API 参考](/api/) 为准。

下文的地址、令牌都是占位符：`<GUYU_URL>` 是宿主地址，`<GUYU_API_TOKEN>` 是 `GUYU_API_TOKEN` 的值，`203.0.113.x` 是示例主机。

## 0. 总览

```mermaid
flowchart TD
  A[1 收到任务<br/>HTTP 或命令行] --> B[2 搜索]
  B --> C[3 校验]
  C --> D[4 决策]
  D --> E[5 转存]
  E --> F[6 下载]
  F --> G[7 整理]
  G --> H[8 发布]
  H --> I[9 通知 Jellyfin]
  I --> J[done]
  B -. 无候选 .-> X[failed]
  C -. 全部被剔除 .-> X
  D -. 拒绝 .-> X
  E -. 转存失败 .-> X
  F -. 下载失败 .-> X
  H -. 发布失败 .-> X
  I -. 超时未索引 .-> X
```

任务的 `stage` 字段和进度只反映「正在做」的那一步。`searching` 只被**补全任务的父任务**使用；普通任务搜索期间 `stage` 仍然是 `queued`，搜索完成后才变成 `validating`。

| `stage` | `progress` | 正在做的事 | 失败时 `error` 的典型内容 |
| --- | --- | --- | --- |
| `queued` | 0 | 等待执行；执行时先做搜索 | `未找到候选资源` |
| `validating` | 20 | 校验插件在剔除、过滤、排序 | `候选校验后无有效资源` |
| `deciding` | 30 | 决策插件选候选；可能停在这里等人确认 | `决策拒绝:…` |
| `transferring` | 40 | 把分享里的目标文件存进夸克网盘 | `分享内没有第 N 集，已放弃转存` |
| `downloading` | 60 | 经 OpenList 下载到宿主的暂存目录 | `OpenList 挂载目录下未找到文件 …` |
| `organizing` | 80 | 宿主按命名规则放进媒体库目录 | `下载文件大小与网盘不一致` |
| `publishing` | 85 | 把成品送到媒体库所在的机器 | `发布到媒体库失败:…` |
| `notifying` | 90 | 触发 Jellyfin 扫描并等待索引 | `媒体库未索引到目标文件` |
| `done` | 100 | 完成 | |

执行是**串行**的：server 里只有一个工作线程，任务按提交顺序一个个跑完，一个任务卡在下载，后面的都在 `queued` 等着。

## 1. 收到任务

有两个入口，进入引擎之后完全一样。

### 1.1 HTTP：`POST /api/v1/tasks`

```sh
curl -i -X POST "<GUYU_URL>/api/v1/tasks" \
  -H "Authorization: Bearer <GUYU_API_TOKEN>" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: 5f0c2b1e-0000-4000-8000-000000000001" \
  -d '{"title":"凡人修仙传","kind":"anime","episode":201,"decision_strategy":"auto"}'
```

| 字段 | 必填 | 规则 |
| --- | --- | --- |
| `title` | 是 | 去掉首尾空白后不能为空，最多 200 个字符。它既是搜索关键词，也是媒体库里的剧名目录 |
| `kind` | 否 | `tv`、`movie`、`anime`。三者决定网盘中转目录名和媒体库目录（见第 8 节）。不填时宿主按 `ANIME_TITLES`（逗号分隔、整串精确匹配）推断：命中为 `anime`，否则 `tv` |
| `episode` | `movie` 不需要；`tv`/`anime` 不填就是**补全任务**（见第 2 节） | 0 到 9999。填了就只处理这一集，并逐个查看分享内容确认含该集 |
| `decision_strategy` | 否 | 决策插件名，`auto` 等价于 `decider-auto`。**不填就用默认决策插件 `decider-user-choice`，任务会停在 `deciding` 等人确认**（见第 5 节） |
| `share_url` | 否 | 给了就**跳过搜索**，直接把这个链接当唯一候选，必须是 http 或 https |
| `decision_params` | 否 | 一个 JSON **字符串**。给决策插件的参数见第 5 节；补全任务里 `{"tmdb_id": 数字}` 用来指定 TMDb 上的剧 |

- 未知字段直接拒绝；校验失败返回 `422`，响应体是 `{"error":{"code","message","details","trace_id"}}`。
- 成功返回 `201`，`Location: /api/v1/tasks/{id}`，响应体是任务当前状态（`stage` 为 `queued`）。
- `Idempotency-Key`：24 小时内同一个键重复提交，返回第一次的结果，不会建出第二个任务；只缓存成功响应。
- 所有 `/api/v1/*` 都要带 `Authorization: Bearer <GUYU_API_TOKEN>`，不收放在 URL 里的 token。每个令牌每 60 秒最多 600 次请求。

提交后宿主先把任务写进 SQLite，再广播一条 `queued` 事件，最后唤醒工作线程。

### 1.2 命令行：`guyu-cli on-demand`

`guyu-cli` 是 server 的 HTTP 客户端，提交的就是上面那个接口，然后轮询任务到终态。先启动 server（`cargo run`），再执行：

```sh
cargo run -p guyu-cli -- on-demand "凡人修仙传" 201 --strategy auto
```

| 参数 | 含义 |
| --- | --- |
| 第一个参数 | 对应 `title` |
| 第二个参数（可选） | 对应 `episode` |
| `--strategy` | 对应 `decision_strategy`；`auto`、`user-choice`、`ai` 分别是 `decider-auto`、`decider-user-choice`、`decider-ai` |
| `--link` | 对应 `share_url`，跳过搜索 |
| `--kind` | `tv`、`movie`、`anime`；缺省时不传 `kind`，由 server 按 `.env` 的 `ANIME_TITLES`（逗号分隔、整串精确匹配）判定：命中为 `anime`，否则 `tv` |
| `--url` | server 地址，缺省用 `GUYU_LISTEN_ADDR`（`0.0.0.0` 换成 `127.0.0.1`） |

令牌和地址都从同一份 `.env` 读取，所以和 server 用同一份配置时不用额外传参。任务到 `done` 退出码为 0；`failed`、请求被拒（4xx）或连不上 server 时为 1，错误信息直接来自 server 的统一错误结构。

## 2. 补全任务（不带集号的 tv/anime）

不填 `episode` 的 `tv`/`anime` 任务不是「随便找个分享全存下来」，而是**补全**：先弄清这部剧已经播出到第几集、媒体库里缺哪几集，再对缺的每一集各走一遍第 3 节起的单集流程。

```mermaid
flowchart TD
  A[补全任务] --> B[metadata-tmdb<br/>查已播出的集]
  B --> C[对比媒体库<br/>算出缺集]
  C -->|没有缺集| D[done：已是最新]
  C --> E[取前 N 个缺集<br/>N = GUYU_COMPLETE_LIMIT]
  E --> F[每个缺集建一个子任务<br/>走完整的单集流程]
  F --> G[done：消息里写补了几集、还缺哪几集]
```

1. **查元数据**（`metadata-tmdb`，需要 `TMDB_API_KEY`）：
   - `GET /3/search/tv?query=<title>&language=zh-CN` 找到这部剧。名称（或原名）规范化后与剧名相等的优先，其次是包含剧名的；`anime` 任务优先动画类，`tv` 任务优先非动画。**没有名称相关的结果就报错，不会退而选第一条**，因为选错剧会拿别的剧的集号去补。要强制指定，在 `decision_params` 里写 `{"tmdb_id": 106449}`。
   - `GET /3/tv/{id}` 取 `last_episode_to_air`，这就是已播出的最新一集，不需要时钟。
   - `GET /3/tv/{id}/season/1` 取第一季的集号。宿主的媒体库统一放 `Season 01`，分享里的文件名也是累计集号，和 TMDb 第一季的编号一致。
2. **算缺集**：已播出的集号，减去 `MEDIA_ROOT` 下 `tv/<title>/Season 01` 里已经有的集号（按文件名识别，不看扩展名）。
3. **限量**：缺集按集号升序，**只取前 `GUYU_COMPLETE_LIMIT` 个**（默认 10，每集约 1 到 2 GB）。缺得更多就再提交一次。
4. **逐集处理**：每一集建一个子任务，`episode` 就是那一集，`kind`、`title` 沿用，`decision_strategy` 没填就用 `auto`（否则每个子任务都会停下来等人点选）。子任务和普通任务一样，有自己的状态和事件，失败可以单独重试。**每个子任务各自搜索、各自挑分享**，所以分享只有 20 或 30 集不是问题：每一集会去找含这一集的分享。
5. **结束**：无论补没补齐，父任务都以 `done` 结束，`message` 里写结果，例如：
   - `补全完成：补了 3 集，已播出的 203 集都齐了`
   - `补了 7 集，仍缺第 60-63 集（已播出到第 203 集）；失败的集：60-63；本次最多处理 10 集（GUYU_COMPLETE_LIMIT），可再提交一次继续补`
   - `已是最新：已播出 203 集，最新第 203 集，媒体库里都有`

父任务的 `stage` 显示为 `searching`，`message` 写着「补全 3/10：第 201 集」。取消父任务会在当前这一集结束后停止，不再开始下一集。

没有安装 metadata 插件时，不带集号的 `tv`/`anime` 任务会被直接拒绝（HTTP 返回 422 `episode_required`，命令行报错）。装了插件但没配 `TMDB_API_KEY` 时，任务以 `failed` 结束，`error` 是 `未配置 TMDB_API_KEY`，不会转存任何东西。

**这一节的元数据查询对着真实的 TMDb 还没有实测**（需要你的 API Key）；选剧、集号计算、缺集计算和限量都有单元测试。

## 3. 搜索

- **插件**：`search-pansou`。
- **何时执行**：任务第一次被执行，`stage` 还是 `queued` 时。
- **给了 `share_url`**：不调用任何接口，直接生成一个候选 `manual`（标题就是 `title`）。

调用的接口（PanSou，地址 `PANSOU_BASE_URL`）：

| 顺序 | 请求 | 参数 |
| --- | --- | --- |
| 1 | `POST /api/auth/login` | JSON `{"username": PANSOU_USER, "password": PANSOU_PASSWORD}`；`PANSOU_USER` 或 `PANSOU_PASSWORD` 缺任何一个就跳过登录，不带认证去搜 |
| 2 | `GET /api/search` | `kw=<title>`、`res=merge`、`src=all`；登录过则带 `Authorization: Bearer <JWT>` |

**搜索只用 `title`，不带集号。** 集号是在校验阶段查看分享内容时才用上的。

对返回结果的取舍规则：

1. 取 `merged_by_type` 里的各网盘类型；**只保留 `quark`**（目前唯一的转存插件是夸克）。
2. 条目的 `note`（资源标题）不为空时，必须**包含** `title`：比较前双方都只保留字母数字并转小写，所以空格、标点、大小写都不影响。
3. 链接必须是 `https://pan.quark.cn/s/…`；有 `password` 且链接里还没有 `pwd` 参数时，补上 `pwd=<提取码>`。
4. 最多保留 **30** 个。每个候选的 `id` 是 `c1`、`c2`……（按保留顺序编号），`meta` 里记录分享者、是否「全集」（`note` 或标题含 全集/合集/全季/完整/full）。

没有任何候选时任务直接 `failed`，`error` 是 `未找到候选资源`。

## 4. 校验

- **插件**：`validator-pansou`（默认校验插件）。`stage` 此时是 `validating`。
- 输入是第 3 节搜索得到的候选和 `{title, episode, kind}`；输出是剔除、排序、去重之后的候选。

按顺序执行的规则：

| 序 | 规则 | 调用的接口 |
| --- | --- | --- |
| a | **噪声过滤**：候选标题含 `sample`、`trailer`、`预告` 的剔除；`files` 里这样命名的文件先去掉，去掉后 `files` 变空的候选也剔除 | 无 |
| b | **链接有效性**：把夸克候选一次性发给 PanSou，`state` 为 `bad` 的剔除；PanSou 不可用就跳过这一步，不报错 | `POST {PANSOU_BASE_URL}/api/check/links`，JSON `{"items":[{"disk_type":"quark","url":"<分享链接>"}]}` |
| c | **查看分享内容**（仅当任务带了 `episode`）：逐个候选看里面有没有该集的视频文件，没有就剔除；命中的文件名写进候选的 `files` | 夸克分享接口，**不需要 Cookie**，见下 |
| d | **排序**：含目标集的优先 → 带「全集」标记的优先 → 识别出的集数多的优先 → 文件大小大的优先 | 无 |
| e | **去重**：同一个分享链接只留排在前面的那条 | 无 |

步骤 c 的细节：

- 先 `POST https://drive-h.quark.cn/1/clouddrive/share/sharepage/token`，JSON `{"pwd_id":"<分享 id>","passcode":"<提取码>"}`，拿到 `stoken`。
- 再 `GET …/share/sharepage/detail`，参数 `pwd_id`、`stoken`、`pdir_fid`（从 `0` 开始）、`_page`、`_size=50` 等；所有夸克请求都要带 `pr=ucpro&fr=pc`。
- 顶层没有就进子目录：**最多 3 层、每个分享最多 12 次列目录**。
- 判定「是这一集」靠文件名：视频扩展名（mkv/mp4/m4v/avi/mov/ts/m2ts/webm）+ 集号识别，支持 `S01E203`、`EP203`、`第203集`、`203.mkv`；多集合并文件、特别篇、番外、预告、花絮不算；`S02E…` 这类非第一季的编号目前不识别。
- 分享被清空或取消（顶层没有任何文件、返回 403 等）算「不可用」，剔除；网络暂时不通则保留，不替用户做判断。
- 总量上限：**最多查看 15 个分享，命中 4 个就停止**。

校验后一个都没剩，任务 `failed`，`error` 是 `候选校验后无有效资源`。

## 5. 决策

- 引擎按 `decision_strategy` 找插件：`auto` 会补成 `decider-auto`，含 `-` 的当作完整插件名；没填就用默认决策插件 `decider-user-choice`。
- 插件返回三种结果：选定一个候选、等待用户、全部拒绝（任务 `failed`，`决策拒绝:…`）。

| 策略 | 行为 |
| --- | --- |
| `decider-auto` | 不问人。先看 `decision_params`：`owner_allowlist`（分享者白名单，命中子集优先）、`prefer`（`full-season` 优先全集标记，`4k` 优先文件名含 4K/2160；缺省就用校验排好的顺序）。**最后取剩下候选里排第一的** |
| `decider-user-choice` | 永远返回「等待用户」，任务停在 `deciding`，消息是 `等待用户选择候选`；候选列表在 `GET /api/v1/tasks/{id}/candidates` 和事件里 |
| `decider-ai` | 调用 OpenAI 兼容接口，让模型只回复候选 id；需要 `AI_BASE_URL`、`AI_API_KEY`、`AI_MODEL`，或在 `decision_params` 里给 |

等待用户时：

- 接入方调用 `POST /api/v1/tasks/{id}/candidates/{candidate_id}/confirm`。只在 `deciding` 阶段允许，其它阶段返回 `409`；多个客户端同时确认，**先到先得**，后到的返回 `409 candidate_already_chosen`。成功返回 `202`。
- 超时兜底（仅 server 模式；命令行 `on-demand` 不能设置 `decision_params`，遇到等待用户会直接结束并提示）：`decision_params` 里的 `timeout_sec`（默认 120，限制在 5 到 3600 秒）到期后，宿主自动用 `fallback`（默认 `decider-auto`）选一个，任务继续往下走。
- 例：`"decision_params": "{\"timeout_sec\":60,\"fallback\":\"decider-auto\"}"`。

决策选定后，`chosen` 记录候选 id，任务进入 `transferring`。**转存失败时不会自动换下一个候选**，任务直接 `failed`。

## 6. 转存

- **插件**：`transfer-quark`，需要 `QUARK_COOKIE`（和 OpenList 里 Quark 存储是同一个账号）。
- 宿主给插件的参数：候选、`dest`（`QUARK_STAGE_FID`，空表示自动用网盘根下的 `guyu-staging`）、`{"episode","title","kind"}`。

步骤和接口（域名 `drive-h.quark.cn`，所有请求都带 `pr=ucpro&fr=pc`，请求头带 `Cookie`）：

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 解析分享链接：必须是 `pan.quark.cn` 的 `/s/<id>`，`pwd` 参数是提取码 | 无 |
| 2 | 拿分享 token | `POST /1/clouddrive/share/sharepage/token`，`{"pwd_id","passcode"}` |
| 3 | 列分享顶层文件 | `GET /1/clouddrive/share/sharepage/detail`，`pdir_fid=0`，每页 50 条，最多 10 页 |
| 4 | **选要转存的文件**（见下） | 顶层没有时逐层进子目录找：最多 3 层、20 次列目录 |
| 5 | 找或建中转目录 `guyu-staging/<分类>/<title>/` | `GET /1/clouddrive/file/sort` 列目录；不存在则 `POST /1/clouddrive/file`，`{"pdir_fid","file_name","dir_path":"","dir_init_lock":false}` |
| 6 | 目标文件已在该目录就**跳过保存** | `GET /1/clouddrive/file/sort` |
| 7 | 保存 | `POST /1/clouddrive/share/sharepage/save`，`{"fid_list","fid_token_list","to_pdir_fid","pwd_id","stoken","pdir_fid":"0","scene":"link"}`，返回 `task_id` |
| 8 | 等任务结束 | `GET /1/clouddrive/task?task_id=…&retry_index=N`，最多查 40 次；`status` 为 2 成功、3 失败 |

分类目录名：`tv` 是 `电视剧`，`anime` 是 `动画`，`movie` 是 `电影`。

**选文件的规则**（这是最关键的一步）：

- 带了 `episode`：只转存**集号等于它的那个视频文件**；候选里已经有校验写进的文件名时，优先用它。同一集有多个版本时留**最大的**。找不到就失败，`error` 是 `分享内没有第 N 集，已放弃转存`，**不会整夹转存**。
- 没带 `episode`：转存整个分享（顶层的所有文件和目录）。
- 转存放在「建目录」之前决定，所以失败时不会在你的网盘里留下空目录。

## 7. 下载

- **插件**：`downloader-openlist`，需要 `OPENLIST_URL`、`OPENLIST_TOKEN`、`OPENLIST_ROOT`。
- 路径规则：OpenList 里的路径 = `OPENLIST_ROOT` + 转存插件返回的路径，如 `/quark-tv/guyu-staging/动画/凡人修仙传/<文件名>`。`OPENLIST_ROOT` 必须等于 OpenList 里那个 Quark 存储的挂载路径。

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 从挂载根往下**逐层刷新** OpenList 的目录缓存（刷新只作用于被列的那一层，新建的目录挂在旧缓存下会报找不到） | `POST /api/fs/list`，`{"path","page":1,"per_page":100,"refresh":true}`，请求头 `Authorization: <OPENLIST_TOKEN>` 和 `Content-Type: application/json` |
| 2 | 在父目录里按文件名找到这个文件，取 `size` 和 `sign`；找不到最多重试 8 次 | 同上 |
| 3 | **宿主**流式下载字节到暂存目录 | `GET <OPENLIST_URL>/p/<路径>?sign=<sign>`，请求头 `Authorization: <OPENLIST_TOKEN>` |
| 4 | 核对大小 | 云端记录的 `size` 必须等于实际下载的字节数，不等就失败 |

下载是宿主进程自己做的，字节落在**运行 guyu 的那台机器**的 `STAGING_DIR` 下（默认 `./staging`，目录不存在会自动创建）。

## 8. 整理

宿主内置，不是插件。输入是暂存目录里的文件。

| 类型 | 目标路径（在 `MEDIA_ROOT` 下） |
| --- | --- |
| `tv`、`anime` | `tv/<title>/Season 01/<title> S01E<集号两位以上>.<扩展名>`，例如 `tv/凡人修仙传/Season 01/凡人修仙传 S01E201.mp4` |
| `movie` | `movies/<title>/<原文件名>` |

规则：

- **集号**优先用任务的 `episode`；没填就从文件名识别（`S01E…`、`EP…`、`第…集`、`…mkv` 开头数字），识别不出来就失败，`无法识别集号`。
- **一律放 `Season 01`**，不做季换算；`anime` 和 `tv` 都放在 `tv/` 下。
- 先核对暂存文件的大小和下载结果一致，再**硬链接**到目标路径；跨磁盘等硬链接不成功时才会出错（电影路径会退回复制）。暂存里的原文件不会删。
- 媒体库里已经有同一集（按集号识别，不看扩展名）就直接用现有的，不会覆盖。

## 9. 发布

- **插件**：`publisher-openlist`。**没有安装任何 publisher 插件时，这一步整体跳过**；安装了但没配置 `PUBLISH_OPENLIST_ROOT`，插件也什么都不做。
- 宿主给插件一组 `{source: 暂存里的相对路径, target: 媒体库内的相对路径, size}`。
- 目标 OpenList 路径 = `PUBLISH_OPENLIST_ROOT` + `target`，路径里不允许出现 `.` 或 `..`。

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 查目标是否已存在且大小一致，是则跳过 | `POST <OPENLIST_URL>/api/fs/get`，`{"path":"…","password":"","page":1,"per_page":0}` |
| 2 | 宿主流式上传 | `PUT <OPENLIST_URL>/api/fs/put`，请求头 `Authorization`、`File-Path`（目标路径整体做百分号编码）、`Content-Type: application/octet-stream` |
| 3 | 看响应：HTTP 状态要 2xx，响应体里的 `code` 要是 200 | |
| 4 | 再查一次大小，必须等于本地大小 | `POST /api/fs/get` |

`PUBLISH_OPENLIST_ROOT` 指向的必须是 OpenList 里**可写**的 Local 存储，且它的根目录就是 Jellyfin 的媒体库根。上传的总超时是 4 小时。

## 10. 通知 Jellyfin

- **插件**：`notifier-jellyfin`，需要 `JELLYFIN_URL`、`JELLYFIN_API_KEY`，可选 `JELLYFIN_MEDIA_ROOT`。
- 所有请求头：`Authorization: MediaBrowser Token="<JELLYFIN_API_KEY>"`。

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 触发扫描 | `POST <JELLYFIN_URL>/Library/Refresh`；`JELLYFIN_MEDIA_ROOT` 非空时带 `?Path=<JELLYFIN_MEDIA_ROOT>/<库目录>`（如 `/media/tv/凡人修仙传`），为空则扫描全库 |
| 2 | 验证已索引 | `GET <JELLYFIN_URL>/Items?Recursive=true&Fields=Path&IncludeItemTypes=Episode,Movie&SortBy=DateCreated&SortOrder=Descending&Limit=200`，在返回的条目 `Path` 里找目标 |

判定规则：配置了 `JELLYFIN_MEDIA_ROOT`，要求某个条目的 `Path` 恰好等于 `<JELLYFIN_MEDIA_ROOT>/<媒体库内相对路径>`；没配置，则要求以 `/<相对路径>` 结尾。

Jellyfin 的扫描是异步的，所以宿主**每 2 秒查一次，最多 45 次（约 90 秒）**。单次查询失败不会立刻放弃，最后一次仍失败才报错。超时没出现则任务 `failed`，`error` 是 `媒体库未索引到目标文件`。

> 不用按文件名搜索，因为 Jellyfin 取到元数据之后，条目名会变成剧集标题（如「慕兰之战27」），不再等于文件名。

## 11. 结束、失败、重试、取消

- 全部成功：`stage` 为 `done`，`progress` 100，事件 `done` 会被 WebSocket、SSE、Webhook 推给接入方。
- 任意一步失败：`stage` 变成 `failed`，`error` 是原因，不会自动重试。
- `POST /api/v1/tasks/{id}/retry`：只有 `failed` 的任务可以，其它阶段返回 `409`。重试会把任务重置回 `queued`、**清空候选**，**从搜索重新开始**。已转存的文件、已上传的文件会被第 6、9 节的「已存在则跳过」规则识别，不会重复占用空间。
- `POST /api/v1/tasks/{id}/cancel`：未结束的任务会变成 `cancelled`，工作线程发现后停止；已结束的返回 `409`；对已取消的任务重复调用是幂等的。
- `DELETE /api/v1/tasks/{id}`：软删除，未结束的会先取消；任务不存在也返回 `204`。

## 12. 怎么看进度

| 方式 | 接口 |
| --- | --- |
| 轮询 | `GET /api/v1/tasks/{id}`，看 `stage`、`progress`、`message`、`error` |
| 实时推送 | `GET /api/v1/events`（WebSocket，不能用 URL 带令牌，要用 `Authorization` 头）；可加 `?task_id=<id>` 或 `?stage=<stage>`，连上后先补发当前快照，再推增量 |
| 降级推送 | `GET /api/v1/events/stream`（SSE），事件名是 `task` |
| 回调 | 配了 `GUYU_WEBHOOK_URL` 与 `GUYU_WEBHOOK_SECRET`，宿主在阶段变化和终态时 `POST` 事件，签名在 `X-Guyu-Signature` |

事件字段、过滤与背压规则见 [接入方开发指南](/docs/integration)。

## 13. 目前没做的

- 转存失败时不会自动换下一个候选，只会 `failed`，需要重试或指定其它分享。
- 不做季换算，只认第一季的 `S01E…` 编号和累计集号。
- 补全任务的元数据只用于算缺集，不参与「选哪个分享」；每个缺集独立搜索和挑分享，没有跨集共用搜索结果，所以缺得多时较慢。
- 缺集只对照 `MEDIA_ROOT` 这台机器上的媒体库；如果 Jellyfin 里有、但宿主本机的 `MEDIA_ROOT` 里没有，会被当成缺集重新补。
- 元数据只看 TMDb 第一季的累计集号，多季编号的剧还没处理。
- 查看分享内容有次数上限（15 个分享、命中 4 个就停），候选特别多时靠后的不会被检查。
- 经 HTTP 提交后走完整流水线，重构后还没用真实凭据重跑（提交、4xx 与失败传播已验证）；本页的接口与参数是按代码和 2026-12-08 的点播实测整理的。
