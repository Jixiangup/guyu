//! Guyu 控制台通过 HTTP 连接宿主，共用原生窗口和浏览器中的应用外壳。
//!
//! 从仓库根目录运行 `cargo run -p console` 打开原生控制台。

#![deny(missing_docs)]

#[cfg(target_arch = "wasm32")]
mod app;
#[cfg(not(target_arch = "wasm32"))]
mod desktop_update;
mod extensions;
#[cfg(not(target_arch = "wasm32"))]
pub mod http_client;
mod settings;
mod store;
pub mod studio;
#[cfg(target_arch = "wasm32")]
mod task;
#[cfg(not(target_arch = "wasm32"))]
mod task_detail;
#[cfg(target_arch = "wasm32")]
mod web;
pub mod workbench;

#[cfg(target_arch = "wasm32")]
use gpui_kit::{App, AppContext as _, WindowOptions};

#[cfg(target_arch = "wasm32")]
use app::ConsoleApp;

#[cfg(not(target_arch = "wasm32"))]
/// 启动原生窗口。连接信息由当前窗口持有，关闭窗口会结束客户端的订阅。
///
/// 默认启动新的 studio 界面；设置 `GUYU_CONSOLE_WORKBENCH=1` 可回到旧工作台，
/// 便于迁移期间对照。旧界面在迁移完成后删除。
pub fn run_desktop() {
    if std::env::var_os("GUYU_CONSOLE_WORKBENCH").is_some() {
        workbench::app::run_desktop();
        return;
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            studio::run(cx);
        });
}

#[cfg(target_arch = "wasm32")]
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
