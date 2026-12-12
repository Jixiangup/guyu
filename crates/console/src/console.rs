//! Guyu 控制台：桌面窗口与浏览器共用同一套界面。
//!
//! 从仓库根目录运行 `cargo run -p console` 打开原生控制台；浏览器版由宿主页面
//! 加载 WASM 产物后调用 `web::start`。
//!
//! # 边界
//!
//! 控制台只依赖 `guyu-ui`（自有组件库）、`guyu-client`（HTTP 契约）与 GPUI 的
//! base 层，不使用 `gpui-kit` 的 styled component 层。四端差异收敛在
//! [`studio::platform`]，页面代码不写 `cfg(target_arch)` 分支。

#![deny(missing_docs)]

mod assets;
pub mod studio;

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
use gpui_kit::App;

#[cfg(not(target_arch = "wasm32"))]
/// 启动原生窗口。
pub fn run_desktop() {
    gpui_kit::application()
        .with_assets(assets::ConsoleAssets::new(""))
        .run(|cx| {
            gpui_kit::init(cx);
            // 海报等远程图片走 reqwest；装不上只影响图片，不影响其它功能。
            if let Err(error) = studio::image_client::install(cx) {
                tracing::warn!(%error, "安装图片下载客户端失败，海报将无法显示");
            }
            // 系统通知需要应用身份：Windows 上按它注册 AUMID，通知卡片显示「谷雨」；
            // 点通知回到应用窗口。
            cx.set_app_identity("me.liujixiang.guyu.console", "谷雨");
            cx.on_system_notification_response(|_response, app| {
                app.activate(true);
            });
            // 诊断用：系统通知的身份／权限问题只能真机验证，启动时先弹一条试试。
            if std::env::var_os("GUYU_STUDIO_NOTIFY_TEST").is_some() {
                studio::notifications::system(cx, "guyu-notify-test", "谷雨", "系统通知通道正常");
            }
            studio::run(cx);
        });
}

/// 在浏览器里启动控制台。
///
/// 与桌面端共用同一个 [`studio::run`]：同一套视图、组件与主题，差异只有窗口
/// 尺寸和「没有窗口控件」，由 [`studio::platform::Platform::Web`] 在运行时决定。
#[cfg(target_arch = "wasm32")]
fn open_console(cx: &mut App, _origin: Option<String>) {
    studio::run(cx);
    web::show_ready();
    cx.activate(true);
}
