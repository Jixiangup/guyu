//! 宿主数据到界面模型的适配。
//!
//! # 数据归属
//!
//! 媒体是**宿主的数据**：宿主聚合、宿主持久化，控制台只读 `GET /api/v1/media`。
//! 控制台不保存媒体副本，也不自己从任务里拼媒体——否则同一部影片会在不同客户端
//! 显示出不同的集数。
//!
//! 本模块只做「宿主的 `MediaRecord` → 界面用的 `Media`」的形状转换，以及把任务
//! 映射成运行（运行是执行记录，属于客户端视图）。

use std::collections::BTreeMap;

use guyu_api::{
    AiringStatus as ApiAiringStatus, ItemStatus, MediaKind as ApiMediaKind, MediaRecord,
    MetadataStatus, RunStatus as ApiRunStatus, TaskRow,
};
use guyu_ui::PillTone;

use super::model::{
    Airing, AiringStatus, Category, Credits, EpisodeState, Media, MediaKind as ViewKind, Person,
    Run, RunItem, RunItemState, RunStatus, Season,
};

/// 把宿主的媒体记录转换成界面用的媒体，按标题排序。
pub fn media_from_records(records: &[MediaRecord]) -> Vec<Media> {
    let mut media: Vec<Media> = records.iter().map(media_from_record).collect();
    media.sort_by(|left, right| left.title.cmp(&right.title));
    media
}

/// 把一条宿主媒体记录转换成界面模型。
///
/// 单条转换用在「加入媒体库之后立刻打开详情」：宿主刚返回的记录不必再等一次列表刷新。
pub fn media_from_record(record: &MediaRecord) -> Media {
    let seasons: Vec<Season> = record
        .seasons
        .iter()
        .map(|season| {
            let mut aired = season.aired.clone();
            aired.sort_unstable();
            aired.dedup();
            let count = season.total_episodes.max(aired.len() as u32);
            Season {
                number: season.number,
                count,
                aired,
                // 已入库/进行中/待选源/失败都来自任务，由 `runs` 侧补齐。
                ..Season::default()
            }
        })
        .collect();

    let airing = Airing {
        status: match record.airing.status {
            ApiAiringStatus::Ended => AiringStatus::Ended,
            ApiAiringStatus::Returning => AiringStatus::Returning,
            ApiAiringStatus::Released => AiringStatus::Released,
        },
        total: record.airing.total_episodes,
        next_air_date: record.airing.next_air_date.clone(),
        air_time: None,
    };

    let credits = Credits {
        director: record.director.clone(),
        writers: record.writers.clone(),
        cast: record
            .cast
            .iter()
            .map(|member| Person {
                name: member.name.clone(),
                role: member.role.clone(),
                avatar_url: member.avatar_url.clone(),
            })
            .collect(),
    };

    Media {
        id: record.id.clone(),
        kind: ViewKind::from(record.kind),
        title: record.title.clone(),
        original_title: record.original_title.clone(),
        year: record.year,
        source: record.source.clone(),
        overview: record.overview.clone(),
        poster_url: record.poster_url.clone(),
        backdrop_url: record.backdrop_url.clone(),
        categories: record
            .categories
            .iter()
            .map(|category| Category::from_api(*category))
            .collect(),
        seasons,
        // 是否入库由任务的发布结果决定，`apply_runs` 会补上。
        in_library: false,
        airing,
        credits,
    }
}

/// 把任务映射成界面用的运行列表，按更新时间倒序。
pub fn runs_from_tasks(tasks: &[TaskRow]) -> Vec<Run> {
    let mut runs: Vec<Run> = tasks.iter().map(run_from_task).collect();
    runs.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    runs
}

fn run_from_task(task: &TaskRow) -> Run {
    let status = match task.status {
        ApiRunStatus::Draft | ApiRunStatus::Queued => RunStatus::Queued,
        ApiRunStatus::Running => RunStatus::Running,
        ApiRunStatus::Parked => RunStatus::Parked,
        ApiRunStatus::Partial => RunStatus::Partial,
        ApiRunStatus::Done => RunStatus::Done,
        ApiRunStatus::Failed => RunStatus::Failed,
        ApiRunStatus::Cancelled => RunStatus::Failed,
    };

    let items: Vec<RunItem> = task
        .items
        .iter()
        .map(|item| RunItem {
            episode: item.episode,
            state: match item.status {
                ItemStatus::Pending => RunItemState::Pending,
                ItemStatus::Running => RunItemState::Running,
                ItemStatus::Done => RunItemState::Done,
                ItemStatus::Failed => RunItemState::Failed,
            },
            error: item.error.clone(),
        })
        .collect();

    let candidates = task
        .candidates
        .iter()
        .map(|candidate| super::model::Candidate {
            id: candidate.id.clone(),
            name: candidate.title.clone(),
            source: "宿主".to_owned(),
            size: candidate
                .size
                .map(|size| format!("{:.1} GB", size as f64 / 1_073_741_824.0))
                .unwrap_or_else(|| "未知".to_owned()),
            episodes: Vec::new(),
        })
        .collect();

    Run {
        id: task.id.clone(),
        // 任务挂在媒体上；按片名临时建的任务没有媒体归属，界面里不归入任何一部片子。
        media_id: task.media_id.clone().unwrap_or_default(),
        title: task.title.clone(),
        season: task.season.unwrap_or(1),
        episodes: task.episodes.clone(),
        status,
        progress: task.progress,
        step_index: 0,
        step_label: task.step_label.clone().unwrap_or_default(),
        message: task.message.clone().unwrap_or_default(),
        updated_at: task.updated_at.to_string(),
        items,
        candidates,
        // 列表接口不带当前文件进度：它在事件里推进，收到事件后再填。
        transfer: None,
        auto: false,
    }
}

/// 宿主传输进度 → 界面进度。
fn transfer_progress(info: &guyu_api::TransferInfo) -> super::model::TransferProgress {
    super::model::TransferProgress {
        episode: info.episode,
        bytes: info.bytes,
        total: info.total,
        rate: info.rate,
        phase: transfer_phase_label(info.direction, info.phase),
    }
}

fn transfer_phase_label(
    direction: guyu_api::TransferDirection,
    phase: guyu_api::TransferPhase,
) -> String {
    let moving = match direction {
        guyu_api::TransferDirection::Download => "下载",
        guyu_api::TransferDirection::Upload => "上传",
    };
    match phase {
        guyu_api::TransferPhase::Sending => format!("{moving}中"),
        guyu_api::TransferPhase::Sent => format!("{moving}完成"),
        guyu_api::TransferPhase::Verifying => "校验中".to_owned(),
        guyu_api::TransferPhase::Done => "已完成".to_owned(),
    }
}

/// 用一条任务事件更新已有运行，返回是否找到并应用。
///
/// 事件只带状态与分集结果，不带标题、方案等创建时字段；因此只在已有运行上打补丁，
/// 不新建运行——新建仍以 `GET /tasks` 的完整行为准。
pub fn apply_event_to_runs(runs: &mut [Run], event: &guyu_api::TaskEvent) -> bool {
    let Some(run) = runs.iter_mut().find(|run| run.id == event.task_id) else {
        return false;
    };

    run.status = map_status(event.status);
    run.progress = event.progress;
    // 传输进度是高频状态：只更新进度条，不进事件列表。
    if let Some(transfer) = event.transfer.as_ref() {
        run.transfer = Some(transfer_progress(transfer));
    } else if map_status(event.status).is_terminal() {
        run.transfer = None;
    }
    if let Some(message) = event.message.clone() {
        run.message = message;
    }
    if let Some(label) = event.step_label.clone() {
        run.step_label = label;
    }
    if !event.items.is_empty() {
        run.items = event
            .items
            .iter()
            .map(|item| RunItem {
                episode: item.episode,
                state: map_item_status(item.status),
                error: item.error.clone(),
            })
            .collect();
    }
    if !event.candidates.is_empty() {
        run.candidates = event
            .candidates
            .iter()
            .map(|candidate| super::model::Candidate {
                id: candidate.id.clone(),
                name: candidate.title.clone(),
                source: "宿主".to_owned(),
                size: candidate
                    .size
                    .map(|size| format!("{:.1} GB", size as f64 / 1_073_741_824.0))
                    .unwrap_or_else(|| "未知".to_owned()),
                episodes: Vec::new(),
            })
            .collect();
    }
    true
}

/// 宿主状态 → 界面状态。事件处理也要用它判断「状态是否真的变了」。
pub fn map_status(status: ApiRunStatus) -> RunStatus {
    match status {
        ApiRunStatus::Draft | ApiRunStatus::Queued => RunStatus::Queued,
        ApiRunStatus::Running => RunStatus::Running,
        ApiRunStatus::Parked => RunStatus::Parked,
        ApiRunStatus::Partial => RunStatus::Partial,
        ApiRunStatus::Done => RunStatus::Done,
        ApiRunStatus::Failed | ApiRunStatus::Cancelled => RunStatus::Failed,
    }
}

fn map_item_status(status: ItemStatus) -> RunItemState {
    match status {
        ItemStatus::Pending => RunItemState::Pending,
        ItemStatus::Running => RunItemState::Running,
        ItemStatus::Done => RunItemState::Done,
        ItemStatus::Failed => RunItemState::Failed,
    }
}

/// 元数据查询状态到胶囊色调的映射，供界面直接使用。
pub fn metadata_tone(status: MetadataStatus) -> PillTone {
    match status {
        MetadataStatus::Matched => PillTone::Success,
        MetadataStatus::NoMatch | MetadataStatus::Failed => PillTone::Danger,
        _ => PillTone::Neutral,
    }
}

impl ViewKind {
    /// 从宿主媒体类型转换。
    pub fn from(kind: ApiMediaKind) -> Self {
        match kind {
            ApiMediaKind::Series => Self::Series,
            ApiMediaKind::Movie => Self::Movie,
        }
    }
}

/// 用运行记录补上媒体里与执行相关的字段。
///
/// 媒体本身（标题、简介、季与集）来自宿主；「哪些集已入库、哪些集失败」来自任务，
/// 目录里没有第二个来源。每次运行更新后调用一次。
pub fn apply_runs_to_media(media: &mut [Media], runs: &[Run]) {
    for entry in media.iter_mut() {
        for season in entry.seasons.iter_mut() {
            season.library.clear();
            season.running.clear();
            season.parked.clear();
            season.failed.clear();
        }
        let mut in_library = false;

        for run in runs.iter().filter(|run| run.media_id == entry.id) {
            let Some(season) = entry
                .seasons
                .iter_mut()
                .find(|season| season.number == run.season)
            else {
                continue;
            };
            for item in &run.items {
                match item.state {
                    RunItemState::Done => {
                        if !season.library.contains(&item.episode) {
                            season.library.push(item.episode);
                        }
                        in_library = true;
                    }
                    RunItemState::Running => season.running.push(item.episode),
                    RunItemState::Failed => season.failed.push(item.episode),
                    RunItemState::Pending => {}
                }
            }
            match run.status {
                RunStatus::Parked => season.parked.extend(run.episodes.iter().copied()),
                RunStatus::Running => season.running.extend(run.episodes.iter().copied()),
                _ => {}
            }
            for season in entry.seasons.iter_mut() {
                season.library.sort_unstable();
                season.library.dedup();
                season.running.sort_unstable();
                season.running.dedup();
                season.parked.sort_unstable();
                season.parked.dedup();
                season.failed.sort_unstable();
                season.failed.dedup();
            }
        }

        entry.in_library = in_library;
    }
}

/// 统计某一季中每集的状态，便于界面一次性取用。
pub fn episode_states(season: &Season) -> BTreeMap<u32, EpisodeState> {
    (1..=season.count)
        .map(|episode| (episode, season.state_of(episode)))
        .collect()
}
