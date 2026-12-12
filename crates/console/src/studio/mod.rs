//! 控制台的新界面层：视图模型、应用状态、外壳与各页面。
//!
//! 这一层只依赖 `guyu-ui`、`guyu-client` 与 GPUI base，不依赖 `gpui-kit` 的
//! styled component 层。旧的工作台界面在迁移完成前保留，完成后删除。

pub mod adapter;
pub mod fixtures;
pub mod login;
pub mod model;
pub mod platform;
pub mod preferences;
pub mod screens;
pub mod shell;
pub mod state;

use gpui_kit::{
    App, AppContext as _, Bounds, Context, IntoElement, ParentElement as _, Render, Styled as _,
    TaskExt as _, TitlebarOptions, Window, WindowBounds, WindowOptions, div, point, px, size,
};

use guyu_ui::GuyuTheme;
use platform::Platform;
use state::StudioApp;

impl Render for StudioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme.clone().install(cx);

        // 首帧之后聚焦根视图，键盘命令才有派发路径；之后不再抢焦点，避免打断输入框。
        if !self.focus_ready {
            self.focus_ready = true;
            self.focus_handle.focus(window, cx);
        }
        let platform = Platform::current();
        if self.connected {
            div()
                .w_full()
                .h_full()
                .child(shell::render(self, cx))
                .into_any_element()
        } else {
            div()
                .w_full()
                .h_full()
                .child(login::render(self, platform, cx))
                .into_any_element()
        }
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
        KeyBinding::new("up", state::StudioPrev, None),
        KeyBinding::new("down", state::StudioNext, None),
        KeyBinding::new("enter", state::StudioActivate, None),
        KeyBinding::new("cmd-enter", state::StudioActivate, None),
        KeyBinding::new(state::SELECT_ALL_SHORTCUT, state::StudioSelectAll, None),
    ]);
}

/// 启动新的控制台窗口。
///
/// 登录窗口是固定尺寸的小窗；连接成功后由 [`StudioApp::connect`] 把窗口放大成
/// 主界面尺寸。主题在窗口创建前写入全局，渲染时只需读。
pub fn run(cx: &mut App) {
    GuyuTheme::dark().install(cx);

    let platform = Platform::current();
    let demo_route = std::env::var_os("GUYU_STUDIO_ROUTE").is_some();
    let (width, height) = if demo_route {
        login::app_window_size(platform)
    } else {
        login::window_size(platform)
    };
    let origin = match std::env::var("GUYU_STUDIO_ORIGIN").ok().as_deref() {
        Some(value) => {
            let mut parts = value
                .split(',')
                .filter_map(|part| part.trim().parse::<f32>().ok());
            let x = parts.next().unwrap_or(40.);
            let y = parts.next().unwrap_or(40.);
            point(px(x), px(y))
        }
        None => point(px(40.), px(40.)),
    };

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin,
            size: size(px(width), px(height)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some(login::window_title().into()),
            // 桌面端隐藏系统标题栏，导航与窗口控件都由 studio 自己画，
            // 避免「系统标题栏 + 应用顶栏」两层堆叠。
            appears_transparent: platform.is_desktop(),
            // 红绿灯的容器高度 = 按钮高 + 2 × y，因此 y = (52 − 12) / 2 = 20
            // 让系统把三个圆点垂直居中在我们这条 52px 标题栏里。
            traffic_light_position: (platform == Platform::Macos).then(|| point(px(20.), px(20.))),
        }),
        ..Default::default()
    };

    bind_keys(cx);

    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| StudioApp::new(window, cx))
    });
    opening.detach_and_log_err(cx);
}
