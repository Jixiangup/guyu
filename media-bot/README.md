# media_bot —— 全插件化媒体资源流转引擎（Rust + WASM）

宿主（`crates/host`）是一个**纯编排引擎**：任务状态机、SQLite、WASM 运行时、聊天传输适配器。
所有业务能力都是 **WASM 组件插件**（`plugins/*`），编译后装入 `extensions/` 即可用：

| kind | 默认插件 | 职责 |
| --- | --- | --- |
| search | search-pansou | 搜索资源（PanSou） |
| validator | validator-pansou | 候选校验：链接有效性 + 规则过滤 + 排序 |
| decider | decider-user-choice / decider-auto / decider-ai | 决策策略（用户点选 / 自动选择 / AI 智能） |
| transfer | transfer-quark | 夸克 Cookie 转存（分享 → 中转目录） |
| downloader | downloader-openlist | OpenList 下载到暂存目录（大小核对） |
| notifier | notifier-jellyfin | Jellyfin 扫描 + 索引验证 |
| frontend | frontend-telegram | Telegram 消息 → 动作（传输适配器在宿主原生） |

设计文档见 [DESIGN.md](DESIGN.md)；旧实现归档在 [media-bot-legacy/](media-bot-legacy/)（转存/OpenList/命名规则/Jellyfin 验证的参考实现）。

## 构建与本地运行

```sh
# 一次性准备（组件模型工具链）
rustup target add wasm32-wasip2
cargo install cargo-component

# 构建插件到 extensions/
./scripts/build-plugins.sh

# 自检：配置 + 插件加载
cargo run -p media-bot-host -- doctor

# 本地点播（本地可直连 Telegram/夸克/OpenList/Jellyfin 时）
cargo run -p media-bot-host -- on-demand "凡人修仙传" 203 --strategy auto

# 聊天模式（需要 .env 的 TELEGRAM_BOT_TOKEN/TELEGRAM_ADMIN_ID）
cargo run -p media-bot-host -- serve
```

## 配置

复制 `.env.example` 为 `.env` 并填写（`.env` 不进 git）：

- `MEDIA_ROOT` 媒体库根（默认 `./media`，容器内 `/library`）
- `STATE_DIR` SQLite 状态目录（默认 `./state`）
- `PANSOU_BASE_URL` / `PANSOU_USER` / `PANSOU_PASSWORD` — search-pansou
- `QUARK_COOKIE` / `QUARK_STAGE_DIR` — transfer-quark
- `OPENLIST_URL` / `OPENLIST_TOKEN` / `OPENLIST_ROOT` — downloader-openlist
- `JELLYFIN_URL` / `JELLYFIN_API_KEY` / `JELLYFIN_MEDIA_ROOT` — notifier-jellyfin
- `TELEGRAM_BOT_TOKEN` / `TELEGRAM_ADMIN_ID` / `TELEGRAM_PROXY_URL` — 聊天前端；本地直连不填代理，服务器部署时填可用 HTTP(S) 代理（如 `http://127.0.0.1:7890`）
- `AI_BASE_URL` / `AI_API_KEY` / `AI_MODEL` — decider-ai（可选）
- `ANIME_TITLES` — 逗号分隔动画片名（自动归 anime 类型）

插件在 `manifest.yaml` 中声明 `env_keys`，宿主只注入声明过的环境变量；HTTP 出站仅允许 `http_allowlist` 域名。

## 任务管线

```
Queued → Searching → Validating → Deciding → Transferring
       → Downloading → Organizing → Notifying → Done / Failed / Cancelled
```

决策策略由任务的 `decision-strategy` 指定：`decider-user-choice`（交互点选，超时交 fallback）、
`decider-auto`（追更自动选）、`decider-ai`（LLM 决策）。详见 DESIGN.md §5。
