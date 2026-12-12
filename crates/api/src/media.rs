//! 媒体库的公共结构：宿主是媒体数据的唯一来源，控制台只读取。
//!
//! 媒体与任务的边界：任务是一次点播的执行记录，媒体是片库里的影片。同一部影片
//! 可以有多次点播（补集、重下），但只有一条媒体记录。

use serde::{Deserialize, Serialize};

use crate::task::MediaKind;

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
}

/// 片库里的一部媒体。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRecord {
    /// 媒体 ID。元数据源给出稳定 ID 时用它，否则用宿主生成的标题键。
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

/// 媒体列表响应。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaList {
    /// 当前页的媒体。
    pub items: Vec<MediaRecord>,
}

/// 元数据预查请求：在创建任务之前先看看数据源能匹配到什么。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataPreviewRequest {
    /// 用户输入的片名。
    pub title: String,
    /// 媒体类型；缺省时由扩展按片名推断。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MediaKind>,
    /// 目标季。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
}
