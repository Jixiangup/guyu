//! Guyu 宿主领域类型、扩展包清单、媒体库整理与调度逻辑（[`kernel`]）。
//!
//! 公共任务、事件与扩展声明来自 [`guyu_api`]，本 crate 保留它们的旧导入路径。
//! `guyu-wasm-abi` 负责与 WIT（`guyu:abi@0.1.0`）互转，`guyu` 使用领域逻辑编排任务。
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
//! `task-stage` 与 `task-status` 已从 WIT 删除。扩展只导出 `run` / `act`，不再接收管线阶段。
//! 版本号仍是 `guyu:abi@0.1.0`，已编译的 `.wasm` 需要用 `./scripts/build-extensions.sh` 重新构建。
//!
//! 之后 `series-info` 改为 `media-info`：metadata 扩展除了已播集数，还要返回来源、稳定媒体 ID、
//! 匹配标题和可选的海报/年份/简介，电影查询同样走这个记录；`step-output` 的 `series` 变体
//! 相应改名为 `media`。旧的 `.wasm` 需要重新构建。
//!
//! 之后新增 `lock` 与 `clock` 两个宿主能力：前者提供按扩展隔离、调用结束自动释放的命名锁，
//! 用于串行化跨调用的先读后写；后者返回 Unix 毫秒时间，供签名请求使用。旧组件不导入这两个
//! 接口仍可加载；导入它们的新组件需要当前宿主，`guyu doctor` 会报告不匹配。
//!
//! 再之后 `media-kind` 增加 `variety`（综艺）：WIT 枚举多了一个变体，所有导入该类型的
//! 组件都需要用 `./scripts/build-extensions.sh` 重新构建；`abi` 版本号保持 `guyu:abi@0.1.0`。
//!
//! # Examples
//!
//! ```rust
//! use guyu_core::{ExtensionKind, ScheduleStatus};
//!
//! assert_eq!(ExtensionKind::ALL.len(), 8);
//! assert!(ScheduleStatus::Done.is_terminal());
//! ```

pub mod episodes;
pub mod kernel;
pub mod manifest;
pub mod organizer;
pub mod season;
pub mod store;
pub mod types;

pub use store::{InstallResult, StoreArtifact, StoreExtension, StoreVersion};

pub use episodes::{EpisodeSet, EpisodeSetError, MAX_EPISODE, MAX_RANGE_EPISODES};
pub use kernel::{
    ABI, ArtifactKind, AuthorizeError, CapabilityRequest, ConfigError, ConfigField, ConfigOption,
    ConfigValueType, ConsoleDecl, EpisodeItem, ExtensionAction, ExtensionDeclaration, Grant,
    HostFact, ItemStatus, ManifestError, Profile, ProfileError, ProfileStep, StepResult,
    TaskDocument, TaskStepView, authorize, failed_episodes, merge_decisions, partial_message,
    resolve_config, run_status, summarize_items, validate_grant,
};
pub use manifest::{ExtensionKind, ExtensionManifest};
#[cfg(feature = "archive")]
pub use organizer::extract_archive_video;
pub use organizer::{
    EpisodeRef, Request, check_download, episode_number, episode_ref, format_episode_ranges,
    install, is_archive, local_episodes, missing_episodes, season_dir, video_extension,
};
pub use season::split_season_suffix;
pub use types::{
    Candidate, CastMember, Category, CloudFile, Decision, DecisionContext, DownloadedFile,
    EpisodeInfo, LookupStatus, MediaInfo, MediaKind, MediaPage, MediaQuery, MediaRef,
    PublishedFile, RunStatus, ScheduleStatus, SearchQuery, SeasonInfo, StatusParseError,
    Subscription, TaskEvent, TaskRequest, TransferResult,
};
