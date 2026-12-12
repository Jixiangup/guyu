//! 控制台的新界面层：视图模型、应用状态、外壳与各页面。
//!
//! 这一层只依赖 `guyu-ui`、`guyu-client` 与 GPUI base，不依赖 `gpui-kit` 的
//! styled component 层。旧的工作台界面在迁移完成前保留，完成后删除。

pub mod fixtures;
pub mod login;
pub mod model;
pub mod platform;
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme.clone().install(cx);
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
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(40.), px(40.)),
            size: size(px(width), px(height)),
        })),
        titlebar: Some(TitlebarOptions {
            title: Some(login::window_title().into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let opening = gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| StudioApp::new(window, cx))
    });
    opening.detach_and_log_err(cx);
}
