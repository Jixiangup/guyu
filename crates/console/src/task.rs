use std::time::Duration;

use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window,
    component::{
        ActiveTheme as _, Disableable as _,
        button::{Button, ButtonVariants as _},
        form::{Field, Form},
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState},
        scroll::ScrollableElement as _,
        sidebar::{Sidebar, SidebarHeader, SidebarMenu, SidebarMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use guyu_core::{MediaKind, RunStatus};
use uuid::Uuid;

use crate::{
    client::{Client, TaskRow},
    extensions::Extensions,
    settings::Settings,
    store::Store,
};

const DEFAULT_ORIGIN: &str = "http://127.0.0.1:5266";
const TASK_LIMIT: usize = 20;

#[derive(Default)]
enum Connection {
    #[default]
    Disconnected,
    Connecting,
    Connected(Client),
}

#[derive(Default)]
enum Feed {
    #[default]
    Connecting,
    Live,
    Reconnecting(String),
}

#[derive(PartialEq, Eq)]
struct Draft {
    title: String,
    episode: Option<u32>,
}

enum TaskCommand {
    Cancel,
    Retry,
    Confirm(String),
}

#[derive(Clone, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Tasks,
    Settings,
    Extensions,
    Extension(String),
    Store,
}

pub(crate) struct TaskConsole {
    origin: Option<String>,
    server: Entity<InputState>,
    api_key: Entity<InputState>,
    title: Entity<InputState>,
    episode: Entity<InputState>,
    connection: Connection,
    feed: Feed,
    rows: Vec<TaskRow>,
    page: Page,
    settings: Option<Entity<Settings>>,
    extensions: Option<Entity<Extensions>>,
    extension_navigation: Option<Subscription>,
    store: Option<Entity<Store>>,
    connection_error: Option<String>,
    create_error: Option<String>,
    creating: bool,
    pending_task: Option<String>,
    task_error: Option<(String, String)>,
    retry_request: Option<(Draft, String)>,
    operation: Option<Task<()>>,
    events: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TaskConsole {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>, origin: Option<String>) -> Self {
        let server = cx.new(|cx| {
            InputState::new(window, cx).default_value(origin.as_deref().unwrap_or(DEFAULT_ORIGIN))
        });
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let title = cx.new(|cx| InputState::new(window, cx));
        let episode = cx.new(|cx| InputState::new(window, cx));
        let mut subscriptions = Vec::new();

        for input in [&server, &api_key] {
            subscriptions.push(cx.subscribe_in(input, window, |view, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    view.connect(cx);
                }
            }));
        }
        for input in [&title, &episode] {
            subscriptions.push(
                cx.subscribe_in(input, window, |view, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.create_task(window, cx);
                    }
                }),
            );
        }

        Self {
            origin,
            server,
            api_key,
            title,
            episode,
            connection: Connection::default(),
            feed: Feed::default(),
            rows: Vec::new(),
            page: Page::default(),
            settings: None,
            extensions: None,
            extension_navigation: None,
            store: None,
            connection_error: None,
            create_error: None,
            creating: false,
            pending_task: None,
            task_error: None,
            retry_request: None,
            operation: None,
            events: None,
            _subscriptions: subscriptions,
        }
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.connection, Connection::Disconnected) {
            return;
        }
        let server = self.server.read(cx).value();
        let api_key = self.api_key.read(cx).value();
        let client = match Client::new(server.trim(), api_key.as_ref()) {
            Ok(client) => client,
            Err(error) => {
                self.connection_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };

        self.connection = Connection::Connecting;
        self.connection_error = None;
        cx.notify();
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.list_tasks().await;
            if let Err(error) = view.update(cx, |view, cx| {
                match result {
                    Ok(rows) => {
                        view.rows = rows;
                        view.connection = Connection::Connected(client.clone());
                        let extensions = cx.new(|cx| Extensions::new(cx, client.clone()));
                        view.extension_navigation =
                            Some(cx.observe(&extensions, |_, _, cx| cx.notify()));
                        view.extensions = Some(extensions);
                        view.start_events(client, cx);
                    }
                    Err(error) => {
                        view.connection = Connection::Disconnected;
                        view.connection_error = Some(error.to_string());
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "连接结果到达时控制台已关闭");
            }
        }));
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.operation = None;
        self.events = None;
        self.rows.clear();
        self.page = Page::default();
        self.settings = None;
        self.extension_navigation = None;
        self.extensions = None;
        self.store = None;
        self.connection = Connection::Disconnected;
        self.feed = Feed::default();
        self.connection_error = None;
        self.create_error = None;
        self.creating = false;
        self.pending_task = None;
        self.task_error = None;
        self.retry_request = None;
        self.api_key
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn create_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Connection::Connected(client) = &self.connection else {
            return;
        };
        if self.creating || self.pending_task.is_some() {
            return;
        }
        let draft = match self.read_draft(cx) {
            Ok(draft) => draft,
            Err(error) => {
                self.create_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let key = match self.retry_request.as_ref() {
            Some((previous, key)) if previous == &draft => key.clone(),
            _ => Uuid::new_v4().to_string(),
        };
        let title = draft.title.clone();
        let episode = draft.episode;
        self.retry_request = Some((draft, key.clone()));
        self.create_error = None;
        self.creating = true;
        cx.notify();

        let client = client.clone();
        self.operation = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client.create_task(&title, episode, Some(&key)).await;
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                match result {
                    Ok(row) => {
                        view.upsert(row);
                        view.retry_request = None;
                        view.title
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        view.episode
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    Err(error) => view.create_error = Some(error.to_string()),
                }
                view.creating = false;
                cx.notify();
            }) {
                tracing::debug!(%error, "提交结果到达时控制台已关闭");
            }
        }));
    }

    fn command(&mut self, id: String, command: TaskCommand, cx: &mut Context<Self>) {
        let Connection::Connected(client) = &self.connection else {
            return;
        };
        if self.creating || self.pending_task.is_some() {
            return;
        }

        self.pending_task = Some(id.clone());
        self.task_error = None;
        cx.notify();
        let client = client.clone();
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = match command {
                TaskCommand::Cancel => client.cancel_task(&id).await,
                TaskCommand::Retry => client.retry_task(&id).await,
                TaskCommand::Confirm(candidate_id) => {
                    client.confirm_candidate(&id, &candidate_id).await
                }
            };
            if let Err(error) = view.update(cx, |view, cx| {
                match result {
                    Ok(row) => view.upsert(row),
                    Err(error) => view.task_error = Some((id, error.to_string())),
                }
                view.pending_task = None;
                cx.notify();
            }) {
                tracing::debug!(%error, "任务操作结果到达时控制台已关闭");
            }
        }));
    }

    fn read_draft(&self, cx: &Context<Self>) -> Result<Draft, &'static str> {
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().count() > 200 {
            return Err("请输入 1 到 200 个字符的片名。");
        }
        let raw_episode = self.episode.read(cx).value();
        let episode = if raw_episode.trim().is_empty() {
            None
        } else {
            Some(
                raw_episode
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|value| (1..=9999).contains(value))
                    .ok_or("集号应为 1 到 9999 的整数。")?,
            )
        };
        Ok(Draft { title, episode })
    }

    fn start_events(&mut self, client: Client, cx: &mut Context<Self>) {
        self.feed = Feed::Connecting;
        self.events = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let mut retry_delay = Duration::from_secs(1);
            loop {
                let failure = match client.subscribe_tasks().await {
                    Ok(mut subscription) => {
                        if view
                            .update(cx, |view, cx| {
                                view.feed = Feed::Live;
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            let event = match subscription.next().await {
                                Ok(event) => event,
                                Err(error) => break error,
                            };
                            retry_delay = Duration::from_secs(1);
                            let needs_details = view.update(cx, |view, cx| {
                                if let Some(row) =
                                    view.rows.iter_mut().find(|row| row.id == event.task_id)
                                {
                                    if row.apply_event(&event) {
                                        cx.notify();
                                    }
                                    return false;
                                }
                                event.status == RunStatus::Queued
                                    && view
                                        .rows
                                        .last()
                                        .is_none_or(|row| event.at >= row.created_at)
                            });
                            match needs_details {
                                Ok(true) => match client.get_task(&event.task_id).await {
                                    Ok(row) => {
                                        if view
                                            .update(cx, |view, cx| {
                                                view.upsert(row);
                                                cx.notify();
                                            })
                                            .is_err()
                                        {
                                            return;
                                        }
                                    }
                                    Err(error) => tracing::debug!(%error, "未能读取新任务"),
                                },
                                Ok(false) => {}
                                Err(_) => return,
                            }
                        }
                    }
                    Err(error) => error,
                };
                if view
                    .update(cx, |view, cx| {
                        view.feed = Feed::Reconnecting(failure.to_string());
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(retry_delay).await;
                retry_delay = (retry_delay * 2).min(Duration::from_secs(30));
                match client.list_tasks().await {
                    Ok(rows) => {
                        if view
                            .update(cx, |view, cx| {
                                for row in rows {
                                    view.upsert(row);
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(error) => tracing::debug!(%error, "重连前未能刷新任务列表"),
                }
            }
        }));
    }

    fn upsert(&mut self, row: TaskRow) {
        if let Some(existing) = self.rows.iter_mut().find(|existing| existing.id == row.id) {
            if row.updated_at >= existing.updated_at {
                *existing = row;
            }
        } else {
            self.rows.push(row);
        }
        self.rows.sort_unstable_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        self.rows.truncate(TASK_LIMIT);
    }

    fn connection_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = matches!(self.connection, Connection::Connecting);
        v_flex()
            .gap_3()
            .max_w_96()
            .child(div().text_lg().child("连接 Guyu"))
            .child(
                Form::new()
                    .child(
                        Field::new().label("服务器地址").child(
                            Input::new(&self.server)
                                .readonly(self.origin.is_some())
                                .disabled(pending),
                        ),
                    )
                    .child(
                        Field::new().label("API Key").child(
                            Input::new(&self.api_key)
                                .content_type(InputContentType::Password)
                                .disabled(pending),
                        ),
                    )
                    .footer(
                        Button::new("connect")
                            .primary()
                            .label("连接")
                            .loading(pending)
                            .on_click(cx.listener(|view, _, _, cx| view.connect(cx))),
                    ),
            )
            .children(self.connection_error.as_ref().map(|error| {
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }))
    }

    fn open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        let Connection::Connected(client) = &self.connection else {
            return;
        };
        match page {
            Page::Settings if self.settings.is_none() => {
                self.settings = Some(cx.new(|cx| Settings::new(window, cx, client.clone())));
            }
            Page::Extensions => {
                if let Some(extensions) = self.extensions.as_ref() {
                    extensions.update(cx, |extensions, cx| extensions.close_detail(cx));
                }
            }
            Page::Extension(ref id) => {
                if let Some(extensions) = self.extensions.as_ref() {
                    extensions.update(cx, |extensions, cx| {
                        extensions.select(id.clone(), window, cx)
                    });
                }
            }
            _ => {}
        }
        if page == Page::Store && self.store.is_none() {
            self.store = Some(cx.new(|cx| Store::new(cx, client.clone())));
        }
        self.page = page;
        cx.notify();
    }

    fn workspace(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let feed_text = match &self.feed {
            Feed::Connecting => SharedString::from("正在订阅任务事件"),
            Feed::Live => SharedString::from("实时更新"),
            Feed::Reconnecting(error) => SharedString::from(format!("正在重连。{error}")),
        };
        let busy = self.creating || self.pending_task.is_some();
        let rows = v_flex().w_full().children(self.rows.iter().map(|row| {
            let status = format!("{} · {}%", status_label(row.status), row.progress);
            let kind = match row.kind {
                MediaKind::Tv => "剧集",
                MediaKind::Movie => "电影",
                MediaKind::Anime => "动画",
            };
            let episode = row
                .episode
                .map(|episode| format!("{kind} · 第 {episode} 集"))
                .unwrap_or_else(|| kind.to_owned());
            let detail = row
                .error
                .as_ref()
                .or(row.message.as_ref())
                .or(row.step_label.as_ref());
            v_flex()
                .py_3()
                .gap_1()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().min_w_0().child(row.title.clone()))
                        .child(div().flex_shrink_0().text_sm().child(status)),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(episode),
                )
                .children(detail.map(|text| div().text_sm().child(text.clone())))
                .children(
                    self.task_error
                        .as_ref()
                        .filter(|(id, _)| id == &row.id)
                        .map(|(_, error)| {
                            div()
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child(error.clone())
                        }),
                )
                .when(!row.status.is_terminal(), |item| {
                    let id = row.id.clone();
                    item.child(
                        Button::new(SharedString::from(format!("cancel/{id}")))
                            .label("取消任务")
                            .ghost()
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.command(id.clone(), TaskCommand::Cancel, cx)
                            })),
                    )
                })
                .when(
                    matches!(row.status, RunStatus::Failed | RunStatus::Partial),
                    |item| {
                        let id = row.id.clone();
                        item.child(
                            Button::new(SharedString::from(format!("retry/{id}")))
                                .label("重试")
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.command(id.clone(), TaskCommand::Retry, cx)
                                })),
                        )
                    },
                )
                .when(row.status == RunStatus::Parked, |item| {
                    item.children(row.candidates.iter().map(|candidate| {
                        let id = row.id.clone();
                        let candidate_id = candidate.id.clone();
                        let scope = SharedString::from(format!("confirm/{id}/{candidate_id}"));
                        h_flex()
                            .gap_3()
                            .justify_between()
                            .child(
                                v_flex().min_w_0().child(candidate.title.clone()).child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(candidate.source.clone()),
                                ),
                            )
                            .child(
                                Button::new(scope)
                                    .label("使用此资源")
                                    .outline()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.command(
                                            id.clone(),
                                            TaskCommand::Confirm(candidate_id.clone()),
                                            cx,
                                        );
                                    })),
                            )
                    }))
                })
        }));

        v_flex()
            .gap_5()
            .w_full()
            .child(
                h_flex().justify_between().gap_3().child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(feed_text),
                ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .max_w_96()
                    .child(div().text_lg().child("创建任务"))
                    .child(
                        Form::new()
                            .child(
                                Field::new()
                                    .label("片名")
                                    .child(Input::new(&self.title).disabled(self.creating)),
                            )
                            .child(
                                Field::new()
                                    .label("集号（选填）")
                                    .child(Input::new(&self.episode).disabled(self.creating)),
                            )
                            .footer(
                                Button::new("create")
                                    .primary()
                                    .label("创建任务")
                                    .loading(self.creating)
                                    .disabled(busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.create_task(window, cx)
                                    })),
                            ),
                    )
                    .children(self.create_error.as_ref().map(|error| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(error.clone())
                    })),
            )
            .child(
                v_flex()
                    .gap_2()
                    .w_full()
                    .child(div().text_lg().child("最近任务"))
                    .children(self.rows.is_empty().then(|| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("暂无任务。填写片名即可创建任务。")
                    }))
                    .child(rows),
            )
    }
}

impl Render for TaskConsole {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = if matches!(self.connection, Connection::Connected(_)) {
            match (
                &self.page,
                self.settings.as_ref(),
                self.extensions.as_ref(),
                self.store.as_ref(),
            ) {
                (Page::Settings, Some(settings), _, _) => settings.clone().into_any_element(),
                (Page::Extensions | Page::Extension(_), _, Some(extensions), _) => {
                    extensions.clone().into_any_element()
                }
                (Page::Store, _, _, Some(store)) => store.clone().into_any_element(),
                _ => self.workspace(cx).into_any_element(),
            }
        } else {
            self.connection_form(cx).into_any_element()
        };
        let connected = matches!(self.connection, Connection::Connected(_));
        let workspace = div()
            .id("task-workspace")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(div().px_5().py_4().child(content));
        if connected {
            return h_flex()
                .items_stretch()
                .size_full()
                .bg(cx.theme().background)
                .text_color(cx.theme().foreground)
                .child(
                    Sidebar::new("console-navigation")
                        .w_40()
                        .header(SidebarHeader::new().child("Guyu 控制台"))
                        .child(
                            SidebarMenu::new().children(
                                [
                                    (Page::Tasks, "tasks", "任务"),
                                    (Page::Settings, "settings", "设置"),
                                    (Page::Extensions, "extensions", "扩展"),
                                    (Page::Store, "official-store", "扩展商店"),
                                ]
                                .map(|(page, id, label)| {
                                    SidebarMenuItem::new(label)
                                        .id(id)
                                        .active(self.page == page)
                                        .on_click(cx.listener(move |view, _, window, cx| {
                                            view.open_page(page.clone(), window, cx)
                                        }))
                                })
                                .into_iter()
                                .chain(
                                    self.extensions.iter().flat_map(|extensions| {
                                        extensions.read(cx).pages().map(|(id, label)| {
                                            let page = Page::Extension(id.to_owned());
                                            SidebarMenuItem::new(label.to_owned())
                                                .id(SharedString::from(format!("extension/{id}")))
                                                .active(self.page == page)
                                                .on_click(cx.listener(
                                                    move |view, _, window, cx| {
                                                        view.open_page(page.clone(), window, cx)
                                                    },
                                                ))
                                        })
                                    }),
                                ),
                            ),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex().justify_end().px_5().pt_3().child(
                                Button::new("disconnect")
                                    .ghost()
                                    .label("断开连接")
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.disconnect(window, cx)
                                    })),
                            ),
                        )
                        .child(workspace),
                )
                .into_any_element();
        }

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .flex_shrink_0()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .text_lg()
                    .child("Guyu 控制台"),
            )
            .child(workspace)
            .into_any_element()
    }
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
