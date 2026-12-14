//! 控制台的新界面层：视图模型、应用状态、外壳与各页面。
//!
//! 这一层只依赖 `guyu-ui`、`guyu-client` 与 GPUI base，不依赖 `gpui-kit` 的
//! styled component 层。旧的工作台界面在迁移完成前保留，完成后删除。

pub mod adapter;
pub mod fixtures;
pub mod home;
pub mod image_client;
pub mod login;
pub mod model;
pub mod notifications;
pub mod platform;
pub mod preferences;
pub mod screens;
pub mod shell;
pub mod state;

use gpui_kit::{
    App, AppContext as _, Bounds, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, TaskExt as _, TitlebarOptions, Window, WindowBounds,
    WindowOptions, div, point, px, size,
};

use guyu_ui::GuyuTheme;
use platform::Platform;
use state::StudioApp;

impl Render for StudioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme.clone().install(cx);
        // 记录窗口是否在前台：后台任务事件据此决定要不要发系统通知。
        self.window_active = window.is_window_active();

        // 连接成功后换窗口：等这一帧结束再动窗口，避免在更新途中关掉自己。
        if self.pending_session.is_some() {
            cx.defer_in(window, |this, window, cx| {
                if let Some(session) = this.pending_session.take() {
                    state::switch_to_main_window(cx, window, session);
                }
            });
        }

        // 首帧之后聚焦根视图，键盘命令才有派发路径；之后不再抢焦点，避免打断输入框。
        if !self.focus_ready {
            self.focus_ready = true;
            self.focus_handle.focus(window, cx);
        }
        let platform = Platform::current();
        let body = if self.connected {
            shell::render(self, window, cx).into_any_element()
        } else {
            login::render(self, platform, cx).into_any_element()
        };

        // 键盘命令必须挂在带焦点与键上下文的根节点上，否则 keybinding 找不到派发目标。
        div()
            .id("studio-root")
            .w_full()
            .h_full()
            .track_focus(&self.focus_handle)
            .key_context("Studio")
            .on_key_down(
                cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    // 退场快照期间不再接受键盘操作，避免焦点落回正在消失的控件。
                    if this.closing_overlay.is_some() || this.closing_notice.is_some() {
                        cx.stop_propagation();
                        return;
                    }

                    // 搜索页的输入框自带 Input 键上下文，Enter、↑、↓、Esc 会先被它
                    // 绑走；页面级键盘路径必须在按键变成动作之前接住，否则输入框
                    // 聚焦时（页面打开后的默认状态）方向键与 Enter 都没有反应。
                    if !matches!(this.overlay, state::Overlay::None)
                        || !matches!(this.route, state::Route::Search)
                        || event.keystroke.modifiers.modified()
                    {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "enter" => {
                            cx.stop_propagation();
                            this.activate_search(window, cx);
                        }
                        "up" => {
                            cx.stop_propagation();
                            this.move_search(-1, cx);
                        }
                        "down" => {
                            cx.stop_propagation();
                            this.move_search(1, cx);
                        }
                        "escape" => {
                            cx.stop_propagation();
                            this.dismiss(window, cx);
                        }
                        _ => {}
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &state::StudioSearch, window, cx| {
                this.handle_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &state::StudioDismiss, window, cx| {
                this.dismiss(window, cx);
            }))
            .on_action(cx.listener(|this, _: &state::StudioNext, _, cx| {
                this.move_search(1, cx);
            }))
            .on_action(cx.listener(|this, _: &state::StudioPrev, _, cx| {
                this.move_search(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &state::StudioHeroPrev, _, cx| {
                if matches!(this.route, state::Route::Theater) {
                    this.cycle_hero(-1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &state::StudioHeroNext, _, cx| {
                if matches!(this.route, state::Route::Theater) {
                    this.cycle_hero(1, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &state::StudioActivate, window, cx| {
                this.activate_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &state::StudioSelectAll, _, cx| {
                this.select_all_aired(cx);
            }))
            .on_action(cx.listener(|this, _: &state::StudioClearSelection, _, cx| {
                this.clear_selection(cx);
            }))
            .child(body)
            .into_any_element()
    }
}

/// 注册 studio 的键盘命令。
///
/// 命令挂在根视图的 `Studio` 键上下文上，输入框自己的按键（方向键、Enter）优先，
/// 不会被这里的绑定抢走。
/// 注册 studio 的键盘命令；测试与启动路径共用同一份绑定。
pub fn bind_keys(cx: &mut App) {
    use gpui_kit::KeyBinding;

    cx.bind_keys(vec![
        KeyBinding::new(state::SEARCH_SHORTCUT, state::StudioSearch, None),
        KeyBinding::new("escape", state::StudioDismiss, None),
        KeyBinding::new("left", state::StudioHeroPrev, None),
        KeyBinding::new("right", state::StudioHeroNext, None),
        KeyBinding::new("up", state::StudioPrev, None),
        KeyBinding::new("down", state::StudioNext, None),
        KeyBinding::new("enter", state::StudioActivate, None),
        KeyBinding::new("cmd-enter", state::StudioActivate, None),
        KeyBinding::new(state::SELECT_ALL_SHORTCUT, state::StudioSelectAll, None),
    ]);
}

/// 把窗口居中到主显示器可用区域（排除菜单栏与 Dock）。
///
/// 拿不到显示器信息时退回左上角留白，避免窗口跑到屏幕外。
/// 构造 studio 窗口选项：尺寸、位置与自绘标题栏设置。
fn window_options(
    platform: Platform,
    origin: gpui_kit::Point<gpui_kit::Pixels>,
    width: f32,
    height: f32,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin,
            size: size(px(width), px(height)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some(login::window_title().into()),
            // 桌面端隐藏系统标题栏，导航与窗口控件都由 studio 自己画，
            // 避免「系统标题栏 + 应用顶栏」两层堆叠。
            appears_transparent: platform.is_desktop(),
            // 红绿灯的容器高度 = 按钮高 + 2 × y；y = 19 让圆点中心落在 26，
            // 与 52px 标题栏里文字、按钮的视觉中心对齐（y = 20 时圆点会低 1px）。
            traffic_light_position: (platform == Platform::Macos).then(|| point(px(20.), px(19.))),
        }),
        ..Default::default()
    }
}

/// 连接成功后打开主界面窗口。
///
/// # 为什么新开窗口而不是原地放大
///
/// GPUI 只提供 `resize`，没有移动窗口的接口。登录窗口是 920×600 居中，原地放大到
/// 1440×900 后位置仍停在登录窗的左上角，窗口右侧会顶出屏幕（顶栏操作与窗口按钮全看不见）。
/// 因此连接成功后新开一个按主界面尺寸居中的窗口，再关掉登录窗口。
///
/// # 返回任务而不是直接 detach
///
/// 新窗口是异步打开的：调用方必须等这个任务成功之后才能关登录窗口。GPUI 在 Windows
/// 和 Linux 上以 `QuitMode::LastWindowClosed` 运行，最后一个窗口一关就退出进程；先关
/// 登录窗口会让新窗口还没落进窗口表应用就退了，表现成点「连接」后闪退。
///
/// 任务失败时登录窗口保持打开，错误由调用方显示在登录页上。
///
/// 浏览器端只有一个画布，仍走原地 resize。
#[cfg(not(target_arch = "wasm32"))]
pub fn open_app_window(
    cx: &mut App,
    session: state::SessionPayload,
) -> gpui_kit::Task<anyhow::Result<()>> {
    let platform = Platform::current();
    let (width, height) = login::app_window_size(platform);
    let (width, height) = clamp_to_display(cx, width, height);
    let origin = centered_origin(cx, width, height);
    let options = window_options(platform, origin, width, height);

    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| StudioApp::new_connected(window, cx, session))
    });
    cx.activate(true);

    cx.spawn(async move |_| opening.await.map(|_| ()))
}

/// 把窗口尺寸钳制到主显示器可用区内，并留出边距。
///
/// 目标尺寸是按常见笔记本屏幕定的；接小屏幕或分屏时不能直接把窗口开到比屏幕还大，
/// 否则右侧与底部内容永久不可见，用户也没法用鼠标拖回来。
fn clamp_to_display(cx: &App, width: f32, height: f32) -> (f32, f32) {
    /// 窗口与屏幕边缘之间至少保留的间距。
    const MARGIN: f32 = 24.;

    let Some(display) = cx.primary_display() else {
        return (width, height);
    };
    let bounds = display.visible_bounds();
    let available_width = f32::from(bounds.size.width) - MARGIN * 2.;
    let available_height = f32::from(bounds.size.height) - MARGIN * 2.;
    (width.min(available_width), height.min(available_height))
}

fn centered_origin(cx: &App, width: f32, height: f32) -> gpui_kit::Point<gpui_kit::Pixels> {
    let Some(display) = cx.primary_display() else {
        return point(px(40.), px(40.));
    };
    let bounds = display.visible_bounds();
    let center = bounds.center();
    let x = f32::from(center.x) - width / 2.0;
    let y = f32::from(center.y) - height / 2.0;
    point(
        px(x.max(f32::from(bounds.origin.x))),
        px(y.max(f32::from(bounds.origin.y))),
    )
}

/// 启动新的控制台窗口。
///
/// 登录窗口是固定尺寸的小窗；连接成功后由 [`state::switch_to_main_window`] 换成主界面
/// 窗口。主题在窗口创建前写入全局，渲染时只需读。
pub fn run(cx: &mut App) {
    GuyuTheme::dark().install(cx);

    let platform = Platform::current();
    let demo_route = std::env::var_os("GUYU_STUDIO_ROUTE").is_some();
    let (width, height) = if demo_route {
        login::app_window_size(platform)
    } else {
        login::window_size(platform)
    };
    let (width, height) = clamp_to_display(cx, width, height);
    let origin = match std::env::var("GUYU_STUDIO_ORIGIN").ok().as_deref() {
        Some(value) => {
            let mut parts = value
                .split(',')
                .filter_map(|part| part.trim().parse::<f32>().ok());
            let x = parts.next().unwrap_or(40.);
            let y = parts.next().unwrap_or(40.);
            point(px(x), px(y))
        }
        None => centered_origin(cx, width, height),
    };

    let options = window_options(platform, origin, width, height);

    bind_keys(cx);

    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| StudioApp::new(window, cx))
    });
    opening.detach_and_log_err(cx);

    // 启动后主动激活：否则从终端或其它应用启动时窗口可能停在后台，
    // 看起来像「点了没反应」。
    cx.activate(true);
}
