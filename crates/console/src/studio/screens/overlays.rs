//! 浮层：搜索台、运行抽屉、演职员、简介、追更设置。

use gpui_kit::{Context, IntoElement, ParentElement as _, Styled as _, div, px};
use guyu_ui::{ActiveTheme as _, EmptyState};

use super::super::state::{Overlay, StudioApp};

/// 渲染当前浮层。
pub fn render(app: &StudioApp, overlay: &Overlay, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let inner = match overlay {
        Overlay::Search => EmptyState::new("search-empty", "搜索台").into_any_element(),
        Overlay::RunDrawer(run_id) => {
            let title = app
                .run(run_id)
                .and_then(|run| app.media(&run.media_id))
                .map(|media| media.title.clone())
                .unwrap_or_else(|| "运行".to_owned());
            EmptyState::new("drawer", title).into_any_element()
        }
        Overlay::Cast(media_id) | Overlay::Overview(media_id) | Overlay::Follow(media_id) => {
            let title = app
                .media(media_id)
                .map(|media| media.title.clone())
                .unwrap_or_default();
            EmptyState::new("dialog", title).into_any_element()
        }
        Overlay::None => EmptyState::new("none", "").into_any_element(),
    };

    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(gpui_kit::Hsla::from(gpui_kit::rgba(0x05050acc)))
        .child(
            div()
                .w(px(560.))
                .p(px(20.))
                .rounded(theme.tokens.radius.lg)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .child(inner),
        )
}
