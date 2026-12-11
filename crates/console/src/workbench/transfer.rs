//! 实时传输条的共享渲染：底部面板与任务详情页用同一份标题、进度条与字节/速率文案。
//!
//! 调用方只提供最近一次 [`TransferInfo`] 采样；方向、阶段与百分比如何解释由这里
//! 和 [`crate::workbench::state`] 的格式化函数决定，不再各写一套。

use gpui_kit::{
    AnyElement, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, component::h_flex, div, px,
};
use guyu_api::{TransferDirection, TransferInfo, TransferPhase};

use crate::workbench::{
    state::{transfer_percent, transfer_rate_text, transfer_size_text},
    theme::{FONT_TINY, WorkbenchTheme},
};

/// 实时传输条：方向、集号、进度条，以及已传/总量与速率。
///
/// `id_prefix` 区分同一窗口里同时出现的多个进度条（底部面板与任务详情页）。
pub(crate) fn transfer_strip(
    info: &TransferInfo,
    theme: WorkbenchTheme,
    mono_font: SharedString,
    id_prefix: &'static str,
) -> AnyElement {
    let label = match info.episode {
        Some(episode) => format!("第 {episode} 集"),
        None => info.file_name.clone(),
    };
    let headline = match (info.phase, info.direction) {
        (TransferPhase::Sending, TransferDirection::Download) => format!("下载{label}"),
        (TransferPhase::Sending, TransferDirection::Upload) => format!("上传{label}"),
        (TransferPhase::Sent, TransferDirection::Download) => {
            format!("{label}下载数据已收完")
        }
        (TransferPhase::Sent, TransferDirection::Upload) => {
            format!("{label}上传数据已发送，正在核对远端文件")
        }
        (TransferPhase::Verifying, _) => format!("校验{label}"),
        (TransferPhase::Done, TransferDirection::Download) => format!("{label}下载完成"),
        (TransferPhase::Done, TransferDirection::Upload) => format!("{label}发布完成"),
    };
    let percent = transfer_percent(info);
    let detail = transfer_detail(info);

    h_flex()
        .h(px(26.))
        .flex_shrink_0()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .border_b_1()
        .border_color(theme.border_soft)
        .bg(theme.surface_2)
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(260.))
                .truncate()
                .text_size(FONT_TINY)
                .text_color(theme.fg_2)
                .child(headline),
        )
        .child(thin_progress(percent, theme.primary, theme, id_prefix))
        .child(
            div()
                .flex_shrink_0()
                .font_family(mono_font)
                .text_size(FONT_TINY)
                .text_color(theme.muted)
                .child(detail),
        )
        .into_any_element()
}

/// 进度条右侧的字节文案：字节数始终来自结构化字段，不从标题反解析。
fn transfer_detail(info: &TransferInfo) -> String {
    match info.phase {
        TransferPhase::Sending => {
            let mut detail = transfer_size_text(info.bytes);
            if let Some(total) = info.total {
                detail.push_str(&format!(" / {}", transfer_size_text(total)));
            }
            if let Some(rate) = info.rate {
                detail.push_str(&format!(" · {}", transfer_rate_text(rate)));
            }
            detail
        }
        TransferPhase::Verifying => {
            let mut detail = format!("已校验 {}", transfer_size_text(info.bytes));
            if let Some(total) = info.total {
                detail.push_str(&format!(" / {}", transfer_size_text(total)));
            }
            detail
        }
        TransferPhase::Sent | TransferPhase::Done => {
            let mut detail = transfer_size_text(info.bytes);
            if let Some(total) = info.total {
                detail.push_str(&format!(" / {}", transfer_size_text(total)));
            }
            detail
        }
    }
}

/// 细进度条：宽度按百分比取整，`id` 只需在同一窗口内唯一。
pub(crate) fn thin_progress(
    pct: u8,
    color: Hsla,
    theme: WorkbenchTheme,
    id: &'static str,
) -> impl IntoElement {
    let ratio = (pct.min(100) as f32) / 100.0;
    div()
        .id(SharedString::from(format!("{id}-progress-{pct}")))
        .flex_1()
        .min_w_0()
        .h(px(3.))
        .rounded_full()
        .bg(theme.surface_3)
        .child(
            div()
                .h_full()
                .w(gpui_kit::relative(ratio))
                .rounded_full()
                .bg(color),
        )
}
