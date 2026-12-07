//! guyu 宿主核心：领域类型、扩展 manifest、整理规则。

pub mod manifest;
pub mod organizer;
pub mod types;

pub use manifest::{ExtensionConfig, ExtensionKind, ExtensionManifest};
pub use organizer::{Request, check_download, episode_number, install, local_episodes, season_dir, video_extension};
pub use types::{
    Action, Candidate, CloudFile, Decision, DecisionContext, DownloadedFile, MediaKind,
    MessageEvent, SearchQuery, Subscription, TaskEvent, TaskRequest, TaskStage, TaskStatus,
    TransferResult,
};
