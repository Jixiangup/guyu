//! Guyu HTTP API 的通用响应、webhook 注册和配置连通性测试。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::Grant;

/// Guyu API 的游标分页结果。
#[derive(Debug, Deserialize, Serialize)]
pub struct Page<T> {
    /// 本页资源。
    pub items: Vec<T>,
    /// 服务端实际应用的页大小上限。
    pub limit: usize,
    /// 当前页面的游标。第一页为 `None`。
    pub cursor: Option<String>,
    /// 下一页的游标。最后一页为 `None`。
    pub next_cursor: Option<String>,
}

/// 扩展的非秘密生效值和秘密字段的设置状态。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ExtensionConfigStatus {
    /// 非秘密的生效值，按声明的字段名索引。
    pub values: Map<String, Value>,
    /// 秘密字段是否已设置，包含来自默认或兼容配置来源的生效状态。
    pub configured_secrets: BTreeMap<String, bool>,
}

/// 以扩展声明的能力 ID 为键，保存对应的批准记录。
pub type ExtensionGrants = BTreeMap<String, Grant>;

/// 宿主全局配置的各个来源。值可能包含凭据，只供受认证的配置流程使用。
#[derive(Clone, Deserialize, Serialize)]
pub struct ConfigView {
    /// 数据库中保存的值。
    pub stored: BTreeMap<String, String>,
    /// 真实环境变量提供的覆盖值。
    pub env_overrides: BTreeMap<String, String>,
    /// 内置默认值。
    pub defaults: BTreeMap<String, String>,
}

/// 宿主返回的稳定错误代码。调用方按它分支，不要解析 `message`。
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// 请求体不是合法 JSON。
    InvalidJson,
    /// 字段类型错误、出现未知字段或超出取值范围。
    InvalidField,
    /// 游标不是本服务签发的，或与当前排序不匹配。
    InvalidCursor,
    /// 必填字段缺失。
    MissingField,
    /// 缺少或无效的凭据。
    Unauthorized,
    /// 已认证但没有该操作的权限。
    Forbidden,
    /// 路径不存在。
    RouteNotFound,
    /// 路径存在但不支持该方法。
    MethodNotAllowed,
    /// 请求体超过接口允许的上限。
    PayloadTooLarge,
    /// 指定的任务不存在。
    TaskNotFound,
    /// 指定的媒体不存在。
    MediaNotFound,
    /// 指定的扩展未加载。
    ExtensionNotFound,
    /// 官方扩展目录没有该扩展或版本。
    StoreExtensionNotFound,
    /// 请求携带的目录版本与当前不一致。
    ExtensionCatalogChanged,
    /// 同名替换时扩展契约发生变化。
    ExtensionContractChanged,
    /// 包内扩展名与已有扩展重复。
    DuplicateExtension,
    /// 商店安装的扩展已经激活。
    ExtensionAlreadyInstalled,
    /// 包声明的默认扩展与现有默认冲突。
    DefaultConflict,
    /// 包声明的 ABI 与宿主支持的不一致。
    IncompatibleAbi,
    /// 商店中所选版本的 ABI 与当前宿主不兼容。
    IncompatibleExtension,
    /// 包不是可加载的 WASM 组件，或无法实例化。
    InvalidPackage,
    /// 已保存配置与新的扩展声明不兼容。
    IncompatibleConfig,
    /// 已保存能力批准与新的扩展声明不兼容。
    IncompatibleGrant,
    /// 已保存方案与该扩展新的声明不兼容。
    IncompatibleProfile,
    /// 扩展未声明指定动作。
    ActionNotFound,
    /// 方案依赖的扩展或产物不兼容。
    InvalidProfile,
    /// 配置值不符合声明。
    InvalidConfig,
    /// 能力未声明或批准范围越界。
    InvalidGrant,
    /// 扩展动作执行失败。
    ActionFailed,
    /// 任务正在执行，当前不允许该操作。
    TaskRunning,
    /// 任务已进入不允许该操作的终态。
    TaskFinished,
    /// 只有失败或部分成功的任务可以重试。
    TaskNotFailed,
    /// 任务不在等待决策的阶段。
    TaskNotDeciding,
    /// 任务不是草稿，执行参数已锁定。
    TaskNotDraft,
    /// 任务不在排队中，不能取消排队。
    TaskNotQueued,
    /// 任务已经被 worker 领取，不能取消排队。
    TaskClaimed,
    /// 任务不满足转回草稿的条件。
    TaskNotRevertible,
    /// 指定的方案不存在。
    ProfileNotFound,
    /// 指定的候选不在任务的候选列表里。
    CandidateNotFound,
    /// 任务已经选定候选。
    CandidateAlreadyChosen,
    /// 指定的 webhook 不存在。
    WebhookNotFound,
    /// WebSocket 握手请求不合法。
    InvalidWebsocketHandshake,
    /// 同一个幂等键用于了不同的请求体。
    IdempotencyKeyReused,
    /// 集号超出允许范围。
    EpisodeOutOfRange,
    /// tv/anime 任务没有指定集号，也无法自动补全。
    EpisodeRequired,
    /// 目标集号都在媒体库中，无需下载。
    EpisodeExists,
    /// 同一批量请求内出现重复的 id。
    DuplicateId,
    /// 批量创建的元素携带了客户端指定的 id。
    IdNotAllowed,
    /// 批量修改出现不在白名单内的字段。
    FieldNotBatchable,
    /// 批量请求的元素数量超过上限。
    BatchTooLarge,
    /// 配置键不在可配置清单内。
    UnknownConfigKey,
    /// 触发限流。
    TooManyRequests,
    /// 服务端自身故障，未预期异常。
    InternalError,
    /// 下游依赖不可用。
    UpstreamUnavailable,
}

impl ErrorCode {
    /// 此类型支持的全部错误码。
    pub const ALL: [ErrorCode; 54] = [
        ErrorCode::InvalidJson,
        ErrorCode::InvalidField,
        ErrorCode::InvalidCursor,
        ErrorCode::MissingField,
        ErrorCode::Unauthorized,
        ErrorCode::Forbidden,
        ErrorCode::RouteNotFound,
        ErrorCode::MethodNotAllowed,
        ErrorCode::PayloadTooLarge,
        ErrorCode::TaskNotFound,
        ErrorCode::MediaNotFound,
        ErrorCode::ExtensionNotFound,
        ErrorCode::StoreExtensionNotFound,
        ErrorCode::ExtensionCatalogChanged,
        ErrorCode::ExtensionContractChanged,
        ErrorCode::DuplicateExtension,
        ErrorCode::ExtensionAlreadyInstalled,
        ErrorCode::DefaultConflict,
        ErrorCode::IncompatibleAbi,
        ErrorCode::IncompatibleExtension,
        ErrorCode::InvalidPackage,
        ErrorCode::IncompatibleConfig,
        ErrorCode::IncompatibleGrant,
        ErrorCode::IncompatibleProfile,
        ErrorCode::ActionNotFound,
        ErrorCode::InvalidProfile,
        ErrorCode::InvalidConfig,
        ErrorCode::InvalidGrant,
        ErrorCode::ActionFailed,
        ErrorCode::TaskRunning,
        ErrorCode::TaskFinished,
        ErrorCode::TaskNotFailed,
        ErrorCode::TaskNotDeciding,
        ErrorCode::TaskNotDraft,
        ErrorCode::TaskNotQueued,
        ErrorCode::TaskClaimed,
        ErrorCode::TaskNotRevertible,
        ErrorCode::ProfileNotFound,
        ErrorCode::CandidateNotFound,
        ErrorCode::CandidateAlreadyChosen,
        ErrorCode::WebhookNotFound,
        ErrorCode::InvalidWebsocketHandshake,
        ErrorCode::IdempotencyKeyReused,
        ErrorCode::EpisodeOutOfRange,
        ErrorCode::EpisodeRequired,
        ErrorCode::EpisodeExists,
        ErrorCode::DuplicateId,
        ErrorCode::IdNotAllowed,
        ErrorCode::FieldNotBatchable,
        ErrorCode::BatchTooLarge,
        ErrorCode::UnknownConfigKey,
        ErrorCode::TooManyRequests,
        ErrorCode::InternalError,
        ErrorCode::UpstreamUnavailable,
    ];

    /// 返回此错误码的 JSON 字符串拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::InvalidJson => "invalid_json",
            ErrorCode::InvalidField => "invalid_field",
            ErrorCode::InvalidCursor => "invalid_cursor",
            ErrorCode::MissingField => "missing_field",
            ErrorCode::Unauthorized => "unauthorized",
            ErrorCode::Forbidden => "forbidden",
            ErrorCode::RouteNotFound => "route_not_found",
            ErrorCode::MethodNotAllowed => "method_not_allowed",
            ErrorCode::PayloadTooLarge => "payload_too_large",
            ErrorCode::TaskNotFound => "task_not_found",
            ErrorCode::MediaNotFound => "media_not_found",
            ErrorCode::ExtensionNotFound => "extension_not_found",
            ErrorCode::StoreExtensionNotFound => "store_extension_not_found",
            ErrorCode::ExtensionCatalogChanged => "extension_catalog_changed",
            ErrorCode::ExtensionContractChanged => "extension_contract_changed",
            ErrorCode::DuplicateExtension => "duplicate_extension",
            ErrorCode::ExtensionAlreadyInstalled => "extension_already_installed",
            ErrorCode::DefaultConflict => "default_conflict",
            ErrorCode::IncompatibleAbi => "incompatible_abi",
            ErrorCode::IncompatibleExtension => "incompatible_extension",
            ErrorCode::InvalidPackage => "invalid_package",
            ErrorCode::IncompatibleConfig => "incompatible_config",
            ErrorCode::IncompatibleGrant => "incompatible_grant",
            ErrorCode::IncompatibleProfile => "incompatible_profile",
            ErrorCode::ActionNotFound => "action_not_found",
            ErrorCode::InvalidProfile => "invalid_profile",
            ErrorCode::InvalidConfig => "invalid_config",
            ErrorCode::InvalidGrant => "invalid_grant",
            ErrorCode::ActionFailed => "action_failed",
            ErrorCode::TaskRunning => "task_running",
            ErrorCode::TaskFinished => "task_finished",
            ErrorCode::TaskNotFailed => "task_not_failed",
            ErrorCode::TaskNotDeciding => "task_not_deciding",
            ErrorCode::TaskNotDraft => "task_not_draft",
            ErrorCode::TaskNotQueued => "task_not_queued",
            ErrorCode::TaskClaimed => "task_claimed",
            ErrorCode::TaskNotRevertible => "task_not_revertible",
            ErrorCode::ProfileNotFound => "profile_not_found",
            ErrorCode::CandidateNotFound => "candidate_not_found",
            ErrorCode::CandidateAlreadyChosen => "candidate_already_chosen",
            ErrorCode::WebhookNotFound => "webhook_not_found",
            ErrorCode::InvalidWebsocketHandshake => "invalid_websocket_handshake",
            ErrorCode::IdempotencyKeyReused => "idempotency_key_reused",
            ErrorCode::EpisodeOutOfRange => "episode_out_of_range",
            ErrorCode::EpisodeRequired => "episode_required",
            ErrorCode::EpisodeExists => "episode_exists",
            ErrorCode::DuplicateId => "duplicate_id",
            ErrorCode::IdNotAllowed => "id_not_allowed",
            ErrorCode::FieldNotBatchable => "field_not_batchable",
            ErrorCode::BatchTooLarge => "batch_too_large",
            ErrorCode::UnknownConfigKey => "unknown_config_key",
            ErrorCode::TooManyRequests => "too_many_requests",
            ErrorCode::InternalError => "internal_error",
            ErrorCode::UpstreamUnavailable => "upstream_unavailable",
        }
    }

    /// 解析错误码字符串。未知值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|code| code.as_str() == value)
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Guyu API 错误对象。反向代理返回其他错误格式时，仍可读取 HTTP 状态码。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ErrorObject {
    /// 稳定的错误代码。
    pub code: ErrorCode,
    /// 宿主给出的错误说明。
    pub message: String,
    /// 宿主给出的字段级错误。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    /// 可用于查询服务端日志的请求 ID。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
}

/// 单条失败响应的外层对象。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ErrorEnvelope {
    /// 宿主返回的结构化错误。
    pub error: ErrorObject,
}

/// 局部更新宿主配置的请求。省略键保留保存值，空字符串删除保存值。
#[derive(Clone, Deserialize, Serialize)]
pub struct ConfigPatch {
    /// 要写入或清除的键和值，可能包含凭据。
    pub values: BTreeMap<String, String>,
}

/// 扩展操作成功时返回的文本结果。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ActionResult {
    /// 由扩展生成的结果文本。
    pub result: String,
}

/// 注册 webhook 的请求。密钥只在注册时提交，之后任何接口都不回显。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookCreate {
    /// 接收事件的地址，必须是 `http` 或 `https`。
    pub url: String,
    /// 用于对请求体做 HMAC-SHA256 的签名密钥。
    pub secret: String,
}

/// 已注册的 webhook。没有 `secret` 字段：密钥提交后不再回显。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Webhook {
    /// webhook 标识。
    pub id: String,
    /// 接收事件的地址。
    pub url: String,
    /// 注册时间，Unix epoch 毫秒。
    pub created_at: i64,
}

/// 配置连通性测试支持的服务。其它取值在入站解析时被拒绝。
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigService {
    /// PanSou 搜索服务。
    Pansou,
    /// OpenList 文件服务。
    Openlist,
    /// TMDB 元数据服务。
    Tmdb,
    /// Jellyfin 媒体服务器。
    Jellyfin,
    /// 夸克网盘。
    Quark,
}

impl ConfigService {
    /// 此类型支持的全部服务。
    pub const ALL: [ConfigService; 5] = [
        ConfigService::Pansou,
        ConfigService::Openlist,
        ConfigService::Tmdb,
        ConfigService::Jellyfin,
        ConfigService::Quark,
    ];

    /// 返回此服务的 JSON 字符串拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            ConfigService::Pansou => "pansou",
            ConfigService::Openlist => "openlist",
            ConfigService::Tmdb => "tmdb",
            ConfigService::Jellyfin => "jellyfin",
            ConfigService::Quark => "quark",
        }
    }

    /// 解析服务名。未知值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|service| service.as_str() == value)
    }
}

/// 配置连通性测试请求。`values` 是本次测试的字段覆盖值，不落库。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigTestRequest {
    /// 要测试的服务。
    pub service: ConfigService,
    /// 表单当前填写的值，缺的键回退到生效配置。
    #[serde(default)]
    pub values: BTreeMap<String, String>,
}

/// 配置连通性测试结果。连接失败也返回 200，由 `ok` 和 `message` 表达。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ConfigTestResponse {
    /// 是否通过连通性检查。
    pub ok: bool,
    /// 面向人的结果说明，附耗时（毫秒）。
    pub message: String,
    /// 可选的回填建议，例如 Jellyfin 的媒体根路径。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub suggestions: BTreeMap<String, String>,
}
