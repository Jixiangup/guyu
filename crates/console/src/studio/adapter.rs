//! 宿主数据到界面模型的适配：把任务列表聚合成「媒体」，把任务映射成「运行」。
//!
//! # 为什么有这一层
//!
//! 界面需要「媒体 → 季 → 集」的对象，而宿主目前只提供任务（`TaskRow`）与任务上的
//! 元数据快照。这一层负责在当前契约下聚合出界面模型；等宿主提供
//! `GET /api/v1/media/{id}` 之后，只需换掉本模块的数据源，界面不动。
//!
//! 聚合键优先用元数据的 `media_id`，退化到「片名 + 季」。

use std::collections::{BTreeMap, HashMap};

use guyu_api::{ItemStatus, MetadataStatus, RunStatus as ApiRunStatus, TaskRow};
use guyu_ui::PillTone;

use super::model::{
    Airing, AiringStatus, Credits, EpisodeState, Media, MediaKind as ViewKind, Run, RunItem,
    RunItemState, RunStatus, Season,
};

/// 把任务列表聚合成界面用的媒体列表，按最近更新倒序。
pub fn media_from_tasks(tasks: &[TaskRow]) -> Vec<Media> {
    let mut groups: HashMap<String, Vec<&TaskRow>> = HashMap::new();
    for task in tasks {
        groups.entry(group_key(task)).or_default().push(task);
    }

    let mut media: Vec<Media> = groups
        .into_iter()
        .filter_map(|(key, tasks)| media_from_group(&key, &tasks))
        .collect();
    media.sort_by(|left, right| left.title.cmp(&right.title));
    media
}

/// 把任务映射成界面用的运行列表，按更新时间倒序。
pub fn runs_from_tasks(tasks: &[TaskRow]) -> Vec<Run> {
    let mut runs: Vec<Run> = tasks.iter().map(run_from_task).collect();
    runs.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    runs
}

/// 聚合键：元数据里的稳定媒体 ID 优先，否则用片名与季。
fn group_key(task: &TaskRow) -> String {
    let season = task.season.unwrap_or(1);
    match task.metadata.as_ref() {
        Some(metadata) if !metadata.media_id.is_empty() => {
            format!("{}#{season}", metadata.media_id)
        }
        _ => format!("{}#{season}", normalize_title(&task.title)),
    }
}

fn normalize_title(title: &str) -> String {
    title.trim().to_lowercase()
}

fn media_from_group(key: &str, tasks: &[&TaskRow]) -> Option<Media> {
    let first = tasks.first()?;
    let season_number = first.season.unwrap_or(1);
    let metadata = tasks.iter().find_map(|task| task.metadata.as_ref());

    let mut season = Season {
        number: season_number,
        count: season_number,
        ..Season::default()
    };
    if let Some(metadata) = metadata {
        season.aired = metadata.aired.clone();
        // 宿主给出的已播集里最大的一集就是当前总集数下界；没有元数据时按任务集号推断。
        season.count = metadata
            .latest_aired
            .unwrap_or_else(|| season.aired.iter().copied().max().unwrap_or(0))
            .max(season.aired.iter().copied().max().unwrap_or(0));
    }

    for task in tasks {
        for item in &task.items {
            match item.status {
                ItemStatus::Done => push_unique(&mut season.library, item.episode),
                ItemStatus::Failed => push_unique(&mut season.failed, item.episode),
                ItemStatus::Running => push_unique(&mut season.running, item.episode),
                ItemStatus::Pending => {}
            }
        }
        if matches!(task.status, ApiRunStatus::Parked) {
            for episode in &task.episodes {
                push_unique(&mut season.parked, *episode);
            }
        }
        for episode in &task.episodes {
            if !season.aired.contains(episode) {
                season.aired.push(*episode);
            }
        }
    }
    season.aired.sort_unstable();
    season.library.sort_unstable();
    season.failed.sort_unstable();
    season.running.sort_unstable();
    season.parked.sort_unstable();
    if season.count < season.aired.len() as u32 {
        season.count = season.aired.len() as u32;
    }

    let aired = season.aired.len();
    let in_library = season.library_count() > 0;
    let airing = match (metadata.and_then(|meta| meta.latest_aired), aired) {
        (Some(latest), _) => Airing {
            status: AiringStatus::Returning,
            total: None,
            next_air_date: None,
            air_time: None,
        }
        .with_latest(latest),
        _ => Airing {
            status: AiringStatus::Ended,
            total: Some(season.count),
            next_air_date: None,
            air_time: None,
        },
    };

    Some(Media {
        id: key.to_owned(),
        kind: ViewKind::from(first.kind),
        title: metadata
            .map(|meta| meta.matched_title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| first.title.clone()),
        original_title: None,
        year: metadata.and_then(|meta| meta.year),
        source: metadata
            .map(|meta| meta.source.clone())
            .filter(|source| !source.is_empty())
            .unwrap_or_else(|| "宿主".to_owned()),
        overview: metadata.and_then(|meta| meta.overview.clone()),
        seasons: vec![season],
        in_library,
        airing,
        credits: Credits::default(),
    })
}

fn push_unique(list: &mut Vec<u32>, episode: u32) {
    if !list.contains(&episode) {
        list.push(episode);
    }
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
        media_id: format!(
            "{}#{}",
            normalize_title(&task.title),
            task.season.unwrap_or(1)
        ),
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
        auto: false,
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

fn map_status(status: ApiRunStatus) -> RunStatus {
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
    pub fn from(kind: guyu_api::MediaKind) -> Self {
        match kind {
            guyu_api::MediaKind::Tv => Self::Tv,
            guyu_api::MediaKind::Movie => Self::Movie,
            guyu_api::MediaKind::Anime => Self::Anime,
            guyu_api::MediaKind::Variety => Self::Variety,
        }
    }
}

impl Airing {
    /// 记录最新已播集，连载状态据此判断。
    fn with_latest(mut self, latest: u32) -> Self {
        self.total = Some(latest);
        self
    }
}

/// 统计某一季中每集的状态，便于界面一次性取用。
pub fn episode_states(season: &Season) -> BTreeMap<u32, EpisodeState> {
    (1..=season.count)
        .map(|episode| (episode, season.state_of(episode)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use guyu_api::TaskMetadata;

    fn task(title: &str, media_id: &str) -> TaskRow {
        TaskRow {
            id: format!("t-{title}"),
            title: title.to_owned(),
            episodes: vec![1, 2],
            season: Some(1),
            items: Vec::new(),
            kind: guyu_api::MediaKind::Tv,
            status: ApiRunStatus::Running,
            progress: 10,
            message: None,
            candidates: Vec::new(),
            chosen: None,
            error: None,
            step: None,
            step_label: None,
            created_at: 0,
            updated_at: 0,
            profile: String::new(),
            share_url: None,
            decision_strategy: None,
            decision_params: None,
            force: false,
            attempts: Vec::new(),
            metadata: Some(TaskMetadata {
                status: MetadataStatus::Matched,
                source: "TMDb".to_owned(),
                media_id: media_id.to_owned(),
                matched_title: title.to_owned(),
                year: Some(2024),
                overview: None,
                poster_url: None,
                latest_aired: Some(2),
                aired: vec![1, 2],
                error: None,
            }),
            actions: Default::default(),
        }
    }

    #[test]
    fn tasks_of_the_same_media_share_one_media_entry() {
        let tasks = vec![task("雾隐之城", "123"), task("雾隐之城", "123")];
        let media = media_from_tasks(&tasks);
        assert_eq!(media.len(), 1, "同一 media_id 应聚合成一部媒体");
        assert_eq!(media[0].title, "雾隐之城");
        assert_eq!(media[0].year, Some(2024));
    }

    #[test]
    fn event_patches_an_existing_run_only() {
        let tasks = vec![task("雾隐之城", "123")];
        let mut runs = runs_from_tasks(&tasks);
        let run_id = runs[0].id.clone();

        let mut event = guyu_api::TaskEvent::new(&run_id, ApiRunStatus::Running, 55, 1);
        event.step_label = Some("转存到夸克".to_owned());
        event.message = Some("正在转存第 2 / 3 集".to_owned());
        event.items = vec![guyu_api::EpisodeItem {
            episode: 1,
            status: ItemStatus::Done,
            error: None,
        }];

        assert!(apply_event_to_runs(&mut runs, &event));
        assert_eq!(runs[0].progress, 55);
        assert_eq!(runs[0].step_label, "转存到夸克");
        assert_eq!(runs[0].items.len(), 1);
        assert_eq!(runs[0].items[0].state, RunItemState::Done);

        // 未知任务不新建运行。
        let mut unknown = guyu_api::TaskEvent::new("missing", ApiRunStatus::Running, 0, 1);
        unknown.step_label = None;
        assert!(!apply_event_to_runs(&mut runs, &unknown));
        assert_eq!(runs.len(), 1);
    }

    #[test]
    fn runs_keep_task_identity() {
        let tasks = vec![task("雾隐之城", "123")];
        let runs = runs_from_tasks(&tasks);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, "t-雾隐之城");
        assert_eq!(runs[0].status, RunStatus::Running);
    }
}
