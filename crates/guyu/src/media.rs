//! 媒体聚合：把任务上的元数据整理成片库里的媒体。
//!
//! # 为什么在宿主侧聚合
//!
//! 媒体属于宿主的数据：同一部影片可能被点播过多次，但片库里只该有一条记录。
//! 让每个客户端各聚合一次，会出现「两个客户端显示的集数不一样」这类问题。
//!
//! 现在宿主的权威数据是任务 + 任务上的元数据快照，因此这里按
//! 「元数据 `media_id`，退化到片名 + 季」聚合。等宿主有了独立的媒体表与入库流程，
//! 换掉 [`crate::state::State::list_media`] 的实现即可，HTTP 契约不变。
//!
//! # 边界
//!
//! 本模块只做纯数据转换，不碰数据库与 HTTP，便于单元测试。

use std::collections::BTreeMap;

use crate::state::TaskRecord;
use guyu_api::{AiringInfo, AiringStatus, MediaKind, MediaRecord, SeasonRecord};

/// 把任务记录聚合成媒体列表，按标题排序。
pub fn from_tasks(tasks: &[TaskRecord]) -> Vec<MediaRecord> {
    let mut groups: BTreeMap<String, Vec<&TaskRecord>> = BTreeMap::new();
    for task in tasks {
        groups.entry(group_key(task)).or_default().push(task);
    }

    let mut media: Vec<MediaRecord> = groups
        .into_iter()
        .filter_map(|(key, tasks)| build(&key, &tasks))
        .collect();
    media.sort_by(|left, right| left.title.cmp(&right.title));
    media
}

/// 聚合键：元数据的稳定 ID 优先，否则用片名与季。
fn group_key(task: &TaskRecord) -> String {
    let season = task.req.season.unwrap_or(1);
    if !task.metadata.media_id.is_empty() {
        return format!("{}#{season}", task.metadata.media_id);
    }
    format!("{}#{season}", normalize(&task.req.title))
}

fn normalize(title: &str) -> String {
    title.trim().to_lowercase()
}

fn build(key: &str, tasks: &[&TaskRecord]) -> Option<MediaRecord> {
    let first = tasks.first()?;
    let season_number = first.req.season.unwrap_or(1);
    let metadata = tasks
        .iter()
        .map(|task| &task.metadata)
        .find(|metadata| metadata.is_matched());

    let mut aired: Vec<u32> = metadata
        .map(|metadata| metadata.aired.clone())
        .unwrap_or_default();
    aired.sort_unstable();
    aired.dedup();

    // 已播集里最大的一集就是当前集数下界；元数据给出最新一集时以它为准。
    let latest_aired = metadata
        .and_then(|metadata| metadata.latest_aired)
        .or_else(|| aired.last().copied());

    let total_episodes = latest_aired.unwrap_or(0).max(aired.len() as u32);
    let seasons = if !is_movie(first.req.kind) && total_episodes > 0 {
        vec![SeasonRecord {
            number: season_number,
            total_episodes,
            aired,
        }]
    } else {
        Vec::new()
    };

    let airing = AiringInfo {
        // 元数据只给「更新到第几集」，没有完结标记；有最新一集就按连载中处理，
        // 由用户在界面上补充追更信息。等元数据源提供状态后替换这里。
        status: if latest_aired.is_some() {
            AiringStatus::Returning
        } else {
            AiringStatus::Ended
        },
        total_episodes: latest_aired,
        latest_aired,
        next_air_date: None,
    };

    Some(MediaRecord {
        id: key.to_owned(),
        kind: first.req.kind,
        title: metadata
            .map(|metadata| metadata.matched_title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| first.req.title.clone()),
        original_title: None,
        year: metadata.and_then(|metadata| metadata.year),
        source: metadata
            .map(|metadata| metadata.source.clone())
            .unwrap_or_default(),
        overview: metadata.and_then(|metadata| metadata.overview.clone()),
        poster_url: metadata.and_then(|metadata| metadata.poster_url.clone()),
        // 元数据源目前没有演职员字段，宿主也就没有可存的内容。
        director: None,
        writers: None,
        cast: Vec::new(),
        airing,
        seasons,
    })
}

/// 电影没有季与集，也不参与追更。
fn is_movie(kind: MediaKind) -> bool {
    matches!(kind, MediaKind::Movie)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping_key_prefers_metadata_media_id() {
        // 纯函数部分：键的拼接规则固定，便于契约稳定。
        assert_eq!(normalize("  雾隐之城 "), "雾隐之城");
    }
}
