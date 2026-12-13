//! 剧场首页：主视觉 + 追更中 + 待补齐 + 全部影片。

use std::time::Duration;

use gpui_kit::base::animation::Lerp;
use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, Window,
    base::{Transition, transition},
    div,
    prelude::FluentBuilder as _,
    px,
};
use guyu_ui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, CardButton, EmptyState, PosterTile,
};

use super::super::{
    model::{AiringStatus, Media},
    state::StudioApp,
};

/// 渲染剧场首页。
pub fn render(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> gpui_kit::AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let following: Vec<&Media> = app
        .media
        .iter()
        .filter(|media| {
            app.is_following(&media.id) && media.airing.status == AiringStatus::Returning
        })
        .collect();
    let filling: Vec<&Media> = app
        .media
        .iter()
        .filter(|media| media.needs_filling())
        .collect();
    let featured = featured_media(app);

    if app.bootstrap_data {
        return div()
            .flex()
            .flex_col()
            .p(px(40.))
            .child(
                EmptyState::new("theater-empty", "片库里还没有东西")
                    .description("从宿主提交一次点播，入库的影片会出现在这里。点下方按钮打开搜索台，选好片名与集数即可。")
                    .action(
                        Button::new("theater-empty-search")
                            .label("开始点播")
                            .size(ButtonSize::Large)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_search(window, cx);
                            })),
                    ),
            )
            .into_any_element();
    }

    let hero = featured.map(|media| {
        let featured_id = media.id.clone();
        let season = media.first_season();
        let aired = season.map(|season| season.aired.len()).unwrap_or(0);
        let library = media.library_total();

        div()
            .relative()
            .min_h(px(420.))
            .flex()
            .items_end()
            .p(px(40.))
            .bg(colors.surface)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(32.))
                    .child(
                        PosterTile::new(media.title.clone(), 180.)
                            .radius(16.)
                            .poster_opt(media.poster_url.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .pb(px(6.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme.status.accent)
                                    // 宿主没给数据源名时只显示前半句，不留悬空的分隔符。
                                    .child(if media.source.is_empty() {
                                        "本周入库".to_owned()
                                    } else {
                                        format!("本周入库 · {}", media.source)
                                    }),
                            )
                            .child(div().text_size(px(46.)).child(media.title.clone()))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(colors.muted_foreground)
                                    .child(if media.kind.is_movie() {
                                        "电影".to_owned()
                                    } else if aired == 0 {
                                        // 没有元数据时集数未知，不能显示「已入库 0/0 集」。
                                        format!(
                                            "{} · {}",
                                            media.kind.label(),
                                            media.airing.summary(0)
                                        )
                                    } else {
                                        format!(
                                            "{} · {} · 已入库 {library}/{aired} 集",
                                            media.kind.label(),
                                            media.airing.summary(aired)
                                        )
                                    }),
                            )
                            .children(media.overview.as_ref().map(|overview| {
                                div()
                                    .max_w(px(620.))
                                    .text_size(px(13.))
                                    .text_color(colors.muted_foreground)
                                    .child(overview.lines().next().unwrap_or_default().to_owned())
                            }))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        Button::new("hero-open")
                                            .label("看这部")
                                            .size(ButtonSize::Large)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_media(&featured_id, window, cx);
                                            })),
                                    )
                                    .when(media.in_library, |actions| {
                                        actions.child(
                                            Button::new("hero-jellyfin")
                                                .variant(ButtonVariant::Outline)
                                                .size(ButtonSize::Large)
                                                .label("在 Jellyfin 打开")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.open_in_jellyfin(cx);
                                                })),
                                        )
                                    }),
                            ),
                    ),
            )
    });

    div()
        .flex()
        .flex_col()
        .children(hero)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(40.))
                .px(px(40.))
                .py(px(36.))
                .when(!following.is_empty(), |page| {
                    page.child(section(
                        "追更中",
                        format!("{} 部 · 新集自动入库", following.len()),
                        follow_strip(app, &following, window, cx),
                    ))
                })
                .when(!filling.is_empty(), |page| {
                    page.child(section(
                        "待补齐",
                        format!("{} 部", filling.len()),
                        fill_strip(app, &filling, window, cx),
                    ))
                })
                .child(section(
                    "全部影片",
                    format!("{} 部", app.media.len()),
                    poster_wall(app, &app.media, window, cx),
                )),
        )
        .into_any_element()
}

fn section(title: &str, count: String, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().text_size(px(17.)).child(title.to_owned()))
                .child(div().text_size(px(11.5)).child(count)),
        )
        .child(content)
}

fn featured_media(app: &StudioApp) -> Option<&Media> {
    app.runs
        .iter()
        .find(|run| run.status.is_terminal())
        .and_then(|run| app.media(&run.media_id))
        .or_else(|| app.media.first())
}

fn follow_strip(
    app: &StudioApp,
    following: &[&Media],
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    div()
        .flex()
        .flex_wrap()
        .gap(px(10.))
        .children(following.iter().map(|media| {
            let schedule = app.schedules.get(&media.id);
            let next = schedule
                .and_then(|schedule| {
                    schedule.time.as_ref().map(|time| {
                        let weekday = schedule
                            .weekday
                            .as_ref()
                            .map(|day| format!("每周{day} "))
                            .unwrap_or_default();
                        format!("{weekday}{time} 播出")
                    })
                })
                .or_else(|| {
                    media
                        .airing
                        .next_air_date
                        .as_ref()
                        .map(|date| format!("预计 {date} 播出（时间未定）"))
                })
                .unwrap_or_else(|| "下集时间未定".to_owned());

            let media_id = media.id.clone();
            let hover_id = media.id.clone();
            let app_entity = cx.entity();
            let hovered = app.hovered_media.as_deref() == Some(media.id.as_str());
            let hover_progress = transition(
                ("follow-hover", media.id.clone()),
                if hovered { 1. } else { 0. },
                Transition::new(Duration::from_millis(150)),
                window,
                cx,
            );
            CardButton::new(
                format!("follow-{media_id}"),
                format!("打开 {}", media.title),
            )
            .description(next.clone())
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
            .bg(colors.surface.lerp(&colors.secondary, hover_progress))
            .border_color(
                colors
                    .border
                    .lerp(&colors.foreground.opacity(0.16), hover_progress),
            )
            .flex()
            .items_center()
            .gap(px(12.))
            .w(px(320.))
            .p(px(12.))
            .rounded(theme.tokens.radius.md)
            .border_1()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_media(&media_id, window, cx);
            }))
            .child(
                PosterTile::new(media.title.clone(), 42.)
                    .radius(7.)
                    .poster_opt(media.poster_url.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .flex_1()
                    .child(div().text_size(px(13.)).child(media.title.clone()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(colors.muted_foreground)
                            .child(next),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.status.accent)
                    .child("追更中"),
            )
        }))
        .into_any_element()
}

fn fill_strip(
    app: &StudioApp,
    filling: &[&Media],
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> gpui_kit::AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    div()
        .flex()
        .flex_wrap()
        .gap(px(10.))
        .children(filling.iter().map(|media| {
            let season = media.first_season();
            let missing = season.map(|season| season.missing().len()).unwrap_or(0);
            let failed = season.map(|season| season.failed_count()).unwrap_or(0);
            let note = if failed > 0 {
                format!("缺 {missing} 集 · {failed} 集失败")
            } else {
                format!("缺 {missing} 集")
            };

            let media_id = media.id.clone();
            let hover_id = media.id.clone();
            let app_entity = cx.entity();
            let hovered = app.hovered_media.as_deref() == Some(media.id.as_str());
            let hover_progress = transition(
                ("fill-hover", media.id.clone()),
                if hovered { 1. } else { 0. },
                Transition::new(Duration::from_millis(150)),
                window,
                cx,
            );
            CardButton::new(format!("fill-{media_id}"), format!("打开 {}", media.title))
                .description(note.clone())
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
                .bg(colors.surface.lerp(&colors.secondary, hover_progress))
                .border_color(
                    colors
                        .border
                        .lerp(&colors.foreground.opacity(0.16), hover_progress),
                )
                .flex()
                .items_center()
                .gap(px(12.))
                .w(px(320.))
                .p(px(12.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_media(&media_id, window, cx);
                }))
                .child(
                    PosterTile::new(media.title.clone(), 42.)
                        .radius(7.)
                        .poster_opt(media.poster_url.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .flex_1()
                        .child(div().text_size(px(13.)).child(media.title.clone()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(colors.muted_foreground)
                                .child(note),
                        ),
                )
        }))
        .into_any_element()
}

fn poster_wall(
    app: &StudioApp,
    media: &[Media],
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_wrap()
        .gap(px(20.))
        .children(media.iter().map(|media| {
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
            let badge = if media.kind.is_movie() {
                if media.in_library {
                    "已入库"
                } else {
                    "未点播"
                }
            } else if app.is_following(&media.id) {
                "追更中"
            } else if progress >= 1. {
                "已入库"
            } else {
                "未点播"
            };

            let card_id = format!("poster-{}", media.id);
            let open_id = media.id.clone();
            let hover_id = media.id.clone();
            let app_entity = cx.entity();
            let hovered = app.hovered_media.as_deref() == Some(media.id.as_str());
            let hover_progress = transition(
                ("theater-hover", media.id.clone()),
                if hovered { 1. } else { 0. },
                Transition::new(Duration::from_millis(180)),
                window,
                cx,
            );

            let card = CardButton::new(card_id, format!("打开 {}", media.title))
                .description(format!("{} · {}", media.kind.label(), badge))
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
                                .badge(badge)
                                .progress(progress)
                                .hover_progress(hover_progress)
                                .poster_opt(media.poster_url.clone()),
                        )
                        .child(div().text_size(px(13.)).child(media.title.clone()))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(gpui_kit::Hsla::from(gpui_kit::rgb(0x86868f)))
                                .child(media.kind.label()),
                        ),
                );

            card
        }))
        .into_any_element()
}
