//! 任务状态、事件及候选资源。

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::ErrorObject;

/// 媒体类型
///
/// 只描述作品的结构：有没有季和集。动画、综艺这类题材不是结构，放在
/// [`Category`] 里，由元数据源的类型标签派生。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// 剧集：有季与集。
    Series,
    /// 电影。
    Movie,
}

impl MediaKind {
    /// 返回此值的 JSON 字符串拼写。
    pub fn as_str(&self) -> &'static str {
        match self {
            MediaKind::Series => "series",
            MediaKind::Movie => "movie",
        }
    }

    /// 与 [`MediaKind::as_str`] 互逆；未知字符串返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "series" => Some(MediaKind::Series),
            "movie" => Some(MediaKind::Movie),
            _ => None,
        }
    }
}

/// 作品分类。
///
/// 由元数据源的类型标签派生（例如 TMDb 的动画、真人秀），不参与结构判断，
/// 也不接受用户输入。没有对应标签时为空。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// 动画。
    Animation,
    /// 综艺。
    Variety,
}

impl Category {
    /// 返回此值的 JSON 字符串拼写。
    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Animation => "animation",
            Category::Variety => "variety",
        }
    }

    /// 与 [`Category::as_str`] 互逆；未知字符串返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "animation" => Some(Category::Animation),
            "variety" => Some(Category::Variety),
            _ => None,
        }
    }
}

/// 任务上记下的调度事实。没有 `partial`：那是分集结果汇总出来的，不是单独写入的一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    /// 已保存的草稿，尚未入队，执行参数可编辑。
    Draft,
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
    pub const ALL: [ScheduleStatus; 7] = [
        ScheduleStatus::Draft,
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
            ScheduleStatus::Draft => "draft",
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
    /// 已保存的草稿，尚未入队。
    Draft,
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
    pub const ALL: [RunStatus; 8] = [
        RunStatus::Draft,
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
            RunStatus::Draft => "draft",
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
            ScheduleStatus::Draft => RunStatus::Draft,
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

/// 草稿元数据查询的当前状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataStatus {
    /// 还没有发起查询（例如刚保存、还没来得及调度）。
    #[default]
    Idle,
    /// 正在查询。
    Loading,
    /// 查询到了结果。
    Matched,
    /// 数据源确认没有匹配。
    NoMatch,
    /// 没有安装可用的 metadata 扩展。
    NoExtension,
    /// 查询失败；`TaskMetadata::error` 给出可修正原因。
    Failed,
}

impl MetadataStatus {
    /// 此类型支持的全部状态。
    pub const ALL: [MetadataStatus; 6] = [
        MetadataStatus::Idle,
        MetadataStatus::Loading,
        MetadataStatus::Matched,
        MetadataStatus::NoMatch,
        MetadataStatus::NoExtension,
        MetadataStatus::Failed,
    ];

    /// 返回此值的 JSON 字符串拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            MetadataStatus::Idle => "idle",
            MetadataStatus::Loading => "loading",
            MetadataStatus::Matched => "matched",
            MetadataStatus::NoMatch => "no_match",
            MetadataStatus::NoExtension => "no_extension",
            MetadataStatus::Failed => "failed",
        }
    }

    /// 解析 JSON 状态字符串。未知值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }
}

/// 任务展示用的真实媒体元数据。自动匹配只用于丰富展示，执行仍以用户输入为准。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TaskMetadata {
    /// 本次查询状态。
    pub status: MetadataStatus,
    /// 数据源名称，例如 `tmdb`。没有结果时省略。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// 数据源里这部作品自己的 ID。没有结果时省略。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub external_id: String,
    /// 作品结构类型；查询失败时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MediaKind>,
    /// 数据源里匹配到的标题。没有结果时省略。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub matched_title: String,
    /// 发行年份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    /// 简介。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    /// 海报地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_url: Option<String>,
    /// 这批剧集所属的季号；电影或没有季时省略。
    ///
    /// 请求里没指定季时由元数据扩展按最新播出的季给出，创建任务时按它提交，
    /// 多季剧才不会一直停在第 1 季。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    /// 已播出的最新一集；电影或没有集数时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_aired: Option<u32>,
    /// 已播出的全部集号，升序。电影为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aired: Vec<u32>,
    /// 作品分类，由元数据源的类型标签派生。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<Category>,
    /// 可恢复失败的原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl TaskMetadata {
    /// 是否已经拿到可用于展示的匹配结果。
    pub fn is_matched(&self) -> bool {
        self.status == MetadataStatus::Matched
    }
}

/// 宿主允许在任务上执行的操作。界面按这里的判断展示按钮，不在客户端重复推导状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaskActions {
    /// 可以编辑执行参数（仅草稿）。
    pub edit: bool,
    /// 可以开始任务（仅草稿）。
    pub start: bool,
    /// 可以复制成新草稿。
    pub copy: bool,
    /// 可以取消排队（仅从未被领取的排队任务）。
    pub unqueue: bool,
    /// 可以转回草稿（仅取消来源是取消排队的任务）。
    pub revert_to_draft: bool,
}

impl TaskActions {
    /// 是否没有任何可执行操作。
    pub fn is_empty(&self) -> bool {
        !(self.edit || self.start || self.copy || self.unqueue || self.revert_to_draft)
    }
}

/// 一次候选尝试的记录：哪个候选、目标集号、为什么没用成、属于第几轮执行。
///
/// 只记录失败与换源，正常完成的候选直接留在 `chosen`。诊断用脱敏后的候选 ID，
/// 不含完整分享链接、提取码或凭据。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateAttempt {
    /// 被尝试的候选 ID。
    pub candidate_id: String,
    /// 这次尝试覆盖的目标集号；电影为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    /// 换源原因（脱敏错误码与阶段）。
    pub reason: String,
    /// 记录时间，Unix epoch 毫秒。
    pub at: i64,
    /// 第几轮执行（重试会递增），用于区分本轮尝试与历史记录。
    #[serde(default)]
    pub round: u32,
}

impl CandidateAttempt {
    /// 这条记录是否属于指定执行轮次。
    pub fn is_round(&self, round: u32) -> bool {
        self.round == round
    }
}

/// 当前文件的传输方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    /// 从网盘/OpenList 下载到暂存目录。
    Download,
    /// 从暂存目录上传到媒体库。
    Upload,
}

impl TransferDirection {
    /// 返回此值的 JSON 字符串拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            TransferDirection::Download => "download",
            TransferDirection::Upload => "upload",
        }
    }

    /// 解析 JSON 字符串；未知值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "download" => Some(TransferDirection::Download),
            "upload" => Some(TransferDirection::Upload),
            _ => None,
        }
    }
}

/// 一次传输的当前阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferPhase {
    /// 正在传字节。
    Sending,
    /// 字节已发完，等待远端确认或核对。
    Sent,
    /// 字节已全部到达，正在核对内容（大小/摘要）。
    Verifying,
    /// 该文件已完成。
    Done,
}

/// 当前文件的结构化传输信息。
///
/// 桌面与 Web 都按这些字段显示「第几集、已传多少、多少速率」，不从任务文案反解析。
/// 独立的当前文件进度，与任务总进度分开推进。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransferInfo {
    /// 下载还是上传。
    pub direction: TransferDirection,
    /// 文件标识：云内路径或暂存相对路径。
    pub file_id: String,
    /// 展示用文件名。
    pub file_name: String,
    /// 文件对应的集号；电影或识别不出时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
    /// 该文件已处理的字节数。
    #[serde(default)]
    pub bytes: u64,
    /// 该文件总字节数；未知时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// 当前速率，字节/秒；没有有效采样时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
    /// 当前阶段。
    pub phase: TransferPhase,
}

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
    /// 任务所属媒体；按片名临时建的任务没有媒体归属。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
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
    /// 当前文件的传输进度；没有传输时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<TransferInfo>,
    /// 候选尝试与换源记录；有变化时随事件推送。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<CandidateAttempt>,
    /// 展示用媒体元数据；变化时即时推送给控制台。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<TaskMetadata>,
    /// 宿主允许的操作；状态变化后客户端据此更新按钮。
    #[serde(default, skip_serializing_if = "TaskActions::is_empty")]
    pub actions: TaskActions,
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
            transfer: None,
            attempts: Vec::new(),
            metadata: None,
            actions: TaskActions::default(),
            at,
        }
    }
}

/// 一个任务在 HTTP API 上的当前状态。
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TaskRow {
    /// 宿主分配的任务 ID。
    pub id: String,
    /// 任务所属媒体；按片名临时建的任务没有媒体归属。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
    /// 任务标题。
    pub title: String,
    /// 任务目标集号集合。没有指定集号时宿主省略此字段。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    /// 任务目标季；第 1 季与未指定都省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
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
    /// 任务使用的方案名。草稿编辑时用于切换方案。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub profile: String,
    /// 直接指定的分享链接；草稿编辑时回填。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_url: Option<String>,
    /// 决策策略扩展名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_strategy: Option<String>,
    /// 决策与元数据参数 JSON。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_params: Option<String>,
    /// 是否强制重新下载媒体库里已有的集。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
    /// 之前的候选尝试与换源记录，按时间升序。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<CandidateAttempt>,
    /// 展示用媒体元数据。没有查询结果时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<TaskMetadata>,
    /// 宿主允许的操作；没有任何可执行操作时省略。
    #[serde(default, skip_serializing_if = "TaskActions::is_empty")]
    pub actions: TaskActions,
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
        if !event.attempts.is_empty() {
            self.attempts.clone_from(&event.attempts);
        }
        if event.metadata.is_some() {
            self.metadata.clone_from(&event.metadata);
        }
        if !event.actions.is_empty() {
            self.actions = event.actions;
        }
        true
    }
}

/// 创建任务的请求。新建的任务一律是草稿，不会立即入队。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct CreateTaskRequest {
    /// 把任务挂到已有媒体上。指定后由宿主补齐片名与类型，`title` 可省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
    /// 用户填写的片名。没有 `media_id` 时必填。
    #[serde(default)]
    pub title: String,
    /// 媒体类型；缺省时由宿主按片名推断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MediaKind>,
    /// 任务目标集号集合：单集填 `[100]`，多集填 `[100, 101]`。
    /// 省略或传空数组都表示没有指定集号。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    /// 目标季；缺省表示第 1 季。集号是这一季内的集号，媒体库放在 `Season {season}` 下。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    /// 指定决策策略扩展名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_strategy: Option<String>,
    /// 直接提供的分享链接，跳过搜索。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_url: Option<String>,
    /// 决策与元数据参数 JSON。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_params: Option<String>,
    /// 强制重新下载并替换媒体库里已有的集。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub force: bool,
}

/// 草稿编辑请求：缺省表示保持原值，空字符串表示清空。
///
/// 目标集号只接受 `episodes`；旧的 `episode` 字段会作为未知字段被拒绝，不会静默忽略。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateTaskRequest {
    /// 片名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 媒体类型。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MediaKind>,
    /// 任务目标集号集合。缺省保持原值；`[]` 表示清空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episodes: Option<Vec<u32>>,
    /// 目标季。缺省保持原值；`null` 表示清空回第 1 季。
    #[serde(
        default,
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub season: Option<Option<u32>>,
    /// 方案名；缺省保持创建时的快照。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// 决策策略扩展名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_strategy: Option<Option<String>>,
    /// 分享链接；空字符串清空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share_url: Option<String>,
    /// 决策与元数据参数 JSON；空字符串清空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_params: Option<String>,
    /// 强制重新下载。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
}

/// 区分「字段缺省」与「显式传 null」：`Option<Option<T>>` 默认把 null 当成缺省，
/// 这里保留 null，让补丁可以用 `null` 表达清空。
fn double_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

/// 批量修改元素允许写入的字段。状态机字段必须走 `/retry`、`/cancel` 等命令。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BatchUpdateFields {
    /// 片名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 任务目标集号集合；`[]` 表示清空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episodes: Option<Vec<u32>>,
}

/// 批量修改的一个元素。`batch-create` 的元素是 [`CreateTaskRequest`]，
/// `batch-delete` 的元素只带 `id`。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BatchUpdateItem {
    /// 要修改的任务标识。
    pub id: String,
    /// 要写入的字段集合。
    pub fields: BatchUpdateFields,
}

/// 批量请求中单条操作的结果。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BatchItemResult {
    /// 对应请求 `items` 的下标。
    pub index: usize,
    /// 该条操作的资源标识；批量创建成功时是服务端新生成的 id。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// 该条作为单条请求时会返回的 HTTP 状态码。
    pub status: u16,
    /// 该条失败时的错误对象。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorObject>,
}

/// 批量结果的汇总计数。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub struct BatchSummary {
    /// 成功的元素数量。
    pub succeeded: usize,
    /// 失败的元素数量。
    pub failed: usize,
    /// 跳过（资源不存在）的元素数量。
    pub skipped: usize,
}

/// 批量操作的成功响应。部分失败仍是 200，调用方必须读 `summary` 或 `results`。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BatchResult {
    /// 与请求的 `items` 一一对应且顺序一致。
    pub results: Vec<BatchItemResult>,
    /// 汇总计数。
    pub summary: BatchSummary,
}
