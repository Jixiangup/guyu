//! 任务状态、事件及候选资源。

use std::fmt;

use serde::{Deserialize, Serialize};

/// 媒体类型
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// 电视剧。
    Tv,
    /// 电影。
    Movie,
    /// 动画。
    Anime,
}

impl MediaKind {
    /// 返回此值的 JSON 字符串拼写。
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
    /// 等待被宿主调度。
    Queued,
    /// 正在执行编排步骤。
    Running,
    /// 暂停，等待外部决策。
    Parked,
    /// 调度已结束。
    Done,
    /// 调度失败。
    Failed,
    /// 已取消。
    Cancelled,
}

impl ScheduleStatus {
    /// 此类型支持的全部状态。
    pub const ALL: [ScheduleStatus; 6] = [
        ScheduleStatus::Queued,
        ScheduleStatus::Running,
        ScheduleStatus::Parked,
        ScheduleStatus::Done,
        ScheduleStatus::Failed,
        ScheduleStatus::Cancelled,
    ];

    /// 此状态是否表示任务已经结束。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            ScheduleStatus::Done | ScheduleStatus::Failed | ScheduleStatus::Cancelled
        )
    }

    /// 返回此值的 JSON 字符串拼写。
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

    /// 解析 JSON 状态字符串。未知值返回 `None`。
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
    /// 等待被宿主调度。
    Queued,
    /// 正在执行编排步骤。
    Running,
    /// 暂停，等待外部决策。
    Parked,
    /// 分集中同时有完成项和失败项。
    Partial,
    /// 执行成功。
    Done,
    /// 执行失败。
    Failed,
    /// 已取消。
    Cancelled,
}

impl RunStatus {
    /// 此类型支持的全部状态。
    pub const ALL: [RunStatus; 7] = [
        RunStatus::Queued,
        RunStatus::Running,
        RunStatus::Parked,
        RunStatus::Partial,
        RunStatus::Done,
        RunStatus::Failed,
        RunStatus::Cancelled,
    ];

    /// 此状态是否表示任务已经结束。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            RunStatus::Partial | RunStatus::Done | RunStatus::Failed | RunStatus::Cancelled
        )
    }

    /// 返回此值的 JSON 字符串拼写。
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

    /// 解析 JSON 状态字符串。未知值返回 `None`。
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

/// 候选资源
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// 宿主分配的候选 ID。
    pub id: String,
    /// 来源声明的资源标题。
    pub title: String,
    /// 来源的分享链接。
    pub share_url: String,
    /// 输出此候选的资源来源。
    pub source: String,
    /// 资源大小，单位字节，未知时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// 可见的文件名列表。
    pub files: Vec<String>,
    /// 附加元数据 JSON（分享者/分辨率/质量等）
    pub meta: String,
}

/// 单个分集的执行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    /// 该集尚未开始。
    Pending,
    /// 该集正在执行。
    Running,
    /// 该集已完成。
    Done,
    /// 该集执行失败。
    Failed,
}

/// 任务中一集的执行结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeItem {
    /// 分集集号。
    pub episode: u32,
    /// 分集的当前状态。
    pub status: ItemStatus,
    /// 分集失败原因，未知时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 较早调度契约的具体步骤视图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskStepView {
    /// 该步骤调用的扩展名。
    pub extension: String,
    /// 步骤展示名称。
    pub label: String,
    /// 步骤索引。
    pub index: u32,
    /// 方案中的步骤总数。
    pub total: u32,
}

/// 客户端看到的任务。续跑用的文件号和路径不在这里。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDocument {
    /// 任务 ID。
    pub id: String,
    /// 任务标题。
    pub title: String,
    /// 指定的集号，未指定时省略。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    /// 任务的媒体类型。
    pub kind: MediaKind,
    /// 任务使用的方案名。
    pub profile: String,
    /// 任务汇总状态。
    pub status: RunStatus,
    /// 当前步骤，没有时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<TaskStepView>,
    /// 任务进度，范围 0 到 100。
    pub progress: u8,
    /// 宿主附加的状态说明。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 各分集的状态。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<EpisodeItem>,
    /// 任务失败原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 任务创建时间，Unix epoch 毫秒。
    pub created_at: i64,
    /// 任务更新时间，Unix epoch 毫秒。
    pub updated_at: i64,
}

/// 统一任务事件：引擎每次推进任务都会产生一条，与传输层无关。
///
/// WebSocket、SSE、webhook 三条出站通道都直接序列化这个结构。
/// 可选字段缺失时在 JSON 里省略，不输出 `null`。
///
/// # Examples
///
/// ```rust
/// use guyu_api::{RunStatus, TaskEvent};
///
/// let event = TaskEvent::new("42", RunStatus::Running, 40, 1_796_630_700_000);
/// let json = serde_json::to_string(&event).unwrap_or_default();
/// assert!(json.contains("\"status\":\"running\""));
/// assert!(!json.contains("stage"));
/// assert!(!json.contains("candidates"));
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskEvent {
    /// 产生此事件的任务 ID。
    pub task_id: String,
    /// 对外状态。分集有成功也有失败时是 `partial`，其余与任务上记下的调度事实相同。
    pub status: RunStatus,
    /// 阶段内进度，0-100
    pub progress: u8,
    /// 宿主附加的状态说明。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 候选列表。只在等待选择时携带，其余时候为空并省略。
    /// 需要时用 `GET /api/v1/tasks/{task_id}/candidates` 读取。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    /// 已确认的候选 ID。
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
    pub items: Vec<EpisodeItem>,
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

/// 一个任务在 HTTP API 上的当前状态。
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TaskRow {
    /// 宿主分配的任务 ID。
    pub id: String,
    /// 任务标题。
    pub title: String,
    /// 指定的单集集号。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
    /// 任务包含的集号。没有指定集号时宿主可省略此字段。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    /// 分集状态，缺省时没有分集条目。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<EpisodeItem>,
    /// 宿主判定的媒体类型。
    pub kind: MediaKind,
    /// 宿主汇总的任务状态。
    pub status: RunStatus,
    /// 宿主报告的百分比，范围为 0 到 100。
    pub progress: u8,
    /// 宿主提供的任务说明。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// 当前可选择的资源候选。宿主在没有候选时省略此字段。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
    /// 已确认候选的 ID。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chosen: Option<String>,
    /// 任务错误原因。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 当前步骤的扩展名称。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// 当前步骤的显示名称。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_label: Option<String>,
    /// 创建时间，Unix epoch 毫秒。
    pub created_at: i64,
    /// 最近更新时间，Unix epoch 毫秒。
    pub updated_at: i64,
}

impl TaskRow {
    /// 按任务 ID 合并状态事件。忽略其他任务和时间更早的事件，返回是否应用。
    /// 同毫秒的事件以连接内的到达顺序应用。
    pub fn apply_event(&mut self, event: &TaskEvent) -> bool {
        if self.id != event.task_id || event.at < self.updated_at {
            return false;
        }
        self.status = event.status;
        self.progress = event.progress;
        self.updated_at = event.at;
        self.message.clone_from(&event.message);
        self.candidates.clone_from(&event.candidates);
        self.chosen.clone_from(&event.chosen);
        self.error.clone_from(&event.error);
        self.step.clone_from(&event.step);
        self.step_label.clone_from(&event.step_label);
        self.items.clone_from(&event.items);
        true
    }
}

/// 最小任务创建请求。省略集号时由宿主按媒体类型选择点播流程。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct CreateTaskRequest {
    /// 提交给宿主的片名。
    pub title: String,
    /// 指定集号。没有指定时省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
}
