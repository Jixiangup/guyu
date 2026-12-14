//! HTTP 和事件消息的公共结构。宿主构建响应，[`guyu-client`](https://docs.rs/guyu-client)
//! 和外部客户端用同一套类型解析。`yaml` 特性提供声明和方案的 YAML 解析入口。
//!
//! # Examples
//!
//! ```rust
//! use guyu_api::{RunStatus, TaskEvent};
//!
//! let event = TaskEvent::new("42", RunStatus::Running, 40, 1_796_630_700_000);
//! assert_eq!(event.task_id, "42");
//! ```

#![deny(missing_docs)]

mod catalog;
mod extension;
mod media;
mod response;
mod store;
mod task;

pub use catalog::{
    CatalogVersion, ExtensionCatalogPage, ExtensionCatalogSnapshot, ExtensionSummary,
    PublishExtensionRequest, PublishExtensionResult, ReloadExtensionsResult,
};
pub use extension::{
    ABI, ArtifactKind, AuthorizeError, CAP_FS_LIBRARY_READ, CAP_FS_LIBRARY_WRITE,
    CAP_FS_STAGE_DOWNLOAD, CAP_FS_STAGE_READ, CAP_FS_STAGE_UPLOAD, CAP_FS_STAGE_WRITE,
    CAP_HTTP_FETCH, CAP_KV_SELF, CapabilityRequest, ConfigError, ConfigField, ConfigOption,
    ConfigValueType, ConsoleDecl, ExtensionAction, ExtensionDeclaration, Grant, HostFact,
    ManifestError, Profile, ProfileError, ProfileStep, authorize, resolve_config, validate_grant,
};
pub use media::{
    AddMediaRequest, AiringInfo, AiringStatus, CastMember, EpisodeRecord, MediaFound, MediaRecord,
    MediaRef, MediaSource, SeasonRecord, SourceSeason,
};
pub use response::{
    ActionResult, ConfigPatch, ConfigService, ConfigTestRequest, ConfigTestResponse, ConfigView,
    ErrorCode, ErrorEnvelope, ErrorObject, ExtensionConfigStatus, ExtensionGrants, Page, Webhook,
    WebhookCreate,
};
pub use store::{InstallRequest, InstallResult, StoreArtifact, StoreExtension, StoreVersion};
pub use task::{
    BatchItemResult, BatchResult, BatchSummary, BatchUpdateFields, BatchUpdateItem, Candidate,
    CandidateAttempt, Category, CreateTaskRequest, EpisodeItem, ItemStatus, MediaKind,
    MetadataStatus, RunStatus, ScheduleStatus, StatusParseError, TaskActions, TaskDocument,
    TaskEvent, TaskMetadata, TaskRow, TaskStepView, TransferDirection, TransferInfo, TransferPhase,
    UpdateTaskRequest,
};
