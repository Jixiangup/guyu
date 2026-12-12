//! 系统通知：窗口不在前台时，把「需要用户处理」的结果发到桌面。
//!
//! 用 GPUI 自带的 `App::show_system_notification`（Windows 上是 toast，其它
//! 平台走各自的通知中心），不引第三方通知库。启动时在 [`super::run`] 里用
//! `set_app_identity` 登记应用身份，通知卡片才会显示「谷雨」而不是借用别的
//! 程序的 AUMID。
//!
//! 只用在一个地方：[`super::state::StudioApp::announce_task`]。窗口聚焦时一律
//! 走应用内提示，不打扰系统通知中心；不紧急的结果即使窗口不在前台也只在应用内
//! 显示，避免通知刷屏。

use gpui_kit::{App, SystemNotification};

/// 发送一条系统通知。
///
/// 相同 `tag` 的重复通知会替换上一条（同一任务多次提醒不堆叠）。
pub fn system(app: &App, tag: &str, title: &str, body: &str) {
    app.show_system_notification(SystemNotification {
        tag: tag.to_owned().into(),
        title: title.to_owned().into(),
        body: body.to_owned().into(),
        actions: Vec::new(),
    });
}
