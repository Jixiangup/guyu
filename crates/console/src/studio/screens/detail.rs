//! 媒体详情：档案头 + 选集 + 演职员 + 运行历史。

use gpui_kit::{Context, IntoElement, ParentElement as _, Styled as _, div, px};
use guyu_ui::{ActiveTheme as _, EmptyState};

use super::super::state::StudioApp;

/// 渲染媒体详情。选集与演职员在下一段补齐。
pub fn render(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let Some(media) = app.current_media() else {
        return EmptyState::new("detail-missing", "没有找到这部媒体").into_any_element();
    };

    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .px(px(40.))
        .py(px(28.))
        .child(div().text_size(px(38.)).child(media.title.clone()))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.tokens.colors.muted_foreground)
                .child(format!("{} · 来源 {}", media.kind.label(), media.source)),
        )
        .into_any_element()
}
