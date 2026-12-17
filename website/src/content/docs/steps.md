---
title: 流程逐步详解
description: 一个任务从收到请求到 Jellyfin 能播放，每一步调用哪个接口、带什么参数、按什么规则取舍、失败时什么样。
group: 使用
groupOrder: 2
order: 4
updated: 2026.12.15
---

这一页回答三个问题：每一步**谁来做**，**调用了什么接口、带了什么参数**，**按什么规则取舍**。总览和配置见 [点播全流程](/docs/pipeline)，接口字段以 [API 参考](/api/) 为准。

下文的地址、令牌都是占位符：`<GUYU_URL>` 是宿主地址，`<GUYU_API_KEY>` 是 `GUYU_API_KEY` 的值，`203.0.113.x` 是示例主机。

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

上图是一份点播方案的示例。`status` 是调度状态，`step` 标识当前步骤，`items` 记录各集的状态与原因。

## 1. 收到任务

任务是两步进入引擎的：先保存**草稿**（宿主异步补全真实元数据），再显式点「开始任务」入队。有两个入口，开始之后完全一样。

### 1.1 HTTP：`POST /api/v1/tasks` → `POST /api/v1/tasks/{id}/start`

```sh
curl -i -X POST "<GUYU_URL>/api/v1/tasks" \
  -H "Authorization: Bearer <GUYU_API_KEY>" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: 5f0c2b1e-0000-4000-8000-000000000001" \
  -d '{"media_id":"med_01h8xample","season":1,"episodes":[201],"decision_strategy":"auto"}'
```

| 字段 | 必填 | 规则 |
| --- | --- | --- |
| `media_id` | 否 | 把任务挂到已加入媒体库的作品上。指定后宿主补齐 `title` 与 `kind`，`title` 可以省略；媒体不存在返回 404 `media_not_found` |
| `title` | 不带 `media_id` 时必填 | 去掉首尾空白后不能为空，最多 200 个字符。它既是搜索关键词，也是媒体库里的剧名目录；带 `media_id` 时以媒体记录为准 |
| `kind` | 否 | 只有 `series`（剧集，有季与集）和 `movie`（电影）两个值，省略时按 `series` 处理。动画、综艺属于题材，由元数据扩展派生到 `categories`，不能手动指定 |
| `season` | 否 | 目标季，1 到 99。省略时先按片名末尾的「第 X 季 / Season X」推断，再缺省为第 1 季；`episodes` 是这一季内的集号。电影不需要 |
| `episodes` | `movie` 不需要；`series` 不填或传 `[]` 就是**补全任务**（见第 2 节） | 任务目标集号集合，唯一字段：单集 `[201]`，多集 `[201,202]`。0 到 9999，宿主排序去重；逐个查看分享内容确认覆盖完整目标集 |
| `decision_strategy` | 否 | 决策扩展名，`auto` 等价于 `decider-auto`。显式指定时覆盖方案中的决策步骤。交互点选时任务在 `parked` 等待确认（见第 5 节） |
| `share_url` | 否 | 给了就**跳过搜索**，直接把这个链接当唯一候选，必须是 http 或 https |
| `decision_params` | 否 | 一个 JSON **字符串**。给决策扩展的参数见第 5 节；补全任务里 `{"tmdb_id": 数字}` 用来指定 TMDb 上的剧 |
| `profile` | 否 | 保存草稿时使用的方案名；省略时用当前默认方案，方案快照随任务保存 |
| `force` | 否 | 开始任务时跳过「这些集已在媒体库」的检查，重新下载替换 |

- 未知字段直接拒绝；字段校验失败返回 `422`，响应体是 `{"error":{"code","message","details","trace_id"}}`。
- 控制台的路径是先在搜索台加入媒体库，再在作品详情里选季选集点播，建任务时带 `media_id`；直接调 HTTP 时不带 `media_id` 也可以，宿主按 `title` 临时匹配，但匹配范围与结果不如挂到媒体上稳定。
- 创建成功返回 `201`，`Location: /api/v1/tasks/{id}`，响应体是草稿（`status` 为 `draft`）。草稿不会入队。
- 宿主随后用已激活的 metadata 扩展异步查询展示元数据；`metadata.status` 区分 `loading`、`matched`、`no_match`、`no_extension`、`failed`，失败可调用 `POST /api/v1/tasks/{id}/metadata/refresh` 重查。
- 草稿用 `PATCH /api/v1/tasks/{id}` 改执行参数；改完调用 `POST /api/v1/tasks/{id}/start` 才入队。执行校验（补全需要 metadata 扩展、指定集是否都已在媒体库）在开始时进行，失败返回 `422`/`409` 并保留草稿。
- 开始成功后返回 `202`，`status` 变成 `queued`，执行参数锁定；重复开始只入队一次。
- `Idempotency-Key`：24 小时内同一个键重复提交，返回第一次的结果，不会建出第二个任务；只缓存成功响应。
- 所有 `/api/v1/*` 都要带 `Authorization: Bearer <GUYU_API_KEY>`，不收放在 URL 里的 token。每个令牌每 60 秒最多 600 次请求。

开始成功后宿主广播一条 `queued` 事件并唤醒工作线程。worker 领取时原子地记下首次领取事实；只有从未被领取的排队任务可以用 `/unqueue` 取消排队，再用 `/revert-to-draft` 转回草稿。

### 1.2 命令行：`guyu-cli on-demand`

`guyu-cli` 是 server 的 HTTP 客户端，提交的就是上面那个接口，然后轮询任务到终态。先启动 server（`cargo run`），再执行：

```sh
cargo run -p guyu-cli -- on-demand "凡人修仙传" 201 --strategy auto
```

| 参数 | 含义 |
| --- | --- |
| 第一个参数 | 对应 `title` |
| 第二个参数（可选） | 对应 `episodes`（单集或区间） |
| `--strategy` | 对应 `decision_strategy`；`auto`、`user-choice`、`ai` 分别是 `decider-auto`、`decider-user-choice`、`decider-ai` |
| `--link` | 对应 `share_url`，跳过搜索 |
| `--kind` | `series`、`movie`；缺省时不传 `kind`，server 按 `series` 处理 |
| `--url` | server 地址，缺省用 `GUYU_LISTEN_ADDR`（`0.0.0.0` 换成 `127.0.0.1`） |

令牌和地址都从同一份 `.env` 读取，所以和 server 用同一份配置时不用额外传参。任务到 `done` 退出码为 0；`failed` 或 `partial`、请求被拒（4xx）或连不上 server 时为 1，错误信息直接来自 server 的统一错误结构。

## 2. 补全任务（不带集号的 series）

不填 `episodes` 的 `series` 任务不是「随便找个分享全存下来」，而是**补全**：先弄清目标季已经播出到第几集、媒体库里缺哪几集，再在同一任务里处理本批缺集。`movie` 没有补全，必须给分享或让搜索跑完整流程。

```mermaid
flowchart TD
  A[补全任务] --> B[metadata-tmdb<br/>查已播出的集]
  B --> C[本机文件 ∪ 发布记录<br/>算出缺集]
  C -->|没有缺集、不能续跑发布| D[done：已是最新]
  C -->|没有缺集、可从本机续跑发布| D2[从本机已有文件续跑发布<br/>补齐媒体库缺集后 done]
  C --> E[取前 N 个缺集<br/>N = GUYU_COMPLETE_LIMIT]
  E --> F[按方案处理本批缺集]
  F --> G[按各集结果汇总任务状态]
```

1. **查元数据**（`metadata-tmdb`，需要 `TMDB_API_KEY`）：
   - `GET /3/search/tv?query=<title>&language=zh-CN` 找到这部剧。名称（或原名）规范化后与剧名相等的优先，其次是包含剧名的；**没有名称相关的结果就报错，不会退而选第一条**，因为选错剧会拿别的剧的集号去补。要强制指定，在 `decision_params` 里写 `{"tmdb_id": 106449}`。
   - 指定了 `season` 时，逐个核对候选剧是否真有这一季，避免同名动画与真人版拿错；标题末尾的「第 X 季 / Season X」也算指定。
   - `GET /3/tv/{id}` 取 `last_episode_to_air`，这就是已播出的最新一集，不需要时钟。
   - `GET /3/tv/{id}/season/{season}` 取目标季的集号。媒体库按目标季放在 `tv/<title>/Season NN/`，文件名也按季编号（见第 8 节）。
2. **算缺集**：目标季已播出的集号，减去 `MEDIA_ROOT` 下 `tv/<title>/Season NN` 里已经有的集号（按文件名识别，不看扩展名），再减去同标题、同季已成功发布的任务记录；开启发布后清理时，本机副本已删掉的集仍按发布记录算已入库。
3. **限量**：缺集按集号升序，**只取前 `GUYU_COMPLETE_LIMIT` 个**（默认 10，每集约 1 到 2 GB）。缺得更多就再提交一次。
4. **处理本批缺集**。扩展接收同一任务中的集号列表。部分集成功又有失败时，任务为 `partial`。
5. **合起来没有缺集时**：宿主会看方案里有没有可续跑的发布步骤，以及 `MEDIA_ROOT` 里是否仍留着已播出的全部本机文件。可以从本机续跑时，把文件重新走一遍发布与索引，远端媒体库里缺失或没传完的集会补齐，确认全部索引后才 `done`；否则直接 `done`，消息是「已是最新」。仅凭发布记录齐全时不会重新下载，也不会核对远端当前是否还在。

没有安装 metadata 扩展时，不带集号的 `series` 任务会被直接拒绝（HTTP 返回 422 `episode_required`，命令行报错）。装了扩展但没配 `TMDB_API_KEY` 时，任务以 `failed` 结束，`error` 是 `未配置 TMDB_API_KEY`，不会转存任何东西。多季作品请显式传 `season`，否则按第 1 季补全。

**这一节的元数据查询对着真实的 TMDb 还没有实测**（需要你的 API Key）；选剧、集号计算、缺集计算和限量都有单元测试。

## 3. 搜索

- **扩展**：`search-pansou`。
- **何时执行**：方案执行到搜索扩展时。
- **给了 `share_url`**：不调用任何接口，直接生成一个候选 `manual`（标题就是 `title`）。

调用的接口（PanSou，地址 `PANSOU_BASE_URL`）：

| 顺序 | 请求 | 参数 |
| --- | --- | --- |
| 1 | `POST /api/auth/login` | JSON `{"username": PANSOU_USER, "password": PANSOU_PASSWORD}`；`PANSOU_USER` 或 `PANSOU_PASSWORD` 缺任何一个就跳过登录，不带认证去搜 |
| 2 | `GET /api/search` | `kw=<title>`、`res=merge`、`src=all`；登录过则带 `Authorization: Bearer <JWT>` |

**搜索按收益从高到低生成有上限的查询计划，先精准后泛搜。** 单集或多集补搜会先查 `S07E05`、`第5集`、综艺「第10期/第10期下」这类实际命名，再查「第4季」「第四季」、目标季年份和作品原名/可靠别名（`title`、`meta`/`params` 里的 `original_title`、`aliases`），最后才用不带季集的泛片名兜底。一次最多执行 10 条查询；泛搜单条最多贡献 60 个候选并给后续精准查询留出名额，候选总数仍为 120。多季作品使用目标季自己的首播年份（没有季日期时才退回作品首播年份）。

每条关键词独立返回结果：某条超时、限流或返回异常时只记入失败统计，其它查询已经取得的候选继续进入校验；只有全部查询都失败才报「搜索服务不可用」，查询都成功但没有任何结果报「搜索无命中」。校验后仍有缺集且还有预算时，宿主会带上 `missing_episodes` 再做一轮有针对性的搜索和校验。

对返回结果的取舍规则：

1. 取 `merged_by_type` 里的各网盘类型；**只保留 `quark`**（目前唯一的转存扩展是夸克）。
2. 条目的 `note`（资源标题）不为空时，必须**包含** `title`：比较前双方都只保留字母数字并转小写，所以空格、标点、大小写都不影响。
3. 链接必须是 `https://pan.quark.cn/s/…`；有 `password` 且链接里还没有 `pwd` 参数时，补上 `pwd=<提取码>`。
4. 最多保留 **120** 个。每个候选的 `id` 是 `c1`、`c2`……（按保留顺序编号），`meta` 里记录分享者、是否「全集」（`note` 或标题含 全集/合集/全季/完整/full）。候选池大一些，多集任务才有机会从多条分享里交叉凑齐覆盖。

没有任何候选时搜索扩展按原因返回「搜索服务不可用（N 个查询全部失败，附各查询原因）」或「搜索无命中」；部分查询失败但仍有候选时只记警告并继续。

## 4. 校验

- **扩展**：`validator-pansou`。
- 输入是第 3 节搜索得到的候选、搜索查询 `{title, season, year, kind, categories}` 与完整目标集号 `CallContext.episodes`；输出是剔除、排序、去重之后的候选。单集查询里的 `episode` 从目标集合推导。任务请求里的 `categories` 会随查询传给扩展，扩展可以据此调整匹配，但分类本身由元数据决定、不接受用户输入。

按顺序执行的规则：

| 序 | 规则 | 调用的接口 |
| --- | --- | --- |
| a | **噪声过滤**：候选标题含 `sample`、`trailer`、`预告` 的剔除；`files` 里这样命名的文件先去掉，去掉后 `files` 变空的候选也剔除 | 无 |
| b | **链接有效性**：把夸克候选一次性发给 PanSou，`state` 为 `bad` 的剔除；PanSou 不可用就跳过这一步，不报错 | `POST {PANSOU_BASE_URL}/api/check/links`，JSON `{"items":[{"disk_type":"quark","url":"<分享链接>"}]}` |
| c | **查看分享内容**（任务带了目标集号时）：逐个候选看里面有没有目标集的视频文件，覆盖不完整的按结论剔除或排后；命中的文件路径写进候选的 `files`，`meta.episode_entries` 记录每集的 `fid`/`name`/`path` | 夸克分享接口，**不需要 Cookie**，见下 |
| d | **排序**：覆盖结论优先 → 已确认目标集数多优先 → 标题或文件名明确写出目标季的优先 → 有直出视频而非压缩包的优先 → 作品标题命中、摘要集号、目标年份、全集标签与来源可信度信号 → 命中文件数少优先 → 文件大小大的优先 | 无 |
| e | **去重**：同一个分享链接只留排在前面的那条 | 无 |

步骤 c 的细节：

- 校验按**完整目标集号**进行：多集任务用宿主传入的 `CallContext.episodes`（重试时是仍未完成的集号）；单集也从目标集合推导出一个 `episode` 查询，但完整目标集仍通过 `CallContext.episodes` 传入。电影按分享里是否有可读视频文件判断。不再只看第一集，也不用标题或全集标记冒充实际覆盖。
- 宿主会把目标季每一集的**原始标题与首播日期**放进 `SearchQuery.params`。校验优先用「第10期上/中/下」这样的期号与分段 token 对齐；播出日期只作辅助证据，同一天有多集时不能单凭日期分配。文件名无法区分时再用目录路径里的 `S01E05`、`第5集`、期号或年份证据定位，同一分享不同目录的同名文件按 `fid`/`path` 分开记录。没有元数据时退回按数字识别。
- 目标季有年份时，标题、note 或文件名里明确写着别的年份（例如目标第 7 季是 2026、候选是 2019/2012）的候选会直接剔除；多季作品按该季自己的首播年份判断，不会拿第一季的首播年份（例如 2019）筛掉 2026 年才上线的后续季。所有候选都不匹配时任务失败并写明「没有找到 2026 年的版本；搜索到的候选是 …」，不会把别的翻拍当成目标下载。
- 每个分享只遍历一次目录，同时检查全部目标集；命中全部目标就提前结束，否则把目录走完再下结论。根目录 `v2/detail` 超过 200 条会继续翻页；子目录分页、嵌套层数和列目录次数都有上限，多个候选共享一次校验的总预算。缺少 `data.list` 视为响应无效而不是空目录；重复返回同一页判为分页不完整，保留已确认集为待验证。
- 覆盖结论分四类：`complete`（目标全中）、`partial`（命中一部分，其余已确认不在分享内）、`missing`（范围完整但一个都没命中）、`unverified`（分页/深度/预算/网络不足，不能确认缺集）。判定缺集前必须确认检查范围完整；预算耗尽时保留已确认的集号，其余标为待验证。
- 盘点按「能补多少缺集」排序，跨分享累计已确认集号；目标集全部凑齐后再留少量**已验证**备选就停止，避免把预算耗在重复的全集分享上；只有「待验证」而没有确认覆盖的候选不占备选名额。标题里明确写着别的季（例如目标第 4 季、标题「第二季」）的候选在盘点前就剔除。
- 同一个分享 id + 同一个提取码才算等价候选：盘点前先合并等价候选，避免重复消耗预算；不同提取码不合并。
- 旧的 `drive-h.quark.cn` 分享接口已下线，改用 `POST https://drive-pc.quark.cn/1/clouddrive/share/sharepage/v2/detail`，JSON `{"pwd_id":"<分享 id>","passcode":"<提取码>","page":1,"size":200,"force":0}`。这一调用同时返回 `token_info.stoken` 和顶层 `detail_info.list`，公开分享不需要登录态。
- 进子目录用 `GET …/share/sharepage/detail`，参数 `pwd_id`、`stoken`、`pdir_fid`、`_page`、`_size=50` 等；所有夸克请求带 `pr=ucpro&fr=third`。
- 顶层没有就进子目录：**最多 3 层、每个分享最多 8 次列目录**。
- 判定「是这一集」先看文件名：视频扩展名（mkv/mp4/m4v/avi/mov/ts/m2ts/webm）+ 集号识别，支持 `S01E203`、`EP203`、`第203集`、`第20期`（综艺）、`203.mkv`；带季标记的编号会核对季号，多集合并文件、特别篇、番外、预告、花絮不算。电影也会排除预告/花絮/样片，只把可读视频当正片候选。
- 分享侧错误码（`410xx`：已取消、不存在、被封禁、内容违规等）算「不可用」，剔除；只有网络错误、限速、5xx 或未知业务码才保留候选，不替用户做判断。
- 总量上限：**最多查看 32 个分享、96 次列目录**；目标集已凑齐时提前结束。没有凑齐的集会原样写进 `missing_episodes`，失败信息按区间说明缺哪几集。

校验后一个都没剩，任务 `failed`，`error` 是 `候选校验后无有效资源`，并带上已确认的缺口。

## 5. 决策

- 引擎按 `decision_strategy` 找扩展：`auto` 会补成 `decider-auto`，含 `-` 的当作完整扩展名；没填就使用方案中的决策扩展。
- 扩展返回三种结果：选定一个候选、等待用户、全部拒绝（任务 `failed`，`决策拒绝:…`）。

| 策略 | 行为 |
| --- | --- |
| `decider-auto` | 不问人。先看 `decision_params`：`owner_allowlist`（分享者白名单，命中子集优先）、`prefer`（`full-season` 优先全集标记，`4k` 优先文件名含 4K/2160；缺省就用校验排好的顺序）。**最后取剩下候选里排第一的** |
| `decider-user-choice` | 永远返回「等待用户」，任务停在 `parked`，消息是 `等待用户选择候选`；候选列表在 `GET /api/v1/tasks/{id}/candidates` 和事件里 |
| `decider-ai` | 调用 OpenAI 兼容接口，让模型只回复候选 id；需要 `AI_BASE_URL`、`AI_API_KEY`、`AI_MODEL`，或在 `decision_params` 里给 |

等待用户时：

- 接入方调用 `POST /api/v1/tasks/{id}/candidates/{candidate_id}/confirm`。只在 `parked` 状态允许，其它阶段返回 `409`；多个客户端同时确认，**先到先得**，后到的返回 `409 candidate_already_chosen`。成功返回 `202`。
- 超时兜底（仅 server 模式；命令行 `on-demand` 不能设置 `decision_params`，遇到等待用户会直接结束并提示）：`decision_params` 里的 `timeout_sec`（默认 120，限制在 5 到 3600 秒）到期后，宿主自动用 `fallback`（默认 `decider-auto`）选一个，任务继续往下走。
- 例：`"decision_params": "{\"timeout_sec\":60,\"fallback\":\"decider-auto\"}"`。

决策选定后，`chosen` 记录候选 id，任务继续执行方案中的下一步。**转存失败会自动换下一个候选**：宿主按剩余集数、覆盖档位和是否失败过排序，最多尝试 24 条；人工选中的候选失败则回到候选选择。

多集任务允许「部分成功」：宿主按实际返回的文件和 `episode_entries`/目录标记逐集确认，只把真正返回的集标为已转存；仍缺的集继续换源，已经转存到的集继续下载、发布、入库。下载/发布/索引扩展遇到单个分集失败时保留成功分集，受影响分集单独记失败，重试只重跑这些分集。任务以 `partial` 结束并给出缺口，不会把一条分享缺少的集或下载/发布失败伪装成完成。

## 6. 转存

- **扩展**：`transfer-quark`。不需要 Cookie，也不需要配置 token：安装后在扩展页面点「开始授权」，浏览器确认后点「完成授权」。凭据保存在扩展私有 KV 里，和 OpenList 里 Quark 存储使用同一个网盘账号。
- 宿主给扩展的参数：候选、`dest`（`QUARK_STAGE_FID`，空表示自动用网盘根下的 `guyu-staging`）、`{"episodes","title","kind","season","categories"}`；完整目标集号还会通过 `CallContext.episodes` 传入。`categories` 用来决定中转目录归类，不参与结构判断。

授权和请求链路（域名 `open-api-drive.quark.cn`，请求都带签名）：

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 0 | 首次授权：取授权页 URL，保存待完成会话；用户在浏览器确认后，用 `page_code` 换一次性授权码，再换整套凭据 | `POST /agent/v1/get_authorize_page_url`；`GET /agent/v1/oauth/get_aac_by_pagecode`；`GET /agent/v1/oauth/agent_auth_code` |
| 0b | access token 过期时自动轮换；只写回一整套新凭据 | `POST /agent/v1/oauth/access_token/rotate`，`{"refresh_token","device_id"}` |
| 1 | 解析分享链接：必须是 `pan.quark.cn` 的 `/s/<id>`，`pwd` 参数是提取码 | 无 |
| 2 | 拿 stoken 并读分享顶层 | `POST https://drive-pc.quark.cn/1/clouddrive/share/sharepage/v2/detail`，`{"pwd_id","passcode","page":1,"size":200,"force":0}`，从 `token_info.stoken` 和 `detail_info.list` 取 |
| 3 | **选要转存的文件**（见下） | 顶层没有时逐层进子目录找：`GET https://drive-pc.quark.cn/1/clouddrive/share/sharepage/detail`，`pdir_fid` 为分享内目录 fid |
| 4 | 找或建中转目录 `guyu-staging/<分类>/<title>/`；配置了 `QUARK_STAGE_FID` 时用它作为根 | `POST /open/v1/file/list` 列目录；不存在则 `POST /open/v1/dir`，`{"dir_path","pdir_fid"}` |
| 5 | 目标文件已在该目录就**跳过保存** | `POST /open/v1/file/list` |
| 6 | 保存指定文件 | `POST /open/v1/share/saveas`，`{"pwd_id","stoken","to_pdir_fid","fid_list","fid_token_list"}`，返回 `task_id`；不传 `save_all` |
| 7 | 等任务结束 | `POST /open/v1/task/query`，`{"task_id"}`，最多查 40 次；`status` 为 2 成功、3 失败、4 暂停 |

`open-api-drive.quark.cn` 上的请求带 `x-pan-client-id`、`x-pan-tm`、`x-pan-token`（`sha256("METHOD&path&毫秒时间戳&sign_key")`）和 `Authorization: Bearer <access_token>`；分享详情走 `drive-pc.quark.cn` 的网盘接口，不签名，只带 `Authorization`。两类请求的查询参数里都有 `req_id`、`access_token`、`device_id`。签名用的客户端标识是官方 Skill 1.0.26 里分发的第三方 agent 身份，不是用户凭据。

中转目录按作品分类归类：`movie` 是 `电影`；`series` 里带 `animation` 分类的是 `动画`，带 `variety` 分类的是 `综艺`，其余是 `电视剧`。配置了 `QUARK_STAGE_FID` 时，返回给下载端的路径前缀不是写死的 `staging`，而是先用 `GET /open/v1/file/info` 读出该 fid 的真实目录名，再逐级向上拼到根目录，所以像 `/guyu-staging/电视剧/…` 或嵌套目录都能对上 OpenList 里的实际路径。

**选文件的规则**（这是最关键的一步）：

- 带了目标集号（`episodes` 非空）：优先按校验写入候选 `meta.episode_entries` 的 `episode → fid/path` 映射逐集选文件，同名文件按稳定 `fid` 和目录路径区分；只有手动链接等没有校验映射的入口才退回文件名 + `episode_hints`（综艺期号/日期）识别。每集只选一个版本（直出视频优先于 zip，再取较大版本）。根目录只命中部分目标时继续进子目录找剩余集；找不到的集不会阻止已找到的集转存，扩展只返回实际保存成功的路径。文件名无法被宿主稳定解析，或同名文件属于不同集时，会放进 `SxxExx/` 子目录供后续下载/入库逐集确认。
- 没带目标集号但候选带了明确文件名：只转存这些文件；电影从可读正片中选一个最佳版本（排除预告/花絮/样片），一个都对不上就失败，不回退成整个分享。
- 没带目标集号也没有文件名：同样只选可读视频（电影选最佳正片），不整夹转存目录和无关文件。
- 转存放在「建目录」之前决定；选中文件为空时直接结束，所以失败时不会在你的网盘里留下空目录，也不会误触发整链接转存。

### 候选失效与换源

校验只把有可靠证据（分享侧错误码）的候选判为永久失效；网络、限流、响应异常和预算耗尽都按待验证保留，文案会说明失败阶段与下一步，不会统一写成「链接失效」。

转存阶段只处理仍未完成的分集，并记住本轮试过的候选：

- 自动选中的候选确认失效或缺少目标集文件时，在有界候选池里换下一个已验证、能覆盖剩余集数的候选；每次切换都记下目标集号、原因与执行轮次，任务活动里能看到。
- 人工选中的候选失败时，任务回到候选选择并保留失败原因，由用户选下一项。
- 转存写请求结果未知（超时或连接中断）时，先核对远端目录里目标文件是否已经出现，再决定重试或换源，避免重复转存。
- 重试只把失败分集放回待处理，已完成分集保留；上一轮失败与换源记录继续可见。诊断只记脱敏候选 ID 与错误码。

## 7. 下载

- **扩展**：`downloader-openlist`，需要 `OPENLIST_URL`、`OPENLIST_TOKEN`、`OPENLIST_ROOT`。
- 路径规则：OpenList 里的路径 = `OPENLIST_ROOT` + 转存扩展返回的路径，如 `/quark-tv/guyu-staging/动画/凡人修仙传/<文件名>`。`OPENLIST_ROOT` 必须等于 OpenList 里那个 Quark 存储的挂载路径。

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 从挂载根往下**逐层刷新** OpenList 的目录缓存（刷新只作用于被列的那一层，新建的目录挂在旧缓存下会报找不到） | `POST /api/fs/list`，`{"path","page":1,"per_page":100,"refresh":true}`，请求头 `Authorization: <OPENLIST_TOKEN>` 和 `Content-Type: application/json` |
| 2 | 在父目录里按文件名找到这个文件，取 `size` 和 `sign`；找不到最多重试 8 次 | 同上 |
| 3 | **宿主**流式下载字节到暂存目录 | `GET <OPENLIST_URL>/p/<路径>?sign=<sign>`，请求头 `Authorization: <OPENLIST_TOKEN>` |
| 4 | 核对大小 | 云端记录的 `size` 必须等于实际下载的字节数，不等就失败 |

下载是宿主进程自己做的，字节落在**运行 guyu 的那台机器**的 `STAGING_DIR` 下（默认 `./staging`，目录不存在会自动创建）。

## 8. 整理

宿主内置，不是扩展。输入是暂存目录里的文件。

| 类型 | 目标路径（在 `MEDIA_ROOT` 下） |
| --- | --- |
| `series` | `tv/<title>/Season NN/<title> SNNE<集号两位以上>.<扩展名>`，例如第 2 季第 3 集是 `tv/凡人修仙传/Season 02/凡人修仙传 S02E03.mp4` |
| `movie` | `movies/<title>/<原文件名>` |

规则：

- **集号**优先用任务的 `episodes`（单集时就是这一集）；没填就从文件名识别（`S01E…`、`EP…`、`第…集`、`…mkv` 开头数字），识别不出来就失败，`无法识别集号`。
- **按目标季归档**。文件名里写了季就必须和目标季一致，例如目标第 2 季时 `S01E03` 会被拒绝（`文件属于第 1 季，不是目标第 2 季`）；文件名没写季时只按集号匹配。动画、综艺也是剧集，仍放在 `tv/` 下，不单独建目录。
- 先核对暂存文件的大小和下载结果一致，再**硬链接**到目标路径；跨磁盘等硬链接不成功时才会出错（电影路径会退回复制）。暂存里的原文件不会删。
- 媒体库里已经有同一集（按集号识别，不看扩展名）就直接用现有的，不会覆盖。

## 9. 发布

- **扩展**：`publisher-openlist`。**没有安装任何 publisher 扩展时，这一步整体跳过**；安装了但没配置 `PUBLISH_OPENLIST_ROOT`，扩展也什么都不做。
- 宿主给扩展一组 `{source: 暂存里的相对路径, target: 媒体库内的相对路径, size}`。
- 目标 OpenList 路径 = `PUBLISH_OPENLIST_ROOT` + `target`，路径里不允许出现 `.` 或 `..`。

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 查目标是否已存在且大小一致，是则跳过 | `POST <OPENLIST_URL>/api/fs/get`，`{"path":"…","password":"","page":1,"per_page":0}` |
| 2 | 宿主流式上传 | `PUT <OPENLIST_URL>/api/fs/put`，请求头 `Authorization`、`File-Path`（目标路径整体做百分号编码）、`Content-Type: application/octet-stream` |
| 3 | 看响应：HTTP 状态要 2xx，响应体里的 `code` 要是 200 | |
| 4 | 再查一次大小，必须等于本地大小 | `POST /api/fs/get` |
| 5 | 按 `PUBLISH_OPENLIST_VERIFY` 校验：`full` 读整份远端文件比对 sha256；`sample` 只读首/中/尾各 4 MiB；`size` 只比大小 | `http::digest` 或 `http::digest-range` |

`PUBLISH_OPENLIST_ROOT` 指向的必须是 OpenList 里**可写**的 Local 存储，且它的根目录就是 Jellyfin 的媒体库根。上传的总超时是 4 小时。校验档位默认 `full`；`sample` 适合一季批量发布，避免把整季重新下载一遍，但只保证首/中/尾三个区间；`size` 只保证字节数，`full` 才保证逐字节一致。

发布步骤是幂等的：远端已存在且大小一致的文件直接跳过，大小不一致（上次没传完）或缺失的才重新上传。任务在整理/发布阶段被打断后重试、或补全任务发现本机已齐全时，宿主会把 `MEDIA_ROOT` 里已整理的文件链接回暂存目录，从发布步骤续跑，不重新下载。

设置 `GUYU_CLEANUP_PUBLISHED_LOCAL=1`（默认关闭）后，任务全部成功（最终 `done`，不含 `partial`）时，宿主会在发布与索引步骤都完成后按 `published_files` 记录删除 `source` 指向的暂存文件和 `target` 指向的 `MEDIA_ROOT` 副本；两份目录项都删除后磁盘空间才释放。`partial`、`failed`、`cancelled` 不清理本机副本；这个开关只对之后结束的任务生效，旧任务留下的副本不会自动追溯清理。清理后「是否已入库」由本机现存文件与同标题、同季的任务发布记录取并集判断，所以补全不会重新下载已经清过的集；发布记录只表示曾经成功发布，不核对远端当前是否存在，远端被手工删除时请显式指定集号并带 `force` 重新点播。**只在发布扩展确实会把成品上传到另一台媒体库时开启**；如果 Jellyfin 读的就是本机 `MEDIA_ROOT`，或 `PUBLISH_OPENLIST_ROOT` 留空让发布扩展跳过，开启后会删除媒体库唯一的副本。

## 10. 通知 Jellyfin

- **扩展**：`notifier-jellyfin`，需要 `JELLYFIN_URL`、`JELLYFIN_API_KEY`，可选 `JELLYFIN_MEDIA_ROOT`。
- 所有请求头：`Authorization: MediaBrowser Token="<JELLYFIN_API_KEY>"`。

| 序 | 做什么 | 请求 |
| --- | --- | --- |
| 1 | 触发扫描 | `POST <JELLYFIN_URL>/Library/Refresh`；`JELLYFIN_MEDIA_ROOT` 非空时带 `?Path=<JELLYFIN_MEDIA_ROOT>/<库目录>`（如 `/media/tv/凡人修仙传`），为空则扫描全库 |
| 2 | 验证已索引 | `GET <JELLYFIN_URL>/Items?Recursive=true&Fields=Path&IncludeItemTypes=Episode,Movie&SortBy=DateCreated&SortOrder=Descending&Limit=200`，在返回的条目 `Path` 里找目标 |

判定规则：配置了 `JELLYFIN_MEDIA_ROOT`，要求某个条目的 `Path` 恰好等于 `<JELLYFIN_MEDIA_ROOT>/<媒体库内相对路径>`；没配置，则要求以 `/<相对路径>` 结尾。

Jellyfin 的扫描是异步的，所以宿主**每 2 秒查一次，最多 45 次（约 90 秒）**。单次查询失败不会立刻放弃，最后一次仍失败才报错。超时没出现则任务 `failed`，`error` 是 `媒体库未索引到目标文件`。

> 不用按文件名搜索，因为 Jellyfin 取到元数据之后，条目名会变成剧集标题（如「慕兰之战27」），不再等于文件名。

## 11. 结束、失败、重试、取消

- 全部成功时，任务 `status` 为 `done`。部分集成功、部分集失败时为 `partial`，可在 `items` 中查看失败集和原因。
- 整步失败时，任务为 `failed`，未完成的集记录该步的失败原因。
- `POST /api/v1/tasks/{id}/retry` 接受 `failed` 和已结束的 `partial` 任务。重试只处理失败集，保留已完成集的结果。任务在整理/发布阶段被打断时，重试会从本机 `MEDIA_ROOT` 里已整理的文件续跑发布，不重新转存或下载。
- `POST /api/v1/tasks/{id}/cancel`：未结束的任务会变成 `cancelled`，工作线程发现后停止；已结束的返回 `409`；对已取消的任务重复调用是幂等的。
- `DELETE /api/v1/tasks/{id}`：软删除，未结束的会先取消；任务不存在也返回 `204`。

## 12. 怎么看进度

| 方式 | 接口 |
| --- | --- |
| 轮询 | `GET /api/v1/tasks/{id}`，看 `status`、`step`、`items` 和 `progress` |
| 实时推送 | `GET /api/v1/events`（WebSocket，不能用 URL 带令牌，要用 `Authorization` 头）；可加 `?task_id=<id>` 或 `?status=<status>`，连上后先补发当前快照，再推增量 |
| 降级推送 | `GET /api/v1/events/stream`（SSE），事件名是 `task` |
| 回调 | 配了 `GUYU_WEBHOOK_URL` 与 `GUYU_WEBHOOK_SECRET`，宿主在阶段变化和终态时 `POST` 事件，签名在 `X-Guyu-Signature` |

事件字段、过滤与背压规则见 [接入方开发指南](/docs/integration)。

## 13. 目前没做的

- 转存失败时不会自动换下一个候选，可查看失败原因并重试失败集，或指定分享创建新任务。
- 不做跨季换算：`episodes` 是目标季内的集号，文件名里写了季就必须与目标季一致。分享用第一季累计编号、任务却指向第 7 季时，整理阶段会失败，需要换指向正确的分享或改任务的目标季。
- 补全任务的元数据只用于算缺集，不参与「选哪个分享」；同批缺集共享任务的搜索与决策。
- 缺集按 `MEDIA_ROOT` 的本机文件与同标题、同季的发布记录合并判断；发布记录只证明曾经发布成功，不核验远端当前状态。手动删除远端文件后，补全不会自动把它当成缺集，请显式指定集号并带 `force` 重新点播。
- 补全任务按目标季查询 TMDb 的已播集；多季作品要显式传 `season`，否则按第 1 季处理。
- 查看分享内容有次数上限（15 个分享、命中 4 个就停），候选特别多时靠后的不会被检查。
- 经 HTTP 提交后走完整流水线，重构后还没用真实凭据重跑（提交、4xx 与失败传播已验证）；本页的接口与参数是按代码和 2026-12-10 的协议核对整理的。
