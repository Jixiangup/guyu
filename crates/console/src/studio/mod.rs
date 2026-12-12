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

use gpui_kit::{Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div};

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
