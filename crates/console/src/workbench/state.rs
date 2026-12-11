//! 工作台里与界面无关的状态逻辑：标签历史、任务筛选与批量作用范围、时间与大小格式化。
//!
//! 这些函数不依赖 GPUI，便于在 `tests/workbench_state.rs` 里直接覆盖边界条件；
//! 视图只负责把结果画出来。

use std::{
    collections::{BTreeSet, VecDeque},
    rc::Rc,
};

use guyu_api::{RunStatus, TaskEvent, TaskRow, TransferDirection, TransferInfo, TransferPhase};
use time::{OffsetDateTime, UtcOffset};

/// 左侧任务列表的状态筛选。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TaskFilter {
    /// 全部任务。
    #[default]
    All,
    /// 排队中与运行中。
    Active,
    /// 等待人工选择。
    Parked,
    /// 失败或部分完成。
    Failed,
    /// 已完成。
    Done,
    /// 尚未入队的草稿。
    Draft,
}

impl TaskFilter {
    /// 筛选按钮的可见文案。
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Active => "进行中",
            Self::Parked => "等待选择",
            Self::Failed => "失败",
            Self::Done => "已完成",
            Self::Draft => "草稿",
        }
    }

    /// 右侧筛选栏使用的全部取值，顺序即渲染顺序。
    pub const ALL: [TaskFilter; 6] = [
        TaskFilter::All,
        TaskFilter::Draft,
        TaskFilter::Active,
        TaskFilter::Parked,
        TaskFilter::Failed,
        TaskFilter::Done,
    ];

    /// 该任务是否属于这个筛选。
    pub fn matches(self, row: &TaskRow) -> bool {
        match self {
            Self::All => true,
            Self::Active => matches!(row.status, RunStatus::Queued | RunStatus::Running),
            Self::Parked => row.status == RunStatus::Parked,
            Self::Failed => matches!(row.status, RunStatus::Failed | RunStatus::Partial),
            Self::Done => row.status == RunStatus::Done,
            Self::Draft => row.status == RunStatus::Draft,
        }
    }
}

/// 按筛选与搜索词过滤任务；结果保持传入顺序。
/// 解析草稿表单里的集号输入：`203`、`1-5`、`1-3,7`，也接受全角逗号和空白分隔。
/// 空输入表示不指定集号（剧集任务走自动补全）。
pub fn parse_episodes_input(raw: &str) -> Result<Vec<u32>, String> {
    let mut episodes = Vec::new();
    for part in raw
        .split([',', '，', '、', ' ', ';', '；'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        match part.split_once('-') {
            Some((start, end)) => {
                let start = parse_episode(start)?;
                let end = parse_episode(end)?;
                if start > end {
                    return Err(format!("集号区间 {start}-{end} 起点大于终点"));
                }
                if end - start >= 500 {
                    return Err("一次最多输入 500 集".to_string());
                }
                episodes.extend(start..=end);
            }
            None => episodes.push(parse_episode(part)?),
        }
    }
    episodes.sort_unstable();
    episodes.dedup();
    if episodes.len() > 100 {
        return Err("一次最多输入 100 集".to_string());
    }
    Ok(episodes)
}

/// 解析草稿表单里的季输入：留空表示不指定，宿主按第 1 季处理。
pub fn parse_season_input(raw: &str) -> Result<Option<u32>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let value: u32 = trimmed
        .parse()
        .map_err(|_| format!("季 {trimmed:?} 不是整数"))?;
    if !(1..=99).contains(&value) {
        return Err(format!("季号 {value} 超出 1 到 99"));
    }
    Ok(Some(value))
}

fn parse_episode(raw: &str) -> Result<u32, String> {
    let value: u32 = raw
        .trim()
        .parse()
        .map_err(|_| format!("集号 {raw:?} 不是整数"))?;
    if value > 9999 {
        return Err(format!("集号 {value} 超出 0 到 9999"));
    }
    Ok(value)
}

/// 按状态筛选和标题/ID 关键字过滤任务，保持传入顺序。
pub fn filter_tasks<'a>(rows: &'a [TaskRow], filter: TaskFilter, query: &str) -> Vec<&'a TaskRow> {
    let needle = query.trim().to_lowercase();
    rows.iter()
        .filter(|row| filter.matches(row))
        .filter(|row| {
            needle.is_empty()
                || row.title.to_lowercase().contains(&needle)
                || row.id.to_lowercase().contains(&needle)
        })
        .collect()
}

/// 右键作用范围：右键已勾选的行作用于整个勾选集，未勾选的行只作用于自己。
pub fn context_targets(selected: &BTreeSet<String>, clicked: &str) -> Vec<String> {
    if selected.contains(clicked) && selected.len() > 1 {
        selected.iter().cloned().collect()
    } else {
        vec![clicked.to_owned()]
    }
}

/// 所选任务里是否存在可重试的项（失败或部分完成）。
pub fn can_retry(rows: &[TaskRow], ids: &[String]) -> bool {
    ids.iter().any(|id| {
        rows.iter().any(|row| {
            &row.id == id && matches!(row.status, RunStatus::Failed | RunStatus::Partial)
        })
    })
}

/// 所选任务里是否存在可取消的项（非终态）。
pub fn can_cancel(rows: &[TaskRow], ids: &[String]) -> bool {
    ids.iter().any(|id| {
        rows.iter()
            .any(|row| &row.id == id && !row.status.is_terminal())
    })
}

/// 所选任务里是否存在可删除的项；删除只删记录，不影响产物。
pub fn can_delete(rows: &[TaskRow], ids: &[String]) -> bool {
    ids.iter().any(|id| rows.iter().any(|row| &row.id == id))
}

/// 一个标签指向的文档。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TabId {
    /// 任务详情。
    Task(String),
    /// 扩展详情。
    Extension(String),
    /// 扩展商店列表。
    Store,
    /// 商店扩展详情。
    StoreDetail(String),
}

impl TabId {
    /// 任务标签携带的任务 ID。
    pub fn task_id(&self) -> Option<&str> {
        match self {
            Self::Task(id) => Some(id),
            _ => None,
        }
    }
}

/// 文档标签集合与前进／后退历史。
#[derive(Debug, Default)]
pub struct TabSet {
    tabs: Vec<TabId>,
    active: Option<usize>,
    history: Vec<TabId>,
    history_index: isize,
}

impl TabSet {
    /// 空标签集合。
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前标签列表。
    pub fn tabs(&self) -> &[TabId] {
        &self.tabs
    }

    /// 当前激活标签的下标。
    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    /// 当前激活标签。
    pub fn active(&self) -> Option<&TabId> {
        self.active.and_then(|index| self.tabs.get(index))
    }

    /// 已打开标签数量。
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    /// 是否没有打开的标签。
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// 打开文档并激活；同一文档已经打开时只激活，不重复新建标签。返回是否新建了标签。
    pub fn open(&mut self, tab: TabId) -> bool {
        if let Some(index) = self.tabs.iter().position(|existing| existing == &tab) {
            self.activate(index);
            return false;
        }
        self.tabs.push(tab.clone());
        self.active = Some(self.tabs.len() - 1);
        self.record(&tab);
        true
    }

    /// 激活指定下标并记录历史。
    pub fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.active = Some(index);
        let tab = self.tabs[index].clone();
        self.record(&tab);
    }

    /// 关闭指定下标的标签，返回关闭后的激活下标。焦点落点由调用方决定。
    pub fn close(&mut self, index: usize) -> Option<usize> {
        if index >= self.tabs.len() {
            return self.active;
        }
        self.tabs.remove(index);
        match self.active {
            Some(active) if active > index => self.active = Some(active - 1),
            Some(active) if active == index => {
                self.active = if self.tabs.is_empty() {
                    None
                } else if index < self.tabs.len() {
                    Some(index)
                } else {
                    Some(index - 1)
                };
            }
            _ => {}
        }
        self.active
    }

    /// 关闭其他标签，只保留指定下标。
    pub fn close_other(&mut self, index: usize) {
        let Some(keep) = self.tabs.get(index).cloned() else {
            return;
        };
        self.tabs = vec![keep];
        self.active = Some(0);
        self.record(&self.tabs[0].clone());
    }

    /// 关闭指定下标右侧的全部标签。
    pub fn close_right(&mut self, index: usize) {
        if index + 1 < self.tabs.len() {
            self.tabs.truncate(index + 1);
        }
        if self.active.is_some_and(|active| active > index) {
            self.active = Some(index);
        }
    }

    /// 关闭全部标签。
    pub fn close_all(&mut self) {
        self.tabs.clear();
        self.active = None;
    }

    /// 是否可后退。
    pub fn can_back(&self) -> bool {
        self.find_in_history(-1).is_some()
    }

    /// 是否可前进。
    pub fn can_forward(&self) -> bool {
        self.find_in_history(1).is_some()
    }

    /// 后退到上一个仍打开着的文档。
    pub fn back(&mut self) -> bool {
        self.navigate(-1)
    }

    /// 前进到下一个仍打开着的文档。
    pub fn forward(&mut self) -> bool {
        self.navigate(1)
    }

    /// 标签被外部删除（例如任务被删除）时同步移除。
    pub fn remove(&mut self, tab: &TabId) {
        if let Some(index) = self.tabs.iter().position(|existing| existing == tab) {
            self.close(index);
        }
    }

    /// 用新的标签标题/身份替换旧标签，保留位置与激活状态。
    pub fn replace(&mut self, old: &TabId, new: TabId) {
        if let Some(index) = self.tabs.iter().position(|existing| existing == old) {
            if self.tabs.contains(&new) {
                self.close(index);
                return;
            }
            self.tabs[index] = new;
        }
    }

    fn record(&mut self, tab: &TabId) {
        if self.history.get(self.history_index as usize) == Some(tab) {
            return;
        }
        self.history
            .truncate(self.history_index.max(0) as usize + 1);
        self.history.push(tab.clone());
        self.history_index = self.history.len() as isize - 1;
    }

    fn find_in_history(&self, direction: isize) -> Option<usize> {
        if self.history_index < 0 {
            return None;
        }
        let mut index = self.history_index + direction;
        while index >= 0 && (index as usize) < self.history.len() {
            let tab = &self.history[index as usize];
            if let Some(position) = self.tabs.iter().position(|existing| existing == tab) {
                return Some(position);
            }
            index += direction;
        }
        None
    }

    fn navigate(&mut self, direction: isize) -> bool {
        if self.history_index < 0 {
            return false;
        }
        let mut index = self.history_index + direction;
        while index >= 0 && (index as usize) < self.history.len() {
            let tab = self.history[index as usize].clone();
            if let Some(position) = self.tabs.iter().position(|existing| existing == &tab) {
                self.history_index = index;
                self.active = Some(position);
                return true;
            }
            index += direction;
        }
        false
    }
}

/// 目录快照是否应替换当前状态：同一实例内只接受更大的修订号；
/// 宿主重启会更换实例号，新实例即使从修订号 1 开始也必须接受。
pub fn accept_catalog_snapshot(
    current: Option<&guyu_api::CatalogVersion>,
    incoming: &guyu_api::CatalogVersion,
) -> bool {
    current.is_none_or(|current| {
        current.instance_id != incoming.instance_id || incoming.revision > current.revision
    })
}

/// 把字节数格式化成便于阅读的单位。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 把宿主事件里的 Unix 毫秒时间格式化为本地 `YYYY-MM-DD HH:MM:SS`。
/// 取不到本地时区偏移时退回 UTC，并在末尾标注 `UTC`。
pub fn format_host_time(epoch_ms: i64) -> String {
    let seconds = epoch_ms.div_euclid(1000);
    let Ok(utc) = OffsetDateTime::from_unix_timestamp(seconds) else {
        return "—".to_owned();
    };
    if let Ok(offset) = UtcOffset::current_local_offset() {
        format_offset(utc.to_offset(offset))
    } else {
        format!("{} UTC", format_offset(utc))
    }
}

/// 只取宿主时间的 `HH:MM:SS`，用于日志列。
pub fn format_host_clock(epoch_ms: i64) -> String {
    let seconds = epoch_ms.div_euclid(1000);
    let Ok(utc) = OffsetDateTime::from_unix_timestamp(seconds) else {
        return "—".to_owned();
    };
    let local = UtcOffset::current_local_offset()
        .map(|offset| utc.to_offset(offset))
        .unwrap_or(utc);
    format!(
        "{:02}:{:02}:{:02}",
        local.hour(),
        local.minute(),
        local.second()
    )
}

/// 只取宿主时间的 `HH:MM`，用于任务列表行。
pub fn format_host_short(epoch_ms: i64) -> String {
    let seconds = epoch_ms.div_euclid(1000);
    let Ok(utc) = OffsetDateTime::from_unix_timestamp(seconds) else {
        return "—".to_owned();
    };
    let local = UtcOffset::current_local_offset()
        .map(|offset| utc.to_offset(offset))
        .unwrap_or(utc);
    format!("{:02}:{:02}", local.hour(), local.minute())
}

fn format_offset(value: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        value.year(),
        u8::from(value.month()),
        value.day(),
        value.hour(),
        value.minute(),
        value.second()
    )
}

/// 连接名称允许的最大可见字符数（按字素簇计）。
pub const MAX_CONNECTION_NAME_CHARS: usize = 32;

/// 服务器地址校验失败的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginError {
    /// 不是合法的 URL。
    Malformed,
    /// 只有 HTTP 与 HTTPS 可以连接。
    Scheme,
    /// 地址里不允许带用户名或密码。
    Credentials,
    /// 地址里不允许带查询参数。
    Query,
    /// 地址里不允许带片段。
    Fragment,
    /// 地址里不允许带路径。
    Path,
}

impl OriginError {
    /// 给用户看的说明。
    pub fn message(self) -> &'static str {
        match self {
            Self::Malformed => "请输入有效的服务器地址，例如 http://127.0.0.1:5266。",
            Self::Scheme => "服务器地址只支持 http:// 或 https://。",
            Self::Credentials => "服务器地址里不要包含用户名或密码。",
            Self::Query => "服务器地址里不要包含查询参数。",
            Self::Fragment => "服务器地址里不要包含 # 片段。",
            Self::Path => "服务器地址只填到端口为止，不要带路径。",
        }
    }
}

/// 解析并规范化服务器地址，只保留协议、主机与端口。
pub fn parse_connection_origin(raw: &str) -> Result<String, OriginError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OriginError::Malformed);
    }
    let url = url::Url::parse(trimmed).map_err(|_| OriginError::Malformed)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(OriginError::Scheme);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(OriginError::Credentials);
    }
    if url.query().is_some() {
        return Err(OriginError::Query);
    }
    if url.fragment().is_some() {
        return Err(OriginError::Fragment);
    }
    if !matches!(url.path(), "" | "/") {
        return Err(OriginError::Path);
    }
    Ok(url.origin().ascii_serialization())
}

/// 取地址里的主机名；地址非法时返回 `None`。
pub fn connection_host(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok()?;
    Some(url.host_str()?.to_owned())
}

/// 主机名是否是本机回环地址。
pub fn is_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

/// 名称的可见字符数（字素簇），用于长度上限。
pub fn connection_name_len(raw: &str) -> usize {
    use unicode_segmentation::UnicodeSegmentation as _;
    raw.graphemes(true).count()
}

/// 规范化连接名称：去掉首尾空白并做 NFKC 归一化。
pub fn normalize_connection_name(raw: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    raw.trim().nfkc().collect()
}

/// 判重用的键：规范化后再忽略大小写。
pub fn connection_name_key(raw: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    raw.nfkc().collect::<String>().to_lowercase()
}

/// 名称校验失败的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    /// 超过长度上限。
    TooLong,
    /// 本机已有同名连接。
    Duplicate,
}

impl NameProblem {
    /// 给用户看的说明。
    pub fn message(self) -> &'static str {
        match self {
            Self::TooLong => "连接名称不能超过 32 个可见字符。",
            Self::Duplicate => "本机已有同名连接，请换个名称，或清空后自动命名。",
        }
    }
}

/// 校验手填的连接名称。
pub fn validate_connection_name<'a>(
    raw: &str,
    other_names: impl Iterator<Item = &'a str>,
) -> Result<String, NameProblem> {
    let name = normalize_connection_name(raw);
    if connection_name_len(&name) > MAX_CONNECTION_NAME_CHARS {
        return Err(NameProblem::TooLong);
    }
    if name.is_empty() {
        return Ok(name);
    }
    let key = connection_name_key(&name);
    if other_names
        .into_iter()
        .any(|other| connection_name_key(other) == key)
    {
        return Err(NameProblem::Duplicate);
    }
    Ok(name)
}

/// 在已有名称集合里分配不重复的名称，必要时追加「 2」「 3」等后缀。
pub fn unique_connection_name<'a>(
    base: &str,
    other_names: impl Iterator<Item = &'a str> + Clone,
) -> String {
    let base = normalize_connection_name(base);
    if !name_taken(&base, other_names.clone()) {
        return base;
    }
    for index in 2.. {
        let suffix = format!(" {index}");
        let keep = MAX_CONNECTION_NAME_CHARS.saturating_sub(connection_name_len(&suffix));
        let stem: String = {
            use unicode_segmentation::UnicodeSegmentation as _;
            base.graphemes(true).take(keep).collect()
        };
        let candidate = format!("{stem}{suffix}");
        if !name_taken(&candidate, other_names.clone()) {
            return candidate;
        }
    }
    base
}

fn name_taken<'a>(name: &str, other_names: impl Iterator<Item = &'a str>) -> bool {
    let key = connection_name_key(name);
    other_names
        .into_iter()
        .any(|other| connection_name_key(other) == key)
}

/// 留空时自动取一个可读名称：本机地址优先「本机」，否则优先主机名，再不行用随机后缀。
pub fn auto_connection_name<'a>(
    origin: &str,
    other_names: impl Iterator<Item = &'a str> + Clone,
) -> String {
    let host = connection_host(origin).unwrap_or_default();
    let base = if is_loopback_host(&host) {
        "本机".to_owned()
    } else if !host.is_empty() && connection_name_len(&host) <= MAX_CONNECTION_NAME_CHARS {
        host
    } else {
        random_connection_name()
    };
    unique_connection_name(&base, other_names)
}

/// 8 位大写字母与数字组成的随机名称。
pub fn random_connection_name() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let bytes = uuid::Uuid::new_v4().into_bytes();
    bytes
        .iter()
        .take(8)
        .map(|byte| ALPHABET[*byte as usize % ALPHABET.len()] as char)
        .collect()
}

/// 日志事件的级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventLevel {
    /// 调试信息。
    Debug,
    /// 普通进度信息。
    Info,
    /// 需要注意但不阻断。
    Warn,
    /// 失败。
    Error,
}

impl EventLevel {
    /// 日志列里显示的级别文字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Debug => "调试",
            Self::Info => "信息",
            Self::Warn => "警告",
            Self::Error => "错误",
        }
    }
}

/// 日志视图的级别过滤。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LevelFilter {
    /// 全部级别。
    #[default]
    All,
    /// 警告与错误。
    Warn,
    /// 仅错误。
    Error,
}

impl LevelFilter {
    /// 是否保留该级别的事件。
    pub fn matches(self, level: EventLevel) -> bool {
        match self {
            Self::All => true,
            Self::Warn => matches!(level, EventLevel::Warn | EventLevel::Error),
            Self::Error => level == EventLevel::Error,
        }
    }

    /// 过滤按钮上的文字。
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Warn => "警告+",
            Self::Error => "错误",
        }
    }
}

/// 可以放进有界日志缓冲的记录：必须带会话内稳定且唯一的 ID。
pub trait LogRecord {
    /// 事件 ID。
    fn id(&self) -> u64;
}

/// 宿主任务事件。
#[derive(Clone, Debug)]
pub struct TaskLogEntry {
    /// 会话内稳定且唯一的事件 ID。
    pub id: u64,
    /// 宿主事件时间（Unix 毫秒）。
    pub at: i64,
    /// 关联任务。
    pub task_id: Option<String>,
    /// 级别。
    pub level: EventLevel,
    /// 正文。
    pub text: String,
    /// 该事件携带的结构化传输信息；日志按字段渲染，不从正文反解析。
    pub transfer: Option<TransferInfo>,
}

/// 字节数按 1024 换算为 MiB/GiB，与宿主的传输文案保持一致。
pub fn transfer_size_text(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB)
    }
}

/// 速率统一按 MiB/s 显示。
pub fn transfer_rate_text(rate: f64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    format!("{:.1} MiB/s", rate / MIB)
}

/// 按结构化字段渲染一条传输日志：方向、集号（或安全文件名）、字节与速率。
///
/// 电影或识别不出集号时显示文件名；总量未知时只显示已处理字节和可用速率。
/// 校验阶段按字节显示「已校验 X / Y」，不写速率。
pub fn format_transfer(info: &TransferInfo) -> String {
    let label = match info.episode {
        Some(episode) => format!("第 {episode} 集"),
        None => info.file_name.clone(),
    };
    let direction = match info.direction {
        TransferDirection::Download => "下载",
        TransferDirection::Upload => "上传",
    };
    match info.phase {
        TransferPhase::Sending => {
            let mut text = format!("{direction}{label} · {}", transfer_size_text(info.bytes));
            if let Some(total) = info.total {
                text.push_str(&format!(" / {}", transfer_size_text(total)));
            }
            if let Some(rate) = info.rate {
                text.push_str(&format!(" · {}", transfer_rate_text(rate)));
            }
            text
        }
        TransferPhase::Sent => match info.direction {
            TransferDirection::Upload => {
                format!("{label}上传数据已发送，正在核对远端文件")
            }
            TransferDirection::Download => format!("{label}下载数据已收完"),
        },
        TransferPhase::Verifying => {
            let mut text = format!("校验{label} · 已校验 {}", transfer_size_text(info.bytes));
            if let Some(total) = info.total {
                text.push_str(&format!(" / {}", transfer_size_text(total)));
            }
            text
        }
        TransferPhase::Done => match info.direction {
            TransferDirection::Upload => format!("{label}发布完成"),
            TransferDirection::Download => format!("{label}下载完成"),
        },
    }
}

impl LogRecord for TaskLogEntry {
    fn id(&self) -> u64 {
        self.id
    }
}

/// 这条事件是否值得写进日志。
///
/// 传输采样每秒一条，只更新底部面板与任务详情页的进度条；开始传输、数据发完、
/// 完成与失败仍然留痕。
pub fn should_log_event(event: &TaskEvent) -> bool {
    event.transfer.as_ref().is_none_or(|info| {
        !matches!(
            info.phase,
            TransferPhase::Sending | TransferPhase::Verifying
        )
    })
}

/// 传输百分比：总量未知时按 0 显示，收尾阶段按 100 显示；
/// 校验阶段按已校验字节占总量的比例计算。
pub fn transfer_percent(info: &TransferInfo) -> u8 {
    match info.phase {
        TransferPhase::Sent | TransferPhase::Done => 100,
        TransferPhase::Sending | TransferPhase::Verifying => info
            .total
            .filter(|total| *total > 0)
            .map(|total| (info.bytes.min(total) * 100 / total) as u8)
            .unwrap_or(0),
    }
}

/// 控制台记录的宿主事件（连接、目录快照、重载等）。
#[derive(Clone, Debug)]
pub struct HostLogEntry {
    /// 会话内稳定且唯一的事件 ID。
    pub id: u64,
    /// 事件时间（Unix 毫秒）。
    pub at: i64,
    /// 事件类别。
    pub kind: &'static str,
    /// 正文。
    pub text: String,
}

impl LogRecord for HostLogEntry {
    fn id(&self) -> u64 {
        self.id
    }
}

/// 有界日志缓冲：Id 单调递增，超出上限时从最旧一条开始淘汰。
#[derive(Debug)]
pub struct BoundedLog<T> {
    items: VecDeque<Rc<T>>,
    next_id: u64,
    revision: u64,
    capacity: usize,
}

impl<T> Default for BoundedLog<T> {
    fn default() -> Self {
        Self::with_capacity(2048)
    }
}

impl<T> BoundedLog<T> {
    /// 按给定上限创建缓冲。
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            items: VecDeque::new(),
            next_id: 1,
            revision: 0,
            capacity: capacity.max(1),
        }
    }

    /// 追加一条记录并返回它的事件 ID。
    pub fn push(&mut self, build: impl FnOnce(u64) -> T) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.items.push_back(Rc::new(build(id)));
        while self.items.len() > self.capacity {
            self.items.pop_front();
        }
        self.revision = self.revision.wrapping_add(1);
        id
    }

    /// 只保留满足条件的记录；有删除时修订号变化。
    pub fn retain(&mut self, mut keep: impl FnMut(&T) -> bool) {
        let before = self.items.len();
        self.items.retain(|entry| keep(entry));
        if self.items.len() != before {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// 清空缓冲；ID 继续递增，不会和旧记录重号。
    pub fn clear(&mut self) {
        if !self.items.is_empty() {
            self.items.clear();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// 当前保留的记录数。
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 上限。
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// 数据修订号：追加、淘汰或清空都会变化，用于判断视图缓存是否过期。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 按从旧到新顺序迭代。
    pub fn iter(&self) -> impl Iterator<Item = &Rc<T>> {
        self.items.iter()
    }

    /// 按从旧到新顺序取第 `index` 条。
    pub fn get(&self, index: usize) -> Option<&Rc<T>> {
        self.items.get(index)
    }
}

/// 锚点解析结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorOutcome {
    /// 锚点仍然存在，返回它在新索引里的位置。
    Found(usize),
    /// 锚点已被淘汰，应回到仍保留的最旧位置。
    Evicted,
    /// 没有锚点或视图为空。
    Missing,
}

/// 按稳定事件 ID 解析阅读锚点，而不是依赖旧下标。
pub fn resolve_anchor(ids: &[u64], anchor: Option<u64>) -> AnchorOutcome {
    let Some(anchor) = anchor else {
        return AnchorOutcome::Missing;
    };
    match ids.binary_search(&anchor) {
        Ok(index) => AnchorOutcome::Found(index),
        Err(_) if ids.is_empty() => AnchorOutcome::Missing,
        Err(_) => AnchorOutcome::Evicted,
    }
}

/// 按级别与任务过滤任务日志；`task` 为 `None` 时不过滤任务。
pub fn filter_task_log(
    log: &BoundedLog<TaskLogEntry>,
    level: LevelFilter,
    task: Option<&str>,
) -> Vec<Rc<TaskLogEntry>> {
    log.iter()
        .filter(|entry| level.matches(entry.level))
        .filter(|entry| match task {
            Some(task) => entry.task_id.as_deref() == Some(task),
            None => true,
        })
        .cloned()
        .collect()
}

/// 宿主事件不做级别过滤。
pub fn filter_host_log(log: &BoundedLog<HostLogEntry>) -> Vec<Rc<HostLogEntry>> {
    log.iter().cloned().collect()
}

/// 分页响应是否可以回写到当前列表。
///
/// 请求发出后连接可能切换、列表可能刷新，两件事都会让游标指向旧数据；
/// 只有连接代次与分页批次都没变时才能合并。
pub fn page_response_applies(
    request_generation: u64,
    request_epoch: u64,
    current_generation: u64,
    current_epoch: u64,
) -> bool {
    request_generation == current_generation && request_epoch == current_epoch
}

/// 下一页游标是否推进了。
///
/// `None` 表示已经到末尾，是一次正常推进（应停止继续加载）；只有宿主返回与请求
/// 相同的游标才算未推进，此时要停下并进入可重试错误态，避免对同一页反复请求。
pub fn cursor_advanced(previous: &str, next: Option<&str>) -> bool {
    match next {
        None => true,
        Some(next) => next != previous,
    }
}

/// 系统通知只对这些状态变化触发：任务结束或等待用户决策。
pub fn notify_status(status: guyu_api::RunStatus) -> Option<&'static str> {
    use guyu_api::RunStatus;
    match status {
        RunStatus::Done => Some("任务完成"),
        RunStatus::Failed | RunStatus::Partial => Some("任务失败"),
        RunStatus::Parked => Some("任务等待选择"),
        RunStatus::Draft | RunStatus::Queued | RunStatus::Running | RunStatus::Cancelled => None,
    }
}

/// 这次状态变化是否值得发系统通知。
///
/// `previous` 是上一次已知状态：相同状态不重复通知（重连回放会重发快照事件）；
/// `event_at` 早于本轮连接建立时间的事件属于历史同步，也不通知。
pub fn should_notify_status(
    previous: Option<guyu_api::RunStatus>,
    current: guyu_api::RunStatus,
    event_at: i64,
    session_started_at: i64,
) -> bool {
    previous != Some(current) && event_at >= session_started_at && notify_status(current).is_some()
}
