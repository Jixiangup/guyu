//! Guyu 控制台通过 HTTP 连接宿主，共用原生窗口和浏览器中的任务视图。
//!
//! 从仓库根目录运行 `cargo run -p guyu-console` 打开原生控制台。

#![deny(missing_docs)]

/// 供原生和 Web 控制台共用的 Guyu HTTP 客户端。
pub mod client;
mod extensions;
mod settings;
mod store;
mod task;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(not(target_arch = "wasm32"))]
use gpui_kit::TaskExt as _;
use gpui_kit::{App, AppContext as _, WindowOptions};

use task::TaskConsole;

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
        cx.new(|cx| TaskConsole::new(window, cx, origin))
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
