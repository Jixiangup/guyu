//! guyu 宿主领域类型：与 WIT（guyu:abi）对齐的本地表示。
//! 宿主引擎内部流转用这些类型；跨 WASM 边界时由 crates/wasm-abi 转换。
//!
//! 这里只有业务类型。任何接入方（聊天 bot、社区前端）看到的任务事件
//! 都是 [`TaskEvent`]，它与传输层无关，WebSocket、SSE、webhook 共用同一份 JSON。

use serde::{Deserialize, Serialize};

pub use guyu_api::{Candidate, MediaKind, RunStatus, ScheduleStatus, StatusParseError, TaskEvent};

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

/// 任务请求
///
/// `episodes` 是任务目标集号集合的唯一字段：单集是 `[100]`，多集是 `[100, 101]`，
/// 空列表表示没有指定集号（剧集任务走自动补全）。解码旧记录时拒绝未知字段，
/// 避免只在 `episode` 字段保存集号的旧数据被静默当成补全任务。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRequest {
    pub title: String,
    /// 这次任务要处理的集号。多于一集时搜索和转存只跑一遍。空列表表示没指定集，剧集任务走补全。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    /// 目标季。缺省表示第 1 季，媒体库路径与文件匹配都按 `season.unwrap_or(1)` 算。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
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

impl TaskRequest {
    /// 生效的季号：没指定时按第 1 季处理，与旧数据保持一致。
    pub fn effective_season(&self) -> u32 {
        self.season.unwrap_or(1)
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

/// 元数据查询结果的性质。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupStatus {
    /// 数据源找到了匹配。
    Matched,
    /// 数据源确认没有匹配。
    NoMatch,
}

/// 媒体元数据（metadata 扩展返回）：展示字段加自动补全需要的已播集数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub status: LookupStatus,
    /// 数据源名称，例如 `tmdb`。
    pub source: String,
    /// 数据源里的稳定媒体 ID。
    pub media_id: String,
    /// 数据源里匹配到的标题。
    pub title: String,
    pub year: Option<u32>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    /// 这批剧集所属的季号；电影为 0。请求没指定季时由扩展按最新播出的季给出。
    pub season: u32,
    /// 已播出的最新一集（累计集号）；电影为空。
    pub latest_aired: Option<u32>,
    /// 已播出的全部集号，升序。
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
