//! 浮层：搜索台、运行抽屉、演职员、简介、追更设置。

use gpui_kit::{
    ClickEvent, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, Button, ButtonSize, ButtonVariant, TextField};

use super::{
    super::{
        model::{Media, Run, RunItemState},
        shell::run_pill,
        state::{Overlay, PreviewState, StudioApp},
    },
    detail::avatar,
};

/// 渲染当前浮层。
pub fn render(app: &StudioApp, overlay: &Overlay, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let backdrop = gpui_kit::Hsla::from(gpui_kit::rgba(0x05050ad0));

    let content: gpui_kit::AnyElement = match overlay {
        Overlay::Search => search(app, cx).into_any_element(),
        Overlay::RunDrawer(run_id) => drawer(app, run_id, cx).into_any_element(),
        Overlay::Cast(media_id) => cast_dialog(app, media_id, cx).into_any_element(),
        Overlay::Overview(media_id) => overview_dialog(app, media_id, cx).into_any_element(),
        Overlay::Follow(media_id) => follow_dialog(app, media_id, cx).into_any_element(),
        Overlay::None => div().child("").into_any_element(),
    };

    div()
        .absolute()
        .inset_0()
        .flex()
        .items_start()
        .justify_center()
        .pt(px(90.))
        .bg(backdrop)
        .id("overlay-backdrop")
        .on_click(cx.listener(|this, _, _, cx| {
            this.overlay = Overlay::None;
            cx.notify();
        }))
        .child(
            div()
                .id("overlay-panel")
                .flex()
                .flex_col()
                .rounded(theme.tokens.radius.lg)
                .border_1()
                .border_color(theme.tokens.colors.border)
                .bg(theme.tokens.colors.surface)
                .shadow_lg()
                // 面板内的点击不再冒泡到背景，否则点输入框会把浮层关掉。
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }))
                .child(content),
        )
}

/// 数据源预查：让用户先看到宿主匹配到了什么，再决定要不要点播。
fn preview_row(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let status = theme.status;

    let line = match &app.preview {
        PreviewState::Idle => div().into_any_element(),
        PreviewState::Loading => div()
            .text_size(px(11.5))
            .text_color(colors.muted_foreground)
            .child("正在查询元数据源…")
            .into_any_element(),
        PreviewState::Failed(message) => div()
            .text_size(px(11.5))
            .text_color(status.danger)
            .child(format!("元数据查询失败：{message}"))
            .into_any_element(),
        PreviewState::Ready(metadata) => match metadata.status {
            guyu_api::MetadataStatus::Matched => {
                let mut detail = format!(
                    "{} · {}",
                    metadata.source,
                    metadata
                        .year
                        .map(|year| year.to_string())
                        .unwrap_or_else(|| "年份未知".to_owned())
                );
                if let Some(latest) = metadata.latest_aired {
                    detail.push_str(&format!(" · 更新至第 {latest} 集"));
                }
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .child(format!("元数据匹配：{}", metadata.matched_title)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(colors.muted_foreground)
                                    .child(detail),
                            ),
                    )
                    .into_any_element()
            }
            guyu_api::MetadataStatus::NoMatch => div()
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child("元数据源没有匹配到这部剧")
                .into_any_element(),
            guyu_api::MetadataStatus::NoExtension => div()
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child("宿主没有安装元数据扩展，无法预查")
                .into_any_element(),
            _ => div()
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child("正在查询元数据源…")
                .into_any_element(),
        },
    };

    div()
        .px(px(16.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(colors.border)
        .child(div().flex_1().min_w_0().child(line))
}

fn search(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let results = app.search_results();

    div()
        .flex()
        .flex_col()
        .w(px(720.))
        .child(
            div()
                .id("search-field-row")
                .p(px(14.))
                // 点输入框周围的留白也应该聚焦到输入框，而不是关掉浮层。
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus_search_input(window, cx);
                    cx.stop_propagation();
                }))
                .child(TextField::new("search-field", &app.search_input).height(44.)),
        )
        .child(preview_row(app, cx))
        .child(div().h(px(1.)).bg(colors.border))
        .child(
            div()
                .flex()
                .flex_col()
                .children(results.into_iter().map(|media| {
                    let media_id = media.id.clone();
                    div()
                        .id(gpui_kit::ElementId::Name(
                            format!("search-{media_id}").into(),
                        ))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(16.))
                        .py(px(10.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_media(&media_id, window, cx);
                        }))
                        .child(
                            div()
                                .size(px(34.))
                                .rounded(px(7.))
                                .bg(colors.secondary)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(13.))
                                .child(
                                    media
                                        .title
                                        .chars()
                                        .next()
                                        .map(|c| c.to_string())
                                        .unwrap_or_default(),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(13.)).child(media.title.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(colors.muted_foreground)
                                        .child(format!(
                                            "{} · {} · {}",
                                            media.original_title.clone().unwrap_or_default(),
                                            media
                                                .year
                                                .map(|year| year.to_string())
                                                .unwrap_or_default(),
                                            media.kind.label()
                                        )),
                                ),
                        )
                })),
        )
        .when(!app.query.trim().is_empty(), |panel| {
            panel.child(
                div()
                    .px(px(16.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(colors.border)
                    .child(
                        Button::new("search-create-by-title")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .disabled(app.demanding.is_some())
                            .label(
                                app.demanding.clone().unwrap_or_else(|| {
                                    format!("用「{}」创建点播", app.query.trim())
                                }),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_by_title(window, cx);
                            })),
                    ),
            )
        })
        .child(
            div()
                .px(px(16.))
                .py(px(10.))
                .text_size(px(10.5))
                .text_color(colors.muted_foreground)
                .child("Enter 打开第一条 · Esc 关闭"),
        )
}

fn drawer(app: &StudioApp, run_id: &str, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let Some(run) = app.run(run_id) else {
        return div().child("没有找到这条运行").into_any_element();
    };
    let media_title = app
        .media(&run.media_id)
        .map(|media| media.title.clone())
        .unwrap_or_default();
    let steps = ["搜索", "校验", "决策", "转存", "下载", "发布"];
    let run_id = run.id.clone();
    let failed = run.summary().failed;

    div()
        .flex()
        .flex_col()
        .w(px(470.))
        .max_h(px(640.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(16.))
                .border_b_1()
                .border_color(colors.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .flex_1()
                        .child(div().text_size(px(18.)).child(media_title))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(colors.muted_foreground)
                                .child(format!("运行 {} · {}", run.id, run.message)),
                        ),
                )
                .children(Some(run_pill(run.status))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(16.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(steps.iter().enumerate().map(|(index, step)| {
                            let done = index < run.step_index;
                            let running = index == run.step_index;
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(11.5))
                                .text_color(if running {
                                    theme.status.running
                                } else if done {
                                    colors.foreground
                                } else {
                                    colors.muted_foreground
                                })
                                .child(if running {
                                    "●".to_owned()
                                } else if done {
                                    "✓".to_owned()
                                } else {
                                    "○".to_owned()
                                })
                                .child(format!("{} {}", index + 1, step))
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .children(run.items.iter().map(|item| {
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .text_size(px(11.5))
                                .child(div().w(px(72.)).child(format!("第 {} 集", item.episode)))
                                .child(div().w(px(64.)).child(item.state.label()))
                                .child(div().flex_1().text_color(colors.muted_foreground).child(
                                    item.error.clone().unwrap_or_else(|| {
                                        if item.state == RunItemState::Done {
                                            "已入库".to_owned()
                                        } else {
                                            "等待中".to_owned()
                                        }
                                    }),
                                ))
                        })),
                )
                .when(failed > 0, |body| {
                    body.child(
                        Button::new("drawer-retry")
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::Small)
                            .label(format!("重试失败集（{failed}）"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.retry_run(&run_id, cx);
                            })),
                    )
                })
                .when(!run.candidates.is_empty(), |body| {
                    body.child(div().text_size(px(12.)).child("等待选择资源"))
                        .child(div().flex().flex_col().gap(px(6.)).children(
                            run.candidates.iter().map(|candidate| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .p(px(10.))
                                    .rounded(theme.tokens.radius.sm)
                                    .bg(colors.secondary)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .flex_1()
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .child(candidate.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(colors.muted_foreground)
                                                    .child(format!(
                                                        "{} · {} · 覆盖 {} 集",
                                                        candidate.source,
                                                        candidate.size,
                                                        candidate.episodes.len()
                                                    )),
                                            ),
                                    )
                                    .child({
                                        let run_id = run.id.clone();
                                        let candidate_id = candidate.id.clone();
                                        Button::new(format!("candidate-pick-{candidate_id}"))
                                            .variant(ButtonVariant::Outline)
                                            .size(ButtonSize::XSmall)
                                            .label("选用")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_candidate(&run_id, &candidate_id, cx);
                                            }))
                                    })
                            }),
                        ))
                }),
        )
        .into_any_element()
}

fn cast_dialog(app: &StudioApp, media_id: &str, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let Some(media) = app.media(media_id) else {
        return div().child("没有找到这部媒体").into_any_element();
    };

    div()
        .flex()
        .flex_col()
        .w(px(640.))
        .gap(px(16.))
        .p(px(20.))
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .text_size(px(18.))
                        .child(format!("{} · 演职员", media.title)),
                )
                .child(div().flex_1())
                .child(
                    Button::new("cast-close")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("关闭")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss(window, cx);
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(14.))
                .children(media.credits.cast.iter().map(|person| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .w(px(280.))
                        .child(avatar(&person.name, 44.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(12.5)).child(person.name.clone()))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme.tokens.colors.muted_foreground)
                                        .child(person.role.clone()),
                                ),
                        )
                })),
        )
        .into_any_element()
}

fn overview_dialog(
    app: &StudioApp,
    media_id: &str,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let Some(media) = app.media(media_id) else {
        return div().child("没有找到这部媒体").into_any_element();
    };

    div()
        .flex()
        .flex_col()
        .w(px(560.))
        .max_h(px(560.))
        .gap(px(14.))
        .p(px(20.))
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .text_size(px(18.))
                        .child(format!("{} · 简介", media.title)),
                )
                .child(div().flex_1())
                .child(
                    Button::new("overview-close")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("关闭")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss(window, cx);
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .text_size(px(13.))
                .text_color(theme.tokens.colors.muted_foreground)
                .children(
                    media
                        .overview
                        .clone()
                        .unwrap_or_else(|| "暂无简介".to_owned())
                        .split("\n\n")
                        .map(|paragraph| div().child(paragraph.to_owned())),
                ),
        )
        .into_any_element()
}

fn follow_dialog(app: &StudioApp, media_id: &str, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let Some(media) = app.media(media_id) else {
        return div().child("没有找到这部媒体").into_any_element();
    };
    let media_id = media.id.clone();
    let media_id_unfollow = media_id.clone();
    let following = app.is_following(&media_id);
    let schedule = app.schedules.get(&media_id).cloned().unwrap_or_default();
    let next = media
        .airing
        .next_air_date
        .clone()
        .unwrap_or_else(|| "元数据没有给出日期".to_owned());
    let _time = schedule.time.clone().unwrap_or_else(|| "未指定".to_owned());

    let weekdays = ["一", "二", "三", "四", "五", "六", "日"];
    let draft = app.follow_draft.clone();
    let weekday_row = div()
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .children(weekdays.iter().map(|day| {
            let selected = draft.weekday.as_deref() == Some(*day);
            let day = (*day).to_owned();
            let button_id = format!("follow-day-{day}");
            Button::new(gpui_kit::ElementId::from(button_id))
                .variant(if selected {
                    ButtonVariant::Default
                } else {
                    ButtonVariant::Outline
                })
                .size(ButtonSize::XSmall)
                .label(format!("每周{day}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_follow_weekday(&day, cx);
                }))
        }));

    div()
        .flex()
        .flex_col()
        .w(px(560.))
        .gap(px(16.))
        .p(px(20.))
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(18.)).child(if following {
                            "追更设置".to_owned()
                        } else {
                            "开启追更".to_owned()
                        }))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(colors.muted_foreground)
                                .child(format!("{} · 新集上线后自动点播并入库", media.title)),
                        ),
                )
                .child(div().flex_1())
                .child(
                    Button::new("follow-close")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .label("关闭")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.overlay = Overlay::None;
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("下集播出：{next}")),
                )
                .child(weekday_row)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(colors.muted_foreground)
                                .child("播出时刻"),
                        )
                        .child(
                            div()
                                .w(px(120.))
                                .child(TextField::new("follow-time", &app.follow_time_input).height(28.)),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(colors.muted_foreground)
                                .child("选填；填了会让首次查找更贴近真实更新时间"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(
                            "查找策略：播出后立即查找；没找到按 20 / 40 / 80 / 160 分钟退避重试，之后每 6 小时一次，最多 24 小时。",
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .when(following, |row| {
                    row.child(
                        Button::new("follow-unfollow")
                            .variant(ButtonVariant::Danger)
                            .size(ButtonSize::Small)
                            .label("取消追更")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.unfollow(&media_id_unfollow, window, cx);
                            })),
                    )
                })
                .child(div().flex_1())
                .child(
                    Button::new("follow-save")
                        .size(ButtonSize::Small)
                        .label("保存")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.save_follow(&media_id, window, cx);
                        })),
                ),
        )
        .into_any_element()
}

/// 记录未使用的导入。
#[allow(dead_code)]
fn _assert(_: Option<&ClickEvent>, _: &mut Window, _: &Media, _: &Run) {}
