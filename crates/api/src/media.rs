//! 媒体库的公共结构：宿主是媒体数据的唯一来源，控制台只读取。
//!
//! 媒体与任务的边界：任务是一次点播的执行记录，媒体是片库里的影片。同一部影片
//! 可以有多次点播（补集、重下），但只有一条媒体记录。

use serde::{Deserialize, Serialize};

use crate::task::{Category, MediaKind};

/// 连载状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiringStatus {
    /// 已完结，不会再有新集。
    Ended,
    /// 连载中，还会更新。
    Returning,
    /// 电影，没有连载概念。
    Released,
}

/// 播出信息。集数来自元数据源，宿主每次查询后更新。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiringInfo {
    /// 连载状态。
    pub status: AiringStatus,
    /// 总集数；长篇连载可能未知。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_episodes: Option<u32>,
    /// 已播出的最新一集。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_aired: Option<u32>,
    /// 下集播出日期，形如 `2026-12-18`；元数据通常不给。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_air_date: Option<String>,
}

impl Default for AiringInfo {
    fn default() -> Self {
        Self {
            status: AiringStatus::Ended,
            total_episodes: None,
            latest_aired: None,
            next_air_date: None,
        }
    }
}

/// 演职员。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastMember {
    /// 姓名。
    pub name: String,
    /// 饰演角色或职务。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// 头像地址；数据源没给时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

/// 一季的集数信息。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonRecord {
    /// 季号，从 1 开始。
    pub number: u32,
    /// 总集数。
    pub total_episodes: u32,
    /// 已播出集号，升序。电影为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aired: Vec<u32>,
    /// 每集的标题与首播日期；数据源没有给出时为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<EpisodeRecord>,
}

/// 单集的展示信息。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeRecord {
    /// 集号，从 1 开始。
    pub number: u32,
    /// 集标题，例如「第10期下：我和春城有个约会」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 首播日期，形如 `2026-12-13`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_date: Option<String>,
}

/// 片库里的一部媒体。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRecord {
    /// 宿主生成的媒体 ID，与任何数据源无关。
    pub id: String,
    /// 媒体类型。
    pub kind: MediaKind,
    /// 标题。
    pub title: String,
    /// 原名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    /// 年份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    /// 元数据来源名，例如 `tmdb`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    /// 简介。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    /// 海报地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_url: Option<String>,
    /// 背景大图地址；数据源没给时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_url: Option<String>,
    /// 作品分类，由元数据源的类型标签派生。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<Category>,
    /// 导演。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub director: Option<String>,
    /// 编剧。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writers: Option<String>,
    /// 演职员列表。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cast: Vec<CastMember>,
    /// 播出信息。
    #[serde(default)]
    pub airing: AiringInfo,
    /// 季列表；电影为空，剧集至少有第 1 季。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seasons: Vec<SeasonRecord>,
}

/// 数据源里的一部作品。
///
/// 外部 ID 只在这里出现，永远不进媒体主键与任务：换数据源时媒体身份不变。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRef {
    /// 数据源名称，例如 `tmdb`。
    pub source: String,
    /// 作品结构类型。
    pub kind: MediaKind,
    /// 数据源里这部作品自己的 ID。
    pub external_id: String,
}

/// 搜索结果里的一部作品。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFound {
    /// 作品在数据源里的位置。
    pub media: MediaRef,
    /// 标题。
    pub title: String,
    /// 原名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    /// 年份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    /// 简介。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    /// 海报地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_url: Option<String>,
    /// 背景大图地址；数据源没给时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_url: Option<String>,
    /// 作品分类。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<Category>,
    /// 已经在库时给出媒体 ID，客户端据此显示「已加入」。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
}

/// 一季的数据源事实。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSeason {
    /// 季号，从 1 开始。
    pub number: u32,
    /// 总集数。
    pub episode_count: u32,
    /// 首播日期，形如 `2019-01-27`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air_date: Option<String>,
}

/// 数据源里一部作品的详情，含全部分季。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSource {
    /// 作品在数据源里的位置。
    pub media: MediaRef,
    /// 标题。
    pub title: String,
    /// 原名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    /// 年份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    /// 简介。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    /// 海报地址。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_url: Option<String>,
    /// 背景大图地址；数据源没给时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop_url: Option<String>,
    /// 作品分类。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<Category>,
    /// 全部分季；电影为空。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seasons: Vec<SourceSeason>,
    /// 已经在库时给出媒体 ID。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
}

/// 把数据源里的一部作品加入媒体库。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddMediaRequest {
    /// 数据源名称。
    pub source: String,
    /// 作品结构类型。
    pub kind: MediaKind,
    /// 数据源里这部作品自己的 ID。
    pub external_id: String,
}
