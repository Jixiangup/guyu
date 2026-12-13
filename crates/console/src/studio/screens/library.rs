//! 片库：类型过滤 + 完整海报墙。

use std::time::Duration;

use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, Window,
    base::{Transition, transition},
    div, px,
};
use guyu_ui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, CardButton, EmptyState, PosterTile,
};

use super::super::{model::MediaKind, state::StudioApp};

/// 全部类型过滤项。
pub const KINDS: [Option<MediaKind>; 5] = [
    None,
    Some(MediaKind::Tv),
    Some(MediaKind::Movie),
    Some(MediaKind::Anime),
    Some(MediaKind::Variety),
];

/// 渲染片库。
pub fn render(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let filtered: Vec<_> = app
        .media
        .iter()
        .filter(|media| app.kind_filter.is_none_or(|kind| media.kind == kind))
        .collect();

    let filters = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .children(KINDS.into_iter().map(|kind| {
            let selected = app.kind_filter == kind;
            let label = kind.map(MediaKind::label).unwrap_or("全部");
            Button::new(format!(
                "filter-{}",
                kind.map(|kind| kind.label()).unwrap_or("all")
            ))
            .variant(if selected {
                ButtonVariant::Default
            } else {
                ButtonVariant::Ghost
            })
            .size(ButtonSize::Small)
            .selected(selected)
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.kind_filter = kind;
                cx.notify();
            }))
        }));

    let body = if filtered.is_empty() {
        EmptyState::new("library-empty", "这个分类还没有影片")
            .description("换个分类，或者回剧场看全部")
            .into_any_element()
    } else {
        div()
            .flex()
            .flex_wrap()
            .gap(px(20.))
            .children(filtered.into_iter().map(|media| {
                let season = media.first_season();
                let progress = season
                    .map(|season| {
                        if season.aired.is_empty() {
                            0.
                        } else {
                            season.library_count() as f32 / season.aired.len() as f32
                        }
                    })
                    .unwrap_or(0.);
                let card_id = format!("lib-{}", media.id);
                let open_id = media.id.clone();
                let hover_id = media.id.clone();
                let app_entity = cx.entity();
                let hovered = app.hovered_media.as_deref() == Some(media.id.as_str());
                let hover_progress = transition(
                    ("library-hover", media.id.clone()),
                    if hovered { 1. } else { 0. },
                    Transition::new(Duration::from_millis(180)),
                    window,
                    cx,
                );
                let description = media.first_season().map_or_else(
                    || format!("{} · 已入库 {}", media.kind.label(), media.library_total()),
                    |season| {
                        format!(
                            "{} · 已入库 {}/{} 集",
                            media.kind.label(),
                            season.library_count(),
                            season.aired.len()
                        )
                    },
                );

                let card = CardButton::new(card_id, format!("打开 {}", media.title))
                    .description(description.clone())
                    .on_hover(move |is_hovered, _, cx| {
                        let hover_id = hover_id.clone();
                        app_entity.update(cx, |this, cx| {
                            if *is_hovered {
                                this.hovered_media = Some(hover_id.clone());
                            } else if this.hovered_media.as_deref() == Some(hover_id.as_str()) {
                                this.hovered_media = None;
                            }
                            cx.notify();
                        });
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_media(&open_id, window, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .w(px(158.))
                            .cursor_pointer()
                            .child(
                                PosterTile::new(media.title.clone(), 158.)
                                    .progress(progress)
                                    .hover_progress(hover_progress)
                                    .poster_opt(media.poster_url.clone()),
                            )
                            .child(div().text_size(px(13.)).child(media.title.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(colors.muted_foreground)
                                    .child(description),
                            ),
                    );

                card
            }))
            .into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(20.))
        .px(px(40.))
        .py(px(34.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().text_size(px(32.)).child("片库"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{} 部", filtered_count(app))),
                )
                .child(div().flex_1())
                .child(filters),
        )
        .child(body)
}

fn filtered_count(app: &StudioApp) -> usize {
    app.media
        .iter()
        .filter(|media| app.kind_filter.is_none_or(|kind| media.kind == kind))
        .count()
}
