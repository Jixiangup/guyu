//! Guyu 控制台通过 HTTP 连接宿主，共用原生窗口和浏览器中的应用外壳。
//!
//! 从仓库根目录运行 `cargo run -p console` 打开原生控制台。

#![deny(missing_docs)]

mod app;
#[cfg(not(target_arch = "wasm32"))]
mod desktop_update;
mod extensions;
mod settings;
mod store;
mod task;
#[cfg(target_arch = "wasm32")]
mod web;
mod workspace;

#[cfg(not(target_arch = "wasm32"))]
use gpui_kit::TaskExt as _;
use gpui_kit::{App, AppContext as _, WindowOptions};

use app::ConsoleApp;

#[cfg(not(target_arch = "wasm32"))]
/// 启动原生窗口。连接信息由当前窗口持有，关闭窗口会结束客户端的订阅。
pub fn run_desktop() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            open_console(cx, None);
        });
}

fn open_console(cx: &mut App, origin: Option<String>) {
    let opening = gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
        cx.new(|cx| ConsoleApp::new(window, cx, origin))
    });
    #[cfg(not(target_arch = "wasm32"))]
    opening.detach_and_log_err(cx);
    #[cfg(target_arch = "wasm32")]
    cx.spawn(async move |_| match opening.await {
        Ok(_) => web::show_ready(),
        Err(error) => web::show_problem(&format!("控制台窗口启动失败。{error}")),
    })
    .detach();
    cx.activate(true);
}
