//! 工作台里与界面无关的状态逻辑：标签历史、任务筛选与批量作用范围、时间与大小格式化。
//!
//! 这些函数不依赖 GPUI，便于在 `tests/workbench_state.rs` 里直接覆盖边界条件；
//! 视图只负责把结果画出来。

use std::collections::BTreeSet;

use guyu_api::{RunStatus, TaskRow};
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
        }
    }

    /// 右侧筛选栏使用的全部取值，顺序即渲染顺序。
    pub const ALL: [TaskFilter; 5] = [
        TaskFilter::All,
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
        }
    }
}

/// 按筛选与搜索词过滤任务；结果保持传入顺序。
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
    /// 设置。
    Settings,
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
