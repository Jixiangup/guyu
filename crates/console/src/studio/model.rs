//! 控制台视图模型：把宿主数据整理成界面直接消费的形状。
//!
//! # 为什么有这一层
//!
//! 界面需要的对象是「媒体 → 季 → 集 → 运行」，而宿主目前只提供任务（run）与
//! 任务上的元数据快照。这一层负责：
//!
//! 1. 定义界面要用的类型，字段名与目标契约 `GET /api/v1/media/{id}` 对齐；
//! 2. 在当前契约下由任务聚合出「媒体」，等宿主提供媒体接口后**只换数据源**；
//! 3. 承载原型里的演示数据，让界面在契约就绪前可以完整跑通。
//!
//! # 边界
//!
//! 本模块不发起 HTTP、不持有 GPUI 状态，只做纯数据与纯函数，便于单元测试。

use std::collections::BTreeSet;

/// 媒体类型。取值集合由宿主与元数据源共同定义，属于封闭集合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    /// 剧集。
    Tv,
    /// 电影。
    Movie,
    /// 动画。
    Anime,
    /// 综艺。
    Variety,
}

impl MediaKind {
    /// 界面上使用的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Tv => "剧集",
            Self::Movie => "电影",
            Self::Anime => "动画",
            Self::Variety => "综艺",
        }
    }

    /// 是否为电影：电影没有季与集，也不参与追更。
    pub fn is_movie(self) -> bool {
        self == Self::Movie
    }

    /// 转成宿主契约里的媒体类型，用于创建任务。
    pub fn to_api(self) -> guyu_api::MediaKind {
        match self {
            Self::Tv => guyu_api::MediaKind::Tv,
            Self::Movie => guyu_api::MediaKind::Movie,
            Self::Anime => guyu_api::MediaKind::Anime,
            Self::Variety => guyu_api::MediaKind::Variety,
        }
    }
}

/// 连载状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiringStatus {
    /// 已完结，不会再更新。
    Ended,
    /// 连载中，会继续更新。
    Returning,
    /// 电影，没有连载概念。
    Released,
}

/// 播出信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Airing {
    /// 连载状态。
    pub status: AiringStatus,
    /// 总集数；长篇连载可能未知。
    pub total: Option<u32>,
    /// 下集播出日期，形如 `12-13`；元数据没有时为空。
    pub next_air_date: Option<String>,
    /// 下集播出时刻，形如 `18:00`；元数据通常不给，由用户补充。
    pub air_time: Option<String>,
}

impl Airing {
    /// 播出状态的一句话描述，直接用于详情页头部。
    pub fn summary(&self, aired: usize) -> String {
        match self.status {
            AiringStatus::Ended => match self.total {
                Some(total) => format!("已完结 · 全 {total} 集"),
                None => format!("已完结 · 共 {aired} 集"),
            },
            AiringStatus::Returning => format!("连载中 · 更新至第 {aired} 集"),
            AiringStatus::Released => String::new(),
        }
    }
}

/// 演职员条目。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Person {
    /// 姓名。
    pub name: String,
    /// 饰演的角色或职务。
    pub role: String,
}

/// 演职员。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credits {
    /// 导演。
    pub director: Option<String>,
    /// 编剧。
    pub writers: Option<String>,
    /// 演员表，按重要程度排序。
    pub cast: Vec<Person>,
}

/// 单集的展示状态。一个取值同时决定颜色、文案与可操作性。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpisodeState {
    /// 尚未播出，不可点播。
    Unaired,
    /// 已播出但没点播过。
    Requested,
    /// 正在点播。
    Running,
    /// 等待选择资源。
    Parked,
    /// 上次运行失败。
    Failed,
    /// 已入库。
    InLibrary,
}

impl EpisodeState {
    /// 界面文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::Unaired => "未播出",
            Self::Requested => "未点播",
            Self::Running => "点播中",
            Self::Parked => "待选源",
            Self::Failed => "失败",
            Self::InLibrary => "已入库",
        }
    }

    /// 是否可以被用户选中点播。
    pub fn selectable(self) -> bool {
        !matches!(self, Self::Unaired)
    }
}

/// 一季的集状态源数据。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Season {
    /// 季号，从 1 开始。
    pub number: u32,
    /// 总集数。
    pub count: u32,
    /// 已播出集号，升序。
    pub aired: Vec<u32>,
    /// 已入库集号，升序。
    pub library: Vec<u32>,
    /// 正在进行中的集号。
    pub running: Vec<u32>,
    /// 等待选源的集号。
    pub parked: Vec<u32>,
    /// 上次失败的集号。
    pub failed: Vec<u32>,
}

impl Season {
    /// 计算某一集的展示状态。优先级：未播出 → 已入库 → 进行中 → 待选源 → 失败。
    pub fn state_of(&self, episode: u32) -> EpisodeState {
        if !self.aired.contains(&episode) {
            return EpisodeState::Unaired;
        }
        if self.library.contains(&episode) {
            return EpisodeState::InLibrary;
        }
        if self.running.contains(&episode) {
            return EpisodeState::Running;
        }
        if self.parked.contains(&episode) {
            return EpisodeState::Parked;
        }
        if self.failed.contains(&episode) {
            return EpisodeState::Failed;
        }
        EpisodeState::Requested
    }

    /// 已播出但尚未入库的集号，保持升序。
    pub fn missing(&self) -> Vec<u32> {
        self.aired
            .iter()
            .copied()
            .filter(|episode| !self.library.contains(episode))
            .collect()
    }

    /// 已入库集数。
    pub fn library_count(&self) -> usize {
        self.aired
            .iter()
            .filter(|episode| self.library.contains(episode))
            .count()
    }

    /// 失败集数。
    pub fn failed_count(&self) -> usize {
        self.aired
            .iter()
            .filter(|episode| self.failed.contains(episode))
            .count()
    }
}

/// 一部媒体。
#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    /// 元数据源的稳定 ID；演示数据里用短 ID。
    pub id: String,
    /// 媒体类型。
    pub kind: MediaKind,
    /// 标题。
    pub title: String,
    /// 原名。
    pub original_title: Option<String>,
    /// 年份。
    pub year: Option<u32>,
    /// 元数据来源名，例如 TMDb。
    pub source: String,
    /// 简介。
    pub overview: Option<String>,
    /// 季列表；电影为空。
    pub seasons: Vec<Season>,
    /// 是否已在媒体库出现。
    pub in_library: bool,
    /// 播出信息；电影为 `Released`。
    pub airing: Airing,
    /// 演职员。
    pub credits: Credits,
}

impl Media {
    /// 取指定季，找不到时退回第 1 季。
    pub fn season(&self, number: u32) -> Option<&Season> {
        self.seasons
            .iter()
            .find(|season| season.number == number)
            .or_else(|| self.seasons.first())
    }

    /// 最近一集的集状态入口：电影返回空。
    pub fn first_season(&self) -> Option<&Season> {
        self.seasons.first()
    }

    /// 是否还有没入库的已播集。
    pub fn needs_filling(&self) -> bool {
        self.first_season()
            .map(|season| {
                let library = season.library_count();
                library > 0 && library < season.aired.len()
            })
            .unwrap_or(false)
    }

    /// 已入库总集数（跨季）。
    pub fn library_total(&self) -> usize {
        self.seasons.iter().map(Season::library_count).sum()
    }
}

/// 运行的对外状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunStatus {
    /// 排队中。
    Queued,
    /// 运行中。
    Running,
    /// 等待用户选择资源。
    Parked,
    /// 全部完成。
    Done,
    /// 部分成功。
    Partial,
    /// 失败。
    Failed,
}

impl RunStatus {
    /// 界面文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "排队中",
            Self::Running => "运行中",
            Self::Parked => "待选源",
            Self::Done => "已完成",
            Self::Partial => "部分完成",
            Self::Failed => "失败",
        }
    }

    /// 是否仍在推进（用于「需要处理」与活动计数）。
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Parked)
    }

    /// 是否已经结束。
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Partial | Self::Failed)
    }
}

/// 单集运行结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunItem {
    /// 集号。
    pub episode: u32,
    /// 该集状态。
    pub state: RunItemState,
    /// 失败原因，成功时为空。
    pub error: Option<String>,
}

/// 单集运行状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunItemState {
    /// 等待中。
    Pending,
    /// 进行中。
    Running,
    /// 已完成。
    Done,
    /// 失败。
    Failed,
}

impl RunItemState {
    /// 界面文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "等待中",
            Self::Running => "进行中",
            Self::Done => "已入库",
            Self::Failed => "失败",
        }
    }
}

/// 资源候选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// 候选 ID，确认时回传给宿主。
    pub id: String,
    /// 展示名称。
    pub name: String,
    /// 来源，例如「夸克」。
    pub source: String,
    /// 体积，已格式化。
    pub size: String,
    /// 覆盖的集号。
    pub episodes: Vec<u32>,
}

/// 一次运行。
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// 运行 ID。
    pub id: String,
    /// 所属媒体 ID。
    pub media_id: String,
    /// 季号。
    pub season: u32,
    /// 目标集号。
    pub episodes: Vec<u32>,
    /// 对外状态。
    pub status: RunStatus,
    /// 进度 0–100。
    pub progress: u8,
    /// 当前步骤下标，用于步骤条。
    pub step_index: usize,
    /// 当前步骤展示名。
    pub step_label: String,
    /// 状态说明。
    pub message: String,
    /// 更新时间，已格式化。
    pub updated_at: String,
    /// 分集结果。
    pub items: Vec<RunItem>,
    /// 是否需要用户选择资源。
    pub candidates: Vec<Candidate>,
    /// 是否由追更自动触发。
    pub auto: bool,
}

impl Run {
    /// 集范围的紧凑展示：`第 3–5、9 集`。
    pub fn episode_label(&self) -> String {
        format!("第 {} 集", format_episodes(&self.episodes))
    }

    /// 统计分集结果。
    pub fn summary(&self) -> RunSummary {
        let mut summary = RunSummary::default();
        for item in &self.items {
            match item.state {
                RunItemState::Pending => summary.pending += 1,
                RunItemState::Running => summary.running += 1,
                RunItemState::Done => summary.done += 1,
                RunItemState::Failed => summary.failed += 1,
            }
        }
        summary
    }
}

/// 运行的分集统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunSummary {
    /// 等待中。
    pub pending: usize,
    /// 进行中。
    pub running: usize,
    /// 已完成。
    pub done: usize,
    /// 失败。
    pub failed: usize,
}

/// 把集号压成区间并用顿号连接，与宿主既有展示一致：`3–5、9`。
pub fn format_episodes(episodes: &[u32]) -> String {
    let mut sorted: Vec<u32> = episodes.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    let mut parts: Vec<String> = Vec::new();
    let mut index = 0;
    while index < sorted.len() {
        let start = sorted[index];
        let mut end = start;
        while index + 1 < sorted.len() && sorted[index + 1] == end + 1 {
            index += 1;
            end = sorted[index];
        }
        if end > start {
            parts.push(format!("{start}–{end}"));
        } else {
            parts.push(start.to_string());
        }
        index += 1;
    }
    parts.join("、")
}

/// 把集号集合按单次上限分页；空集合返回空。
pub fn paginate_episodes(episodes: &BTreeSet<u32>, page_size: usize) -> Vec<Vec<u32>> {
    if page_size == 0 {
        return Vec::new();
    }
    let numbers: Vec<u32> = episodes.iter().copied().collect();
    numbers.chunks(page_size).map(<[u32]>::to_vec).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_ranges_use_enumeration_marks() {
        assert_eq!(format_episodes(&[9, 3, 4, 5]), "3–5、9");
        assert_eq!(format_episodes(&[12]), "12");
        assert_eq!(format_episodes(&[]), "");
    }

    #[test]
    fn season_state_priority_matches_contract() {
        let season = Season {
            number: 1,
            count: 12,
            aired: (1..=10).collect(),
            library: vec![1, 2, 3],
            running: vec![4],
            parked: vec![5],
            failed: vec![6],
        };

        assert_eq!(season.state_of(11), EpisodeState::Unaired);
        assert_eq!(season.state_of(1), EpisodeState::InLibrary);
        assert_eq!(season.state_of(4), EpisodeState::Running);
        assert_eq!(season.state_of(5), EpisodeState::Parked);
        assert_eq!(season.state_of(6), EpisodeState::Failed);
        assert_eq!(season.state_of(7), EpisodeState::Requested);
        assert_eq!(season.missing(), vec![4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(season.library_count(), 3);
        assert_eq!(season.failed_count(), 1);
    }

    #[test]
    fn pagination_splits_by_limit() {
        let episodes: BTreeSet<u32> = (1..=202).collect();
        let pages = paginate_episodes(&episodes, 100);

        assert_eq!(pages.len(), 3);
        assert_eq!(pages[0].len(), 100);
        assert_eq!(pages[2], vec![201, 202]);
    }
}
