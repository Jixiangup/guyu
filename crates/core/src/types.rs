//! guyu 宿主领域类型：与 WIT（guyu:abi）对齐的本地表示。
//! 宿主引擎内部流转用这些类型；跨 WASM 边界时由 crates/wasm-abi 转换。
//!
//! 这里只有业务类型。任何接入方（聊天 bot、社区前端）看到的任务事件
//! 都是 [`TaskEvent`]，它与传输层无关，WebSocket、SSE、webhook 共用同一份 JSON。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 媒体类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Tv,
    Movie,
    Anime,
}

impl MediaKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            MediaKind::Tv => "tv",
            MediaKind::Movie => "movie",
            MediaKind::Anime => "anime",
        }
    }

    /// 与 [`MediaKind::as_str`] 互逆；未知字符串返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "tv" => Some(MediaKind::Tv),
            "movie" => Some(MediaKind::Movie),
            "anime" => Some(MediaKind::Anime),
            _ => None,
        }
    }
}

/// 任务上记下的调度事实。没有 `partial`：那是分集结果汇总出来的，不是单独写入的一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    Queued,
    Running,
    Parked,
    Done,
    Failed,
    Cancelled,
}

impl ScheduleStatus {
    pub const ALL: [ScheduleStatus; 6] = [
        ScheduleStatus::Queued,
        ScheduleStatus::Running,
        ScheduleStatus::Parked,
        ScheduleStatus::Done,
        ScheduleStatus::Failed,
        ScheduleStatus::Cancelled,
    ];

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ScheduleStatus::Done | ScheduleStatus::Failed | ScheduleStatus::Cancelled
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ScheduleStatus::Queued => "queued",
            ScheduleStatus::Running => "running",
            ScheduleStatus::Parked => "parked",
            ScheduleStatus::Done => "done",
            ScheduleStatus::Failed => "failed",
            ScheduleStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

impl std::str::FromStr for ScheduleStatus {
    type Err = StatusParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or_else(|| StatusParseError {
            value: value.to_string(),
        })
    }
}

/// 客户端看到的任务状态。比 [`ScheduleStatus`] 多一个 `partial`：有的集完成、有的集失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Running,
    Parked,
    Partial,
    Done,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub const ALL: [RunStatus; 7] = [
        RunStatus::Queued,
        RunStatus::Running,
        RunStatus::Parked,
        RunStatus::Partial,
        RunStatus::Done,
        RunStatus::Failed,
        RunStatus::Cancelled,
    ];

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Partial | RunStatus::Done | RunStatus::Failed | RunStatus::Cancelled
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Queued => "queued",
            RunStatus::Running => "running",
            RunStatus::Parked => "parked",
            RunStatus::Partial => "partial",
            RunStatus::Done => "done",
            RunStatus::Failed => "failed",
            RunStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

impl From<ScheduleStatus> for RunStatus {
    fn from(status: ScheduleStatus) -> Self {
        match status {
            ScheduleStatus::Queued => RunStatus::Queued,
            ScheduleStatus::Running => RunStatus::Running,
            ScheduleStatus::Parked => RunStatus::Parked,
            ScheduleStatus::Done => RunStatus::Done,
            ScheduleStatus::Failed => RunStatus::Failed,
            ScheduleStatus::Cancelled => RunStatus::Cancelled,
        }
    }
}

impl std::str::FromStr for RunStatus {
    type Err = StatusParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or_else(|| StatusParseError {
            value: value.to_string(),
        })
    }
}

/// `status` 查询或库里的调度列不是已知取值。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusParseError {
    value: String,
}

impl fmt::Display for StatusParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "status 不是合法的调度状态:{}", self.value)
    }
}

impl std::error::Error for StatusParseError {}

/// 搜索请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    pub title: String,
    pub episode: Option<u32>,
    pub season: Option<u32>,
    pub kind: MediaKind,
    /// 附加参数 JSON
    pub params: String,
}

/// 候选资源
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub share_url: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    pub files: Vec<String>,
    /// 附加元数据 JSON（分享者/分辨率/质量等）
    pub meta: String,
}

/// 任务请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRequest {
    pub title: String,
    pub episode: Option<u32>,
    /// 这次任务要处理的集号。多于一集时搜索和转存只跑一遍。空列表表示没指定集，剧集任务走补全。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    pub kind: MediaKind,
    /// 指定决策策略扩展名；缺省用默认 decider
    pub decision_strategy: Option<String>,
    /// 直接提供的分享链接，跳过搜索
    pub share_url: Option<String>,
    /// 决策参数 JSON
    pub decision_params: Option<String>,
    /// 强制重新下载并替换媒体库里已有的集；默认 false（已存在的集直接跳过）
    #[serde(default)]
    pub force: bool,
}

/// 统一任务事件：引擎每次推进任务都会产生一条，与传输层无关。
///
/// WebSocket、SSE、webhook 三条出站通道都直接序列化这个结构。
/// 可选字段缺失时在 JSON 里省略，不输出 `null`。
///
/// # Examples
///
/// ```rust
/// use guyu_core::{RunStatus, TaskEvent};
///
/// let event = TaskEvent::new("42", RunStatus::Running, 40, 1_796_630_700_000);
/// let json = serde_json::to_string(&event).unwrap_or_default();
/// assert!(json.contains("\"status\":\"running\""));
/// assert!(!json.contains("stage"));
/// assert!(!json.contains("candidates"));
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskEvent {
    pub task_id: String,
    /// 对外状态。分集有成功也有失败时是 `partial`，其余与任务上记下的调度事实相同。
    pub status: RunStatus,
    /// 阶段内进度，0-100
    pub progress: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 候选列表。只在等待选择时携带，其余时候为空并省略。
    /// 需要时用 `GET /api/v1/tasks/{task_id}/candidates` 读取。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<String>,
    /// 失败原因，仅 `status` 为 `failed` 时出现
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 方案里当前步骤的扩展名，例如 `transfer-quark`。没有具体步骤时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// 扩展声明的步骤名称，可直接给用户展示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_label: Option<String>,
    /// 与任务接口相同的分集状态与失败原因。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<crate::EpisodeItem>,
    /// 事件产生时间，Unix epoch 毫秒
    pub at: i64,
}

impl TaskEvent {
    /// 构造只带必填字段的事件；可选字段由调用方按需补上。
    pub fn new(task_id: impl Into<String>, status: RunStatus, progress: u8, at: i64) -> Self {
        Self {
            task_id: task_id.into(),
            status,
            progress,
            message: None,
            candidates: Vec::new(),
            chosen: None,
            error: None,
            step: None,
            step_label: None,
            items: Vec::new(),
            at,
        }
    }
}

/// 决策结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Pick(String),
    AwaitUser,
    RejectAll(String),
}

/// 决策上下文
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecisionContext {
    pub task: TaskRequest,
    pub candidates: Vec<Candidate>,
    /// 策略参数 JSON
    pub params: String,
}

/// 转存结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferResult {
    pub paths: Vec<String>,
    pub meta: String,
}

/// 云端文件（下载清单）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudFile {
    pub id: String,
    pub name: String,
    pub size: Option<u64>,
}

/// 已下载文件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadedFile {
    pub path: String,
    pub size: u64,
}

/// 待发布文件：整理完成、需要送到媒体库所在位置的成品
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedFile {
    /// 暂存目录中的相对路径
    pub source: String,
    /// 媒体库根目录下的相对路径
    pub target: String,
    pub size: u64,
}

/// 剧集元数据：某部剧已播出到第几集
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesInfo {
    pub name: String,
    pub latest_aired: u32,
    /// 已播出的全部集号，升序
    pub aired: Vec<u32>,
}

/// 追更订阅（M3 使用，M0 先落 schema 字段）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub title: String,
    pub kind: MediaKind,
    pub interval_seconds: u64,
    pub next_due: u64,
    pub decision_strategy: Option<String>,
}
