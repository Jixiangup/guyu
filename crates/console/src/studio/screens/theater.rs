//! 剧场首页：主视觉 + 追更中 + 待补齐 + 全部影片。

use std::time::Duration;

use gpui_kit::base::animation::Lerp;
use gpui_kit::{
    Animation, AnimationExt as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Window,
    base::{Transition, transition},
    div, linear_color_stop, linear_gradient,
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
    let featured = app.hero_media();
    let hero_count = app.hero_candidates().len();
    let hero_index = app.hero_index.min(hero_count.saturating_sub(1));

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
        let controls = (hero_count > 1).then(|| hero_controls(hero_index, hero_count, app, cx));
        // 背景大图铺满主视觉，上面压一层从左到右的深色渐变：
        // 文字在左侧，右侧留出画面，既用上了 TMDb 的 backdrop，也不牺牲可读性。
        let backdrop = media.backdrop_url.clone();
        // 轮播时上一张垫在下面，新图 260ms 淡入：两张图交叉，中间不露底色。
        let previous_backdrop = app.hero_previous_backdrop.clone();
        let hero_index = app.hero_index;
        let scrim = linear_gradient(
            90.,
            linear_color_stop(colors.background.alpha(0.96), 0.),
            linear_color_stop(colors.background.alpha(0.55), 1.),
        );
        // 主视觉要显示最新一季的进度：用第一季会把「第 4 季更新到 19 集」写成
        // 「更新至第 20 集」，因为第一季早就播完了。
        let season = media.seasons.last();
        let aired = season.map(|season| season.aired.len()).unwrap_or(0);
        let library = media.library_total();

        div()
            .id("studio-hero")
            .relative()
            .min_h(px(420.))
            .flex()
            .items_end()
            .p(px(40.))
            .bg(colors.surface)
            // 悬停时暂停自动轮播：用户正在读简介，不该被切走。
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.hero_hovered != *hovered {
                    this.hero_hovered = *hovered;
                    cx.notify();
                }
            }))
            .when_some(previous_backdrop, |hero, url| {
                hero.child(
                    gpui_kit::img(url)
                        .absolute()
                        .inset_0()
                        .w_full()
                        .h_full()
                        .object_fit(gpui_kit::ObjectFit::Cover),
                )
            })
            .when_some(backdrop, |hero, url| {
                hero.child(
                    gpui_kit::img(url)
                        .absolute()
                        .inset_0()
                        .w_full()
                        .h_full()
                        .object_fit(gpui_kit::ObjectFit::Cover)
                        // 420ms 交叉淡入：260ms 在 60fps 下只有十几帧，观感仍偏硬。
                        .with_animation(
                            format!("hero-backdrop-{hero_index}"),
                            Animation::new(Duration::from_millis(420))
                                .with_easing(gpui_kit::base::animation::ease_out_cubic),
                            |image, progress| {
                                image
                                    .opacity(progress)
                                    .object_fit(gpui_kit::ObjectFit::Cover)
                            },
                        ),
                )
            })
            .child(div().absolute().inset_0().bg(scrim))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(32.))
                    // 文字与海报跟着换：淡入 + 轻微上移，和背景图同步但不抢戏。
                    .with_animation(
                        format!("hero-content-{hero_index}"),
                        Animation::new(Duration::from_millis(220))
                            .with_easing(gpui_kit::base::animation::ease_out_cubic),
                        |content, progress| content.opacity(progress).mt(px(6. * (1. - progress))),
                    )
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
            .children(controls)
    });

    div()
        .flex()
        .flex_col()
        // 预热所有候选作品的背景图：远程图片要下载，若等到切换那一刻才加载，
        // 260ms 的淡入会在图片到位之前就播完，用户看到的仍是一次硬切。
        .child(prefetch_backdrops(app))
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

/// 把候选作品的背景图提前加载好。
///
/// 用一个零尺寸、裁切掉的图层承载：GPUI 的图片缓存按 URL 记，布局过就会下载，
/// 真正展示时直接从缓存取，淡入才看得见。零尺寸保证它既不影响布局，也不参与命中测试。
fn prefetch_backdrops(app: &StudioApp) -> gpui_kit::AnyElement {
    div()
        .w(px(0.))
        .h(px(0.))
        .overflow_hidden()
        .children(
            app.hero_candidates()
                .iter()
                .filter_map(|media| media.backdrop_url.clone())
                .map(|url| gpui_kit::img(url).w(px(1.)).h(px(1.))),
        )
        .into_any_element()
}

/// 主视觉右下角的轮播控件：上一部 / 下一部 + 圆点。
///
/// 只做手动切换：自动轮播会在用户读简介时换片，也让「当前是哪一部」变得不可预期；
/// 圆点直接用作品标题做可访问名，读屏能听出点的是哪一部。
fn hero_controls(
    index: usize,
    count: usize,
    app: &StudioApp,
    cx: &mut Context<StudioApp>,
) -> gpui_kit::AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    div()
        .absolute()
        .right(px(40.))
        .bottom(px(40.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            Button::new("hero-prev")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .label("上一部")
                .accessibility_label("上一部作品")
                .on_click(cx.listener(|this, _, _, cx| this.cycle_hero(-1, cx))),
        )
        .child(
            div().flex().items_center().gap(px(6.)).children(
                app.hero_candidates()
                    .iter()
                    .enumerate()
                    .map(|(dot, media)| {
                        let selected = dot == index;
                        let title = media.title.clone();
                        Button::new(format!("hero-dot-{dot}"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::XSmall)
                            .selected(selected)
                            .label("●")
                            .accessibility_label(if selected {
                                format!("{title}，当前")
                            } else {
                                title
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.select_hero(dot, cx)))
                    }),
            ),
        )
        .child(
            Button::new("hero-next")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .label("下一部")
                .accessibility_label("下一部作品")
                .on_click(cx.listener(|this, _, _, cx| this.cycle_hero(1, cx))),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(colors.muted_foreground)
                .child(format!("{}/{}", index + 1, count)),
        )
        .into_any_element()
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
            // 主视觉要显示最新一季的进度：用第一季会把「第 4 季更新到 19 集」写成
            // 「更新至第 20 集」，因为第一季早就播完了。
            let season = media.seasons.last();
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
            // 主视觉要显示最新一季的进度：用第一季会把「第 4 季更新到 19 集」写成
            // 「更新至第 20 集」，因为第一季早就播完了。
            let season = media.seasons.last();
            let progress = if media.kind.is_movie() {
                if media.in_library { 1. } else { 0. }
            } else {
                season
                    .map(|season| {
                        if season.aired.is_empty() {
                            0.
                        } else {
                            season.library_count() as f32 / season.aired.len() as f32
                        }
                    })
                    .unwrap_or(0.)
            };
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
