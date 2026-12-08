//! guyu 宿主核心：领域类型、扩展 manifest、整理规则。
//!
//! 本 crate 只有业务类型，不含任何传输层（聊天平台、HTTP）的形状。
//! 相邻 crate：`guyu-wasm-abi` 负责把这里的类型与 WIT（`guyu:abi@0.1.0`）互转，
//! `guyu`（宿主）用它驱动引擎，并把 [`TaskEvent`] 通过 HTTP / WebSocket / SSE / webhook 推给外部接入方。
//!
//! # ABI 变更
//!
//! 删除了 `frontend` 扩展 kind（[`ExtensionKind`] 由 7 个变为 6 个），WIT 里对应的
//! `pipeline` 接口、`frontend-extension` world 以及 `task-event` / `message-event` / `action`
//! 类型一并移除。项目尚未发布，`abi` 版本号保持 `guyu:abi@0.1.0`；
//!
//! 之后新增了 `publisher` kind（[`ExtensionKind`] 由 6 个变为 7 个）：WIT 里加了 `publisher-extension`
//! world、`published-file` 记录、`filesystem.upload` 和 `task-stage.publishing`。`task-stage` 的枚举项变了，
//! 所以在这之前编译的 `.wasm` 无法再被加载，需要用 `./scripts/build-extensions.sh` 重新构建；
//! `abi` 版本号仍保持 `guyu:abi@0.1.0`，`guyu doctor` 能列出加载失败的扩展。
//!
//!
//! 再之后新增 `metadata` kind（[`ExtensionKind`] 由 7 个变为 8 个）：WIT 里加了 `metadata-extension` world 和
//! `series-info` 记录。新增的类型对已编译的扩展向后兼容，但仍建议统一重建。
//!
//! 本地旧扩展目录里残留的 `kind: frontend` manifest 会让宿主以「manifest 解析失败」中止加载并指出文件路径，删除该扩展目录即可；`guyu doctor` 能复现这个报错。
//!
//! # Examples
//!
//! ```rust
//! use guyu_core::{ExtensionKind, TaskStage};
//!
//! assert_eq!(ExtensionKind::ALL.len(), 8);
//! assert!(TaskStage::Done.is_terminal());
//! ```

pub mod episodes;
pub mod manifest;
pub mod organizer;
pub mod types;

pub use episodes::{EpisodeSet, EpisodeSetError, MAX_EPISODE, MAX_RANGE_EPISODES};
pub use manifest::{ExtensionConfig, ExtensionKind, ExtensionManifest};
pub use organizer::{
    Request, check_download, episode_number, extract_archive_video, format_episode_ranges, install,
    is_archive, local_episodes, missing_episodes, season_dir, video_extension,
};
pub use types::{
    Candidate, CloudFile, Decision, DecisionContext, DownloadedFile, MediaKind, PublishedFile,
    SearchQuery, SeriesInfo, Subscription, TaskEvent, TaskRequest, TaskStage, TaskStatus,
    TransferResult,
};
