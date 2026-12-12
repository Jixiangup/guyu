//! 系统通知：窗口不在前台时，把「需要用户处理」的结果发到桌面。
//!
//! 只用在一个地方：[`super::state::StudioApp::announce_task`]。窗口聚焦时一律
//! 走应用内提示，不打扰系统通知中心；不紧急的结果即使窗口不在前台也只在应用内
//! 显示，避免通知刷屏。

/// 发送一条系统通知；平台不支持或发送失败时静默忽略。
#[cfg(not(target_arch = "wasm32"))]
pub fn system(title: &str, body: &str) {
    let title = title.to_owned();
    let body = body.to_owned();
    // 平台通知 API 可能阻塞几十毫秒，放独立线程，别卡住界面。
    std::thread::spawn(move || {
        let result = notify_rust::Notification::new()
            .summary(&title)
            .body(&body)
            .auto_icon()
            .show();
        if let Err(error) = result {
            tracing::debug!("系统通知发送失败：{error}");
        }
    });
}

/// WASM 没有系统通知，调用方会退回应用内提示。
#[cfg(target_arch = "wasm32")]
pub fn system(_title: &str, _body: &str) {}
