use std::time::Duration;

use gpui_kit::{
    AnyElement, AppContext as _, Context, ElementId, Entity, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Subscription, Task, Window,
    component::{
        ActiveTheme as _,
        button::{Button, ButtonVariants as _},
        form::{Field, Form},
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState},
        sidebar::{Sidebar, SidebarHeader, SidebarMenu, SidebarMenuItem},
        v_flex,
    },
    div,
};

use guyu_client::{CatalogVersion, Client};
use guyu_ui::{Feedback, Heading, Workspace};

use crate::{extensions::Extensions, settings::Settings, store::Store, task::Tasks};

const DEFAULT_ORIGIN: &str = "http://127.0.0.1:5266";
const CONSOLE_TITLE: &str = "Guyu 控制台";
const CATALOG_RECONNECT_DELAY: Duration = Duration::from_secs(2);

#[derive(Clone, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Tasks,
    Settings,
    Extensions,
    Extension(String),
    Store,
}

const MAIN_PAGES: [(Page, &str, &str); 4] = [
    (Page::Tasks, "tasks", "任务"),
    (Page::Settings, "settings", "设置"),
    (Page::Extensions, "extensions", "扩展"),
    (Page::Store, "official-store", "扩展商店"),
];

#[derive(Default)]
enum Connection {
    #[default]
    Disconnected,
    Connecting(Task<()>),
    Connected(Session),
}

struct Session {
    client: Client,
    page: Page,
    tasks: Entity<Tasks>,
    settings: Option<Entity<Settings>>,
    extensions: Entity<Extensions>,
    store: Option<Entity<Store>>,
    catalog: Option<CatalogVersion>,
    catalog_task: Option<Task<()>>,
    _extension_navigation: Subscription,
}

impl Session {
    /// 建立扩展目录订阅。快照到达前不拉取扩展列表，保证首次列表与目录版本一致。
    ///
    /// 宿主只推送完整快照：同一实例内按修订号去重，`instance_id` 变化说明宿主已重启，
    /// 直接接受新实例的快照。订阅断开后保留 2 秒重连，期间扩展页显示重连状态。
    fn subscribe_catalog(&mut self, window: &mut Window, cx: &mut Context<ConsoleApp>) {
        let client = self.client.clone();
        self.catalog_task = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                let failure = match client.subscribe_extension_catalog().await {
                    Ok(mut subscription) => loop {
                        match subscription.next().await {
                            Ok(snapshot) => {
                                let version = snapshot.version();
                                let revision = version.revision;
                                if view
                                    .update_in(cx, |view, window, cx| {
                                        if let Connection::Connected(session) = &mut view.connection
                                        {
                                            let accepted =
                                                session.catalog.as_ref().is_none_or(|current| {
                                                    current.instance_id != version.instance_id
                                                        || version.revision > current.revision
                                                });
                                            if !accepted {
                                                return;
                                            }
                                            let restarted =
                                                session.catalog.as_ref().is_some_and(|current| {
                                                    current.instance_id != version.instance_id
                                                });
                                            session.catalog = Some(version);
                                            session.extensions.update(cx, |extensions, cx| {
                                                extensions
                                                    .apply_catalog_snapshot(snapshot, window, cx);
                                            });
                                            if restarted {
                                                tracing::debug!(
                                                    "宿主实例已变化，接受新实例的扩展目录快照"
                                                );
                                            } else {
                                                tracing::debug!(revision, "扩展目录快照已更新");
                                            }
                                            cx.notify();
                                        }
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                            Err(error) => break error,
                        }
                    },
                    Err(error) => error,
                };
                if view
                    .update_in(cx, |view, _, cx| {
                        if let Connection::Connected(session) = &mut view.connection {
                            session.catalog = None;
                            session.extensions.update(cx, |extensions, cx| {
                                extensions.catalog_reconnecting(&failure, cx);
                            });
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                tracing::debug!(%failure, "扩展目录订阅断开，2 秒后重新订阅");
                cx.background_executor()
                    .timer(CATALOG_RECONNECT_DELAY)
                    .await;
            }
        }));
    }

    fn open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<ConsoleApp>) {
        match &page {
            Page::Settings if self.settings.is_none() => {
                self.settings = Some(cx.new(|cx| Settings::new(window, cx, self.client.clone())));
            }
            Page::Extensions => {
                if !self
                    .extensions
                    .update(cx, |extensions, cx| extensions.close_detail(cx))
                {
                    return;
                }
            }
            Page::Extension(id) => {
                if !self.extensions.update(cx, |extensions, cx| {
                    extensions.select(id.clone(), window, cx)
                }) {
                    return;
                }
            }
            Page::Store if self.store.is_none() => {
                let client = self.client.clone();
                let extensions = self.extensions.clone();
                self.store = Some(cx.new(|cx| Store::new(cx, client, extensions)));
            }
            _ => {}
        }
        self.page = page;
    }

    fn content(&self) -> AnyElement {
        match (&self.page, &self.settings, &self.store) {
            (Page::Settings, Some(settings), _) => settings.clone().into_any_element(),
            (Page::Store, _, Some(store)) => store.clone().into_any_element(),
            (Page::Extensions | Page::Extension(_), _, _) => {
                self.extensions.clone().into_any_element()
            }
            _ => self.tasks.clone().into_any_element(),
        }
    }

    fn sidebar(&self, cx: &Context<ConsoleApp>) -> Sidebar<SidebarMenu> {
        let main = MAIN_PAGES
            .into_iter()
            .map(|(page, id, label)| self.sidebar_item(page, id, label, cx));
        let extensions = self.extensions.read(cx).pages().map(|(id, label)| {
            self.sidebar_item(
                Page::Extension(id.to_owned()),
                SharedString::from(format!("extension/{id}")),
                label.to_owned(),
                cx,
            )
        });

        Sidebar::new("console-navigation")
            .w_40()
            .header(SidebarHeader::new().child(CONSOLE_TITLE))
            .child(SidebarMenu::new().children(main.chain(extensions)))
    }

    fn sidebar_item(
        &self,
        page: Page,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        cx: &Context<ConsoleApp>,
    ) -> SidebarMenuItem {
        SidebarMenuItem::new(label)
            .id(id)
            .active(self.page == page)
            .on_click(cx.listener(move |view, _, window, cx| {
                if let Connection::Connected(session) = &mut view.connection {
                    session.open_page(page.clone(), window, cx);
                    cx.notify();
                }
            }))
    }
}

pub(crate) struct ConsoleApp {
    origin_is_fixed: bool,
    server: Entity<InputState>,
    api_key: Entity<InputState>,
    connection: Connection,
    connection_error: Option<String>,
    _connection_inputs: Vec<Subscription>,
}

impl ConsoleApp {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>, origin: Option<String>) -> Self {
        let server = cx.new(|cx| {
            InputState::new(window, cx).default_value(origin.as_deref().unwrap_or(DEFAULT_ORIGIN))
        });
        let api_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let connection_inputs = [&server, &api_key]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |view, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.connect(window, cx);
                    }
                })
            })
            .collect();

        Self {
            origin_is_fixed: origin.is_some(),
            server,
            api_key,
            connection: Connection::default(),
            connection_error: None,
            _connection_inputs: connection_inputs,
        }
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

        self.connection_error = None;
        let attempt = cx.spawn_in(window, async move |view, cx| {
            // Reuse the authenticated response as the task page's first snapshot.
            let result = client.list_tasks().await;
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.connection = match result {
                    Ok(rows) => {
                        let tasks = cx.new(|cx| Tasks::new(window, cx, client.clone(), rows));
                        let extensions = cx.new(|_| Extensions::new(client.clone()));
                        let extension_navigation =
                            cx.observe(&extensions, |view, extensions, cx| {
                                if let Connection::Connected(session) = &mut view.connection
                                    && let Page::Extension(id) = &session.page
                                    && extensions.read(cx).selected_extension() != Some(id.as_str())
                                {
                                    session.page = Page::Extensions;
                                }
                                cx.notify();
                            });
                        let mut session = Session {
                            client,
                            page: Page::default(),
                            tasks,
                            settings: None,
                            extensions,
                            store: None,
                            catalog: None,
                            catalog_task: None,
                            _extension_navigation: extension_navigation,
                        };
                        session.subscribe_catalog(window, cx);
                        Connection::Connected(session)
                    }
                    Err(error) => {
                        view.connection_error = Some(error.to_string());
                        Connection::Disconnected
                    }
                };
                cx.notify();
            }) {
                tracing::debug!(%error, "连接结果到达时控制台已关闭");
            }
        });
        self.connection = Connection::Connecting(attempt);
        cx.notify();
    }

    fn disconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Connection::Connected(session) = &mut self.connection {
            session.catalog_task = None;
            session.catalog = None;
        }
        self.connection = Connection::Disconnected;
        self.connection_error = None;
        self.api_key.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn connection_form(&self, pending: bool, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .max_w_96()
            .child(Heading::page("console-connect-heading", "连接 Guyu"))
            .child(
                Form::new()
                    .child(
                        Field::new().label("服务器地址").child(
                            Input::new(&self.server)
                                .id("server-address")
                                .aria_label("服务器地址")
                                .readonly(self.origin_is_fixed)
                                .disabled(pending),
                        ),
                    )
                    .child(
                        Field::new().label("API Key").child(
                            Input::new(&self.api_key)
                                .id("server-api-key")
                                .aria_label("API Key")
                                .content_type(InputContentType::Password)
                                .disabled(pending),
                        ),
                    )
                    .footer(
                        Button::new("connect")
                            .primary()
                            .label("连接")
                            .loading(pending)
                            .on_click(cx.listener(|view, _, window, cx| view.connect(window, cx))),
                    ),
            )
            .children(
                self.connection_error
                    .as_ref()
                    .map(|error| Feedback::error("console-connection-error", error.clone())),
            )
    }

    fn connection_screen(&self, pending: bool, cx: &Context<Self>) -> AnyElement {
        let title = div()
            .flex_shrink_0()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(Heading::page("console-title", CONSOLE_TITLE));
        Workspace::new("console-connection", self.connection_form(pending, cx))
            .header(title)
            .into_any_element()
    }
}

impl Render for ConsoleApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.connection {
            Connection::Disconnected => self.connection_screen(false, cx),
            Connection::Connecting(_attempt) => self.connection_screen(true, cx),
            Connection::Connected(session) => {
                let toolbar = h_flex().justify_end().px_5().pt_3().child(
                    Button::new("disconnect")
                        .ghost()
                        .label("断开连接")
                        .on_click(cx.listener(|view, _, window, cx| view.disconnect(window, cx))),
                );
                h_flex()
                    .items_stretch()
                    .size_full()
                    .child(session.sidebar(cx))
                    .child(Workspace::new("console-workspace", session.content()).header(toolbar))
                    .into_any_element()
            }
        };

        div()
            .flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(content)
    }
}
