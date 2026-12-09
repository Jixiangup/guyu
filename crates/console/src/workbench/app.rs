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
    IntoElement, KeyBinding, MouseButton, ParentElement as _, Pixels, Point, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window,
    actions,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex, h_resizable,
        input::{Input, InputContentType, InputEvent, InputState},
        resizable_panel,
        scroll::ScrollableElement as _,
        status_bar::StatusBar,
        v_flex, v_resizable,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use guyu_api::{CatalogVersion, RunStatus, TaskEvent, TaskRow};
use guyu_client::{Client, ExtensionCatalogSnapshot};

use crate::{
    extensions::Extensions,
    settings::Settings,
    store::Store,
    task_detail::TaskDetail,
    workbench::state::{
        TabId, TabSet, TaskFilter, can_cancel, can_delete, can_retry, context_targets,
        filter_tasks, format_host_clock, format_host_short,
    },
    workbench::theme::{
        BREADCRUMB_HEIGHT, CHECKBOX_SIZE, DOC_PADDING_BOTTOM, DOC_PADDING_TOP, DOC_PADDING_X,
        DOCK_DEFAULT_WIDTH, DOCK_HEAD_HEIGHT, DOCK_MAX_WIDTH, DOCK_MIN_WIDTH, FONT_BODY, FONT_META,
        FONT_ROW_TITLE, FONT_SMALL, FONT_TINY, LOG_LEVEL_WIDTH, LOG_TIME_WIDTH,
        PANEL_DEFAULT_HEIGHT, PANEL_HEAD_HEIGHT, ROW_THUMB_HEIGHT, ROW_THUMB_WIDTH,
        STATUSBAR_HEIGHT, TABBAR_HEIGHT, WorkbenchTheme,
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
    DismissOverlay
]);

const DEFAULT_ORIGIN: &str = "http://127.0.0.1:5266";
const CONSOLE_TITLE: &str = "Guyu 控制台";
const TASK_LIMIT: usize = 200;
const EVENT_LIMIT: usize = 2000;
const RECONNECT_DELAY: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
struct HostProfile {
    id: u64,
    name: String,
    origin: String,
    api_key: String,
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum EventLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum LevelFilter {
    All,
    Warn,
    Error,
}

impl LevelFilter {
    fn matches(self, level: EventLevel) -> bool {
        match self {
            Self::All => true,
            Self::Warn => matches!(level, EventLevel::Warn | EventLevel::Error),
            Self::Error => level == EventLevel::Error,
        }
    }

    #[allow(dead_code)]
    fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Warn => "警告+",
            Self::Error => "错误",
        }
    }
}

#[derive(Clone, Debug)]
struct TaskLogEntry {
    at: i64,
    task_id: Option<String>,
    level: EventLevel,
    text: String,
}

#[derive(Clone, Debug)]
struct HostLogEntry {
    at: i64,
    kind: &'static str,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BatchKind {
    Retry,
    Delete,
    Confirm(String),
}

#[derive(Default)]
struct BottomState {
    tab: Option<BottomTab>,
    level: Option<LevelFilter>,
    paused: bool,
    paused_len: usize,
    pending: usize,
}

impl BottomState {
    fn tab(&self) -> BottomTab {
        self.tab.unwrap_or(BottomTab::Log)
    }

    fn level(&self) -> LevelFilter {
        self.level.unwrap_or(LevelFilter::All)
    }
}

struct Session {
    generation: u64,
    profile: HostProfile,
    client: Client,
    tasks: Vec<TaskRow>,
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
    settings: Option<Entity<Settings>>,
    catalog: Option<CatalogVersion>,
    task_events: Vec<TaskLogEntry>,
    host_events: Vec<HostLogEntry>,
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

    fn upsert_task(&mut self, row: TaskRow) {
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
        self.tasks.truncate(TASK_LIMIT);
    }

    fn retain_open_task_tabs(&mut self) {
        let existing: BTreeSet<String> = self.tasks.iter().map(|row| row.id.clone()).collect();
        let stale: Vec<TabId> = self
            .tabs
            .tabs()
            .iter()
            .filter(|tab| matches!(tab, TabId::Task(id) if !existing.contains(id)))
            .cloned()
            .collect();
        for tab in stale {
            self.tabs.remove(&tab);
        }
    }

    fn push_task_event(&mut self, event: &TaskEvent) {
        let (level, text) = task_event_text(event);
        self.task_events.push(TaskLogEntry {
            at: event.at,
            task_id: Some(event.task_id.clone()),
            level,
            text,
        });
        if self.task_events.len() > EVENT_LIMIT {
            let overflow = self.task_events.len() - EVENT_LIMIT;
            self.task_events.drain(0..overflow);
            if self.bottom.paused {
                self.bottom.paused_len = self.bottom.paused_len.saturating_sub(overflow);
            }
        }
        if self.bottom.paused {
            self.bottom.pending += 1;
        }
    }

    fn push_host_event(&mut self, at: i64, kind: &'static str, text: String) {
        self.host_events.push(HostLogEntry { at, kind, text });
        if self.host_events.len() > EVENT_LIMIT {
            let overflow = self.host_events.len() - EVENT_LIMIT;
            self.host_events.drain(0..overflow);
        }
    }
}

fn task_event_text(event: &TaskEvent) -> (EventLevel, String) {
    if let Some(error) = &event.error {
        return (EventLevel::Error, error.clone());
    }
    if let Some(message) = &event.message {
        let level = match event.status {
            RunStatus::Failed | RunStatus::Partial => EventLevel::Warn,
            _ => EventLevel::Info,
        };
        return (level, message.clone());
    }
    if !event.candidates.is_empty() {
        return (
            EventLevel::Warn,
            format!("等待选择资源：{} 个候选", event.candidates.len()),
        );
    }
    let label = status_label(event.status);
    match &event.step_label {
        Some(step) if !step.is_empty() => (
            EventLevel::Info,
            format!("{label} · {}% · {step}", event.progress),
        ),
        _ => (EventLevel::Info, format!("{label} · {}%", event.progress)),
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or_default()
}

fn status_label(status: RunStatus) -> &'static str {
    match status {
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

struct ManagerState {
    open: bool,
    editing: bool,
    name: Entity<InputState>,
    origin: Entity<InputState>,
    key: Entity<InputState>,
    error: Option<String>,
    feedback: Option<(String, bool)>,
    testing: Option<u64>,
}

struct PaletteState {
    open: bool,
    input: Entity<InputState>,
    selected: usize,
}

struct NewTaskState {
    open: bool,
    title: Entity<InputState>,
    episode: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

#[derive(Clone, Debug)]
enum ConfirmAction {
    SwitchProfile(u64),
    Disconnect,
    Batch(BatchKind, Vec<String>),
}

struct ConfirmState {
    title: SharedString,
    body: SharedString,
    action: ConfirmAction,
}

#[derive(Clone, Debug)]
enum ContextTarget {
    Tab(usize),
    Task(String),
}

struct ContextMenuState {
    target: ContextTarget,
    position: Point<gpui_kit::Pixels>,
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
    context_menu: Option<ContextMenuState>,
    notice: Option<(String, bool)>,
    left_visible: bool,
    bottom_visible: bool,
    background_tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl WorkbenchApp {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let origin_default = std::env::var("GUYU_CONSOLE_ORIGIN")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ORIGIN.to_owned());
        let key_default = std::env::var("GUYU_CONSOLE_API_KEY").unwrap_or_default();
        let auto_connect = !key_default.trim().is_empty();

        let manager = ManagerState {
            open: false,
            editing: false,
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
        };
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索任务、扩展或运行命令"));
        let new_task = NewTaskState {
            open: false,
            title: cx.new(|cx| InputState::new(window, cx).placeholder("例如：葬送的芙莉莲")),
            episode: cx.new(|cx| InputState::new(window, cx).placeholder("选填，1–9999")),
            error: None,
            busy: false,
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let profile = HostProfile {
            id: 1,
            name: "本机".to_owned(),
            origin: origin_default,
            api_key: key_default,
        };
        let profile_id = profile.id;
        let mut app = Self {
            focus_handle,
            profiles: vec![profile],
            active_profile: None,
            next_profile_id: 2,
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
            context_menu: None,
            notice: None,
            left_visible: true,
            bottom_visible: true,
            background_tasks: Vec::new(),
            _subscriptions: Vec::new(),
        };

        let subscriptions = [&app.manager.name, &app.manager.origin, &app.manager.key]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |view, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.submit_profile(window, cx);
                    }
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

        if auto_connect {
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
            let result = client.list_tasks().await;
            if view
                .update_in(cx, |view, window, cx| {
                    if view.connecting != Some(id) {
                        return;
                    }
                    match result {
                        Ok(rows) => {
                            view.connecting = None;
                            view.connection_task = None;
                            view.active_profile = Some(id);
                            view.install_session(
                                window,
                                cx,
                                profile.clone(),
                                generation,
                                client,
                                rows,
                            );
                        }
                        Err(error) => {
                            view.connecting = None;
                            view.connection_task = None;
                            view.connection_error =
                                Some(format!("无法连接 {}：{error}", profile.origin));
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

    fn install_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        profile: HostProfile,
        generation: u64,
        client: Client,
        rows: Vec<TaskRow>,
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
            settings: None,
            catalog: None,
            task_events: Vec::new(),
            host_events: Vec::new(),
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
        session.tasks.truncate(TASK_LIMIT);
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
                                    let needs_details = view
                                        .update_in(cx, |view, _, cx| {
                                            view.on_task_event(generation, &event, cx)
                                        })
                                        .unwrap_or(false);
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
                if let Ok(rows) = client.list_tasks().await
                    && view
                        .update_in(cx, |view, _, cx| {
                            if let Some(session) = view.session.as_mut()
                                && session.generation == generation
                            {
                                for row in rows {
                                    session.upsert_task(row);
                                }
                                session.retain_open_task_tabs();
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
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        if session.generation != generation {
            return false;
        }
        session.push_task_event(event);
        let known = if let Some(row) = session.tasks.iter_mut().find(|row| row.id == event.task_id)
        {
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
        cx.notify();
        !known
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
        session.retain_open_task_tabs();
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
            TabId::Settings => {
                let needs_settings = self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.settings.is_none());
                if needs_settings {
                    let client = self
                        .session
                        .as_ref()
                        .map(|session| session.client.clone())
                        .expect("session checked above");
                    let settings = cx.new(|cx| Settings::new(window, cx, client));
                    if let Some(session) = self.session.as_mut() {
                        session.settings = Some(settings);
                    }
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

    fn focus_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.session.as_ref().and_then(|session| {
            session
                .tabs
                .tabs()
                .get(index)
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
            Some(TabId::Settings) => {
                if let Some(settings) = session.settings.clone() {
                    settings.update(cx, |settings, cx| settings.reload(window, cx));
                }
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
        let raw_episode = self.new_task.episode.read(cx).value();
        let episode = if raw_episode.trim().is_empty() {
            None
        } else {
            match raw_episode.trim().parse::<u32>() {
                Ok(value) if (1..=9999).contains(&value) => Some(value),
                _ => {
                    self.new_task.error = Some("集号应为 1 到 9999 的整数。".to_owned());
                    cx.notify();
                    return;
                }
            }
        };
        let client = session.client.clone();
        let generation = session.generation;
        self.new_task.busy = true;
        let request = cx.spawn_in(window, async move |view, cx| {
            let result = client.create_task(&title, episode, None).await;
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
                            view.open_tab(TabId::Task(id), window, cx);
                        }
                        Err(error) => view.new_task.error = Some(error.to_string()),
                    }
                    cx.notify();
                })
                .is_err()
            {
                tracing::debug!("创建任务结果到达时窗口已关闭");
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

    fn context_task_targets(&self, clicked: &str) -> Vec<String> {
        self.session
            .as_ref()
            .map(|session| context_targets(&session.selected_tasks, clicked))
            .unwrap_or_else(|| vec![clicked.to_owned()])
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
            ConfirmAction::Disconnect => self.disconnect(cx),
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
        self.manager.editing = false;
        self.manager.error = None;
        self.manager.feedback = None;
        self.manager
            .name
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.manager
            .key
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.manager.origin.update(cx, |input, cx| {
            let active = self
                .active_profile
                .and_then(|id| self.profiles.iter().find(|profile| profile.id == id))
                .map(|profile| profile.origin.clone());
            if let Some(origin) = active {
                input.set_value(origin, window, cx);
            }
        });
        cx.notify();
    }

    fn submit_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.manager.editing {
            return;
        }
        let name = self.manager.name.read(cx).value().trim().to_owned();
        let origin = self.manager.origin.read(cx).value().trim().to_owned();
        let key = self.manager.key.read(cx).value().to_string();
        if name.is_empty() {
            self.manager.error = Some("请填写连接名称。".to_owned());
            cx.notify();
            return;
        }
        if !(origin.starts_with("http://") || origin.starts_with("https://")) {
            self.manager.error = Some("服务器地址需要以 http:// 或 https:// 开头。".to_owned());
            cx.notify();
            return;
        }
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
        self.manager.editing = false;
        self.manager.error = None;
        self.manager.feedback = Some(("已添加连接".to_owned(), false));
        self.manager
            .key
            .update(cx, |input, cx| input.set_value("", window, cx));
        // 新连接默认不自动切换，由用户点“连接”。
        let _ = window;
        cx.notify();
    }

    fn test_profile(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(id).cloned() else {
            return;
        };
        let client = match Client::new(&profile.origin, &profile.api_key) {
            Ok(client) => client,
            Err(error) => {
                self.manager.feedback = Some((error.to_string(), true));
                cx.notify();
                return;
            }
        };
        self.manager.testing = Some(id);
        self.manager.feedback = None;
        cx.spawn_in(window, async move |view, cx| {
            let result = client.list_tasks().await;
            if view
                .update_in(cx, |view, _, cx| {
                    view.manager.testing = None;
                    view.manager.feedback = Some(match result {
                        Ok(rows) => (
                            format!("{} 连接正常，读取到 {} 个任务", profile.origin, rows.len()),
                            false,
                        ),
                        Err(error) => (format!("连接失败：{error}"), true),
                    });
                    cx.notify();
                })
                .is_err()
            {
                tracing::debug!("连接测试结果到达时窗口已关闭");
            }
        })
        .detach();
        cx.notify();
    }

    fn remove_profile(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.active_profile == Some(id) {
            return;
        }
        self.profiles.retain(|profile| profile.id != id);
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
            TabId::Settings => "设置".to_owned(),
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
            PaletteAction::OpenSettings => self.open_tab(TabId::Settings, window, cx),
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
            let result = client.list_tasks().await;
            if let Err(error) = view.update(cx, |view, cx| {
                if let Some(session) = view.session.as_mut()
                    && session.generation == generation
                {
                    match result {
                        Ok(rows) => {
                            for row in rows {
                                session.upsert_task(row);
                            }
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
        let theme = WorkbenchTheme::get(cx);
        let notice = self
            .session
            .as_ref()
            .and_then(|session| session.notice.clone())
            .or_else(|| self.notice.clone());
        let body_height = window.viewport_size().height
            - px(34.)
            - STATUSBAR_HEIGHT
            - if notice.is_some() { px(24.) } else { px(0.) };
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
                    .h(body_height)
                    .w_full()
                    .min_h_0()
                    .min_w_0()
                    .pt(px(4.))
                    .overflow_hidden()
                    .child(if self.session.is_some() {
                        self.render_workspace(window, cx).into_any_element()
                    } else {
                        self.render_connection_landing(cx).into_any_element()
                    }),
            )
            .children(notice.map(|(message, failed)| self.render_notice(message, failed, cx)))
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
        TitleBar::new().child(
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
                        .child(
                            div()
                                .text_size(FONT_ROW_TITLE)
                                .font_semibold()
                                .text_color(theme.fg_2)
                                .child(CONSOLE_TITLE),
                        )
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
                    div().w(px(420.)).flex_shrink(1.0).child(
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
                            .on_click(
                                cx.listener(|view, _, window, cx| view.toggle_palette(window, cx)),
                            ),
                    ),
                )
                .child(div().flex_1())
                .child(
                    h_flex().flex_shrink_0().gap(px(2.)).child(
                        Button::new("titlebar-theme")
                            .ghost()
                            .small()
                            .icon(if theme.is_dark() {
                                IconName::Sun
                            } else {
                                IconName::Moon
                            })
                            .tooltip("切换主题")
                            .on_click(cx.listener(|view, _, _, cx| view.toggle_theme(cx))),
                    ),
                ),
        )
    }

    fn render_connection_landing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(18.))
                    .font_semibold()
                    .text_color(theme.fg)
                    .child(CONSOLE_TITLE),
            )
            .child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child("连接 Guyu 宿主后，从左侧任务与扩展面板开始工作。"),
            )
            .child(
                Button::new("landing-connect")
                    .primary()
                    .small()
                    .label(if self.connecting.is_some() {
                        "正在连接…"
                    } else {
                        "连接管理…"
                    })
                    .disabled(self.connecting.is_some())
                    .on_click(cx.listener(|view, _, window, cx| view.open_manager(window, cx))),
            )
            .children(self.connection_error.clone().map(|error| {
                div()
                    .max_w(px(720.))
                    .text_size(FONT_META)
                    .text_color(theme.failed)
                    .child(SharedString::from(error))
            }))
    }

    fn render_workspace(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
                            .child(self.render_dock(cx)),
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
                                    v_resizable("workbench-center")
                                        .child(resizable_panel().child(self.render_document(cx)))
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
            )
            .into_any_element()
    }

    fn render_dock(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().size_full().into_any_element();
        };
        let pane = session.dock;
        let task_pane = pane == DockPane::Tasks;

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

        let list = v_flex()
            .flex_1()
            .min_h_0()
            .id("dock-list")
            .overflow_y_scrollbar()
            .px(px(6.))
            .pb(px(10.))
            .children(if task_pane {
                vec![self.render_task_rows(cx)]
            } else {
                vec![self.render_extension_rows(cx)]
            });

        let footer = h_flex()
            .flex_shrink_0()
            .gap(px(2.))
            .px(px(6.))
            .py(px(5.))
            .border_t_1()
            .border_color(theme.border_soft)
            .child(self.dock_foot_button(
                "dock-store",
                IconName::Store,
                "商店",
                cx,
                |view, window, cx| view.open_tab(TabId::Store, window, cx),
            ))
            .child(self.dock_foot_button(
                "dock-settings",
                IconName::Settings,
                "设置",
                cx,
                |view, window, cx| view.open_tab(TabId::Settings, window, cx),
            ));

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
                    .when(!session.selected_tasks.is_empty(), |dock| {
                        dock.child(self.render_batch_bar(cx))
                    })
            })
            .child(list)
            .child(footer)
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

    fn dock_foot_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        div()
            .id(id)
            .flex_1()
            .h(px(24.))
            .px(px(6.))
            .rounded(px(5.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(FONT_META)
            .text_color(theme.muted)
            .hover(|button| button.bg(theme.hover).text_color(theme.fg_2))
            .focusable()
            .tab_stop(true)
            .role(gpui_kit::Role::Button)
            .aria_label(label)
            .on_click(cx.listener(move |view, _, window, cx| action(view, window, cx)))
            .child(Icon::new(icon).size(px(13.)))
            .child(label)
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

    fn render_task_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().into_any_element();
        };
        let needle = session.search.read(cx).value().to_string();
        let visible: Vec<&TaskRow> = filter_tasks(&session.tasks, session.filter, &needle);
        if visible.is_empty() {
            return empty_state(
                theme,
                IconName::Inbox,
                if session.tasks.is_empty() {
                    "这个连接还没有任务"
                } else {
                    "没有符合条件的任务"
                },
                if session.tasks.is_empty() {
                    "在宿主上新建任务，或切换到其他连接。"
                } else {
                    "换个关键词，或清除筛选。"
                },
            );
        }
        let active = session
            .tabs
            .active()
            .and_then(TabId::task_id)
            .map(str::to_owned);
        let mut list = v_flex().w_full();
        for row in visible {
            list = list.child(self.render_task_row(row, active.as_deref(), cx));
        }
        list.into_any_element()
    }

    fn render_task_row(
        &self,
        row: &TaskRow,
        active: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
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
        let meta = format!(
            "{} · {}",
            task_kind_label(row),
            row.step_label.as_deref().unwrap_or("等待步骤")
        );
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
        let context = {
            let id = id.clone();
            cx.listener(move |view, event: &gpui_kit::MouseDownEvent, _, cx| {
                view.context_menu = Some(ContextMenuState {
                    target: ContextTarget::Task(id.clone()),
                    position: event.position,
                });
                cx.notify();
            })
        };
        div()
            .id(SharedString::from(format!("task-row-{id}")))
            .relative()
            .flex()
            .items_start()
            .gap(px(7.))
            .w_full()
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
                    .on_mouse_down(MouseButton::Right, context)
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
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(media_icon(row)).size(px(17.))),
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
            let context = {
                let weak = weak.clone();
                move |event: &gpui_kit::MouseDownEvent, window: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    if let Some(entity) = weak.upgrade() {
                        entity.update(cx, |view, cx| {
                            view.context_menu = Some(ContextMenuState {
                                target: ContextTarget::Tab(index),
                                position: event.position,
                            });
                            view.focus_tab(index, window, cx);
                            cx.notify();
                        });
                    }
                }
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
                .on_mouse_down(MouseButton::Right, context)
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
            TabId::Settings => {
                crumb = crumb.child("设置");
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
            TabId::Settings => match &session.settings {
                Some(settings) => settings.clone().into_any_element(),
                None => empty_state(theme, IconName::Settings, "设置尚未加载", ""),
            },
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
                    .on_click(cx.listener(|view, _, _, cx| {
                        if let Some(session) = view.session.as_mut() {
                            if session.bottom.paused {
                                session.bottom.paused = false;
                                session.bottom.pending = 0;
                            } else {
                                session.bottom.paused = true;
                                session.bottom.paused_len = session.task_events.len();
                                session.bottom.pending = 0;
                            }
                        }
                        cx.notify();
                    })),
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

        let body: AnyElement = match session.bottom.tab() {
            BottomTab::HostEvents => self.render_host_events(cx),
            BottomTab::Log => self.render_log_view(None, cx),
            BottomTab::CurrentTask => match session.active_task_id().map(str::to_owned) {
                Some(id) => self.render_log_view(Some(id), cx),
                None => div()
                    .p(px(20.))
                    .w_full()
                    .text_center()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child("当前标签不是任务。选中任务标签后这里会跟随它的活动。")
                    .into_any_element(),
            },
        };

        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(theme.panel)
            .border_t_1()
            .border_color(theme.border)
            .child(head)
            .child(
                div()
                    .id("bottom-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .py(px(4.))
                    .child(body),
            )
            .into_any_element()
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

    fn render_log_view(&self, task_id: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().into_any_element();
        };
        let level = session.bottom.level();
        if let Some(id) = &task_id {
            let title = session
                .task_by_id(id)
                .map(|row| row.title.clone())
                .unwrap_or_else(|| id.clone());
            let entries: Vec<&TaskLogEntry> = session
                .task_events
                .iter()
                .filter(|entry| entry.task_id.as_deref() == Some(id.as_str()))
                .collect();
            let count = entries.len();
            let visible: Vec<&TaskLogEntry> = entries
                .into_iter()
                .filter(|entry| level.matches(entry.level))
                .collect();
            let scope = h_flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .pt(px(2.))
                .pb(px(5.))
                .mb(px(3.))
                .border_b_1()
                .border_color(theme.border_soft)
                .text_size(px(11.))
                .text_color(theme.fg_2)
                .child(
                    Icon::new(IconName::FileText)
                        .size(px(12.))
                        .text_color(theme.primary),
                )
                .child(div().min_w_0().truncate().child(SharedString::from(title)))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(theme.muted)
                        .child(format!("{count} 条 · 只显示这个任务")),
                );
            if visible.is_empty() {
                return v_flex()
                    .w_full()
                    .child(scope)
                    .child(log_empty(theme, "这个任务还没有活动记录。"))
                    .into_any_element();
            }
            return v_flex()
                .w_full()
                .child(scope)
                .children(visible.into_iter().map(|entry| self.log_line(entry, cx)))
                .into_any_element();
        }

        let entries: Vec<&TaskLogEntry> = session
            .task_events
            .iter()
            .filter(|entry| level.matches(entry.level))
            .collect();
        if entries.is_empty() {
            return log_empty(
                theme,
                if level == LevelFilter::All {
                    "还没有宿主任务事件。"
                } else {
                    "没有匹配当前级别的日志。"
                },
            );
        }
        v_flex()
            .w_full()
            .children(entries.into_iter().map(|entry| self.log_line(entry, cx)))
            .into_any_element()
    }

    fn log_line(&self, entry: &TaskLogEntry, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let task_id = entry.task_id.clone();
        let (level_text, level_color) = match entry.level {
            EventLevel::Debug => ("调试", theme.muted_2),
            EventLevel::Info => ("信息", theme.running),
            EventLevel::Warn => ("警告", theme.parked),
            EventLevel::Error => ("错误", theme.failed),
        };
        let row = h_flex()
            .w_full()
            .items_baseline()
            .gap(px(8.))
            .px(px(12.))
            .py(px(3.))
            .text_size(px(11.5))
            .hover(|el| el.bg(theme.hover))
            .child(
                div()
                    .flex_shrink_0()
                    .w(LOG_TIME_WIDTH)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(FONT_SMALL)
                    .text_color(theme.muted_2)
                    .child(format_host_clock(entry.at)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .w(LOG_LEVEL_WIDTH)
                    .text_size(FONT_TINY)
                    .text_color(level_color)
                    .child(level_text),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.fg_2)
                    .child(entry.text.clone()),
            );
        match task_id {
            Some(id) => {
                let weak = cx.entity().downgrade();
                row.id(SharedString::from(format!("log-{}-{}", entry.at, id)))
                    .focusable()
                    .tab_stop(true)
                    .role(gpui_kit::Role::Button)
                    .aria_label(format!(
                        "{} {} {}",
                        format_host_clock(entry.at),
                        level_text,
                        entry.text
                    ))
                    .on_click(move |_, window, cx| {
                        if let Some(entity) = weak.upgrade() {
                            entity.update(cx, |view, cx| {
                                view.open_tab(TabId::Task(id.clone()), window, cx);
                            });
                        }
                    })
                    .into_any_element()
            }
            None => row
                .id(SharedString::from(format!(
                    "log-{}-{}",
                    entry.at,
                    entry.text.len()
                )))
                .into_any_element(),
        }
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
                session.bottom.paused_len = session.task_events.len();
                session.bottom.pending = 0;
            }
            BottomTab::Log => {
                session.task_events.clear();
                session.bottom.paused_len = 0;
                session.bottom.pending = 0;
            }
        }
        session.notice = Some(("已清空当前视图（宿主记录不受影响）".to_owned(), false));
        cx.notify();
    }

    fn render_host_events(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(session) = &self.session else {
            return v_flex().into_any_element();
        };
        if session.host_events.is_empty() {
            return log_empty(theme, "还没有目录快照、连接或重载事件。");
        }
        v_flex()
            .w_full()
            .children(session.host_events.iter().rev().map(|event| {
                h_flex()
                    .w_full()
                    .items_baseline()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(3.))
                    .text_size(px(11.5))
                    .hover(|el| el.bg(theme.hover))
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(LOG_TIME_WIDTH)
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(FONT_SMALL)
                            .text_color(theme.muted_2)
                            .child(format_host_clock(event.at)),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .w(LOG_LEVEL_WIDTH)
                            .text_size(FONT_TINY)
                            .text_color(theme.primary)
                            .child(event.kind),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.fg_2)
                            .child(event.text.clone()),
                    )
            }))
            .into_any_element()
    }

    fn render_notice(
        &self,
        message: String,
        failed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        h_flex()
            .flex_shrink_0()
            .h(px(24.))
            .gap(px(8.))
            .px(px(10.))
            .border_t_1()
            .border_color(theme.border_soft)
            .bg(if failed {
                theme.failed_soft
            } else {
                theme.done_soft
            })
            .text_size(FONT_META)
            .text_color(if failed { theme.failed } else { theme.fg_2 })
            .child(div().flex_1().min_w_0().truncate().child(message))
            .child(
                Button::new("notice-dismiss")
                    .ghost()
                    .xsmall()
                    .size(px(16.))
                    .icon(IconName::X)
                    .tooltip("关闭提示")
                    .on_click(cx.listener(|view, _, _, cx| {
                        if let Some(session) = view.session.as_mut() {
                            session.notice = None;
                        }
                        view.notice = None;
                        cx.notify();
                    })),
            )
    }

    fn render_statusbar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let (running, parked, failed) = self.task_counts();
        let compact = window.viewport_size().width < px(1000.);
        let connection = match (&self.session, self.connecting) {
            (Some(session), _) => {
                let host = session
                    .profile
                    .origin
                    .trim_start_matches("http://")
                    .trim_start_matches("https://")
                    .trim_end_matches('/');
                format!("{} · {}", session.profile.name, host)
            }
            (None, Some(_)) => "正在连接…".to_owned(),
            (None, None) => "未连接".to_owned(),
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
            .left(status_button(
                "status-connection",
                Some(IconName::Server),
                connection,
                "连接管理",
                theme,
                cx,
                |view, window, cx| view.open_manager(window, cx),
            ))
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
        guyu_api::MediaKind::Movie | guyu_api::MediaKind::Tv | guyu_api::MediaKind::Anime => {
            IconName::Film
        }
    }
}

fn task_kind_label(row: &TaskRow) -> String {
    let kind = match row.kind {
        guyu_api::MediaKind::Tv => "剧集",
        guyu_api::MediaKind::Movie => "电影",
        guyu_api::MediaKind::Anime => "动画",
    };
    match row.episodes.as_slice() {
        [single] => format!("{kind} · 第 {single} 集"),
        [first, .., last] => format!("{kind} · 第 {first}–{last} 集"),
        [] => kind.to_owned(),
    }
}

impl WorkbenchApp {
    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        let mode = crate::workbench::theme::toggled_mode(cx);
        gpui_kit::component::Theme::change(mode, None, cx);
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

    fn show_activity_for(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_tab_index(index, window, cx);
        if let Some(session) = self.session.as_mut() {
            session.bottom.tab = Some(BottomTab::CurrentTask);
        }
        self.bottom_visible = true;
        cx.notify();
    }
}

/// 启动桌面工作台窗口。
pub fn run_desktop() {
    let options = TitleBar::window_options();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            bind_workbench_keys(cx);
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| WorkbenchApp::new(window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}

fn bind_workbench_keys(cx: &mut App) {
    #[allow(unused_mut)]
    let mut bindings = vec![
        KeyBinding::new("escape", DismissOverlay, None),
        KeyBinding::new("cmd-k", TogglePalette, None),
        KeyBinding::new("cmd-b", ToggleLeftPanel, None),
        KeyBinding::new("cmd-j", ToggleBottomPanel, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-r", RefreshDocument, None),
        KeyBinding::new("cmd-w", CloseDocument, None),
        KeyBinding::new("cmd-n", NewTaskShortcut, None),
    ];
    #[cfg(not(target_os = "macos"))]
    {
        bindings = vec![
            KeyBinding::new("escape", DismissOverlay, None),
            KeyBinding::new("ctrl-k", TogglePalette, None),
            KeyBinding::new("ctrl-b", ToggleLeftPanel, None),
            KeyBinding::new("ctrl-j", ToggleBottomPanel, None),
            KeyBinding::new("ctrl-[", GoBack, None),
            KeyBinding::new("ctrl-]", GoForward, None),
            KeyBinding::new("ctrl-r", RefreshDocument, None),
            KeyBinding::new("ctrl-w", CloseDocument, None),
            KeyBinding::new("ctrl-n", NewTaskShortcut, None),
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
        } else if self.context_menu.is_some() {
            self.context_menu = None;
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

    fn render_overlays(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if self.context_menu.is_some() {
            overlays.push(self.render_context_menu(cx));
        }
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

    fn render_manager(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let manager = &self.manager;
        let busy = manager.testing.is_some() || self.connecting.is_some();

        let mut list = v_flex().gap(px(4.));
        for profile in &self.profiles {
            let id = profile.id;
            let active = self.active_profile == Some(id);
            let testing = manager.testing == Some(id);
            list = list.child(
                h_flex()
                    .justify_between()
                    .gap(px(10.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if active {
                        theme.primary_border
                    } else {
                        theme.border_soft
                    })
                    .bg(if active {
                        theme.primary_soft
                    } else {
                        theme.surface_2
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(FONT_BODY)
                                            .font_medium()
                                            .text_color(theme.fg)
                                            .child(profile.name.clone()),
                                    )
                                    .when(active, |row| {
                                        row.child(
                                            div()
                                                .text_size(FONT_TINY)
                                                .text_color(theme.done)
                                                .child("当前连接"),
                                        )
                                    }),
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
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(4.))
                            .when(!active, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!(
                                        "profile-connect-{id}"
                                    )))
                                    .outline()
                                    .xsmall()
                                    .label(if testing { "连接中…" } else { "连接" })
                                    .disabled(busy)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.request_switch_profile(id, window, cx)
                                    })),
                                )
                            })
                            .child(
                                Button::new(SharedString::from(format!("profile-test-{id}")))
                                    .ghost()
                                    .xsmall()
                                    .label(if testing { "测试中…" } else { "测试" })
                                    .disabled(busy)
                                    .on_click(cx.listener(move |view, _, window, cx| {
                                        view.test_profile(id, window, cx)
                                    })),
                            )
                            .when(!active && self.profiles.len() > 1, |row| {
                                row.child(
                                    Button::new(SharedString::from(format!("profile-remove-{id}")))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Trash)
                                        .tooltip("移除连接")
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.remove_profile(id, cx)
                                        })),
                                )
                            }),
                    ),
            );
        }

        let form = manager.editing.then(|| {
            v_flex()
                .gap(px(8.))
                .p(px(10.))
                .rounded(px(7.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface_2)
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            v_flex()
                                .flex_1()
                                .gap(px(3.))
                                .child(field_label("名称", theme))
                                .child(Input::new(&manager.name).id("profile-name").small()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .gap(px(3.))
                                .child(field_label("API Key", theme))
                                .child(
                                    Input::new(&manager.key)
                                        .id("profile-key")
                                        .small()
                                        .content_type(InputContentType::Password),
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .gap(px(3.))
                        .child(field_label("服务器地址", theme))
                        .child(Input::new(&manager.origin).id("profile-origin").small()),
                )
                .children(manager.error.clone().map(|error| {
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
                            Button::new("profile-cancel")
                                .ghost()
                                .xsmall()
                                .label("取消")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.manager.editing = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("profile-save")
                                .outline()
                                .xsmall()
                                .label("保存")
                                .on_click(cx.listener(|view, _, window, cx| {
                                    view.submit_profile(window, cx)
                                })),
                        ),
                )
        });

        let body = v_flex()
            .gap(px(10.))
            .child(self.dialog_title("连接管理", "manager-close", theme, cx))
            .child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.muted)
                    .child("凭据只保存在当前进程内存；不会写入日志或普通偏好。"),
            )
            .children(self.connection_error.clone().map(|error| {
                div()
                    .text_size(FONT_META)
                    .text_color(theme.failed)
                    .child(SharedString::from(error))
            }))
            .child(
                div()
                    .id("manager-list")
                    .max_h(px(320.))
                    .overflow_y_scrollbar()
                    .child(list),
            )
            .children(form)
            .children(manager.feedback.clone().map(|(message, failed)| {
                div()
                    .text_size(FONT_META)
                    .text_color(if failed { theme.failed } else { theme.done })
                    .child(SharedString::from(message))
            }))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("manager-add")
                            .outline()
                            .xsmall()
                            .icon(IconName::Plus)
                            .label("添加服务器…")
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.manager.editing = true;
                                view.manager.error = None;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .when(self.session.is_some(), |row| {
                        row.child(
                            Button::new("manager-disconnect")
                                .ghost()
                                .xsmall()
                                .label("断开连接")
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.confirm = Some(ConfirmState {
                                        title: "断开当前连接？".into(),
                                        body: "窗口和已有标签会关闭，切换到其他宿主后可重新连接。"
                                            .into(),
                                        action: ConfirmAction::Disconnect,
                                    });
                                    view.manager.open = false;
                                    cx.notify();
                                })),
                        )
                    }),
            );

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
        let body = v_flex()
            .gap(px(10.))
            .child(self.dialog_title("新建任务", "new-task-close", theme, cx))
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
                    .gap(px(3.))
                    .child(field_label("集号（选填）", theme))
                    .child(
                        Input::new(&self.new_task.episode)
                            .id("new-task-episode")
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
                            .label(if busy { "创建中…" } else { "创建任务" })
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
            .child(self.overlay_card(px(440.), cx, body))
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

    fn render_context_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let Some(menu) = &self.context_menu else {
            return div().into_any_element();
        };
        let position = menu.position;
        let mut items: Vec<AnyElement> = Vec::new();
        match &menu.target {
            ContextTarget::Tab(index) => {
                let index = *index;
                let title = self
                    .session
                    .as_ref()
                    .and_then(|session| session.tabs.tabs().get(index).cloned())
                    .map(|tab| self.tab_title(&tab, cx))
                    .unwrap_or_default();
                let task_id = self
                    .session
                    .as_ref()
                    .and_then(|session| session.tabs.tabs().get(index))
                    .and_then(TabId::task_id)
                    .map(str::to_owned);
                let entry = |id: &'static str, label: &'static str| {
                    Button::new(id)
                        .ghost()
                        .small()
                        .h(px(24.))
                        .px(px(8.))
                        .justify_start()
                        .label(label)
                };
                items.push(
                    entry("ctx-tab-close", "关闭")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.context_menu = None;
                            view.close_tab(index, window, cx);
                        }))
                        .into_any_element(),
                );
                items.push(
                    entry("ctx-tab-close-other", "关闭其他")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.context_menu = None;
                            view.close_other_tabs(index, window, cx);
                        }))
                        .into_any_element(),
                );
                items.push(
                    entry("ctx-tab-close-right", "关闭右侧标签")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.context_menu = None;
                            view.close_tabs_to_right(index, window, cx);
                        }))
                        .into_any_element(),
                );
                items.push(
                    entry("ctx-tab-close-all", "关闭全部")
                        .on_click(cx.listener(move |view, _, window, cx| {
                            view.context_menu = None;
                            view.close_all_tabs(window, cx);
                        }))
                        .into_any_element(),
                );
                items.push(
                    div()
                        .h(px(1.))
                        .my(px(3.))
                        .bg(theme.border)
                        .into_any_element(),
                );
                let copy_title = title.clone();
                items.push(
                    entry("ctx-tab-copy", "复制标题")
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                copy_title.clone(),
                            ));
                            view.context_menu = None;
                            view.notice = Some(("已复制标签标题".to_owned(), false));
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                if let Some(task_id) = task_id {
                    let id = task_id.clone();
                    items.push(
                        entry("ctx-tab-copy-id", "复制任务 ID")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    id.clone(),
                                ));
                                view.context_menu = None;
                                view.notice = Some(("已复制任务 ID".to_owned(), false));
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                    items.push(
                        entry("ctx-tab-activity", "在面板中查看活动")
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.context_menu = None;
                                view.show_activity_for(index, window, cx);
                            }))
                            .into_any_element(),
                    );
                }
            }
            ContextTarget::Task(task_id) => {
                let targets = self.context_task_targets(task_id);
                let single = targets.len() == 1;
                items.push(
                    Button::new("ctx-task-open")
                        .ghost()
                        .small()
                        .label("打开任务")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.context_menu = None;
                            let id = view.context_task_id();
                            if let Some(id) = id {
                                view.open_tab(TabId::Task(id), window, cx);
                            }
                        }))
                        .into_any_element(),
                );
                items.push(
                    Button::new("ctx-task-activity")
                        .ghost()
                        .small()
                        .label("在面板中查看活动")
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.context_menu = None;
                            if let Some(id) = view.context_task_id() {
                                view.open_tab(TabId::Task(id), window, cx);
                            }
                            if let Some(session) = view.session.as_mut() {
                                session.bottom.tab = Some(BottomTab::CurrentTask);
                            }
                            view.bottom_visible = true;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                items.push(div().h(px(1.)).bg(theme.border).into_any_element());
                let retry_targets = targets.clone();
                items.push(
                    Button::new("ctx-task-retry")
                        .ghost()
                        .small()
                        .label(if single {
                            "重试任务"
                        } else {
                            "重试所选任务"
                        })
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.context_menu = None;
                            view.request_batch(BatchKind::Retry, retry_targets.clone(), cx);
                        }))
                        .into_any_element(),
                );
                let cancel_targets = targets.clone();
                items.push(
                    Button::new("ctx-task-cancel")
                        .ghost()
                        .small()
                        .label(if single {
                            "取消任务"
                        } else {
                            "取消所选任务"
                        })
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.context_menu = None;
                            view.request_cancel(cancel_targets.clone(), cx);
                        }))
                        .into_any_element(),
                );
                let delete_targets = targets.clone();
                items.push(
                    Button::new("ctx-task-delete")
                        .ghost()
                        .small()
                        .text_color(theme.failed)
                        .label(if single {
                            "删除记录"
                        } else {
                            "删除所选记录"
                        })
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.context_menu = None;
                            view.request_batch(BatchKind::Delete, delete_targets.clone(), cx);
                        }))
                        .into_any_element(),
                );
                if single {
                    let id = task_id.clone();
                    items.push(
                        Button::new("ctx-task-copy-id")
                            .ghost()
                            .small()
                            .label("复制任务 ID")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                    id.clone(),
                                ));
                                view.context_menu = None;
                                view.notice = Some(("已复制任务 ID".to_owned(), false));
                                cx.notify();
                            }))
                            .into_any_element(),
                    );
                }
            }
        }

        div()
            .absolute()
            .inset_0()
            .children(Some(
                div()
                    .id("context-backdrop")
                    .absolute()
                    .inset_0()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.context_menu = None;
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            ))
            .child(
                v_flex()
                    .absolute()
                    .left(position.x)
                    .top(position.y)
                    .w(px(208.))
                    .gap(px(1.))
                    .p(px(5.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(theme.border_strong)
                    .bg(theme.surface)
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(items),
            )
            .into_any_element()
    }

    fn context_task_id(&self) -> Option<String> {
        match &self.context_menu {
            Some(ContextMenuState {
                target: ContextTarget::Task(id),
                ..
            }) => Some(id.clone()),
            _ => None,
        }
    }
}

fn field_label(text: &'static str, theme: WorkbenchTheme) -> impl IntoElement {
    div()
        .text_size(FONT_TINY)
        .text_color(theme.muted)
        .child(text)
}
