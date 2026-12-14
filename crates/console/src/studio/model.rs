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

/// 媒体类型。只描述结构：有没有季和集。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    /// 剧集：有季与集。
    Series,
    /// 电影。
    Movie,
}

impl MediaKind {
    /// 界面上使用的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Series => "剧集",
            Self::Movie => "电影",
        }
    }

    /// 是否为电影：电影没有季与集，也不参与追更。
    pub fn is_movie(self) -> bool {
        self == Self::Movie
    }

    /// 转成宿主契约里的媒体类型，用于创建任务。
    pub fn to_api(self) -> guyu_api::MediaKind {
        match self {
            Self::Series => guyu_api::MediaKind::Series,
            Self::Movie => guyu_api::MediaKind::Movie,
        }
    }
}

/// 作品分类：题材标签，由元数据源的类型标签派生。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// 动画。
    Animation,
    /// 综艺。
    Variety,
}

impl Category {
    /// 界面上使用的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Animation => "动画",
            Self::Variety => "综艺",
        }
    }

    /// 从宿主契约里的分类转换。
    pub fn from_api(category: guyu_api::Category) -> Self {
        match category {
            guyu_api::Category::Animation => Self::Animation,
            guyu_api::Category::Variety => Self::Variety,
        }
    }
}

/// 类型过滤项。
///
/// 只按结构分：剧集与电影。动画、综艺是题材，不是结构类型——把它们并排成
/// 同一级按钮，会让「剧集」与「动画」看起来互斥，而动画本身多半就是剧集。
/// 题材只作为标签展示，需要时再单独做一组带标题的筛选。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LibraryFilter {
    /// 全部。
    All,
    /// 剧集。
    Series,
    /// 电影。
    Movie,
}

impl LibraryFilter {
    /// 片库与搜索页顶部按顺序展示的全部过滤项。
    pub const ALL: [Self; 3] = [Self::All, Self::Series, Self::Movie];

    /// 界面上使用的中文名。
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Series => "剧集",
            Self::Movie => "电影",
        }
    }

    /// 稳定的元素 ID 与无障碍标识。
    pub fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Series => "series",
            Self::Movie => "movie",
        }
    }

    /// 这部媒体是否属于当前过滤项。
    pub fn matches(self, media: &Media) -> bool {
        match self {
            Self::All => true,
            Self::Series => media.kind == MediaKind::Series,
            Self::Movie => media.kind == MediaKind::Movie,
        }
    }

    /// 一条数据源结果是否属于当前过滤项。
    ///
    /// 数据源结果还没进本地媒体快照，只能按它自带的类型判断；判断口径与
    /// [`Self::matches`] 保持一致，否则同一部作品在两个页面的筛选结果会不同。
    pub fn matches_found(self, found: &guyu_api::MediaFound) -> bool {
        match self {
            Self::All => true,
            Self::Series => found.media.kind == guyu_api::MediaKind::Series,
            Self::Movie => found.media.kind == guyu_api::MediaKind::Movie,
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
            // 集数来自元数据源；宿主没配扩展时是 0，不能写成「全 0 集」。
            AiringStatus::Ended => match self.total.filter(|total| *total > 0) {
                Some(total) => format!("已完结 · 全 {total} 集"),
                None if aired > 0 => format!("已完结 · 共 {aired} 集"),
                None => "集数未知".to_owned(),
            },
            AiringStatus::Returning if aired > 0 => format!("连载中 · 更新至第 {aired} 集"),
            AiringStatus::Returning => "连载中 · 集数未知".to_owned(),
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
    /// 头像地址；数据源没给时为空。
    pub avatar_url: Option<String>,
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
    /// 海报地址；没有元数据或数据源没给图时为空。
    pub poster_url: Option<String>,
    /// 背景大图地址；数据源没给时为空。
    pub backdrop_url: Option<String>,
    /// 作品分类，由元数据源的类型标签派生。
    pub categories: Vec<Category>,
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
    /// 确认缺的集号；没有校验信息时为空。
    pub missing: Vec<u32>,
}

/// 一次运行。
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// 运行 ID。
    pub id: String,
    /// 所属媒体 ID；按片名临时建的任务为空。
    pub media_id: String,
    /// 媒体结构类型；电影没有季。
    pub kind: MediaKind,
    /// 任务标题；媒体还没进片库时用它兜底展示。
    pub title: String,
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
    /// 更新时间，Unix epoch 毫秒；用于排序与「几分钟前」。
    pub updated_at_ms: i64,
    /// 分集结果。
    pub items: Vec<RunItem>,
    /// 是否需要用户选择资源。
    pub candidates: Vec<Candidate>,
    /// 当前文件的传输进度；没有传输时为空。
    pub transfer: Option<TransferProgress>,
    /// 是否由追更自动触发。
    pub auto: bool,
}

/// 当前文件的传输进度。
///
/// 宿主按事件推送字节数与速率，界面用一条进度条表达；不再把每个字节事件追加到
/// 事件列表里——那是高频状态，不是「发生过的事」。
#[derive(Clone, Debug, PartialEq)]
pub struct TransferProgress {
    /// 正在处理的集号；电影或识别不出时为空。
    pub episode: Option<u32>,
    /// 已传输字节数。
    pub bytes: u64,
    /// 文件总字节数；未知时为空。
    pub total: Option<u64>,
    /// 当前速率，字节/秒。
    pub rate: Option<f64>,
    /// 当前阶段的中文名。
    pub phase: String,
}

impl TransferProgress {
    /// 进度比例 0..=1；总字节数未知时返回 `None`。
    pub fn ratio(&self) -> Option<f32> {
        let total = self.total.filter(|total| *total > 0)?;
        Some((self.bytes as f32 / total as f32).clamp(0.0, 1.0))
    }

    /// 「157.9 MiB / 1.14 GiB · 17.4 MiB/s」这样的一行说明。
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(episode) = self.episode {
            parts.push(format!("第 {episode} 集"));
        }
        parts.push(match self.total {
            Some(total) => format!("{} / {}", format_bytes(self.bytes), format_bytes(total)),
            None => format_bytes(self.bytes),
        });
        if let Some(rate) = self.rate.filter(|rate| *rate > 0.0) {
            parts.push(format!("{}/s", format_bytes(rate as u64)));
        }
        parts.push(self.phase.clone());
        parts.join(" · ")
    }
}

/// 把字节数写成人类可读的两位有效数字。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

impl Run {
    /// 集范围的紧凑展示：`第 3–5、9 集`；电影没有集，显示「正片」。
    pub fn episode_label(&self) -> String {
        if self.kind == MediaKind::Movie {
            return "正片".to_owned();
        }
        if self.episodes.is_empty() {
            return "全部集".to_owned();
        }
        format!("第 {} 集", format_episodes(&self.episodes))
    }

    /// 季号展示；电影没有季。
    pub fn season_label(&self) -> String {
        if self.kind == MediaKind::Movie || self.season == 0 {
            "电影".to_owned()
        } else {
            format!("第 {} 季", self.season)
        }
    }

    /// 带上季号的集号说明。多季作品必须写清是哪一季，避免「第 20 集」歧义。
    pub fn season_episodes_label(&self, episodes: &[u32]) -> String {
        if self.kind == MediaKind::Movie || self.season == 0 {
            format!("第 {} 集", format_episodes(episodes))
        } else {
            format!("第 {} 季第 {} 集", self.season, format_episodes(episodes))
        }
    }

    /// 已经入库的集数。
    pub fn done_episodes(&self) -> Vec<u32> {
        self.items
            .iter()
            .filter(|item| item.state == RunItemState::Done)
            .map(|item| item.episode)
            .collect()
    }

    /// 失败的集号。
    pub fn missing_episodes(&self) -> Vec<u32> {
        self.items
            .iter()
            .filter(|item| item.state == RunItemState::Failed)
            .map(|item| item.episode)
            .collect()
    }

    /// 「8/10 集已入库」；还没有分集结果时返回空。
    pub fn coverage_label(&self) -> String {
        if self.items.is_empty() {
            return String::new();
        }
        format!(
            "{}/{} 集已入库",
            self.done_episodes().len(),
            self.items.len()
        )
    }

    /// 与运行相关的当前说明：失败原因优先，其次宿主消息。
    pub fn detail_message(&self) -> String {
        if !self.message.is_empty() {
            return self.message.clone();
        }
        match self.status {
            RunStatus::Failed => "运行失败".to_owned(),
            RunStatus::Parked => "等待选择资源".to_owned(),
            RunStatus::Done => "已完成".to_owned(),
            _ => String::new(),
        }
    }

    /// 列表行用的短说明：去掉「方案「…」第 N 步（扩展）失败:」前缀。
    pub fn short_message(&self) -> String {
        let text = self.detail_message();
        let reason = text
            .split_once("失败: ")
            .or_else(|| text.split_once("失败："))
            .map(|(_, reason)| reason)
            .unwrap_or(&text);
        let mut clipped: String = reason.chars().take(40).collect();
        if reason.chars().count() > 40 {
            clipped.push('…');
        }
        clipped
    }

    /// 相对时间；时钟异常或没有时间戳时退回已格式化的字符串。
    pub fn updated_label(&self, now_ms: i64) -> String {
        if self.updated_at_ms <= 0 {
            return self.updated_at.clone();
        }
        relative_time(self.updated_at_ms, now_ms)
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

/// 运行事件流里的一条记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunEventEntry {
    /// 产生事件的运行 ID。
    pub run_id: String,
    /// 展示用媒体标题。
    pub title: String,
    /// 事件说明。
    pub message: String,
    /// 事件时间；宿主未提供时为空，由界面退回 `—`。
    pub at: String,
    /// 事件对应的运行状态。
    pub status: RunStatus,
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

/// 当前 Unix epoch 毫秒。界面用它把时间戳换成人能扫读的相对时间。
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// 相对时间：刚刚 / N 分钟前 / N 小时前 / N 天前。
///
/// 超过 7 天显示「很久以前」而不是编造日期：控制台没有本地时区格式化依赖，
/// 具体时间在运行抽屉里仍可通过事件顺序判断。
pub fn relative_time(epoch_ms: i64, now_ms: i64) -> String {
    let delta = now_ms.saturating_sub(epoch_ms);
    if delta < 60_000 {
        return "刚刚".to_owned();
    }
    let minutes = delta / 60_000;
    if minutes < 60 {
        return format!("{minutes} 分钟前");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours} 小时前");
    }
    let days = hours / 24;
    if days < 7 {
        return format!("{days} 天前");
    }
    "7 天前".to_owned()
}

/// 把集号集合按单次上限分页；空集合返回空。
pub fn paginate_episodes(episodes: &BTreeSet<u32>, page_size: usize) -> Vec<Vec<u32>> {
    if page_size == 0 {
        return Vec::new();
    }
    let numbers: Vec<u32> = episodes.iter().copied().collect();
    numbers.chunks(page_size).map(<[u32]>::to_vec).collect()
}
