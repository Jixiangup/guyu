//! media_bot 宿主领域类型：与 WIT（media-bot:abi）对齐的本地表示。
//! 宿主引擎内部流转用这些类型；跨 WASM 边界时由 crates/wasm-abi 转换。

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
}

/// 任务阶段（管线状态机）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStage {
    Queued,
    Searching,
    Validating,
    Deciding,
    Transferring,
    Downloading,
    Organizing,
    Notifying,
    Done,
    Failed,
    Cancelled,
}

impl TaskStage {
    pub const ALL: [TaskStage; 11] = [
        TaskStage::Queued,
        TaskStage::Searching,
        TaskStage::Validating,
        TaskStage::Deciding,
        TaskStage::Transferring,
        TaskStage::Downloading,
        TaskStage::Organizing,
        TaskStage::Notifying,
        TaskStage::Done,
        TaskStage::Failed,
        TaskStage::Cancelled,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStage::Queued => "queued",
            TaskStage::Searching => "searching",
            TaskStage::Validating => "validating",
            TaskStage::Deciding => "deciding",
            TaskStage::Transferring => "transferring",
            TaskStage::Downloading => "downloading",
            TaskStage::Organizing => "organizing",
            TaskStage::Notifying => "notifying",
            TaskStage::Done => "done",
            TaskStage::Failed => "failed",
            TaskStage::Cancelled => "cancelled",
        }
    }
}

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
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub share_url: String,
    pub source: String,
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
    pub kind: MediaKind,
    /// 指定决策策略插件名；缺省用默认 decider
    pub decision_strategy: Option<String>,
    /// 直接提供的分享链接，跳过搜索
    pub share_url: Option<String>,
    /// 决策参数 JSON
    pub decision_params: Option<String>,
}

/// 任务状态快照
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskStatus {
    pub id: String,
    pub stage: TaskStage,
    pub progress: u8,
    pub message: Option<String>,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<String>,
    pub error: Option<String>,
}

/// 任务事件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEvent {
    pub task_id: String,
    pub stage: TaskStage,
    pub progress: u8,
    pub message: Option<String>,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<String>,
    pub error: Option<String>,
}

/// 聊天消息事件
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageEvent {
    pub chat_id: String,
    pub sender_id: String,
    pub text: String,
    pub is_callback: bool,
    pub callback_data: Option<String>,
}

/// 决策结果
#[derive(Debug, Clone, Serialize, Deserialize)]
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

/// 界面动作
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Action {
    SendMessage {
        text: String,
        parse_mode: Option<String>,
        reply_markup: Option<String>,
    },
    EditMessage {
        text: String,
        reply_markup: Option<String>,
    },
    AnswerCallback {
        text: String,
    },
    StartTask(TaskRequest),
    ConfirmCandidate {
        task_id: String,
        candidate_id: String,
    },
    CancelTask {
        task_id: String,
    },
    Noop,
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
