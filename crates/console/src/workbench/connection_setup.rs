//! 首次连接窗口：没有可用连接记录时先打开的紧凑原生窗口。
//!
//! 窗口只负责收集地址、API Key 与连接名称，「测试连接」只验证不保存；「连接」
//! 验证通过后才打开工作台并关闭自己。连接仍然失败时留在原地，保留输入。

use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window,
    component::{
        Disableable as _, IconName, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState},
        v_flex,
    },
    div, px,
};
use guyu_client::Client;

use crate::workbench::{
    app,
    connection::{ConnectionProfile, LaunchContext},
    state::{
        MAX_CONNECTION_NAME_CHARS, NameProblem, OriginError, connection_host, connection_name_len,
        is_loopback_host, parse_connection_origin, unique_connection_name,
        validate_connection_name,
    },
    theme::{FONT_BODY, FONT_META, FONT_ROW_TITLE, FONT_SMALL, WorkbenchTheme},
};

/// 服务器地址的默认值：直接写进输入框，不是占位提示。
const DEFAULT_ORIGIN: &str = "http://127.0.0.1:5266";
/// 首次连接窗口的逻辑尺寸与最小尺寸。
const SETUP_WIDTH: f32 = 470.;
const SETUP_HEIGHT: f32 = 520.;
const SETUP_MIN_WIDTH: f32 = 420.;
const SETUP_MIN_HEIGHT: f32 = 480.;

/// 首次连接窗口当前在做什么：输入变化时据此决定是否丢弃进行中的请求。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupStage {
    Idle,
    Testing,
    Connecting,
    OpeningWorkspace,
}

/// 首次连接窗口根视图。
pub struct FirstConnection {
    focus_handle: FocusHandle,
    address: Entity<InputState>,
    name: Entity<InputState>,
    key: Entity<InputState>,
    /// 测试或连接请求进行中：两个按钮同时禁用。
    busy: bool,
    stage: SetupStage,
    /// 当前反馈文案与是否成功。
    feedback: Option<(SharedString, bool)>,
    /// 名称留空时使用的兜底随机后缀，本次窗口生命周期内保持不变。
    fallback_name: String,
    /// 已有连接名，用于判重。
    known_names: Vec<String>,
    task: Option<Task<()>>,
    subscriptions: Vec<gpui_kit::Subscription>,
}

impl FirstConnection {
    fn new(window: &mut Window, cx: &mut Context<Self>, known_names: Vec<String>) -> Self {
        let focus_handle = cx.focus_handle();
        let address = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(DEFAULT_ORIGIN)
                .placeholder(DEFAULT_ORIGIN)
        });
        let name = cx.new(|cx| InputState::new(window, cx).default_value("本机"));
        let key = cx.new(|cx| InputState::new(window, cx).masked(true));
        address.update(cx, |input, cx| input.focus(window, cx));
        Self {
            focus_handle,
            address,
            name,
            key,
            busy: false,
            stage: SetupStage::Idle,
            feedback: None,
            fallback_name: crate::workbench::state::random_connection_name(),
            known_names,
            task: None,
            subscriptions: Vec::new(),
        }
    }

    fn address_value(&self, cx: &App) -> String {
        self.address.read(cx).value().to_string()
    }

    fn key_value(&self, cx: &App) -> String {
        self.key.read(cx).value().to_string()
    }

    fn name_value(&self, cx: &App) -> String {
        self.name.read(cx).value().to_string()
    }

    /// 地址合法时的规范化地址。
    fn origin(&self, cx: &App) -> Result<String, OriginError> {
        parse_connection_origin(&self.address_value(cx))
    }

    /// 名称留空时提示的自动名称：本机地址优先「本机」，否则用主机名，再不行用本窗口的随机后缀。
    fn suggested_name(&self, cx: &App) -> String {
        let origin = self
            .origin(cx)
            .unwrap_or_else(|_| DEFAULT_ORIGIN.to_owned());
        let host = connection_host(&origin).unwrap_or_default();
        let base = if is_loopback_host(&host) {
            "本机".to_owned()
        } else if !host.is_empty() && connection_name_len(&host) <= MAX_CONNECTION_NAME_CHARS {
            host
        } else {
            self.fallback_name.clone()
        };
        unique_connection_name(&base, self.known_names.iter().map(String::as_str))
    }

    /// 手动填写的名称是否可用；留空代表自动命名，始终可用。
    fn name_problem(&self, cx: &App) -> Option<NameProblem> {
        let raw = self.name_value(cx);
        validate_connection_name(&raw, self.known_names.iter().map(String::as_str)).err()
    }

    fn can_test(&self, cx: &App) -> bool {
        !self.busy && self.origin(cx).is_ok() && !self.key_value(cx).trim().is_empty()
    }

    fn can_connect(&self, cx: &App) -> bool {
        self.can_test(cx) && self.name_problem(cx).is_none()
    }

    /// 提交时的连接记录：手填名称优先，留空时分配自动名称。
    fn candidate(&self, cx: &App) -> Result<ConnectionProfile, String> {
        let origin = self
            .origin(cx)
            .map_err(|error| error.message().to_owned())?;
        let key = self.key_value(cx);
        if key.trim().is_empty() {
            return Err("请填写 API Key。".to_owned());
        }
        let raw_name = self.name_value(cx);
        let name = match validate_connection_name(
            &raw_name,
            self.known_names.iter().map(String::as_str),
        ) {
            Ok(name) if name.is_empty() => self.suggested_name(cx),
            Ok(name) => name,
            Err(problem) => return Err(problem.message().to_owned()),
        };
        Ok(ConnectionProfile {
            id: 1,
            name,
            origin,
            api_key: key,
        })
    }

    fn set_feedback(&mut self, text: impl Into<SharedString>, ok: bool, cx: &mut Context<Self>) {
        self.feedback = Some((text.into(), ok));
        cx.notify();
    }

    /// 「测试连接」：只验证地址与 Key，不保存、不切换宿主、不开工作台。
    fn test_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_test(cx) {
            return;
        }
        let Ok(origin) = self.origin(cx) else {
            return;
        };
        let key = self.key_value(cx);
        let snapshot = (self.address_value(cx), key.clone(), self.name_value(cx));
        self.busy = true;
        self.stage = SetupStage::Testing;
        self.feedback = Some(("正在测试服务器地址和 API Key…".into(), true));
        cx.notify();
        self.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = match Client::new(&origin, &key) {
                Ok(client) => client.list_tasks().await.map(|rows| rows.len()),
                Err(error) => Err(error),
            };
            let _ = view.update_in(cx, |view, _window, cx| {
                if view.only_child_state_changed(&snapshot, cx) {
                    return;
                }
                view.busy = false;
                view.stage = SetupStage::Idle;
                match result {
                    Ok(count) => view.set_feedback(
                        format!("测试成功：读取到 {count} 个任务。点击「连接」进入工作台。"),
                        true,
                        cx,
                    ),
                    Err(error) => {
                        view.set_feedback(format!("连接失败：{error}"), false, cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    /// 测试结果返回时输入是否已经变化；变化后丢弃旧结果。
    fn only_child_state_changed(&self, snapshot: &(String, String, String), cx: &App) -> bool {
        let current = (
            self.address_value(cx),
            self.key_value(cx),
            self.name_value(cx),
        );
        current != *snapshot
    }

    /// 「连接」：验证通过后打开工作台，随后关闭自己。
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_connect(cx) {
            return;
        }
        let Ok(profile) = self.candidate(cx) else {
            return;
        };
        let snapshot = (
            self.address_value(cx),
            self.key_value(cx),
            self.name_value(cx),
        );
        self.busy = true;
        self.stage = SetupStage::Connecting;
        self.feedback = Some(("正在连接…".into(), true));
        cx.notify();
        self.task = Some(cx.spawn_in(window, async move |view, cx| {
            let client = match Client::new(&profile.origin, &profile.api_key) {
                Ok(client) => client,
                Err(error) => {
                    let _ = view.update_in(cx, |view, _window, cx| {
                        view.busy = false;
                        view.stage = SetupStage::Idle;
                        view.set_feedback(format!("连接失败：{error}"), false, cx);
                    });
                    return;
                }
            };
            let result = client.list_tasks().await;
            let _ = view.update_in(cx, |view, window, cx| {
                if view.only_child_state_changed(&snapshot, cx) {
                    view.busy = false;
                    view.stage = SetupStage::Idle;
                    cx.notify();
                    return;
                }
                match result {
                    Ok(_) => view.open_workspace(profile, window, cx),
                    Err(error) => {
                        view.busy = false;
                        view.stage = SetupStage::Idle;
                        view.set_feedback(format!("连接失败：{error}"), false, cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    /// 打开工作台并等它真正打开后再关闭自己。
    fn open_workspace(
        &mut self,
        profile: ConnectionProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        let context = LaunchContext {
            profiles: vec![profile],
            initial: Some(1),
        };
        let opening = app::open_workspace_with(cx, context);
        self.busy = true;
        self.stage = SetupStage::OpeningWorkspace;
        self.feedback = Some(("正在打开工作台…".into(), true));
        self.task = Some(cx.spawn(async move |_, cx| {
            let opened = opening.await;
            match opened {
                Ok(_) => {
                    let _ = cx.update(|cx| {
                        handle
                            .update(cx, |_, window, _| window.remove_window())
                            .map_err(|error| {
                                tracing::debug!(%error, "首次连接窗口关闭时已不可用");
                            })
                    });
                }
                Err(error) => {
                    // 工作台没有打开：保留首次连接窗口，用户可以直接重试。
                    tracing::error!(%error, "工作台窗口打开失败");
                }
            }
        }));
        cx.notify();
    }

    /// 输入变化时丢弃仍在进行的测试或连接请求；打开工作台阶段不打断。
    fn invalidate_pending(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, SetupStage::Testing | SetupStage::Connecting) {
            self.task = None;
            self.busy = false;
            self.stage = SetupStage::Idle;
            self.feedback = None;
            cx.notify();
        }
    }

    fn render_titlebar(&self, theme: WorkbenchTheme) -> impl IntoElement {
        TitleBar::new().child(
            h_flex()
                .h_full()
                .w_full()
                .items_center()
                .gap(px(8.))
                .pl(px(4.))
                .pr(px(6.))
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
                        .child("谷雨控制台"),
                )
                .child(div().flex_1())
                .child(
                    Button::new("setup-github")
                        .ghost()
                        .small()
                        .icon(IconName::Github)
                        .tooltip("打开 GitHub 仓库")
                        .accessibility_label("在新窗口打开 GitHub 仓库")
                        .on_click(|_, _, cx| cx.open_url("https://github.com/Jixiangup/guyu")),
                ),
        )
    }

    fn render_field_label(&self, text: &'static str, theme: WorkbenchTheme) -> impl IntoElement {
        div()
            .text_size(FONT_SMALL)
            .text_color(theme.muted)
            .child(text)
    }

    fn render_feedback(&self, theme: WorkbenchTheme, cx: &Context<Self>) -> gpui_kit::AnyElement {
        let text = match &self.feedback {
            Some((text, ok)) => (text.clone(), *ok),
            None => {
                if let Some(problem) = self.name_problem(cx) {
                    (SharedString::from(problem.message()), false)
                } else {
                    (SharedString::new(""), false)
                }
            }
        };
        div()
            .min_h(px(18.))
            .text_size(FONT_META)
            .text_color(if text.1 { theme.done } else { theme.failed })
            .child(text.0)
            .into_any_element()
    }
}

impl FirstConnection {
    /// 绑定三个输入框：回车提交，输入变化刷新按钮与反馈。
    fn subscribe_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let inputs = [self.address.clone(), self.key.clone(), self.name.clone()];
        for input in inputs {
            let subscription = cx.subscribe_in(&input, window, |view, _, event, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => view.connect(window, cx),
                    InputEvent::Change => view.invalidate_pending(cx),
                    InputEvent::Focus | InputEvent::Blur => {}
                }
                cx.notify();
            });
            self.subscriptions.push(subscription);
        }
    }
}

impl Render for FirstConnection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let suggested = self.suggested_name(cx);
        let name_input = self.name.clone();
        if name_input.read(cx).presentation().placeholder() != suggested.as_str() {
            name_input.update(cx, |input, cx| {
                input.set_placeholder(suggested.clone(), _window, cx);
            });
        }
        let can_test = self.can_test(cx);
        let can_connect = self.can_connect(cx);
        let busy = self.busy;

        let actions = h_flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .pt(px(4.))
            .child(
                Button::new("setup-test")
                    .outline()
                    .small()
                    .h(px(30.))
                    .label(if busy { "测试中…" } else { "测试连接" })
                    .loading(busy)
                    .disabled(!can_test)
                    .on_click(cx.listener(|view, _, window, cx| view.test_connection(window, cx))),
            )
            .child(
                Button::new("setup-connect")
                    .primary()
                    .small()
                    .h(px(30.))
                    .label(if busy { "处理中…" } else { "连接" })
                    .disabled(!can_connect)
                    .on_click(cx.listener(|view, _, window, cx| view.connect(window, cx))),
            );

        v_flex()
            .id("first-connection")
            .size_full()
            .bg(theme.bg)
            .text_color(theme.fg)
            .text_size(FONT_BODY)
            .track_focus(&self.focus_handle)
            .child(self.render_titlebar(theme))
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .px(px(24.))
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(430.))
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(px(21.))
                                    .font_semibold()
                                    .text_color(theme.fg)
                                    .child("连接到 Guyu"),
                            )
                            .child(
                                div()
                                    .text_size(FONT_META)
                                    .text_color(theme.muted)
                                    .child("输入宿主地址和 API Key，连接后打开工作台。"),
                            )
                            .child(
                                v_flex()
                                    .gap(px(4.))
                                    .child(self.render_field_label("服务器地址", theme))
                                    .child(
                                        Input::new(&self.address)
                                            .id("setup-address")
                                            .small()
                                            .cleanable(true),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap(px(4.))
                                    .child(self.render_field_label("API Key", theme))
                                    .child(
                                        Input::new(&self.key)
                                            .id("setup-key")
                                            .small()
                                            .mask_toggle()
                                            .content_type(InputContentType::Password),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap(px(4.))
                                    .child(self.render_field_label("连接名称", theme))
                                    .child(
                                        Input::new(&self.name)
                                            .id("setup-name")
                                            .small()
                                            .cleanable(true),
                                    )
                                    .child(
                                        div()
                                            .text_size(FONT_SMALL)
                                            .text_color(theme.muted)
                                            .child("留空自动命名；本机连接名称不可重复，最多 32 个可见字符。"),
                                    ),
                            )
                            .child(self.render_feedback(theme, cx))
                            .child(actions),
                    ),
            )
    }
}

/// 打开首次连接窗口。
pub fn open(cx: &mut App) {
    let mut options = TitleBar::window_options();
    options.window_min_size = Some(gpui_kit::size(px(SETUP_MIN_WIDTH), px(SETUP_MIN_HEIGHT)));
    let bounds =
        gpui_kit::Bounds::centered(None, gpui_kit::size(px(SETUP_WIDTH), px(SETUP_HEIGHT)), cx);
    options.window_bounds = Some(gpui_kit::WindowBounds::Windowed(bounds));
    gpui_kit::open_window(options, cx, |window, cx| {
        let view = cx.new(|cx| FirstConnection::new(window, cx, Vec::new()));
        view.update(cx, |view, cx| view.subscribe_inputs(window, cx));
        view
    })
    .detach();
}
