//! 媒体详情：档案头 + 选集 + 演职员 + 运行历史。

use std::time::Duration;

use gpui_kit::{
    ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, TestSupportExt as _, Window,
    base::{Transition, transition},
    div,
    prelude::FluentBuilder as _,
    px,
};
use guyu_ui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, CardButton, EmptyState, PosterTile,
    TextField,
};

use super::super::shell::run_pill;
use super::super::{
    model::{AiringStatus, EpisodeState, Media, Person, Season},
    state::{EPISODE_PAGE_SIZE, StudioApp},
};

/// 渲染媒体详情。
pub fn render(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let Some(media) = app.current_media() else {
        return EmptyState::new("detail-missing", "没有找到这部媒体")
            .description("它可能已经被删除")
            .into_any_element();
    };
    let season_number = app.current_season();
    let season = media.season(season_number);
    // 电影没有季与集，详情页用「正片」表达；剧集找不到目标季才是数据问题。
    if season.is_none() && !media.kind.is_movie() {
        return EmptyState::new("detail-no-season", "这部媒体没有这一季").into_any_element();
    }

    div()
        .flex()
        .flex_col()
        .child(head(app, media, season, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(34.))
                .px(px(40.))
                .py(px(28.))
                .when_some(season, |body, season| {
                    body.child(selection(app, media, season, window, cx))
                })
                .when(media.kind.is_movie(), |body| {
                    body.child(movie_section(app, media, cx))
                })
                .child(cast_section(app, media, cx))
                .child(runs_section(app, media, cx)),
        )
        .into_any_element()
}

fn head(
    app: &StudioApp,
    media: &Media,
    season: Option<&Season>,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let status = theme.status;

    let aired = season.map(|season| season.aired.len()).unwrap_or(0);
    let library = season.map(Season::library_count).unwrap_or(0);
    let failed = season.map(Season::failed_count).unwrap_or(0);
    let status_line = match media.airing.status {
        AiringStatus::Released => {
            if media.kind.is_movie() {
                app.movie_state(&media.id).label().to_owned()
            } else if media.in_library {
                "已入库".to_owned()
            } else {
                "未点播".to_owned()
            }
        }
        _ => {
            if failed > 0 {
                format!("已入库 {library}/{aired} 集 · 失败 {failed}")
            } else {
                format!("已入库 {library}/{aired} 集")
            }
        }
    };

    let overview = media.overview.clone().unwrap_or_default();
    let long = overview.chars().count() > 90;
    let credits = media.credits.director.as_ref().map(|director| {
        let leads = media
            .credits
            .cast
            .iter()
            .take(3)
            .map(|person| person.name.clone())
            .collect::<Vec<_>>()
            .join("、");
        if leads.is_empty() {
            format!("导演 {director}")
        } else {
            format!("导演 {director} · 主演 {leads}")
        }
    });

    let follow_note = follow_note(app, media);
    let selected = app.selection.len();
    let primary_label = if media.kind.is_movie() {
        "点播这部电影".to_owned()
    } else if selected == 0 {
        "点播全部已播".to_owned()
    } else {
        "点播所选".to_owned()
    };

    // 电影没有集数，播出摘要为空；拼元信息时不能留下空的分隔段。
    let mut meta_parts = vec![media.kind.label().to_owned()];
    let summary = media.airing.summary(aired);
    if !summary.is_empty() {
        meta_parts.push(summary);
    }
    if !media.source.is_empty() {
        meta_parts.push(format!("来源 {}", media.source));
    }
    if !status_line.is_empty() {
        meta_parts.push(status_line);
    }
    let meta_line = meta_parts.join(" · ");

    // 详情头用作品背景图打底，文字与海报都在左侧，因此压一层从左到右的深色渐变：
    // 左边保证可读，右边留出画面，和剧场主视觉同一套处理。
    let backdrop = media.backdrop_url.clone();
    let scrim = gpui_kit::linear_gradient(
        90.,
        gpui_kit::linear_color_stop(colors.background.alpha(0.96), 0.),
        gpui_kit::linear_color_stop(colors.background.alpha(0.6), 1.),
    );

    div()
        .relative()
        .flex()
        .flex_col()
        .gap(px(20.))
        .px(px(40.))
        .pt(px(20.))
        .pb(px(24.))
        .border_b_1()
        .border_color(colors.border)
        .when_some(backdrop, |head, url| {
            head.child(
                gpui_kit::img(url)
                    .absolute()
                    .inset_0()
                    .w_full()
                    .h_full()
                    .object_fit(gpui_kit::ObjectFit::Cover),
            )
            .child(div().absolute().inset_0().bg(scrim))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child(
                    Button::new("crumb-theater")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("剧场")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(super::super::state::Route::Theater, cx);
                            cx.notify();
                        })),
                )
                .child("/")
                .child(
                    Button::new("crumb-library")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("片库")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.navigate(super::super::state::Route::Library, cx);
                            cx.notify();
                        })),
                )
                .child("/")
                .child(media.title.clone()),
        )
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(32.))
                .child(
                    PosterTile::new(media.title.clone(), 188.)
                        .radius(18.)
                        .poster_opt(media.poster_url.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(status.accent)
                                .child(meta_line),
                        )
                        .child(div().text_size(px(40.)).child(media.title.clone()))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors.muted_foreground)
                                .child(format!(
                                    "{} / {}",
                                    media.original_title.clone().unwrap_or_default(),
                                    media
                                        .year
                                        .map(|year| year.to_string())
                                        .unwrap_or_else(|| "—".to_owned())
                                )),
                        )
                        .children(credits.map(|credits| {
                            div()
                                .text_size(px(12.))
                                .text_color(colors.muted_foreground)
                                .child(credits)
                        }))
                        .child(if overview.is_empty() {
                            div()
                                .text_size(px(12.))
                                .text_color(colors.muted_foreground)
                                .child("暂无简介 · 元数据源没有返回这部剧的介绍")
                                .into_any_element()
                        } else {
                            let clamp = if long { 3 } else { 8 };
                            div()
                                .max_w(px(720.))
                                .text_size(px(13.))
                                .line_height(px(21.))
                                .max_h(px(21. * clamp as f32))
                                .overflow_hidden()
                                .text_color(colors.muted_foreground)
                                .child(overview.split("\n\n").collect::<Vec<_>>().join(" "))
                                .into_any_element()
                        })
                        .children(long.then(|| {
                            Button::new("overview-open")
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::XSmall)
                                .label("展开简介")
                                .self_start()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let Some(media) = this.current_media() else {
                                        return;
                                    };
                                    let media_id = media.id.clone();
                                    this.overlay = super::super::state::Overlay::Overview(media_id);
                                    cx.notify();
                                }))
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(8.))
                                .child(
                                    Button::new("detail-demand")
                                        .size(ButtonSize::Large)
                                        .disabled(app.demanding.is_some())
                                        .label(
                                            app.demanding
                                                .clone()
                                                .unwrap_or_else(|| primary_label.clone()),
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.demand(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("detail-jellyfin")
                                        .variant(ButtonVariant::Outline)
                                        .size(ButtonSize::Large)
                                        .disabled(!media.in_library)
                                        .label("在 Jellyfin 打开")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.open_in_jellyfin(cx);
                                        })),
                                )
                                .when(media.airing.status == AiringStatus::Returning, |actions| {
                                    actions.child(
                                        Button::new("detail-follow")
                                            .variant(if app.is_following(&media.id) {
                                                ButtonVariant::Default
                                            } else {
                                                ButtonVariant::Outline
                                            })
                                            .size(ButtonSize::Large)
                                            .label(if app.is_following(&media.id) {
                                                "追更中"
                                            } else {
                                                "追更"
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let Some(media) = this.current_media() else {
                                                    return;
                                                };
                                                let media_id = media.id.clone();
                                                this.open_follow_dialog(&media_id, window, cx);
                                            })),
                                    )
                                }),
                        )
                        .children(follow_note.map(|note| {
                            div()
                                .text_size(px(11.5))
                                .text_color(colors.muted_foreground)
                                .child(note)
                        })),
                ),
        )
}

fn follow_note(app: &StudioApp, media: &Media) -> Option<String> {
    if media.airing.status == AiringStatus::Ended {
        return Some("本剧已完结，不会再有新集".to_owned());
    }
    if media.airing.status != AiringStatus::Returning {
        return None;
    }
    let schedule = app.schedules.get(&media.id);
    let when = schedule
        .and_then(|schedule| {
            schedule.time.as_ref().map(|time| {
                let weekday = schedule
                    .weekday
                    .as_ref()
                    .map(|day| format!("每周{day} "))
                    .unwrap_or_default();
                match media.airing.next_air_date.as_ref() {
                    Some(date) => format!("预计 {date} {weekday}{time} 播出"),
                    None => format!("{weekday}{time} 播出（下集日期未定）"),
                }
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

    let policy = "播出后开始查找，未找到按 20 / 40 / 80 分钟退避重试，持续 24 小时";
    if app.is_following(&media.id) {
        Some(format!("追更已开启 · {when} · {policy}"))
    } else {
        Some(format!("开启追更后，{when}；{policy}"))
    }
}

/// 电影的「正片」区块。
///
/// 电影没有季与集，不能渲染选集网格；整片只有一条状态，点播也只会建一个任务。
fn movie_section(app: &StudioApp, media: &Media, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let state = app.movie_state(&media.id);
    let note = match state {
        EpisodeState::InLibrary => "正片已入库，可以在 Jellyfin 里观看",
        EpisodeState::Running => "正在点播正片",
        EpisodeState::Parked => "正片正在等待选择资源",
        EpisodeState::Failed => "上次点播失败，可以重新点播",
        EpisodeState::Requested => "还没有点播正片",
        EpisodeState::Unaired => "正片尚未上映",
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().text_size(px(16.)).child("正片"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child("电影没有季与集"),
                ),
        )
        .child(
            div()
                .id("detail-movie-feature")
                .test_support()
                .flex()
                .items_center()
                .gap(px(12.))
                .w(px(420.))
                .p(px(14.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .child(div().text_size(px(13.)).child("正片"))
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(state.label()),
                ),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child(note),
        )
}

fn selection(
    app: &StudioApp,
    media: &Media,
    season: &Season,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let selected = app.selection.len();
    let pages = pages(season);
    let page = app.episode_page.min(pages.len().saturating_sub(1));
    let (from, to) = pages
        .get(page)
        .copied()
        .unwrap_or((1, season.count.min(EPISODE_PAGE_SIZE as u32)));

    let season_tabs = (media.seasons.len() > 1).then(|| {
        div()
            .flex()
            .gap(px(6.))
            .children(media.seasons.iter().map(|season| {
                let season_number = season.number;
                Button::new(format!("season-{}", season.number))
                    .variant(if season.number == app.current_season() {
                        ButtonVariant::Default
                    } else {
                        ButtonVariant::Ghost
                    })
                    .size(ButtonSize::Small)
                    .label(format!("第 {} 季 · {} 集", season.number, season.count))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_season(season_number, window, cx);
                    }))
            }))
    });

    let pager = (pages.len() > 1).then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(pages.iter().enumerate().map(|(index, (start, end))| {
                Button::new(format!("page-{index}"))
                    .variant(if index == page {
                        ButtonVariant::Default
                    } else {
                        ButtonVariant::Ghost
                    })
                    .size(ButtonSize::XSmall)
                    .label(format!("{start}–{end}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.episode_page = index;
                        cx.notify();
                    }))
            }))
    });

    let mut cells = Vec::new();
    for episode in from..=to {
        cells.push(episode_cell(app, season, episode, window, cx));
    }

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().text_size(px(16.)).child("选集"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("已选 {selected} 集")),
                ),
        )
        .children(season_tabs)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .child(
                    Button::new("preset-missing")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_preset(super::super::state::Preset::Missing, window, cx);
                        }))
                        .label("未入库"),
                )
                .child(
                    Button::new("preset-all")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_preset(super::super::state::Preset::All, window, cx);
                        }))
                        .label("全部已播"),
                )
                .child(
                    Button::new("preset-recent")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_preset(super::super::state::Preset::Recent, window, cx);
                        }))
                        .label("最近 20 集"),
                )
                .child(
                    Button::new("preset-clear")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.apply_preset(super::super::state::Preset::Clear, window, cx);
                        }))
                        .label("清空"),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .w(px(148.))
                        .child(TextField::new("range-input", &app.range_input).height(28.)),
                ),
        )
        .children(app.selection_error.as_ref().map(|error| {
            div()
                .text_size(px(11.5))
                .text_color(theme.status.danger)
                .child(error.clone())
        }))
        .children(pager)
        .child(div().flex().flex_wrap().gap(px(8.)).children(cells))
        .child(legend(cx))
}

fn pages(season: &Season) -> Vec<(u32, u32)> {
    let mut pages = Vec::new();
    let mut start = 1;
    while start <= season.count {
        let end = (start + EPISODE_PAGE_SIZE as u32 - 1).min(season.count);
        pages.push((start, end));
        start = end + 1;
    }
    pages
}

fn episode_cell(
    app: &StudioApp,
    season: &Season,
    episode: u32,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> gpui_kit::AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let status = theme.status;
    let state = season.state_of(episode);
    let selected = app.selection.contains(&episode);

    let (background, foreground) = match state {
        EpisodeState::Unaired => (
            gpui_kit::Hsla::from(gpui_kit::rgba(0x00000000)),
            colors.muted_foreground,
        ),
        EpisodeState::InLibrary => (colors.secondary, colors.foreground),
        EpisodeState::Running => (status.running_soft, status.running),
        EpisodeState::Parked => (status.parked_soft, status.parked),
        EpisodeState::Failed => (status.danger_soft, status.danger),
        EpisodeState::Requested => (colors.surface, colors.foreground),
    };
    let (background, foreground) = if selected {
        (status.accent, gpui_kit::white())
    } else {
        (background, foreground)
    };
    let episode_id = episode;
    let season_number = season.number;
    let hovered = app.hovered_episode == Some((season_number, episode));
    let hover_progress = transition(
        ("episode-hover", format!("{season_number}-{episode}")),
        if hovered { 1. } else { 0. },
        Transition::new(Duration::from_millis(140)),
        window,
        cx,
    );
    let app_entity = cx.entity();

    // 集格子用真正的按钮：Tab 能到、Enter/Space 能选、读屏能念出「第几集、什么状态」。
    CardButton::new(
        format!("ep-{episode_id}"),
        format!("第 {episode} 集，{}", state.label()),
    )
    .selected(selected)
    .disabled(state == EpisodeState::Unaired)
    .on_hover(move |is_hovered, _, cx| {
        let key = (season_number, episode);
        app_entity.update(cx, |this, cx| {
            if *is_hovered {
                this.hovered_episode = Some(key);
            } else if this.hovered_episode == Some(key) {
                this.hovered_episode = None;
            }
            cx.notify();
        });
    })
    .on_click(
        cx.listener(move |this, event: &ClickEvent, _: &mut Window, cx| {
            this.toggle_episode(episode_id, event.modifiers().shift, cx);
        }),
    )
    .child(
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w(px(54.))
            .h(px(44.))
            .rounded(px(10.))
            .border_1()
            .border_color(if selected {
                status.accent
            } else if hover_progress > 0.001 {
                colors.foreground.opacity(0.18 * hover_progress)
            } else {
                colors.border
            })
            .bg(background)
            .text_size(px(12.5))
            .text_color(foreground)
            .when(state == EpisodeState::Unaired, |cell| cell.opacity(0.45))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(10.))
                    .bg(colors.foreground.opacity(0.07 * hover_progress)),
            )
            .child(episode.to_string()),
    )
    .into_any_element()
}

fn legend(cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    div()
        .flex()
        .flex_wrap()
        .gap(px(16.))
        .text_size(px(11.))
        .text_color(theme.tokens.colors.muted_foreground)
        .child("◻ 未点播   ● 已入库   ○ 点播中   ◐ 待选源   ✕ 失败   ◌ 未播出   ◼ 已选中")
}

fn cast_section(_app: &StudioApp, media: &Media, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let cast = &media.credits.cast;

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().text_size(px(16.)).child("演职员"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{} 位", cast.len())),
                )
                .child(div().flex_1())
                .children((!cast.is_empty()).then(|| {
                    Button::new("cast-open")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("全部演职员")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some(media) = this.current_media() else {
                                return;
                            };
                            let media_id = media.id.clone();
                            this.overlay = super::super::state::Overlay::Cast(media_id);
                            cx.notify();
                        }))
                })),
        )
        .when(cast.is_empty(), |section| {
            section.child(
                div()
                    .text_size(px(12.))
                    .text_color(colors.muted_foreground)
                    .child("没有演职员信息"),
            )
        })
        .when(!cast.is_empty(), |section| {
            section.child(
                div()
                    .flex()
                    .gap(px(22.))
                    .children(cast.iter().take(8).map(|person| {
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .w(px(88.))
                            .child(person_avatar(person, 64.))
                            .child(div().text_size(px(12.)).child(person.name.clone()))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(colors.muted_foreground)
                                    .child(person.role.clone()),
                            )
                    })),
            )
        })
}

/// 演职员头像：有真实头像就显示照片，否则退回按姓名取色的首字占位。
///
/// 图片绝对定位盖在占位上：加载失败或没给头像时占位仍然可见，不会出现空白圆圈。
pub fn person_avatar(person: &Person, size: f32) -> gpui_kit::AnyElement {
    let placeholder = avatar(&person.name, size);
    let Some(url) = person
        .avatar_url
        .as_deref()
        .filter(|url| !url.trim().is_empty())
    else {
        return placeholder.into_any_element();
    };

    div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .relative()
        .rounded_full()
        .overflow_hidden()
        .child(placeholder)
        .child(
            gpui_kit::img(url.to_owned())
                .absolute()
                .inset_0()
                .w_full()
                .h_full()
                .object_fit(gpui_kit::ObjectFit::Cover),
        )
        .into_any_element()
}

/// 按姓名取色的圆形头像占位。
pub fn avatar(name: &str, size: f32) -> impl IntoElement {
    let mut hash: u32 = 0;
    for character in name.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(character as u32);
    }
    let hue = (hash % 360) as f32;
    let initial = name
        .chars()
        .next()
        .map(|c| c.to_string())
        .unwrap_or_default();

    div()
        .size(px(size))
        .rounded_full()
        .bg(gpui_kit::hsla(hue / 360., 0.46, 0.46, 1.))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.38))
        .text_color(gpui_kit::white())
        .child(initial)
}

fn runs_section(app: &StudioApp, media: &Media, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let runs = app.runs_of(&media.id);

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().text_size(px(16.)).child("运行"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{} 次", runs.len())),
                ),
        )
        .when(runs.is_empty(), |section| {
            section.child(
                div()
                    .text_size(px(12.))
                    .text_color(colors.muted_foreground)
                    .child("还没有运行记录"),
            )
        })
        .when(!runs.is_empty(), |section| {
            section.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .children(runs.into_iter().map(|run| {
                        let run_id = run.id.clone();
                        div()
                            .id(gpui_kit::ElementId::Name(format!("run-{run_id}").into()))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .w(px(300.))
                            .p(px(12.))
                            .rounded(theme.tokens.radius.md)
                            .border_1()
                            .border_color(colors.border)
                            .bg(colors.surface)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().text_size(px(12.5)).child(media.title.clone()))
                                    .child(div().flex_1())
                                    .children(Some(run_pill(run.status))),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(colors.muted_foreground)
                                    .child(format!("{} · {}", run.episode_label(), run.message)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.overlay =
                                    super::super::state::Overlay::RunDrawer(run_id.clone());
                                cx.notify();
                            }))
                    })),
            )
        })
}

/// 记录一个未使用的导入，避免误删。
#[allow(dead_code)]
fn _assert_click_event(_: Option<&ClickEvent>, _: &mut Window) {}
