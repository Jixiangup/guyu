# 自动点播（On-Demand）方案：TG 点选 → 夸克转存 → 下载 → Jellyfin

> 目的：实现 `/OnDemand 凡人修仙传` → 盘搜返回候选列表 → 点选 → 自动转存到自己夸克 → 下载到 NAS → Jellyfin 识别入库 → 客户端开看。
> 全程网盘 HTTP 下行 + 云内秒传，**不涉及 BT/PT，无做种上传，不存在宽带被封风险**。
> 更新：2026-12-07。

---

## 0. 结论

**完全可行，且每一环都有成熟开源组件，不需要从零造轮子。** 需要修正的两个认知：

1. **OpenList 不能直接解决"分享转存"**。OpenList 是 AList 的社区分支（全开源 API），它能挂载夸克、能下载、能 WebDAV，但"把别人的分享链接转存到自己夸克"它做不到（AList 官方 issue #6571 至今未实现）。转存必须由专门工具完成（quark-auto-save 系）。
2. **夸克没有个人可用 OpenAPI 的说法基本成立**。旧方案用的"夸克官方 CLI"（quarkclouddrive skill）其实就是夸克面向 **AI Agent 生态** 的官方开放能力，它对运行环境审核严格，容器/自建环境容易被拒（`-104`），且大文件报 `23018`。社区主流且最稳定的是 **网页 Cookie 方案**（Alist/OpenList、quark-auto-save、MoviePilot 插件全部走这条路）。夸克另有面向企业的开放平台（`open-api-drive.quark.cn`），个人自用申请不现实。

**推荐路线**：保留旧 `media-bot` 中已验证的「OpenList 下载 → 大小校验 → Jellyfin 入库」链路，把断掉的「转存」和「点选交互」补上，形成：

```
TG 点选 → PanSou 搜索 → quark-auto-save-x 转存(秒传) → OpenList 下载 → 命名入库 → Jellyfin 扫描 → 通知可看
```

---

## 1. 目标交互流程

```mermaid
sequenceDiagram
    participant U as 手机 Telegram
    participant B as media-bot(改造)
    participant P as PanSou(自建盘搜)
    participant Q as quark-auto-save-x(转存)
    participant O as OpenList(夸克挂载)
    participant J as Jellyfin(已有)

    U->>B: /OnDemand 凡人修仙传
    B->>P: /api/search (kw, cloud_types=[quark], filter)
    P-->>B: N 条候选(标题/来源/时间/提取码)
    B->>P: /api/check/links 有效性预检
    B-->>U: 候选列表 + 可点击按钮(每条附分享链接)
    U->>B: 点选某条(callback)
    B->>Q: 创建转存任务(分享链接+提取码 → 中转目录/类型/剧名)
    Q->>Q: 转存到自己夸克(秒传, 云内复制)
    B->>O: 轮询 /中转/…/剧名 目录是否出现目标集数
    B->>O: 直链下载 → 暂存目录(大小核对)
    B->>B: 按累计集数规则命名(如 S01E203)
    B->>J: 移动到媒体目录 + 触发扫描 + 验证已识别
    B-->>U: ✅ 已入库, 可直接观看 (附播放入口)
```

交互细节：

- `/OnDemand 剧名` 返回**候选列表消息**：每条一行「标题 · 来源 · 时间」，链接以按钮或 `text_link` 呈现，用户可先点开查看分享内容，再点「选择」按钮确认。
- 确认后同一条消息转为进度播报（阶段：转存中 → 下载中 x MB/s → 整理中 → 已入库），两秒级刷新，失败给出原因并支持直接点下一条候选（旧 bot 已有换候选逻辑，可复用）。
- `/b`（补集/追更）、`/status`、`/stop`、`/login` 保留，追更链路同样改为自动转存。

---

## 2. 组件清单

| 组件 | 职责 | 部署要点 | 状态 |
| --- | --- | --- | --- |
| [PanSou](https://github.com/fish2018/pansou) | 网盘资源搜索 API（TG 频道源 + 插件源，支持夸克等 14 类） | `ghcr.io/fish2018/pansou`，内部端口 8888；建议开 AUTH；TG 源需代理 | 需部署 |
| [OpenList](https://github.com/OpenListTeam/OpenList) | 夸克挂载 + 直链/WebDAV 下载 | 已有（5244），沿用 QuarkTV 驱动或换 Quark Cookie 驱动 | 已有 |
| [quark-auto-save-x](https://github.com/sisheng36/quark-auto-save-x) | 分享链接自动转存中枢（Cookie）+ 命名/过滤/通知/签到/插件 | `x1ao4/quark-auto-save-x`，内部端口 5005，config 卷 | 需部署 |
| media-bot（改造） | 编排：TG 交互、点选、调转存、下载入库、Jellyfin 联动 | 已有 Rust 工程，改造为主 | 需改造 |
| （可选）[2beetle/tgbot](https://github.com/2beetle/tgbot) | 现成 TG 媒体机器人（PanSou 搜索 + QAS 任务 + Emby） | 路线 B 才用 | 备选 |
| （可选）MoviePilot v2/v3 + [CloudSubscribe 插件](https://github.com/odomu/MoviePilot-Plugins/blob/main/docs/cloudsubscribe.md) | 订阅制全自动（多源搜索、夸克转存、STRM/整理、媒体库刷新） | 路线 C 才用 | 备选 |

各组件全部落 `/opt/docker/<服务名>`，独立 bridge 网络，**不映射公网端口**；服务间用容器名互访。

---

## 3. 关键实现细节

### 3.1 搜索（PanSou）

```bash
curl -X POST http://pansou:8888/api/search \
  -H "Content-Type: application/json" \
  -d '{
    "kw": "凡人修仙传",
    "res": "merge",
    "cloud_types": ["quark"],
    "filter": {"include": ["全集"], "exclude": ["预告", "花絮"]},
    "refresh": false
  }'
```

- 响应取 `merged_by_type.quark[]`：`{url, password, note, datetime, source}`。
- 选点前批量调 `POST /api/check/links` 做有效性预检（带 `disk_type: quark`），失效的直接标记"已失效"或不出现在列表。
- 频道清单：`CHANNELS` 自定义（沿用旧方案的 `@kejiqubot` 等高质量频道 + PanSou 默认 `tgsearchers7`）；`ENABLED_PLUGINS` 显式指定插件源。
- **网络**：TG 频道源在国内不可直连，PanSou 容器设 `PROXY=socks5://<HomeProxy 地址:端口>`；只用插件源可不开代理。旧 bot 的 bot-to-bot `@kejiqubot` 路径继续保留作第二来源。

### 3.2 转存（quark-auto-save-x，本方案的命门）

- 部署：config 卷持久化；WebUI `5005` 仅 LAN/wg 访问，改默认密码。
- 认证：浏览器登录 `pan.quark.cn` → F12 复制任意请求的 `Cookie` → 填入账号设置。**Cookie 是唯一核心凭据**，放 `.env`/config，不进 git。
- 保存路径沿用旧约定：`中转根目录/电视剧/<剧名>` 或 `中转根目录/动画/<剧名>`（与旧 `QUARK_STAGE_FID` 概念一致），转存完成后 OpenList 挂载里就能看到。
- 支持提取码分享、子目录转存、自动过滤失效分享、跳过已转存文件、会员云解压。
- 命名/过滤规则（正则/顺序 `{}`/剧集 `[]` 三种模式）可直接用于中转目录整理，减轻 media-bot 侧工作量。
- 对接方式（按推荐顺序）：
  1. **QASX 自带 HTTP API**（fork 自 Cp0204 v0.5.3.1，实施时先验证端点兼容性）；
  2. 原版 [Cp0204/quark-auto-save](https://github.com/Cp0204/quark-auto-save) 的 API（`2beetle/tgbot` 已验证的对接方式）；
  3. 兜底：media-bot 直调夸克分享转存接口（复用 QASX 同款实现，或 [quarkpan-plus](https://pypi.org/project/quarkpan-plus/) / quark-skill-driver 库）；
  4. 应急备份：保留旧夸克官方 CLI 模式（`-104`/`23018` 风险已知）。
- 风控：任务执行频率勿过高（QASX 支持随机延迟），每日签到保活 Cookie。

### 3.3 下载（OpenList，已验证链路）

- 沿用旧实现：QuarkTV 驱动挂载 `/quark-tv`（或换 Quark Cookie 驱动与 QASX 共用同一 Cookie），视频链接方式 `download`，经 OpenList 签名直链/WebDAV 拉取。
- 下载到暂存目录 → 大小核对（旧实现已有）→ 再发布到 `/opt/media/jellyfin/tv/<剧名>/Season 01/`。
- 夸克会员不限速；非会员限速。下载完成后可选删除网盘中转文件（QASX Aria2 插件自带该选项；OpenList 腿可在入库后调夸克删除接口）。
- 全部是 HTTPS 下行流量，**无任何上传/做种**。

### 3.4 命名与入库（沿用现有约定）

- 中文目录名、`Season 01`、累计集数格式：`S01E201` / `EP201` / `第201集` / `201.mkv`（旧实现已支持）。
- 国漫累计集数与盘内文件名常不一致，保留"剧名 → 集数偏移/别名"映射表（`ANIME_TITLES` 等配置），QASX 的"自定义集编号识别规则"可辅助。
- 入库验证：Jellyfin API 能按路径查到该文件才算成功（旧实现已有），随后 `POST /Library/Refresh`（可按库/目录局部刷新）。
- 完成通知附播放入口（`tv.liujixiang.me` 网页版 / Jellyfin 客户端；外网走 wg）。

### 3.5 异常与通知

- 转存失败（链接失效/被取消）：自动标记该分享失效 → 提示用户点下一条候选（旧实现换链逻辑复用）。
- Cookie 过期：QASX 通知渠道推 TG，提醒重新抓 Cookie。
- 全程进度消息单条更新（旧实现已有阶段轮询机制）。

---

## 4. 路线对比

| | A. 补强 media-bot（**推荐**） | B. 成品组装 tgbot+QAS | C. MoviePilot + CloudSubscribe | D. 纯 STRM 不下载 |
| --- | --- | --- | --- | --- |
| 做法 | 旧 bot 加"点选交互 + QASX 自动转存"，保留 OpenList 下载入库腿 | 换 [2beetle/tgbot](https://github.com/2beetle/tgbot) + 原版 QAS + OpenList/rclone | MP 订阅 + 网盘插件全自动 | QASX/插件生成 .strm，Jellyfin 经 OpenList 302 播放 |
| 优点 | 改动最小、复用已验证链路、TG 交互最贴合"点播" | 少写代码 | 订阅制追更、网页管理、追剧日历、多源 | 秒入库、零磁盘占用 |
| 缺点 | 需改 Rust 代码（量中等） | Emby 向、依赖 AI 配置、国漫累计集数要自己处理、下载腿仍需另接 | 交互偏"订阅制"，点播式弱；组件重 | 依赖网盘在线播放与挂载稳定性，无本地副本 |
| 结论 | **主线** | 若不想维护 Rust 代码的替代 | 未来"自动追更日历化"升级 | 磁盘吃紧时对 A 的补充模式 |

---

## 5. 落到你的网络环境

- **部署**：`/opt/docker/pansou`、`/opt/docker/quark-auto-save-x` 新增；`/opt/docker/openlist`（已有）；media-bot 在现目录改造重建。独立 bridge，容器名互访。
- **出站**：media-bot、PanSou（TG 源）走 HomeProxy（`HTTPS_PROXY`/`PROXY` 环境变量）；夸克、OpenList 直连国内。
- **入站/外网**：所有 WebUI（QASX 5005、OpenList 5244）默认仅 LAN；外网按需经 wg 放行（参考现有 `WG-Allow-Jellyfin` 的做法，针对网桥+端口写 nftables），或加 Traefik 标签走 `*.apps`。
- **凭据**：夸克 Cookie、TG Token、Jellyfin API Key、PanSou JWT 各放对应 `.env`/config，git 里只留模板（现有 `.gitignore` 已覆盖）。
- **上传封禁风险**：此方案端到端只有下行（HTTP 下载）与云内秒传，无 P2P 上传，运营商侧无可封禁行为。

---

## 6. 风险与对策

| 风险 | 对策 |
| --- | --- |
| 夸克 Cookie 失效/风控 | QASX 每日签到保活；频率限制（随机延迟）；失效 TG 告警重抓 |
| 盘搜分享大量失效 | PanSou 有效性预检 + 转存失败自动换候选（已有） |
| 盘搜源整体不可用 | 多源并存：TG 频道 + 插件 + `@kejiqubot` bot-to-bot；PanSou 支持自定义插件扩展 |
| 非会员限速 / 网盘容量 | 会员下载；入库后删网盘中转；必要时转 STRM 模式（路线 D） |
| 夸克接口变更/官方平台收紧 | 转存层做成接口抽象，可替换为官方 API（若开放个人）或其他网盘 |
| 官方 CLI 环境限制（-104/23018） | 不再作为主路径，仅应急备份 |

---

## 7. 实施步骤（每步可验收）

- **P0（半天）**：部署 PanSou + QASX，人工走通「PanSou 搜出链接 → 复制到 QASX 建任务 → 转存 → OpenList 看到文件 → 手动入库」。验收：一条夸克分享能自动秒传到 `/quark-tv` 挂载可见。
- **P1（1–2 天）**：改造 media-bot —— 新增 `/OnDemand`（搜索 + 点选 inline keyboard），OpenList 模式下把"提示人工转存"换成"调 QASX 转存 + 轮询出现后自动下载"。验收：TG 一条命令完成从搜索到 Jellyfin 可播。
- **P2（半天）**：异常链路（失效换链、Cookie 告警）、`/b` 追更同步走新转存、`/status` 展示转存阶段。验收：断链场景能自动换候选并通知。
- **P3（可选）**：STRM 模式开关、QASX WebUI 走 Traefik/wg、后续再评估 MoviePilot 订阅化。

---

## 8. 参考

- [PanSou 网盘搜索 API（fish2018/pansou）](https://github.com/fish2018/pansou)
- [quark-auto-save-x（转存中枢）](https://github.com/sisheng36/quark-auto-save-x)
- [Cp0204/quark-auto-save（原版转存）](https://github.com/Cp0204/quark-auto-save)
- [2beetle/tgbot（现成 TG 媒体机器人）](https://github.com/2beetle/tgbot)
- [MoviePilot-Plugins 网盘订阅助手 CloudSubscribe](https://github.com/odomu/MoviePilot-Plugins/blob/main/docs/cloudsubscribe.md)
- [AList 夸克驱动文档（Cookie/转码直链）](https://alistgo.com/guide/drivers/quark.html)
- [AList 离线下载文档（仅 115/PikPak/迅雷，夸克分享转存不在其列）](https://alistgo.com/guide/advanced/offline-download.html)
- [AList 夸克分享转存未实现 issue #6571](https://github.com/AlistGo/alist/issues/6571)
- [夸克官方 CLI（Agent Skill，旧方案来源）](https://github.com/quark-clouddrive/quarkclouddrive_offical) 及其 [23018 大文件限制](https://github.com/quark-clouddrive/quarkclouddrive_offical/issues/15)、[-104 环境限制](https://github.com/quark-clouddrive/quarkclouddrive_offical/issues/18)
- [quarkpan-plus（夸克 Python 客户端，含分享转存）](https://pypi.org/project/quarkpan-plus/)
