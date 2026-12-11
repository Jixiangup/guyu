//! 桌面工作台：连接会话、任务／扩展目录、文档标签、底部面板、状态栏与命令面板。

use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::Duration,
};

#[cfg(not(target_arch = "wasm32"))]
use gpui_kit::TaskExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, KeyBinding, MouseButton, ParentElement as _, Pixels, Render, ScrollHandle,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    Subscription, Task, Window, actions,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, TitleBar,
        VirtualListScrollHandle,
        button::{Button, ButtonVariants as _},
        h_flex, h_resizable,
        input::{Input, InputContentType, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        resizable_panel,
        scroll::ScrollableElement as _,
        status_bar::StatusBar,
        v_flex, v_resizable, v_virtual_list,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use guyu_api::{
    CatalogVersion, CreateTaskRequest, MediaKind, MetadataStatus, RunStatus, TaskEvent,
    TaskMetadata, TaskRow, TransferDirection, TransferInfo, TransferPhase, UpdateTaskRequest,
};
use guyu_client::{Client, ExtensionCatalogSnapshot};
use std::{
    sync::OnceLock,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    extensions::Extensions,
    store::Store,
    task_detail::TaskDetail,
    workbench::theme::{
        BREADCRUMB_HEIGHT, CHECKBOX_SIZE, DOC_PADDING_BOTTOM, DOC_PADDING_TOP, DOC_PADDING_X,
        DOCK_DEFAULT_WIDTH, DOCK_HEAD_HEIGHT, DOCK_MAX_WIDTH, DOCK_MIN_WIDTH, FONT_BODY, FONT_META,
        FONT_ROW_TITLE, FONT_SMALL, FONT_TINY, LOG_LEVEL_WIDTH, LOG_TIME_WIDTH,
        PANEL_DEFAULT_HEIGHT, PANEL_HEAD_HEIGHT, ROW_THUMB_HEIGHT, ROW_THUMB_WIDTH,
        STATUSBAR_HEIGHT, TABBAR_HEIGHT, WorkbenchTheme,
    },
    workbench::{
        preferences,
        settings_window::{self, HostSnapshot},
        state::{
            AnchorOutcome, BoundedLog, EventLevel, HostLogEntry, LevelFilter, TabId, TabSet,
            TaskFilter, TaskLogEntry, can_cancel, can_delete, can_retry, context_targets,
            format_host_clock, format_host_short, format_transfer, parse_episodes_input,
            parse_season_input, resolve_anchor, should_log_event, transfer_percent,
            transfer_rate_text, transfer_size_text,
        },
    },
};

actions!([
    TogglePalette,
    ToggleLeftPanel,
    ToggleBottomPanel,
    GoBack,
    GoForward,
    RefreshDocument,
    CloseDocument,
    NewTaskShortcut,
    OpenSettings,
    DismissOverlay
]);

const DEFAULT_ORIGIN: &str = "http://127.0.0.1:5266";
const CONSOLE_TITLE: &str = "Guyu 控制台";
/// 任务列表每页条数：首屏与「加载更多」共用，不把宿主总量一次性拉完。
const TASK_PAGE_SIZE: usize = 100;
/// 左侧任务行的固定高度，供虚拟列表按行定位。
const TASK_ROW_HEIGHT: gpui_kit::Pixels = px(64.);
const EVENT_LIMIT: usize = 2000;

/// 日志面板诊断开关：设置 `GUYU_CONSOLE_LOG_METRICS=1` 时把每帧构建的行数打到 stderr。
fn static_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("GUYU_CONSOLE_LOG_METRICS").is_some())
}

/// 分页诊断开关：设置 `GUYU_CONSOLE_PAGE_TRACE=1` 时把分页请求与结果打到 stderr。
fn trace_tasks_page(message: String) {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if *ENABLED.get_or_init(|| std::env::var_os("GUYU_CONSOLE_PAGE_TRACE").is_some()) {
        eprintln!("[tasks-page] {message}");
    }
}

/// 游标只打印前 8 位，便于对照日志又不刷屏。
fn short_cursor(cursor: &str) -> String {
    cursor.chars().take(8).collect()
}

static LOG_ROWS_BUILT: AtomicU64 = AtomicU64::new(0);
static LOG_LIST_RENDERS: AtomicU64 = AtomicU64::new(0);
static LOG_FRAMES: AtomicU64 = AtomicU64::new(0);
static LOG_STARTED: OnceLock<std::time::Instant> = OnceLock::new();
const RECONNECT_DELAY: Duration = Duration::from_secs(2);
/// 主窗口的最小逻辑尺寸：低于它时侧栏、标签与状态栏会互相挤压。
const MAIN_WINDOW_MIN_SIZE: gpui_kit::Size<gpui_kit::Pixels> = gpui_kit::size(px(900.), px(640.));

use crate::workbench::connection::{ConnectionProfile as HostProfile, LaunchContext};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DockPane {
    Tasks,
    Extensions,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedState {
    Connecting,
    Live,
    Reconnecting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BottomTab {
    Log,
    CurrentTask,
    HostEvents,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BatchKind {
    Retry,
    Delete,
    Confirm(String),
}

/// 日志行的固定行高：虚拟列表只按可见区构建行，行高保持一致。
const LOG_ROW_HEIGHT: gpui_kit::Pixels = px(20.);

/// 虚拟列表视图的缓存键：视图、过滤条件与数据修订号。
#[derive(Clone, Debug, PartialEq, Eq)]
struct LogCacheKey {
    tab: BottomTab,
    level: LevelFilter,
    task: Option<String>,
    revision: u64,
}

/// 一行日志：任务事件或宿主事件。
#[derive(Clone)]
enum LogLine {
    Task(std::rc::Rc<TaskLogEntry>),
    Host(std::rc::Rc<HostLogEntry>),
}

impl LogLine {
    fn id(&self) -> u64 {
        match self {
            Self::Task(entry) => entry.id,
            Self::Host(entry) => entry.id,
        }
    }
}

/// 过滤后的可见行与尺寸表；只在数据或过滤条件变化时重建。
struct LogCache {
    key: LogCacheKey,
    lines: Vec<LogLine>,
    sizes: std::rc::Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>,
}

/// 缓存重建后要执行的滚动动作。
#[derive(Clone, Copy, Debug)]
enum ScrollCommand {
    /// 跟随最新：滚到底部。
    Bottom,
    /// 保持阅读锚点：滚到指定行。
    Item(usize),
}

struct BottomState {
    tab: Option<BottomTab>,
    level: Option<LevelFilter>,
    paused: bool,
    pending: usize,
    /// 是否跟随最新；翻看旧记录时为 false。
    follow: bool,
    /// 离开底部后新增的事件数。
    new_since_leave: usize,
    cache: Option<LogCache>,
    scroll_command: Option<ScrollCommand>,
    log_scroll: VirtualListScrollHandle,
    host_scroll: VirtualListScrollHandle,
}

impl Default for BottomState {
    fn default() -> Self {
        Self {
            tab: None,
            level: None,
            paused: false,
            pending: 0,
            follow: true,
            new_since_leave: 0,
            cache: None,
            scroll_command: None,
            log_scroll: VirtualListScrollHandle::new(),
            host_scroll: VirtualListScrollHandle::new(),
        }
    }
}

impl BottomState {
    fn tab(&self) -> BottomTab {
        self.tab.unwrap_or(BottomTab::Log)
    }

    fn level(&self) -> LevelFilter {
        self.level.unwrap_or(LevelFilter::All)
    }

    fn scroll(&self) -> &VirtualListScrollHandle {
        match self.tab() {
            BottomTab::HostEvents => &self.host_scroll,
            BottomTab::Log | BottomTab::CurrentTask => &self.log_scroll,
        }
    }
}

/// 左侧任务列表的缓存键：筛选、搜索与任务集合修订号。
#[derive(Clone, Debug, PartialEq, Eq)]
struct DockCacheKey {
    filter: TaskFilter,
    search: String,
    revision: u64,
}

/// 过滤后的任务下标与固定行高尺寸表，只在任务集合或过滤条件变化时重建。
struct DockCache {
    key: DockCacheKey,
    indices: Vec<usize>,
    sizes: std::rc::Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>,
}

/// 底部面板的实时传输状态：哪条任务、最近一次传输采样。
#[derive(Clone)]
struct LiveTransfer {
    task_id: String,
    info: TransferInfo,
}

struct Session {
    generation: u64,
    profile: HostProfile,
    client: Client,
    tasks: Vec<TaskRow>,
    /// 宿主返回的下一页游标；`None` 表示已经到末尾。
    next_cursor: Option<String>,
    /// 最近一条带传输信息的任务事件：底部面板用它画实时进度条，不再逐秒写日志。
    transfer: Option<LiveTransfer>,
    /// 是否正在加载下一页。
    loading_more: bool,
    /// 最近一次分页失败的原因；失败时保留 next_cursor，供「重试」请求同一页。
    load_more_error: Option<String>,
    /// 分页批次：刷新列表时递增，旧批次的分页响应不得回写。
    pagination_epoch: u64,
    /// 这一帧是否已经安排过预取，避免每帧重复排队。
    prefetch_pending: bool,
    /// 任务集合修订号：分页、推送、刷新、删除都会变化，用于任务列表缓存。
    tasks_revision: u64,
    dock_cache: Option<DockCache>,
    dock_scroll: VirtualListScrollHandle,
    /// 会话建立时间：用它区分「推送的新任务」与订阅时的历史快照事件。
    started_at: i64,
    /// 最近一次已知的任务状态：系统通知按真实状态变化去重。
    last_status: BTreeMap<String, guyu_api::RunStatus>,
    selected_tasks: BTreeSet<String>,
    dock: DockPane,
    filter: TaskFilter,
    search: Entity<InputState>,
    tabs: TabSet,
    tab_scroll: ScrollHandle,
    tab_focus: BTreeMap<TabId, FocusHandle>,
    task_docs: BTreeMap<String, Entity<TaskDetail>>,
    extensions: Entity<Extensions>,
    store: Entity<Store>,
    catalog: Option<CatalogVersion>,
    task_events: BoundedLog<TaskLogEntry>,
    host_events: BoundedLog<HostLogEntry>,
    bottom: BottomState,
    task_feed: FeedState,
    catalog_feed: FeedState,
    batch_busy: Option<BatchKind>,
    last_store_selection: Option<String>,
    notice: Option<(String, bool)>,
    task_stream: Option<Task<()>>,
    catalog_stream: Option<Task<()>>,
}

impl Session {
    fn task_by_id(&self, id: &str) -> Option<&TaskRow> {
        self.tasks.iter().find(|row| row.id == id)
    }

    fn active_task_id(&self) -> Option<&str> {
        self.tabs.active().and_then(TabId::task_id)
    }

    /// 合并一批任务（分页/刷新）：按 ID 去重，保留 `updated_at` 更新的那份，
    /// 排序与修订号只更新一次，避免逐条插入反复重排。
    fn merge_tasks(&mut self, rows: impl IntoIterator<Item = TaskRow>) {
        let mut changed = false;
        for row in rows {
            if let Some(existing) = self.tasks.iter_mut().find(|existing| existing.id == row.id) {
                if row.updated_at >= existing.updated_at {
                    *existing = row;
                    changed = true;
                }
            } else {
                self.tasks.push(row);
                changed = true;
            }
        }
        if changed {
            self.tasks.sort_unstable_by(|left, right| {
                right
                    .created_at
                    .cmp(&left.created_at)
                    .then_with(|| right.id.cmp(&left.id))
            });
            self.tasks_revision = self.tasks_revision.wrapping_add(1);
            self.dock_cache = None;
        }
    }

    fn upsert_task(&mut self, row: TaskRow) {
        self.last_status.insert(row.id.clone(), row.status);
        if row.status.is_terminal()
            && self
                .transfer
                .as_ref()
                .is_some_and(|live| live.task_id == row.id)
        {
            self.transfer = None;
        }
        if let Some(existing) = self.tasks.iter_mut().find(|existing| existing.id == row.id) {
            if row.updated_at >= existing.updated_at {
                *existing = row;
            }
        } else {
            self.tasks.push(row);
        }
        self.tasks.sort_unstable_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        self.tasks_revision = self.tasks_revision.wrapping_add(1);
        self.dock_cache = None;
    }

    fn push_task_event(&mut self, event: &TaskEvent, previous_metadata: Option<&TaskMetadata>) {
        // 传输采样每秒一条，写进日志只会刷屏；底部面板用进度条展示，日志只留阶段变化。
        if let Some(info) = event.transfer.clone() {
            self.transfer = Some(LiveTransfer {
                task_id: event.task_id.clone(),
                info,
            });
        } else if event.status.is_terminal()
            && self
                .transfer
                .as_ref()
                .is_some_and(|live| live.task_id == event.task_id)
        {
            self.transfer = None;
        }
        if !should_log_event(event) {
            return;
        }
        let Some((level, text)) = task_event_text(event, previous_metadata) else {
            return;
        };
        let task_id = event.task_id.clone();
        let at = event.at;
        let transfer = event.transfer.clone();
        self.task_events.push(move |id| TaskLogEntry {
            id,
            at,
            task_id: Some(task_id),
            level,
            text,
            transfer,
        });
        if self.bottom.paused {
            self.bottom.pending += 1;
        } else if !self.bottom.follow {
            self.bottom.new_since_leave += 1;
        }
    }

    fn push_host_event(&mut self, at: i64, kind: &'static str, text: String) {
        self.host_events
            .push(move |id| HostLogEntry { id, at, kind, text });
        if self.bottom.paused {
            self.bottom.pending += 1;
        } else if !self.bottom.follow {
            self.bottom.new_since_leave += 1;
        }
    }
}

/// 把一条任务事件渲染成日志；没有值得记录的变化时返回 `None`。
///
/// 草稿的元数据查询会连续推送多条事件，逐条写成「草稿 · 0%」只会刷屏；
/// 这里只保留元数据状态真正变化的那些，以及任务本身的进度与阶段变化。
fn task_event_text(
    event: &TaskEvent,
    previous_metadata: Option<&TaskMetadata>,
) -> Option<(EventLevel, String)> {
    // 传输事件按结构化字段渲染：集号、字节与速率都来自同一个事件，不解析文案。
    if let Some(transfer) = &event.transfer {
        return Some((EventLevel::Info, format_transfer(transfer)));
    }
    if let Some(error) = &event.error {
        return Some((EventLevel::Error, error.clone()));
    }
    if let Some(message) = &event.message {
        let level = match event.status {
            RunStatus::Failed | RunStatus::Partial => EventLevel::Warn,
            _ => EventLevel::Info,
        };
        return Some((level, message.clone()));
    }
    if !event.candidates.is_empty() {
        return Some((
            EventLevel::Warn,
            format!("等待选择资源：{} 个候选", event.candidates.len()),
        ));
    }
    let label = status_label(event.status);
    if let Some(metadata) = &event.metadata
        && previous_metadata != Some(metadata)
    {
        let (level, text) = match metadata.status {
            MetadataStatus::Idle => return None,
            MetadataStatus::Loading => (EventLevel::Info, "正在查询元数据".to_owned()),
            MetadataStatus::Matched => (
                EventLevel::Info,
                format!("元数据已匹配《{}》", metadata.matched_title),
            ),
            MetadataStatus::NoMatch => (EventLevel::Warn, "元数据没有匹配".to_owned()),
            MetadataStatus::NoExtension => (EventLevel::Warn, "没有可用的元数据扩展".to_owned()),
            MetadataStatus::Failed => (
                EventLevel::Warn,
                format!(
                    "元数据查询失败：{}",
                    metadata.error.as_deref().unwrap_or("未知原因")
                ),
            ),
        };
        return Some((level, format!("{label} · {text}")));
    }
    if let Some(step) = &event.step_label
        && !step.is_empty()
    {
        return Some((
            EventLevel::Info,
            format!("{label} · {}% · {step}", event.progress),
        ));
    }
    if event.status == RunStatus::Draft {
        return None;
    }
    Some((EventLevel::Info, format!("{label} · {}%", event.progress)))
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}

fn status_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Draft => "草稿",
        RunStatus::Queued => "排队中",
        RunStatus::Running => "运行中",
        RunStatus::Parked => "等待选择",
        RunStatus::Partial => "部分完成",
        RunStatus::Done => "已完成",
        RunStatus::Failed => "失败",
        RunStatus::Cancelled => "已取消",
    }
}

/// 任务详情里的「在底部面板查看活动」回调。
type ActivityCallback = Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ManagerMode {
    /// 连接列表：选择、测试、编辑、移除。
    List,
    /// 添加或编辑表单；`Some` 表示编辑已有记录。
    Form(Option<u64>),
}

struct ManagerState {
    open: bool,
    mode: ManagerMode,
    /// 列表里选中的连接；与当前连接分开。
    selected: Option<u64>,
    name: Entity<InputState>,
    origin: Entity<InputState>,
    key: Entity<InputState>,
    error: Option<String>,
    feedback: Option<(String, bool)>,
    /// 正在测试的连接。
    testing: Option<u64>,
    /// 测试、连接或校验进行中，禁用列表操作。
    busy: bool,
}

struct PaletteState {
    open: bool,
    input: Entity<InputState>,
    selected: usize,
}

struct NewTaskState {
    open: bool,
    title: Entity<InputState>,
    season: Entity<InputState>,
    episode: Entity<InputState>,
    share_url: Entity<InputState>,
    profile: Entity<InputState>,
    /// 空表示由宿主按片名推断媒体类型。
    kind: Option<MediaKind>,
    error: Option<String>,
    busy: bool,
}

#[derive(Clone, Debug)]
enum ConfirmAction {
    SwitchProfile(u64),
    Batch(BatchKind, Vec<String>),
}

struct ConfirmState {
    title: SharedString,
    body: SharedString,
    action: ConfirmAction,
}

pub(crate) struct WorkbenchApp {
    focus_handle: FocusHandle,
    profiles: Vec<HostProfile>,
    active_profile: Option<u64>,
    next_profile_id: u64,
    next_session_generation: u64,
    session: Option<Session>,
    connecting: Option<u64>,
    connection_task: Option<Task<()>>,
    connection_error: Option<String>,
    manager: ManagerState,
    palette: PaletteState,
    new_task: NewTaskState,
    confirm: Option<ConfirmState>,
    notice: Option<(String, bool)>,
    left_visible: bool,
    bottom_visible: bool,
    background_tasks: Vec<Task<()>>,
    /// 一帧内只合并通知一次，避免高频日志事件逐条重绘整个工作台。
    render_scheduled: bool,
    /// 系统通知点击后待打开的任务；在下次渲染时打开标签。
    pending_open_task: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchApp {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let launch = if cx.has_global::<LaunchContext>() {
            cx.global::<LaunchContext>().clone()
        } else {
            LaunchContext::default()
        };
        let profiles: Vec<HostProfile> = launch.profiles;
        let initial = launch.initial;
        let origin_default = profiles
            .first()
            .map(|profile| profile.origin.clone())
            .unwrap_or_else(|| DEFAULT_ORIGIN.to_owned());

        let manager = ManagerState {
            open: false,
            mode: ManagerMode::List,
            selected: None,
            name: cx.new(|cx| InputState::new(window, cx)),
            origin: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DEFAULT_ORIGIN)
                    .default_value(origin_default.clone())
            }),
            key: cx.new(|cx| InputState::new(window, cx).masked(true)),
            error: None,
            feedback: None,
            testing: None,
            busy: false,
        };
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索任务、扩展或运行命令"));
        let new_task = NewTaskState {
            open: false,
            title: cx.new(|cx| InputState::new(window, cx).placeholder("例如：葬送的芙莉莲")),
            season: cx.new(|cx| InputState::new(window, cx).placeholder("选填，如 7（第七季）")),
            episode: cx.new(|cx| InputState::new(window, cx).placeholder("选填，如 203 或 1-5,7")),
            share_url: cx.new(|cx| {
                InputState::new(window, cx).placeholder("选填，https://pan.quark.cn/s/…")
            }),
            profile: cx
                .new(|cx| InputState::new(window, cx).placeholder("选填，方案名（默认方案）")),
            kind: None,
            error: None,
            busy: false,
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let next_profile_id = profiles
            .iter()
            .map(|profile| profile.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let mut app = Self {
            focus_handle,
            profiles,
            active_profile: None,
            next_profile_id,
            next_session_generation: 1,
            session: None,
            connecting: None,
            connection_task: None,
            connection_error: None,
            manager,
            palette: PaletteState {
                open: false,
                input: palette_input,
                selected: 0,
            },
            new_task,
            confirm: None,
            notice: None,
            left_visible: true,
            bottom_visible: true,
            background_tasks: Vec::new(),
            render_scheduled: false,
            pending_open_task: None,
            _subscriptions: Vec::new(),
        };

        let subscriptions = [&app.manager.name, &app.manager.origin, &app.manager.key]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |view, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => view.submit_profile(window, cx),
                    InputEvent::Change => {
                        view.manager.error = None;
                        cx.notify();
                    }
                    InputEvent::Focus | InputEvent::Blur => {}
                })
            })
            .collect();
        app._subscriptions = subscriptions;

        let palette_input = app.palette.input.clone();
        let palette_subscription = cx.subscribe_in(
            &palette_input,
            window,
            |view, _, event, window, cx| match event {
                InputEvent::Change => {
                    view.palette.selected = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => view.run_palette_index(window, cx),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        app._subscriptions.push(palette_subscription);

        let new_task_title = app.new_task.title.clone();
        let title_subscription =
            cx.subscribe_in(&new_task_title, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.submit_new_task(window, cx);
                }
            });
        app._subscriptions.push(title_subscription);
        let new_task_episode = app.new_task.episode.clone();
        let episode_subscription =
            cx.subscribe_in(&new_task_episode, window, |view, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.submit_new_task(window, cx);
                }
            });
        app._subscriptions.push(episode_subscription);

        // 跟随系统配色：系统外观变化时按本机偏好重新解析主题。
        let appearance_subscription = window.observe_window_appearance(|window, cx| {
            preferences::sync_system_appearance(Some(window), cx);
        });
        app._subscriptions.push(appearance_subscription);

        if let Some(profile_id) = initial {
            cx.defer_in(window, move |view, window, cx| {
                view.connect_profile(profile_id, window, cx);
            });
        }
        app
    }

    fn profile(&self, id: u64) -> Option<&HostProfile> {
        self.profiles.iter().find(|profile| profile.id == id)
    }

    fn connect_profile(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(id).cloned() else {
            return;
        };
        let client = match Client::new(&profile.origin, &profile.api_key) {
            Ok(client) => client,
            Err(error) => {
                self.connection_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.connecting = Some(id);
        self.connection_error = None;
        self.notice = None;
        self.session = None;
        self.active_profile = None;
        let generation = self.next_generation();
        let attempt = cx.spawn_in(window, async move |view, cx| {
            let result = client.list_tasks_page(TASK_PAGE_SIZE, None).await;
            if view
                .update_in(cx, |view, window, cx| {
                    if view.connecting != Some(id) {
                        return;
                    }
                    match result {
                        Ok(page) => {
                            view.connecting = None;
                            view.connection_task = None;
                            view.active_profile = Some(id);
                            view.install_session(
                                window,
                                cx,
                                profile.clone(),
                                generation,
                                client,
                                page.items,
                                page.next_cursor,
                            );
                            if view.manager.open {
                                view.manager.open = false;
                                view.manager.busy = false;
                                view.manager.mode = ManagerMode::List;
                                view.manager.selected = Some(id);
                            }
                            settings_window::sync_open(cx);
                        }
                        Err(error) => {
                            view.connecting = None;
                            view.connection_task = None;
                            view.connection_error =
                                Some(format!("无法连接 {}：{error}", profile.origin));
                            view.manager.selected = Some(id);
                            if view.manager.open {
                                view.manager.busy = false;
                                view.manager.feedback =
                                    Some((format!("连接失败：{error} 原连接未改变。"), false));
                            }
                            cx.notify();
                        }
                    }
                })
                .is_err()
            {
                tracing::debug!("连接结果到达时控制台窗口已关闭");
            }
        });
        self.connection_task = Some(attempt);
        cx.notify();
    }

    fn next_generation(&mut self) -> u64 {
        let generation = self.next_session_generation.max(1);
        self.next_session_generation = generation.wrapping_add(1).max(1);
        generation
    }

    #[allow(clippy::too_many_arguments)]
    fn install_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        profile: HostProfile,
        generation: u64,
        client: Client,
        rows: Vec<TaskRow>,
        next_cursor: Option<String>,
    ) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索任务"));
        let extensions = cx.new(|_| Extensions::new(client.clone()));
        extensions.update(cx, |extensions, cx| extensions.set_document_mode(true, cx));
        let store = cx.new(|cx| Store::new(cx, client.clone(), extensions.clone()));
        let mut session = Session {
            generation,
            profile,
            client: client.clone(),
            tasks: rows,
            next_cursor,
            transfer: None,
            loading_more: false,
            load_more_error: None,
            pagination_epoch: 0,
            prefetch_pending: false,
            tasks_revision: 0,
            dock_cache: None,
            dock_scroll: VirtualListScrollHandle::new(),
            started_at: now_millis(),
            last_status: BTreeMap::new(),
            selected_tasks: BTreeSet::new(),
            dock: DockPane::Tasks,
            filter: TaskFilter::All,
            search: search.clone(),
            tabs: TabSet::new(),
            tab_scroll: ScrollHandle::new(),
            tab_focus: BTreeMap::new(),
            task_docs: BTreeMap::new(),
            extensions: extensions.clone(),
            store: store.clone(),
            catalog: None,
            task_events: BoundedLog::with_capacity(EVENT_LIMIT),
            host_events: BoundedLog::with_capacity(EVENT_LIMIT),
            bottom: BottomState::default(),
            task_feed: FeedState::Connecting,
            catalog_feed: FeedState::Connecting,
            batch_busy: None,
            last_store_selection: None,
            notice: None,
            task_stream: None,
            catalog_stream: None,
        };
        session.tasks.sort_unstable_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        session.tasks_revision = session.tasks_revision.wrapping_add(1);
        for row in &session.tasks {
            session.last_status.insert(row.id.clone(), row.status);
        }
        session.push_host_event(
            now_millis(),
            "connection",
            format!("已连接 {}", session.profile.origin),
        );
        self.session = Some(session);

        let search_subscription = cx.subscribe_in(&search, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self._subscriptions.push(search_subscription);
        let store_subscription = cx.observe(&store, |view, store, cx| {
            view.sync_store_selection(store, cx);
        });
        self._subscriptions.push(store_subscription);

        self.start_streams(window, cx);
        if let Some(first) = self
            .session
            .as_ref()
            .and_then(|session| session.tasks.first().map(|row| row.id.clone()))
        {
            self.open_tab(TabId::Task(first), window, cx);
        }
        cx.notify();
    }

    fn sync_store_selection(&mut self, store: Entity<Store>, cx: &mut Context<Self>) {
        let selection = store.read(cx).selected().map(str::to_owned);
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.last_store_selection == selection {
            return;
        }
        let previous = session.last_store_selection.clone();
        session.last_store_selection = selection.clone();
        if let Some(name) = selection {
            let tab = TabId::StoreDetail(name.clone());
            if session.tabs.active() != Some(&tab) {
                session.tabs.open(tab);
            }
        } else if let Some(previous) = previous {
            session.tabs.remove(&TabId::StoreDetail(previous));
            if session.tabs.active().is_none() {
                session.tabs.open(TabId::Store);
            }
        }
        cx.notify();
    }

    fn start_streams(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let generation = session.generation;
        let client = session.client.clone();
        let task_stream = Self::spawn_task_stream(window, cx, generation, client.clone());
        let catalog_stream = Self::spawn_catalog_stream(window, cx, generation, client);
        if let Some(session) = self.session.as_mut() {
            session.task_stream = Some(task_stream);
            session.catalog_stream = Some(catalog_stream);
        }
    }

    fn spawn_task_stream(
        window: &mut Window,
        cx: &mut Context<Self>,
        generation: u64,
        client: Client,
    ) -> Task<()> {
        cx.spawn_in(window, async move |view, cx| {
            let mut delay = Duration::from_secs(1);
            loop {
                let failure = match client.subscribe_tasks().await {
                    Ok(mut subscription) => {
                        if view
                            .update_in(cx, |view, _, cx| {
                                view.set_task_feed(generation, FeedState::Live, cx);
                            })
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            match subscription.next().await {
                                Ok(event) => {
                                    delay = Duration::from_secs(1);
                                    let known = view
                                        .update_in(cx, |view, window, cx| {
                                            view.on_task_event(generation, &event, window, cx)
                                        })
                                        .unwrap_or(true);
                                    // 只有订阅之后才发生的未知任务事件才值得补详情：
                                    // 订阅时的历史快照可能一次带上几百条旧任务，逐条 GET 会把
                                    // 分页列表一次性拉满，违背按页加载的约定。
                                    let is_fresh_event = view
                                        .read_with(cx, |view, _| {
                                            view.session.as_ref().is_some_and(|session| {
                                                event.at >= session.started_at.saturating_sub(5_000)
                                            })
                                        })
                                        .unwrap_or(false);
                                    let needs_details = !known && is_fresh_event;
                                    if needs_details
                                        && let Ok(row) = client.get_task(&event.task_id).await
                                        && view
                                            .update_in(cx, |view, _, cx| {
                                                view.on_task_row(generation, row, cx);
                                            })
                                            .is_err()
                                    {
                                        return;
                                    }
                                }
                                Err(error) => break error,
                            }
                        }
                    }
                    Err(error) => error,
                };
                if view
                    .update_in(cx, |view, window, cx| {
                        view.set_task_feed(generation, FeedState::Reconnecting, cx);
                        if let Some(session) = view.session.as_mut()
                            && session.generation == generation
                        {
                            session.push_host_event(
                                now_millis(),
                                "task_stream",
                                format!("任务事件流断开，正在重连：{failure}"),
                            );
                        }
                        // 宿主重启或网络切换时目录 SSE 可能停在旧连接上；任务流重连后
                        // 一并重订阅目录，保证控制台拿到新实例的完整目录快照。
                        view.restart_catalog_stream(window, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
                if let Ok(page) = client.list_tasks_page(TASK_PAGE_SIZE, None).await
                    && view
                        .update_in(cx, |view, _, cx| {
                            if let Some(session) = view.session.as_mut()
                                && session.generation == generation
                            {
                                for row in page.items {
                                    session.upsert_task(row);
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                {
                    return;
                }
            }
        })
    }

    fn spawn_catalog_stream(
        window: &mut Window,
        cx: &mut Context<Self>,
        generation: u64,
        client: Client,
    ) -> Task<()> {
        cx.spawn_in(window, async move |view, cx| {
            loop {
                let failure = match client.subscribe_extension_catalog().await {
                    Ok(mut subscription) => {
                        if view
                            .update_in(cx, |view, _, cx| {
                                if let Some(session) = view.session.as_mut()
                                    && session.generation == generation
                                {
                                    session.catalog_feed = FeedState::Live;
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            match subscription.next().await {
                                Ok(snapshot) => {
                                    if view
                                        .update_in(cx, |view, window, cx| {
                                            view.on_catalog_snapshot(
                                                generation, snapshot, window, cx,
                                            );
                                        })
                                        .is_err()
                                    {
                                        return;
                                    }
                                }
                                Err(error) => break error,
                            }
                        }
                    }
                    Err(error) => error,
                };
                if view
                    .update_in(cx, |view, _, cx| {
                        if let Some(session) = view.session.as_mut()
                            && session.generation == generation
                        {
                            session.catalog_feed = FeedState::Reconnecting;
                            session.push_host_event(
                                now_millis(),
                                "catalog_stream",
                                format!("扩展目录订阅断开，正在重连：{failure}"),
                            );
                        }
                        let extensions = view
                            .session
                            .as_ref()
                            .filter(|session| session.generation == generation)
                            .map(|session| session.extensions.clone());
                        if let Some(extensions) = extensions {
                            extensions.update(cx, |extensions, cx| {
                                extensions.catalog_reconnecting(&failure, cx);
                            });
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(RECONNECT_DELAY).await;
            }
        })
    }

    fn restart_catalog_stream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let generation = session.generation;
        let client = session.client.clone();
        session.catalog_stream = None;
        session.catalog_feed = FeedState::Connecting;
        let stream = Self::spawn_catalog_stream(window, cx, generation, client);
        if let Some(session) = self.session.as_mut() {
            session.catalog_stream = Some(stream);
        }
        cx.notify();
    }

    fn set_task_feed(&mut self, generation: u64, feed: FeedState, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut()
            && session.generation == generation
        {
            session.task_feed = feed;
            cx.notify();
        }
    }

    fn on_task_event(
        &mut self,
        generation: u64,
        event: &TaskEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (known, watched) = {
            let Some(session) = self.session.as_mut() else {
                return false;
            };
            if session.generation != generation {
                return false;
            }
            let previous_metadata = session
                .task_by_id(&event.task_id)
                .and_then(|row| row.metadata.clone());
            session.push_task_event(event, previous_metadata.as_ref());
            let previous = session
                .last_status
                .insert(event.task_id.clone(), event.status);
            let watched = crate::workbench::state::should_notify_status(
                previous,
                event.status,
                event.at,
                session.started_at,
            );
            let known =
                if let Some(row) = session.tasks.iter_mut().find(|row| row.id == event.task_id) {
                    row.apply_event(event);
                    true
                } else {
                    false
                };
            if let Some(doc) = session.task_docs.get(&event.task_id).cloned()
                && let Some(row) = session.task_by_id(&event.task_id).cloned()
            {
                doc.update(cx, |doc, cx| doc.apply_row(row, cx));
            }
            (known, watched)
        };
        if watched {
            let event = event.clone();
            self.notify_task_status(generation, &event, window, cx);
        }
        self.schedule_render(window, cx);
        known
    }

    /// 任务进入结束或等待选择状态时投递系统通知。
    ///
    /// 只投递系统通道：同一条事件不再额外弹应用内 toast，避免一次操作两份提示。
    /// 通知标题只含任务标题与集数，不含地址、凭据或内部路径；点击后只有当前连接
    /// 仍是同一个会话时才打开该任务。
    fn notify_task_status(
        &mut self,
        generation: u64,
        event: &TaskEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !crate::workbench::preferences::preferences(cx).system_notifications {
            return;
        }
        let Some(label) = crate::workbench::state::notify_status(event.status) else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if session.generation != generation {
            return;
        }
        let Some(row) = session.task_by_id(&event.task_id).cloned() else {
            return;
        };
        let message = match row.episodes.as_slice() {
            [episode] => format!("{} · 第 {episode} 集", row.title),
            [first, .., last] => format!("{} · 第 {first}–{last} 集", row.title),
            [] => row.title.clone(),
        };
        let weak = cx.entity().downgrade();
        let task_id = event.task_id.clone();
        let note_weak = weak.clone();
        let note_task_id = task_id.clone();
        let note = gpui_kit::component::notification::Notification::new()
            .id1::<TaskStatusNotice>(format!("{generation}:{task_id}"))
            .title(label.to_owned())
            .message(message)
            .system()
            .on_click(move |_, window, cx| {
                let weak = note_weak.clone();
                let task_id = note_task_id.clone();
                window.activate_window();
                // on_click 只拿到 App，切回视图上下文后再打开任务。
                cx.defer(move |cx| {
                    if let Err(error) = weak.update(cx, |view, cx| {
                        view.open_task_from_notification(generation, &task_id, cx);
                    }) {
                        tracing::debug!(%error, "任务通知点击时控制台已关闭");
                    }
                });
            });
        gpui_kit::component::WindowExt::push_notification(window, note, cx);
    }

    /// 打开通知点名的任务；只接受与通知同一会话代次的任务，切换宿主后不再生效。
    fn open_task_from_notification(
        &mut self,
        generation: u64,
        task_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if session.generation != generation || session.task_by_id(task_id).is_none() {
            return;
        }
        self.pending_open_task = Some(task_id.to_owned());
        cx.notify();
    }

    fn schedule_render(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.render_scheduled {
            return;
        }
        self.render_scheduled = true;
        cx.defer_in(window, |view, _window, cx| {
            view.render_scheduled = false;
            cx.notify();
        });
    }

    fn on_task_row(&mut self, generation: u64, row: TaskRow, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.generation != generation {
            return;
        }
        let id = row.id.clone();
        session.upsert_task(row.clone());
        if let Some(doc) = session.task_docs.get(&id).cloned() {
            doc.update(cx, |doc, cx| doc.apply_row(row, cx));
        }
        cx.notify();
    }

    fn on_catalog_snapshot(
        &mut self,
        generation: u64,
        snapshot: ExtensionCatalogSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.generation != generation {
            return;
        }
        if !crate::workbench::state::accept_catalog_snapshot(
            session.catalog.as_ref(),
            &snapshot.version(),
        ) {
            return;
        }
        let version = snapshot.version();
        session.catalog = Some(version.clone());
        session.catalog_feed = FeedState::Live;
        let summary = format!(
            "目录快照 instance={} revision={} · {} 个扩展",
            &version.instance_id[..version.instance_id.len().min(8)],
            version.revision,
            snapshot.extensions.len()
        );
        session.push_host_event(now_millis(), "catalog", summary);
        let extensions = session.extensions.clone();
        extensions.update(cx, |extensions, cx| {
            extensions.apply_catalog_snapshot(snapshot, window, cx);
        });
        cx.notify();
    }
}

impl WorkbenchApp {
    fn activity_callback(&self, cx: &mut Context<Self>, generation: u64) -> ActivityCallback {
        let weak = cx.entity().downgrade();
        Rc::new(move |_window, cx| {
            if let Some(entity) = weak.upgrade() {
                entity.update(cx, |view, cx| {
                    if view
                        .session
                        .as_ref()
                        .is_some_and(|session| session.generation == generation)
                    {
                        if let Some(session) = view.session.as_mut() {
                            session.bottom.tab = Some(BottomTab::CurrentTask);
                        }
                        view.bottom_visible = true;
                        cx.notify();
                    }
                });
            }
        })
    }

    fn open_tab(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let generation = session.generation;
        let client = session.client.clone();
        match &tab {
            TabId::Task(id) => {
                let exists = self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.task_docs.contains_key(id));
                if !exists {
                    let callback = self.activity_callback(cx, generation);
                    let id = id.clone();
                    let doc = cx.new(|cx| {
                        TaskDetail::new(window, cx, client.clone(), id.clone(), callback)
                    });
                    if let Some(session) = self.session.as_mut() {
                        session.task_docs.insert(id, doc);
                    }
                }
            }
            TabId::Extension(id) => {
                let extensions = self.session.as_ref().map(|s| s.extensions.clone());
                if let Some(extensions) = extensions {
                    let id = id.clone();
                    extensions.update(cx, |extensions, cx| {
                        extensions.select(id, window, cx);
                    });
                }
            }
            TabId::Store => {}
            TabId::StoreDetail(name) => {
                let store = self.session.as_ref().map(|s| s.store.clone());
                if let Some(store) = store {
                    let name = name.clone();
                    store.update(cx, |store, cx| store.select(&name, cx));
                }
            }
        }
        if let Some(session) = self.session.as_mut() {
            session.tabs.open(tab);
        }
        cx.notify();
    }

    fn activate_tab_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self
            .session
            .as_ref()
            .and_then(|session| session.tabs.tabs().get(index).cloned());
        if let Some(tab) = tab {
            self.open_tab(tab, window, cx);
        }
    }

    fn sync_active_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self
            .session
            .as_ref()
            .and_then(|session| session.tabs.active().cloned());
        if let Some(tab) = tab {
            self.open_tab(tab, window, cx);
        }
    }

    fn close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let Some(tab) = session.tabs.tabs().get(index).cloned() else {
            return;
        };
        session.tabs.close(index);
        if let TabId::Task(id) = &tab {
            session.task_docs.remove(id);
        }
        if let TabId::StoreDetail(_) = &tab {
            let store = session.store.clone();
            store.update(cx, |store, cx| store.clear_selection(cx));
        }
        let next = session.tabs.active_index();
        if let Some(next) = next {
            session.tabs.activate(next);
        }
        self.sync_active_document(window, cx);
        self.focus_active_tab(window, cx);
        cx.notify();
    }

    fn focus_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.session.as_ref().and_then(|session| {
            session
                .tabs
                .active()
                .and_then(|tab| session.tab_focus.get(tab).cloned())
        });
        match handle {
            Some(handle) => handle.focus(window, cx),
            None => self.focus_handle.focus(window, cx),
        }
    }

    fn close_other_tabs(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let keep = session.tabs.tabs().get(index).cloned();
        let dropped: Vec<TabId> = session
            .tabs
            .tabs()
            .iter()
            .enumerate()
            .filter(|(position, _)| *position != index)
            .map(|(_, tab)| tab.clone())
            .collect();
        session.tabs.close_other(index);
        for tab in dropped {
            if let TabId::Task(id) = tab {
                session.task_docs.remove(&id);
            }
        }
        if keep.is_none() {
            return;
        }
        self.sync_active_document(window, cx);
        self.focus_active_tab(window, cx);
        cx.notify();
    }

    fn close_tabs_to_right(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let dropped: Vec<TabId> = session
            .tabs
            .tabs()
            .iter()
            .skip(index + 1)
            .cloned()
            .collect();
        session.tabs.close_right(index);
        for tab in dropped {
            if let TabId::Task(id) = tab {
                session.task_docs.remove(&id);
            }
        }
        self.sync_active_document(window, cx);
        self.focus_active_tab(window, cx);
        cx.notify();
    }

    fn close_all_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let dropped: Vec<TabId> = session.tabs.tabs().to_vec();
        session.tabs.close_all();
        for tab in dropped {
            if let TabId::Task(id) = tab {
                session.task_docs.remove(&id);
            }
        }
        let store = session.store.clone();
        store.update(cx, |store, cx| store.clear_selection(cx));
        self.sync_active_document(window, cx);
        self.focus_active_tab(window, cx);
        cx.notify();
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut()
            && !session.tabs.back()
        {
            return;
        }
        self.sync_active_document(window, cx);
        cx.notify();
    }

    fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut()
            && !session.tabs.forward()
        {
            return;
        }
        self.sync_active_document(window, cx);
        cx.notify();
    }

    fn refresh_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match session.tabs.active().cloned() {
            Some(TabId::Task(id)) => {
                if let Some(doc) = session.task_docs.get(&id).cloned() {
                    doc.update(cx, |doc, cx| doc.refresh(window, cx));
                }
            }
            Some(TabId::Extension(_)) => {
                let extensions = session.extensions.clone();
                extensions.update(cx, |extensions, cx| extensions.refresh(cx));
            }
            Some(TabId::Store | TabId::StoreDetail(_)) => {
                let store = session.store.clone();
                store.update(cx, |store, cx| store.refresh(cx));
            }
            None => {}
        }
        cx.notify();
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.palette.open = false;
            self.focus_handle.focus(window, cx);
        } else {
            self.palette.open = true;
            self.palette.selected = 0;
            self.palette.input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn toggle_left(&mut self, cx: &mut Context<Self>) {
        self.left_visible = !self.left_visible;
        cx.notify();
    }

    fn toggle_bottom(&mut self, cx: &mut Context<Self>) {
        self.bottom_visible = !self.bottom_visible;
        cx.notify();
    }

    fn new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_task.open = true;
        self.new_task.error = None;
        self.new_task.title.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.new_task
            .episode
            .update(cx, |input, cx| input.set_value("", window, cx));
        // 上一单的季与分享链接不能带到下一次：链接会跳过搜索，季会改掉媒体库路径。
        self.new_task
            .season
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_task
            .share_url
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.new_task
            .profile
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn submit_new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if self.new_task.busy {
            return;
        }
        let title = self.new_task.title.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().count() > 200 {
            self.new_task.error = Some("请输入 1 到 200 个字符的片名。".to_owned());
            cx.notify();
            return;
        }
        let episodes = match parse_episodes_input(&self.new_task.episode.read(cx).value()) {
            Ok(episodes) => episodes,
            Err(error) => {
                self.new_task.error = Some(error);
                cx.notify();
                return;
            }
        };
        let season = match parse_season_input(&self.new_task.season.read(cx).value()) {
            Ok(season) => season,
            Err(error) => {
                self.new_task.error = Some(error);
                cx.notify();
                return;
            }
        };
        let share_url = self.new_task.share_url.read(cx).value().trim().to_owned();
        let profile = self.new_task.profile.read(cx).value().trim().to_owned();
        let request = CreateTaskRequest {
            title,
            kind: self.new_task.kind,
            episodes,
            season,
            decision_strategy: None,
            share_url: (!share_url.is_empty()).then_some(share_url),
            decision_params: None,
            force: false,
        };
        let profile = (!profile.is_empty()).then_some(profile);

        let client = session.client.clone();
        let generation = session.generation;
        self.new_task.busy = true;
        let request = cx.spawn_in(window, async move |view, cx| {
            let result = match &profile {
                Some(profile) => {
                    // 方案不是创建接口的必填字段：先保存草稿，再按方案名改一次。
                    match client.create_task(&request, None).await {
                        Ok(row) => match client
                            .update_task(
                                &row.id,
                                &UpdateTaskRequest {
                                    profile: Some(profile.clone()),
                                    ..UpdateTaskRequest::default()
                                },
                            )
                            .await
                        {
                            Ok(updated) => Ok(updated),
                            Err(error) => Err(error),
                        },
                        Err(error) => Err(error),
                    }
                }
                None => client.create_task(&request, None).await,
            };
            if view
                .update_in(cx, |view, window, cx| {
                    if view
                        .session
                        .as_ref()
                        .is_none_or(|session| session.generation != generation)
                    {
                        return;
                    }
                    view.new_task.busy = false;
                    match result {
                        Ok(row) => {
                            let id = row.id.clone();
                            view.on_task_row(generation, row, cx);
                            view.new_task.open = false;
                            view.new_task.error = None;
                            view.open_tab(TabId::Task(id), window, cx);
                        }
                        Err(error) => view.new_task.error = Some(error.to_string()),
                    }
                    cx.notify();
                })
                .is_err()
            {
                tracing::debug!("创建草稿结果到达时窗口已关闭");
            }
        });
        self.background_tasks.push(request);
        cx.notify();
    }

    fn toggle_task_checked(&mut self, id: &str, checked: bool, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if checked {
            session.selected_tasks.insert(id.to_owned());
        } else {
            session.selected_tasks.remove(id);
        }
        cx.notify();
    }

    fn request_batch(&mut self, kind: BatchKind, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let some_rows = self.session.as_ref().map(|session| session.tasks.clone());
        let Some(rows) = some_rows else {
            return;
        };
        match kind {
            BatchKind::Retry => {
                if !can_retry(&rows, &ids) {
                    self.notice = Some(("所选任务里没有可重试的失败任务".to_owned(), true));
                    cx.notify();
                    return;
                }
                self.run_batch(BatchKind::Retry, ids, cx);
            }
            BatchKind::Delete => {
                if !can_delete(&rows, &ids) {
                    return;
                }
                self.confirm = Some(ConfirmState {
                    title: format!("删除 {} 个任务记录？", ids.len()).into(),
                    body: "只删除控制台里的任务记录，已经下载或发布的文件不会被删除。".into(),
                    action: ConfirmAction::Batch(BatchKind::Delete, ids),
                });
                cx.notify();
            }
            BatchKind::Confirm(_) => {}
        }
    }

    fn request_cancel(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if !can_cancel(&session.tasks, &ids) {
            self.notice = Some(("所选任务都已经是结束状态".to_owned(), true));
            cx.notify();
            return;
        }
        self.confirm = Some(ConfirmState {
            title: format!("取消 {} 个任务？", ids.len()).into(),
            body: "任务会停止执行，已经完成的部分会保留在媒体目录。".into(),
            action: ConfirmAction::Batch(BatchKind::Confirm("cancel".into()), ids),
        });
        cx.notify();
    }

    fn run_batch(&mut self, kind: BatchKind, ids: Vec<String>, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.batch_busy.is_some() {
            return;
        }
        let client = session.client.clone();
        let generation = session.generation;
        session.batch_busy = Some(kind.clone());
        let operation = cx.spawn(async move |view, cx| {
            let mut affected = 0usize;
            let mut failures = Vec::new();
            for id in &ids {
                let result = match kind {
                    BatchKind::Retry => client.retry_task(id).await.map(Some),
                    BatchKind::Delete => client.delete_task(id).await.map(|_| None),
                    BatchKind::Confirm(_) => client.cancel_task(id).await.map(Some),
                };
                match result {
                    Ok(row) => {
                        affected += 1;
                        if let Some(row) = row {
                            _ = view.update(cx, |view, cx| {
                                view.on_task_row(generation, row, cx);
                            });
                        }
                    }
                    Err(error) => failures.push(format!("{id}: {error}")),
                }
            }
            if let Err(error) = view.update(cx, |view, cx| {
                let Some(session) = view.session.as_mut() else {
                    return;
                };
                if session.generation != generation {
                    return;
                }
                session.batch_busy = None;
                if matches!(kind, BatchKind::Delete) {
                    let ids: BTreeSet<&String> = ids.iter().collect();
                    session.tasks.retain(|row| !ids.contains(&row.id));
                    session.tasks_revision = session.tasks_revision.wrapping_add(1);
                    session.dock_cache = None;
                    for id in &ids {
                        session.task_docs.remove(*id);
                        session.tabs.remove(&TabId::Task((*id).clone()));
                    }
                }
                let verb = match kind {
                    BatchKind::Retry => "重新提交",
                    BatchKind::Delete => "删除",
                    BatchKind::Confirm(_) => "取消",
                };
                if failures.is_empty() {
                    session.notice = Some((format!("已{verb} {affected} 个任务"), false));
                } else {
                    session.notice = Some((
                        format!(
                            "已{verb} {affected} 个任务，{} 个失败：{}",
                            failures.len(),
                            failures.join("；")
                        ),
                        true,
                    ));
                }
                session.selected_tasks.clear();
                cx.notify();
            }) {
                tracing::debug!(%error, "批量操作结果到达时窗口已关闭");
            }
        });
        self.background_tasks.push(operation);
        cx.notify();
    }

    fn confirm_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.confirm.take() else {
            return;
        };
        match confirm.action {
            ConfirmAction::SwitchProfile(id) => self.switch_or_connect(id, window, cx),
            ConfirmAction::Batch(kind, ids) => {
                if kind == BatchKind::Delete {
                    self.run_batch(BatchKind::Delete, ids, cx);
                } else {
                    self.run_batch(BatchKind::Confirm("cancel".into()), ids, cx);
                }
            }
        }
        cx.notify();
    }

    fn request_switch_profile(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_profile == Some(id) {
            return;
        }
        let has_drafts = self
            .session
            .as_ref()
            .is_some_and(|session| session.extensions.read(cx).has_unsaved_changes(cx));
        if has_drafts {
            self.confirm = Some(ConfirmState {
                title: "切换宿主？".into(),
                body: "当前扩展详情里有未保存的配置草稿，切换连接会丢弃这些修改。".into(),
                action: ConfirmAction::SwitchProfile(id),
            });
            cx.notify();
        } else {
            self.switch_or_connect(id, window, cx);
        }
    }

    fn switch_or_connect(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.session = None;
        self.active_profile = None;
        self.connect_profile(id, window, cx);
    }

    fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.session = None;
        self.active_profile = None;
        self.connecting = None;
        self.connection_task = None;
        self.connection_error = None;
        self.manager.open = true;
        cx.notify();
    }

    fn open_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager.open = true;
        self.manager.mode = ManagerMode::List;
        self.manager.error = None;
        self.manager.feedback = None;
        self.manager.busy = false;
        self.manager.testing = None;
        let selection_is_valid = self
            .manager
            .selected
            .is_some_and(|id| self.profiles.iter().any(|profile| profile.id == id));
        if !selection_is_valid {
            self.manager.selected = self
                .active_profile
                .or_else(|| self.profiles.first().map(|profile| profile.id));
        }
        self.reset_manager_inputs(window, cx);
        cx.notify();
    }

    fn close_manager(&mut self, cx: &mut Context<Self>) {
        self.manager.open = false;
        self.manager.mode = ManagerMode::List;
        self.manager.busy = false;
        self.manager.testing = None;
        cx.notify();
    }

    /// 清空表单输入：地址回落到选中或当前连接，Key 恢复遮罩。
    fn reset_manager_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let origin = self
            .manager
            .selected
            .and_then(|id| self.profile(id))
            .or_else(|| self.active_profile.and_then(|id| self.profile(id)))
            .map(|profile| profile.origin.clone())
            .unwrap_or_else(|| DEFAULT_ORIGIN.to_owned());
        self.manager
            .name
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.manager
            .origin
            .update(cx, |input, cx| input.set_value(origin, window, cx));
        self.manager.key.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_masked(true, window, cx);
            input.set_placeholder("API Key", window, cx);
        });
    }

    fn selected_profile(&self) -> Option<&HostProfile> {
        self.manager.selected.and_then(|id| self.profile(id))
    }

    fn select_profile(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.manager.selected != Some(id) {
            self.manager.selected = Some(id);
            self.manager.feedback = None;
            self.manager.error = None;
        }
        cx.notify();
    }

    /// 方向键在列表里移动选择，只改选择、不连接。
    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        if self.profiles.is_empty() {
            self.manager.selected = None;
            cx.notify();
            return;
        }
        let current = self
            .manager
            .selected
            .and_then(|id| self.profiles.iter().position(|profile| profile.id == id));
        let count = self.profiles.len() as isize;
        let next = match current {
            Some(index) => (index as isize + step).rem_euclid(count) as usize,
            None => 0,
        };
        self.manager.selected = self.profiles.get(next).map(|profile| profile.id);
        self.manager.feedback = None;
        self.manager.error = None;
        cx.notify();
    }

    fn manager_has_selection(&self) -> bool {
        self.selected_profile().is_some()
    }

    fn manager_can_test(&self) -> bool {
        !self.manager.busy && self.manager_has_selection()
    }

    fn manager_can_edit(&self) -> bool {
        !self.manager.busy && self.manager_has_selection()
    }

    fn manager_can_remove(&self) -> bool {
        !self.manager.busy
            && self
                .selected_profile()
                .is_some_and(|profile| Some(profile.id) != self.active_profile)
    }

    fn manager_can_connect(&self) -> bool {
        !self.manager.busy
            && self
                .selected_profile()
                .is_some_and(|profile| Some(profile.id) != self.active_profile)
    }

    fn start_add_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager.mode = ManagerMode::Form(None);
        self.manager.error = None;
        self.manager.feedback = None;
        self.reset_manager_inputs(window, cx);
        self.manager
            .name
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    /// 打开已有连接的编辑表单：不回填 API Key，留空表示保持不变。
    fn start_edit_profile(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(id).cloned() else {
            return;
        };
        self.manager.mode = ManagerMode::Form(Some(id));
        self.manager.error = None;
        self.manager.feedback = None;
        self.manager
            .name
            .update(cx, |input, cx| input.set_value(profile.name, window, cx));
        self.manager
            .origin
            .update(cx, |input, cx| input.set_value(profile.origin, window, cx));
        self.manager.key.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.set_masked(true, window, cx);
            input.set_placeholder("留空保持原 API Key", window, cx);
        });
        cx.notify();
    }

    fn cancel_profile_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manager.mode = ManagerMode::List;
        self.manager.error = None;
        self.manager.feedback = None;
        self.reset_manager_inputs(window, cx);
        cx.notify();
    }

    /// 保存表单：新增按原 id 生成新记录，编辑按原记录更新，不产生重复项。
    fn submit_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ManagerMode::Form(editing) = self.manager.mode else {
            return;
        };
        let raw_name = self.manager.name.read(cx).value().to_string();
        let origin = self.manager.origin.read(cx).value().to_string();
        let key = self.manager.key.read(cx).value().to_string();
        let origin = match crate::workbench::state::parse_connection_origin(&origin) {
            Ok(origin) => origin,
            Err(error) => {
                self.manager.error = Some(error.message().to_owned());
                cx.notify();
                return;
            }
        };
        let other_names: Vec<String> = self
            .profiles
            .iter()
            .filter(|profile| Some(profile.id) != editing)
            .map(|profile| profile.name.clone())
            .collect();
        let name = match crate::workbench::state::validate_connection_name(
            &raw_name,
            other_names.iter().map(String::as_str),
        ) {
            Ok(name) if name.is_empty() => crate::workbench::state::auto_connection_name(
                &origin,
                other_names.iter().map(String::as_str),
            ),
            Ok(name) => name,
            Err(problem) => {
                self.manager.error = Some(problem.message().to_owned());
                cx.notify();
                return;
            }
        };
        match editing {
            Some(id) => self.submit_profile_edit(id, name, origin, key, window, cx),
            None => {
                if key.trim().is_empty() {
                    self.manager.error = Some("请填写 API Key。".to_owned());
                    cx.notify();
                    return;
                }
                let id = self.next_profile_id;
                self.next_profile_id += 1;
                self.profiles.push(HostProfile {
                    id,
                    name,
                    origin,
                    api_key: key,
                });
                self.manager.mode = ManagerMode::List;
                self.manager.selected = Some(id);
                self.manager.error = None;
                self.manager.feedback = Some(("已添加服务器，尚未连接。".to_owned(), true));
                self.reset_manager_inputs(window, cx);
                cx.notify();
            }
        }
    }

    /// 保存已有连接的修改：只改名称时直接生效；改地址或凭据时先测试候选配置，
    /// 测试失败保留原记录与当前会话，成功后复用切换流程。
    fn submit_profile_edit(
        &mut self,
        id: u64,
        name: String,
        origin: String,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(existing) = self.profile(id).cloned() else {
            self.manager.error = Some("这个连接已不存在。".to_owned());
            cx.notify();
            return;
        };
        let key_changed = !key.trim().is_empty();
        let api_key = if key_changed {
            key.clone()
        } else {
            existing.api_key.clone()
        };
        let connection_changed = existing.origin != origin || key_changed;
        let is_current = self.active_profile == Some(id);
        if !connection_changed {
            let mut renamed_to = name.clone();
            if let Some(profile) = self.profiles.iter_mut().find(|profile| profile.id == id) {
                profile.name = name.clone();
                renamed_to = profile.name.clone();
            }
            if let Some(session) = self.session.as_mut()
                && is_current
            {
                session.profile.name = renamed_to.clone();
            }
            self.manager.mode = ManagerMode::List;
            self.manager.selected = Some(id);
            self.manager.error = None;
            self.manager.feedback = Some(("已保存修改。".to_owned(), true));
            self.reset_manager_inputs(window, cx);
            self.notice = Some((format!("已更新连接「{renamed_to}」的名称"), false));
            cx.notify();
            return;
        }
        if !is_current {
            if let Some(profile) = self.profiles.iter_mut().find(|profile| profile.id == id) {
                profile.name = name.clone();
                profile.origin = origin.clone();
                profile.api_key = api_key;
            }
            self.manager.mode = ManagerMode::List;
            self.manager.selected = Some(id);
            self.manager.error = None;
            self.manager.feedback = Some(("已保存修改。".to_owned(), true));
            self.reset_manager_inputs(window, cx);
            cx.notify();
            return;
        }
        let client = match Client::new(&origin, &api_key) {
            Ok(client) => client,
            Err(error) => {
                self.manager.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        self.manager.busy = true;
        self.manager.testing = Some(id);
        self.manager.error = None;
        self.manager.feedback = Some((format!("正在验证新的连接配置（{origin}）…"), true));
        cx.spawn_in(window, async move |view, cx| {
            let result = client.list_tasks().await;
            if view
                .update_in(cx, |view, window, cx| {
                    view.manager.busy = false;
                    view.manager.testing = None;
                    match result {
                        Ok(rows) => {
                            if let Some(profile) =
                                view.profiles.iter_mut().find(|profile| profile.id == id)
                            {
                                profile.name = name.clone();
                                profile.origin = origin.clone();
                                profile.api_key = api_key.clone();
                            }
                            view.manager.mode = ManagerMode::List;
                            view.manager.selected = Some(id);
                            view.manager.feedback = Some((
                                format!("已保存修改，连接正常（{} 个任务）。", rows.len()),
                                true,
                            ));
                            view.notice =
                                Some(("连接配置已更新，正在按新配置重连".to_owned(), false));
                            view.reset_manager_inputs(window, cx);
                            view.reconnect_edited(id, window, cx);
                        }
                        Err(error) => {
                            view.manager.feedback =
                                Some((format!("候选配置连接失败：{error}；原配置未改变。"), false));
                        }
                    }
                    cx.notify();
                })
                .is_err()
            {
                tracing::debug!("连接编辑测试结果到达时控制台窗口已关闭");
            }
        })
        .detach();
        cx.notify();
    }

    /// 地址或凭据变更后重连：有未保存草稿时先确认，取消不影响原会话。
    fn reconnect_edited(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let has_drafts = self
            .session
            .as_ref()
            .is_some_and(|session| session.extensions.read(cx).has_unsaved_changes(cx));
        if has_drafts {
            self.close_manager(cx);
            self.confirm = Some(ConfirmState {
                title: "重新连接？".into(),
                body: "连接配置已更新。当前扩展详情有未保存的草稿，重连会丢弃这些修改。".into(),
                action: ConfirmAction::SwitchProfile(id),
            });
            cx.notify();
        } else {
            self.close_manager(cx);
            self.switch_or_connect(id, window, cx);
        }
    }

    /// 测试选中的连接：只验证，不改当前连接、不切换宿主。
    fn test_selected_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.manager_can_test() {
            return;
        }
        let Some(profile) = self.selected_profile().cloned() else {
            return;
        };
        let client = match Client::new(&profile.origin, &profile.api_key) {
            Ok(client) => client,
            Err(error) => {
                self.manager.feedback = Some((error.to_string(), false));
                cx.notify();
                return;
            }
        };
        self.manager.busy = true;
        self.manager.testing = Some(profile.id);
        self.manager.feedback = Some(("正在测试所选服务器…".to_owned(), true));
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = client.list_tasks().await;
            if view
                .update_in(cx, |view, _, cx| {
                    view.manager.busy = false;
                    view.manager.testing = None;
                    view.manager.feedback = Some(match result {
                        Ok(rows) => (
                            format!("连接正常，读取到 {} 个任务。当前连接未改变。", rows.len()),
                            true,
                        ),
                        Err(error) => (format!("连接失败：{error} 当前连接未改变。"), false),
                    });
                    cx.notify();
                })
                .is_err()
            {
                tracing::debug!("连接测试结果到达时窗口已关闭");
            }
        })
        .detach();
    }

    /// 连接选中的服务器；成功后关闭连接管理，失败保留原会话。
    fn connect_selected_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.manager_can_connect() {
            return;
        }
        let Some(id) = self.manager.selected else {
            return;
        };
        if self.active_profile == Some(id) {
            self.connect_profile(id, window, cx);
            return;
        }
        self.manager.busy = true;
        self.manager.feedback = Some(("正在连接所选服务器…".to_owned(), true));
        self.request_switch_profile(id, window, cx);
    }

    fn remove_selected_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.manager.selected else {
            return;
        };
        if self.active_profile == Some(id) || self.manager.busy {
            return;
        }
        self.profiles.retain(|profile| profile.id != id);
        self.manager.selected = self.profiles.first().map(|profile| profile.id);
        self.manager.feedback = Some(("已移除连接。".to_owned(), true));
        self.reset_manager_inputs(window, cx);
        cx.notify();
    }
}

#[derive(Clone, Debug)]
enum PaletteAction {
    NewTask,
    ToggleLeft,
    ToggleBottom,
    OpenStore,
    OpenSettings,
    RefreshTasks,
    RefreshExtensions,
    ReloadExtensions,
    Connect,
    Disconnect,
    OpenTask(String),
    OpenExtension(String),
}

#[derive(Clone, Debug)]
struct PaletteItem {
    label: String,
    hint: String,
    action: PaletteAction,
}

impl WorkbenchApp {
    fn tab_title(&self, tab: &TabId, cx: &App) -> String {
        let Some(session) = &self.session else {
            return "未连接".to_owned();
        };
        match tab {
            TabId::Task(id) => session
                .task_by_id(id)
                .map(|row| row.title.clone())
                .unwrap_or_else(|| "已删除的任务".to_owned()),
            TabId::Extension(id) => session
                .extensions
                .read(cx)
                .items()
                .iter()
                .find(|item| &item.name == id)
                .map(|item| item.label.clone())
                .unwrap_or_else(|| id.clone()),
            TabId::Store => "扩展商店".to_owned(),
            TabId::StoreDetail(id) => session
                .extensions
                .read(cx)
                .items()
                .iter()
                .find(|item| &item.name == id)
                .map(|item| item.label.clone())
                .unwrap_or_else(|| id.clone()),
        }
    }

    fn palette_items(&self, query: &str, cx: &App) -> Vec<PaletteItem> {
        let mut items = vec![
            PaletteItem {
                label: "新建任务…".to_owned(),
                hint: "片名 + 可选集号".to_owned(),
                action: PaletteAction::NewTask,
            },
            PaletteItem {
                label: if self.left_visible {
                    "隐藏左侧面板".to_owned()
                } else {
                    "显示左侧面板".to_owned()
                },
                hint: "⌘B".to_owned(),
                action: PaletteAction::ToggleLeft,
            },
            PaletteItem {
                label: if self.bottom_visible {
                    "隐藏底部面板".to_owned()
                } else {
                    "显示底部面板".to_owned()
                },
                hint: "⌘J".to_owned(),
                action: PaletteAction::ToggleBottom,
            },
            PaletteItem {
                label: "打开扩展商店".to_owned(),
                hint: "官方扩展目录".to_owned(),
                action: PaletteAction::OpenStore,
            },
            PaletteItem {
                label: "打开设置".to_owned(),
                hint: "运行配置与默认方案".to_owned(),
                action: PaletteAction::OpenSettings,
            },
            PaletteItem {
                label: "刷新任务列表".to_owned(),
                hint: "只重读任务列表与计数".to_owned(),
                action: PaletteAction::RefreshTasks,
            },
            PaletteItem {
                label: "刷新扩展列表".to_owned(),
                hint: "只重读扩展列表".to_owned(),
                action: PaletteAction::RefreshExtensions,
            },
            PaletteItem {
                label: "重新加载扩展".to_owned(),
                hint: "宿主重扫安装目录".to_owned(),
                action: PaletteAction::ReloadExtensions,
            },
            PaletteItem {
                label: if self.session.is_some() {
                    "连接管理…".to_owned()
                } else {
                    "连接 Guyu…".to_owned()
                },
                hint: "添加、测试或切换宿主".to_owned(),
                action: PaletteAction::Connect,
            },
        ];
        if self.session.is_some() {
            items.push(PaletteItem {
                label: "断开连接".to_owned(),
                hint: "保留当前窗口".to_owned(),
                action: PaletteAction::Disconnect,
            });
        }
        if let Some(session) = &self.session {
            for row in &session.tasks {
                items.push(PaletteItem {
                    label: row.title.clone(),
                    hint: format!("{} · {}", status_label(row.status), row.id),
                    action: PaletteAction::OpenTask(row.id.clone()),
                });
            }
            for extension in session.extensions.read(cx).items() {
                items.push(PaletteItem {
                    label: extension.label.clone(),
                    hint: format!(
                        "{} · {}",
                        extension.name,
                        extension.version.as_deref().unwrap_or("无版本号")
                    ),
                    action: PaletteAction::OpenExtension(extension.name.clone()),
                });
            }
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return items;
        }
        items
            .into_iter()
            .filter(|item| {
                item.label.to_lowercase().contains(&needle)
                    || item.hint.to_lowercase().contains(&needle)
            })
            .collect()
    }

    fn run_palette(&mut self, action: PaletteAction, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.open = false;
        match action {
            PaletteAction::NewTask => self.new_task(window, cx),
            PaletteAction::ToggleLeft => self.toggle_left(cx),
            PaletteAction::ToggleBottom => self.toggle_bottom(cx),
            PaletteAction::OpenStore => self.open_tab(TabId::Store, window, cx),
            PaletteAction::OpenSettings => self.open_settings(cx),
            PaletteAction::RefreshTasks => self.refresh_task_list(cx),
            PaletteAction::RefreshExtensions => self.refresh_extension_list(cx),
            PaletteAction::ReloadExtensions => self.reload_extensions(cx),
            PaletteAction::Connect => self.open_manager(window, cx),
            PaletteAction::Disconnect => self.disconnect(cx),
            PaletteAction::OpenTask(id) => self.open_tab(TabId::Task(id), window, cx),
            PaletteAction::OpenExtension(id) => self.open_tab(TabId::Extension(id), window, cx),
        }
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn refresh_task_list(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let client = session.client.clone();
        let generation = session.generation;
        cx.spawn(async move |view, cx| {
            let result = client.list_tasks_page(TASK_PAGE_SIZE, None).await;
            if let Err(error) = view.update(cx, |view, cx| {
                if let Some(session) = view.session.as_mut()
                    && session.generation == generation
                {
                    match result {
                        Ok(page) => {
                            // 刷新只重读首屏：旧分页响应按批次丢弃，已打开的任务标签不关闭。
                            session.pagination_epoch = session.pagination_epoch.wrapping_add(1);
                            session.tasks.clear();
                            session.merge_tasks(page.items);
                            session.next_cursor = page.next_cursor;
                            session.loading_more = false;
                            session.load_more_error = None;
                            session.prefetch_pending = false;
                            session.notice = Some(("任务列表已刷新".to_owned(), false));
                        }
                        Err(error) => {
                            session.notice = Some((format!("任务列表刷新失败：{error}"), true));
                        }
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "任务列表刷新结果到达时窗口已关闭");
            }
        })
        .detach();
        cx.notify();
    }

    /// 加载任务列表的下一页；按任务 ID 合并去重，不改变已打开的任务标签。
    ///
    /// 同一游标最多一个进行中的请求；响应回写前同时校验连接代次与分页批次，
    /// 切换宿主或刷新列表后到达的旧响应直接丢弃。游标没有推进时进入可重试错误态，
    /// 避免对同一页反复请求。
    fn load_more_tasks(&mut self, cx: &mut Context<Self>) {
        self.load_more_tasks_inner(false, cx);
    }

    /// `force` 用于「重试」：只有它才允许在错误态下再发同一页请求，避免滚动时
    /// 自动预取在失败后不断重试。
    fn load_more_tasks_inner(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.loading_more || (!force && session.load_more_error.is_some()) {
            return;
        }
        let Some(cursor) = session.next_cursor.clone() else {
            return;
        };
        let client = session.client.clone();
        let generation = session.generation;
        let epoch = session.pagination_epoch;
        let loaded_before = session.tasks.len();
        session.loading_more = true;
        session.prefetch_pending = false;
        session.load_more_error = None;
        trace_tasks_page(format!(
            "request cursor={} loaded={loaded_before} epoch={epoch}",
            short_cursor(&cursor)
        ));
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = client
                .list_tasks_page(TASK_PAGE_SIZE, Some(cursor.as_str()))
                .await;
            if let Err(error) = view.update(cx, |view, cx| {
                let Some(session) = view.session.as_mut() else {
                    return;
                };
                if !crate::workbench::state::page_response_applies(
                    generation,
                    epoch,
                    session.generation,
                    session.pagination_epoch,
                ) {
                    trace_tasks_page(format!(
                        "discard stale response generation_ok={} epoch_ok={}",
                        session.generation == generation,
                        session.pagination_epoch == epoch
                    ));
                    return;
                }
                session.loading_more = false;
                session.prefetch_pending = false;
                match result {
                    Ok(page) => {
                        let received = page.items.len();
                        let advanced = crate::workbench::state::cursor_advanced(
                            &cursor,
                            page.next_cursor.as_deref(),
                        );
                        if !advanced {
                            session.load_more_error =
                                Some("宿主返回了相同的分页游标，已停止继续加载。".to_owned());
                            trace_tasks_page(format!(
                                "cursor-not-advanced cursor={}",
                                short_cursor(&cursor)
                            ));
                        } else {
                            let next = page.next_cursor.clone();
                            session.merge_tasks(page.items);
                            session.next_cursor = next;
                            trace_tasks_page(format!(
                                "ok cursor={} items={received} loaded={} next={}",
                                short_cursor(&cursor),
                                session.tasks.len(),
                                session
                                    .next_cursor
                                    .as_deref()
                                    .map(short_cursor)
                                    .unwrap_or_else(|| "-".to_owned())
                            ));
                        }
                    }
                    Err(error) => {
                        session.load_more_error = Some(format!("加载更多任务失败：{error}"));
                        trace_tasks_page(format!(
                            "error cursor={} error={error}",
                            short_cursor(&cursor)
                        ));
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "加载更多任务结果到达时窗口已关闭");
            }
        })
        .detach();
        cx.notify();
    }

    /// 分页失败后重试同一页：只有当前没有进行中的请求时才允许。
    fn retry_load_more(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.loading_more || session.next_cursor.is_none() {
            return;
        }
        session.load_more_error = None;
        self.load_more_tasks_inner(true, cx);
    }

    fn refresh_extension_list(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let extensions = session.extensions.clone();
        extensions.update(cx, |extensions, cx| extensions.refresh(cx));
        session.notice = Some(("已请求刷新扩展列表".to_owned(), false));
        cx.notify();
    }

    fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let extensions = session.extensions.clone();
        extensions.update(cx, |extensions, cx| extensions.reload_extensions(cx));
        session.push_host_event(
            now_millis(),
            "extensions",
            "已请求宿主重新加载扩展".to_owned(),
        );
        cx.notify();
    }

    fn task_counts(&self) -> (usize, usize, usize) {
        let Some(session) = &self.session else {
            return (0, 0, 0);
        };
        let running = session
            .tasks
            .iter()
            .filter(|row| row.status == RunStatus::Running)
            .count();
        let parked = session
            .tasks
            .iter()
            .filter(|row| row.status == RunStatus::Parked)
            .count();
        let failed = session
            .tasks
            .iter()
            .filter(|row| matches!(row.status, RunStatus::Failed | RunStatus::Partial))
            .count();
        (running, parked, failed)
    }
}

impl Render for WorkbenchApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_notice(window, cx);
        if let Some(task_id) = self.pending_open_task.take() {
            let valid = self
                .session
                .as_ref()
                .is_some_and(|session| session.task_by_id(&task_id).is_some());
            if valid {
                self.open_tab(TabId::Task(task_id), window, cx);
            }
        }
        let theme = WorkbenchTheme::get(cx);
        if static_enabled() {
            LOG_STARTED.get_or_init(std::time::Instant::now);
        }

        v_flex()
            .id("workbench-root")
            .size_full()
            .relative()
            .bg(theme.bg)
            .text_color(theme.fg)
            .text_size(FONT_BODY)
            .track_focus(&self.focus_handle)
            .on_action(
                cx.listener(|view, _: &TogglePalette, window, cx| view.toggle_palette(window, cx)),
            )
            .on_action(cx.listener(|view, _: &ToggleLeftPanel, _, cx| view.toggle_left(cx)))
            .on_action(cx.listener(|view, _: &ToggleBottomPanel, _, cx| view.toggle_bottom(cx)))
            .on_action(cx.listener(|view, _: &GoBack, window, cx| view.go_back(window, cx)))
            .on_action(cx.listener(|view, _: &GoForward, window, cx| view.go_forward(window, cx)))
            .on_action(cx.listener(|view, _: &RefreshDocument, window, cx| {
                view.refresh_document(window, cx)
            }))
            .on_action(cx.listener(|view, _: &CloseDocument, window, cx| {
                if let Some(index) = view
                    .session
                    .as_ref()
                    .and_then(|session| session.tabs.active_index())
                {
                    view.close_tab(index, window, cx);
                }
            }))
            .on_action(
                cx.listener(|view, _: &NewTaskShortcut, window, cx| view.new_task(window, cx)),
            )
            .on_action(cx.listener(|view, _: &OpenSettings, _window, cx| view.open_settings(cx)))
            .on_action(
                cx.listener(|view, _: &DismissOverlay, window, cx| {
                    view.dismiss_overlay(window, cx)
                }),
            )
            .on_key_down(
                cx.listener(|view, event: &gpui_kit::KeyDownEvent, window, cx| {
                    view.handle_root_key(event, window, cx);
                }),
            )
            .child(self.render_titlebar(window, cx))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(if self.session.is_some() {
                        self.render_workspace(window, cx).into_any_element()
                    } else {
                        self.render_connection_landing(cx).into_any_element()
                    }),
            )
            .child(self.render_statusbar(window, cx))
            .children(self.render_overlays(window, cx))
    }
}

impl WorkbenchApp {
    fn render_titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let origin = self
            .session
            .as_ref()
            .map(|session| session.profile.origin.clone())
            .or_else(|| {
                self.profiles
                    .iter()
                    .find(|profile| Some(profile.id) == self.active_profile)
                    .map(|profile| profile.origin.clone())
            })
            .unwrap_or_default();
        let host = origin
            .trim_start_matches("http://")
            .trim_start_matches("https://")
            .trim_end_matches('/')
            .to_owned();
        TitleBar::new().flex_shrink_0().child(
            h_flex()
                .h_full()
                .w_full()
                .gap(px(10.))
                .pl(px(4.))
                .pr(px(6.))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .gap(px(8.))
                        .child(
                            div()
                                .size(px(18.))
                                .flex_shrink_0()
                                .rounded(px(5.))
                                .bg(theme.fg)
                                .text_color(theme.chrome)
                                .text_size(FONT_SMALL)
                                .font_bold()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child("G"),
                        )
                        .when(window.viewport_size().width >= px(760.), |row| {
                            row.child(
                                div()
                                    .text_size(FONT_ROW_TITLE)
                                    .font_semibold()
                                    .text_color(theme.fg_2)
                                    .child(CONSOLE_TITLE),
                            )
                        })
                        .when(
                            !host.is_empty() && window.viewport_size().width >= px(900.),
                            |row| {
                                row.child(
                                    div()
                                        .max_w(px(220.))
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_size(FONT_TINY)
                                        .text_color(theme.muted)
                                        .child(SharedString::from(host)),
                                )
                            },
                        ),
                )
                .child(div().flex_1())
                .child(
                    // 标题栏整条是窗口拖动区（Windows 上是 HTCAPTION），鼠标事件到不了里面
                    // 的按钮；occlude 把按钮占的这片区域从拖动区里挖出来。
                    div()
                        .id("titlebar-palette")
                        .occlude()
                        .w(px(420.))
                        .min_w(px(160.))
                        .flex_shrink(1.0)
                        .child(
                            Button::new("palette-trigger")
                                .ghost()
                                .w_full()
                                .h(px(24.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(theme.border)
                                .bg(theme.surface)
                                .text_color(theme.muted)
                                .text_size(FONT_META)
                                .icon(IconName::Search)
                                .label("搜索任务、扩展或运行命令")
                                .tooltip("命令面板  ⌘K")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.toggle_palette(window, cx)
                                })),
                        ),
                )
                .child(div().flex_1())
                .child(
                    h_flex()
                        .id("titlebar-actions")
                        .occlude()
                        .flex_shrink_0()
                        .gap(px(2.))
                        .child(
                            Button::new("titlebar-store")
                                .ghost()
                                .small()
                                .icon(IconName::Store)
                                .tooltip("扩展商店")
                                .accessibility_label("扩展商店")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.open_tab(TabId::Store, window, cx)
                                })),
                        )
                        .child(
                            Button::new("titlebar-settings")
                                .ghost()
                                .small()
                                .icon(IconName::Settings)
                                .tooltip("设置  ⌘,")
                                .accessibility_label("设置")
                                .on_click(cx.listener(|view, _, _, cx| view.open_settings(cx))),
                        ),
                ),
        )
    }

    fn render_connection_landing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let selected = self
            .manager
            .selected
            .or(self.active_profile)
            .and_then(|id| self.profile(id))
            .cloned();
        let connecting = self.connecting.is_some();
        let name = selected
            .as_ref()
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| "未选择服务器".to_owned());
        let origin = selected
            .as_ref()
            .map(|profile| profile.origin.clone())
            .unwrap_or_default();
        let retry_id = selected.as_ref().map(|profile| profile.id);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .px(px(24.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_semibold()
                    .text_color(theme.fg)
                    .child(if self.connection_error.is_some() {
                        "无法连接到服务器"
                    } else {
                        "还没有连接宿主"
                    }),
            )
            .child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child(if connecting {
                        format!("正在连接 {name}…")
                    } else {
                        "还没有连接宿主。重新连接已有服务器，或换一台服务器。".to_owned()
                    }),
            )
            .when(!origin.is_empty(), |content| {
                content.child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .text_size(FONT_BODY)
                                .font_medium()
                                .text_color(theme.fg_2)
                                .child(name.clone()),
                        )
                        .child(
                            div()
                                .font_family(cx.theme().mono_font_family.clone())
                                .text_size(FONT_SMALL)
                                .text_color(theme.muted)
                                .child(origin.clone()),
                        ),
                )
            })
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("landing-retry")
                            .primary()
                            .small()
                            .label(if connecting {
                                "正在连接…"
                            } else {
                                "重试连接"
                            })
                            .disabled(connecting || retry_id.is_none())
                            .on_click(cx.listener(move |view, _, window, cx| {
                                if let Some(id) = retry_id {
                                    view.connect_profile(id, window, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("landing-manage")
                            .outline()
                            .small()
                            .label("管理连接…")
                            .disabled(connecting)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.open_manager(window, cx)),
                            ),
                    ),
            )
            .children(self.connection_error.clone().map(|error| {
                div()
                    .max_w(px(720.))
                    .text_size(FONT_META)
                    .text_color(theme.failed)
                    .child(SharedString::from(error))
            }))
    }

    fn render_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        div()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(
                h_resizable("workbench-main")
                    .child(
                        resizable_panel()
                            .size(DOCK_DEFAULT_WIDTH)
                            .size_range(DOCK_MIN_WIDTH..DOCK_MAX_WIDTH)
                            .visible(self.left_visible)
                            .child(self.render_dock(window, cx)),
                    )
                    .child(
                        resizable_panel().child(
                            v_flex()
                                .min_w_0()
                                .min_h_0()
                                .size_full()
                                .bg(theme.surface)
                                .child(self.render_tabbar(cx))
                                .child(self.render_breadcrumb(cx))
                                .child(
                                    // v_resizable 自身按 size_full 布局，必须放进一个
                                    // flex_1 的容器里，否则它会忽略标签条与面包屑占用的高度，
                                    // 把底部面板挤到状态栏下面（日志末行因此被挡住）。
                                    div().flex().flex_col().flex_1().min_h_0().min_w_0().child(
                                        v_resizable("workbench-center")
                                            .child(
                                                resizable_panel().child(self.render_document(cx)),
                                            )
                                            .child(
                                                resizable_panel()
                                                    .size(PANEL_DEFAULT_HEIGHT + PANEL_HEAD_HEIGHT)
                                                    .size_range(px(80.)..px(420.))
                                                    .visible(self.bottom_visible)
                                                    .child(self.render_bottom(cx)),
                                            ),
                                    ),
                                ),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().size_full().into_any_element();
        };
        let pane = session.dock;
        let task_pane = pane == DockPane::Tasks;
        let has_selection = !session.selected_tasks.is_empty();

        let head = h_flex()
            .h(DOCK_HEAD_HEIGHT)
            .flex_shrink_0()
            .gap(px(2.))
            .pl(px(10.))
            .pr(px(6.))
            .border_b_1()
            .border_color(theme.border_soft)
            .child(self.dock_pane_tab("dock-pane-tasks", "任务", task_pane, DockPane::Tasks, cx))
            .child(self.dock_pane_tab(
                "dock-pane-extensions",
                "扩展",
                !task_pane,
                DockPane::Extensions,
                cx,
            ))
            .child(div().flex_1())
            .when(task_pane, |row| {
                row.child(self.dock_head_button(
                    "dock-refresh-tasks",
                    IconName::RefreshCw,
                    "刷新任务列表",
                    cx,
                    |view, _window, cx| view.refresh_task_list(cx),
                ))
                .child(self.dock_head_button(
                    "dock-new-task",
                    IconName::Plus,
                    "新建任务  ⌘N",
                    cx,
                    |view, window, cx| view.new_task(window, cx),
                ))
            })
            .when(!task_pane, |row| {
                row.child(self.dock_head_button(
                    "dock-refresh-extensions",
                    IconName::RefreshCw,
                    "刷新扩展列表",
                    cx,
                    |view, _window, cx| view.refresh_extension_list(cx),
                ))
                .child(self.dock_head_button(
                    "dock-reload-extensions",
                    IconName::RotateCw,
                    "重新加载扩展（宿主重扫安装目录）",
                    cx,
                    |view, _window, cx| view.reload_extensions(cx),
                ))
            });

        let list: AnyElement = if task_pane {
            self.render_task_list(window, cx)
        } else {
            v_flex()
                .flex_1()
                .min_h_0()
                .id("dock-list")
                .overflow_y_scrollbar()
                .px(px(6.))
                .pb(px(10.))
                .child(self.render_extension_rows(cx))
                .into_any_element()
        };

        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(theme.panel)
            .border_r_1()
            .border_color(theme.border)
            .child(head)
            .child(self.render_dock_search(cx))
            .when(task_pane, |dock| {
                dock.child(self.render_filters(cx))
                    .when(has_selection, |dock| dock.child(self.render_batch_bar(cx)))
            })
            .child(list)
            .into_any_element()
    }

    fn dock_pane_tab(
        &self,
        id: &'static str,
        label: &'static str,
        active: bool,
        pane: DockPane,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        div()
            .id(id)
            .h(px(22.))
            .px(px(8.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.5))
            .when(active, |tab| tab.bg(theme.surface_2).text_color(theme.fg))
            .when(!active, |tab| tab.text_color(theme.muted))
            .hover(|tab| {
                tab.bg(if active { theme.surface_2 } else { theme.hover })
                    .text_color(theme.fg_2)
            })
            .focusable()
            .tab_stop(true)
            .role(gpui_kit::Role::RadioButton)
            .aria_label(format!("切换到{label}面板"))
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(session) = view.session.as_mut() {
                    session.dock = pane;
                }
                cx.notify();
            }))
            .child(label)
    }

    fn dock_head_button(
        &self,
        id: &'static str,
        icon: IconName,
        tooltip: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        Button::new(id)
            .ghost()
            .small()
            .icon(icon)
            .tooltip(tooltip)
            .on_click(cx.listener(move |view, _, window, cx| action(view, window, cx)))
    }

    fn render_dock_search(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let input = self
            .session
            .as_ref()
            .map(|session| session.search.clone())
            .expect("dock renders only with a session");
        h_flex()
            .flex_shrink_0()
            .px(px(10.))
            .pt(px(8.))
            .pb(px(6.))
            .child(Input::new(&input).id("dock-search").small())
            .child(div().w(px(0.)).text_color(theme.muted))
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return h_flex().into_any_element();
        };
        let mut row = h_flex().flex_wrap().gap(px(3.)).px(px(10.)).pb(px(6.));
        for filter in TaskFilter::ALL {
            let count = session
                .tasks
                .iter()
                .filter(|task| filter.matches(task))
                .count();
            let active = session.filter == filter;
            row = row.child(
                div()
                    .id(SharedString::from(format!("task-filter-{:?}", filter)))
                    .h(px(21.))
                    .px(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(if active {
                        theme.primary_border
                    } else {
                        theme.chrome.opacity(0.0)
                    })
                    .bg(if active {
                        theme.primary_soft
                    } else {
                        theme.chrome.opacity(0.0)
                    })
                    .text_size(px(11.))
                    .text_color(if active { theme.primary } else { theme.muted })
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .focusable()
                    .tab_stop(true)
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!("筛选：{}", filter.label()))
                    .hover(|el| el.bg(theme.hover).text_color(theme.fg_2))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if let Some(session) = view.session.as_mut() {
                            session.filter = filter;
                        }
                        cx.notify();
                    }))
                    .child(filter.label())
                    .child(
                        div()
                            .text_size(FONT_TINY)
                            .opacity(0.8)
                            .child(count.to_string()),
                    ),
            );
        }
        row.into_any_element()
    }

    fn render_batch_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return h_flex().into_any_element();
        };
        let ids: Vec<String> = session.selected_tasks.iter().cloned().collect();
        let rows = session.tasks.clone();
        let busy = session.batch_busy.is_some();
        let batch_button = |id: &'static str,
                            label: &'static str,
                            enabled: bool,
                            danger: bool,
                            cx: &mut Context<Self>,
                            action: BatchButtonAction| {
            Button::new(id)
                .ghost()
                .xsmall()
                .h(px(20.))
                .px(px(6.))
                .text_size(FONT_SMALL)
                .label(label)
                .disabled(!enabled)
                .when(danger, |button| button.text_color(theme.failed))
                .when(!danger, |button| button.text_color(theme.primary))
                .on_click(cx.listener(move |view, _, _, cx| match action {
                    BatchButtonAction::SelectAll => view.select_all_filtered(cx),
                    BatchButtonAction::Clear => {
                        if let Some(session) = view.session.as_mut() {
                            session.selected_tasks.clear();
                        }
                        cx.notify();
                    }
                    BatchButtonAction::Retry => {
                        let ids: Vec<String> = view
                            .session
                            .as_ref()
                            .map(|session| session.selected_tasks.iter().cloned().collect())
                            .unwrap_or_default();
                        view.request_batch(BatchKind::Retry, ids, cx);
                    }
                    BatchButtonAction::Cancel => {
                        let ids: Vec<String> = view
                            .session
                            .as_ref()
                            .map(|session| session.selected_tasks.iter().cloned().collect())
                            .unwrap_or_default();
                        view.request_cancel(ids, cx);
                    }
                    BatchButtonAction::Delete => {
                        let ids: Vec<String> = view
                            .session
                            .as_ref()
                            .map(|session| session.selected_tasks.iter().cloned().collect())
                            .unwrap_or_default();
                        view.request_batch(BatchKind::Delete, ids, cx);
                    }
                }))
        };
        h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .mx(px(10.))
            .mb(px(6.))
            .px(px(8.))
            .py(px(6.))
            .border_1()
            .border_color(theme.primary_border)
            .rounded(px(5.))
            .bg(theme.primary_soft)
            .child(
                div()
                    .text_size(px(11.))
                    .font_medium()
                    .text_color(theme.primary)
                    .child(format!("已选 {} 个", ids.len())),
            )
            .child(div().flex_1())
            .child(batch_button(
                "batch-select-all",
                "全选",
                true,
                false,
                cx,
                BatchButtonAction::SelectAll,
            ))
            .child(batch_button(
                "batch-clear",
                "清除",
                true,
                false,
                cx,
                BatchButtonAction::Clear,
            ))
            .child(batch_button(
                "batch-retry",
                "重试",
                !busy && can_retry(&rows, &ids),
                false,
                cx,
                BatchButtonAction::Retry,
            ))
            .child(batch_button(
                "batch-cancel",
                "取消",
                !busy && can_cancel(&rows, &ids),
                false,
                cx,
                BatchButtonAction::Cancel,
            ))
            .child(batch_button(
                "batch-delete",
                "删除",
                !busy && can_delete(&rows, &ids),
                true,
                cx,
                BatchButtonAction::Delete,
            ))
            .into_any_element()
    }

    /// 重建左侧任务列表缓存：只在任务集合修订号、筛选或搜索变化时做。
    fn ensure_dock_cache(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let needle = session.search.read(cx).value().to_string();
        let key = DockCacheKey {
            filter: session.filter,
            search: needle.clone(),
            revision: session.tasks_revision,
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session
            .dock_cache
            .as_ref()
            .is_some_and(|cache| cache.key == key)
        {
            return;
        }
        let indices: Vec<usize> = session
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, row)| session.filter.matches(row))
            .filter(|(_, row)| {
                needle.is_empty() || row.title.to_lowercase().contains(&needle.to_lowercase())
            })
            .map(|(index, _)| index)
            .collect();
        let sizes = std::rc::Rc::new(vec![gpui_kit::size(px(1.), TASK_ROW_HEIGHT); indices.len()]);
        session.dock_cache = Some(DockCache {
            key,
            indices,
            sizes,
        });
    }

    /// 左侧任务列表：虚拟列表只构建视口附近的行，底部提供分页入口与已加载计数。
    fn render_task_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        self.ensure_dock_cache(cx);
        let Some(session) = self.session.as_ref() else {
            return v_flex().into_any_element();
        };
        let Some(cache) = &session.dock_cache else {
            return v_flex().into_any_element();
        };

        let loaded = session.tasks.len();
        let has_more = session.next_cursor.is_some();
        let loading_more = session.loading_more;
        let error = session.load_more_error.clone();
        let filter_active =
            session.filter != TaskFilter::All || !session.search.read(cx).value().trim().is_empty();
        let filtered_len = cache.indices.len();

        // 根据虚拟列表的真实滚动位置判断是否接近末尾：滚轮、触控板、滚动条与键盘
        // 滚动都会改变 offset，因此同一套判断覆盖所有输入方式。
        let scroll_metrics = {
            let handle = &session.dock_scroll;
            (
                f32::from(
                    gpui_kit::base::ScrollbarHandle::viewport_bounds(handle)
                        .size
                        .height,
                ),
                f32::from(gpui_kit::base::ScrollbarHandle::content_size(handle).height),
                -f32::from(gpui_kit::base::ScrollbarHandle::offset(handle).y),
            )
        };
        let (viewport_height, content_height, offset) = scroll_metrics;
        let viewport_rows = (viewport_height / f32::from(TASK_ROW_HEIGHT)).ceil();
        // 筛选后结果太少时不自动追历史页，只提示范围，避免一次滑到底连续拉取。
        let auto_paused_by_filter = filter_active && (filtered_len as f32) <= viewport_rows + 6.0;
        let near_end = content_height > 0.0
            && offset + viewport_height + f32::from(TASK_ROW_HEIGHT) * 6.0 >= content_height;
        let prefetch_pending = session.prefetch_pending;
        let scroll_sizes = cache.sizes.clone();
        let scroll_handle = session.dock_scroll.clone();
        let tasks_empty = session.tasks.is_empty();
        let should_prefetch = has_more
            && !loading_more
            && error.is_none()
            && !auto_paused_by_filter
            && near_end
            && !prefetch_pending;
        let footer = h_flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .px(px(10.))
            .py(px(6.))
            .border_t_1()
            .border_color(theme.border_soft)
            .text_size(FONT_TINY)
            .text_color(theme.muted)
            .child(format!("已加载 {loaded} 条"))
            .when(filter_active, |row| row.child("· 仅筛已加载"))
            .when(auto_paused_by_filter && has_more, |row| {
                row.child("· 清筛选可加载更早")
            })
            .child(div().flex_1())
            .when(loading_more, |row| row.child("正在加载…"))
            .when(error.is_some(), |row| {
                row.child(
                    Button::new("dock-load-more-retry")
                        .ghost()
                        .xsmall()
                        .label("重试")
                        .on_click(cx.listener(|view, _, _, cx| view.retry_load_more(cx))),
                )
            })
            .when(!has_more, |row| row.child("已到末尾"));

        if should_prefetch {
            if let Some(session) = self.session.as_mut() {
                session.prefetch_pending = true;
            }
            // 渲染阶段只做判断，请求交给后续回调启动。
            cx.defer_in(window, |view, _window, cx| view.load_more_tasks(cx));
        }

        let sizes = scroll_sizes;
        let scroll = scroll_handle;
        let entity = cx.entity();
        let list = v_virtual_list(
            entity,
            "dock-task-list",
            sizes,
            move |view, range, _window, cx| {
                let theme = WorkbenchTheme::get(cx);
                range
                    .filter_map(|index| view.render_dock_task_row(index, theme, cx))
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&scroll);

        if filtered_len == 0 {
            return v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(div().flex_1().min_h_0().px(px(6.)).child(empty_state(
                    theme,
                    IconName::Inbox,
                    if tasks_empty {
                        "这个连接还没有任务"
                    } else {
                        "没有符合条件的任务"
                    },
                    if tasks_empty {
                        "在宿主上新建任务，或切换到其他连接。"
                    } else {
                        "换个关键词，或清除筛选。"
                    },
                )))
                .child(footer)
                .into_any_element();
        }

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(
                div()
                    .id("dock-task-viewport")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .px(px(6.))
                    .child(list),
            )
            .child(footer)
            .into_any_element()
    }

    fn render_dock_task_row(
        &self,
        index: usize,
        theme: WorkbenchTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.session.as_ref()?;
        let cache = session.dock_cache.as_ref()?;
        let task_index = *cache.indices.get(index)?;
        let row = session.tasks.get(task_index)?;
        let active = session
            .tabs
            .active()
            .and_then(TabId::task_id)
            .map(str::to_owned);
        Some(self.render_task_row(row, active.as_deref(), theme, cx))
    }

    fn render_task_row(
        &self,
        row: &TaskRow,
        active: Option<&str>,
        theme: WorkbenchTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(session) = &self.session else {
            return div().into_any_element();
        };
        let id = row.id.clone();
        let checked = session.selected_tasks.contains(&id);
        let selected = active == Some(id.as_str());
        let (status_color, status_soft) = theme.status(row.status);
        let status = status_label(row.status);
        let pct = if row.status == RunStatus::Done {
            100
        } else {
            row.progress
        };
        let mut meta = format!(
            "{} · {}",
            task_kind_label(row),
            row.step_label.as_deref().unwrap_or("等待步骤")
        );
        if let Some(metadata) = row
            .metadata
            .as_ref()
            .filter(|metadata| metadata.is_matched())
        {
            if let Some(year) = metadata.year {
                meta.push_str(&format!(" · {year}"));
            }
            if !metadata.matched_title.is_empty() && metadata.matched_title != row.title {
                meta.push_str(&format!(" · {}", metadata.matched_title));
            }
        }
        let checkbox = {
            let id = id.clone();
            cx.listener(move |view, checked: &bool, _, cx| {
                view.toggle_task_checked(&id, *checked, cx)
            })
        };
        let open = {
            let id = id.clone();
            cx.listener(move |view, _, window, cx| {
                view.open_tab(TabId::Task(id.clone()), window, cx)
            })
        };
        let menu_weak = cx.entity().downgrade();
        let menu_targets = context_targets(&session.selected_tasks, &id);
        let menu_rows = session.tasks.clone();
        let menu_retry = can_retry(&menu_rows, &menu_targets);
        let menu_cancel = can_cancel(&menu_rows, &menu_targets);
        let menu_delete = can_delete(&menu_rows, &menu_targets);
        let menu_id = id.clone();
        let menu_open_id = id.clone();
        let menu_activity_id = id.clone();
        let menu_copy_id = id.clone();
        let menu_retry_ids = menu_targets.clone();
        let menu_cancel_ids = menu_targets.clone();
        let menu_delete_ids = menu_targets.clone();
        let menu_single = menu_targets.len() == 1;
        let task_menu = move |mut menu: PopupMenu,
                              _window: &mut Window,
                              _cx: &mut Context<PopupMenu>| {
            let weak = menu_weak.clone();
            let open_id = menu_open_id.clone();
            menu = menu.item(
                PopupMenuItem::new("打开任务")
                    .icon(IconName::FileText)
                    .on_click(move |_, window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |view, cx| {
                                view.open_tab(TabId::Task(open_id.clone()), window, cx)
                            });
                        }
                    }),
            );
            let weak = menu_weak.clone();
            let activity_id = menu_activity_id.clone();
            menu = menu.item(
                PopupMenuItem::new("在面板中查看活动")
                    .icon(IconName::Activity)
                    .on_click(move |_, window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |view, cx| {
                                view.show_task_activity(activity_id.clone(), window, cx)
                            });
                        }
                    }),
            );
            menu = menu.separator();
            let weak = menu_weak.clone();
            let retry_ids = menu_retry_ids.clone();
            menu = menu.item(
                PopupMenuItem::new(if menu_single {
                    "重试任务"
                } else {
                    "重试所选任务"
                })
                .icon(IconName::RotateCw)
                .disabled(!menu_retry)
                .on_click(move |_, _, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |view, cx| {
                            view.request_batch(BatchKind::Retry, retry_ids.clone(), cx)
                        });
                    }
                }),
            );
            let weak = menu_weak.clone();
            let cancel_ids = menu_cancel_ids.clone();
            menu = menu.item(
                PopupMenuItem::new(if menu_single {
                    "取消任务"
                } else {
                    "取消所选任务"
                })
                .icon(IconName::CircleX)
                .disabled(!menu_cancel)
                .on_click(move |_, _, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |view, cx| view.request_cancel(cancel_ids.clone(), cx));
                    }
                }),
            );
            menu = menu.separator();
            let weak = menu_weak.clone();
            let delete_ids = menu_delete_ids.clone();
            menu = menu.item(
                PopupMenuItem::new(if menu_single {
                    "删除记录"
                } else {
                    "删除所选记录"
                })
                .icon(IconName::Trash)
                .danger()
                .disabled(!menu_delete)
                .on_click(move |_, _, cx| {
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |view, cx| {
                            view.request_batch(BatchKind::Delete, delete_ids.clone(), cx)
                        });
                    }
                }),
            );
            if menu_single {
                menu = menu.separator();
                let weak = menu_weak.clone();
                let copy_id = menu_copy_id.clone();
                menu = menu.item(
                    PopupMenuItem::new("复制任务 ID")
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                copy_id.clone(),
                            ));
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |view, cx| {
                                    view.notice = Some(("已复制任务 ID".to_owned(), false));
                                    cx.notify();
                                });
                            }
                        }),
                );
            }
            let _ = &menu_id;
            menu
        };

        div()
            .id(SharedString::from(format!("task-row-{id}")))
            .relative()
            .flex()
            .items_start()
            .gap(px(7.))
            .w_full()
            .h(TASK_ROW_HEIGHT)
            .flex_shrink_0()
            .overflow_hidden()
            .p(px(7.))
            .mb(px(1.))
            .rounded(px(5.))
            .border_1()
            .border_color(if selected {
                theme.primary_border
            } else {
                theme.panel.opacity(0.0)
            })
            .when(selected, |el| el.bg(theme.selected))
            .when(checked && !selected, |el| el.bg(theme.primary_soft))
            .hover(|el| {
                el.bg(theme.hover).border_color(if selected {
                    theme.primary_border
                } else {
                    theme.panel.opacity(0.0)
                })
            })
            .child(compact_checkbox(
                SharedString::from(format!("task-check-{id}")),
                checked,
                theme,
                checkbox,
            ))
            .child(
                div()
                    .id(SharedString::from(format!("task-open-{id}")))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(px(8.))
                    .focusable()
                    .tab_stop(true)
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!("打开任务 {}；{}", row.title, status))
                    .on_click(open)
                    .context_menu(task_menu)
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(ROW_THUMB_WIDTH)
                            .h(ROW_THUMB_HEIGHT)
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if selected {
                                theme.primary_border
                            } else {
                                theme.border
                            })
                            .bg(theme.surface_3)
                            .text_color(theme.muted)
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when_some(
                                row.metadata
                                    .as_ref()
                                    .and_then(|metadata| metadata.poster_url.clone()),
                                |el, poster| {
                                    // 海报加载失败时回退媒体类型图标，不留空白块。
                                    el.child(
                                        gpui_kit::img(poster)
                                            .object_fit(gpui_kit::ObjectFit::Cover)
                                            .w_full()
                                            .h_full()
                                            .with_fallback(|| {
                                                Icon::new(IconName::Film)
                                                    .size(px(17.))
                                                    .into_any_element()
                                            }),
                                    )
                                },
                            )
                            .when(
                                row.metadata
                                    .as_ref()
                                    .and_then(|metadata| metadata.poster_url.clone())
                                    .is_none(),
                                |el| el.child(Icon::new(media_icon(row)).size(px(17.))),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(FONT_ROW_TITLE)
                                            .font_medium()
                                            .text_color(theme.fg)
                                            .child(row.title.clone()),
                                    )
                                    .child(status_pill(status, status_color, status_soft, theme)),
                            )
                            .child(
                                h_flex()
                                    .mt(px(2.))
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(11.))
                                    .text_color(theme.muted)
                                    .child(div().flex_1().min_w_0().truncate().child(meta))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_size(FONT_TINY)
                                            .text_color(theme.muted)
                                            .child(format!("{pct}%")),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_size(FONT_TINY)
                                            .text_color(theme.muted_2)
                                            .child(format_host_short(row.updated_at)),
                                    ),
                            )
                            .child(div().mt(px(4.)).child(thin_progress(
                                pct,
                                status_color,
                                theme,
                                "task",
                            ))),
                    ),
            )
            .into_any_element()
    }

    fn render_extension_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().into_any_element();
        };
        let needle = session.search.read(cx).value().to_lowercase();
        let catalog = session.extensions.read(cx);
        let extensions: Vec<_> = catalog
            .items()
            .iter()
            .filter(|extension| {
                needle.is_empty()
                    || extension.label.to_lowercase().contains(&needle)
                    || extension.name.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect();
        let mut container = v_flex().w_full();
        let (reload_message, reload_error) = catalog.reload_outcome();
        if reload_message.is_some() || reload_error.is_some() {
            let failed = reload_error.is_some();
            let text = reload_error
                .or(reload_message)
                .unwrap_or_default()
                .to_owned();
            container = container.child(
                div()
                    .mx(px(4.))
                    .mb(px(6.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if failed {
                        theme.failed_border
                    } else {
                        theme.border
                    })
                    .bg(if failed {
                        theme.failed_soft
                    } else {
                        theme.surface_2
                    })
                    .text_size(px(11.))
                    .text_color(if failed { theme.failed } else { theme.fg_2 })
                    .child(SharedString::from(text)),
            );
        }
        if let Some(error) = catalog.catalog_error() {
            container = container.child(
                div()
                    .mx(px(4.))
                    .mb(px(6.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(theme.failed_border)
                    .bg(theme.failed_soft)
                    .text_size(px(11.))
                    .text_color(theme.failed)
                    .child(SharedString::from(error.to_owned())),
            );
        }
        if extensions.is_empty() {
            container = container.child(empty_state(
                theme,
                IconName::Plug,
                if catalog.is_live() {
                    "目录里没有匹配的扩展"
                } else {
                    "正在等待宿主目录快照"
                },
                "扩展由宿主安装与管理。",
            ));
        }
        let active = session.tabs.active().cloned();
        for extension in extensions {
            let id = extension.name.clone();
            let selected = matches!(&active, Some(TabId::Extension(current)) if current == &id);
            let open = {
                let id = id.clone();
                cx.listener(move |view, _, window, cx| {
                    view.open_tab(TabId::Extension(id.clone()), window, cx)
                })
            };
            let version = extension
                .version
                .as_deref()
                .map(|version| format!("v{version}"))
                .unwrap_or_else(|| "无版本号".to_owned());
            container = container.child(
                div()
                    .id(SharedString::from(format!("extension-row-{id}")))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .py(px(7.))
                    .px(px(8.))
                    .mb(px(1.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(if selected {
                        theme.primary_border
                    } else {
                        theme.panel.opacity(0.0)
                    })
                    .when(selected, |el| el.bg(theme.selected))
                    .hover(|el| el.bg(theme.hover))
                    .focusable()
                    .tab_stop(true)
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!("打开扩展 {}", extension.label))
                    .on_click(open)
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(22.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(if selected {
                                theme.primary_border
                            } else {
                                theme.border
                            })
                            .bg(if selected {
                                theme.primary_soft
                            } else {
                                theme.surface_2
                            })
                            .text_color(if selected { theme.primary } else { theme.muted })
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::Plug).size(px(13.))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(FONT_BODY)
                                    .font_medium()
                                    .text_color(theme.fg)
                                    .child(extension.label.clone()),
                            )
                            .child(
                                h_flex()
                                    .gap(px(5.))
                                    .text_size(FONT_TINY)
                                    .text_color(theme.muted)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .child(extension.name.clone()),
                                    )
                                    .child(div().flex_shrink_0().child(version)),
                            ),
                    )
                    .into_any_element(),
            );
        }
        container.into_any_element()
    }

    fn render_tabbar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return h_flex().into_any_element();
        };
        let tabs = session.tabs.tabs().to_vec();
        let selected = session.tabs.active_index();
        let back = session.tabs.can_back();
        let forward = session.tabs.can_forward();
        let refresh = selected.is_some();
        let scroll = session.tab_scroll.clone();
        let weak = cx.entity().downgrade();

        let prefix = h_flex()
            .flex_shrink_0()
            .h_full()
            .gap(px(1.))
            .px(px(5.))
            .border_r_1()
            .border_color(theme.border)
            .child(nav_icon_button(
                "tab-back",
                IconName::ChevronLeft,
                "后退  ⌘[",
                back,
                cx,
                |view, window, cx| view.go_back(window, cx),
            ))
            .child(nav_icon_button(
                "tab-forward",
                IconName::ChevronRight,
                "前进  ⌘]",
                forward,
                cx,
                |view, window, cx| view.go_forward(window, cx),
            ))
            .child(nav_icon_button(
                "tab-refresh",
                IconName::RefreshCw,
                "刷新当前文档  ⌘R",
                refresh,
                cx,
                |view, window, cx| view.refresh_document(window, cx),
            ));

        // 只让标签列表滚动，固定前缀与右侧动作不随滚动移动。
        let mut strip = h_flex()
            .id("workbench-tabs")
            .flex_1()
            .min_w_0()
            .h_full()
            .items_end()
            .overflow_x_scroll()
            .track_scroll(&scroll)
            .gap(px(1.));
        for (index, tab) in tabs.iter().enumerate() {
            let title = self.tab_title(tab, cx);
            let active = selected == Some(index);
            let focus_handle = session.tab_focus.get(tab).cloned();
            let close = {
                let weak = weak.clone();
                move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |view, cx| view.close_tab(index, window, cx));
                    }
                }
            };
            let menu_weak = cx.entity().downgrade();
            let menu_title = title.clone();
            let menu_task_id = tab.task_id().map(str::to_owned);
            let menu_index = index;
            let menu_active = active;
            let tab_menu = move |mut menu: PopupMenu,
                                 _window: &mut Window,
                                 _cx: &mut Context<PopupMenu>| {
                let weak = menu_weak.clone();
                let close_menu = PopupMenuItem::new("关闭").icon(IconName::X);
                menu = if menu_active {
                    // 只有活动标签的「关闭」与 ⌘W 的绑定目标一致，才显示快捷键。
                    menu.item(close_menu.action(Box::new(CloseDocument)))
                } else {
                    menu.item(close_menu.on_click(move |_, window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |view, cx| view.close_tab(menu_index, window, cx));
                        }
                    }))
                };
                let weak = menu_weak.clone();
                menu = menu.item(
                    PopupMenuItem::new("关闭其他")
                        .icon(IconName::Columns2)
                        .disabled(false)
                        .on_click(move |_, window, cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |view, cx| {
                                    view.close_other_tabs(menu_index, window, cx)
                                });
                            }
                        }),
                );
                let weak = menu_weak.clone();
                menu = menu.item(
                    PopupMenuItem::new("关闭右侧标签")
                        .icon(IconName::ArrowRightToLine)
                        .on_click(move |_, window, cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |view, cx| {
                                    view.close_tabs_to_right(menu_index, window, cx)
                                });
                            }
                        }),
                );
                let weak = menu_weak.clone();
                menu = menu
                    .item(PopupMenuItem::new("关闭全部").icon(IconName::X).on_click(
                        move |_, window, cx| {
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |view, cx| view.close_all_tabs(window, cx));
                            }
                        },
                    ))
                    .separator();
                let weak = menu_weak.clone();
                let copy_title = menu_title.clone();
                menu = menu.item(
                    PopupMenuItem::new("复制标题")
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                copy_title.clone(),
                            ));
                            if let Some(entity) = weak.upgrade() {
                                entity.update(cx, |view, cx| {
                                    view.notice = Some(("已复制标签标题".to_owned(), false));
                                    cx.notify();
                                });
                            }
                        }),
                );
                if let Some(task_id) = menu_task_id.clone() {
                    let weak = menu_weak.clone();
                    let copy_id = task_id.clone();
                    menu = menu.item(
                        PopupMenuItem::new("复制任务 ID")
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    copy_id.clone(),
                                ));
                                if let Some(entity) = weak.upgrade() {
                                    entity.update(cx, |view, cx| {
                                        view.notice = Some(("已复制任务 ID".to_owned(), false));
                                        cx.notify();
                                    });
                                }
                            }),
                    );
                    let weak = menu_weak.clone();
                    let activity_id = task_id.clone();
                    menu = menu.item(
                        PopupMenuItem::new("在面板中查看活动")
                            .icon(IconName::Activity)
                            .on_click(move |_, window, cx| {
                                if let Some(entity) = weak.upgrade() {
                                    entity.update(cx, |view, cx| {
                                        view.show_task_activity(activity_id.clone(), window, cx)
                                    });
                                }
                            }),
                    );
                }
                menu
            };

            let mut element = h_flex()
                .id(SharedString::from(format!("workbench-tab-{index}")))
                .flex_shrink_0()
                .max_w(px(220.))
                .h(px(30.))
                .px(px(9.))
                .gap(px(6.))
                .rounded_t(px(6.))
                .border_1()
                .border_b_0()
                .border_color(if active {
                    theme.border
                } else {
                    theme.chrome.opacity(0.0)
                })
                .when(active, |tab| tab.bg(theme.surface))
                .when(!active, |tab| tab.bg(theme.chrome.opacity(0.0)))
                .text_size(FONT_BODY)
                .when(active, |tab| tab.text_color(theme.fg))
                .when(!active, |tab| tab.text_color(theme.muted))
                .hover(|tab| {
                    tab.bg(if active { theme.surface } else { theme.hover })
                        .text_color(if active { theme.fg } else { theme.fg_2 })
                })
                .focusable()
                .tab_stop(true)
                .role(gpui_kit::Role::Tab)
                .aria_label(format!("切换到 {title}"))
                .aria_selected(active)
                .when_some(focus_handle, |tab, handle| tab.track_focus(&handle))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.activate_tab_index(index, window, cx);
                }))
                .context_menu(tab_menu)
                .child(div().min_w_0().truncate().child(truncate_text(&title, 22)))
                .child(
                    div()
                        .id(SharedString::from(format!("workbench-tab-close-{index}")))
                        .flex_shrink_0()
                        .size(px(16.))
                        .rounded(px(3.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme.muted_2)
                        .hover(|button| button.bg(theme.hover_strong).text_color(theme.fg_2))
                        .focusable()
                        .tab_stop(true)
                        .role(gpui_kit::Role::Button)
                        .aria_label(format!("关闭标签 {title}"))
                        .on_click(close)
                        .child(Icon::new(IconName::X).size(px(11.))),
                );
            if active {
                element = element.border_b_1().border_color(theme.surface);
            }
            strip = strip.child(element);
        }

        let suffix = h_flex()
            .flex_shrink_0()
            .h_full()
            .items_center()
            .gap(px(2.))
            .pl(px(6.))
            .pr(px(4.))
            .border_l_1()
            .border_color(theme.border)
            .child(
                Button::new("tab-add-task")
                    .ghost()
                    .small()
                    .size(px(22.))
                    .icon(IconName::Plus)
                    .tooltip("新建任务  ⌘N")
                    .on_click(cx.listener(|view, _, window, cx| view.new_task(window, cx))),
            )
            .when(!tabs.is_empty(), |row| {
                row.child(
                    Button::new("tab-close-all")
                        .ghost()
                        .small()
                        .size(px(22.))
                        .icon(IconName::X)
                        .tooltip("关闭全部标签")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.close_all_tabs(window, cx);
                        })),
                )
            });

        h_flex()
            .h(TABBAR_HEIGHT)
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .bg(theme.chrome)
            .border_b_1()
            .border_color(theme.border)
            .child(prefix)
            .child(strip)
            .child(suffix)
            .into_any_element()
    }

    fn render_breadcrumb(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return div().into_any_element();
        };
        let Some(tab) = session.tabs.active().cloned() else {
            return div().into_any_element();
        };
        let mut crumb = h_flex()
            .h(BREADCRUMB_HEIGHT)
            .flex_shrink_0()
            .items_center()
            .gap(px(5.))
            .px(px(14.))
            .border_b_1()
            .border_color(theme.border_soft)
            .bg(theme.surface)
            .text_size(px(11.))
            .text_color(theme.muted);
        let sep = || div().text_color(theme.muted_2).child("›");
        match &tab {
            TabId::Task(id) => {
                crumb = crumb
                    .child("任务")
                    .child(sep())
                    .child(div().truncate().child(self.tab_title(&tab, cx)))
                    .child(sep())
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(FONT_SMALL)
                            .child(id.clone()),
                    );
            }
            TabId::Extension(id) => {
                crumb = crumb
                    .child("扩展")
                    .child(sep())
                    .child(div().truncate().child(self.tab_title(&tab, cx)))
                    .child(sep())
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(FONT_SMALL)
                            .child(id.clone()),
                    );
            }
            TabId::Store => {
                crumb = crumb.child("扩展商店");
            }
            TabId::StoreDetail(id) => {
                crumb = crumb
                    .child("扩展商店")
                    .child(sep())
                    .child(div().truncate().child(self.tab_title(&tab, cx)))
                    .child(sep())
                    .child(
                        div()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(FONT_SMALL)
                            .child(id.clone()),
                    );
            }
        }
        crumb.into_any_element()
    }

    fn render_document(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().into_any_element();
        };
        let Some(tab) = session.tabs.active().cloned() else {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(7.))
                .child(
                    div()
                        .text_size(FONT_BODY)
                        .text_color(theme.muted)
                        .child("没有打开的页面"),
                )
                .child(
                    Button::new("doc-open-palette")
                        .outline()
                        .small()
                        .label("打开命令面板")
                        .on_click(
                            cx.listener(|view, _, window, cx| view.toggle_palette(window, cx)),
                        ),
                )
                .into_any_element();
        };
        let content: AnyElement = match &tab {
            TabId::Task(id) => match session.task_docs.get(id).cloned() {
                Some(doc) => doc.into_any_element(),
                None => empty_state(theme, IconName::FileText, "任务已不存在", ""),
            },
            TabId::Extension(_) => session.extensions.clone().into_any_element(),
            TabId::Store | TabId::StoreDetail(_) => session.store.clone().into_any_element(),
        };
        div()
            .id("doc-scroll")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scrollbar()
            .bg(theme.surface)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px(DOC_PADDING_X)
                    .pt(DOC_PADDING_TOP)
                    .pb(DOC_PADDING_BOTTOM)
                    .child(content),
            )
            .into_any_element()
    }

    /// 底部面板顶部的实时传输条：方向、集号、进度条与字节/速率。
    fn render_transfer_strip(
        &self,
        live: &LiveTransfer,
        theme: WorkbenchTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let info = &live.info;
        let label = match info.episode {
            Some(episode) => format!("第 {episode} 集"),
            None => info.file_name.clone(),
        };
        let headline = match (info.phase, info.direction) {
            (TransferPhase::Sending, TransferDirection::Download) => format!("下载{label}"),
            (TransferPhase::Sending, TransferDirection::Upload) => format!("上传{label}"),
            (TransferPhase::Sent, TransferDirection::Download) => {
                format!("{label}下载数据已收完")
            }
            (TransferPhase::Sent, TransferDirection::Upload) => {
                format!("{label}上传数据已发送，正在核对远端文件")
            }
            (TransferPhase::Done, TransferDirection::Download) => format!("{label}下载完成"),
            (TransferPhase::Done, TransferDirection::Upload) => format!("{label}发布完成"),
        };
        let percent = transfer_percent(info);
        let mut detail = transfer_size_text(info.bytes);
        if let Some(total) = info.total {
            detail.push_str(&format!(" / {}", transfer_size_text(total)));
        }
        if info.phase == TransferPhase::Sending
            && let Some(rate) = info.rate
        {
            detail.push_str(&format!(" · {}", transfer_rate_text(rate)));
        }

        h_flex()
            .h(px(26.))
            .flex_shrink_0()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .border_b_1()
            .border_color(theme.border_soft)
            .bg(theme.surface_2)
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(260.))
                    .truncate()
                    .text_size(FONT_TINY)
                    .text_color(theme.fg_2)
                    .child(headline),
            )
            .child(thin_progress(percent, theme.primary, theme, "transfer"))
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(FONT_TINY)
                    .text_color(theme.muted)
                    .child(detail),
            )
            .into_any_element()
    }

    fn render_bottom(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().into_any_element();
        };
        let head = h_flex()
            .h(PANEL_HEAD_HEIGHT)
            .flex_shrink_0()
            .items_center()
            .gap(px(2.))
            .pl(px(8.))
            .pr(px(6.))
            .border_b_1()
            .border_color(theme.border_soft)
            .child(self.bottom_tab_button(BottomTab::Log, "日志", session.task_events.len(), cx))
            .child(self.bottom_tab_button(BottomTab::CurrentTask, "当前任务", 0, cx))
            .child(self.bottom_tab_button(
                BottomTab::HostEvents,
                "宿主事件",
                session.host_events.len(),
                cx,
            ))
            .child(div().flex_1())
            .when(session.bottom.tab() != BottomTab::HostEvents, |tools| {
                tools
                    .child(self.level_button(LevelFilter::All, cx))
                    .child(self.level_button(LevelFilter::Warn, cx))
                    .child(self.level_button(LevelFilter::Error, cx))
                    .child(
                        div()
                            .w(px(1.))
                            .h(px(12.))
                            .mx(px(3.))
                            .bg(theme.border_strong),
                    )
            })
            .when(!session.bottom.paused && !session.bottom.follow, |tools| {
                tools.child(
                    Button::new("bottom-follow-latest")
                        .ghost()
                        .xsmall()
                        .h(px(20.))
                        .px(px(6.))
                        .text_size(FONT_TINY)
                        .text_color(theme.primary)
                        .icon(IconName::ArrowDownToLine)
                        .label(format!("回到最新 · {} 条", session.bottom.new_since_leave))
                        .on_click(cx.listener(|view, _, _, cx| view.resume_follow(cx))),
                )
            })
            .child(
                Button::new("bottom-pause")
                    .ghost()
                    .xsmall()
                    .h(px(20.))
                    .px(px(6.))
                    .text_size(FONT_TINY)
                    .icon(if session.bottom.paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    })
                    .label(if session.bottom.paused {
                        format!("已暂停 · {} 条", session.bottom.pending)
                    } else {
                        "暂停跟随".to_owned()
                    })
                    .when(session.bottom.paused, |button| {
                        button.bg(theme.parked_soft).text_color(theme.parked)
                    })
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_bottom_pause(cx))),
            )
            .child(
                Button::new("bottom-clear")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Trash)
                    .tooltip("清空当前视图")
                    .on_click(cx.listener(|view, _, _, cx| view.clear_bottom_view(cx))),
            )
            .child(
                Button::new("bottom-close")
                    .ghost()
                    .xsmall()
                    .icon(IconName::X)
                    .tooltip("收起底部面板  ⌘J")
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_bottom(cx))),
            );

        // 进度条只跟随当前打开的任务：切到别的任务或任务已结束时不再显示上一条传输。
        let active = session.active_task_id().map(str::to_owned);
        let live = session.transfer.clone().filter(|live| {
            active.as_deref() == Some(live.task_id.as_str())
                && session
                    .task_by_id(&live.task_id)
                    .is_some_and(|row| !row.status.is_terminal())
        });
        let body: AnyElement = self.render_log_panel(cx);
        let transfer = live
            .as_ref()
            .map(|live| self.render_transfer_strip(live, theme, cx));

        let element = v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(theme.panel)
            .border_t_1()
            .border_color(theme.border)
            .child(head)
            .when_some(transfer, |el, strip| el.child(strip))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .child(body),
            )
            .into_any_element();

        if static_enabled() {
            let frames = LOG_FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
            if frames.is_multiple_of(30) {
                let rows = LOG_ROWS_BUILT.swap(0, Ordering::Relaxed);
                let list_renders = LOG_LIST_RENDERS.swap(0, Ordering::Relaxed);
                let (buffer, visible, follow, paused) = self
                    .session
                    .as_ref()
                    .map(|session| {
                        let buffer = match session.bottom.tab() {
                            BottomTab::HostEvents => session.host_events.len(),
                            BottomTab::Log | BottomTab::CurrentTask => session.task_events.len(),
                        };
                        let visible = session
                            .bottom
                            .cache
                            .as_ref()
                            .map_or(0, |cache| cache.lines.len());
                        (
                            buffer,
                            visible,
                            session.bottom.follow,
                            session.bottom.paused,
                        )
                    })
                    .unwrap_or((0, 0, true, false));
                let elapsed = LOG_STARTED
                    .get_or_init(std::time::Instant::now)
                    .elapsed()
                    .as_secs_f64();
                eprintln!(
                    "[log-metrics] frame={frames} elapsed={elapsed:.2} fps={:.1} rows={rows} list_renders={list_renders} avg_rows_per_frame={:.1} avg_rows_per_list_render={:.1} buffer={buffer} visible={visible} follow={follow} paused={paused}",
                    frames as f64 / elapsed.max(0.001),
                    rows as f64 / 120.0,
                    rows as f64 / list_renders.max(1) as f64
                );
            }
        }
        element
    }

    fn bottom_tab_button(
        &self,
        tab: BottomTab,
        label: &'static str,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let active = self
            .session
            .as_ref()
            .map(|session| session.bottom.tab())
            .unwrap_or(BottomTab::Log)
            == tab;
        Button::new(SharedString::from(format!("bottom-tab-{label}")))
            .xsmall()
            .h(px(22.))
            .px(px(8.))
            .rounded(px(5.))
            .when(active, |button| {
                button.bg(theme.surface_2).text_color(theme.fg).ghost()
            })
            .when(!active, |button| button.ghost().text_color(theme.muted))
            .label(if count > 0 && tab != BottomTab::CurrentTask {
                format!("{label} {count}")
            } else {
                label.to_owned()
            })
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(session) = view.session.as_mut() {
                    session.bottom.tab = Some(tab);
                }
                cx.notify();
            }))
    }

    fn level_button(&self, level: LevelFilter, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let active = self
            .session
            .as_ref()
            .map(|session| session.bottom.level())
            .unwrap_or(LevelFilter::All)
            == level;
        Button::new(SharedString::from(format!("bottom-level-{:?}", level)))
            .xsmall()
            .h(px(19.))
            .px(px(7.))
            .rounded_full()
            .text_size(FONT_TINY)
            .when(active, |button| {
                button
                    .bg(theme.surface_3)
                    .text_color(theme.fg)
                    .border_1()
                    .border_color(theme.border)
                    .ghost()
            })
            .when(!active, |button| button.ghost().text_color(theme.muted))
            .label(level.label())
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(session) = view.session.as_mut() {
                    session.bottom.level = Some(level);
                }
                cx.notify();
            }))
    }

    /// 当前视图的任务过滤：`Log` 不过滤任务，`CurrentTask` 只看活动任务标签。
    fn log_task_filter(&self) -> Option<Option<String>> {
        let session = self.session.as_ref()?;
        match session.bottom.tab() {
            BottomTab::Log => Some(None),
            BottomTab::CurrentTask => session.active_task_id().map(|id| Some(id.to_owned())),
            BottomTab::HostEvents => Some(None),
        }
    }

    /// 按需重建过滤后的行与尺寸表：只在数据修订号、过滤条件或视图变化时重建。
    fn ensure_log_cache(&mut self, _cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let tab = session.bottom.tab();
        let level = session.bottom.level();
        let task = self.log_task_filter().flatten();
        let revision = match tab {
            BottomTab::HostEvents => session.host_events.revision(),
            BottomTab::Log | BottomTab::CurrentTask => session.task_events.revision(),
        };
        let key = LogCacheKey {
            tab,
            level,
            task: task.clone(),
            revision,
        };
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let cached_matches_view = session
            .bottom
            .cache
            .as_ref()
            .is_some_and(|cache| cache.key.tab == tab && cache.key.task == task);
        if session.bottom.paused && cached_matches_view {
            // 暂停期间冻结可见列表，新事件只进缓冲与计数。
            return;
        }
        if session
            .bottom
            .cache
            .as_ref()
            .is_some_and(|cache| cache.key == key)
        {
            return;
        }

        let anchor = if session.bottom.follow {
            None
        } else {
            session.bottom.cache.as_ref().and_then(|cache| {
                // GPUI 向下滚动时 offset.y 为负，取绝对值换算成第一条可见行。
                let offset = session.bottom.scroll().base_handle().offset().y;
                let row = (-f32::from(offset) / f32::from(LOG_ROW_HEIGHT)).floor();
                let index = row.max(0.) as usize;
                cache.lines.get(index).map(LogLine::id)
            })
        };

        let mut lines: Vec<LogLine> = Vec::new();
        match tab {
            BottomTab::HostEvents => {
                lines.extend(
                    session
                        .host_events
                        .iter()
                        .map(|entry| LogLine::Host(entry.clone())),
                );
            }
            BottomTab::Log | BottomTab::CurrentTask => {
                for entry in session.task_events.iter() {
                    if !level.matches(entry.level) {
                        continue;
                    }
                    if let Some(task) = &task
                        && entry.task_id.as_deref() != Some(task.as_str())
                    {
                        continue;
                    }
                    lines.push(LogLine::Task(entry.clone()));
                }
            }
        }

        let mut scroll_command = if session.bottom.follow {
            Some(ScrollCommand::Bottom)
        } else {
            None
        };
        if let Some(anchor) = anchor {
            let ids: Vec<u64> = lines.iter().map(LogLine::id).collect();
            match resolve_anchor(&ids, Some(anchor)) {
                AnchorOutcome::Found(index) => scroll_command = Some(ScrollCommand::Item(index)),
                AnchorOutcome::Evicted => {
                    scroll_command = Some(ScrollCommand::Item(0));
                    session.notice = Some((
                        "更早的日志已被淘汰，已回到仍保留的最旧位置".to_owned(),
                        true,
                    ));
                }
                AnchorOutcome::Missing => {}
            }
        }

        let count = lines.len();
        session.bottom.cache = Some(LogCache {
            key,
            lines,
            sizes: std::rc::Rc::new(vec![gpui_kit::size(px(1.), LOG_ROW_HEIGHT); count]),
        });
        session.bottom.scroll_command = scroll_command;
    }

    /// 让底部面板重新对齐到最新位置。
    fn resume_follow(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut() {
            session.bottom.follow = true;
            session.bottom.new_since_leave = 0;
            session.bottom.pending = 0;
            session.bottom.cache = None;
        }
        cx.notify();
    }

    /// 手动暂停／恢复跟随；暂停后新日志只进缓冲，不计入可见列表。
    fn toggle_bottom_pause(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.bottom.paused {
            session.bottom.paused = false;
            session.bottom.pending = 0;
            session.bottom.follow = true;
            session.bottom.cache = None;
        } else {
            session.bottom.paused = true;
            session.bottom.pending = 0;
            session.bottom.follow = false;
        }
        cx.notify();
    }

    /// 底部面板内容区：三种视图共用一条纵向虚拟列表。
    fn render_log_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        if self.session.is_none() {
            return v_flex().into_any_element();
        }
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.bottom.tab() == BottomTab::CurrentTask)
            && self.log_task_filter().is_none()
        {
            return div()
                .p(px(20.))
                .w_full()
                .text_center()
                .text_size(FONT_META)
                .text_color(theme.muted)
                .child("当前标签不是任务。选中任务标签后这里会跟随它的活动。")
                .into_any_element();
        }

        self.ensure_log_cache(cx);

        let Some(session) = self.session.as_mut() else {
            return v_flex().into_any_element();
        };
        let Some(cache) = &session.bottom.cache else {
            return v_flex().into_any_element();
        };
        if cache.lines.is_empty() {
            let tab = session.bottom.tab();
            let message = match tab {
                BottomTab::HostEvents => "还没有目录快照、连接或重载事件。",
                BottomTab::CurrentTask => "本次连接尚未收到此任务的活动。",
                BottomTab::Log => {
                    if session.bottom.level() == LevelFilter::All {
                        "还没有宿主任务事件。"
                    } else {
                        "没有匹配当前级别的日志。"
                    }
                }
            };
            return log_empty(theme, message);
        }
        let sizes = cache.sizes.clone();
        let scroll = session.bottom.scroll().clone();
        let entity = cx.entity();

        let list = v_virtual_list(
            entity,
            SharedString::from(format!("bottom-log-{:?}", session.bottom.tab())),
            sizes,
            move |view, range, _window, cx| {
                let theme = WorkbenchTheme::get(cx);
                if static_enabled() {
                    LOG_ROWS_BUILT.fetch_add(range.len() as u64, Ordering::Relaxed);
                    LOG_LIST_RENDERS.fetch_add(1, Ordering::Relaxed);
                }
                range
                    .filter_map(|index| view.render_log_row(index, theme, cx))
                    .collect::<Vec<_>>()
            },
        )
        .track_scroll(&scroll);

        if let Some(command) = session.bottom.scroll_command.take() {
            match command {
                ScrollCommand::Bottom => scroll.scroll_to_bottom(),
                ScrollCommand::Item(index) => scroll.scroll_to_item(index, ScrollStrategy::Top),
            }
        } else if session.bottom.follow && !session.bottom.paused && !cache.lines.is_empty() {
            // 跟随状态下窗口或面板尺寸变化时视口会变高，缓存不必重建，
            // 但滚动位置要重新贴住末尾，否则新日志会停在视口下方看不见。
            let handle = session.bottom.scroll().clone();
            let viewport = f32::from(
                gpui_kit::base::ScrollbarHandle::viewport_bounds(&handle)
                    .size
                    .height,
            );
            let content = f32::from(gpui_kit::base::ScrollbarHandle::content_size(&handle).height);
            let offset = -f32::from(gpui_kit::base::ScrollbarHandle::offset(&handle).y);
            if content > viewport && offset + viewport + f32::from(LOG_ROW_HEIGHT) < content {
                scroll.scroll_to_bottom();
            }
        }

        div()
            .id("bottom-log-viewport")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .py(px(4.))
            .on_scroll(cx.listener(|view, event: &gpui_kit::ScrollEvent, _, cx| {
                // 滚轮向上翻看旧记录：停止自动跟随，记下当前锚点。
                let delta = match event.delta {
                    gpui_kit::ScrollDelta::Pixels(point) => f32::from(point.y),
                    gpui_kit::ScrollDelta::Lines(point) => point.y,
                };
                if delta > 0.0
                    && let Some(session) = view.session.as_mut()
                    && !session.bottom.paused
                    && session.bottom.follow
                {
                    session.bottom.follow = false;
                    session.bottom.new_since_leave = 0;
                    cx.notify();
                }
            }))
            .child(list)
            .into_any_element()
    }

    /// 渲染单行日志；只有可见区附近的行会被调用。
    fn render_log_row(
        &self,
        index: usize,
        theme: WorkbenchTheme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.session.as_ref()?;
        let line = session.bottom.cache.as_ref()?.lines.get(index)?.clone();
        let line_id = line.id();
        let row = match &line {
            LogLine::Task(entry) => {
                let (level_text, level_color) = match entry.level {
                    EventLevel::Debug => ("调试", theme.muted_2),
                    EventLevel::Info => ("信息", theme.running),
                    EventLevel::Warn => ("警告", theme.parked),
                    EventLevel::Error => ("错误", theme.failed),
                };
                self.log_row_base(
                    theme,
                    line_id,
                    entry.at,
                    (level_text, level_color),
                    entry.text.clone(),
                    entry.task_id.clone(),
                    cx,
                )
            }
            LogLine::Host(entry) => self.log_row_base(
                theme,
                line_id,
                entry.at,
                (entry.kind, theme.primary),
                entry.text.clone(),
                None,
                cx,
            ),
        };
        Some(row)
    }

    #[allow(clippy::too_many_arguments)]
    fn log_row_base(
        &self,
        theme: WorkbenchTheme,
        line_id: u64,
        at: i64,
        level: (&'static str, Hsla),
        text: String,
        task_id: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (level, level_color) = level;
        let weak = cx.entity().downgrade();
        let full_text = format!("{} {level} {text}", format_host_clock(at));
        let menu_text = text.clone();
        let menu_weak = weak.clone();
        let row = h_flex()
            .id(SharedString::from(format!("log-row-{line_id}")))
            .w_full()
            .h(LOG_ROW_HEIGHT)
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .text_size(px(11.5))
            .hover(|el| el.bg(theme.hover))
            .focusable()
            .tab_stop(true)
            .role(gpui_kit::Role::Button)
            .aria_label(full_text)
            .child(
                div()
                    .flex_shrink_0()
                    .w(LOG_TIME_WIDTH)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(FONT_SMALL)
                    .text_color(theme.muted_2)
                    .child(format_host_clock(at)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(LOG_LEVEL_WIDTH)
                    .text_size(FONT_TINY)
                    .text_color(level_color)
                    .child(level),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.fg_2)
                    .child(text),
            );
        let row = match task_id {
            Some(id) => row.on_click(move |_, window, cx| {
                if let Some(entity) = weak.upgrade() {
                    entity.update(cx, |view, cx| {
                        view.open_tab(TabId::Task(id.clone()), window, cx);
                    });
                }
            }),
            None => row,
        };
        row.context_menu(move |menu, _, _| {
            let menu_text = menu_text.clone();
            let menu_weak = menu_weak.clone();
            menu.item(
                gpui_kit::component::menu::PopupMenuItem::new("复制日志内容").on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                            menu_text.clone(),
                        ));
                        if let Some(entity) = menu_weak.upgrade() {
                            entity.update(cx, |view, cx| {
                                view.notice = Some(("已复制日志内容".to_owned(), false));
                                cx.notify();
                            });
                        }
                    },
                ),
            )
        })
        .into_any_element()
    }

    fn clear_bottom_view(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        match session.bottom.tab() {
            BottomTab::HostEvents => session.host_events.clear(),
            BottomTab::CurrentTask => {
                let Some(active) = session.active_task_id().map(str::to_owned) else {
                    session.notice = Some(("当前没有选中的任务".to_owned(), true));
                    cx.notify();
                    return;
                };
                session
                    .task_events
                    .retain(|entry| entry.task_id.as_deref() != Some(active.as_str()));
                session.bottom.pending = 0;
            }
            BottomTab::Log => {
                session.task_events.clear();
                session.bottom.pending = 0;
            }
        }
        session.bottom.cache = None;
        session.bottom.new_since_leave = 0;
        session.bottom.pending = 0;
        session.notice = Some(("已清空当前视图（宿主记录不受影响）".to_owned(), false));
        cx.notify();
    }

    /// 把当前待显示的结果推成应用内 toast。
    ///
    /// 通知层由窗口 Root 提供，不再手工堆一条通知栏，日志区和状态栏的布局因此
    /// 与提示是否出现完全无关。相同文案的通知用同一个 id，重复触发只会替换，
    /// 不会刷屏。
    fn flush_notice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let notice = self
            .session
            .as_mut()
            .and_then(|session| session.notice.take())
            .or_else(|| self.notice.take());
        let Some((message, failed)) = notice else {
            return;
        };
        push_toast(window, &message, failed, cx);
    }

    fn render_statusbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let (running, parked, failed) = self.task_counts();
        let compact = window.viewport_size().width < px(1000.);
        // 状态栏只放服务器图标按钮：名称与状态进提示与可访问名称。
        let connection_label = match (&self.session, self.connecting) {
            (Some(session), _) => format!("当前服务器：{}", session.profile.name),
            (None, Some(_)) => "正在连接服务器…".to_owned(),
            (None, None) => {
                let known = self
                    .manager
                    .selected
                    .or(self.active_profile)
                    .and_then(|id| self.profile(id))
                    .map(|profile| format!("当前服务器：{}（未连接）", profile.name));
                known.unwrap_or_else(|| "未连接服务器".to_owned())
            }
        };
        let feed = self.session.as_ref().map(|session| session.task_feed);
        let (feed_text, feed_color) = match feed {
            Some(FeedState::Live) => ("任务事件 实时", theme.done),
            Some(FeedState::Reconnecting) => ("任务事件 重连中", theme.parked),
            Some(FeedState::Connecting) => ("任务事件 连接中", theme.muted),
            None => ("未连接", theme.muted),
        };
        let catalog = self
            .session
            .as_ref()
            .and_then(|session| session.catalog.clone());

        StatusBar::new()
            .h(STATUSBAR_HEIGHT)
            .py(px(0.))
            .px(px(6.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.chrome)
            .text_size(px(11.))
            .text_color(theme.muted)
            .left(
                Button::new("status-connection")
                    .ghost()
                    .xsmall()
                    .size(px(22.))
                    .icon(IconName::Server)
                    .tooltip(SharedString::from(connection_label.clone()))
                    .accessibility_label(format!("连接管理，{connection_label}"))
                    .on_click(cx.listener(|view, _, window, cx| view.open_manager(window, cx))),
            )
            .left(
                div()
                    .flex_shrink_0()
                    .w(px(1.))
                    .h(px(12.))
                    .bg(theme.border_strong),
            )
            .left(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(5.))
                    .text_color(feed_color)
                    .child(div().size(px(6.)).rounded_full().bg(feed_color))
                    .when(!compact, |row| row.child(feed_text)),
            )
            .when_some(
                catalog.filter(|_| window.viewport_size().width >= px(1000.)),
                |bar, version| {
                    bar.left(
                        div()
                            .flex_shrink_0()
                            .w(px(1.))
                            .h(px(12.))
                            .bg(theme.border_strong),
                    )
                    .left(
                        div()
                            .flex_shrink_0()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(FONT_TINY)
                            .text_color(theme.muted)
                            .child(format!(
                                "目录 {}#{}",
                                &version.instance_id[..version.instance_id.len().min(6)],
                                version.revision
                            )),
                    )
                },
            )
            .right(status_button(
                "status-running",
                None,
                format!("运行中 {running}"),
                "只看运行中的任务",
                theme,
                cx,
                |view, _window, cx| view.jump_filter(TaskFilter::Active, cx),
            ))
            .right(status_button(
                "status-parked",
                None,
                format!("等待选择 {parked}"),
                "只看等待选择的任务",
                theme,
                cx,
                |view, _window, cx| view.jump_filter(TaskFilter::Parked, cx),
            ))
            .right(status_button(
                "status-failed",
                None,
                format!("失败 {failed}"),
                "只看失败的任务",
                theme,
                cx,
                |view, _window, cx| view.jump_filter(TaskFilter::Failed, cx),
            ))
            .right(
                div()
                    .flex_shrink_0()
                    .w(px(1.))
                    .h(px(12.))
                    .bg(theme.border_strong),
            )
            .right(panel_toggle_button(
                "toggle-left",
                IconName::PanelLeft,
                self.left_visible,
                "显示或隐藏左侧面板  ⌘B",
                theme,
                cx,
                |view, _window, cx| view.toggle_left(cx),
            ))
            .right(panel_toggle_button(
                "toggle-bottom",
                IconName::PanelBottom,
                self.bottom_visible,
                "显示或隐藏底部面板  ⌘J",
                theme,
                cx,
                |view, _window, cx| view.toggle_bottom(cx),
            ))
            .right(panel_toggle_button(
                "toggle-palette",
                IconName::Search,
                false,
                "命令面板  ⌘K",
                theme,
                cx,
                |view, window, cx| view.toggle_palette(window, cx),
            ))
    }
}

/// 批量条上的按钮动作。
#[derive(Clone, Copy)]
enum BatchButtonAction {
    SelectAll,
    Clear,
    Retry,
    Cancel,
    Delete,
}

fn nav_icon_button(
    id: &'static str,
    icon: IconName,
    tooltip: &'static str,
    enabled: bool,
    cx: &mut Context<WorkbenchApp>,
    action: impl Fn(&mut WorkbenchApp, &mut Window, &mut Context<WorkbenchApp>) + 'static,
) -> impl IntoElement {
    Button::new(id)
        .ghost()
        .small()
        .size(px(22.))
        .icon(icon)
        .tooltip(tooltip)
        .disabled(!enabled)
        .on_click(cx.listener(move |view, _, window, cx| action(view, window, cx)))
}

fn status_button(
    id: &'static str,
    icon: Option<IconName>,
    label: String,
    tooltip: &'static str,
    theme: WorkbenchTheme,
    cx: &mut Context<WorkbenchApp>,
    action: impl Fn(&mut WorkbenchApp, &mut Window, &mut Context<WorkbenchApp>) + 'static,
) -> impl IntoElement {
    let mut button = Button::new(id)
        .ghost()
        .xsmall()
        .h(px(20.))
        .px(px(6.))
        .text_size(px(11.))
        .text_color(theme.muted)
        .label(label)
        .tooltip(tooltip)
        .on_click(cx.listener(move |view, _, window, cx| action(view, window, cx)));
    if let Some(icon) = icon {
        button = button.icon(icon);
    }
    button
}

fn panel_toggle_button(
    id: &'static str,
    icon: IconName,
    on: bool,
    tooltip: &'static str,
    theme: WorkbenchTheme,
    cx: &mut Context<WorkbenchApp>,
    action: impl Fn(&mut WorkbenchApp, &mut Window, &mut Context<WorkbenchApp>) + 'static,
) -> impl IntoElement {
    Button::new(id)
        .ghost()
        .xsmall()
        .size(px(20.))
        .icon(icon)
        .tooltip(tooltip)
        .text_color(if on { theme.fg } else { theme.muted })
        .on_click(cx.listener(move |view, _, window, cx| action(view, window, cx)))
}

fn compact_checkbox(
    id: SharedString,
    checked: bool,
    theme: WorkbenchTheme,
    handler: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_shrink_0()
        .mt(px(3.))
        .size(CHECKBOX_SIZE)
        .rounded(px(3.))
        .border_1()
        .border_color(if checked {
            theme.primary
        } else {
            theme.border_strong
        })
        .bg(if checked {
            theme.primary
        } else {
            theme.surface
        })
        .text_color(theme.chrome)
        .flex()
        .items_center()
        .justify_center()
        .focusable()
        .tab_stop(true)
        .role(gpui_kit::Role::CheckBox)
        .aria_toggled(if checked {
            gpui_kit::Toggled::True
        } else {
            gpui_kit::Toggled::False
        })
        .aria_label("选择任务")
        .on_click(move |_, window, cx| handler(&!checked, window, cx))
        .when(checked, |el| {
            el.child(Icon::new(IconName::Check).size(px(10.)))
        })
}

fn status_pill(
    label: &'static str,
    color: Hsla,
    soft: Hsla,
    theme: WorkbenchTheme,
) -> impl IntoElement {
    let _ = theme;
    h_flex()
        .flex_shrink_0()
        .h(px(18.))
        .px(px(7.))
        .rounded_full()
        .gap(px(5.))
        .text_size(FONT_SMALL)
        .font_medium()
        .text_color(color)
        .bg(soft)
        .child(div().size(px(5.)).rounded_full().bg(color))
        .child(label)
}

fn thin_progress(
    pct: u8,
    color: Hsla,
    theme: WorkbenchTheme,
    id: &'static str,
) -> impl IntoElement {
    let ratio = (pct.min(100) as f32) / 100.0;
    div()
        .id(SharedString::from(format!("{id}-progress-{pct}")))
        .flex_1()
        .min_w_0()
        .h(px(3.))
        .rounded_full()
        .bg(theme.surface_3)
        .child(
            div()
                .h_full()
                .w(gpui_kit::relative(ratio))
                .rounded_full()
                .bg(color),
        )
}

fn empty_state(
    theme: WorkbenchTheme,
    icon: IconName,
    title: &'static str,
    text: &'static str,
) -> AnyElement {
    v_flex()
        .w_full()
        .items_center()
        .gap(px(7.))
        .py(px(40.))
        .px(px(20.))
        .text_center()
        .child(Icon::new(icon).size(px(20.)).text_color(theme.muted_2))
        .child(
            div()
                .text_size(FONT_ROW_TITLE)
                .font_medium()
                .text_color(theme.fg_2)
                .child(title),
        )
        .when(!text.is_empty(), |el| {
            el.child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child(text),
            )
        })
        .into_any_element()
}

fn log_empty(theme: WorkbenchTheme, text: &'static str) -> AnyElement {
    div()
        .w_full()
        .py(px(20.))
        .text_center()
        .text_size(FONT_META)
        .text_color(theme.muted)
        .child(text)
        .into_any_element()
}

fn truncate_text(text: &str, limit: usize) -> String {
    if text.chars().count() > limit {
        format!("{}…", text.chars().take(limit).collect::<String>())
    } else {
        text.to_owned()
    }
}

fn media_icon(row: &TaskRow) -> IconName {
    match row.kind {
        guyu_api::MediaKind::Movie
        | guyu_api::MediaKind::Tv
        | guyu_api::MediaKind::Anime
        | guyu_api::MediaKind::Variety => IconName::Film,
    }
}

fn task_kind_label(row: &TaskRow) -> String {
    let kind = match row.kind {
        guyu_api::MediaKind::Tv => "剧集",
        guyu_api::MediaKind::Movie => "电影",
        guyu_api::MediaKind::Anime => "动画",
        guyu_api::MediaKind::Variety => "综艺",
    };
    match row.episodes.as_slice() {
        [single] => format!("{kind} · 第 {single} 集"),
        [first, .., last] => format!("{kind} · 第 {first}–{last} 集"),
        [] => kind.to_owned(),
    }
}

impl WorkbenchApp {
    /// 当前连接的快照，供设置窗口展示目标服务器并读取宿主设置。
    pub(crate) fn host_snapshot(&self) -> Option<HostSnapshot> {
        let session = self.session.as_ref()?;
        Some(settings_window::host_snapshot(
            session.generation,
            session.profile.name.clone(),
            session.profile.origin.clone(),
            session.client.clone(),
        ))
    }

    /// 打开独立设置窗口；已经打开时只激活，不新建。
    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.palette.open = false;
        settings_window::open(cx.entity().downgrade(), self.host_snapshot(), cx);
        cx.notify();
    }

    fn select_all_filtered(&mut self, cx: &mut Context<Self>) {
        let selected: Vec<String> = self
            .session
            .as_ref()
            .map(|session| {
                let needle = session.search.read(cx).value().to_lowercase();
                session
                    .tasks
                    .iter()
                    .filter(|row| {
                        session.filter.matches(row)
                            && (needle.is_empty() || row.title.to_lowercase().contains(&needle))
                    })
                    .map(|row| row.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(session) = self.session.as_mut() {
            session.selected_tasks.extend(selected);
        }
        cx.notify();
    }

    fn jump_filter(&mut self, filter: TaskFilter, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut() {
            session.filter = filter;
            session.dock = DockPane::Tasks;
        }
        cx.notify();
    }

    /// 打开任务标签并把底部面板切到它自己的活动。
    fn show_task_activity(&mut self, task_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(TabId::Task(task_id), window, cx);
        if let Some(session) = self.session.as_mut() {
            session.bottom.tab = Some(BottomTab::CurrentTask);
        }
        self.bottom_visible = true;
        cx.notify();
    }
}

/// 推送一条应用内 toast：右上角、自动消失、相同文案替换而非堆叠。
pub(crate) fn push_toast(window: &mut Window, message: &str, failed: bool, cx: &mut App) {
    use gpui_kit::component::{WindowExt as _, notification::Notification};
    let note = if failed {
        Notification::error(message.to_owned())
    } else {
        Notification::success(message.to_owned())
    }
    .id1::<ToastNotice>(message.to_owned())
    .autohide(true)
    .placement(gpui_kit::Anchor::TopRight);
    window.push_notification(note, cx);
}

/// toast 的 id 类型，用于按文案合并同一条提示。
struct ToastNotice;

/// 系统通知的 id 类型，按会话代次 + 任务 ID 去重。
struct TaskStatusNotice;

/// 启动桌面工作台窗口。
pub fn run_desktop() {
    let mut options = TitleBar::window_options();
    options.window_min_size = Some(MAIN_WINDOW_MIN_SIZE);
    let http_client = crate::http_client::ReqwestHttpClient::shared();
    let mut application =
        gpui_kit::application().with_assets(crate::workbench::assets::DesktopAssets);
    match http_client {
        Ok(client) => application = application.with_http_client(client),
        Err(error) => tracing::warn!(%error, "控制台图片加载不可用"),
    }
    application.run(move |cx| {
        gpui_kit::init(cx);
        gpui_kit::component::set_locale("zh-CN");
        preferences::init(cx);
        bind_workbench_keys(cx);
        let launch = crate::workbench::connection::profiles_from_environment();
        if launch.profiles.is_empty() {
            crate::workbench::connection_setup::open(cx);
        } else {
            cx.set_global(launch);
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| WorkbenchApp::new(window, cx))
            })
            .detach_and_log_err(cx);
        }
        cx.activate(true);
    });
}

/// 用给定启动上下文打开工作台窗口，返回窗口真正打开的结果。
pub(crate) fn open_workspace_with(
    cx: &mut App,
    context: crate::workbench::connection::LaunchContext,
) -> Task<gpui_kit::Result<(gpui_kit::AnyWindowHandle, Entity<WorkbenchApp>)>> {
    cx.set_global(context);
    let mut options = TitleBar::window_options();
    options.window_min_size = Some(MAIN_WINDOW_MIN_SIZE);
    // 由首次连接窗口打开时没有可继承的主窗口尺寸，给一个明确的工作台初始尺寸。
    options.window_bounds = Some(gpui_kit::WindowBounds::Windowed(
        gpui_kit::Bounds::centered(None, gpui_kit::size(px(1200.), px(820.)), cx),
    ));
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| WorkbenchApp::new(window, cx))
    })
}

fn bind_workbench_keys(cx: &mut App) {
    #[allow(unused_mut)]
    let mut bindings = vec![
        KeyBinding::new("cmd-k", TogglePalette, None),
        KeyBinding::new("cmd-b", ToggleLeftPanel, None),
        KeyBinding::new("cmd-j", ToggleBottomPanel, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-r", RefreshDocument, None),
        KeyBinding::new("cmd-w", CloseDocument, None),
        KeyBinding::new("cmd-n", NewTaskShortcut, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        // 中文等输入法会把逗号映射成全角字符，两个写法都注册同一命令。
        KeyBinding::new("cmd-，", OpenSettings, None),
    ];
    #[cfg(not(target_os = "macos"))]
    {
        bindings = vec![
            KeyBinding::new("ctrl-k", TogglePalette, None),
            KeyBinding::new("ctrl-b", ToggleLeftPanel, None),
            KeyBinding::new("ctrl-j", ToggleBottomPanel, None),
            KeyBinding::new("ctrl-[", GoBack, None),
            KeyBinding::new("ctrl-]", GoForward, None),
            KeyBinding::new("ctrl-r", RefreshDocument, None),
            KeyBinding::new("ctrl-w", CloseDocument, None),
            KeyBinding::new("ctrl-n", NewTaskShortcut, None),
            KeyBinding::new("ctrl-,", OpenSettings, None),
        ];
    }
    cx.bind_keys(bindings);
}

impl WorkbenchApp {
    fn handle_root_key(
        &mut self,
        event: &gpui_kit::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        if event.keystroke.modifiers.platform && matches!(key, "," | "，") {
            self.open_settings(cx);
            return;
        }
        if key == "escape" {
            self.dismiss_overlay(window, cx);
            return;
        }
        if self.palette.open {
            let query = self.palette.input.read(cx).value().to_string();
            let items = self.palette_items(&query, cx);
            match key {
                "down" | "arrowdown" => {
                    if !items.is_empty() {
                        self.palette.selected = (self.palette.selected + 1) % items.len();
                    }
                    cx.notify();
                }
                "up" | "arrowup" => {
                    if !items.is_empty() {
                        self.palette.selected = if self.palette.selected == 0 {
                            items.len() - 1
                        } else {
                            self.palette.selected - 1
                        };
                    }
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    fn dismiss_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.open {
            self.palette.open = false;
            self.focus_handle.focus(window, cx);
        } else if self.confirm.is_some() {
            self.confirm = None;
        } else if self.new_task.open {
            self.new_task.open = false;
        } else if self.manager.open {
            self.manager.open = false;
        }
        cx.notify();
    }

    fn run_palette_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.palette.input.read(cx).value().to_string();
        let items = self.palette_items(&query, cx);
        if let Some(item) = items.get(self.palette.selected).cloned() {
            self.run_palette(item.action, window, cx);
        }
    }

    fn render_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if self.manager.open {
            overlays.push(self.render_manager(window, cx));
        }
        if self.palette.open {
            overlays.push(self.render_palette(window, cx));
        }
        if self.new_task.open {
            overlays.push(self.render_new_task(window, cx));
        }
        if self.confirm.is_some() {
            overlays.push(self.render_confirm(cx));
        }
        overlays
    }

    fn overlay_backdrop(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        div()
            .id(id)
            .absolute()
            .inset_0()
            .bg(theme.bg.opacity(0.66))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, _, window, cx| view.dismiss_overlay(window, cx)),
            )
            .into_any_element()
    }

    fn overlay_card(
        &self,
        width: Pixels,
        cx: &mut Context<Self>,
        content: impl IntoElement,
    ) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .w(width)
            .max_h(px(640.))
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(content)
            .into_any_element()
    }

    fn dialog_title(
        &self,
        title: &'static str,
        close_id: &'static str,
        theme: WorkbenchTheme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .justify_between()
            .items_center()
            .child(
                div()
                    .text_size(px(15.))
                    .font_semibold()
                    .text_color(theme.fg)
                    .child(title),
            )
            .child(
                Button::new(close_id)
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .tooltip("关闭")
                    .on_click(cx.listener(|view, _, window, cx| view.dismiss_overlay(window, cx))),
            )
            .into_any_element()
    }

    fn render_manager(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let busy = self.manager.busy || self.connecting.is_some();
        let selected = self.manager.selected;
        let active = self.active_profile;
        let mut body = v_flex().w_full().min_w_0().gap(px(10.));

        body = body.child(
            h_flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_semibold()
                        .text_color(theme.fg)
                        .child("连接管理"),
                )
                .child(
                    Button::new("manager-close")
                        .ghost()
                        .small()
                        .icon(IconName::X)
                        .tooltip("关闭连接管理")
                        .on_click(cx.listener(|view, _, _, cx| view.close_manager(cx))),
                ),
        );

        match self.manager.mode {
            ManagerMode::List => {
                body = body.child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.muted)
                        .child("选择服务器后，再点击「连接」。"),
                );
                let mut list = v_flex().gap(px(5.)).max_h(px(260.)).overflow_y_scrollbar();
                for (index, profile) in self.profiles.iter().enumerate() {
                    let id = profile.id;
                    let is_active = active == Some(id);
                    let is_selected = selected == Some(id);
                    let is_testing = self.manager.testing == Some(id);
                    list = list.child(
                        h_flex()
                            .id(SharedString::from(format!("manager-row-{id}")))
                            .gap(px(10.))
                            .px(px(11.))
                            .py(px(8.))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(if is_selected {
                                theme.primary_border
                            } else {
                                theme.border_soft
                            })
                            .bg(if is_selected {
                                theme.selected
                            } else {
                                theme.surface_2
                            })
                            .hover(|row| row.bg(theme.hover))
                            .focusable()
                            .tab_stop(true)
                            .role(gpui_kit::Role::RadioButton)
                            .aria_label(format!("选择连接 {}", profile.name))
                            .aria_selected(is_selected)
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.select_profile(id, cx)),
                            )
                            .on_key_down(cx.listener(
                                move |view, event: &gpui_kit::KeyDownEvent, window, cx| {
                                    match event.keystroke.key.as_str() {
                                        "up" => view.move_selection(-1, cx),
                                        "down" => view.move_selection(1, cx),
                                        "enter" => view.connect_selected_profile(window, cx),
                                        _ => {}
                                    }
                                },
                            ))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size(px(13.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if is_selected {
                                        theme.primary
                                    } else {
                                        theme.muted
                                    })
                                    .when(is_selected, |dot| {
                                        dot.p(px(3.)).child(
                                            div().size_full().rounded_full().bg(theme.primary),
                                        )
                                    }),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(1.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(FONT_BODY)
                                            .font_medium()
                                            .text_color(theme.fg)
                                            .child(profile.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_size(FONT_SMALL)
                                            .text_color(theme.muted)
                                            .child(profile.origin.clone()),
                                    ),
                            )
                            .when(is_testing, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(FONT_TINY)
                                        .text_color(theme.primary)
                                        .child("测试中…"),
                                )
                            })
                            .when(is_active, |row| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(FONT_TINY)
                                        .text_color(theme.done)
                                        .child("当前连接"),
                                )
                            })
                            .when(index == 0, |row| row),
                    );
                }
                body = body.child(
                    div()
                        .id("manager-list")
                        .max_h(px(260.))
                        .overflow_y_scrollbar()
                        .child(list),
                );
                body = body.child(div().text_size(FONT_META).text_color(theme.muted).child(
                    match self.selected_profile() {
                        None => "未选择服务器。".to_owned(),
                        Some(profile) if active == Some(profile.id) => {
                            format!("已连接此服务器（{}）。", profile.name)
                        }
                        Some(profile) => format!("已选择 {}，尚未连接。", profile.name),
                    },
                ));
                body = body.children(self.manager.feedback.clone().map(|(text, ok)| {
                    div()
                        .text_size(FONT_META)
                        .text_color(if ok { theme.done } else { theme.failed })
                        .child(SharedString::from(text))
                }));
                let has_selection = self.manager_has_selection();
                body = body.child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .child(
                            Button::new("manager-add")
                                .outline()
                                .xsmall()
                                .icon(IconName::Plus)
                                .label("添加服务器")
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.start_add_profile(window, cx)
                                })),
                        )
                        .when(has_selection, |row| {
                            row.child(
                                Button::new("manager-edit")
                                    .outline()
                                    .xsmall()
                                    .label("编辑")
                                    .disabled(!self.manager_can_edit())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        if let Some(id) = view.manager.selected {
                                            view.start_edit_profile(id, window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("manager-test")
                                    .outline()
                                    .xsmall()
                                    .label(if self.manager.testing.is_some() {
                                        "测试中…"
                                    } else {
                                        "测试"
                                    })
                                    .loading(self.manager.testing.is_some())
                                    .disabled(!self.manager_can_test())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.test_selected_profile(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("manager-remove")
                                    .ghost()
                                    .xsmall()
                                    .label("移除")
                                    .disabled(!self.manager_can_remove())
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.remove_selected_profile(window, cx)
                                    })),
                            )
                        }),
                );
                body = body.child(
                    h_flex()
                        .justify_end()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            Button::new("manager-dismiss")
                                .ghost()
                                .xsmall()
                                .label("关闭")
                                .on_click(cx.listener(|view, _, _, cx| view.close_manager(cx))),
                        )
                        .child(
                            Button::new("manager-connect")
                                .primary()
                                .xsmall()
                                .label(if busy { "正在处理…" } else { "连接" })
                                .disabled(!self.manager_can_connect())
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.connect_selected_profile(window, cx)
                                })),
                        ),
                );
            }
            ManagerMode::Form(editing) => {
                let editing_existing = editing.is_some();
                body = body.child(
                    v_flex()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(FONT_BODY)
                                .font_medium()
                                .text_color(theme.fg)
                                .child(if editing_existing {
                                    "编辑连接"
                                } else {
                                    "添加服务器"
                                }),
                        )
                        .child(
                            div()
                                .text_size(FONT_TINY)
                                .text_color(theme.muted)
                                .child("API Key 留空表示保持不变；只改名称不会重连。"),
                        ),
                );
                body = body
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(field_label("服务器地址", theme))
                            .child(
                                Input::new(&self.manager.origin)
                                    .id("manager-origin")
                                    .small(),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(field_label("API Key", theme))
                            .child(
                                Input::new(&self.manager.key)
                                    .id("manager-key")
                                    .small()
                                    .mask_toggle()
                                    .content_type(InputContentType::Password),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(field_label("连接名称", theme))
                            .child(Input::new(&self.manager.name).id("manager-name").small())
                            .child(
                                div().text_size(FONT_TINY).text_color(theme.muted).child(
                                    "留空自动命名；本机连接名称不可重复，最多 32 个可见字符。",
                                ),
                            ),
                    )
                    .children(self.manager.error.clone().map(|error| {
                        div()
                            .text_size(FONT_META)
                            .text_color(theme.failed)
                            .child(SharedString::from(error))
                    }))
                    .children(self.manager.feedback.clone().map(|(text, ok)| {
                        div()
                            .text_size(FONT_META)
                            .text_color(if ok { theme.done } else { theme.failed })
                            .child(SharedString::from(text))
                    }))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(6.))
                            .child(
                                Button::new("manager-form-cancel")
                                    .ghost()
                                    .xsmall()
                                    .label("取消")
                                    .disabled(busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.cancel_profile_form(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("manager-form-save")
                                    .primary()
                                    .xsmall()
                                    .label("保存")
                                    .disabled(busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.submit_profile(window, cx)
                                    })),
                            ),
                    );
            }
        }

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .children(Some(self.overlay_backdrop("manager-backdrop", cx)))
            .child(self.overlay_card(px(600.), cx, body))
            .into_any_element()
    }

    fn render_palette(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let query = self.palette.input.read(cx).value().to_string();
        let items = self.palette_items(&query, cx);
        let selected = self.palette.selected.min(items.len().saturating_sub(1));
        let mut list = v_flex().gap(px(2.));
        for (index, item) in items.iter().enumerate() {
            let active = index == selected;
            let action = item.action.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("palette-item-{index}")))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(5.))
                    .when(active, |row| row.bg(theme.primary_soft))
                    .focusable()
                    .tab_stop(true)
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!("{}：{}", item.label, item.hint))
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.run_palette(action.clone(), window, cx)
                    }))
                    .child(
                        h_flex()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(FONT_BODY)
                                    .text_color(if active { theme.fg } else { theme.fg_2 })
                                    .child(item.label.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(FONT_TINY)
                                    .text_color(theme.muted)
                                    .child(item.hint.clone()),
                            ),
                    ),
            );
        }
        if items.is_empty() {
            list = list.child(
                div()
                    .py(px(18.))
                    .text_center()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child("没有匹配的命令或对象。"),
            );
        }
        let card = v_flex()
            .w(px(640.))
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.border_strong)
            .bg(theme.surface)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(Input::new(&self.palette.input).id("palette-input").small())
            .child(
                div()
                    .id("palette-list")
                    .max_h(px(380.))
                    .overflow_y_scrollbar()
                    .child(list),
            )
            .child(
                div()
                    .text_size(FONT_TINY)
                    .text_color(theme.muted)
                    .child("↑↓ 选择 · Enter 执行 · Esc 关闭"),
            );

        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(64.))
            .children(Some(self.overlay_backdrop("palette-backdrop", cx)))
            .child(card)
            .into_any_element()
    }

    fn render_new_task(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let busy = self.new_task.busy;
        let mut kind_buttons = Vec::new();
        for (label, value) in [
            ("自动", None),
            ("剧集", Some(MediaKind::Tv)),
            ("电影", Some(MediaKind::Movie)),
            ("动画", Some(MediaKind::Anime)),
            ("综艺", Some(MediaKind::Variety)),
        ] {
            let selected = self.new_task.kind == value;
            let mut button = Button::new(SharedString::from(format!("new-task-kind-{label}")))
                .xsmall()
                .label(label);
            if selected {
                button = button.primary();
            } else {
                button = button.outline();
            }
            kind_buttons.push(button.on_click(cx.listener(move |view, _, _, cx| {
                view.new_task.kind = value;
                cx.notify();
            })));
        }
        let body = v_flex()
            .gap(px(10.))
            .child(self.dialog_title("新建任务", "new-task-close", theme, cx))
            .child(div().text_size(FONT_META).text_color(theme.muted).child(
                "保存为草稿后不会立即执行：宿主会先补全真实元数据，确认无误再点「开始任务」。",
            ))
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(field_label("片名", theme))
                    .child(
                        Input::new(&self.new_task.title)
                            .id("new-task-title")
                            .small(),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(field_label("媒体类型", theme))
                    .child(h_flex().gap(px(6.)).children(kind_buttons)),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(field_label(
                        "季（选填，如 7；片名里写「第七季」也会识别）",
                        theme,
                    ))
                    .child(
                        Input::new(&self.new_task.season)
                            .id("new-task-season")
                            .small(),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(field_label(
                        "集号（选填，如 203 或 1-5,7；留空=自动补全）",
                        theme,
                    ))
                    .child(
                        Input::new(&self.new_task.episode)
                            .id("new-task-episode")
                            .small(),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(field_label("分享链接（选填，跳过搜索）", theme))
                    .child(
                        Input::new(&self.new_task.share_url)
                            .id("new-task-share")
                            .small(),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .child(field_label("方案（选填，默认方案）", theme))
                    .child(
                        Input::new(&self.new_task.profile)
                            .id("new-task-profile")
                            .small(),
                    ),
            )
            .children(self.new_task.error.clone().map(|error| {
                div()
                    .text_size(FONT_META)
                    .text_color(theme.failed)
                    .child(SharedString::from(error))
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        Button::new("new-task-cancel")
                            .ghost()
                            .xsmall()
                            .label("取消")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.new_task.open = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("new-task-submit")
                            .primary()
                            .xsmall()
                            .label(if busy { "保存中…" } else { "保存草稿" })
                            .disabled(busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.submit_new_task(window, cx)),
                            ),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .children(Some(self.overlay_backdrop("new-task-backdrop", cx)))
            .child(self.overlay_card(px(460.), cx, body))
            .into_any_element()
    }

    fn render_confirm(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let confirm = self.confirm.as_ref().expect("confirm checked by caller");
        let body = v_flex()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(14.))
                    .font_semibold()
                    .text_color(theme.fg)
                    .child(confirm.title.clone()),
            )
            .child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child(confirm.body.clone()),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        Button::new("confirm-cancel")
                            .ghost()
                            .xsmall()
                            .label("返回")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.confirm = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-ok")
                            .danger()
                            .xsmall()
                            .label("确认")
                            .on_click(
                                cx.listener(|view, _, window, cx| view.confirm_action(window, cx)),
                            ),
                    ),
            );
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .children(Some(self.overlay_backdrop("confirm-backdrop", cx)))
            .child(self.overlay_card(px(420.), cx, body))
            .into_any_element()
    }
}

fn field_label(text: &'static str, theme: WorkbenchTheme) -> impl IntoElement {
    div()
        .text_size(FONT_TINY)
        .text_color(theme.muted)
        .child(text)
}
